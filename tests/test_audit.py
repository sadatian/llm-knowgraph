"""Tests for Section 7 hygiene auditor, Pydantic validation, enum checks, and namespace non-FP."""

from __future__ import annotations

import json
from pathlib import Path

from knowgraph_app.compiler.audit import audit_graph_state
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.compiler.fold import build_canonical_state
from knowgraph_app.compiler.loader import parse_graph_jsonl
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.local_fs import LocalFSBackend


def test_section7_audit_catches_all_intentional_faults(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    beta = reader.get_audit(slug="beta_chemistry", mode="folded")
    codes = {f["code"] for f in beta["findings"]}
    assert "orphan_node" in codes
    assert "non_canonical_symmetric_edge" in codes
    assert "related_to_missing_detail" in codes
    assert "cross_record_alias" in codes
    assert "char_cap_exceeded" in codes
    assert beta["summary"]["status"] == "fail"

    overall = reader.get_audit(slug=None, mode="folded")
    assert overall["fail_count"] >= 3


def test_audit_pydantic_enums_and_non_fp_namespaces() -> None:
    lines = [
        {
            "record_type": "_meta",
            "schema_version": "1.1.1",
            "graph_id": "ns_test",
            "title": "Namespace Test",
            "domain": "systems",
            "summary": "Uses std::vector and x::int casts cleanly w/o alias FP",
            "node_count": 2,
            "edge_count": 1,
            "conflict_count": 1,
            "created_at": "2026-12-27T00:00:00Z",
            "updated_at": "2026-12-27T00:00:00Z",
        },
        {
            "record_type": "node",
            "id": "tool:cpp_vec",
            "type": "tool",
            "label": "std::vector",
            "summary": "C++ std::vector<int> container; SQL cast x::int is valid",
            "aliases": [],
            "properties": {},
            "source": "doc:cpp",
            "confidence": 0.95,
            "evidence_tier": "primary_empirical",
            "valid_from": "2026-12-27",
            "recorded_at": "2026-12-27T00:00:00Z",
            "status": "active",
        },
        {
            "record_type": "node",
            "id": "tool:bad_conf",
            "type": "tool",
            "label": "Bad Confidence",
            "summary": "Has invalid confidence > 1.0",
            "aliases": [],
            "properties": {},
            "source": "doc:bad",
            "confidence": 1.5,
            "evidence_tier": "invalid_tier",
            "valid_from": "2026-12-27",
            "recorded_at": "2026-12-27T00:00:00Z",
            "status": "bogus_status",
        },
        {
            "record_type": "edge",
            "id": "edge:tool:cpp_vec__uses__tool:bad_conf__2026-12-27",
            "src": "tool:cpp_vec",
            "dst": "tool:bad_conf",
            "rel": "uses",
            "polarity": "maybe",
            "properties": {},
            "source": "doc:cpp",
            "confidence": 0.8,
            "evidence_tier": "primary_empirical",
            "valid_from": "2026-12-27",
            "recorded_at": "2026-12-27T00:00:00Z",
            "status": "active",
        },
        {
            "record_type": "conflict",
            "id": "conflict:alias_in_note",
            "kind": "contradiction",
            "refs": ["tool:cpp_vec"],
            "note": "See ::alias shorthand which is forbidden",
            "source": "doc:cpp",
            "status": "open",
            "created_at": "2026-12-27T00:00:00Z",
        },
    ]
    raw = ("\n".join(json.dumps(x) for x in lines) + "\n").encode("utf-8")
    pg = parse_graph_jsonl("ns_test", "graphs/ns_test.jsonl", raw)
    state = build_canonical_state(pg, "ns_test")
    summary, findings = audit_graph_state(state, schema=None, graph_size_bytes=len(raw), delta_count=0)

    alias_targets = {f["target_id"] for f in findings if f["code"] == "cross_record_alias"}
    assert "_meta" not in alias_targets
    assert "tool:cpp_vec" not in alias_targets
    assert "conflict:alias_in_note" in alias_targets

    codes = {f["code"] for f in findings}
    assert "schema_validation_error" in codes
    assert "invalid_enum_value" in codes
    assert summary["status"] == "fail"
