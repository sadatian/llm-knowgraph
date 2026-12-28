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
