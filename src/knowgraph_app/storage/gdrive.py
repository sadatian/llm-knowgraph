"""Read-only Google Drive API v3 backend with single-pass metadata fingerprinting."""

from __future__ import annotations

from collections import Counter
from datetime import datetime
from io import BytesIO
from pathlib import Path
from typing import Any

from knowgraph_app.storage.base import FileStat, StorageError

READONLY_SCOPES = ["https://www.googleapis.com/auth/drive.readonly"]
FOLDER_MIME = "application/vnd.google-apps.folder"
KNOWN_SUBDIRS = ("graphs", "deltas", "archive")


def _rfc3339_to_ns(ts: str | None) -> int:
    if not ts:
        return 0
    try:
        dt = datetime.fromisoformat(ts.replace("Z", "+00:00"))
        return int(dt.timestamp() * 1_000_000_000)
    except ValueError:
        return 0


class GDriveBackend:
    """Strictly read-only Google Drive backend using drive.readonly scope.

    Uses minimal metadata-only `files.list` calls over the knowledge-graphs folder
    tree so unchanged runs transfer zero file payloads.
    """

    backend_name: str = "gdrive"

    def __init__(
        self,
        *,
        folder_id: str | None = None,
        folder_name: str = "knowledge-graphs",
        credentials_path: Path | str = Path("credentials.json"),
        token_path: Path | str = Path("token.json"),
        service: Any | None = None,
    ) -> None:
        self.folder_id = folder_id
        self.folder_name = folder_name
        self.credentials_path = Path(credentials_path).expanduser()
        self.token_path = Path(token_path).expanduser()
        self._service = service
        self._relpath_to_file_id: dict[str, str] = {}
        self._relpath_to_mime: dict[str, str] = {}

    def _get_service(self) -> Any:
        if self._service is not None:
            return self._service
        try:
            from google.auth.transport.requests import Request
            from google.oauth2.credentials import Credentials
            from google_auth_oauthlib.flow import InstalledAppFlow
            from googleapiclient.discovery import build
        except ImportError as exc:
            raise StorageError(
                "Google Drive extra not installed. Run: uv sync --extra gdrive"
            ) from exc

        creds = None
        if self.token_path.exists():
            creds = Credentials.from_authorized_user_file(str(self.token_path), READONLY_SCOPES)
        if not creds or not creds.valid:
            if creds and creds.expired and creds.refresh_token:
                creds.refresh(Request())
            else:
                if not self.credentials_path.exists():
                    raise StorageError(
                        f"OAuth credentials file not found: {self.credentials_path}. "
                        "Run `knowgraph gdrive-auth` or see README.md for setup."
                    )
                flow = InstalledAppFlow.from_client_secrets_file(
                    str(self.credentials_path), READONLY_SCOPES
                )
                creds = flow.run_local_server(port=0)
            self.token_path.parent.mkdir(parents=True, exist_ok=True)
            self.token_path.write_text(creds.to_json(), encoding="utf-8")

        self._service = build("drive", "v3", credentials=creds, cache_discovery=False)
        return self._service

    def _resolve_root_folder_id(self, service: Any) -> str:
        if self.folder_id:
            return self.folder_id
        safe_name = self.folder_name.replace("'", "\\'")
        query = (
            f"name = '{safe_name}' and mimeType = '{FOLDER_MIME}' and trashed = false"
        )
        res = (
            service.files()
            .list(q=query, fields="files(id,name)", pageSize=10, spaces="drive")
            .execute()
        )
        files = res.get("files", [])
        if not files:
            raise StorageError(f"Drive folder not found: {self.folder_name}")
        self.folder_id = files[0]["id"]
        return self.folder_id

    def _list_children_batch(self, service: Any, parent_ids: list[str]) -> list[dict[str, Any]]:
        if not parent_ids:
            return []
        parent_clause = " or ".join(f"'{pid}' in parents" for pid in parent_ids)
        query = f"({parent_clause}) and trashed = false"
        fields = "nextPageToken, files(id,name,parents,size,modifiedTime,md5Checksum,mimeType)"
        results: list[dict[str, Any]] = []
        page_token: str | None = None
        while True:
            resp = (
                service.files()
                .list(
                    q=query,
                    fields=fields,
                    pageSize=1000,
                    pageToken=page_token,
                    spaces="drive",
                )
                .execute()
            )
            results.extend(resp.get("files", []))
            page_token = resp.get("nextPageToken")
            if not page_token:
                break
        return results

    def list_files(self) -> list[FileStat]:
        service = self._get_service()
        root_id = self._resolve_root_folder_id(service)

        # Call 1: list root children (files + graphs/deltas/archive subfolders)
        root_items = self._list_children_batch(service, [root_id])
        subdir_id_to_name: dict[str, str] = {}
        raw_entries: list[tuple[str, dict[str, Any]]] = []

        for item in root_items:
            mime = item.get("mimeType", "")
            name = item.get("name", "")
            if mime == FOLDER_MIME and name in KNOWN_SUBDIRS:
                subdir_id_to_name[item["id"]] = name
            elif mime != FOLDER_MIME:
                raw_entries.append((name, item))

        # Call 2: single combined OR query for all subfolders (graphs, deltas, archive)
        if subdir_id_to_name:
            sub_items = self._list_children_batch(service, list(subdir_id_to_name.keys()))
            for item in sub_items:
                if item.get("mimeType") == FOLDER_MIME:
                    continue
                parents = item.get("parents") or []
                subdir_name = next(
                    (subdir_id_to_name[p] for p in parents if p in subdir_id_to_name),
                    None,
                )
                if subdir_name:
                    raw_entries.append((f"{subdir_name}/{item.get('name', '')}", item))

        # Count duplicates per relpath for Section 7 Drive hygiene audit
        counts = Counter(rel for rel, _ in raw_entries)
        # Keep the newest file per relpath for deterministic reads
        best_by_relpath: dict[str, dict[str, Any]] = {}
        for rel, item in raw_entries:
            prev = best_by_relpath.get(rel)
            if prev is None or (item.get("modifiedTime") or "") > (prev.get("modifiedTime") or ""):
                best_by_relpath[rel] = item

        self._relpath_to_file_id.clear()
        self._relpath_to_mime.clear()
        stats: list[FileStat] = []
        for rel, item in sorted(best_by_relpath.items()):
            fid = item["id"]
            mime = item.get("mimeType", "application/octet-stream")
            self._relpath_to_file_id[rel] = fid
            self._relpath_to_mime[rel] = mime
            stats.append(
                FileStat(
                    relpath=rel,
                    size_bytes=int(item.get("size") or 0),
                    mtime_ns=_rfc3339_to_ns(item.get("modifiedTime")),
                    checksum=item.get("md5Checksum"),
                    mime_type=mime,
                    file_id=fid,
                    duplicate_count=counts[rel],
                )
            )
        return stats

    def read_bytes(self, relpath: str) -> bytes:
        if relpath not in self._relpath_to_file_id:
            self.list_files()
        file_id = self._relpath_to_file_id.get(relpath)
        if not file_id:
            raise StorageError(f"Drive file not found: {relpath}")

        service = self._get_service()
        mime = self._relpath_to_mime.get(relpath, "")
        try:
            from googleapiclient.http import MediaIoBaseDownload

            buf = BytesIO()
            if mime.startswith("application/vnd.google-apps."):
                request = service.files().export_media(fileId=file_id, mimeType="text/plain")
            else:
                request = service.files().get_media(fileId=file_id)
            downloader = MediaIoBaseDownload(buf, request)
            done = False
            while not done:
                _, done = downloader.next_chunk()
            return buf.getvalue()
        except Exception as exc:
            raise StorageError(f"Failed downloading Drive file {relpath}: {exc}") from exc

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
            "folder_id": self.folder_id,
            "folder_name": self.folder_name,
            "read_only": True,
        }
