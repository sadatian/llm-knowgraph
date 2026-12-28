"""Contract tests for Phase 7 WS 7.4 routes & frontend responsiveness."""

from __future__ import annotations

import inspect
import re
from pathlib import Path

from fastapi import Query

from knowgraph_app.api import routes as py_routes

ROOT = Path(__file__).resolve().parent.parent
RUST_ROUTES = ROOT / "rust" / "knowgraph-rs" / "src" / "api" / "routes.rs"
STATIC_JS = ROOT / "src" / "knowgraph_app" / "static" / "js"


def _rust_handler_body(src: str, fn_name: str) -> str:
    match = re.search(rf"async fn {fn_name}\b", src)
    assert match is not None, f"Rust handler {fn_name} not found"
    start = match.start()
    next_fn = re.search(r"\n(?:async fn |fn |#\[derive|#\[cfg)", src[match.end() :])
    end = match.end() + next_fn.start() if next_fn else len(src)
    return src[start:end]


def test_python_list_records_has_include_record_default_true() -> None:
    sig = inspect.signature(py_routes.list_graph_records)
    param = sig.parameters.get("include_record")
    assert param is not None
    assert param.annotation in (bool, "bool")
    assert isinstance(param.default, type(Query(True)))
    assert param.default.default is True

    src = inspect.getsource(py_routes.list_graph_records)
    assert "include_record=include_record" in src
    assert "{include_record}" in src


def test_rust_routes_short_circuit_304_before_compute_and_io() -> None:
    src = RUST_ROUTES.read_text(encoding="utf-8")

    # (handler_name, first expensive operation that must appear AFTER etag_matches)
    checks = [
        ("replay_graph", "replay_graph_up_to("),
        ("get_graph_ego", "extract_ego("),
        ("get_shortest_path", "find_shortest_path("),
        ("get_graph_deltas", "processed_deltas"),
        ("get_graph_raw", ".read_lines("),
        ("get_audit", "store.get_audit("),
        ("search_records", "search_index.search("),
        ("list_archive", "BTreeMap"),
        ("get_archive_file", "compute_archive_diff("),
    ]
    for fn_name, expensive_op in checks:
        body = _rust_handler_body(src, fn_name)
        etag_pos = body.find("store.get_etag(")
        match_pos = body.find("etag_matches(")
        op_pos = body.find(expensive_op)
        assert etag_pos != -1, f"{fn_name} missing store.get_etag"
        assert match_pos != -1, f"{fn_name} missing etag_matches"
        assert op_pos != -1, f"{fn_name} missing expected op {expensive_op}"
        assert etag_pos < match_pos < op_pos, (
            f"{fn_name}: expected etag ({etag_pos}) < etag_matches ({match_pos}) < {expensive_op} ({op_pos})"
        )
        assert "json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private)" in body


def test_rust_list_records_wires_include_record_default_true() -> None:
    src = RUST_ROUTES.read_text(encoding="utf-8")
    assert "include_record: Option<bool>," in src
    body = _rust_handler_body(src, "list_graph_records")
    assert "let include_record = q.include_record.unwrap_or(true);" in body
    assert "include_record," in body


def test_api_js_forwards_include_record_and_signal() -> None:
    src = (STATIC_JS / "api.js").read_text(encoding="utf-8")
    assert "export async function apiGet(path, { useCache = true, signal } = {})" in src
    assert "if (signal) fetchOpts.signal = signal;" in src
    assert 'qs.set("include_record", String(Boolean(params.include_record)));' in src
    assert "search: (params = {}, { signal } = {})" in src
    assert "{ useCache: false, signal }" in src


def test_views_js_requests_include_record_false_in_table_view() -> None:
    src = (STATIC_JS / "views.js").read_text(encoding="utf-8")
    assert "include_record: false," in src


def test_canvas_js_guards_lod_zoom_and_delta_hl_and_preserves_lazy_loader() -> None:
    src = (STATIC_JS / "canvas.js").read_text(encoding="utf-8")
    # WS 7.4.3 LOD guard
    assert "let prevHideEdge = null;" in src
    assert "let prevHideNode = null;" in src
    assert "if (hideEdge === prevHideEdge && hideNode === prevHideNode) return;" in src
    assert "const hideEdge = z < 0.75;" in src
    assert "const hideNode = z < 0.35;" in src
    # WS 7.4.3 delta-hl guard
    assert "let lastHighlightDelta = null;" in src
    assert "if (hlDelta !== lastHighlightDelta)" in src
    # WS 6.3.1 lazy layout loader preserved
    assert "DYNAMIC_LAYOUT_SCRIPTS" in src
    assert "ensureDynamicLayoutLoaded" in src
    assert "loadScriptOnce" in src


def test_main_js_parallel_bootstrap_debounce_and_abort_controller() -> None:
    src = (STATIC_JS / "main.js").read_text(encoding="utf-8")
    # WS 7.4.3 debounce #local-filter-input by 120ms
    assert "setTimeout(applyCanvasFilters, 120)" in src
    # WS 7.4.4 parallel bootstrap
    assert "Promise.all([refreshGDriveStatus(), api.health()])" in src
    # WS 7.4.4 AbortController for global search
    assert "new AbortController()" in src
    assert "_searchAbortController.abort();" in src
    assert "{ signal: controller.signal }" in src
    assert 'if (err.name === "AbortError") return;' in src
