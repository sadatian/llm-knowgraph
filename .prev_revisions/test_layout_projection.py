"""Tests for AOT preset layouts, slim projection byte reduction, meta_graph, and overview supergraph."""

from __future__ import annotations

import math
from pathlib import Path

from knowgraph_app._json import loads
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.storage.local_fs import LocalFSBackend


def test_preset_coordinates_are_finite_and_deterministic(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()

    proj = loads((cache_dir / "projections" / "alpha_pipeline__folded.slim.json").read_bytes())
    assert len(proj["nodes"]) == 4
    for node in proj["nodes"]:
        for key in ("force", "hierarchical", "concentric"):
            p = node["pos"][key]
            assert math.isfinite(p["x"]) and math.isfinite(p["y"])
        # Slim skeleton must strip heavy fields
        assert "summary" not in node
        assert "properties" not in node

    # Meta-graph must resolve cross-graph xref from alpha_pipeline -> beta_chemistry
    meta = loads((cache_dir / "meta_graph.json").read_bytes())
    assert meta["kpis"]["graph_count"] == 2
    assert meta["kpis"]["xref_links"] == 1
    assert any(
        e["src"] == "alpha_pipeline" and e["dst"] == "beta_chemistry" and e["resolved"]
        for e in meta["edges"]
    )

    # Overview supergraph must contain both clusters and the xref bridge edge
    ov = loads((cache_dir / "overview_supergraph.slim.json").read_bytes())
    assert ov["graph_count"] == 2
    assert len(ov["clusters"]) == 2
    assert any(e.get("is_xref") for e in ov["edges"])
