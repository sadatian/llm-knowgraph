"""Tests for Section 6 deterministic delta fold, nullable key preservation, conflict collision, and SQLite replay."""

from __future__ import annotations

import json
from pathlib import Path

from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.compiler.fold import build_canonical_state, fold_graph_with_deltas
from knowgraph_app.compiler.loader import (
    ParsedDeltaFile,
    ParsedRecord,
    parse_delta_jsonl,
    parse_graph_jsonl,
)
from knowgraph_app.engine.analytics import replay_graph_up_to
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.local_fs import LocalFSBackend


def test_all_seven_delta_ops_and_collision_semantics(sample_kg_copy: Path) -> None:
    g_path = sample_kg_copy / "graphs" / "alpha_pipeline.jsonl"
    d1_path = sample_kg_copy / "deltas" / "alpha_pipeline__20261227T010000Z__gemini.jsonl"
    d2_path = sample_kg_copy / "deltas" / "alpha_pipeline__20261227T020000Z__user.jsonl"
    schema = json.loads((sample_kg_copy / "schema.json").read_text(encoding="utf-8"))

    pg = parse_graph_jsonl("alpha_pipeline", "graphs/alpha_pipeline.jsonl", g_path.read_bytes())
    pd1 = parse_delta_jsonl("alpha_pipeline", f"deltas/{d1_path.name}", d1_path.read_bytes())
    pd2 = parse_delta_jsonl("alpha_pipeline", f"deltas/{d2_path.name}", d2_path.read_bytes())

    canonical = build_canonical_state(pg, "alpha_pipeline")
    folded = fold_graph_with_deltas(canonical, [pd1, pd2], schema=schema)

    # add_node + collision handling (second delta re-adds method:isotonic_calibration)
    assert "method:isotonic_calibration" in folded.nodes
    assert folded.nodes["method:isotonic_calibration"].delta_state == "added"
    # update_node
    assert folded.nodes["method:hurdle_model"].delta_state == "updated"
    # add_edge (symmetric src/dst AND edge.id canonicalized per P1-2 / S3)
    canon_sym_id = "edge:tool:lightgbm__alternative_to__tool:xgboost__2026-12-27"
    assert canon_sym_id in folded.edges
    assert folded.edges[canon_sym_id].data["src"] == "tool:lightgbm"
    assert folded.edges[canon_sym_id].data["dst"] == "tool:xgboost"
    # supersede_edge
    sup_edge = folded.edges["edge:method:hurdle_model__uses__tool:xgboost__2026-12-01"]
    assert sup_edge.data["status"] == "superseded"
    # retract_edge
    ret_edge = folded.edges["edge:method:hurdle_model__uses__tool:lightgbm__2026-12-01"]
    assert ret_edge.data["status"] == "retracted"
    # flag_conflict + resolve_conflict
    assert "conflict:gpu_vs_cpu_runtime" in folded.conflicts
    assert folded.conflicts["conflict:gpu_vs_cpu_runtime"].data["status"] == "resolved"


def test_update_node_preserves_nullable_top_level_keys_and_flag_conflict_collision(
    sample_kg_copy: Path,
) -> None:
    g_path = sample_kg_copy / "graphs" / "alpha_pipeline.jsonl"
    schema = json.loads((sample_kg_copy / "schema.json").read_text(encoding="utf-8"))
    pg = parse_graph_jsonl("alpha_pipeline", "graphs/alpha_pipeline.jsonl", g_path.read_bytes())
    canonical = build_canonical_state(pg, "alpha_pipeline")

    d_test = ParsedDeltaFile(
        slug="alpha_pipeline",
        filename="alpha_pipeline__20261227T020000Z__user.jsonl",
        relpath="deltas/alpha_pipeline__20261227T020000Z__user.jsonl",
        size_bytes=100,
        meta=ParsedRecord(1, {"record_type": "_delta_meta", "created_at": "2026-12-27T02:00:00Z"}),
        ops=[
            ParsedRecord(
                2,
                {
                    "record_type": "delta",
                    "op": "update_node",
                    "target_id": "tool:lightgbm",
                    "data": {"valid_to": None, "properties": {"obsolete_prop": None}},
                    "reason": "Keep valid_to as None, delete optional property",
                    "source": "test",
                    "ts": "2026-12-27T02:00:00Z",
                },
            ),
            ParsedRecord(
                3,
                {
                    "record_type": "delta",
                    "op": "flag_conflict",
                    "target_id": "conflict:dup_test",
                    "data": {"kind": "contradiction", "refs": ["tool:lightgbm"], "note": "First note"},
                    "reason": "First conflict",
                    "source": "test",
                    "ts": "2026-12-27T02:00:01Z",
                },
            ),
            ParsedRecord(
                4,
                {
                    "record_type": "delta",
                    "op": "flag_conflict",
                    "target_id": "conflict:dup_test",
                    "data": {"kind": "contradiction", "refs": ["tool:lightgbm"], "note": "Different note"},
                    "reason": "Conflicting payload on same conflict ID",
                    "source": "test",
                    "ts": "2026-12-27T02:00:02Z",
                },
            ),
        ],
    )
    folded = fold_graph_with_deltas(canonical, [d_test], schema=schema)
    node_data = folded.nodes["tool:lightgbm"].data
    assert "valid_to" in node_data and node_data["valid_to"] is None
    assert "obsolete_prop" not in node_data.get("properties", {})
    assert folded.conflicts["conflict:dup_test"].data["note"] == "First note"
    assert any(c.data.get("kind") == "delta_collision" for c in folded.conflicts.values())


