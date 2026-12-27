"""Tests for deterministic Section 6 delta fold covering all 7 ops and collision semantics."""

from __future__ import annotations

from pathlib import Path

from knowgraph_app.compiler.fold import build_canonical_state, fold_graph_with_deltas
from knowgraph_app.compiler.loader import parse_delta_jsonl, parse_graph_jsonl, parse_json_bytes


def test_all_seven_delta_ops_and_collision_semantics(sample_kg_copy: Path) -> None:
    schema, err = parse_json_bytes((sample_kg_copy / "schema.json").read_bytes(), "schema.json")
    assert err is None and schema is not None

    gpath = sample_kg_copy / "graphs" / "alpha_pipeline.jsonl"
    parsed_graph = parse_graph_jsonl("alpha_pipeline", "graphs/alpha_pipeline.jsonl", gpath.read_bytes())
    canonical = build_canonical_state(parsed_graph, "alpha_pipeline")

    assert len(canonical.nodes) == 3
    assert len(canonical.edges) == 2
    assert len(canonical.conflicts) == 0

    delta_paths = sorted((sample_kg_copy / "deltas").glob("alpha_pipeline__*.jsonl"))
    parsed_deltas = [
        parse_delta_jsonl("alpha_pipeline", f"deltas/{p.name}", p.read_bytes())
        for p in delta_paths
    ]
    folded = fold_graph_with_deltas(canonical, parsed_deltas, schema=schema)

    # 1. add_node + idempotent exact duplicate noop
    assert "method:isotonic_calibration" in folded.nodes
    assert len(folded.nodes) == 4
    d2_add_log = folded.processed_deltas[1].ops[0]
    assert d2_add_log.outcome == "noop_duplicate"

    # 2. update_node: deep-merge properties, set-union aliases, null-delete temp_flag
    hurdle = folded.nodes["method:hurdle_model"].data
    assert hurdle["properties"]["external_ids"]["version"] == "1.0"
    assert hurdle["properties"]["external_ids"]["repo"] == "github:example/hurdle"
    assert "temp_flag" not in hurdle["properties"]
    assert hurdle["properties"]["batch_size"] == 4096
    assert set(hurdle["aliases"]) == {"hurdle", "two-stage hurdle"}

    # 3. add_edge with symmetric src > dst auto-canonicalized to src < dst
    sym_edge = folded.edges["edge:tool:xgboost__alternative_to__tool:lightgbm__2026-12-27"].data
    assert sym_edge["src"] == "tool:lightgbm"
    assert sym_edge["dst"] == "tool:xgboost"

    # 4. supersede_edge
    sup_edge = folded.edges["edge:method:hurdle_model__uses__tool:xgboost__2026-12-01"].data
    assert sup_edge["status"] == "superseded"
    assert sup_edge["valid_to"] == "2026-12-27"
    assert sup_edge["superseded_by"] == "edge:method:hurdle_model__uses__tool:xgboost__2026-12-27"

    # 5. retract_edge
    ret_edge = folded.edges["edge:method:hurdle_model__uses__tool:lightgbm__2026-12-01"].data
    assert ret_edge["status"] == "retracted"
    assert "removed" in ret_edge["properties"]["retraction_reason"]

    # 6. flag_conflict + resolve_conflict
    conf = folded.conflicts["conflict:gpu_vs_cpu_runtime"].data
    assert conf["status"] == "resolved"
    assert conf["resolved_by"] == "user:review"

    # 7. Uncompacted cross-delta update_node collision on tool:xgboost.properties.role
    xgb = folded.nodes["tool:xgboost"].data
    assert xgb["properties"]["role"] == "prod_gpu_primary"  # kept latest by ts
    collision_conflicts = [
        c.data for c in folded.conflicts.values() if c.data.get("kind") == "delta_collision"
    ]
    assert len(collision_conflicts) == 1
    assert "tool:xgboost" in collision_conflicts[0]["refs"]
