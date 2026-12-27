"""Cross-runtime parity test: compares knowgraph-rs (Rust v3.0) against knowgraph-app (Python v2.0.1)."""

from __future__ import annotations

import os
import socket
import subprocess
import time
from pathlib import Path

import httpx
import pytest

from knowgraph_app.api.app import create_app
from knowgraph_app.config import AppConfig
from fastapi.testclient import TestClient


def _find_rust_binary() -> Path | None:
    repo_root = Path(__file__).resolve().parent.parent
    for candidate in (
        repo_root / "rust" / "knowgraph-rs" / "target" / "release" / "knowgraph-rs",
        repo_root / "rust" / "knowgraph-rs" / "target" / "debug" / "knowgraph-rs",
    ):
        if candidate.is_file():
            return candidate
    return None


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def test_rust_python_api_parity(sample_kg_copy: Path, cache_dir: Path) -> None:
    bin_path = _find_rust_binary()
    if bin_path is None:
        pytest.skip("knowgraph-rs binary not built yet")

    # Python reference client
    py_cfg = AppConfig(root=sample_kg_copy, cache_dir=cache_dir, layout_engine="scipy")
    py_client = TestClient(create_app(py_cfg, auto_build=True))

    # Spawn Rust server
    port = _free_port()
    repo_root = Path(__file__).resolve().parent.parent
    static_dir = repo_root / "src" / "knowgraph_app" / "static"
    env = {
        **os.environ,
        "KNOWGRAPH_ROOT": str(sample_kg_copy),
        "KNOWGRAPH_STATIC_DIR": str(static_dir),
        "KNOWGRAPH_HOST": "127.0.0.1",
        "KNOWGRAPH_PORT": str(port),
        "KNOWGRAPH_BACKEND": "local",
        "KNOWGRAPH_LAZY_BUILD": "false",
    }
    proc = subprocess.Popen(
        [str(bin_path), "serve"],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    base_url = f"http://127.0.0.1:{port}"
    try:
        # Wait for boot (< 50ms typically)
        deadline = time.perf_counter() + 5.0
        while time.perf_counter() < deadline:
            try:
                r = httpx.get(f"{base_url}/healthz", timeout=0.5)
                if r.status_code == 200:
                    break
            except Exception:
                time.sleep(0.02)
        else:
            raise AssertionError("knowgraph-rs failed to boot within 5s")

        with httpx.Client(base_url=base_url, timeout=5.0) as rs:
            # 1. Static UI & probes
            assert rs.get("/").status_code == 200
            assert rs.get("/readyz").status_code == 200

            # 2. /api/v1/health parity
            py_h = py_client.get("/api/v1/health").json()
            rs_h = rs.get("/api/v1/health").json()
            assert rs_h["read_only"] is True
            assert rs_h["slug_count"] == py_h["slug_count"]
            assert rs_h["slugs"] == py_h["slugs"]

            # 3. /api/v1/meta KPIs & ETag/304
            py_m = py_client.get("/api/v1/meta").json()
            rs_m_resp = rs.get("/api/v1/meta")
            assert rs_m_resp.status_code == 200
            rs_m = rs_m_resp.json()
            assert rs_m["kpis"] == py_m["kpis"]
            etag = rs_m_resp.headers["etag"]
            assert rs.get("/api/v1/meta", headers={"If-None-Match": etag}).status_code == 304

            # 4. /api/v1/overview parity
            py_ov = py_client.get("/api/v1/overview").json()
            rs_ov = rs.get("/api/v1/overview").json()
            assert rs_ov["graph_count"] == py_ov["graph_count"]
            assert len(rs_ov["nodes"]) == len(py_ov["nodes"])
            assert len(rs_ov["edges"]) == len(py_ov["edges"])

            # 5. /api/v1/graphs/{slug}/skeleton parity (folded + canonical + layouts)
            for mode in ("folded", "canonical"):
                for layout in ("force", "hierarchical", "concentric"):
                    url = f"/api/v1/graphs/alpha_pipeline/skeleton?mode={mode}&layout={layout}"
                    py_sk = py_client.get(url).json()
                    rs_sk = rs.get(url).json()
                    assert rs_sk["meta"]["node_count"] == py_sk["meta"]["node_count"]
                    assert rs_sk["meta"]["edge_count"] == py_sk["meta"]["edge_count"]
                    assert rs_sk["layout"] == layout

            # 6. Lazy record hydration + incident_edges parity
            py_rec = py_client.get("/api/v1/graphs/alpha_pipeline/records/tool:xgboost?mode=folded").json()
            rs_rec = rs.get("/api/v1/graphs/alpha_pipeline/records/tool:xgboost?mode=folded").json()
            assert rs_rec["record"]["id"] == py_rec["record"]["id"]
            assert len(rs_rec["incident_edges"]) == len(py_rec["incident_edges"])
            assert len(rs_rec["lineage"]) == len(py_rec["lineage"])

            # 7. Audit parity
            py_aud = py_client.get("/api/v1/audit?mode=folded").json()
            rs_aud = rs.get("/api/v1/audit?mode=folded").json()
            assert rs_aud["overall_status"] == py_aud["overall_status"]
            assert rs_aud["fail_count"] == py_aud["fail_count"]
            assert rs_aud["warn_count"] == py_aud["warn_count"]

            # 8. Search parity
            rs_s = rs.get("/api/v1/search?q=XGBoost").json()
            assert rs_s["count"] >= 1
            assert any(h["record_id"] == "tool:xgboost" for h in rs_s["hits"])

            # 9. Ego, path, replay, deltas, raw, archive
            assert rs.get("/api/v1/graphs/alpha_pipeline/ego/tool:lightgbm?hops=1").json()["node_ids"] == (
                py_client.get("/api/v1/graphs/alpha_pipeline/ego/tool:lightgbm?hops=1").json()["node_ids"]
            )
            assert rs.get("/api/v1/graphs/alpha_pipeline/path?src=tool:xgboost&dst=tool:lightgbm").json() == (
                py_client.get("/api/v1/graphs/alpha_pipeline/path?src=tool:xgboost&dst=tool:lightgbm").json()
            )
            assert rs.get("/api/v1/graphs/alpha_pipeline/replay?up_to_delta=0").json()["meta"]["node_count"] == 3
            assert len(rs.get("/api/v1/graphs/alpha_pipeline/deltas").json()["deltas"]) == (
                len(py_client.get("/api/v1/graphs/alpha_pipeline/deltas").json()["deltas"])
            )
            assert rs.get("/api/v1/archive").json()["total"] == py_client.get("/api/v1/archive").json()["total"]

            # 10. Delta Studio validate parity
            draft = {
                "target_graph": "alpha_pipeline",
                "summary": "Parity check",
                "ops": [{
                    "op": "add_node",
                    "target_id": "concept:parity_node",
                    "reason": "Parity test",
                    "data": {
                        "type": "concept",
                        "label": "Parity Node",
                        "summary": "Verify Rust/Python parity",
                    },
                }],
            }
            py_ds = py_client.post("/api/v1/delta-studio/validate", json=draft).json()
            rs_ds = rs.post("/api/v1/delta-studio/validate", json=draft).json()
            assert rs_ds["valid"] == py_ds["valid"] is True
            assert rs_ds["dry_run"]["before"] == py_ds["dry_run"]["before"]
            assert rs_ds["dry_run"]["after"] == py_ds["dry_run"]["after"]
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
