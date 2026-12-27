"""Tests for Workstream 5.2: frontend warmup state and reload token alignment."""

from __future__ import annotations

from pathlib import Path
from typing import Any

from fastapi.testclient import TestClient

from knowgraph_app._json import dumps_bytes
from knowgraph_app.api.app import create_app
from knowgraph_app.auth.oauth import GDriveOAuthClient, GDriveOAuthConfig
from knowgraph_app.auth.session import SESSION_COOKIE
from knowgraph_app.config import AppConfig


def _make_graph_jsonl(slug: str, node_id: str, label: str) -> bytes:
    lines = [
        {
            "record_type": "_meta",
            "schema_version": "1.1.1",
            "graph_id": slug,
            "title": f"{slug} title",
            "summary": f"Test graph for {slug}",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
        },
        {
            "record_type": "node",
            "id": node_id,
            "type": "concept",
            "label": label,
            "summary": f"Summary for {label}",
            "aliases": [],
            "properties": {},
            "source": "gdrive",
            "confidence": 0.9,
            "evidence_tier": "user_assertion",
            "valid_from": "2026-01-01",
            "valid_to": None,
            "recorded_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "status": "active",
        },
    ]
    return b"\n".join(dumps_bytes(x) for x in lines) + b"\n"


class _StaticCall:
    def __init__(self, result: Any) -> None:
        self._result = result

    def execute(self) -> Any:
        return self._result


class _FakeDriveService:
    is_rest_shim: bool = True

    def __init__(self, schema_bytes: bytes, slug: str, graph_bytes: bytes) -> None:
        self._schema = schema_bytes
        self._slug = slug
        self._graph = graph_bytes
        self._last_q = ""

    def files(self) -> _FakeDriveService:
        return self

    def list(self, *, q: str = "", **_kwargs: Any) -> _StaticCall:
        if "sub_graphs" in q:
            return _StaticCall(
                {
                    "files": [
                        {
                            "id": f"file_{self._slug}",
                            "name": f"{self._slug}.jsonl",
                            "parents": ["sub_graphs"],
                            "size": str(len(self._graph)),
                            "modifiedTime": "2026-01-01T00:00:00Z",
                            "md5Checksum": f"md5_{self._slug}",
                            "mimeType": "application/jsonl",
                        }
                    ]
                }
            )
        return _StaticCall(
            {
                "files": [
                    {
                        "id": "file_schema",
                        "name": "schema.json",
                        "parents": ["root_dir"],
                        "size": str(len(self._schema)),
                        "modifiedTime": "2026-01-01T00:00:00Z",
                        "md5Checksum": "md5_schema",
                        "mimeType": "application/json",
                    },
                    {
                        "id": "sub_graphs",
                        "name": "graphs",
                        "parents": ["root_dir"],
                        "mimeType": "application/vnd.google-apps.folder",
                    },
                ]
            }
        )

    def get_media(self, *, fileId: str) -> _StaticCall:
        if fileId == "file_schema":
            return _StaticCall(self._schema)
        if fileId == f"file_{self._slug}":
            return _StaticCall(self._graph)
        raise FileNotFoundError(fileId)


