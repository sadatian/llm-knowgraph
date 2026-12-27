"""Regression tests for Workstream 5.3: token rebinding, Shared Drives, and close_all_conns."""

from __future__ import annotations

import json
import urllib.parse
from pathlib import Path
from unittest.mock import MagicMock

from knowgraph_app.auth.session import SessionManager
from knowgraph_app.auth.tenant_cache import TenantCacheManager
from knowgraph_app.config import AppConfig
from knowgraph_app.storage.gdrive import GDriveBackend


def _make_config(tmp_path: Path) -> AppConfig:
    return AppConfig(
        root=tmp_path / "data",
        cache_dir=tmp_path / "cache",
        backend="local",
    )


def test_token_rebind_after_rest_service_initialized(tmp_path: Path) -> None:
    """Re-login with a new session refreshes tokens even after GDriveBackend._service is initialized."""
    seen_tokens: list[str] = []

    def fake_http_get(url: str, access_token: str) -> bytes:
        seen_tokens.append(access_token)
        return json.dumps({"files": []}).encode("utf-8")

    cfg = _make_config(tmp_path)
    tcm = TenantCacheManager(cfg, drive_http_get=fake_http_get)
    sm = SessionManager(secret="ws53-secret")

    sess_a, _ = sm.create_session(
        user_sub="user-1",
        email="u@example.com",
        name="User One",
        picture=None,
        access_token="token-a",
        refresh_token=None,
        expires_in=3600,
    )
    sess_a.selected_folder_id = "folder_abc123"

    ctx_a = tcm.get_or_build_gdrive_context(
        sess_a,
        sm,
        "folder_abc123",
        "My KG",
        force_rebuild=True,
    )
    assert isinstance(ctx_a.storage, GDriveBackend)
    assert ctx_a.storage._service is not None
    assert "token-a" in seen_tokens

    # Expire Session A and authenticate Session B for the same user_sub + folder_id
    sess_a.expires_at = 0
    seen_tokens.clear()

    sess_b, _ = sm.create_session(
        user_sub="user-1",
        email="u@example.com",
        name="User One",
        picture=None,
        access_token="token-b",
        refresh_token=None,
        expires_in=3600,
    )
    sess_b.selected_folder_id = "folder_abc123"

    # Re-bind via get_existing_gdrive_context even though _service is already initialized
    ctx_existing = tcm.get_existing_gdrive_context(sess_b, sm)
    assert ctx_existing is ctx_a
    ctx_existing.storage.list_files()
    assert seen_tokens == ["token-b"]

    # Re-bind via get_or_build_gdrive_context with Session C
    sess_b.expires_at = 0
    seen_tokens.clear()
    sess_c, _ = sm.create_session(
        user_sub="user-1",
        email="u@example.com",
        name="User One",
        picture=None,
        access_token="token-c",
        refresh_token=None,
        expires_in=3600,
    )
    ctx_c = tcm.get_or_build_gdrive_context(
        sess_c,
        sm,
        "folder_abc123",
        "My KG",
        force_rebuild=False,
    )
    assert ctx_c is ctx_a
    assert "token-c" in seen_tokens
    assert "token-a" not in seen_tokens
    assert "token-b" not in seen_tokens


def test_gdrive_shared_drives_params_on_root_and_children() -> None:
    """_resolve_root_folder_id and _list_children_batch pass Shared Drives params."""
    captured_urls: list[str] = []

    def fake_http_get(url: str, access_token: str) -> bytes:
        captured_urls.append(url)
        if "name+%3D+" in url or "name=" in url or "name%20%3D%20" in url:
            return json.dumps(
                {"files": [{"id": "root_shared_123", "name": "knowledge-graphs"}]}
            ).encode("utf-8")
        return json.dumps({"files": []}).encode("utf-8")

    backend = GDriveBackend(
        folder_id=None,
        folder_name="knowledge-graphs",
        access_token_provider=lambda: "tok-123",
        http_get=fake_http_get,
    )
    backend.list_files()

    assert len(captured_urls) == 2
    for u in captured_urls:
        parsed = urllib.parse.urlparse(u)
        qs = urllib.parse.parse_qs(parsed.query)
        assert qs.get("includeItemsFromAllDrives") == ["true"], f"missing param in {u}"
        assert qs.get("supportsAllDrives") == ["true"], f"missing param in {u}"


def test_tenant_cache_manager_calls_close_all_conns(tmp_path: Path) -> None:
    """TenantCacheManager calls close_all_conns() (not close_thread_conn()) on rebuild, purge, and close."""
    def fake_http_get(url: str, access_token: str) -> bytes:
        return json.dumps({"files": []}).encode("utf-8")

    cfg = _make_config(tmp_path)
    default_ctx = MagicMock()
    tcm = TenantCacheManager(cfg, default_context=default_ctx, drive_http_get=fake_http_get)
    sm = SessionManager(secret="ws53-secret")

    sess, _ = sm.create_session(
        user_sub="user-close",
        email="c@example.com",
        name="Closer",
        picture=None,
        access_token="tok-close",
        refresh_token=None,
        expires_in=3600,
    )

    ctx = tcm.get_or_build_gdrive_context(sess, sm, "folder_close_1", "Close KG")
    spy_all = MagicMock(wraps=ctx.reader.close_all_conns)
    spy_thread = MagicMock(wraps=ctx.reader.close_thread_conn)
    ctx.reader.close_all_conns = spy_all  # type: ignore[method-assign]
    ctx.reader.close_thread_conn = spy_thread  # type: ignore[method-assign]

    # Rebuild
    tcm.get_or_build_gdrive_context(sess, sm, "folder_close_1", "Close KG", force_rebuild=True)
    assert spy_all.call_count == 1
    assert spy_thread.call_count == 0

    # close_all
    tcm.close_all()
    assert spy_all.call_count == 2
    assert default_ctx.reader.close_all_conns.call_count == 1
    assert default_ctx.reader.close_thread_conn.call_count == 0
    assert spy_thread.call_count == 0

    # purge_user_caches
    tcm.purge_user_caches("user-close")
    assert spy_all.call_count == 3
    assert spy_thread.call_count == 0
