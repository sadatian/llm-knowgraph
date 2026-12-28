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


def test_audit_skill_md_alignment_checks() -> None:
    """Verify SKILL.md v2.1.0 alignment checks: open_questions, xrefs format, _delta_meta.summary."""
    from knowgraph_app.compiler.fold import fold_graph_with_deltas
    from knowgraph_app.compiler.loader import parse_delta_jsonl

    lines = [
        {
            "record_type": "_meta",
            "schema_version": "1.1.1",
            "graph_id": "skill_align",
            "title": "Skill Alignment Test",
            "domain": "testing",
            "summary": "Compact summary",
            "node_count": 1,
            "edge_count": 0,
            "conflict_count": 0,
            "open_questions": [
                "Check ::forbidden_alias in open question",
                "x" * 245,
            ],
            "created_at": "2026-12-28T00:00:00Z",
            "updated_at": "2026-12-28T00:00:00Z",
        },
        {
            "record_type": "node",
            "id": "concept:alpha",
            "type": "concept",
            "label": "Alpha",
            "summary": "Valid compact node summary",
            "aliases": [],
            "properties": {
                "xrefs": [
                    "xref:other_graph:tool:valid_node",
                    "xref:bad_format",
                ]
            },
            "source": "doc:skill",
            "confidence": 0.9,
            "evidence_tier": "primary_empirical",
            "valid_from": "2026-12-28",
            "recorded_at": "2026-12-28T00:00:00Z",
            "status": "active",
        },
    ]
    raw = ("\n".join(json.dumps(x) for x in lines) + "\n").encode("utf-8")
    pg = parse_graph_jsonl("skill_align", "graphs/skill_align.jsonl", raw)
    canonical = build_canonical_state(pg, "skill_align")

    delta_raw = (
        json.dumps(
            {
                "record_type": "_delta_meta",
                "schema_version": "1.1.1",
                "target_graph": "skill_align",
                "created_at": "2026-12-28T01:00:00Z",
                "actor": "gemini",
                "source_chat": "chat:test",
                "summary": "Delta w/ ::bad_alias " + ("y" * 180),
            }
        )
        + "\n"
    ).encode("utf-8")
    pd = parse_delta_jsonl("skill_align", "deltas/skill_align__20261228T010000Z__gemini.jsonl", delta_raw)
    folded = fold_graph_with_deltas(canonical, [pd], schema=None)

    summary, findings = audit_graph_state(folded, schema=None, graph_size_bytes=len(raw), delta_count=1)
    assert summary["status"] == "fail"

    assert any(
        f["code"] == "cross_record_alias" and f["target_id"] == "_meta" and "open_questions[0]" in f["message"]
        for f in findings
    )
    assert any(
        f["code"] == "char_cap_exceeded" and f["target_id"] == "_meta" and "open_questions[1]" in f["message"]
        for f in findings
    )
    assert any(
        f["code"] == "invalid_xref_format" and f["target_id"] == "concept:alpha" and "xref:bad_format" in f["message"]
        for f in findings
    )
    assert any(
        f["code"] == "cross_record_alias" and f["target_id"] == "_delta_meta"
        for f in findings
    )
    assert any(
        f["code"] == "char_cap_exceeded" and f["target_id"] == "_delta_meta"
        for f in findings
    )

