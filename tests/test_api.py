"""Integration tests for FastAPI /api/v1 endpoints, precompressed serving, ETags, incident edges, and CLI env defaults."""

from __future__ import annotations

import argparse
import os
from pathlib import Path

from fastapi.testclient import TestClient

from knowgraph_app.api.app import create_app
from knowgraph_app.cli import _config_from_args
from knowgraph_app.config import AppConfig


def test_rest_api_contracts_and_etag_304(sample_kg_copy: Path, cache_dir: Path) -> None:
    cfg = AppConfig(root=sample_kg_copy, cache_dir=cache_dir, layout_engine="scipy")
    app = create_app(cfg, auto_build=True)
    client = TestClient(app)

    r_html = client.get("/")
    assert r_html.status_code == 200
    assert "knowgraph" in r_html.text.lower()

    r_health = client.get("/api/v1/health")
    assert r_health.status_code == 200
    h = r_health.json()
    assert h["read_only"] is True
    assert h["slug_count"] == 2

    r_meta = client.get("/api/v1/meta")
    assert r_meta.status_code == 200
    etag = r_meta.headers.get("etag")
    assert etag
    meta = r_meta.json()
    assert meta["kpis"]["graph_count"] == 2
    assert len(meta["edges"]) >= 1

    r_meta_304 = client.get("/api/v1/meta", headers={"If-None-Match": etag})
    assert r_meta_304.status_code == 304

    r_ov = client.get("/api/v1/overview")
    assert r_ov.status_code == 200
    assert r_ov.json()["graph_count"] == 2

    r_sk = client.get("/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=force")
    assert r_sk.status_code == 200
    sk = r_sk.json()
    assert sk["layout"] == "force"
    assert sk["meta"]["node_count"] == 4
    sk_etag = r_sk.headers["etag"]
    assert client.get(
        "/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=force",
        headers={"If-None-Match": sk_etag},
    ).status_code == 304

    # Per-layout pre-compiled hierarchical skeleton
    r_sk_h = client.get("/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=hierarchical")
    assert r_sk_h.status_code == 200
    assert r_sk_h.json()["layout"] == "hierarchical"
    assert r_sk_h.headers["etag"] != sk_etag

    r_rec = client.get("/api/v1/graphs/alpha_pipeline/records/tool:xgboost?mode=folded")
    assert r_rec.status_code == 200
    rec = r_rec.json()
    assert rec["record"]["id"] == "tool:xgboost"
    assert len(rec["lineage"]) >= 1
    assert isinstance(rec.get("incident_edges"), list)
    assert len(rec["incident_edges"]) >= 1

    r_search = client.get("/api/v1/search?q=XGBoost")
    assert r_search.status_code == 200
    assert r_search.json()["count"] >= 1

    r_ego = client.get("/api/v1/graphs/alpha_pipeline/ego/tool:lightgbm?hops=1")
    assert r_ego.status_code == 200
    assert "tool:xgboost" in r_ego.json()["node_ids"]

    r_path = client.get("/api/v1/graphs/alpha_pipeline/path?src=tool:xgboost&dst=tool:lightgbm")
    assert r_path.status_code == 200
    assert r_path.json()["found"] is True

    r_rep0 = client.get("/api/v1/graphs/alpha_pipeline/replay?up_to_delta=0")
    assert r_rep0.status_code == 200
    assert r_rep0.json()["meta"]["node_count"] == 3

    r_raw = client.get("/api/v1/graphs/alpha_pipeline/raw?file=graph&line_start=1&line_end=2")
    assert r_raw.status_code == 200
    assert len(r_raw.json()["lines"]) == 2

    r_arch = client.get("/api/v1/archive")
    assert r_arch.status_code == 200
    assert r_arch.json()["total"] >= 1
    fname = r_arch.json()["items"][0]["filename"]
    r_arch_file = client.get(f"/api/v1/archive/{fname}?diff_with_live=true")
    assert r_arch_file.status_code == 200
    assert r_arch_file.json()["diff"] is not None

    r_rel = client.post("/api/v1/reload")
    assert r_rel.status_code == 200
    assert r_rel.json()["cache_hit"] is True


def test_precompressed_gzip_etag_mode_separation_and_slug_validation(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    cfg = AppConfig(root=sample_kg_copy, cache_dir=cache_dir, layout_engine="scipy")
    app = create_app(cfg, auto_build=True)
    client = TestClient(app)

    # Pre-compressed gzip serving
    r_gz = client.get(
        "/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=force",
        headers={"Accept-Encoding": "gzip"},
    )
    assert r_gz.status_code == 200
    assert r_gz.headers.get("content-encoding") == "gzip"
    assert r_gz.json()["graph_id"] == "alpha_pipeline"

    # Mode-aware /audit ETag separation
    r_aud_f = client.get("/api/v1/audit?mode=folded")
    r_aud_c = client.get("/api/v1/audit?mode=canonical")
    assert r_aud_f.status_code == 200 and r_aud_c.status_code == 200
    assert r_aud_f.headers["etag"] != r_aud_c.headers["etag"]

    # Invalid slug rejected with 400
    r_bad = client.get("/api/v1/graphs/bad..slug!/skeleton")
    assert r_bad.status_code == 400


def test_cli_inherits_env_defaults() -> None:
    old_root = os.environ.get("KNOWGRAPH_ROOT")
    old_port = os.environ.get("KNOWGRAPH_PORT")
    try:
        os.environ["KNOWGRAPH_ROOT"] = "/tmp/env_kg_root"
        os.environ["KNOWGRAPH_PORT"] = "9123"
        ns = argparse.Namespace(
            root=None,
            cache_dir=None,
            backend=None,
            gdrive_folder_id=None,
            gdrive_folder_name=None,
            credentials=None,
            token=None,
            layout_engine=None,
            parallel_workers=None,
            watch=False,
            host=None,
            port=None,
        )
        cfg = _config_from_args(ns)
        assert str(cfg.root) == "/tmp/env_kg_root"
        assert cfg.port == 9123
    finally:
        if old_root is None:
            os.environ.pop("KNOWGRAPH_ROOT", None)
        else:
            os.environ["KNOWGRAPH_ROOT"] = old_root
        if old_port is None:
            os.environ.pop("KNOWGRAPH_PORT", None)
        else:
            os.environ["KNOWGRAPH_PORT"] = old_port
