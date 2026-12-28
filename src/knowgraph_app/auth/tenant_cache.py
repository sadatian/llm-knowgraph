"""Per-user, per-folder isolated AOT cache and CacheReader management."""

from __future__ import annotations

import hashlib
import os
import shutil
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from knowgraph_app.auth.session import SessionManager, UserSession
from knowgraph_app.compiler.builder import BuildReport, CompilerBuilder
from knowgraph_app.config import AppConfig
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.base import StorageBackend, StorageError
from knowgraph_app.storage.gdrive import GDriveBackend, validate_drive_id


def hash_tenant_component(prefix: str, value: str) -> str:
    """Derive a collision-resistant, filesystem-safe hex digest for a tenant component."""
    return hashlib.sha256(f"{prefix}:{value}".encode()).hexdigest()[:32]


@dataclass(slots=True)
class TenantContext:
    """Strictly isolated storage, compiler, and reader context for a single tenant/folder."""

    tenant_key: str
    storage: StorageBackend
    builder: CompilerBuilder
    reader: CacheReader
    is_private: bool = False
    owner_sub: str | None = None
    folder_id: str | None = None
    folder_name: str | None = None
    last_build_report: BuildReport | None = None


class TenantCacheManager:
    """Manages isolated per-user, per-folder AOT caches under <cache_dir>/users/<user_hash>/<folder_hash>/.

    Security invariant:
      Two distinct users NEVER share a disk cache directory, SQLite database,
      CacheReader instance, or ETag namespace—even if both select the same shared
      Google Drive folder ID.
    """

    def __init__(
        self,
        config: AppConfig,
        *,
        default_context: TenantContext | None = None,
        drive_http_get: Callable[[str, str], bytes] | None = None,
        drive_service_factory: Callable[[UserSession, str, str], Any] | None = None,
    ) -> None:
        self.config = config
        self.base_cache_dir = config.resolved_cache_dir()
        self.users_root = (self.base_cache_dir / "users").resolve()
        self.default_context = default_context
        self._drive_http_get = drive_http_get
        self._drive_service_factory = drive_service_factory
        self.max_tenants = max(1, int(config.max_tenants))
        self.idle_ttl_seconds = max(0, int(config.tenant_idle_ttl_seconds))
        self._lock = threading.RLock()
        self._contexts: dict[tuple[str, str], TenantContext] = {}
        self._last_accessed: dict[tuple[str, str], float] = {}

    def _safe_tenant_cache_dir(self, user_sub: str, folder_id: str) -> tuple[str, Path]:
        safe_folder_id = validate_drive_id(folder_id)
        user_hash = hash_tenant_component("user", user_sub)
        folder_hash = hash_tenant_component("folder", safe_folder_id)
        tenant_key = f"u_{user_hash}__f_{folder_hash}"

        self.users_root.mkdir(parents=True, exist_ok=True)
        try:
            os.chmod(self.users_root, 0o700)
        except OSError:
            pass

        user_dir = (self.users_root / user_hash).resolve()
        target_dir = (user_dir / folder_hash).resolve()
        try:
            target_dir.relative_to(self.users_root)
        except ValueError as exc:
            raise StorageError("Tenant cache path containment violation") from exc

        user_dir.mkdir(parents=True, exist_ok=True)
        target_dir.mkdir(parents=True, exist_ok=True)
        for d in (user_dir, target_dir):
            try:
                os.chmod(d, 0o700)
            except OSError:
                pass
        return tenant_key, target_dir

    def _evict_entry_locked(self, key: tuple[str, str]) -> None:
        ctx = self._contexts.pop(key, None)
        self._last_accessed.pop(key, None)
        if ctx is None:
            return
        ctx.reader.close_all_conns()
        target_dir = ctx.builder.cache_dir.resolve()
        try:
            target_dir.relative_to(self.users_root)
        except ValueError:
            return
        if target_dir.exists():
            shutil.rmtree(target_dir, ignore_errors=True)

    def _reap_idle_locked(self, now: float) -> int:
        expired_keys = [
            k for k, last_ts in self._last_accessed.items() if now - last_ts > self.idle_ttl_seconds
        ]
        for k in expired_keys:
            self._evict_entry_locked(k)
        return len(expired_keys)

    def _enforce_max_tenants_locked(self) -> None:
        while len(self._contexts) > self.max_tenants:
            lru_key = min(self._contexts, key=lambda k: self._last_accessed.get(k, 0.0))
            self._evict_entry_locked(lru_key)

    def reap_idle(self, now: float | None = None) -> int:
        """Evict tenant contexts idle longer than tenant_idle_ttl_seconds."""
        ts = time.monotonic() if now is None else now
        with self._lock:
            return self._reap_idle_locked(ts)

    def active_count(self) -> int:
        with self._lock:
            return len(self._contexts)

    def get_or_build_gdrive_context(
        self,
        session: UserSession,
        session_manager: SessionManager,
        folder_id: str,
        folder_name: str,
        *,
        force_rebuild: bool = False,
    ) -> TenantContext:
        """Return (or compile) the strictly isolated TenantContext for (session.user_sub, folder_id)."""
        safe_folder_id = validate_drive_id(folder_id)
        key = (session.user_sub, safe_folder_id)

        def _token_provider() -> str:
            return session_manager.get_valid_access_token(session)

        with self._lock:
            now = time.monotonic()
            self._reap_idle_locked(now)
            existing = self._contexts.get(key)
            if existing is not None:
                # Re-bind token provider to the caller's live session so refreshed tokens are used
                if isinstance(existing.storage, GDriveBackend):
                    existing.storage.rebind_token_provider(_token_provider)
                    existing.storage.folder_name = folder_name or existing.storage.folder_name
                existing.folder_name = folder_name or existing.folder_name
                self._last_accessed[key] = now
                ctx = existing
            else:
                tenant_key, cache_dir = self._safe_tenant_cache_dir(session.user_sub, safe_folder_id)
                injected_service = (
                    self._drive_service_factory(session, safe_folder_id, folder_name)
                    if self._drive_service_factory is not None
                    else None
                )
                storage = GDriveBackend(
                    folder_id=safe_folder_id,
                    folder_name=folder_name or safe_folder_id,
                    service=injected_service,
                    access_token_provider=None if injected_service is not None else _token_provider,
                    http_get=self._drive_http_get,
                )
                builder = CompilerBuilder(
                    storage,
                    cache_dir,
                    layout_engine=self.config.layout_engine,
                    parallel_workers=self.config.parallel_workers,
                    precompress_gzip=self.config.precompress_gzip,
                    restrict_permissions=True,
                )
                reader = CacheReader(cache_dir)
                ctx = TenantContext(
                    tenant_key=tenant_key,
                    storage=storage,
                    builder=builder,
                    reader=reader,
                    is_private=True,
                    owner_sub=session.user_sub,
                    folder_id=safe_folder_id,
                    folder_name=folder_name or safe_folder_id,
                )
                self._contexts[key] = ctx
                self._last_accessed[key] = now
                self._enforce_max_tenants_locked()

        with ctx.builder._build_lock:
            report = ctx.builder.build(force=force_rebuild)
            ctx.reader.close_all_conns()
            ctx.last_build_report = report
        return ctx

    def get_existing_gdrive_context(
        self,
        session: UserSession,
        session_manager: SessionManager | None = None,
    ) -> TenantContext | None:
        if not session.selected_folder_id:
            return None
        key = (session.user_sub, session.selected_folder_id)
        with self._lock:
            now = time.monotonic()
            ctx = self._contexts.get(key)
            if ctx is None:
                return None
            last_ts = self._last_accessed.get(key, now)
            if now - last_ts > self.idle_ttl_seconds:
                self._evict_entry_locked(key)
                return None
            if ctx.owner_sub != session.user_sub:
                return None
            self._last_accessed[key] = now
            if session_manager is not None and isinstance(ctx.storage, GDriveBackend):
                def _live_token_provider() -> str:
                    return session_manager.get_valid_access_token(session)

                ctx.storage.rebind_token_provider(_live_token_provider)
            return ctx

    def purge_user_caches(self, user_sub: str) -> None:
        """Close all readers and securely remove disk caches belonging solely to `user_sub`."""
        user_hash = hash_tenant_component("user", user_sub)
        with self._lock:
            keys_to_remove = [k for k in self._contexts if k[0] == user_sub]
            for k in keys_to_remove:
                self._last_accessed.pop(k, None)
                ctx = self._contexts.pop(k, None)
                if ctx is not None:
                    ctx.reader.close_all_conns()
            user_dir = (self.users_root / user_hash).resolve()
            try:
                user_dir.relative_to(self.users_root)
            except ValueError:
                return
            if user_dir.exists():
                shutil.rmtree(user_dir, ignore_errors=True)

    def close_all(self) -> None:
        with self._lock:
            if self.default_context is not None:
                self.default_context.reader.close_all_conns()
            for ctx in self._contexts.values():
                ctx.reader.close_all_conns()
