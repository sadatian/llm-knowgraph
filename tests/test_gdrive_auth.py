"""Tests for Google Drive GUI OAuth2 PKCE flow, folder browser, and directory selection."""

from __future__ import annotations

import json
import urllib.parse
from pathlib import Path
from typing import Any

from fastapi.testclient import TestClient

from knowgraph_app._json import dumps_bytes
from knowgraph_app.api.app import create_app
from knowgraph_app.auth.oauth import GDriveOAuthClient, GDriveOAuthConfig
from knowgraph_app.config import AppConfig


def _make_fake_oauth_client(users_by_code: dict[str, dict[str, Any]]) -> GDriveOAuthClient:
    tokens_to_user: dict[str, dict[str, Any]] = {}

    def _http(method: str, url: str, *, headers=None, body=None) -> tuple[int, bytes]:
        if "oauth2.googleapis.com/token" in url:
            form = urllib.parse.parse_qs((body or b"").decode("utf-8"))
            code = (form.get("code") or [""])[0]
            user = users_by_code.get(code)
            if not user:
                return 400, b'{"error":"invalid_grant"}'
            tok = f"access_{code}"
            tokens_to_user[tok] = user
            return 200, dumps_bytes(
                {
                    "access_token": tok,
                    "refresh_token": f"refresh_{code}",
                    "expires_in": 3600,
                    "token_type": "Bearer",
                }
            )
        if "openidconnect.googleapis.com/v1/userinfo" in url:
            auth = (headers or {}).get("Authorization", "")
            tok = auth.removeprefix("Bearer ").strip()
            user = tokens_to_user.get(tok)
            if not user:
                return 401, b'{"error":"unauthorized"}'
            return 200, dumps_bytes(user)
        if "oauth2.googleapis.com/revoke" in url:
            return 200, b"{}"
        return 404, b"{}"

    cfg = GDriveOAuthConfig(
        client_id="test-client-id.apps.googleusercontent.com",
        client_secret="test-client-secret",
        redirect_uri="http://127.0.0.1:8420/api/v1/auth/gdrive/callback",
    )
    return GDriveOAuthClient(cfg, http_request=_http)


