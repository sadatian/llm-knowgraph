"""Red-team security & multi-user cache isolation verification tests."""

from __future__ import annotations

import os
import stat
import urllib.parse
from pathlib import Path
from typing import Any

from fastapi.testclient import TestClient

from knowgraph_app._json import dumps_bytes
from knowgraph_app.api.app import create_app
from knowgraph_app.auth.oauth import GDriveOAuthClient, GDriveOAuthConfig
from knowgraph_app.auth.session import SESSION_COOKIE
from knowgraph_app.auth.tenant_cache import hash_tenant_component
from knowgraph_app.config import AppConfig


def _build_graph_jsonl(slug: str, node_id: str, secret_label: str, secret_summary: str) -> bytes:
    lines = [
        {
            "record_type": "_meta",
            "schema_version": "1.1.1",
            "graph_id": slug,
            "title": f"{slug} title",
            "summary": f"Private graph for {slug}",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
        },
        {
            "record_type": "node",
            "id": node_id,
            "type": "concept",
            "label": secret_label,
            "summary": secret_summary,
            "aliases": [],
            "properties": {"secret_tag": secret_label},
            "source": "private-drive",
            "confidence": 0.95,
            "evidence_tier": "user_assertion",
            "valid_from": "2026-01-01",
            "valid_to": None,
            "recorded_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "status": "active",
        },
    ]
    return b"\n".join(dumps_bytes(x) for x in lines) + b"\n"


