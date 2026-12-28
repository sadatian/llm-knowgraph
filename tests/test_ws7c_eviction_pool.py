"""Unit tests for Phase 7 WS7-C: multi-tenant eviction, GDrive pooling/cache, pure ASGI headers."""

from __future__ import annotations

import asyncio
import json
import time
import urllib.parse
from pathlib import Path
from typing import Any

import brotli
import pytest
from fastapi.testclient import TestClient

from knowgraph_app.api.app import BrotliMiddleware, SecurityHeadersMiddleware, create_app
from knowgraph_app.auth.session import SessionManager
from knowgraph_app.auth.tenant_cache import TenantCacheManager, hash_tenant_component
from knowgraph_app.config import AppConfig
from knowgraph_app.storage.gdrive import GDriveBackend


def _make_fake_drive_http(
    files_by_folder: dict[str, list[dict[str, Any]]],
    contents_by_id: dict[str, bytes],
):
    """Return a fake Drive v3 REST http_get callable plus a GET counter for media downloads."""
    media_gets: list[str] = []

    def _http_get(url: str, access_token: str) -> bytes:
        parsed = urllib.parse.urlsplit(url)
        qs = urllib.parse.parse_qs(parsed.query)
        if parsed.path == "/drive/v3/files":
            q = (qs.get("q") or [""])[0]
            items: list[dict[str, Any]] = []
            for fid, children in files_by_folder.items():
                if f"'{fid}' in parents" in q:
                    items.extend(children)
            return json.dumps({"files": items}).encode("utf-8")
        if parsed.path.startswith("/drive/v3/files/") and qs.get("alt") == ["media"]:
            fid = parsed.path.rsplit("/", 1)[-1]
            media_gets.append(fid)
            return contents_by_id[fid]
        raise AssertionError(f"Unexpected fake Drive URL: {url}")

    return _http_get, media_gets