def _make_mock_drive_http(folders_by_token: dict[str, dict[str, Any]], kg_root: Path):
    """Serve mock Google Drive REST v3 folder listing, folder inspect, and KG file downloads."""
    schema_bytes = (kg_root / "schema.json").read_bytes()
    index_bytes = (kg_root / "index.json").read_bytes()
    alpha_bytes = (kg_root / "graphs" / "alpha_pipeline.jsonl").read_bytes()

    def _http_get(url: str, access_token: str) -> bytes:
        user_folders = folders_by_token.get(access_token, {})
        parsed = urllib.parse.urlparse(url)
        qs = urllib.parse.parse_qs(parsed.query)

        # File download (?alt=media)
        if qs.get("alt") == ["media"]:
            fid = parsed.path.rsplit("/", 1)[-1]
            if fid == "f_schema":
                return schema_bytes
            if fid == "f_index":
                return index_bytes
            if fid == "f_alpha":
                return alpha_bytes
            raise AssertionError(f"Unexpected media fileId={fid}")

        # Single file/folder metadata GET /drive/v3/files/{id}
        if parsed.path.startswith("/drive/v3/files/") and parsed.path != "/drive/v3/files":
            fid = parsed.path.rsplit("/", 1)[-1]
            fmeta = user_folders.get(fid)
            if not fmeta:
                from knowgraph_app.storage.base import StorageError

                raise StorageError("Google Drive resource not found")
            return dumps_bytes(
                {
                    "id": fid,
                    "name": fmeta["name"],
                    "mimeType": "application/vnd.google-apps.folder",
                    "parents": ["root"],
                    "trashed": False,
                }
            )

        # List files GET /drive/v3/files?q=...
        q = (qs.get("q") or [""])[0]
        if "'root' in parents" in q:
            items = [
                {
                    "id": fid,
                    "name": meta["name"],
                    "mimeType": "application/vnd.google-apps.folder",
                    "parents": ["root"],
                    "modifiedTime": "2026-01-01T00:00:00Z",
                    "shared": False,
                }
                for fid, meta in user_folders.items()
            ]
            return dumps_bytes({"files": items})

        # Listing children of a selected KG folder or its graphs/ subdir
        for fid, _meta in user_folders.items():
            if f"'{fid}' in parents" in q:
                return dumps_bytes(
                    {
                        "files": [
                            {
                                "id": "f_schema",
                                "name": "schema.json",
                                "parents": [fid],
                                "size": str(len(schema_bytes)),
                                "modifiedTime": "2026-01-01T00:00:00Z",
                                "md5Checksum": "md5schema",
                                "mimeType": "application/json",
                            },
                            {
                                "id": "f_index",
                                "name": "index.json",
                                "parents": [fid],
                                "size": str(len(index_bytes)),
                                "modifiedTime": "2026-01-01T00:00:00Z",
                                "md5Checksum": "md5index",
                                "mimeType": "application/json",
                            },
                            {
                                "id": f"{fid}_graphs",
                                "name": "graphs",
                                "parents": [fid],
                                "mimeType": "application/vnd.google-apps.folder",
                            },
                        ]
                    }
                )
            if f"'{fid}_graphs' in parents" in q:
                return dumps_bytes(
                    {
                        "files": [
                            {
                                "id": "f_alpha",
                                "name": "alpha_pipeline.jsonl",
                                "parents": [f"{fid}_graphs"],
                                "size": str(len(alpha_bytes)),
                                "modifiedTime": "2026-01-01T00:00:00Z",
                                "md5Checksum": "md5alpha",
                                "mimeType": "application/jsonl",
                            }
                        ]
                    }
                )
        return dumps_bytes({"files": []})

    return _http_get


