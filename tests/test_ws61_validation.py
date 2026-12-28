"""Workstream 6.1 tests: Sec-Fetch-Site CSRF hardening on auth_routes."""

from __future__ import annotations

from pathlib import Path

import pytest
from fastapi.testclient import TestClient

from knowgraph_app.api.app import create_app
from knowgraph_app.auth.session import SESSION_COOKIE
from knowgraph_app.config import AppConfig


def _make_client(tmp_path: Path) -> tuple[TestClient, object]:
    cfg = AppConfig(
        backend="local",
        root=tmp_path / "kg",
        cache_dir=tmp_path / "cache",
        lazy_build=True,
    )
    app = create_app(cfg, auto_build=False)
    return TestClient(app), app


@pytest.mark.parametrize("header_value", ["cross-site", "Cross-Site", " CROSS-SITE "])
@pytest.mark.parametrize(
    ("path", "json_body"),
    [
        ("/api/v1/auth/gdrive/logout", None),
        ("/api/v1/gdrive/select", {"folder_id": "abc123"}),
        ("/api/v1/gdrive/use-local", None),
    ],
)
def test_auth_post_routes_block_cross_site_unauthenticated(
    tmp_path: Path,
    header_value: str,
    path: str,
    json_body: dict[str, object] | None,
) -> None:
    client, _ = _make_client(tmp_path)
    resp = client.post(
        path,
        json=json_body,
        headers={"Sec-Fetch-Site": header_value},
    )
    assert resp.status_code == 403
    assert "Cross-site" in resp.json()["detail"]


@pytest.mark.parametrize(
    ("path", "json_body"),
    [
        ("/api/v1/auth/gdrive/logout", None),
        ("/api/v1/gdrive/select", {"folder_id": "abc123"}),
        ("/api/v1/gdrive/use-local", None),
    ],
)
def test_auth_post_routes_block_cross_site_even_with_valid_csrf(
    tmp_path: Path,
    path: str,
    json_body: dict[str, object] | None,
) -> None:
    client, app = _make_client(tmp_path)
    sess, signed_sid = app.state.session_manager.create_session(
        user_sub="sub-ws61",
        email="ws61@example.com",
        name="WS61 User",
        picture=None,
        access_token="tok",
        refresh_token=None,
        expires_in=3600,
    )
    client.cookies.set(SESSION_COOKIE, signed_sid)
    resp = client.post(
        path,
        json=json_body,
        headers={
            "X-CSRF-Token": sess.csrf_token,
            "Sec-Fetch-Site": "cross-site",
        },
    )
    assert resp.status_code == 403
    assert "Cross-site" in resp.json()["detail"]
