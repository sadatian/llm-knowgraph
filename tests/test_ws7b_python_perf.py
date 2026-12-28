"""Unit tests for Phase 7B Python compiler, CacheReader, and analytics performance optimizations."""

from __future__ import annotations

import json
import subprocess
import sys
from collections import OrderedDict
from pathlib import Path
from unittest.mock import patch

from knowgraph_app._json import loads
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.compiler.projection import build_slim_projections
from knowgraph_app.engine.analytics import replay_graph_up_to
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.local_fs import LocalFSBackend


def _write_delta(root: Path, slug: str, ts: str, node_id: str, label: str) -> Path:
    dpath = root / "deltas" / f"{slug}__{ts}__user.jsonl"
    dpath.parent.mkdir(parents=True, exist_ok=True)
    dpath.write_text(
        json.dumps(
            {
                "record_type": "_delta_meta",
                "schema_version": "1.1.1",
                "target_graph": slug,
                "created_at": "2026-12-27T12:00:00Z",
                "actor": "user",
                "source_chat": "ws7b_test",
                "summary": f"Add {node_id}",
            }
        )
        + "\n"
        + json.dumps(
            {
                "record_type": "delta",
                "op": "add_node",
                "target_id": node_id,
                "data": {
                    "type": "compound",
                    "label": label,
                    "summary": f"Summary for {label}",
                    "source": "ws7b_test",
                    "confidence": 0.9,
                    "evidence_tier": "user_assertion",
                    "valid_from": "2026-12-27",
                    "status": "active",
                },
                "reason": "test",
                "source": "ws7b_test",
                "ts": "2026-12-27T12:00:00Z",
            }
        )
        + "\n",
        encoding="utf-8",
    )
    return dpath


