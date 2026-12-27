"""Unit tests for Workstream 5.1: Startup, CLI & Container Healthcheck Fixes."""

from __future__ import annotations

import logging
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock

import pytest

from knowgraph_app import cli
from knowgraph_app.api.app import create_app
from knowgraph_app.config import AppConfig
from knowgraph_app.storage.base import StorageError


def test_cli_serve_preserves_phase45_oauth_and_log_level_env_vars(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Task 5.1.1: `knowgraph serve` must preserve all 6 OAuth/session env vars and KNOWGRAPH_LOG_LEVEL."""
    monkeypatch.setenv("KNOWGRAPH_GDRIVE_CLIENT_ID", "cid-123.apps.googleusercontent.com")
    monkeypatch.setenv("KNOWGRAPH_GDRIVE_CLIENT_SECRET", "csecret-xyz")
    monkeypatch.setenv("KNOWGRAPH_GDRIVE_REDIRECT_URI", "https://example.com/auth/callback")
    monkeypatch.setenv("KNOWGRAPH_SESSION_SECRET", "super-secret-signing-key")
    monkeypatch.setenv("KNOWGRAPH_SESSION_TTL_SECONDS", "12345")
    monkeypatch.setenv("KNOWGRAPH_COOKIE_SECURE", "true")
    monkeypatch.setenv("KNOWGRAPH_LOG_LEVEL", "warning")
    monkeypatch.setenv("KNOWGRAPH_HOST", "0.0.0.0")
    monkeypatch.setenv("KNOWGRAPH_PORT", "9091")

    captured: dict[str, object] = {}

    def fake_create_app(cfg: AppConfig, *, auto_build: bool = True):
        captured["cfg"] = cfg
        return SimpleNamespace(state=SimpleNamespace(last_build_report=None))

    def fake_uvicorn_run(app, **kwargs):
        captured["uvicorn"] = kwargs

    monkeypatch.setattr(cli, "create_app", fake_create_app)
    monkeypatch.setattr("uvicorn.run", fake_uvicorn_run)

    rc = cli.main(["serve"])
    assert rc == 0

    cfg = captured["cfg"]
    assert isinstance(cfg, AppConfig)
    assert cfg.gdrive_client_id == "cid-123.apps.googleusercontent.com"
    assert cfg.gdrive_client_secret == "csecret-xyz"
    assert cfg.gdrive_redirect_uri == "https://example.com/auth/callback"
    assert cfg.session_secret == "super-secret-signing-key"
    assert cfg.session_ttl_seconds == 12345
    assert cfg.cookie_secure is True
    assert cfg.log_level == "warning"
    assert cfg.host == "0.0.0.0"
    assert cfg.port == 9091
    assert captured["uvicorn"]["log_level"] == "warning"


def test_cli_serve_explicit_log_level_and_port_override_env(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Explicit CLI flags override env vars while preserving omitted Phase 4.5 fields."""
    monkeypatch.setenv("KNOWGRAPH_LOG_LEVEL", "warning")
    monkeypatch.setenv("KNOWGRAPH_PORT", "9091")
    monkeypatch.setenv("KNOWGRAPH_SESSION_SECRET", "kept-secret")
    monkeypatch.setenv("KNOWGRAPH_COOKIE_SECURE", "false")

    captured: dict[str, object] = {}

    def fake_create_app(cfg: AppConfig, *, auto_build: bool = True):
        captured["cfg"] = cfg
        return SimpleNamespace(state=SimpleNamespace(last_build_report=None))

    monkeypatch.setattr(cli, "create_app", fake_create_app)
    monkeypatch.setattr("uvicorn.run", lambda app, **kwargs: None)

    rc = cli.main(["serve", "--log-level", "debug", "--port", "7777"])
    assert rc == 0

    cfg = captured["cfg"]
    assert isinstance(cfg, AppConfig)
    assert cfg.log_level == "debug"
    assert cfg.port == 7777
    assert cfg.session_secret == "kept-secret"
    assert cfg.cookie_secure is False


def test_dockerfile_and_compose_port_precedence() -> None:
    """Task 5.1.2: Dockerfile CMD and docker-compose healthcheck agree on KNOWGRAPH_PORT > PORT."""
    repo_root = Path(__file__).resolve().parent.parent
    dockerfile = (repo_root / "Dockerfile").read_text(encoding="utf-8")
    compose = (repo_root / "docker-compose.yml").read_text(encoding="utf-8")

    # Dockerfile no longer carries the stale PORT-first Python HEALTHCHECK
    assert "HEALTHCHECK" not in dockerfile
    assert "${KNOWGRAPH_PORT:-${PORT:-8080}}" in dockerfile

    # docker-compose.yml runs healthcheck with KNOWGRAPH_PORT taking precedence over PORT
    assert "healthcheck:" in compose
    assert "KNOWGRAPH_PORT" in compose
    assert compose.index("os.environ.get('KNOWGRAPH_PORT')") < compose.index("os.environ.get('PORT')")


def test_headless_gdrive_adc_initializes_default_context(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Task 5.1.3: headless=True + gdrive_folder_id attempts ADC even with no explicit tokens."""
    missing_token = tmp_path / "does_not_exist_token.json"
    cfg = AppConfig(
        cache_dir=tmp_path / "cache",
        backend="gdrive",
        gdrive_folder_id="folder123456",
        gdrive_token=missing_token,
        gdrive_token_json=None,
        gdrive_service_account=None,
        headless=True,
        lazy_build=True,
    )

    fake_backend = MagicMock()
    fake_backend.backend_name = "gdrive"
    fake_backend._resolve_credentials.return_value = object()

    mock_factory = MagicMock(return_value=fake_backend)
    monkeypatch.setattr("knowgraph_app.api.app.create_storage_backend", mock_factory)

    app = create_app(cfg, auto_build=False)

    mock_factory.assert_called_once_with(cfg)
    fake_backend._resolve_credentials.assert_called_once_with()
    assert app.state.tenant_manager.default_context is not None
    assert app.state.tenant_manager.default_context.tenant_key == "default_gdrive"


def test_headless_gdrive_adc_failure_falls_back_gracefully(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Task 5.1.3: When ADC fails in headless mode, log warning and leave default_context=None."""
    missing_token = tmp_path / "does_not_exist_token.json"
    cfg = AppConfig(
        cache_dir=tmp_path / "cache",
        backend="gdrive",
        gdrive_folder_id="folder123456",
        gdrive_token=missing_token,
        gdrive_token_json=None,
        gdrive_service_account=None,
        headless=True,
        lazy_build=True,
    )

    fake_backend = MagicMock()
    fake_backend.backend_name = "gdrive"
    fake_backend._resolve_credentials.side_effect = StorageError("No ADC metadata server")

    monkeypatch.setattr("knowgraph_app.api.app.create_storage_backend", lambda _cfg: fake_backend)

    with caplog.at_level(logging.WARNING, logger="knowgraph_app.api"):
        app = create_app(cfg, auto_build=False)

    assert app.state.tenant_manager.default_context is None
    assert any("falling back to auth_required" in rec.message for rec in caplog.records)


def test_non_headless_gdrive_without_tokens_skips_adc(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """When headless=False and no explicit token vars exist, startup does not probe ADC."""
    missing_token = tmp_path / "does_not_exist_token.json"
    cfg = AppConfig(
        cache_dir=tmp_path / "cache",
        backend="gdrive",
        gdrive_folder_id="folder123456",
        gdrive_token=missing_token,
        gdrive_token_json=None,
        gdrive_service_account=None,
        headless=False,
        lazy_build=True,
    )

    mock_factory = MagicMock()
    monkeypatch.setattr("knowgraph_app.api.app.create_storage_backend", mock_factory)

    app = create_app(cfg, auto_build=False)

    mock_factory.assert_not_called()
    assert app.state.tenant_manager.default_context is None
