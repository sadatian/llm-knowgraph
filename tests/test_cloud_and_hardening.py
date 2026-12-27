"""Tests for v2.0 hardening fixes and cloud-readiness features."""

from __future__ import annotations

import json
from pathlib import Path

import pytest
from fastapi.testclient import TestClient

from knowgraph_app.api.app import create_app
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.config import AppConfig
from knowgraph_app.engine.reader import CacheReader, _accepts_encoding
from knowgraph_app.storage.base import StorageError
from knowgraph_app.storage.gdrive import GDriveBackend
from knowgraph_app.storage.local_fs import LocalFSBackend


def test_accepts_encoding_respects_q_zero() -> None:
    assert _accepts_encoding("br, gzip, deflate", "br") is True
    assert _accepts_encoding("br;q=0, gzip;q=1.0", "br") is False
    assert _accepts_encoding("br;q=0, gzip;q=1.0", "gzip") is True
    assert _accepts_encoding("gzip;q=0.0", "gzip") is False


def test_cloud_config_from_env_port_and_security(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("KNOWGRAPH_PORT", raising=False)
    monkeypatch.delenv("KNOWGRAPH_HOST", raising=False)
    monkeypatch.setenv("PORT", "8080")
    monkeypatch.setenv("KNOWGRAPH_ENV", "production")
    monkeypatch.setenv("KNOWGRAPH_CORS_ORIGINS", "https://kg.example.com, https://app.example.com")
    monkeypatch.setenv("KNOWGRAPH_RELOAD_TOKEN", "s3cr3t")
    monkeypatch.setenv("KNOWGRAPH_LAZY_BUILD", "true")

    cfg = AppConfig.from_env()
    assert cfg.port == 8080
    assert cfg.host == "0.0.0.0"
    assert cfg.headless is True
    assert cfg.hide_paths is True
    assert cfg.lazy_build is True
    assert cfg.reload_token == "s3cr3t"
    assert cfg.cors_origins == ("https://kg.example.com", "https://app.example.com")


def test_cloud_probes_reload_auth_hide_paths_and_etags(sample_kg_copy: Path, cache_dir: Path) -> None:
    cfg = AppConfig(
        root=sample_kg_copy,
        cache_dir=cache_dir,
        layout_engine="scipy",
        reload_token="top-secret-token",
        hide_paths=True,
    )
    app = create_app(cfg, auto_build=True)
    with TestClient(app) as client:
        # Liveness & readiness probes
        assert client.get("/healthz").status_code == 200
        assert client.get("/readyz").status_code == 200

        # Health redacts local root path when hide_paths=True
        health = client.get("/api/v1/health").json()
        assert health["ready"] is True
        assert "root" not in health["backend"]

        # Reload token protection
        assert client.post("/api/v1/reload").status_code == 401
        assert client.post("/api/v1/reload", headers={"Authorization": "Bearer wrong"}).status_code == 401
        ok = client.post("/api/v1/reload", headers={"Authorization": "Bearer top-secret-token"})
        assert ok.status_code == 200
        assert ok.json()["cache_hit"] is True

        # Weak ETag & 304 on dynamic endpoints (/records, /search, /audit, /schema)
        r_recs = client.get("/api/v1/graphs/alpha_pipeline/records")
        assert r_recs.status_code == 200
        etag = r_recs.headers["etag"]
        assert client.get(
            "/api/v1/graphs/alpha_pipeline/records",
            headers={"If-None-Match": f"W/{etag}"},
        ).status_code == 304

        r_search = client.get("/api/v1/search?q=LightGBM")
        assert r_search.status_code == 200
        assert "etag" in r_search.headers
        assert client.get(
            "/api/v1/search?q=LightGBM",
            headers={"If-None-Match": r_search.headers["etag"]},
        ).status_code == 304

        # Meta-graph hubs populate tags and updated_at
        meta = client.get("/api/v1/meta").json()
        alpha = next(h for h in meta["hubs"] if h["id"] == "alpha_pipeline")
        assert isinstance(alpha["tags"], list) and len(alpha["tags"]) >= 1
        assert alpha["updated_at"] != ""


def test_audit_flags_malformed_delta_with_double_underscore_and_deleted_slug(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    # Add a malformed delta filename containing '__' (invalid timestamp)
    bad_delta = sample_kg_copy / "deltas" / "alpha_pipeline__notatimestamp__user.jsonl"
    bad_delta.write_text(
        json.dumps(
            {
                "record_type": "_delta_meta",
                "target_graph": "alpha_pipeline",
                "created_at": "2026-12-27T05:00:00Z",
                "actor": "user",
                "source_chat": "test",
                "summary": "Malformed filename test",
            }
        )
        + "\n",
        encoding="utf-8",
    )

    storage = LocalFSBackend(sample_kg_copy)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()
    reader = CacheReader(cache_dir)
    repo_audit = reader.get_audit(mode="folded")
    codes = {f["code"] for f in repo_audit["findings"]}
    assert "malformed_delta_filename" in codes

    # Verify deleted_slugs removes projections and SQLite rows cleanly
    (sample_kg_copy / "graphs" / "beta_chemistry.jsonl").unlink()
    rep = builder.build()
    assert rep.deleted_slugs == ["beta_chemistry"]
    assert reader.get_skeleton_bytes("beta_chemistry", "folded") is None
    reader.close_all_conns()


def test_local_fs_path_traversal_and_missing_projection_recovery(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    with pytest.raises(StorageError):
        storage.read_bytes("../etc/passwd")

    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()
    # Delete a projection file while leaving manifest.json intact -> builder must detect and rebuild
    proj_file = cache_dir / "projections" / "alpha_pipeline__folded.slim.json"
    proj_file.unlink()
    rep = builder.build()
    assert rep.cache_hit is False
    assert proj_file.is_file()


def test_gdrive_headless_fails_cleanly_without_interactive_browser(tmp_path: Path) -> None:
    backend = GDriveBackend(
        folder_id="fake-folder",
        credentials_path=tmp_path / "missing_creds.json",
        token_path=tmp_path / "missing_token.json",
        token_json="{not-valid-json",
        headless=True,
    )
    with pytest.raises(StorageError, match="KNOWGRAPH_GDRIVE_TOKEN_JSON"):
        backend._resolve_credentials()
