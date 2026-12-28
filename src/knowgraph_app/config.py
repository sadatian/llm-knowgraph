"""Runtime and compiler configuration for knowgraph-app."""

from __future__ import annotations

import os
from dataclasses import dataclass, field
from pathlib import Path
from typing import Literal

BackendType = Literal["local", "gdrive"]
LayoutEngineType = Literal["auto", "igraph", "scipy"]


@dataclass(slots=True)
class AppConfig:
    """Configuration for AOT compiler, CacheReader, and FastAPI server."""

    root: Path = field(default_factory=lambda: Path("./knowledge-graphs"))
    cache_dir: Path = field(default_factory=lambda: Path(".knowgraph_cache"))
    backend: BackendType = "local"
    gdrive_folder_id: str | None = None
    gdrive_folder_name: str = "knowledge-graphs"
    gdrive_credentials: Path = field(default_factory=lambda: Path("credentials.json"))
    gdrive_token: Path = field(default_factory=lambda: Path("token.json"))
    gdrive_client_id: str | None = None
    gdrive_client_secret: str | None = None
    gdrive_redirect_uri: str | None = None
    session_secret: str | None = None
    session_ttl_seconds: int = 8 * 3600
    cookie_secure: bool | None = None
    gdrive_token_json: str | None = None
    gdrive_service_account: str | None = None
    headless: bool = False
    watch: bool = False
    watch_interval_ms: int = 500
    layout_engine: LayoutEngineType = "auto"
    parallel_workers: int = 0  # 0 = auto (up to min(4, cpu_count))
    host: str = "127.0.0.1"
    port: int = 8420
    log_level: str = "info"
    precompress_gzip: bool = True
    cors_origins: tuple[str, ...] = ()
    reload_token: str | None = None
    hide_paths: bool = False
    lazy_build: bool = False
    require_auth: bool = False
    max_tenants: int = 8
    tenant_idle_ttl_seconds: int = 1800
    trust_proxy: bool = False

    @classmethod
    def from_env(cls) -> AppConfig:
        """Build configuration from KNOWGRAPH_* and standard cloud (PORT) environment variables."""
        root = Path(os.environ.get("KNOWGRAPH_ROOT", "./knowledge-graphs"))
        cache_dir = Path(os.environ.get("KNOWGRAPH_CACHE_DIR", ".knowgraph_cache"))
        backend_raw = os.environ.get("KNOWGRAPH_BACKEND", "local").strip().lower()
        backend: BackendType = "gdrive" if backend_raw == "gdrive" else "local"
        cookie_secure_raw = os.environ.get("KNOWGRAPH_COOKIE_SECURE", "").strip().lower()
        cookie_secure: bool | None = (
            True if cookie_secure_raw in {"1", "true", "yes"}
            else (False if cookie_secure_raw in {"0", "false", "no"} else None)
        )

        # Standard cloud platforms (Render, Cloud Run, Railway) inject PORT
        port_raw = os.environ.get("KNOWGRAPH_PORT") or os.environ.get("PORT") or "8420"
        default_host = "0.0.0.0" if os.environ.get("PORT") else "127.0.0.1"
        host = os.environ.get("KNOWGRAPH_HOST") or default_host

        cors_raw = os.environ.get("KNOWGRAPH_CORS_ORIGINS", "").strip()
        cors_origins = tuple(o.strip() for o in cors_raw.split(",") if o.strip()) if cors_raw else ()

        is_prod = os.environ.get("KNOWGRAPH_ENV", "").strip().lower() in {"prod", "production", "cloud"}
        headless_raw = os.environ.get("KNOWGRAPH_HEADLESS", "")
        headless = (
            headless_raw.lower() in {"1", "true", "yes"}
            if headless_raw
            else bool(is_prod or os.environ.get("K_SERVICE") or os.environ.get("PORT"))
        )
        hide_paths_raw = os.environ.get("KNOWGRAPH_HIDE_PATHS", "")
        hide_paths = (
            hide_paths_raw.lower() in {"1", "true", "yes"}
            if hide_paths_raw
            else is_prod
        )
        max_tenants = max(1, int(os.environ.get("KNOWGRAPH_MAX_TENANTS", "8")))
        tenant_idle_ttl_seconds = max(0, int(os.environ.get("KNOWGRAPH_TENANT_IDLE_TTL_SECONDS", "1800")))
        trust_proxy = os.environ.get("KNOWGRAPH_TRUST_PROXY", "false").strip().lower() in {
            "1",
            "true",
            "yes",
        }

        return cls(
            root=root,
            cache_dir=cache_dir,
            backend=backend,
            gdrive_folder_id=os.environ.get("KNOWGRAPH_GDRIVE_FOLDER_ID") or None,
            gdrive_folder_name=os.environ.get("KNOWGRAPH_GDRIVE_FOLDER_NAME", "knowledge-graphs"),
            gdrive_credentials=Path(os.environ.get("KNOWGRAPH_GDRIVE_CREDENTIALS", "credentials.json")),
            gdrive_token=Path(os.environ.get("KNOWGRAPH_GDRIVE_TOKEN", "token.json")),
            gdrive_client_id=os.environ.get("KNOWGRAPH_GDRIVE_CLIENT_ID") or None,
            gdrive_client_secret=os.environ.get("KNOWGRAPH_GDRIVE_CLIENT_SECRET") or None,
            gdrive_redirect_uri=os.environ.get("KNOWGRAPH_GDRIVE_REDIRECT_URI") or None,
            session_secret=os.environ.get("KNOWGRAPH_SESSION_SECRET") or None,
            session_ttl_seconds=int(os.environ.get("KNOWGRAPH_SESSION_TTL_SECONDS", str(8 * 3600))),
            cookie_secure=cookie_secure,
            gdrive_token_json=os.environ.get("KNOWGRAPH_GDRIVE_TOKEN_JSON") or None,
            gdrive_service_account=os.environ.get("KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT") or None,
            headless=headless,
            watch=os.environ.get("KNOWGRAPH_WATCH", "false").lower() in {"1", "true", "yes"},
            watch_interval_ms=int(os.environ.get("KNOWGRAPH_WATCH_INTERVAL_MS", "500")),
            layout_engine=os.environ.get("KNOWGRAPH_LAYOUT_ENGINE", "auto"),  # type: ignore[arg-type]
            parallel_workers=int(os.environ.get("KNOWGRAPH_PARALLEL_WORKERS", "0")),
            host=host,
            port=int(port_raw),
            log_level=os.environ.get("KNOWGRAPH_LOG_LEVEL", "info"),
            precompress_gzip=os.environ.get("KNOWGRAPH_PRECOMPRESS_GZIP", "true").lower()
            not in {"0", "false", "no"},
            cors_origins=cors_origins,
            reload_token=os.environ.get("KNOWGRAPH_RELOAD_TOKEN") or None,
            hide_paths=hide_paths,
            lazy_build=os.environ.get("KNOWGRAPH_LAZY_BUILD", "false").lower() in {"1", "true", "yes"},
            require_auth=os.environ.get("KNOWGRAPH_REQUIRE_AUTH", "false").strip().lower()
            in {"1", "true", "yes"},
            max_tenants=max_tenants,
            tenant_idle_ttl_seconds=tenant_idle_ttl_seconds,
            trust_proxy=trust_proxy,
        )

    def resolved_cache_dir(self) -> Path:
        return self.cache_dir.expanduser().resolve()

    def resolved_root(self) -> Path:
        return self.root.expanduser().resolve()
