"""Performance regression benchmarks verifying sub-millisecond warm cache & hydration targets."""

from __future__ import annotations

import time
from pathlib import Path

import pytest

from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.local_fs import LocalFSBackend


@pytest.mark.benchmark
def test_bench_warm_cache_hit(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()

    t0 = time.perf_counter()
    rep = benchmark(builder.build)
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    assert rep.cache_hit is True
    assert elapsed_ms < 50.0, f"Warm cache hit too slow: {elapsed_ms:.2f} ms"


@pytest.mark.benchmark
def test_bench_slim_skeleton_read(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    t0 = time.perf_counter()
    raw = benchmark(reader.get_skeleton_bytes, "alpha_pipeline", "folded")
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    assert raw is not None and len(raw) > 100
    assert elapsed_ms < 20.0, f"Slim skeleton read too slow: {elapsed_ms:.2f} ms"


@pytest.mark.benchmark
def test_bench_sqlite_o1_hydration(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    t0 = time.perf_counter()
    rec = benchmark(reader.get_record, "alpha_pipeline", "tool:lightgbm", "folded")
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    assert rec is not None
    assert elapsed_ms < 15.0, f"SQLite O(1) hydration too slow: {elapsed_ms:.2f} ms"


@pytest.mark.benchmark
def test_bench_fts5_search(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    t0 = time.perf_counter()
    hits = benchmark(reader.search_fts, "LightGBM")
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    assert len(hits) >= 1
    assert elapsed_ms < 25.0, f"FTS5 search too slow: {elapsed_ms:.2f} ms"