class _MockTenantDriveService:
    """In-memory Google Drive service serving a single tenant's private graph."""

    def __init__(self, schema_bytes: bytes, slug: str, graph_bytes: bytes) -> None:
        self._schema = schema_bytes
        self._slug = slug
        self._graph = graph_bytes

    def files(self) -> _MockTenantDriveService:
        return self

    def list(self, *, q: str = "", **_kwargs: Any) -> _MockTenantDriveService:
        self._last_q = q
        return self

    def execute(self) -> dict[str, Any]:
        q = getattr(self, "_last_q", "")
        if "sub_graphs" in q:
            return {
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
        return {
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

    def get_media(self, *, fileId: str) -> Any:
        # Used only if googleapiclient path is called; we expose is_rest_shim=True below
        return self

    is_rest_shim: bool = True


class _MockRestTenantService:
    """Minimal REST-shim Drive service compatible with GDriveBackend."""

    is_rest_shim: bool = True

    def __init__(self, schema_bytes: bytes, slug: str, graph_bytes: bytes) -> None:
        self._schema = schema_bytes
        self._slug = slug
        self._graph = graph_bytes

    def files(self) -> _MockRestTenantFiles:
        return _MockRestTenantFiles(self._schema, self._slug, self._graph)


class _MockRestTenantFiles:
    def __init__(self, schema_bytes: bytes, slug: str, graph_bytes: bytes) -> None:
        self._schema = schema_bytes
        self._slug = slug
        self._graph = graph_bytes

    def list(self, *, q: str = "", **_kwargs: Any) -> _StaticCall:
        if "'sub_graphs' in parents" in q:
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
                        "parents": ["dir"],
                        "size": str(len(self._schema)),
                        "modifiedTime": "2026-01-01T00:00:00Z",
                        "md5Checksum": "md5_schema",
                        "mimeType": "application/json",
                    },
                    {
                        "id": "sub_graphs",
                        "name": "graphs",
                        "parents": ["dir"],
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
        raise AssertionError(f"Unexpected fileId {fileId}")


class _StaticCall:
    def __init__(self, payload: Any) -> None:
        self._payload = payload

    def execute(self) -> Any:
        return self._payload


def _login_user(client: TestClient, code: str) -> str:
    r1 = client.get("/api/v1/auth/gdrive/login", follow_redirects=False)
    assert r1.status_code == 302
    state = urllib.parse.parse_qs(urllib.parse.urlparse(r1.headers["location"]).query)["state"][0]
    r2 = client.get(f"/api/v1/auth/gdrive/callback?code={code}&state={state}", follow_redirects=False)
    assert r2.status_code == 302
    assert r2.headers["location"] == "/#gdrive-picker"
    st = client.get("/api/v1/auth/gdrive/status").json()
    assert st["authenticated"] is True
    return str(st["csrf_token"])


def _make_multi_user_app(sample_kg_copy: Path, cache_dir: Path):
    schema_bytes = (sample_kg_copy / "schema.json").read_bytes()
    alice_graph = _build_graph_jsonl(
        "alice_secret_graph",
        "concept:alice_secret_key",
        "ALICE_TOP_SECRET_ALPHA",
        "Confidential Alice payload 998877",
    )
    bob_graph = _build_graph_jsonl(
        "bob_private_graph",
        "concept:bob_private_key",
        "BOB_TOP_SECRET_OMEGA",
        "Confidential Bob payload 112233",
    )
    shared_graph = _build_graph_jsonl(
        "shared_team_graph",
        "concept:shared_item",
        "SHARED_ITEM_LABEL",
        "Shared team summary",
    )

    users = {
        "code_alice": {"sub": "sub_alice_111", "email": "alice@corp.test", "name": "Alice"},
        "code_bob": {"sub": "sub_bob_222", "email": "bob@corp.test", "name": "Bob"},
    }
    tok_to_user: dict[str, dict[str, str]] = {}

    def _oauth_http(method: str, url: str, *, headers=None, body=None) -> tuple[int, bytes]:
        if "oauth2.googleapis.com/token" in url:
            form = urllib.parse.parse_qs((body or b"").decode("utf-8"))
            code = (form.get("code") or [""])[0]
            u = users.get(code)
            if not u:
                return 400, b'{"error":"invalid_grant"}'
            tok = f"tok_{code}"
            tok_to_user[tok] = u
            return 200, dumps_bytes({"access_token": tok, "expires_in": 3600})
        if "openidconnect.googleapis.com/v1/userinfo" in url:
            tok = (headers or {}).get("Authorization", "").removeprefix("Bearer ").strip()
            u = tok_to_user.get(tok)
            return (200, dumps_bytes(u)) if u else (401, b"{}")
        return 200, b"{}"

    oauth_client = GDriveOAuthClient(
        GDriveOAuthConfig(
            client_id="multi-user-cid",
            client_secret="multi-user-sec",
            redirect_uri="http://127.0.0.1:8420/api/v1/auth/gdrive/callback",
        ),
        http_request=_oauth_http,
    )

    def _service_factory(session, folder_id: str, _folder_name: str):
        if folder_id == "shared_folder_999":
            return _MockRestTenantService(schema_bytes, "shared_team_graph", shared_graph)
        if session.user_sub == "sub_alice_111":
            return _MockRestTenantService(schema_bytes, "alice_secret_graph", alice_graph)
        return _MockRestTenantService(schema_bytes, "bob_private_graph", bob_graph)

    cfg = AppConfig(
        root=sample_kg_copy,
        cache_dir=cache_dir,
        backend="gdrive",
        gdrive_token=cache_dir / "nonexistent_token.json",
        layout_engine="scipy",
    )
    return create_app(
        cfg,
        auto_build=False,
        oauth_client=oauth_client,
        drive_service_factory=_service_factory,
    )


def test_multi_user_complete_cache_and_api_isolation(sample_kg_copy: Path, cache_dir: Path) -> None:
    app = _make_multi_user_app(sample_kg_copy, cache_dir)
    alice = TestClient(app)
    bob = TestClient(app)
    anon = TestClient(app)

    alice_csrf = _login_user(alice, "code_alice")
    bob_csrf = _login_user(bob, "code_bob")

    # Select different Drive folders
    assert alice.post(
        "/api/v1/gdrive/select",
        json={"folder_id": "folder_alice_01", "folder_name": "Alice Drive"},
        headers={"X-CSRF-Token": alice_csrf},
    ).status_code == 200
    assert bob.post(
        "/api/v1/gdrive/select",
        json={"folder_id": "folder_bob_02", "folder_name": "Bob Drive"},
        headers={"X-CSRF-Token": bob_csrf},
    ).status_code == 200

    # 1. Anonymous caller gets 401 on all data endpoints
    assert anon.get("/api/v1/meta").status_code == 401
    assert anon.get("/api/v1/search?q=ALICE").status_code == 401
    assert anon.get("/api/v1/graphs/alice_secret_graph/skeleton").status_code == 401

    # 2. Alice sees ONLY Alice's data; Bob sees ONLY Bob's data
    a_meta = alice.get("/api/v1/meta")
    b_meta = bob.get("/api/v1/meta")
    assert a_meta.status_code == 200 and b_meta.status_code == 200
    assert [h["id"] for h in a_meta.json()["hubs"]] == ["alice_secret_graph"]
    assert [h["id"] for h in b_meta.json()["hubs"]] == ["bob_private_graph"]

    # Cross-user direct slug/record/raw/search access must fail or return 0 hits
    assert bob.get("/api/v1/graphs/alice_secret_graph/skeleton").status_code == 404
    assert bob.get("/api/v1/graphs/alice_secret_graph/records/concept:alice_secret_key").status_code == 404
    assert bob.get("/api/v1/search?q=ALICE_TOP_SECRET_ALPHA").json()["count"] == 0
    assert alice.get("/api/v1/search?q=BOB_TOP_SECRET_OMEGA").json()["count"] == 0
    assert alice.get("/api/v1/search?q=ALICE_TOP_SECRET_ALPHA").json()["count"] == 1
    assert bob.get("/api/v1/search?q=BOB_TOP_SECRET_OMEGA").json()["count"] == 1

    # 3. HTTP cache headers & security headers prevent shared proxy/CDN leakage
    for resp in (a_meta, b_meta):
        assert resp.headers["cache-control"] == "private, no-store, max-age=0"
        assert "Cookie" in resp.headers["vary"]
        assert "content-security-policy" in resp.headers
        assert resp.headers["x-frame-options"] == "DENY"
        assert resp.headers["x-content-type-options"] == "nosniff"

    # 4. ETag / 304 isolation: Bob sending Alice's ETag NEVER gets 304
    alice_etag = a_meta.headers["etag"]
    bob_etag = b_meta.headers["etag"]
    assert alice_etag != bob_etag
    bob_probe = bob.get("/api/v1/meta", headers={"If-None-Match": alice_etag})
    assert bob_probe.status_code == 200
    assert [h["id"] for h in bob_probe.json()["hubs"]] == ["bob_private_graph"]

    # 5. Disk cache isolation & 0700/0600 filesystem permissions
    alice_dir = (
        cache_dir
        / "users"
        / hash_tenant_component("user", "sub_alice_111")
        / hash_tenant_component("folder", "folder_alice_01")
    )
    bob_dir = (
        cache_dir
        / "users"
        / hash_tenant_component("user", "sub_bob_222")
        / hash_tenant_component("folder", "folder_bob_02")
    )
    assert alice_dir.is_dir() and bob_dir.is_dir() and alice_dir != bob_dir
    assert stat.S_IMODE(os.stat(alice_dir).st_mode) == 0o700
    assert stat.S_IMODE(os.stat(alice_dir / "store.sqlite").st_mode) == 0o600
    assert stat.S_IMODE(os.stat(alice_dir / "manifest.json").st_mode) == 0o600

    # 6. Same shared folder selected by both users STILL uses separate caches & distinct ETags
    assert alice.post(
        "/api/v1/gdrive/select",
        json={"folder_id": "shared_folder_999", "folder_name": "Shared"},
        headers={"X-CSRF-Token": alice_csrf},
    ).status_code == 200
    assert bob.post(
        "/api/v1/gdrive/select",
        json={"folder_id": "shared_folder_999", "folder_name": "Shared"},
        headers={"X-CSRF-Token": bob_csrf},
    ).status_code == 200
    a_shared_etag = alice.get("/api/v1/meta").headers["etag"]
    b_shared_etag = bob.get("/api/v1/meta").headers["etag"]
    assert a_shared_etag != b_shared_etag
    assert bob.get("/api/v1/meta", headers={"If-None-Match": a_shared_etag}).status_code == 200

    # 7. Alice logout purges Alice's disk caches without touching Bob's session or caches
    assert alice.post("/api/v1/auth/gdrive/logout?clear_cache=true", headers={"X-CSRF-Token": alice_csrf}).status_code == 200
    assert not alice_dir.exists()
    assert bob_dir.is_dir()
    assert alice.get("/api/v1/meta").status_code == 401
    assert bob.get("/api/v1/meta").status_code == 200


def test_oauth_login_csrf_replay_cookie_tampering_and_input_validation(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    app = _make_multi_user_app(sample_kg_copy, cache_dir)
    alice = TestClient(app)
    attacker = TestClient(app)

    # 1. Login CSRF: attacker tries to inject Alice's OAuth state without Alice's HttpOnly tx cookie
    r1 = alice.get("/api/v1/auth/gdrive/login", follow_redirects=False)
    state = urllib.parse.parse_qs(urllib.parse.urlparse(r1.headers["location"]).query)["state"][0]
    r_csrf_cb = attacker.get(
        f"/api/v1/auth/gdrive/callback?code=code_alice&state={state}",
        follow_redirects=False,
    )
    assert r_csrf_cb.status_code == 302
    assert r_csrf_cb.headers["location"] == "/#gdrive-error=oauth_failed"
    assert attacker.get("/api/v1/auth/gdrive/status").json()["authenticated"] is False

    # 2. Tampered / forged session cookie is rejected
    attacker.cookies.set(SESSION_COOKIE, "forged_sid.deadbeef")
    assert attacker.get("/api/v1/auth/gdrive/status").json()["authenticated"] is False
    assert attacker.get("/api/v1/meta").status_code == 401

    # 3. Missing/invalid CSRF token & cross-site Sec-Fetch-Site blocked on POST
    csrf = _login_user(alice, "code_alice")
    assert alice.post(
        "/api/v1/gdrive/select",
        json={"folder_id": "folder_alice_01"},
    ).status_code == 403
    assert alice.post(
        "/api/v1/gdrive/select",
        json={"folder_id": "folder_alice_01"},
        headers={"X-CSRF-Token": "wrong-token"},
    ).status_code == 403

    # Valid select first
    assert alice.post(
        "/api/v1/gdrive/select",
        json={"folder_id": "folder_alice_01"},
        headers={"X-CSRF-Token": csrf},
    ).status_code == 200

    # Cross-site POST to /reload rejected even with valid CSRF token
    assert alice.post(
        "/api/v1/reload",
        headers={"X-CSRF-Token": csrf, "Sec-Fetch-Site": "cross-site"},
    ).status_code == 403

    # 4. Drive query injection & invalid folder IDs rejected
    for bad_id in ("' or '1'='1", "../etc/passwd", "folder/sub", "bad id with spaces"):
        r_bad = alice.post(
            "/api/v1/gdrive/select",
            json={"folder_id": bad_id},
            headers={"X-CSRF-Token": csrf},
        )
        assert r_bad.status_code == 400

    # 5. /raw path traversal & cross-slug file read blocked
    assert alice.get("/api/v1/graphs/alice_secret_graph/raw?file=../../etc/passwd").status_code == 400
    assert alice.get("/api/v1/graphs/alice_secret_graph/raw?file=graphs/bob_private_graph.jsonl").status_code == 400
    assert alice.get("/api/v1/graphs/alice_secret_graph/raw?file=deltas/bob_private_graph__1.jsonl").status_code == 400
    assert alice.get("/api/v1/graphs/alice_secret_graph/raw?file=graph").status_code == 200
