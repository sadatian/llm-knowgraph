"""FastAPI application factory with AOT pre-run build, GZip compression, GDrive OAuth, and tenant isolation."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

from fastapi import FastAPI, Request, Response
from fastapi.middleware.gzip import GZipMiddleware
from fastapi.responses import FileResponse
from fastapi.staticfiles import StaticFiles

from knowgraph_app import __version__
from knowgraph_app.api.auth_routes import auth_router
from knowgraph_app.api.routes import router as v1_router
from knowgraph_app.auth.oauth import GDriveOAuthClient, GDriveOAuthConfig
from knowgraph_app.auth.session import SessionManager, UserSession
from knowgraph_app.auth.tenant_cache import TenantCacheManager, TenantContext
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.config import AppConfig
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.engine.watcher import watch_and_recompile
from knowgraph_app.storage import create_storage_backend
from knowgraph_app.storage.base import StorageBackend, StorageError

STATIC_DIR = Path(__file__).resolve().parent.parent / "static"


def create_app(
    config: AppConfig | None = None,
    *,
    storage: StorageBackend | None = None,
    auto_build: bool = True,
    oauth_client: GDriveOAuthClient | None = None,
    drive_http_get: Callable[[str, str], bytes] | None = None,
    drive_service_factory: Callable[[UserSession, str, str], Any] | None = None,
) -> FastAPI:
    """Build and configure the read-only knowgraph-app FastAPI application."""
    cfg = config or AppConfig.from_env()
    cache_dir = cfg.resolved_cache_dir()

    default_ctx: TenantContext | None = None
    backend: StorageBackend | None = storage
    builder: CompilerBuilder | None = None
    reader: CacheReader | None = None
    initial_report = None

    if backend is None:
        if cfg.backend == "local":
            if cfg.resolved_root().is_dir():
                backend = create_storage_backend(cfg)
        elif cfg.backend == "gdrive":
            # Only initialize server-wide GDriveBackend if a pre-baked token.json exists;
            # otherwise boot cleanly so users can authenticate via the browser GUI.
            if cfg.gdrive_token.expanduser().is_file():
                try:
                    backend = create_storage_backend(cfg)
                except StorageError:
                    backend = None

    if backend is not None:
        builder = CompilerBuilder(
            backend,
            cache_dir,
            layout_engine=cfg.layout_engine,
            parallel_workers=cfg.parallel_workers,
            precompress_gzip=cfg.precompress_gzip,
        )
        reader = CacheReader(cache_dir)
        initial_report = builder.build(force=False) if auto_build else None
        default_ctx = TenantContext(
            tenant_key="default_local" if backend.backend_name == "local" else "default_gdrive",
            storage=backend,
            builder=builder,
            reader=reader,
            is_private=(backend.backend_name != "local"),
            last_build_report=initial_report,
        )

    resolved_oauth = oauth_client or GDriveOAuthClient(GDriveOAuthConfig.resolve(cfg))
    session_manager = SessionManager(
        secret=cfg.session_secret,
        ttl_seconds=cfg.session_ttl_seconds,
        oauth_client=resolved_oauth,
    )
    tenant_manager = TenantCacheManager(
        cfg,
        default_context=default_ctx,
        drive_http_get=drive_http_get,
        drive_service_factory=drive_service_factory,
    )

    @asynccontextmanager
    async def lifespan(app: FastAPI) -> AsyncIterator[None]:
        stop_event = asyncio.Event()
        watch_task: asyncio.Task[None] | None = None
        if cfg.watch and cfg.backend == "local" and builder is not None:
            def _on_rebuild(report) -> None:
                app.state.last_build_report = report
                if default_ctx is not None:
                    default_ctx.last_build_report = report

            watch_task = asyncio.create_task(
                watch_and_recompile(
                    cfg.resolved_root(),
                    builder,
                    stop_event=stop_event,
                    on_rebuild=_on_rebuild,
                    debounce_ms=cfg.watch_interval_ms,
                )
            )
        try:
            yield
        finally:
            stop_event.set()
            if watch_task is not None:
                watch_task.cancel()
                try:
                    await watch_task
                except asyncio.CancelledError:
                    pass
            tenant_manager.close_all()

    app = FastAPI(
        title="knowgraph-app",
        version=__version__,
        description="Strictly read-only AOT explorer, auditor, and Delta Draft Studio for knowledge-graphs/.",
        lifespan=lifespan,
    )
    app.add_middleware(GZipMiddleware, minimum_size=512)

    @app.middleware("http")
    async def add_security_headers(request: Request, call_next) -> Response:
        response: Response = await call_next(request)
        response.headers.setdefault("X-Content-Type-Options", "nosniff")
        response.headers.setdefault("X-Frame-Options", "DENY")
        response.headers.setdefault("Referrer-Policy", "no-referrer")
        response.headers.setdefault("Permissions-Policy", "camera=(), microphone=(), geolocation=()")
        response.headers.setdefault(
            "Content-Security-Policy",
            (
                "default-src 'self'; "
                "script-src 'self' https://unpkg.com; "
                "style-src 'self' 'unsafe-inline'; "
                "img-src 'self' data: https:; "
                "connect-src 'self'; "
                "frame-ancestors 'none'; "
                "base-uri 'self'; "
                "form-action 'self'"
            ),
        )
        return response

    app.state.config = cfg
    app.state.storage = backend
    app.state.builder = builder
    app.state.reader = reader
    app.state.last_build_report = initial_report
    app.state.oauth_client = resolved_oauth
    app.state.session_manager = session_manager
    app.state.tenant_manager = tenant_manager

    app.include_router(auth_router)
    app.include_router(v1_router)

    if STATIC_DIR.is_dir():
        app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")

        @app.get("/", include_in_schema=False)
        def serve_index() -> FileResponse:
            return FileResponse(
                STATIC_DIR / "index.html",
                headers={"Cache-Control": "no-cache"},
            )

    return app
