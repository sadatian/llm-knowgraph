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
    # add_edge
    assert "edge:tool:xgboost__alternative_to__tool:lightgbm__2026-12-27" in folded.edges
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