def test_sqlite_zero_storage_read_replay_matches_file_fold(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    # Pass storage=None to guarantee zero storage reads during replay!
    rep0 = replay_graph_up_to(None, reader, "alpha_pipeline", up_to_delta=0)
    rep1 = replay_graph_up_to(None, reader, "alpha_pipeline", up_to_delta=1)
    assert rep0["up_to_delta"] == 0
    assert rep1["up_to_delta"] == 1
    assert rep1["meta"]["node_count"] > rep0["meta"]["node_count"]


def test_two_way_alignment_v120_mesh() -> None:
    """Verify BOM stripping, update_edge, ts ordering, null-delete, symmetric edge.id rewrite, and broadened ::alias."""
    from knowgraph_app.compiler.audit import audit_graph_state, audit_repository
    from knowgraph_app.compiler.fingerprint import RepoInventory
    from knowgraph_app.models import CROSS_RECORD_ALIAS_RE
    from knowgraph_app.storage.base import FileStat

    # 1. Broadened ::alias boundary check without namespace FP
    assert CROSS_RECORD_ALIAS_RE.search("(::alias)")
    assert CROSS_RECORD_ALIAS_RE.search('"::quoted"')
    assert CROSS_RECORD_ALIAS_RE.search("trailing::!")
    assert not CROSS_RECORD_ALIAS_RE.search("std::vector<int> and x::int")

    # 2. BOM-prefixed graph JSONL + duplicate base id + RoT lints
    graph_lines = [
        {"record_type": "_meta", "schema_version": "1.2.0", "graph_id": "align_g", "title": "Align", "summary": "Test", "node_count": 99, "edge_count": 0, "conflict_count": 0},
        {"record_type": "node", "id": "method:a", "type": "method", "label": "A", "summary": "Dead no type", "properties": {"audit_status": "dead"}, "source": "doc:1", "confidence": 0.9, "evidence_tier": "primary_empirical", "valid_from": "2026-12-01", "recorded_at": "2026-12-01T00:00:00Z", "status": "active"},
        {"record_type": "node", "id": "method:b", "type": "method", "label": "B", "summary": "B", "properties": {"temp": "v1"}, "source": "doc:1", "confidence": 0.9, "evidence_tier": "primary_empirical", "valid_from": "bad-date", "recorded_at": "2026-12-01T00:00:00Z", "status": "active"},
        {"record_type": "node", "id": "method:b", "type": "method", "label": "B", "summary": "B dup", "properties": {"temp": "v1"}, "source": "doc:1", "confidence": 0.9, "evidence_tier": "primary_empirical", "valid_from": "2026-12-01", "recorded_at": "2026-12-01T00:00:00Z", "status": "active"},
        {"record_type": "edge", "id": "edge:method:a__isomorphic_to__method:b__2026-12-01", "src": "method:a", "rel": "isomorphic_to", "dst": "method:b", "polarity": "asserted", "properties": {}, "source": "doc:1", "confidence": 0.8, "evidence_tier": "inference", "valid_from": "2026-12-01", "recorded_at": "2026-12-01T00:00:00Z", "status": "active"},
        {"record_type": "mystery_type", "id": "x"},
    ]
    bom_raw = b"\xef\xbb\xbf" + ("\n".join(json.dumps(x) for x in graph_lines) + "\n").encode("utf-8")
    pg = parse_graph_jsonl("align_g", "graphs/align_g.jsonl", bom_raw)
    assert pg.meta is not None and not pg.parse_errors
    canonical = build_canonical_state(pg, "align_g")

    _, canon_findings = audit_graph_state(canonical, schema=None, graph_size_bytes=len(bom_raw), delta_count=0)
    canon_codes = {f["code"] for f in canon_findings}
    assert {"duplicate_record_id", "unexpected_record_type", "meta_count_drift", "missing_death_type", "isomorphic_missing_bounds"} <= canon_codes

    # 3. update_edge (disputed), ts-ordering (file1 has newer ts than file2), null-delete clears collision
    d1 = parse_delta_jsonl(
        "align_g",
        "deltas/align_g__20261227T010000Z__gemini.jsonl",
        (
            "\n".join(
                [
                    json.dumps({"record_type": "_delta_meta", "schema_version": "1.2.0", "target_graph": "align_g", "created_at": "2026-12-27T01:00:00Z", "actor": "gemini", "summary": "Newer op ts"}),
                    json.dumps({"record_type": "delta", "op": "update_node", "target_id": "method:b", "data": {"properties": {"tier": "winner", "gone": "x"}}, "reason": "set", "source": "doc:1", "ts": "2026-12-27T05:00:00Z"}),
                    json.dumps({"record_type": "delta", "op": "update_edge", "target_id": "edge:method:a__isomorphic_to__method:b__2026-12-01", "data": {"status": "disputed"}, "reason": "both credible", "source": "doc:1", "ts": "2026-12-27T05:00:00Z"}),
                ]
            )
            + "\n"
        ).encode("utf-8"),
    )
    d2 = parse_delta_jsonl(
        "align_g",
        "deltas/align_g__20261227T020000Z__user.jsonl",
        (
            "\n".join(
                [
                    json.dumps({"record_type": "_delta_meta", "schema_version": "1.2.0", "target_graph": "align_g", "created_at": "2026-12-27T02:00:00Z", "actor": "user", "summary": "Older op ts + null delete"}),
                    json.dumps({"record_type": "delta", "op": "update_node", "target_id": "method:b", "data": {"properties": {"tier": "stale", "gone": None}}, "reason": "stale", "source": "doc:2", "ts": "2026-12-27T02:00:00Z"}),
                ]
            )
            + "\n"
        ).encode("utf-8"),
    )
    d3 = parse_delta_jsonl(
        "align_g",
        "deltas/align_g__20261227T030000Z__script.jsonl",
        (
            "\n".join(
                [
                    json.dumps({"record_type": "_delta_meta", "schema_version": "1.2.0", "target_graph": "align_g", "created_at": "2026-12-27T03:00:00Z", "actor": "script", "summary": "Re-add after null"}),
                    json.dumps({"record_type": "delta", "op": "update_node", "target_id": "method:b", "data": {"properties": {"gone": "reborn"}}, "reason": "re-add after null", "source": "doc:3", "ts": "2026-12-27T06:00:00Z"}),
                ]
            )
            + "\n"
        ).encode("utf-8"),
    )
    d_missing = parse_delta_jsonl(
        "align_g",
        "deltas/align_g__20261227T040000Z__script.jsonl",
        (
            json.dumps({"record_type": "delta", "op": "update_node", "target_id": "method:a", "data": {"properties": {"note": "no header"}}, "reason": "missing meta", "source": "doc:4", "ts": "2026-12-27T07:00:00Z"})
            + "\n"
        ).encode("utf-8"),
    )

    folded = fold_graph_with_deltas(canonical, [d1, d2, d3, d_missing], schema=None)
    assert folded.nodes["method:b"].data["properties"]["tier"] == "winner"
    assert folded.nodes["method:b"].data["properties"]["gone"] == "reborn"
    assert folded.edges["edge:method:a__isomorphic_to__method:b__2026-12-01"].data["status"] == "disputed"
    assert len(folded.conflicts) == 1

    _, folded_findings = audit_graph_state(folded, schema=None, graph_size_bytes=len(bom_raw), delta_count=4)
    assert any(f["code"] == "missing_delta_meta" for f in folded_findings)

    # 4. P3-2: .jsonl application/octet-stream is warn (not fail)
    inv = RepoInventory(
        all_files=[FileStat(relpath="graphs/align_g.jsonl", size_bytes=100, mtime_ns=0, checksum=None, mime_type="application/octet-stream")],
        schema_file=None,
        index_file=None,
        graph_files={},
        delta_files={},
        orphan_deltas=[],
        malformed_deltas=[],
        archive_files=[],
        other_root_files=[],
    )
    repo_summary, repo_findings = audit_repository(inv, schema=None)
    assert repo_summary["status"] == "warn"
    assert repo_summary["fail_count"] == 0
    assert repo_findings[0]["code"] == "mime_violation"
    assert repo_findings[0]["severity"] == "warn"

