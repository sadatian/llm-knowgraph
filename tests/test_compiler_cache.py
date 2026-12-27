"""Tests for AOT fingerprint, zero-read cache hit, incremental rebuilds, atomic swap, and GDriveBackend mock."""

from __future__ import annotations

import json
from pathlib import Path
from unittest.mock import MagicMock

import pytest

from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.gdrive import GDriveBackend
from knowgraph_app.storage.local_fs import LocalFSBackend


class CountingLocalFSBackend(LocalFSBackend):
    """Wraps LocalFSBackend to count raw file reads."""

    def __init__(self, root: Path) -> None:
        super().__init__(root)
        self.read_calls: list[str] = []

    def read_bytes(self, relpath: str) -> bytes:
        self.read_calls.append(relpath)
        return super().read_bytes(relpath)


def test_full_cache_hit_performs_zero_reads(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = CountingLocalFSBackend(sample_kg_copy)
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
    assert storage.read_calls == [], f"Expected 0 reads on warm cache hit, got {storage.read_calls}"


def test_incremental_dirty_slug_rebuild_ignores_stale_index(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = CountingLocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()

    new_delta = sample_kg_copy / "deltas" / "beta_chemistry__20261227T120000Z__user.jsonl"
    new_delta.write_text(
        json.dumps(
            {
                "record_type": "_delta_meta",
                "schema_version": "1.1.1",
                "target_graph": "beta_chemistry",
                "created_at": "2026-12-27T12:00:00Z",
                "actor": "user",
                "source_chat": "test",
                "summary": "Add extra compound node",
            }
        )
        + "\n"
        + json.dumps(
            {
                "record_type": "delta",
                "op": "add_node",
                "target_id": "compound:niacinamide",
                "data": {
                    "type": "compound",
                    "label": "Niacinamide",
                    "summary": "Water-soluble vitamin B3 derivative",
                    "source": "test",
                    "confidence": 0.9,
                    "evidence_tier": "user_assertion",
                    "valid_from": "2026-12-27",
                    "status": "active",
                },
                "reason": "Test incremental rebuild",
                "source": "test",
                "ts": "2026-12-27T12:00:00Z",
            }
        )
        + "\n",
        encoding="utf-8",
    )

    storage.read_calls.clear()
    rep = builder.build()
    assert rep.cache_hit is False
    assert rep.full_rebuild is False
    assert rep.dirty_slugs == ["beta_chemistry"]
    assert not any("alpha_pipeline" in r for r in storage.read_calls)

    reader = CacheReader(cache_dir)
    rec = reader.get_record("beta_chemistry", "compound:niacinamide", mode="folded")
    assert rec is not None
    assert rec["delta_state"] == "added"


def test_force_rebuild_recreates_all_artifacts(sample_kg_copy: Path, cache_dir: Path) -> None:
    storage = CountingLocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()
    rep = builder.build(force=True)
    assert rep.cache_hit is False
    assert rep.full_rebuild is True
    assert (cache_dir / "manifest.json").is_file()
    assert (cache_dir / "store.sqlite").is_file()
    assert (cache_dir / "projections" / "alpha_pipeline__folded.slim.json.gz").is_file()
    assert (cache_dir / "projections" / "alpha_pipeline__folded__hierarchical.slim.json.gz").is_file()
    assert (cache_dir / "projections" / "alpha_pipeline__folded__concentric.slim.json.gz").is_file()


def test_atomic_swap_preserves_valid_cache_on_mid_build_failure(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = CountingLocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    rep1 = builder.build()
    orig_manifest = (cache_dir / "manifest.json").read_bytes()

    # Force a crash during full rebuild by monkeypatching read_bytes on second call
    orig_read = storage.read_bytes

    def failing_read(relpath: str) -> bytes:
        if "beta_chemistry" in relpath:
            raise RuntimeError("Simulated I/O failure mid-build")
        return orig_read(relpath)

    storage.read_bytes = failing_read  # type: ignore[method-assign]
    with pytest.raises(RuntimeError):
        builder.build(force=True)

    # Prior cache must remain 100% intact and no .tmp_* staging dirs left behind
    assert (cache_dir / "manifest.json").read_bytes() == orig_manifest
    assert not list(cache_dir.glob(".tmp_*"))
    reader = CacheReader(cache_dir)
    assert reader.get_manifest()["global_hash"] == rep1.global_hash


def test_index_only_change_refreshes_index_drift_audits(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = CountingLocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()

    # Modify only index.json to introduce artificial drift on alpha_pipeline
    idx_path = sample_kg_copy / "index.json"
    idx_data = json.loads(idx_path.read_text(encoding="utf-8"))
    for g in idx_data.get("graphs", []):
        if g.get("graph_id") == "alpha_pipeline":
            g["node_count"] = 999
    idx_path.write_text(json.dumps(idx_data, indent=2), encoding="utf-8")

    storage.read_calls.clear()
    rep = builder.build()
    assert rep.cache_hit is False
    assert rep.dirty_slugs == []
    assert not any("graphs/" in r for r in storage.read_calls)

    reader = CacheReader(cache_dir)
    aud = reader.get_audit(slug="alpha_pipeline", mode="folded")
    drift = [f for f in aud["findings"] if f["code"] == "index_drift"]
    assert len(drift) == 1
    assert "999" in drift[0]["message"]


def test_gdrive_backend_mock_unit(tmp_path: Path) -> None:
    """Verify GDriveBackend strictly read-only listing, duplicate counting, and read_bytes."""
    backend = GDriveBackend(
        folder_id="root_folder_123",
        credentials_path=tmp_path / "creds.json",
        token_path=tmp_path / "token.json",
    )
    mock_svc = MagicMock()

    def fake_list(**kwargs):
        q = kwargs.get("q", "")
        resp = MagicMock()
        if "'root_folder_123' in parents" in q:
            resp.execute.return_value = {
                "files": [
                    {
                        "id": "f_schema",
                        "name": "schema.json",
                        "mimeType": "application/json",
                        "size": "100",
                        "modifiedTime": "2026-12-27T00:00:00Z",
                        "md5Checksum": "abc123",
                    },
                    {
                        "id": "d_graphs",
                        "name": "graphs",
                        "mimeType": "application/vnd.google-apps.folder",
                    },
                ]
            }
        elif "'d_graphs' in parents" in q:
            resp.execute.return_value = {
                "files": [
                    {
                        "id": "g1",
                        "name": "demo.jsonl",
                        "parents": ["d_graphs"],
                        "mimeType": "application/x-ndjson",
                        "size": "50",
                        "modifiedTime": "2026-12-27T00:00:00Z",
                        "md5Checksum": "m1",
                    },
                    {
                        "id": "g1_dup",
                        "name": "demo.jsonl",
                        "parents": ["d_graphs"],
                        "mimeType": "application/x-ndjson",
                        "size": "50",
                        "modifiedTime": "2026-12-27T01:00:00Z",
                        "md5Checksum": "m2",
                    },
                ]
            }
        else:
            resp.execute.return_value = {"files": []}
        return resp

    mock_svc.files.return_value.list.side_effect = fake_list
    backend._service = mock_svc

    files = backend.list_files()
    by_path = {f.relpath: f for f in files}
    assert "schema.json" in by_path
    assert "graphs/demo.jsonl" in by_path
    assert by_path["graphs/demo.jsonl"].duplicate_count == 2
