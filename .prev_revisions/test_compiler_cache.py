"""Tests for AOT manifest caching, zero-read cache hits, incremental dirty-slug rebuilds, and RULE_TRUTH."""

from __future__ import annotations

import time
from pathlib import Path

from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.storage.local_fs import LocalFSBackend


class CountingStorage(LocalFSBackend):
    """Wraps LocalFSBackend and counts read_bytes calls to verify 0-read cache hits."""

    def __init__(self, root: Path) -> None:
        super().__init__(root)
        self.read_calls: list[str] = []

    def read_bytes(self, relpath: str) -> bytes:
        self.read_calls.append(relpath)
        return super().read_bytes(relpath)


def test_full_cache_hit_performs_zero_reads(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = CountingStorage(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")

    rep1 = builder.build()
    assert rep1.cache_hit is False
    assert rep1.full_rebuild is True
    assert set(rep1.dirty_slugs) == {"alpha_pipeline", "beta_chemistry"}
    assert len(storage.read_calls) > 0

    storage.read_calls.clear()
    rep2 = builder.build()
    assert rep2.cache_hit is True
    assert rep2.dirty_slugs == []
    assert storage.read_calls == [], f"Expected 0 file reads on cache hit, got {storage.read_calls}"


def test_incremental_dirty_slug_rebuild_ignores_stale_index(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    """RULE_TRUTH: Adding a delta without touching index.json must recompile ONLY that slug."""
    storage = CountingStorage(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()
    storage.read_calls.clear()

    # Wait 10ms and add a new delta to beta_chemistry WITHOUT modifying index.json
    time.sleep(0.01)
    new_delta = sample_kg_copy / "deltas" / "beta_chemistry__20261227T090000Z__user.jsonl"
    new_delta.write_text(
        '{"record_type":"_delta_meta","schema_version":"1.1.1","target_graph":"beta_chemistry","created_at":"2026-12-27T09:00:00Z","actor":"user","source_chat":"test","summary":"Touch beta"}\n'
        '{"record_type":"delta","op":"update_node","target_id":"compound:ahk_cu","data":{"properties":{"conc_pct":0.5}},"reason":"Set 0.5% concentration","source":"user:test","ts":"2026-12-27T09:00:00Z"}\n',
        encoding="utf-8",
    )

    rep = builder.build()
    assert rep.cache_hit is False
    assert rep.full_rebuild is False
    assert rep.dirty_slugs == ["beta_chemistry"]
    # alpha_pipeline must NOT have been re-read
    assert not any("alpha_pipeline" in p for p in storage.read_calls)
    assert any("beta_chemistry" in p for p in storage.read_calls)


def test_force_rebuild_recreates_all_artifacts(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = CountingStorage(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()
    storage.read_calls.clear()

    rep = builder.build(force=True)
    assert rep.cache_hit is False
    assert rep.full_rebuild is True
    assert set(rep.dirty_slugs) == {"alpha_pipeline", "beta_chemistry"}
    assert (cache_dir / "manifest.json").is_file()
    assert (cache_dir / "store.sqlite").is_file()