def test_zero_delta_dedup_and_canonical_fallback(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()

    reader = CacheReader(cache_dir)
    manifest = reader.get_manifest()
    zd = manifest.get("zero_deltas")
    assert isinstance(zd, dict)
    assert zd.get("beta_chemistry") is True
    assert zd.get("alpha_pipeline") is False

    proj_dir = cache_dir / "projections"
    # beta_chemistry has 0 deltas -> no canonical projection files on disk
    assert not (proj_dir / "beta_chemistry__canonical.slim.json").exists()
    assert not (proj_dir / "beta_chemistry__canonical__hierarchical.slim.json").exists()
    assert not (proj_dir / "beta_chemistry__canonical__concentric.slim.json").exists()
    # alpha_pipeline has deltas -> canonical projection files exist
    assert (proj_dir / "alpha_pipeline__canonical.slim.json").is_file()

    # Reader seamlessly falls back to folded when mode="canonical" on zero-delta slug
    can_bytes = reader.get_skeleton_bytes("beta_chemistry", mode="canonical", layout="force")
    fold_bytes = reader.get_skeleton_bytes("beta_chemistry", mode="folded", layout="force")
    assert can_bytes is not None
    assert can_bytes == fold_bytes

    can_hier = reader.get_skeleton_bytes("beta_chemistry", mode="canonical", layout="hierarchical")
    assert can_hier is not None
    assert loads(can_hier)["layout"] == "hierarchical"

    # Transition 0 -> 1 -> 0 deltas cleans up stale canonical.* files
    dpath = _write_delta(sample_kg_copy, "beta_chemistry", "20261227T120000Z", "compound:temp", "Temp")
    builder.build()
    assert (proj_dir / "beta_chemistry__canonical.slim.json").is_file()
    reader.invalidate_memory_cache()
    assert reader.get_manifest()["zero_deltas"]["beta_chemistry"] is False

    dpath.unlink()
    builder.build()
    assert not (proj_dir / "beta_chemistry__canonical.slim.json").exists()
    reader.invalidate_memory_cache()
    assert reader.get_manifest()["zero_deltas"]["beta_chemistry"] is True


def test_compact_secondary_layouts_and_hydration(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()

    proj_dir = cache_dir / "projections"
    force_raw = loads((proj_dir / "alpha_pipeline__folded.slim.json").read_bytes())
    hier_raw = loads((proj_dir / "alpha_pipeline__folded__hierarchical.slim.json").read_bytes())
    conc_raw = loads((proj_dir / "alpha_pipeline__folded__concentric.slim.json").read_bytes())

    # On-disk force is full skeleton; secondary layouts are compact {id: [x, y]} coord maps
    assert "nodes" in force_raw and "edges" in force_raw and "meta" in force_raw
    assert "nodes" not in hier_raw and "nodes" not in conc_raw
    sample_nid = force_raw["nodes"][0]["id"]
    assert isinstance(hier_raw[sample_nid], list) and len(hier_raw[sample_nid]) == 2
    assert isinstance(conc_raw[sample_nid], list) and len(conc_raw[sample_nid]) == 2

    # CacheReader hydrates secondary layouts back to full skeleton API contract
    reader = CacheReader(cache_dir)
    hier_hydrated = loads(reader.get_skeleton_bytes("alpha_pipeline", mode="folded", layout="hierarchical"))
    assert hier_hydrated["layout"] == "hierarchical"
    assert hier_hydrated["meta"] == force_raw["meta"]
    assert hier_hydrated["edges"] == force_raw["edges"]
    assert len(hier_hydrated["nodes"]) == len(force_raw["nodes"])
    for n in hier_hydrated["nodes"]:
        assert [n["x"], n["y"]] == hier_raw[n["id"]]

    conc_pre, enc = reader.get_skeleton_precompressed("alpha_pipeline", mode="folded", layout="concentric")
    assert conc_pre is not None and enc is None
    conc_hydrated = loads(conc_pre)
    assert conc_hydrated["layout"] == "concentric"
    assert len(conc_hydrated["nodes"]) == len(force_raw["nodes"])


def test_lru_byte_budget_and_item_cap_and_mmap(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    assert isinstance(reader._artifact_cache, OrderedDict)
    assert reader._MAX_MEM_BYTES == 16 * 1024 * 1024

    # Verify SQLite PRAGMA mmap_size lowered to 32 MB
    mmap_val = reader._conn().execute("PRAGMA mmap_size").fetchone()[0]
    assert mmap_val == 33554432

    # Exercise byte-budget LRU eviction using a temporary smaller budget
    orig_budget = reader._MAX_MEM_BYTES
    reader._MAX_MEM_BYTES = 100
    try:
        with reader._mem_lock:
            reader._put_cached_locked("a", b"x" * 40)
            reader._put_cached_locked("b", b"y" * 40)
            reader._put_cached_locked("c", b"z" * 40)
            # "a" must have been evicted to stay within 100 bytes
            assert "a" not in reader._artifact_cache
            assert "b" in reader._artifact_cache and "c" in reader._artifact_cache
            assert reader._artifact_cache_bytes == 80
            # Oversized single entry must not be stored
            reader._put_cached_locked("huge", b"h" * 200)
            assert "huge" not in reader._artifact_cache
            assert reader._artifact_cache_bytes == 80
    finally:
        reader._MAX_MEM_BYTES = orig_budget
        reader.invalidate_memory_cache()
    assert reader._artifact_cache_bytes == 0


def test_manifest_stat_throttling(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    stat_calls = 0
    orig_stat = Path.stat

    def counting_stat(self: Path, *args, **kwargs):
        nonlocal stat_calls
        if self.name == "manifest.json":
            stat_calls += 1
        return orig_stat(self, *args, **kwargs)

    with patch.object(Path, "stat", counting_stat):
        reader.get_manifest()
        assert stat_calls == 1
        # Within 1.0s TTL window, repeated calls must not re-stat manifest.json
        reader.get_manifest()
        reader.get_manifest()
        assert stat_calls == 1
        # Explicit invalidate_memory_cache resets throttle timer immediately
        reader.invalidate_memory_cache()
        reader.get_manifest()
        assert stat_calls == 2


def test_list_records_fts_escaping_and_include_record(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    # Normal FTS query works
    res = reader.list_records("alpha_pipeline", mode="folded", q="pipeline")
    assert isinstance(res["total"], int)

    # Special FTS5 characters must never crash SQLite FTS5
    for tricky in ['foo-bar', 'type:concept', '"unclosed', 'alpha*', '(a OR b)', '---:::"""***']:
        out = reader.list_records("alpha_pipeline", mode="folded", q=tricky)
        assert isinstance(out["items"], list)

    # include_record=False omits "record" key while keeping metadata
    slim = reader.list_records("alpha_pipeline", mode="folded", include_record=False, limit=5)
    assert len(slim["items"]) > 0
    for item in slim["items"]:
        assert "record" not in item
        assert "record_id" in item
        assert "label" in item

    # include_record=True (default) keeps "record" key
    full = reader.list_records("alpha_pipeline", mode="folded", include_record=True, limit=5)
    assert len(full["items"]) > 0
    assert "record" in full["items"][0]


def test_numpy_is_lazy_imported_in_layout() -> None:
    code = (
        "import sys; "
        "import knowgraph_app.compiler.layout; "
        "assert 'numpy' not in sys.modules, 'numpy should not be imported at layout import time'"
    )
    proc = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, check=False)
    assert proc.returncode == 0, f"Unexpected stderr: {proc.stderr}"


def test_replay_uses_single_force_layout_and_anchors_surviving_nodes(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    precomp = loads(reader.get_skeleton_bytes("alpha_pipeline", mode="folded", layout="force"))
    precomp_coords = {n["id"]: (n["x"], n["y"]) for n in precomp["nodes"]}

    captured_layouts: list[tuple[str, ...] | None] = []
    from knowgraph_app.compiler import projection as proj_mod

    orig_compute = proj_mod.compute_graph_layouts

    def spy_compute(*args, **kwargs):
        captured_layouts.append(kwargs.get("layouts"))
        return orig_compute(*args, **kwargs)

    with patch.object(proj_mod, "compute_graph_layouts", side_effect=spy_compute):
        replayed = replay_graph_up_to(
            storage, reader, "alpha_pipeline", up_to_delta=0, layout_engine="scipy"
        )

    assert captured_layouts == [("force",)]
    assert replayed["layout"] == "force"
    # Every surviving node must stay pinned to its precomputed coordinate
    for n in replayed["nodes"]:
        if n["id"] in precomp_coords:
            assert (n["x"], n["y"]) == precomp_coords[n["id"]]


def test_build_slim_projections_respects_layouts_filter(sample_kg_copy: Path) -> None:
    from knowgraph_app.compiler.fold import build_canonical_state
    from knowgraph_app.compiler.loader import parse_graph_jsonl

    gpath = sample_kg_copy / "graphs" / "beta_chemistry.jsonl"
    pg = parse_graph_jsonl("beta_chemistry", "graphs/beta_chemistry.jsonl", gpath.read_bytes())
    state = build_canonical_state(pg, "beta_chemistry")
    projs = build_slim_projections(state, schema=None, layout_engine="scipy", layouts=("force",))
    assert list(projs.keys()) == ["force"]