def test_health_exposes_build_error_and_reload_requires_token(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    cfg = AppConfig(
        root=sample_kg_copy,
        cache_dir=cache_dir,
        layout_engine="scipy",
        reload_token="admin-secret",
        lazy_build=True,
    )
    app = create_app(cfg, auto_build=False)
    with TestClient(app) as client:
        # Not yet built and no manifest on disk: ready=False, reload_requires_token=True
        app.state.ready = False
        app.state.build_error = None
        h = client.get("/api/v1/health").json()
        assert h["status"] == "ok"
        assert h["ready"] is False
        assert h["build_error"] is None
        assert h["reload_requires_token"] is True

        # Surface build_error when background build fails
        app.state.build_error = "Simulated compiler failure"
        h_err = client.get("/api/v1/health").json()
        assert h_err["ready"] is False
        assert h_err["build_error"] == "Simulated compiler failure"

        # Unauthenticated caller hitting default_ctx reload with token configured gets 401
        resp = client.post("/api/v1/reload")
        assert resp.status_code == 401


def test_health_reload_requires_token_false_when_unconfigured(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    cfg = AppConfig(
        root=sample_kg_copy,
        cache_dir=cache_dir,
        layout_engine="scipy",
        reload_token=None,
    )
    app = create_app(cfg, auto_build=True)
    with TestClient(app) as client:
        h = client.get("/api/v1/health").json()
        assert h["ready"] is True
        assert h["build_error"] is None
        assert h["reload_requires_token"] is False


def test_authenticated_gdrive_user_can_reload_own_tenant_without_admin_token(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    schema_bytes = (sample_kg_copy / "schema.json").read_bytes()
    graph_bytes = _make_graph_jsonl("alice_graph", "n_alice_1", "Alice Concept")
    file_map = {"file_schema": schema_bytes, "file_alice_graph": graph_bytes}

    oauth_client = GDriveOAuthClient(
        GDriveOAuthConfig(
            client_id="cid",
            client_secret="csec",
            redirect_uri="http://testserver/api/v1/auth/gdrive/callback",
        )
    )
    cfg = AppConfig(
        root=sample_kg_copy,
        cache_dir=cache_dir,
        layout_engine="scipy",
        reload_token="super-admin-token",
    )
    app = create_app(
        cfg,
        auto_build=True,
        oauth_client=oauth_client,
        drive_service_factory=lambda _sess, _fid, _fname: _FakeDriveService(
            schema_bytes, "alice_graph", graph_bytes
        ),
        drive_http_get=lambda _tok, fid: file_map[fid],
    )

    with TestClient(app) as client:
        # Unauthenticated caller on default_ctx still requires admin reload token
        assert client.get("/api/v1/health").json()["reload_requires_token"] is True
        assert client.post("/api/v1/reload").status_code == 401

        # Create an authenticated session for Alice
        sess, signed_cookie = app.state.session_manager.create_session(
            user_sub="sub-alice",
            email="alice@example.com",
            name="Alice",
            picture=None,
            access_token="tok-alice",
            refresh_token="ref-alice",
            expires_in=3600,
        )
        client.cookies.set(SESSION_COOKIE, signed_cookie)
        csrf = sess.csrf_token

        # Select Alice's private Drive folder
        sel = client.post(
            "/api/v1/gdrive/select",
            json={"folder_id": "folder_alice_1", "folder_name": "Alice KG"},
            headers={"X-CSRF-Token": csrf},
        )
        assert sel.status_code == 200, sel.text

        # Health for Alice's own tenant reports reload_requires_token = False
        h_alice = client.get("/api/v1/health").json()
        assert h_alice["status"] == "ok"
        assert h_alice["reload_requires_token"] is False
        assert h_alice["build_error"] is None

        # Alice reloading WITHOUT CSRF token is blocked (403)
        assert client.post("/api/v1/reload").status_code == 403

        # Alice reloading her own tenant WITH CSRF token succeeds (200) without admin token
        r_ok = client.post("/api/v1/reload", headers={"X-CSRF-Token": csrf})
        assert r_ok.status_code == 200, r_ok.text
        assert r_ok.json()["status"] == "ok"

        # If Alice switches back to local (default_ctx), admin token is required again
        sw = client.post("/api/v1/gdrive/use-local", headers={"X-CSRF-Token": csrf})
        assert sw.status_code == 200
        assert client.get("/api/v1/health").json()["reload_requires_token"] is True
        assert client.post("/api/v1/reload", headers={"X-CSRF-Token": csrf}).status_code == 401
        assert (
            client.post(
                "/api/v1/reload",
                headers={"X-CSRF-Token": csrf, "Authorization": "Bearer super-admin-token"},
            ).status_code
            == 200
        )


def test_frontend_warmup_and_error_banner_markers() -> None:
    static_dir = Path(__file__).resolve().parent.parent / "src" / "knowgraph_app" / "static"
    index_html = (static_dir / "index.html").read_text(encoding="utf-8")
    main_js = (static_dir / "js" / "main.js").read_text(encoding="utf-8")
    api_js = (static_dir / "js" / "api.js").read_text(encoding="utf-8")

    assert 'id="build-error-banner"' in index_html
    assert "Warming cache..." in main_js
    assert "waitForReady" in main_js
    assert "build_error" in main_js
    assert "reload_requires_token" in main_js
    assert "X-Knowgraph-Reload-Token" in api_js
