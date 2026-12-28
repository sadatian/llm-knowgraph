"""Cross-runtime parity test: compares knowgraph-rs (Rust v3.0) against knowgraph-app (Python v2.0.1)."""

from __future__ import annotations

import os
import socket
import subprocess
import time
from pathlib import Path

import httpx
import pytest
from fastapi.testclient import TestClient

from knowgraph_app.api.app import create_app
from knowgraph_app.config import AppConfig


def _find_rust_binary() -> Path | None:
    repo_root = Path(__file__).resolve().parent.parent
    for candidate in (
        repo_root / "rust" / "target" / "release" / "knowgraph-rs",
        repo_root / "rust" / "target" / "debug" / "knowgraph-rs",
        repo_root / "rust" / "knowgraph-rs" / "target" / "release" / "knowgraph-rs",
        repo_root / "rust" / "knowgraph-rs" / "target" / "debug" / "knowgraph-rs",
    ):
        if candidate.is_file():
            return candidate
    return None


def _strict_parity_required() -> bool:
    return os.environ.get("KNOWGRAPH_REQUIRE_RUST_PARITY", "").strip().lower() in {
        "1",
        "true",
        "yes",
    }


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def _spawn_rust_server(bin_path: Path, extra_env: dict[str, str]) -> tuple[subprocess.Popen[bytes], str]:
    port = _free_port()
    repo_root = Path(__file__).resolve().parent.parent
    static_dir = repo_root / "src" / "knowgraph_app" / "static"
    env = {
        **os.environ,
        "KNOWGRAPH_STATIC_DIR": str(static_dir),
        "KNOWGRAPH_HOST": "127.0.0.1",
        "KNOWGRAPH_PORT": str(port),
        "KNOWGRAPH_LAZY_BUILD": "false",
        **extra_env,
    }
    proc = subprocess.Popen(
        [str(bin_path), "serve"],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    base_url = f"http://127.0.0.1:{port}"
    deadline = time.perf_counter() + 5.0
    while time.perf_counter() < deadline:
        if proc.poll() is not None:
            stderr = (proc.stderr.read() if proc.stderr else b"").decode("utf-8", errors="replace")
            raise AssertionError(f"knowgraph-rs exited prematurely ({proc.returncode}): {stderr}")
        try:
            r = httpx.get(f"{base_url}/healthz", timeout=0.5)
            if r.status_code == 200:
                return proc, base_url
        except Exception:
            time.sleep(0.02)
    proc.kill()
    raise AssertionError("knowgraph-rs failed to boot within 5s")


def _stop_proc(proc: subprocess.Popen[bytes]) -> None:
    proc.terminate()
    try:
        proc.wait(timeout=3)
    except subprocess.TimeoutExpired:
        proc.kill()


def _require_binary() -> Path:
    bin_path = _find_rust_binary()
    if bin_path is None:
        if _strict_parity_required():
            pytest.fail(
                "KNOWGRAPH_REQUIRE_RUST_PARITY=1 is set, but knowgraph-rs binary was not found. "
                "Build it with: cargo build --manifest-path rust/knowgraph-rs/Cargo.toml"
            )
        pytest.skip("knowgraph-rs binary not built yet")
    return bin_path


def test_rust_python_api_parity(sample_kg_copy: Path, cache_dir: Path) -> None:
    bin_path = _require_binary()

    # Python reference client
    py_cfg = AppConfig(root=sample_kg_copy, cache_dir=cache_dir, layout_engine="scipy")
    py_client = TestClient(create_app(py_cfg, auto_build=True))

    proc, base_url = _spawn_rust_server(
        bin_path,
        {
            "KNOWGRAPH_ROOT": str(sample_kg_copy),
            "KNOWGRAPH_BACKEND": "local",
        },
    )
    try:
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

            # 3. /api/v1/schema parity
            py_sch = py_client.get("/api/v1/schema").json()
            rs_sch_resp = rs.get("/api/v1/schema")
            assert rs_sch_resp.status_code == 200
            rs_sch = rs_sch_resp.json()
            assert rs_sch.get("schema_version") == py_sch.get("schema_version")
            assert set(rs_sch.get("node_types", {}).keys()) == set(py_sch.get("node_types", {}).keys())

            # 4. /api/v1/meta KPIs & ETag/304
            py_m = py_client.get("/api/v1/meta").json()
            rs_m_resp = rs.get("/api/v1/meta")
            assert rs_m_resp.status_code == 200
            rs_m = rs_m_resp.json()
            assert rs_m["kpis"] == py_m["kpis"]
            etag = rs_m_resp.headers["etag"]
            assert rs.get("/api/v1/meta", headers={"If-None-Match": etag}).status_code == 304

            # 5. /api/v1/overview parity
            py_ov = py_client.get("/api/v1/overview").json()
            rs_ov = rs.get("/api/v1/overview").json()
            assert rs_ov["graph_count"] == py_ov["graph_count"]
            assert len(rs_ov["nodes"]) == len(py_ov["nodes"])
            assert len(rs_ov["edges"]) == len(py_ov["edges"])

            # 6. /api/v1/graphs/{slug}/skeleton parity (folded + canonical + layouts) + br/gzip negotiation
            for mode in ("folded", "canonical"):
                for layout in ("force", "hierarchical", "concentric"):
                    url = f"/api/v1/graphs/alpha_pipeline/skeleton?mode={mode}&layout={layout}"
                    py_sk = py_client.get(url).json()
                    rs_sk = rs.get(url).json()
                    assert rs_sk["meta"]["node_count"] == py_sk["meta"]["node_count"]
                    assert rs_sk["meta"]["edge_count"] == py_sk["meta"]["edge_count"]
                    assert rs_sk["layout"] == layout

            rs_gz = rs.get(
                "/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=force",
                headers={"Accept-Encoding": "gzip"},
            )
            assert rs_gz.status_code == 200
            assert rs_gz.headers.get("content-encoding") in {"gzip", "br"}

            rs_br = rs.get(
                "/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=force",
                headers={"Accept-Encoding": "br"},
            )
            assert rs_br.status_code == 200
            assert rs_br.headers.get("content-encoding") in {"br", "gzip", None}

            # 7. /api/v1/graphs/{slug}/records (pagination/filtering/sorting) across folded & canonical
            for mode in ("folded", "canonical"):
                rec_url = (
                    f"/api/v1/graphs/alpha_pipeline/records"
                    f"?mode={mode}&offset=0&limit=2&sort_by=label&sort_dir=asc"
                )
                py_recs = py_client.get(rec_url).json()
                rs_recs = rs.get(rec_url).json()
                assert rs_recs["total"] == py_recs["total"]
                assert len(rs_recs["items"]) == len(py_recs["items"])

                flt_url = f"/api/v1/graphs/alpha_pipeline/records?mode={mode}&kind=node&type=tool"
                assert rs.get(flt_url).json()["total"] == py_client.get(flt_url).json()["total"]

            # 8. Lazy record hydration + incident_edges parity
            py_rec = py_client.get("/api/v1/graphs/alpha_pipeline/records/tool:xgboost?mode=folded").json()
            rs_rec = rs.get("/api/v1/graphs/alpha_pipeline/records/tool:xgboost?mode=folded").json()
            assert rs_rec["record"]["id"] == py_rec["record"]["id"]
            assert len(rs_rec["incident_edges"]) == len(py_rec["incident_edges"])
            assert len(rs_rec["lineage"]) == len(py_rec["lineage"])

            # 9. Audit parity across folded & canonical
            for mode in ("folded", "canonical"):
                py_aud = py_client.get(f"/api/v1/audit?mode={mode}").json()
                rs_aud = rs.get(f"/api/v1/audit?mode={mode}").json()
                assert rs_aud["overall_status"] == py_aud["overall_status"]
                assert rs_aud["fail_count"] == py_aud["fail_count"]
                assert rs_aud["warn_count"] == py_aud["warn_count"]

            # 10. Search & facets parity
            py_s = py_client.get("/api/v1/search?q=XGBoost").json()
            rs_s = rs.get("/api/v1/search?q=XGBoost").json()
            assert rs_s["count"] >= 1
            assert any(h["record_id"] == "tool:xgboost" for h in rs_s["hits"])
            if "facets" in py_s and "facets" in rs_s:
                assert set(rs_s["facets"].keys()) == set(py_s["facets"].keys())

            # 11. Ego & path parity across folded & canonical
            for mode in ("folded", "canonical"):
                ego_url = f"/api/v1/graphs/alpha_pipeline/ego/tool:lightgbm?hops=1&mode={mode}"
                assert rs.get(ego_url).json()["node_ids"] == py_client.get(ego_url).json()["node_ids"]
                path_url = (
                    f"/api/v1/graphs/alpha_pipeline/path"
                    f"?src=tool:xgboost&dst=tool:lightgbm&mode={mode}"
                )
                assert rs.get(path_url).json() == py_client.get(path_url).json()

            # 12. Replay, deltas, raw, archive, archive/{filename}
            assert rs.get("/api/v1/graphs/alpha_pipeline/replay?up_to_delta=0").json()["meta"]["node_count"] == 3
            assert len(rs.get("/api/v1/graphs/alpha_pipeline/deltas").json()["deltas"]) == (
                len(py_client.get("/api/v1/graphs/alpha_pipeline/deltas").json()["deltas"])
            )

            raw_url = "/api/v1/graphs/alpha_pipeline/raw?file=graph&line_start=1&line_end=2"
            py_raw = py_client.get(raw_url).json()
            rs_raw = rs.get(raw_url).json()
            assert len(rs_raw["lines"]) == len(py_raw["lines"]) == 2

            py_arch = py_client.get("/api/v1/archive").json()
            rs_arch = rs.get("/api/v1/archive").json()
            assert rs_arch["total"] == py_arch["total"]
            if rs_arch["items"]:
                fname = rs_arch["items"][0]["filename"]
                arch_url = f"/api/v1/archive/{fname}?diff_with_live=true"
                assert rs.get(arch_url).status_code == 200
                assert py_client.get(arch_url).status_code == 200

            # 13. /api/v1/reload parity
            rs_rel = rs.post("/api/v1/reload")
            assert rs_rel.status_code == 200
            assert rs_rel.json()["cache_hit"] is True

            # 14. Delta Studio validate parity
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

            # 15. Error status code parity (400 / 401 / 403 / 404 / 422)
            assert rs.get("/api/v1/graphs/bad..slug!/skeleton").status_code == 400
            assert py_client.get("/api/v1/graphs/bad..slug!/skeleton").status_code == 400
            assert rs.get("/api/v1/graphs/alpha_pipeline/raw?file=../../etc/passwd").status_code == 400
            assert py_client.get("/api/v1/graphs/alpha_pipeline/raw?file=../../etc/passwd").status_code == 400

            assert rs.get("/api/v1/graphs/nonexistent_slug/skeleton").status_code == 404
            assert py_client.get("/api/v1/graphs/nonexistent_slug/skeleton").status_code == 404
            assert rs.get("/api/v1/archive/does_not_exist.jsonl").status_code == 404
            assert py_client.get("/api/v1/archive/does_not_exist.jsonl").status_code == 404

            # Invalid query params -> 422
            for bad_url in (
                "/api/v1/graphs/alpha_pipeline/skeleton?mode=invalid",
                "/api/v1/graphs/alpha_pipeline/skeleton?layout=invalid",
            ):
                assert rs.get(bad_url).status_code == 422
                assert py_client.get(bad_url).status_code == 422

            # Cross-site POST blocked -> 403
            assert rs.post("/api/v1/reload", headers={"Sec-Fetch-Site": "cross-site"}).status_code == 403
            assert py_client.post("/api/v1/reload", headers={"Sec-Fetch-Site": "cross-site"}).status_code == 403

            # 16. Unauthenticated OAuth/Drive route shapes
            py_st = py_client.get("/api/v1/auth/gdrive/status").json()
            rs_st = rs.get("/api/v1/auth/gdrive/status").json()
            assert rs_st["authenticated"] is py_st["authenticated"] is False
            assert set(rs_st.keys()) == set(py_st.keys())

            assert rs.get("/api/v1/gdrive/folders").status_code == 401
            assert py_client.get("/api/v1/gdrive/folders").status_code == 401
            assert rs.get("/api/v1/gdrive/folders/some_folder/inspect").status_code == 401
            assert py_client.get("/api/v1/gdrive/folders/some_folder/inspect").status_code == 401
            assert rs.post("/api/v1/gdrive/select", json={"folder_id": "some_folder"}).status_code == 401
            assert py_client.post("/api/v1/gdrive/select", json={"folder_id": "some_folder"}).status_code == 401
            assert rs.post("/api/v1/gdrive/use-local").status_code == 401
            assert py_client.post("/api/v1/gdrive/use-local").status_code == 401
            assert rs.post("/api/v1/auth/gdrive/logout").status_code == 200
            assert py_client.post("/api/v1/auth/gdrive/logout").status_code == 200
    finally:
        _stop_proc(proc)
