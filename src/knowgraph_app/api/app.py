"""FastAPI application factory with AOT pre-run build, GZip compression, and optional watcher."""

from __future__ import annotations

import asyncio
from contextlib import asynccontextmanager
from pathlib import Path
from typing import AsyncIterator

from fastapi import FastAPI
from fastapi.middleware.gzip import GZipMiddleware
from fastapi.responses import FileResponse
from fastapi.staticfiles import StaticFiles

from knowgraph_app import __version__
from knowgraph_app.api.routes import router as v1_router
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.config import AppConfig
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.engine.watcher import watch_and_recompile
from knowgraph_app.storage import create_storage_backend
from knowgraph_app.storage.base import StorageBackend

STATIC_DIR = Path(__file__).resolve().parent.parent / "static"


def create_app(
    config: AppConfig | None = None,
    *,
    storage: StorageBackend | None = None,
    auto_build: bool = True,
) -> FastAPI:
    """Build and configure the read-only knowgraph-app FastAPI application."""
    cfg = config or AppConfig.from_env()
    backend = storage or create_storage_backend(cfg)
    cache_dir = cfg.resolved_cache_dir()
    builder = CompilerBuilder(
        backend,
        cache_dir,
        layout_engine=cfg.layout_engine,
        parallel_workers=cfg.parallel_workers,
        precompress_gzip=cfg.precompress_gzip,
    )
    reader = CacheReader(cache_dir)

    initial_report = builder.build(force=False) if auto_build else None

    @asynccontextmanager
    async def lifespan(app: FastAPI) -> AsyncIterator[None]:
        stop_event = asyncio.Event()
        watch_task: asyncio.Task[None] | None = None
        if cfg.watch and cfg.backend == "local":
            def _on_rebuild(report) -> None:
                app.state.last_build_report = report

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
            reader.close_thread_conn()

    app = FastAPI(
        title="knowgraph-app",
        version=__version__,
        description="Strictly read-only AOT explorer, auditor, and Delta Draft Studio for knowledge-graphs/.",
        lifespan=lifespan,
    )
    app.add_middleware(GZipMiddleware, minimum_size=512)

    app.state.config = cfg
    app.state.storage = backend
    app.state.builder = builder
    app.state.reader = reader
    app.state.last_build_report = initial_report

    app.include_router(v1_router)

    if STATIC_DIR.is_dir():
        app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")

        @app.get("/", include_in_schema=False)
        def serve_index() -> FileResponse:
            return FileResponse(STATIC_DIR / "index.html")

    return app
