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
    watch: bool = False
    watch_interval_ms: int = 500
    layout_engine: LayoutEngineType = "auto"
    parallel_workers: int = 0  # 0 = auto (up to min(4, cpu_count))
    host: str = "127.0.0.1"
    port: int = 8420
    precompress_gzip: bool = True

    @classmethod
    def from_env(cls) -> AppConfig:
        """Build configuration from KNOWGRAPH_* environment variables."""
        root = Path(os.environ.get("KNOWGRAPH_ROOT", "./knowledge-graphs"))
        cache_dir = Path(os.environ.get("KNOWGRAPH_CACHE_DIR", ".knowgraph_cache"))
        backend_raw = os.environ.get("KNOWGRAPH_BACKEND", "local").strip().lower()
        backend: BackendType = "gdrive" if backend_raw == "gdrive" else "local"
        cookie_secure_raw = os.environ.get("KNOWGRAPH_COOKIE_SECURE", "").strip().lower()
        cookie_secure: bool | None = (
            True if cookie_secure_raw in {"1", "true", "yes"}
            else (False if cookie_secure_raw in {"0", "false", "no"} else None)
        )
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
            watch=os.environ.get("KNOWGRAPH_WATCH", "false").lower() in {"1", "true", "yes"},
            layout_engine=os.environ.get("KNOWGRAPH_LAYOUT_ENGINE", "auto"),  # type: ignore[arg-type]
            host=os.environ.get("KNOWGRAPH_HOST", "127.0.0.1"),
            port=int(os.environ.get("KNOWGRAPH_PORT", "8420")),
        )

    def resolved_cache_dir(self) -> Path:
        return self.cache_dir.expanduser().resolve()

    def resolved_root(self) -> Path:
        return self.root.expanduser().resolve()
