"""Optional background file watcher (watchfiles Rust notify with polling fallback)."""

from __future__ import annotations

import asyncio
import logging
from collections.abc import Callable
from pathlib import Path

from knowgraph_app.compiler.builder import BuildReport, CompilerBuilder

logger = logging.getLogger(__name__)


async def watch_and_recompile(
    root: Path,
    builder: CompilerBuilder,
    *,
    stop_event: asyncio.Event,
    on_rebuild: Callable[[BuildReport], None] | None = None,
    debounce_ms: int = 400,
) -> None:
    """Watch local knowledge-graphs/ directory and trigger incremental AOT recompiles."""
    try:
        from watchfiles import awatch

        async for _changes in awatch(
            root,
            stop_event=stop_event,
            debounce=debounce_ms,
            recursive=True,
        ):
            try:
                report = await asyncio.to_thread(builder.build, force=False)
                if not report.cache_hit and on_rebuild:
                    on_rebuild(report)
            except Exception as exc:
                logger.warning("Background incremental recompile failed: %s", exc)
    except ImportError:
        # Lightweight stat-polling fallback when watchfiles is not installed
        interval_s = max(0.5, debounce_ms / 1000.0)
        while not stop_event.is_set():
            try:
                await asyncio.wait_for(stop_event.wait(), timeout=interval_s)
                break
            except TimeoutError:
                pass
            try:
                report = await asyncio.to_thread(builder.build, force=False)
                if not report.cache_hit and on_rebuild:
                    on_rebuild(report)
            except Exception as exc:
                logger.warning("Polling incremental recompile failed: %s", exc)
