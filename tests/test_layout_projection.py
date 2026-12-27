"""Tests for deterministic pre-computed per-layout coordinates, compact slim projections, and large-graph chunking."""

from __future__ import annotations

import math
from pathlib import Path

from knowgraph_app._json import loads
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.compiler.layout import compute_graph_layouts
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.local_fs import LocalFSBackend


def test_preset_coordinates_are_finite_and_deterministic(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()

    reader = CacheReader(cache_dir)
    skels_run1: dict[str, dict] = {}
    for layout in ("force", "hierarchical", "concentric"):
        raw = reader.get_skeleton_bytes("alpha_pipeline", mode="folded", layout=layout)
        assert raw is not None
        skel = loads(raw)
        assert skel["layout"] == layout
        assert len(skel["nodes"]) >= 3
        for node in skel["nodes"]:
            assert isinstance(node["x"], (int, float)) and math.isfinite(node["x"])
            assert isinstance(node["y"], (int, float)) and math.isfinite(node["y"])
        skels_run1[layout] = skel

    # Force rebuild must produce identical deterministic coordinates
    builder.build(force=True)
    for layout in ("force", "hierarchical", "concentric"):
        skel2 = loads(reader.get_skeleton_bytes("alpha_pipeline", mode="folded", layout=layout))
        assert skel2["nodes"] == skels_run1[layout]["nodes"]

    # Overview supergraph clusters must have finite x/y coordinates
    ov = loads(reader.get_overview_bytes())
    assert ov["graph_count"] == 2
    assert len(ov["clusters"]) == 2
    for n in ov["nodes"]:
        assert math.isfinite(n["x"]) and math.isfinite(n["y"])


def test_slim_projection_size_reduction_and_large_graph_chunked_layout(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    raw_bytes = (
        (sample_kg_copy / "graphs" / "alpha_pipeline.jsonl").stat().st_size
        + sum(p.stat().st_size for p in (sample_kg_copy / "deltas").glob("alpha_pipeline__*.jsonl"))
    )
    slim_bytes = len(reader.get_skeleton_bytes("alpha_pipeline", mode="folded", layout="force"))
    gz_bytes = (cache_dir / "projections" / "alpha_pipeline__folded.slim.json.gz").stat().st_size
    assert slim_bytes < raw_bytes * 0.55, f"Expected slim projection much smaller than raw ({slim_bytes} vs {raw_bytes})"
    assert gz_bytes < raw_bytes * 0.25

    # Verify chunked repulsion path for n > 512 completes with finite coordinates
    node_ids = [f"concept:n_{i}" for i in range(560)]
    edges = [(node_ids[i], node_ids[(i + 1) % len(node_ids)]) for i in range(len(node_ids))]
    layouts = compute_graph_layouts(node_ids, edges, engine="scipy")
    assert len(layouts["force"]) == 560
    sample_pt = layouts["force"]["concept:n_0"]
    assert math.isfinite(sample_pt["x"]) and math.isfinite(sample_pt["y"])
