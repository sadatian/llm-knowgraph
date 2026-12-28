"""Static contract tests for Phase 10 & Phase 11 frontend hardening and UI hooks."""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
STATIC_DIR = ROOT / "src" / "knowgraph_app" / "static"
INDEX_HTML = STATIC_DIR / "index.html"
STATIC_JS = STATIC_DIR / "js"


def _strip_js_comments(src: str) -> str:
    """Remove // line comments and /* ... */ block comments while preserving string literals."""
    pattern = re.compile(
        r"""
        (?P<string>
            "(?:\\.|[^"\\])*"
            | '(?:\\.|[^'\\])*'
            | `(?:\\.|[^`\\])*`
        )
        | (?P<block_comment>/\*[\s\S]*?\*/)
        | (?P<line_comment>//[^\n]*)
        """,
        re.VERBOSE,
    )
    return pattern.sub(lambda m: m.group("string") or "", src)


def test_zero_executable_innerhtml_across_static_js() -> None:
    js_files = sorted(STATIC_JS.glob("*.js"))
    assert js_files, f"Expected JS modules in {STATIC_JS}"

    offenders: list[str] = []
    for path in js_files:
        raw = path.read_text(encoding="utf-8")
        executable = _strip_js_comments(raw)
        if re.search(r"\binnerHTML\b", executable):
            offenders.append(path.name)

    assert not offenders, f"Executable innerHTML usage found in: {', '.join(offenders)}"


def test_index_html_uses_native_search_dialog_and_aria_tablist() -> None:
    html = INDEX_HTML.read_text(encoding="utf-8")

    assert re.search(r'<dialog\b[^>]*\bid="search-modal"', html) is not None, (
        "Expected native <dialog> element with id='search-modal' in index.html"
    )
    assert 'role="tablist"' in html, "Expected role='tablist' in index.html"
    assert 'role="tab"' in html, "Expected role='tab' buttons in index.html"


def test_canvas_js_defines_delta_preview_cytoscape_styles() -> None:
    src = (STATIC_JS / "canvas.js").read_text(encoding="utf-8")

    for style_class in (
        ".delta-preview-added",
        ".delta-preview-updated",
        ".delta-preview-conflict",
    ):
        assert style_class in src, f"Missing Cytoscape style {style_class} in canvas.js"


def test_index_html_has_zero_external_cdn_scripts() -> None:
    html = INDEX_HTML.read_text(encoding="utf-8")

    external_scripts = re.findall(
        r'<script\b[^>]*\bsrc\s*=\s*["\'](?:https?:)?//[^"\']+["\']',
        html,
        flags=re.IGNORECASE,
    )
    assert not external_scripts, f"Found external CDN script tag(s) in index.html: {external_scripts}"


def test_phase11_ui_hooks_and_readonly_local_fs_adapter() -> None:
    html = INDEX_HTML.read_text(encoding="utf-8")

    for element_id in (
        'id="btn-open-local-folder"',
        'id="renderer-toggle"',
        'id="canvas-truncation-hud"',
    ):
        assert element_id in html, f"Missing Phase 11 UI hook {element_id} in index.html"

    adapter_src = (STATIC_JS / "local_fs_adapter.js").read_text(encoding="utf-8")
    assert 'mode: "read"' in adapter_src, (
        'Expected strictly read-only showDirectoryPicker({ mode: "read" }) in local_fs_adapter.js'
    )
    assert "readwrite" not in _strip_js_comments(adapter_src), (
        "local_fs_adapter.js must never request readwrite filesystem permissions"
    )


