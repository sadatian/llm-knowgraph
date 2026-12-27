"""Fast os.scandir LocalFSBackend with strict read-only path-traversal protection."""

from __future__ import annotations

import mimetypes
import os
from pathlib import Path
from typing import Any

from knowgraph_app.storage.base import FileStat, StorageError

_KNOWN_SUBDIRS: tuple[str, ...] = ("graphs", "deltas", "archive")


def _infer_mime(name: str) -> str:
    lower = name.lower()
    if lower.endswith(".jsonl") or lower.endswith(".ndjson"):
        return "application/jsonl"
    if lower.endswith(".json"):
        return "application/json"
    if lower.endswith(".txt"):
        return "text/plain"
    if lower.endswith(".md"):
        return "text/markdown"
    guessed, _ = mimetypes.guess_type(name)
    return guessed or "application/octet-stream"


class LocalFSBackend:
    """Strictly read-only local filesystem backend using os.scandir."""

    backend_name: str = "local"

    def __init__(self, root: Path | str) -> None:
        self.root = Path(root).expanduser().resolve()
        if not self.root.exists() or not self.root.is_dir():
            raise StorageError(f"knowledge-graphs root directory not found: {self.root}")

    def _safe_resolve(self, relpath: str) -> Path:
        norm = relpath.replace("\\", "/").lstrip("/")
        if ".." in norm.split("/"):
            raise StorageError(f"Path traversal blocked: {relpath}")
        candidate = (self.root / norm).resolve()
        try:
            candidate.relative_to(self.root)
        except ValueError as exc:
            raise StorageError(f"Resolved path escapes root: {relpath}") from exc
        return candidate

    def _entry_within_root(self, entry: os.DirEntry[str]) -> bool:
        if not entry.is_symlink():
            return True
        try:
            Path(entry.path).resolve().relative_to(self.root)
            return True
        except (OSError, ValueError):
            return False

    def list_files(self) -> list[FileStat]:
        stats: list[FileStat] = []
        # Scan root-level files (schema.json, index.json, etc.)
        try:
            with os.scandir(self.root) as entries:
                for entry in entries:
                    if entry.name.startswith("."):
                        continue
                    if not self._entry_within_root(entry):
                        continue
                    if entry.is_file(follow_symlinks=True):
                        st = entry.stat(follow_symlinks=True)
                        stats.append(
                            FileStat(
                                relpath=entry.name,
                                size_bytes=st.st_size,
                                mtime_ns=st.st_mtime_ns,
                                mime_type=_infer_mime(entry.name),
                            )
                        )
        except OSError as exc:
            raise StorageError(f"Failed scanning {self.root}: {exc}") from exc

        # Scan canonical subdirectories
        for subdir in _KNOWN_SUBDIRS:
            sub_path = self.root / subdir
            if not sub_path.is_dir():
                continue
            try:
                with os.scandir(sub_path) as entries:
                    for entry in entries:
                        if entry.name.startswith("."):
                            continue
                        if not self._entry_within_root(entry):
                            continue
                        if entry.is_file(follow_symlinks=True):
                            st = entry.stat(follow_symlinks=True)
                            stats.append(
                                FileStat(
                                    relpath=f"{subdir}/{entry.name}",
                                    size_bytes=st.st_size,
                                    mtime_ns=st.st_mtime_ns,
                                    mime_type=_infer_mime(entry.name),
                                )
                            )
            except OSError as exc:
                raise StorageError(f"Failed scanning {sub_path}: {exc}") from exc

        stats.sort(key=lambda s: s.relpath)
        return stats

    def read_bytes(self, relpath: str) -> bytes:
        path = self._safe_resolve(relpath)
        if not path.is_file():
            raise StorageError(f"File not found: {relpath}")
        try:
            return path.read_bytes()
        except OSError as exc:
            raise StorageError(f"Failed reading {relpath}: {exc}") from exc

    def read_lines(
        self, relpath: str, line_start: int = 1, line_end: int | None = None
    ) -> tuple[list[tuple[int, str]], int]:
        raw = self.read_bytes(relpath).decode("utf-8", errors="replace")
        all_lines = raw.splitlines()
        total = len(all_lines)
        start = max(1, line_start)
        end = total if line_end is None else min(total, max(start, line_end))
        sliced = [(idx, all_lines[idx - 1]) for idx in range(start, end + 1)] if total else []
        return sliced, total

    def describe(self) -> dict[str, Any]:
        return {
            "backend": self.backend_name,
            "root": str(self.root),
            "read_only": True,
        }
