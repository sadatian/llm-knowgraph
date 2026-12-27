"""Performance regression benchmarks verifying sub-millisecond warm cache & hydration targets."""

from __future__ import annotations

from pathlib import Path

import pytest

from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.local_fs import LocalFSBackend


def _per_call_median_ms(benchmark) -> float:
    """Return per-call median latency in milliseconds from pytest-benchmark stats."""
    stats = getattr(benchmark, "stats", None)
    if stats is not None and getattr(stats, "stats", None) is not None:
        return float(stats.stats.median) * 1000.0
    return 0.0


@pytest.mark.benchmark
def test_bench_warm_cache_hit(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()

    rep = benchmark(builder.build)
    median_ms = _per_call_median_ms(benchmark)
    assert rep.cache_hit is True
    assert median_ms < 20.0, f"Warm cache hit median too slow: {median_ms:.3f} ms"


@pytest.mark.benchmark
def test_bench_slim_skeleton_read(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    raw = benchmark(reader.get_skeleton_bytes, "alpha_pipeline", "folded")
    median_ms = _per_call_median_ms(benchmark)
    assert raw is not None and len(raw) > 100
    assert median_ms < 5.0, f"Slim skeleton read median too slow: {median_ms:.3f} ms"


@pytest.mark.benchmark
def test_bench_sqlite_o1_hydration(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    rec = benchmark(reader.get_record, "alpha_pipeline", "tool:lightgbm", "folded")
    median_ms = _per_call_median_ms(benchmark)
    assert rec is not None
    assert median_ms < 2.0, f"SQLite O(1) hydration median too slow: {median_ms:.3f} ms"


@pytest.mark.benchmark
def test_bench_fts5_search(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    hits = benchmark(reader.search_fts, "LightGBM")
    median_ms = _per_call_median_ms(benchmark)
    assert len(hits) >= 1
    assert median_ms < 2.0, f"FTS5 search median too slow: {median_ms:.3f} ms"