def test_safe_dom_blocks_dangerous_attributes_via_node() -> None:
    import json
    import subprocess

    safe_dom_url = (STATIC_JS / "safe_dom.js").resolve().as_uri()
    script = f"""
globalThis.Node = class Node {{}};
globalThis.document = {{
  createElement(tag) {{
    return {{
      tagName: tag.toUpperCase(),
      attrs: {{}},
      listeners: [],
      dataset: {{}},
      children: [],
      setAttribute(k, v) {{ this.attrs[k] = v; }},
      addEventListener(ev, fn) {{ this.listeners.push(ev); }},
      appendChild(c) {{ this.children.push(c); }},
    }};
  }},
  createTextNode(t) {{ return {{ text: t }}; }},
}};
const {{ el }} = await import({json.dumps(safe_dom_url)});
let clicked = false;
const a = el("a", {{
  onclick: "alert(1)",
  ONERROR: "alert(2)",
  srcdoc: "<script>alert(3)</script>",
  formaction: "javascript:alert(4)",
  href: "javascript:alert(5)",
  src: "data:text/html,<script>",
  title: "safe-title",
}}, "hello");
const b = el("button", {{
  onClick: () => {{ clicked = true; }},
  href: "https://example.com/ok",
  formaction: "/submit",
}});
console.log(JSON.stringify({{ aAttrs: a.attrs, aListeners: a.listeners, bAttrs: b.attrs, bListeners: b.listeners }}));
"""
    proc = subprocess.run(
        ["node", "--input-type=module", "-e", script],
        capture_output=True,
        text=True,
        check=True,
    )
    res = json.loads(proc.stdout)
    assert res["aAttrs"] == {"title": "safe-title"}
    assert res["aListeners"] == []
    assert res["bAttrs"] == {"href": "https://example.com/ok", "formaction": "/submit"}
    assert res["bListeners"] == ["click"]


def test_local_mode_seals_all_api_methods_from_http_leaks() -> None:
    import json
    import subprocess

    api_url = (STATIC_JS / "api.js").resolve().as_uri()
    script = f"""
let fetchCalls = 0;
globalThis.fetch = async (url) => {{
  fetchCalls += 1;
  throw new Error(`HTTP leak detected: ${{url}}`);
}};
const {{ api, setLocalModeProvider }} = await import({json.dumps(api_url)});
const mockProvider = {{
  health: () => ({{ status: "ok", local_mode: true }}),
  schema: () => ({{}}),
  meta: () => ({{ hubs: [] }}),
  overview: () => ({{ nodes: [], edges: [] }}),
  skeleton: () => ({{ nodes: [], edges: [] }}),
  record: () => ({{ record_id: "n:1" }}),
  records: () => ({{ items: [], total: 0 }}),
  ego: () => ({{ node_ids: [], edge_ids: [] }}),
  shortestPath: () => ({{ found: false }}),
  deltas: () => ({{ deltas: [] }}),
  raw: () => ({{ relpath: "graphs/a.jsonl", lines: [] }}),
  audit: () => ({{ summaries: [], findings: [] }}),
  search: () => ({{ results: [] }}),
  archiveList: () => ({{ files: [] }}),
  reload: () => ({{ status: "ok", local_mode: true }}),
}};
setLocalModeProvider(mockProvider);

// Test all 5 previously leaking methods plus standard local methods
const rawRes = await api.raw("alpha", "graph", 1, 10);
const reloadRes = await api.reload(true);
const valRes = await api.validateDeltaDraft({{ target_graph: "alpha", ops: [] }});
let replayRejected = false;
try {{ await api.replay("alpha", 1); }} catch (e) {{ replayRejected = e.message.includes("WASM"); }}
let archiveRejected = false;
try {{ await api.archiveFile("old.jsonl", true); }} catch (e) {{ archiveRejected = e.message.includes("WASM"); }}

console.log(JSON.stringify({{
  fetchCalls,
  rawRelpath: rawRes.relpath,
  reloadLocal: reloadRes.local_mode,
  valUnsupported: valRes.local_mode_unsupported,
  replayRejected,
  archiveRejected,
}}));
"""
    proc = subprocess.run(
        ["node", "--input-type=module", "-e", script],
        capture_output=True,
        text=True,
        check=True,
    )
    res = json.loads(proc.stdout)
    assert res["fetchCalls"] == 0, f"HTTP leak in Local Mode: {res}"
    assert res["rawRelpath"] == "graphs/a.jsonl"
    assert res["reloadLocal"] is True
    assert res["valUnsupported"] is True
    assert res["replayRejected"] is True
    assert res["archiveRejected"] is True
