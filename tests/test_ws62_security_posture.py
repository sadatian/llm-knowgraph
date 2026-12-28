"""Tests for Workstream 6.2 (+ Task 6.3.2 CSP): cloud manifests, body limits, rate limits, KNOWGRAPH_REQUIRE_AUTH, and CSP."""

from __future__ import annotations

import asyncio
from pathlib import Path

import httpx
import pytest
import yaml
from fastapi.testclient import TestClient

from knowgraph_app.api.app import MAX_REQUEST_BODY_BYTES, create_app
from knowgraph_app.config import AppConfig

REPO_ROOT = Path(__file__).resolve().parent.parent


def _make_app(tmp_path: Path, *, require_auth: bool = False):
    root = tmp_path / "graphs"
    root.mkdir(parents=True, exist_ok=True)
    cache_dir = tmp_path / "cache"
    cfg = AppConfig(
        root=root,
        cache_dir=cache_dir,
        backend="local",
        require_auth=require_auth,
    )
    return create_app(cfg, auto_build=False)


def test_cloud_run_manifest_security_posture() -> None:
    raw = (REPO_ROOT / "deploy" / "cloud-run.yaml").read_text(encoding="utf-8")
    doc = yaml.safe_load(raw)
    annotations = doc["spec"]["template"]["metadata"]["annotations"]
    assert annotations["autoscaling.knative.dev/maxScale"] == "1"

    env_list = doc["spec"]["template"]["spec"]["containers"][0]["env"]
    env_map = {item["name"]: item for item in env_list}

    assert env_map["KNOWGRAPH_COOKIE_SECURE"]["value"] == "true"
    assert "secretKeyRef" in env_map["KNOWGRAPH_SESSION_SECRET"]["valueFrom"]
    assert env_map["KNOWGRAPH_REQUIRE_AUTH"]["value"] == "true"


def test_render_manifest_security_posture() -> None:
    raw = (REPO_ROOT / "render.yaml").read_text(encoding="utf-8")
    doc = yaml.safe_load(raw)
    env_list = doc["services"][0]["envVars"]
    env_map = {item["key"]: item for item in env_list}

    assert env_map["KNOWGRAPH_COOKIE_SECURE"]["value"] == "true"
    assert env_map["KNOWGRAPH_SESSION_SECRET"]["generateValue"] is True
    assert env_map["KNOWGRAPH_REQUIRE_AUTH"]["value"] == "true"


def test_config_loads_require_auth_from_env(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("KNOWGRAPH_REQUIRE_AUTH", raising=False)
    assert AppConfig.from_env().require_auth is False

    monkeypatch.setenv("KNOWGRAPH_REQUIRE_AUTH", "true")
    assert AppConfig.from_env().require_auth is True

    monkeypatch.setenv("KNOWGRAPH_REQUIRE_AUTH", "false")
    assert AppConfig.from_env().require_auth is False


def test_csp_header_tightened_to_script_src_self(tmp_path: Path) -> None:
    client = TestClient(_make_app(tmp_path))
    resp = client.get("/healthz")
    assert resp.status_code == 200
    csp = resp.headers.get("content-security-policy", "")
    assert "script-src 'self';" in csp
    assert "unpkg.com" not in csp


def test_body_limit_rejects_oversized_content_length_with_413(tmp_path: Path) -> None:
    client = TestClient(_make_app(tmp_path))
    oversized = b"x" * (MAX_REQUEST_BODY_BYTES + 1)
    resp = client.post(
        "/api/v1/delta-studio/validate",
        content=oversized,
        headers={"content-type": "application/json"},
    )
    assert resp.status_code == 413
    assert "script-src 'self';" in resp.headers.get("content-security-policy", "")


def test_body_limit_rejects_oversized_chunked_stream_with_413(tmp_path: Path) -> None:
    app = _make_app(tmp_path)

    async def chunk_stream():
        chunk = b"a" * (512 * 1024)
        for _ in range(5):  # 2.5 MiB without Content-Length
            yield chunk

    async def _run() -> httpx.Response:
        transport = httpx.ASGITransport(app=app)
        async with httpx.AsyncClient(transport=transport, base_url="http://testserver") as client:
            return await client.post(
                "/api/v1/delta-studio/validate",
                content=chunk_stream(),
                headers={"content-type": "application/json"},
            )

    resp = asyncio.run(_run())
    assert resp.status_code == 413


def test_rate_limit_reload_6_per_min(tmp_path: Path) -> None:
    client = TestClient(_make_app(tmp_path))
    statuses = [client.post("/api/v1/reload").status_code for _ in range(6)]
    assert 429 not in statuses
    limited = client.post("/api/v1/reload")
    assert limited.status_code == 429
    assert int(limited.headers["retry-after"]) >= 1


def test_rate_limit_replay_60_per_min(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    import knowgraph_app.api.app as app_mod

    monkeypatch.setattr(app_mod.time, "monotonic", lambda: 1000.0)
    client = TestClient(_make_app(tmp_path))
    statuses = [client.get("/api/v1/graphs/demo/replay").status_code for _ in range(60)]
    assert 429 not in statuses
    limited = client.get("/api/v1/graphs/demo/replay")
    assert limited.status_code == 429
    assert int(limited.headers["retry-after"]) >= 1


def test_rate_limit_validate_30_per_min(tmp_path: Path) -> None:
    client = TestClient(_make_app(tmp_path))
    body = {"graph_slug": "demo", "content": ""}
    statuses = [client.post("/api/v1/delta-studio/validate", json=body).status_code for _ in range(30)]
    assert 429 not in statuses
    limited = client.post("/api/v1/delta-studio/validate", json=body)
    assert limited.status_code == 429
    assert int(limited.headers["retry-after"]) >= 1


def test_require_auth_blocks_api_data_routes_and_exempts_health_and_oauth(tmp_path: Path) -> None:
    client = TestClient(_make_app(tmp_path, require_auth=True))

    meta_resp = client.get("/api/v1/meta")
    assert meta_resp.status_code == 401
    assert "script-src 'self';" in meta_resp.headers.get("content-security-policy", "")

    assert client.get("/healthz").status_code != 401
    assert client.get("/readyz").status_code != 401
    assert client.get("/api/v1/health").status_code != 401
    assert client.get("/api/v1/auth/gdrive/status").status_code != 401


def test_rate_limiter_ignores_forged_cookie_and_untrusted_xff(tmp_path: Path) -> None:
    client = TestClient(_make_app(tmp_path))
    for i in range(6):
        resp = client.post(
            "/api/v1/reload",
            headers={
                "cookie": f"knowgraph_sid=forged-{i}.deadbeef",
                "x-forwarded-for": f"203.0.113.{i + 1}",
            },
        )
        assert resp.status_code != 429
    limited = client.post(
        "/api/v1/reload",
        headers={
            "cookie": "knowgraph_sid=forged-99.cafebabe",
            "x-forwarded-for": "198.51.100.99",
        },
    )
    assert limited.status_code == 429
