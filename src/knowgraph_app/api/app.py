"""FastAPI application factory with AOT pre-run build, Brotli/GZip compression, GDrive OAuth, probes, and tenant isolation."""

from __future__ import annotations

import asyncio
import logging
import math
import threading
import time
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

from fastapi import FastAPI, Response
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
from knowgraph_app.auth.session import SESSION_COOKIE, SessionManager, UserSession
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
_BROTLI_THREAD_OFFLOAD_BYTES = 16 * 1024  # 16 KiB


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
                        if len(raw_body) > _BROTLI_THREAD_OFFLOAD_BYTES:
                            compressed = await asyncio.to_thread(
                                _brotli.compress, raw_body, quality=self.quality
                            )
                        else:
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


MAX_REQUEST_BODY_BYTES = 2 * 1024 * 1024  # 2 MiB
_RATE_LIMIT_MAX_BUCKETS = 4096
_RATE_LIMIT_STALE_SECONDS = 600.0


class BodySizeLimitMiddleware:
    """Reject HTTP request bodies exceeding max_bytes with 413 Payload Too Large."""

    def __init__(self, app: ASGIApp, max_bytes: int = MAX_REQUEST_BODY_BYTES) -> None:
        self.app = app
        self.max_bytes = max_bytes

    async def __call__(self, scope: Scope, receive: Receive, send: Send) -> None:
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return

        headers = Headers(scope=scope)
        cl_raw = headers.get("content-length")
        if cl_raw is not None:
            try:
                if int(cl_raw) > self.max_bytes:
                    await self._send_413(send)
                    return
            except ValueError:
                pass

        method = scope.get("method", "GET")
        if method in {"POST", "PUT", "PATCH"} and cl_raw is None:
            chunks: list[bytes] = []
            total = 0
            while True:
                message = await receive()
                if message["type"] == "http.disconnect":
                    return
                if message["type"] == "http.request":
                    body = message.get("body", b"")
                    total += len(body)
                    if total > self.max_bytes:
                        await self._send_413(send)
                        return
                    if body:
                        chunks.append(body)
                    if not message.get("more_body", False):
                        break
            buffered = b"".join(chunks)
            replayed = False

            async def replay_receive() -> Message:
                nonlocal replayed
                if not replayed:
                    replayed = True
                    return {"type": "http.request", "body": buffered, "more_body": False}
                return await receive()

            await self.app(scope, replay_receive, send)
            return

        await self.app(scope, receive, send)

    @staticmethod
    async def _send_413(send: Send) -> None:
        payload = dumps_bytes({"detail": "Request body too large"})
        await send(
            {
                "type": "http.response.start",
                "status": 413,
                "headers": [
                    (b"content-type", b"application/json"),
                    (b"content-length", str(len(payload)).encode("ascii")),
                ],
            }
        )
        await send({"type": "http.response.body", "body": payload, "more_body": False})


def _rate_limit_rule(method: str, path: str) -> tuple[str, float, float] | None:
    """Return (rule_name, capacity, refill_per_second) for rate-limited endpoints."""
    if method == "POST" and path == "/api/v1/reload":
        return ("reload", 6.0, 6.0 / 60.0)
    if method == "GET" and path.startswith("/api/v1/graphs/") and path.endswith("/replay"):
        return ("replay", 60.0, 60.0 / 60.0)
    if method == "POST" and path == "/api/v1/delta-studio/validate":
        return ("validate", 30.0, 30.0 / 60.0)
    return None


def _is_auth_exempt_path(path: str) -> bool:
    if not path.startswith("/api/v1/"):
        return True
    if path == "/api/v1/health":
        return True
    if path == "/api/v1/auth/gdrive" or path.startswith("/api/v1/auth/gdrive/"):
        return True
    return False


class _TokenBucketRateLimiter:
    """Thread-safe bounded in-memory token-bucket rate limiter."""

    def __init__(
        self,
        max_buckets: int = _RATE_LIMIT_MAX_BUCKETS,
        stale_seconds: float = _RATE_LIMIT_STALE_SECONDS,
    ) -> None:
        self._lock = threading.Lock()
        self._buckets: dict[tuple[str, str], tuple[float, float]] = {}
        self._max_buckets = max_buckets
        self._stale_seconds = stale_seconds

    def allow(
        self,
        rule: str,
        key: str,
        capacity: float,
        refill_per_sec: float,
        now: float | None = None,
    ) -> tuple[bool, int]:
        ts = time.monotonic() if now is None else now
        bucket_key = (rule, key)
        with self._lock:
            if len(self._buckets) >= self._max_buckets:
                cutoff = ts - self._stale_seconds
                stale = [k for k, (_, last_ts) in self._buckets.items() if last_ts < cutoff]
                for k in stale:
                    del self._buckets[k]
                if len(self._buckets) >= self._max_buckets:
                    oldest_key = min(self._buckets, key=lambda k: self._buckets[k][1])
                    del self._buckets[oldest_key]

            tokens, last_ts = self._buckets.get(bucket_key, (capacity, ts))
            elapsed = max(0.0, ts - last_ts)
            tokens = min(capacity, tokens + elapsed * refill_per_sec)
            if tokens >= 1.0:
                self._buckets[bucket_key] = (tokens - 1.0, ts)
                return (True, 0)
            self._buckets[bucket_key] = (tokens, ts)
            retry_after = max(1, math.ceil((1.0 - tokens) / refill_per_sec))
            return (False, retry_after)


