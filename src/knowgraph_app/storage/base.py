"""Read-only StorageBackend protocol and FileStat metadata structure."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Protocol, runtime_checkable


class StorageError(RuntimeError):
    """Raised when a read-only storage operation fails or violates path safety."""


@dataclass(frozen=True, slots=True)
class FileStat:
    """Normalized metadata for one file inside knowledge-graphs/."""

    relpath: str
    size_bytes: int
    mtime_ns: int
    checksum: str | None = None
    mime_type: str = "application/octet-stream"
    file_id: str | None = None
    duplicate_count: int = 1

    def fingerprint_tuple(self) -> tuple[str, int, int, str, str, int]:
        """Deterministic tuple used for manifest hashing."""
        return (
            self.relpath,
            self.size_bytes,
            self.mtime_ns,
            self.checksum or "",
            self.mime_type,
            self.duplicate_count,
        )


@runtime_checkable
class StorageBackend(Protocol):
    """Strictly read-only storage protocol for knowledge-graphs/."""

    backend_name: str

    def list_files(self) -> list[FileStat]:
        """Return metadata for all files in knowledge-graphs/{,graphs,deltas,archive}."""
        ...

    def read_bytes(self, relpath: str) -> bytes:
        """Read raw bytes of a relative file path inside knowledge-graphs/."""
        ...

    def read_lines(
        self, relpath: str, line_start: int = 1, line_end: int | None = None
    ) -> tuple[list[tuple[int, str]], int]:
        """Return 1-indexed (line_no, text) slice and total line count."""
        ...

    def describe(self) -> dict[str, Any]:
        """Return non-secret backend metadata for /api/v1/health."""
        ...
