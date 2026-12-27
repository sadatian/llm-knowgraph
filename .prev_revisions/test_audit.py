"""Tests for Section 7 hygiene audit checks and click-to-focus provenance accuracy."""

from __future__ import annotations

from pathlib import Path

from knowgraph_app.compiler.builder import CompilerBuilder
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
    assert "char_cap_exceeded" in codes
    assert "cross_record_alias" in codes
    assert beta["summary"]["status"] == "fail"

    # Verify click-to-focus origin_line accuracy on orphan node
    orphan = next(f for f in beta["findings"] if f["code"] == "orphan_node")
    assert orphan["target_id"] == "concept:orphan_concept"
    assert orphan["origin_file"] == "graphs/beta_chemistry.jsonl"
    assert orphan["origin_line"] == 4

    # Verify alpha_pipeline detects index_drift (folded has 4 nodes vs index 3)
    alpha = reader.get_audit(slug="alpha_pipeline", mode="folded")
    alpha_codes = {f["code"] for f in alpha["findings"]}
    assert "index_drift" in alpha_codes
    assert "open_conflict" in alpha_codes  # synthetic delta_collision is open