_CSP_HEADER_VALUE = (
    "default-src 'self'; "
    "script-src 'self'; "
    "style-src 'self' 'unsafe-inline'; "
    "img-src 'self' data: https:; "
    "connect-src 'self'; "
    "frame-ancestors 'none'; "
    "base-uri 'self'; "
    "form-action 'self'"
)

_SECURITY_HEADERS: tuple[tuple[str, str], ...] = (
    ("X-Content-Type-Options", "nosniff"),
    ("X-Frame-Options", "DENY"),
    ("Referrer-Policy", "no-referrer"),
    ("Permissions-Policy", "camera=(), microphone=(), geolocation=()"),
    ("Content-Security-Policy", _CSP_HEADER_VALUE),
)


def _extract_cookie_from_headers(headers: Headers, name: str) -> str | None:
    raw = headers.get("cookie")
    if not raw:
        return None
    for part in raw.split(";"):
        if "=" in part:
            k, v = part.split("=", 1)
            if k.strip() == name:
                return v.strip()
    return None


class SecurityHeadersMiddleware:
    """Pure ASGI middleware enforcing security headers, optional require_auth, and rate limiting."""

    def __init__(
        self,
        app: ASGIApp,
        *,
        require_auth: bool,
        session_manager: SessionManager,
        rate_limiter: _TokenBucketRateLimiter,
        trust_proxy: bool = False,
    ) -> None:
        self.app = app
        self.require_auth = require_auth
        self.session_manager = session_manager
        self.rate_limiter = rate_limiter
        self.trust_proxy = trust_proxy

    @staticmethod
    def _apply_headers(raw_headers: list[tuple[bytes, bytes]]) -> list[tuple[bytes, bytes]]:
        mut = MutableHeaders(raw=list(raw_headers))
        for k, v in _SECURITY_HEADERS:
            mut.setdefault(k, v)
        return mut.raw

    async def _send_json_error(
        self,
        send: Send,
        status_code: int,
        detail: str,
        extra_headers: dict[str, str] | None = None,
    ) -> None:
        payload = dumps_bytes({"detail": detail})
        headers: list[tuple[bytes, bytes]] = [
            (b"content-type", b"application/json"),
            (b"content-length", str(len(payload)).encode("ascii")),
        ]
        if extra_headers:
            for k, v in extra_headers.items():
                headers.append((k.lower().encode("latin-1"), v.encode("latin-1")))
        headers = self._apply_headers(headers)
        await send({"type": "http.response.start", "status": status_code, "headers": headers})
        await send({"type": "http.response.body", "body": payload, "more_body": False})

    async def __call__(self, scope: Scope, receive: Receive, send: Send) -> None:
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return

        path = scope.get("path", "")
        method = scope.get("method", "GET")
        req_headers = Headers(scope=scope)
        sid_cookie = _extract_cookie_from_headers(req_headers, SESSION_COOKIE)

        if self.require_auth and not _is_auth_exempt_path(path):
            if self.session_manager.get_session(sid_cookie) is None:
                await self._send_json_error(send, 401, "Authentication required")
                return

        rule = _rate_limit_rule(method, path)
        if rule is not None:
            rule_name, capacity, refill_per_sec = rule
            verified_sid = self.session_manager.unsign(sid_cookie) if sid_cookie else None
            if verified_sid:
                client_key = f"sid:{verified_sid}"
            else:
                xff = req_headers.get("x-forwarded-for", "") if self.trust_proxy else ""
                if xff:
                    client_key = f"ip:{xff.split(',')[0].strip()}"
                else:
                    client = scope.get("client")
                    client_key = f"ip:{client[0]}" if client else "ip:unknown"
            allowed, retry_after = self.rate_limiter.allow(
                rule_name, client_key, capacity, refill_per_sec
            )
            if not allowed:
                await self._send_json_error(
                    send,
                    429,
                    "Too many requests",
                    extra_headers={"Retry-After": str(retry_after)},
                )
                return

        async def send_wrapper(message: Message) -> None:
            if message["type"] == "http.response.start":
                message = {
                    **message,
                    "headers": self._apply_headers(list(message.get("headers", []))),
                }
            await send(message)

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
    session_manager.set_on_user_expired(tenant_manager.purge_user_caches)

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
        async def _reaper_loop() -> None:
            while not stop_event.is_set():
                try:
                    await asyncio.wait_for(stop_event.wait(), timeout=60.0)
                    break
                except TimeoutError:
                    session_manager.prune_expired()
                    tenant_manager.reap_idle()

        reaper_task: asyncio.Task[None] = asyncio.create_task(_reaper_loop())
        try:
            yield
        finally:
            stop_event.set()
            for task in (init_task, watch_task, reaper_task):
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
    app.add_middleware(BodySizeLimitMiddleware, max_bytes=MAX_REQUEST_BODY_BYTES)

    rate_limiter = _TokenBucketRateLimiter()
    app.add_middleware(
        SecurityHeadersMiddleware,
        require_auth=cfg.require_auth,
        session_manager=session_manager,
        rate_limiter=rate_limiter,
        trust_proxy=cfg.trust_proxy,
    )

    app.state.config = cfg
    app.state.storage = backend
    app.state.builder = builder
    app.state.reader = reader
    app.state.last_build_report = initial_report
    app.state.oauth_client = resolved_oauth
    app.state.session_manager = session_manager
    app.state.tenant_manager = tenant_manager
    app.state.rate_limiter = rate_limiter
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