def test_config_parses_max_tenants_and_idle_ttl(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("KNOWGRAPH_MAX_TENANTS", raising=False)
    monkeypatch.delenv("KNOWGRAPH_TENANT_IDLE_TTL_SECONDS", raising=False)
    defaults = AppConfig.from_env()
    assert defaults.max_tenants == 8
    assert defaults.tenant_idle_ttl_seconds == 1800

    monkeypatch.setenv("KNOWGRAPH_MAX_TENANTS", "5")
    monkeypatch.setenv("KNOWGRAPH_TENANT_IDLE_TTL_SECONDS", "120")
    custom = AppConfig.from_env()
    assert custom.max_tenants == 5
    assert custom.tenant_idle_ttl_seconds == 120

    monkeypatch.setenv("KNOWGRAPH_MAX_TENANTS", "0")
    monkeypatch.setenv("KNOWGRAPH_TENANT_IDLE_TTL_SECONDS", "-10")
    clamped = AppConfig.from_env()
    assert clamped.max_tenants == 1
    assert clamped.tenant_idle_ttl_seconds == 0


def test_tenant_cache_cycles_30_users_bounded_lru_and_idle_reap(tmp_path: Path) -> None:
    folder_id = "sharedFolder123"
    schema_bytes = json.dumps({"schema_version": "1.1.1", "node_types": [], "edge_types": []}).encode()
    http_get, _ = _make_fake_drive_http(
        files_by_folder={
            folder_id: [
                {
                    "id": "schemaFile1",
                    "name": "schema.json",
                    "parents": [folder_id],
                    "size": str(len(schema_bytes)),
                    "modifiedTime": "2026-01-01T00:00:00Z",
                    "md5Checksum": "abc123",
                    "mimeType": "application/json",
                }
            ]
        },
        contents_by_id={"schemaFile1": schema_bytes},
    )

    cfg = AppConfig(
        cache_dir=tmp_path / "cache",
        max_tenants=4,
        tenant_idle_ttl_seconds=60,
    )
    sm = SessionManager(secret="test-secret", ttl_seconds=600)
    tm = TenantCacheManager(cfg, drive_http_get=http_get)
    sm.set_on_user_expired(tm.purge_user_caches)

    for i in range(30):
        user_sub = f"user-{i}"
        sess, _ = sm.create_session(
            user_sub=user_sub,
            email=f"{user_sub}@example.com",
            name=f"User {i}",
            picture=None,
            access_token=f"tok-{i}",
            refresh_token=None,
            expires_in=3600,
        )
        sess.selected_folder_id = folder_id
        tm.get_or_build_gdrive_context(sess, sm, folder_id, "Shared Folder")
        assert tm.active_count() <= 4

    assert tm.active_count() == 4
    # Oldest users evicted; newest users retained
    assert ("user-0", folder_id) not in tm._contexts
    assert ("user-29", folder_id) in tm._contexts

    # Idle TTL reaping evicts stale entries only
    now = time.monotonic()
    with tm._lock:
        tm._last_accessed[("user-26", folder_id)] = now - 120.0
    assert tm.reap_idle(now=now) == 1
    assert tm.active_count() == 3
    assert ("user-26", folder_id) not in tm._contexts
    assert ("user-29", folder_id) in tm._contexts


def test_session_expiry_pruning_triggers_purge_user_caches(tmp_path: Path) -> None:
    folder_id = "folderABC"
    schema_bytes = json.dumps({"schema_version": "1.1.1", "node_types": [], "edge_types": []}).encode()
    http_get, _ = _make_fake_drive_http(
        files_by_folder={
            folder_id: [
                {
                    "id": "schemaFileA",
                    "name": "schema.json",
                    "parents": [folder_id],
                    "size": str(len(schema_bytes)),
                    "modifiedTime": "2026-01-01T00:00:00Z",
                    "md5Checksum": "aaa",
                    "mimeType": "application/json",
                }
            ]
        },
        contents_by_id={"schemaFileA": schema_bytes},
    )

    cfg = AppConfig(cache_dir=tmp_path / "cache", max_tenants=8, tenant_idle_ttl_seconds=1800)
    sm = SessionManager(secret="test-secret", ttl_seconds=300)
    tm = TenantCacheManager(cfg, drive_http_get=http_get)
    sm.set_on_user_expired(tm.purge_user_caches)

    sess_a, _ = sm.create_session(
        user_sub="alice",
        email="alice@example.com",
        name="Alice",
        picture=None,
        access_token="tok-a",
        refresh_token=None,
        expires_in=3600,
    )
    sess_b, _ = sm.create_session(
        user_sub="alice",
        email="alice@example.com",
        name="Alice",
        picture=None,
        access_token="tok-b",
        refresh_token=None,
        expires_in=3600,
    )
    sess_a.selected_folder_id = folder_id
    tm.get_or_build_gdrive_context(sess_a, sm, folder_id, "Alice Folder")
    user_dir = tm.users_root / hash_tenant_component("user", "alice")
    assert user_dir.exists()
    assert tm.active_count() == 1

    # Expire only session A: session B is still active so cache must remain
    sess_a.last_seen_at = time.time() - (sm.ttl_seconds + 10)
    assert sm.has_active_sessions_for_user("alice") is True
    assert user_dir.exists()
    assert tm.active_count() == 1

    # Expire session B: no active sessions left, purge_user_caches must fire
    sess_b.last_seen_at = time.time() - (sm.ttl_seconds + 10)
    assert sm.has_active_sessions_for_user("alice") is False
    assert tm.active_count() == 0
    assert not user_dir.exists()


def test_gdrive_read_bytes_cache_keyed_by_file_id_and_mtime_and_isolated() -> None:
    folder_id = "driveFolder1"
    current_mtime = ["2026-01-01T00:00:00Z"]
    current_body = [b'{"id":"n1","v":1}\n']

    media_gets: list[str] = []

    def _http_get(url: str, access_token: str) -> bytes:
        parsed = urllib.parse.urlsplit(url)
        qs = urllib.parse.parse_qs(parsed.query)
        if parsed.path == "/drive/v3/files":
            return json.dumps(
                {
                    "files": [
                        {
                            "id": "file1",
                            "name": "g1.jsonl",
                            "parents": [folder_id],
                            "size": str(len(current_body[0])),
                            "modifiedTime": current_mtime[0],
                            "mimeType": "application/octet-stream",
                        }
                    ]
                }
            ).encode("utf-8")
        if parsed.path == "/drive/v3/files/file1" and qs.get("alt") == ["media"]:
            media_gets.append(f"{access_token}:{current_mtime[0]}")
            return current_body[0]
        raise AssertionError(f"Unexpected URL: {url}")

    backend_a = GDriveBackend(
        folder_id=folder_id,
        access_token_provider=lambda: "userA-token",
        http_get=_http_get,
    )
    backend_b = GDriveBackend(
        folder_id=folder_id,
        access_token_provider=lambda: "userB-token",
        http_get=_http_get,
    )

    # First read fetches; repeated reads for same (file_id, mtime_ns) hit cache
    assert backend_a.read_bytes("g1.jsonl") == b'{"id":"n1","v":1}\n'
    assert backend_a.read_bytes("g1.jsonl") == b'{"id":"n1","v":1}\n'
    assert len(media_gets) == 1

    # Different backend instance MUST NOT share cache
    assert backend_b.read_bytes("g1.jsonl") == b'{"id":"n1","v":1}\n'
    assert len(media_gets) == 2

    # Changed mtime_ns invalidates cache and re-fetches
    current_mtime[0] = "2026-01-02T00:00:00Z"
    current_body[0] = b'{"id":"n1","v":2}\n'
    backend_a.list_files()
    assert backend_a.read_bytes("g1.jsonl") == b'{"id":"n1","v":2}\n'
    assert len(media_gets) == 3


def test_pure_asgi_security_headers_and_no_base_http_middleware(tmp_path: Path) -> None:
    cfg = AppConfig(
        root=tmp_path / "nonexistent-root",
        cache_dir=tmp_path / "cache",
        require_auth=True,
    )
    app = create_app(cfg, auto_build=False)

    middleware_classes = [m.cls for m in app.user_middleware]
    assert SecurityHeadersMiddleware in middleware_classes
    assert not any(cls.__name__ == "BaseHTTPMiddleware" for cls in middleware_classes)

    with TestClient(app) as client:
        ok_resp = client.get("/healthz")
        assert ok_resp.status_code == 200
        assert ok_resp.headers["x-content-type-options"] == "nosniff"
        assert ok_resp.headers["x-frame-options"] == "DENY"
        assert ok_resp.headers["referrer-policy"] == "no-referrer"
        assert ok_resp.headers["permissions-policy"] == "camera=(), microphone=(), geolocation=()"
        assert "script-src 'self';" in ok_resp.headers["content-security-policy"]
        assert "unpkg.com" not in ok_resp.headers["content-security-policy"]

        unauth_resp = client.get("/api/v1/meta")
        assert unauth_resp.status_code == 401
        assert "script-src 'self';" in unauth_resp.headers["content-security-policy"]
        assert unauth_resp.headers["x-frame-options"] == "DENY"


def test_brotli_middleware_offloads_large_payload_to_thread() -> None:
    large_payload = b"knowgraph-payload-" * 2000  # ~36 KB > 16 KB threshold

    async def dummy_app(scope, receive, send):
        await send(
            {
                "type": "http.response.start",
                "status": 200,
                "headers": [(b"content-type", b"application/json")],
            }
        )
        await send({"type": "http.response.body", "body": large_payload, "more_body": False})

    middleware = BrotliMiddleware(dummy_app, minimum_size=512, quality=4)
    sent: list[dict[str, Any]] = []

    async def _run():
        scope = {
            "type": "http",
            "method": "GET",
            "path": "/big",
            "headers": [(b"accept-encoding", b"br")],
        }

        async def receive():
            return {"type": "http.request", "body": b"", "more_body": False}

        async def send(msg):
            sent.append(msg)

        await middleware(scope, receive, send)

    asyncio.run(_run())
    assert len(sent) == 2
    headers = {k.lower(): v for k, v in sent[0]["headers"]}
    assert headers[b"content-encoding"] == b"br"
    assert brotli.decompress(sent[1]["body"]) == large_payload
