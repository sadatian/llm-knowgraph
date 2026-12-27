"""End-to-end REST API contract tests: ETag/304, lazy hydration, FTS5 search, replay, archive diff."""

from __future__ import annotations

from pathlib import Path

from fastapi.testclient import TestClient

from knowgraph_app.api.app import create_app
from knowgraph_app.config import AppConfig


def test_rest_api_contracts_and_etag_304(sample_kg_copy: Path, cache_dir: Path) -> None:
    cfg = AppConfig(root=sample_kg_copy, cache_dir=cache_dir, layout_engine="scipy")
    app = create_app(cfg, auto_build=True)

    with TestClient(app) as client:
        # Health
        r = client.get("/api/v1/health")
        assert r.status_code == 200
        h = r.json()
        assert h["status"] == "ok"
        assert h["read_only"] is True
        assert h["slug_count"] == 2

        # Meta-graph + ETag/304
        r_meta = client.get("/api/v1/meta")
        assert r_meta.status_code == 200
        etag = r_meta.headers.get("etag")
        assert etag
        r_304 = client.get("/api/v1/meta", headers={"If-None-Match": etag})
        assert r_304.status_code == 304

        # Slim skeleton (folded vs canonical) + ETag/304
        r_fold = client.get("/api/v1/graphs/alpha_pipeline/skeleton?mode=folded")
        assert r_fold.status_code == 200
        assert len(r_fold.json()["nodes"]) == 4
        r_can = client.get("/api/v1/graphs/alpha_pipeline/skeleton?mode=canonical")
        assert r_can.status_code == 200
        assert len(r_can.json()["nodes"]) == 3

        # Lazy O(1) SQLite record hydration (with colons in ID)
        r_rec = client.get("/api/v1/graphs/alpha_pipeline/records/method:hurdle_model?mode=folded")
        assert r_rec.status_code == 200
        rec_data = r_rec.json()
        assert rec_data["record"]["properties"]["batch_size"] == 4096
        assert len(rec_data["lineage"]) == 1

        # Paginated table explorer query
        r_list = client.get("/api/v1/graphs/alpha_pipeline/records?record_type=node&limit=10")
        assert r_list.status_code == 200
        assert r_list.json()["total"] == 4

        # Cross-graph SQLite FTS5 search
        r_fts = client.get("/api/v1/search?q=tripeptide")
        assert r_fts.status_code == 200
        hits = r_fts.json()["hits"]
        assert len(hits) >= 1
        assert hits[0]["record_id"] == "compound:ahk_cu"

        # 1-hop ego & shortest path
        r_ego = client.get("/api/v1/graphs/alpha_pipeline/ego/method:hurdle_model?hops=1")
        assert r_ego.status_code == 200
        assert "tool:xgboost" in r_ego.json()["node_ids"]

        r_path = client.get(
            "/api/v1/graphs/alpha_pipeline/path?src=method:hurdle_model&dst=tool:lightgbm"
        )
        assert r_path.status_code == 200
        assert r_path.json()["found"] is True

        # Delta replay scrubber (step 0 = canonical 3 nodes, step 1 = 4 nodes)
        r_rep0 = client.get("/api/v1/graphs/alpha_pipeline/replay?up_to_delta=0")
        assert r_rep0.status_code == 200
        assert len(r_rep0.json()["nodes"]) == 3
        r_rep1 = client.get("/api/v1/graphs/alpha_pipeline/replay?up_to_delta=1")
        assert r_rep1.status_code == 200
        assert len(r_rep1.json()["nodes"]) == 4

        # Raw JSONL viewer
        r_raw = client.get("/api/v1/graphs/alpha_pipeline/raw?file=graph&line_start=1&line_end=2")
        assert r_raw.status_code == 200
        assert len(r_raw.json()["lines"]) == 2

        # Archive list + lazy structural diff
        r_arch = client.get("/api/v1/archive")
        assert r_arch.status_code == 200
        assert r_arch.json()["total"] == 1
        fname = r_arch.json()["items"][0]["filename"]
        r_diff = client.get(f"/api/v1/archive/{fname}?diff_with_live=true")
        assert r_diff.status_code == 200
        diff = r_diff.json()["diff"]
        assert diff["archived_node_count"] == 2
        assert diff["live_node_count"] == 4
        assert "method:isotonic_calibration" in diff["added_nodes"]

        # Reload (clean cache hit)
        r_rel = client.post("/api/v1/reload")
        assert r_rel.status_code == 200
        assert r_rel.json()["cache_hit"] is True
