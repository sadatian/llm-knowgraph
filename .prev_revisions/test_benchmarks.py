"""Latency regression benchmarks (pytest-benchmark)."""

from __future__ import annotations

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

    report = benchmark(builder.build)
    assert report.cache_hit is True


@pytest.mark.benchmark
def test_bench_slim_skeleton_read(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    raw = benchmark(reader.get_skeleton_bytes, "alpha_pipeline", "folded")
    assert raw is not None


@pytest.mark.benchmark
def test_bench_sqlite_o1_hydration(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    rec = benchmark(reader.get_record, "alpha_pipeline", "method:hurdle_model", "folded")
    assert rec is not None


@pytest.mark.benchmark
def test_bench_fts5_search(benchmark, sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    hits = benchmark(reader.search_fts, "tripeptide")
    assert len(hits) >= 1
