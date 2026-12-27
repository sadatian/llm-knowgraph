"""Read-only storage backends for knowledge-graphs/."""

from __future__ import annotations

from knowgraph_app.config import AppConfig
from knowgraph_app.storage.base import FileStat, StorageBackend, StorageError
from knowgraph_app.storage.local_fs import LocalFSBackend


def create_storage_backend(config: AppConfig) -> StorageBackend:
    """Instantiate the configured strictly read-only storage backend."""
    if config.backend == "gdrive":
        from knowgraph_app.storage.gdrive import GDriveBackend

        return GDriveBackend(
            folder_id=config.gdrive_folder_id,
            folder_name=config.gdrive_folder_name,
            credentials_path=config.gdrive_credentials,
            token_path=config.gdrive_token,
            token_json=config.gdrive_token_json,
            service_account=config.gdrive_service_account,
            headless=config.headless,
        )
    return LocalFSBackend(config.resolved_root())


__all__ = ["FileStat", "LocalFSBackend", "StorageBackend", "StorageError", "create_storage_backend"]
