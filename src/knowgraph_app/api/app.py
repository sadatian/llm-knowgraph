"""FastAPI application factory with AOT pre-run build, Brotli/GZip compression, GDrive OAuth, probes, and tenant isolation."""

from __future__ import annotations

import asyncio
import logging
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

from fastapi import FastAPI, Request, Response
from fastapi.middleware.cors import CORSMiddleware
from fastapi.middleware.gzip import GZipMiddleware
from fastapi.responses import FileResponse
from fastapi.staticfiles import StaticFiles
from starlette.datastructures import Headers, MutableHeaders
from starlette.types import ASGIApp, Message, Receive, Scope, Send

from knowgraph_app import __version__
from knowgraph_app._json import dumps_bytes
from knowgraph_app.api.auth_routes import auth_router
from knowgraph_app.api.routes import router as v1_router
from knowgraph_app.auth.oauth import GDriveOAuthClient, GDriveOAuthConfig
from knowgraph_app.auth.session import SessionManager, UserSession
from knowgraph_app.auth.tenant_cache import TenantCacheManager, TenantContext
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.config import AppConfig
from knowgraph_app.engine.reader import CacheReader, _accepts_encoding
from knowgraph_app.engine.watcher import watch_and_recompile
from knowgraph_app.storage import create_storage_backend
from knowgraph_app.storage.base import StorageBackend, StorageError

try:
    import brotli as _brotli
except ImportError:  # pragma: no cover - optional dependency
    _brotli = None  # type: ignore[assignment]

logger = logging.getLogger("knowgraph_app.api")
STATIC_DIR = Path(__file__).resolve().parent.parent / "static"


class BrotliMiddleware:
    """Lightweight ASGI Brotli middleware for dynamic responses (skips pre-compressed payloads)."""

    def __init__(self, app: ASGIApp, minimum_size: int = 512, quality: int = 4) -> None:
        self.app = app
        self.minimum_size = minimum_size
        self.quality = quality

    async def __call__(self, scope: Scope, receive: Receive, send: Send) -> None:
        if _brotli is None or scope["type"] != "http":
            await self.app(scope, receive, send)
            return
        headers = Headers(scope=scope)
        if not _accepts_encoding(headers.get("accept-encoding", ""), "br"):
            await self.app(scope, receive, send)
            return

        initial_message: Message | None = None
        body_chunks: list[bytes] = []
        passthrough = False

        async def send_wrapper(message: Message) -> None:
            nonlocal initial_message, passthrough
            if message["type"] == "http.response.start":
                resp_headers = Headers(raw=message.get("headers", []))
                status = message.get("status", 200)
                if (
                    "content-encoding" in resp_headers
                    or status < 200
                    or status in (204, 304)
                ):
                    passthrough = True
                    await send(message)
                else:
                    initial_message = message
            elif message["type"] == "http.response.body":
                if passthrough:
                    await send(message)
                    return
                body_chunks.append(message.get("body", b""))
                if not message.get("more_body", False):
                    raw_body = b"".join(body_chunks)
                    assert initial_message is not None
                    mut_headers = MutableHeaders(raw=list(initial_message.get("headers", [])))
                    if len(raw_body) >= self.minimum_size:
                        compressed = _brotli.compress(raw_body, quality=self.quality)
                        mut_headers["Content-Encoding"] = "br"
                        mut_headers["Content-Length"] = str(len(compressed))
                        mut_headers.add_vary_header("Accept-Encoding")
                        await send({**initial_message, "headers": mut_headers.raw})
                        await send({"type": "http.response.body", "body": compressed, "more_body": False})
                    else:
                        await send(initial_message)
                        await send({"type": "http.response.body", "body": raw_body, "more_body": False})

        await self.app(scope, receive, send_wrapper)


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
            # Initialize server-wide GDriveBackend if headless credentials, token.json, or
            # Cloud ADC (headless + configured folder_id) are available; otherwise boot cleanly
            # so users can authenticate via the browser GUI.
            has_server_gdrive_auth = bool(
                cfg.gdrive_token_json
                or cfg.gdrive_service_account
                or cfg.gdrive_token.expanduser().is_file()
            )
            allow_adc = bool(cfg.headless and cfg.gdrive_folder_id)
            if has_server_gdrive_auth or allow_adc:
                try:
                    backend = create_storage_backend(cfg)
                    if not has_server_gdrive_auth and allow_adc and hasattr(backend, "_resolve_credentials"):
                        backend._resolve_credentials()
                except StorageError as exc:
                    logger.warning(
                        "Default Google Drive backend not initialized (%s); falling back to auth_required.",
                        exc,
                    )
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
        if auto_build and not cfg.lazy_build:
            initial_report = builder.build(force=False)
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
        init_task: asyncio.Task[None] | None = None

        if auto_build and cfg.lazy_build and builder is not None and app.state.last_build_report is None:
            async def _bg_initial_build() -> None:
                try:
                    rep = await asyncio.to_thread(builder.build, force=False)
                    app.state.last_build_report = rep
                    if default_ctx is not None:
                        default_ctx.last_build_report = rep
                    app.state.ready = True
                except Exception as exc:  # pragma: no cover
                    app.state.build_error = str(exc)
                    logger.exception("Background initial AOT build failed: %s", exc)

            init_task = asyncio.create_task(_bg_initial_build())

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
            for task in (init_task, watch_task):
                if task is not None and not task.done():
                    task.cancel()
                    try:
                        await task
                    except asyncio.CancelledError:
                        pass
            tenant_manager.close_all()
            if reader is not None:
                reader.close_all_conns()

    app = FastAPI(
        title="knowgraph-app",
        version=__version__,
        description="Strictly read-only AOT explorer, auditor, and Delta Draft Studio for knowledge-graphs/.",
        lifespan=lifespan,
    )
    if cfg.cors_origins:
        app.add_middleware(
            CORSMiddleware,
            allow_origins=list(cfg.cors_origins),
            allow_methods=["GET", "POST", "OPTIONS"],
            allow_headers=["*"],
        )
    # Brotli runs outermost for dynamic routes when client accepts br; GZip handles gzip fallback
    app.add_middleware(GZipMiddleware, minimum_size=512)
    app.add_middleware(BrotliMiddleware, minimum_size=512)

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
    app.state.ready = bool(initial_report is not None or not auto_build or builder is None)
    app.state.build_error = None

    app.include_router(auth_router)
    app.include_router(v1_router)

    @app.get("/healthz", include_in_schema=False)
    def healthz() -> Response:
        return Response(
            content=dumps_bytes({"status": "ok", "version": __version__}),
            media_type="application/json",
        )

    @app.get("/readyz", include_in_schema=False)
    def readyz() -> Response:
        if app.state.ready or (reader is not None and reader.get_manifest()):
            return Response(
                content=dumps_bytes({"status": "ready", "version": __version__}),
                media_type="application/json",
                status_code=200,
            )
        return Response(
            content=dumps_bytes({"status": "warming", "error": app.state.build_error}),
            media_type="application/json",
            status_code=503,
        )

    if STATIC_DIR.is_dir():
        app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")

        @app.get("/", include_in_schema=False)
        def serve_index() -> FileResponse:
            return FileResponse(
                STATIC_DIR / "index.html",
                headers={"Cache-Control": "no-cache"},
            )

    return app