def test_gdrive_oauth_pkce_login_browse_select_and_logout(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    oauth_client = _make_fake_oauth_client(
        {
            "code_alice": {
                "sub": "google-sub-alice-001",
                "email": "alice@example.com",
                "name": "Alice",
                "picture": None,
            }
        }
    )
    drive_http = _make_mock_drive_http(
        {"access_code_alice": {"drive_folder_kg_1": {"name": "knowledge-graphs"}}},
        sample_kg_copy,
    )
    cfg = AppConfig(root=sample_kg_copy, cache_dir=cache_dir, layout_engine="scipy")
    app = create_app(cfg, auto_build=True, oauth_client=oauth_client, drive_http_get=drive_http)
    client = TestClient(app)

    # 1. Initial unauthenticated status
    st0 = client.get("/api/v1/auth/gdrive/status")
    assert st0.status_code == 200
    assert st0.headers["cache-control"] == "private, no-store, max-age=0"
    j0 = st0.json()
    assert j0["oauth_configured"] is True
    assert j0["authenticated"] is False
    assert j0["local_available"] is True

    # 2. Start OAuth login -> redirects to Google with PKCE S256 & sets HttpOnly tx cookie
    r_login = client.get("/api/v1/auth/gdrive/login", follow_redirects=False)
    assert r_login.status_code == 302
    loc = r_login.headers["location"]
    parsed = urllib.parse.urlparse(loc)
    qs = urllib.parse.parse_qs(parsed.query)
    assert parsed.hostname == "accounts.google.com"
    assert qs["code_challenge_method"] == ["S256"]
    assert "https://www.googleapis.com/auth/drive.readonly" in qs["scope"][0]
    state = qs["state"][0]

    # 3. Complete OAuth callback -> sets signed knowgraph_sid cookie & redirects to /#gdrive-picker
    r_cb = client.get(
        f"/api/v1/auth/gdrive/callback?code=code_alice&state={state}",
        follow_redirects=False,
    )
    assert r_cb.status_code == 302
    assert r_cb.headers["location"] == "/#gdrive-picker"

    # 4. Authenticated status never exposes tokens or raw user_sub
    st1 = client.get("/api/v1/auth/gdrive/status").json()
    assert st1["authenticated"] is True
    assert st1["user"]["email"] == "alice@example.com"
    assert "access_token" not in st1
    assert "refresh_token" not in st1
    assert "user_sub" not in st1
    csrf = st1["csrf_token"]
    assert csrf

    # 5. Browse Drive folders & inspect folder
    r_folders = client.get("/api/v1/gdrive/folders?parent_id=root")
    assert r_folders.status_code == 200
    assert r_folders.json()["folders"][0]["id"] == "drive_folder_kg_1"

    r_inspect = client.get("/api/v1/gdrive/folders/drive_folder_kg_1/inspect")
    assert r_inspect.status_code == 200
    assert r_inspect.json()["looks_like_kg"] is True
    assert r_inspect.json()["has_schema"] is True
    assert r_inspect.json()["has_graphs"] is True

    # 6. Select Drive directory -> builds isolated cache and switches active_mode to gdrive
    r_sel = client.post(
        "/api/v1/gdrive/select",
        json={"folder_id": "drive_folder_kg_1", "folder_name": "knowledge-graphs"},
        headers={"X-CSRF-Token": csrf},
    )
    assert r_sel.status_code == 200
    assert r_sel.json()["total_slugs"] == 1

    r_meta = client.get("/api/v1/meta")
    assert r_meta.status_code == 200
    assert r_meta.headers["cache-control"] == "private, no-store, max-age=0"
    assert "Cookie" in r_meta.headers["vary"]
    assert r_meta.json()["kpis"]["graph_count"] == 1

    # 7. Switch back to local without signing out
    r_local = client.post("/api/v1/gdrive/use-local", headers={"X-CSRF-Token": csrf})
    assert r_local.status_code == 200
    assert client.get("/api/v1/meta").json()["kpis"]["graph_count"] == 2

    # 8. Sign out -> clears session
    r_out = client.post("/api/v1/auth/gdrive/logout", headers={"X-CSRF-Token": csrf})
    assert r_out.status_code == 200
    assert client.get("/api/v1/auth/gdrive/status").json()["authenticated"] is False


def test_gdrive_only_mode_boots_cleanly_without_token(tmp_path: Path) -> None:
    cfg = AppConfig(
        root=tmp_path / "nonexistent",
        cache_dir=tmp_path / ".cache",
        backend="gdrive",
        gdrive_token=tmp_path / "missing_token.json",
        layout_engine="scipy",
    )
    app = create_app(cfg, auto_build=True)
    client = TestClient(app)

    r_health = client.get("/api/v1/health")
    assert r_health.status_code == 200
    assert r_health.json()["status"] == "auth_required"

    # Protected graph endpoints require authentication
    assert client.get("/api/v1/meta").status_code == 401
    assert client.get("/api/v1/search?q=test").status_code == 401


def test_oauth_config_blocks_tampered_non_google_endpoints(tmp_path: Path) -> None:
    cred_file = tmp_path / "credentials.json"
    cred_file.write_text(
        json.dumps(
            {
                "web": {
                    "client_id": "cid-123",
                    "client_secret": "sec-456",
                    "auth_uri": "https://evil.example.com/auth",
                    "token_uri": "https://evil.example.com/token",
                }
            }
        ),
        encoding="utf-8",
    )
    cfg = AppConfig(gdrive_credentials=cred_file)
    resolved = GDriveOAuthConfig.resolve(cfg)
    assert resolved is not None
    assert resolved.auth_uri.startswith("https://accounts.google.com/")
    assert resolved.token_uri.startswith("https://oauth2.googleapis.com/")
