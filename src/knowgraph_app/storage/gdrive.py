"""Read-only Google Drive API v3 backend with single-pass metadata fingerprinting and REST folder browser."""

from __future__ import annotations

import re
import urllib.error
import urllib.parse
import urllib.request
from collections import Counter
from collections.abc import Callable
from datetime import datetime
from io import BytesIO
from pathlib import Path
from typing import Any

from knowgraph_app._json import loads
from knowgraph_app.storage.base import FileStat, StorageError

READONLY_SCOPES = ["https://www.googleapis.com/auth/drive.readonly"]
FOLDER_MIME = "application/vnd.google-apps.folder"
KNOWN_SUBDIRS = ("graphs", "deltas", "archive")
DRIVE_API_BASE = "https://www.googleapis.com/drive/v3"
DRIVE_ID_RE = re.compile(r"^[A-Za-z0-9_-]{1,128}$")
_HTTP_TIMEOUT_S = 20


def validate_drive_id(file_id: str, *, allow_root: bool = False) -> str:
    """Strictly validate a Google Drive file/folder ID to prevent Drive query injection."""
    cleaned = (file_id or "").strip()
    if allow_root and cleaned == "root":
        return "root"
    if not DRIVE_ID_RE.match(cleaned):
        raise StorageError("Invalid Google Drive folder or file ID")
    return cleaned


def _escape_drive_query_literal(value: str) -> str:
    """Escape backslashes and single quotes for Google Drive API v3 `q` string literals."""
    return value.replace("\\", "\\\\").replace("'", "\\'")


def _rfc3339_to_ns(ts: str | None) -> int:
    if not ts:
        return 0
    try:
        dt = datetime.fromisoformat(ts.replace("Z", "+00:00"))
        return int(dt.timestamp() * 1_000_000_000)
    except ValueError:
        return 0


def _drive_http_get(
    url: str,
    access_token: str,
    *,
    timeout: int = _HTTP_TIMEOUT_S,
) -> bytes:
    """Perform a strictly read-only authenticated GET request against Google Drive API v3."""
    if not url.startswith("https://www.googleapis.com/drive/v3/"):
        raise StorageError("Blocked non-Drive API URL")
    req = urllib.request.Request(
        url,
        method="GET",
        headers={
            "Authorization": f"Bearer {access_token}",
            "Accept": "application/json",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.read()
    except urllib.error.HTTPError as exc:
        if exc.code in (401, 403):
            raise StorageError("Google Drive authorization failed or access denied") from exc
        if exc.code == 404:
            raise StorageError("Google Drive resource not found") from exc
        raise StorageError(f"Google Drive API error (HTTP {exc.code})") from exc
    except urllib.error.URLError as exc:
        raise StorageError("Google Drive network request failed") from exc


class _RestDriveFilesResource:
    """Minimal read-only Drive v3 files() shim backed by per-user OAuth access tokens."""

    def __init__(
        self,
        token_provider: Callable[[], str],
        http_get: Callable[[str, str], bytes] | None = None,
    ) -> None:
        self._token_provider = token_provider
        self._http_get = http_get or _drive_http_get

    def list(
        self,
        *,
        q: str = "",
        fields: str = "files(id,name)",
        pageSize: int = 100,
        pageToken: str | None = None,
        spaces: str = "drive",
        orderBy: str | None = None,
        includeItemsFromAllDrives: bool = False,
        supportsAllDrives: bool = False,
    ) -> _RestDriveCall:
        params: dict[str, str] = {
            "q": q,
            "fields": fields,
            "pageSize": str(pageSize),
            "spaces": spaces,
        }
        if pageToken:
            params["pageToken"] = pageToken
        if orderBy:
            params["orderBy"] = orderBy
        if includeItemsFromAllDrives:
            params["includeItemsFromAllDrives"] = "true"
        if supportsAllDrives:
            params["supportsAllDrives"] = "true"
        url = f"{DRIVE_API_BASE}/files?{urllib.parse.urlencode(params)}"
        return _RestDriveCall(url, self._token_provider, self._http_get, parse_json=True)

    def get(
        self,
        *,
        fileId: str,
        fields: str = "id,name,mimeType,parents,trashed",
        supportsAllDrives: bool = True,
    ) -> _RestDriveCall:
        safe_id = validate_drive_id(fileId, allow_root=True)
        params = {
            "fields": fields,
            "supportsAllDrives": "true" if supportsAllDrives else "false",
        }
        url = f"{DRIVE_API_BASE}/files/{urllib.parse.quote(safe_id, safe='')}?{urllib.parse.urlencode(params)}"
        return _RestDriveCall(url, self._token_provider, self._http_get, parse_json=True)

    def get_media(self, *, fileId: str) -> _RestDriveCall:
        safe_id = validate_drive_id(fileId)
        url = f"{DRIVE_API_BASE}/files/{urllib.parse.quote(safe_id, safe='')}?alt=media&supportsAllDrives=true"
        return _RestDriveCall(url, self._token_provider, self._http_get, parse_json=False)

    def export_media(self, *, fileId: str, mimeType: str = "text/plain") -> _RestDriveCall:
        safe_id = validate_drive_id(fileId)
        params = urllib.parse.urlencode({"mimeType": mimeType})
        url = f"{DRIVE_API_BASE}/files/{urllib.parse.quote(safe_id, safe='')}/export?{params}"
        return _RestDriveCall(url, self._token_provider, self._http_get, parse_json=False)


class _RestDriveCall:
    def __init__(
        self,
        url: str,
        token_provider: Callable[[], str],
        http_get: Callable[[str, str], bytes],
        *,
        parse_json: bool,
    ) -> None:
        self._url = url
        self._token_provider = token_provider
        self._http_get = http_get
        self._parse_json = parse_json

    def execute(self) -> Any:
        token = self._token_provider()
        raw = self._http_get(self._url, token)
        if self._parse_json:
            return loads(raw)
        return raw


class _RestDriveService:
    """Strictly read-only Drive v3 REST service (zero google-api-python-client requirement)."""

    is_rest_shim: bool = True

    def __init__(
        self,
        token_provider: Callable[[], str],
        http_get: Callable[[str, str], bytes] | None = None,
    ) -> None:
        self._files = _RestDriveFilesResource(token_provider, http_get=http_get)

    def files(self) -> _RestDriveFilesResource:
        return self._files


def list_drive_folders(
    token_provider: Callable[[], str],
    *,
    parent_id: str = "root",
    query_text: str | None = None,
    shared_with_me: bool = False,
    page_token: str | None = None,
    page_size: int = 50,
    http_get: Callable[[str, str], bytes] | None = None,
) -> dict[str, Any]:
    """List Google Drive folders for the authenticated user (strictly read-only)."""
    service = _RestDriveService(token_provider, http_get=http_get)
    safe_size = max(1, min(page_size, 100))

    clauses = [f"mimeType = '{FOLDER_MIME}'", "trashed = false"]
    current_folder: dict[str, Any] = {"id": "root", "name": "My Drive", "parents": []}

    if shared_with_me:
        clauses.append("sharedWithMe = true")
        current_folder = {"id": "shared", "name": "Shared with me", "parents": []}
    elif query_text and query_text.strip():
        safe_q = _escape_drive_query_literal(query_text.strip()[:120])
        clauses.append(f"name contains '{safe_q}'")
        current_folder = {"id": "search", "name": f"Search: {query_text.strip()[:60]}", "parents": []}
    else:
        safe_parent = validate_drive_id(parent_id, allow_root=True)
        clauses.append(f"'{safe_parent}' in parents")
        if safe_parent != "root":
            meta = service.files().get(
                fileId=safe_parent,
                fields="id,name,mimeType,parents,trashed",
            ).execute()
            if meta.get("mimeType") != FOLDER_MIME or meta.get("trashed"):
                raise StorageError("Target Drive item is not an active folder")
            current_folder = {
                "id": str(meta.get("id", safe_parent)),
                "name": str(meta.get("name", "Folder")),
                "parents": list(meta.get("parents") or []),
            }

    resp = (
        service.files()
        .list(
            q=" and ".join(clauses),
            fields="nextPageToken, files(id,name,parents,modifiedTime,shared)",
            pageSize=safe_size,
            pageToken=page_token,
            orderBy="folder,name",
            includeItemsFromAllDrives=True,
            supportsAllDrives=True,
        )
        .execute()
    )

    folders = [
        {
            "id": str(item.get("id", "")),
            "name": str(item.get("name", "")),
            "modified_time": item.get("modifiedTime") or "",
            "shared": bool(item.get("shared", False)),
            "parents": list(item.get("parents") or []),
        }
        for item in (resp.get("files") or [])
        if item.get("id")
    ]

    return {
        "current": current_folder,
        "folders": folders,
        "next_page_token": resp.get("nextPageToken"),
    }


def inspect_drive_folder(
    token_provider: Callable[[], str],
    folder_id: str,
    *,
    http_get: Callable[[str, str], bytes] | None = None,
) -> dict[str, Any]:
    """Verify the user can read a Drive folder and inspect its knowledge-graph markers."""
    safe_id = validate_drive_id(folder_id)
    service = _RestDriveService(token_provider, http_get=http_get)
    meta = service.files().get(
        fileId=safe_id,
        fields="id,name,mimeType,parents,trashed",
    ).execute()
    if meta.get("mimeType") != FOLDER_MIME or meta.get("trashed"):
        raise StorageError("Selected Drive item is not an active folder")

    children_resp = (
        service.files()
        .list(
            q=f"'{safe_id}' in parents and trashed = false",
            fields="files(id,name,mimeType)",
            pageSize=200,
            includeItemsFromAllDrives=True,
            supportsAllDrives=True,
        )
        .execute()
    )
    children = children_resp.get("files") or []
    names = {str(c.get("name", "")) for c in children}
    subdirs = {str(c.get("name", "")) for c in children if c.get("mimeType") == FOLDER_MIME}
    has_schema = "schema.json" in names
    has_index = "index.json" in names
    has_graphs = "graphs" in subdirs
    has_deltas = "deltas" in subdirs
    return {
        "id": str(meta["id"]),
        "name": str(meta.get("name", "")),
        "has_schema": has_schema,
        "has_index": has_index,
        "has_graphs": has_graphs,
        "has_deltas": has_deltas,
        "looks_like_kg": has_schema or has_graphs or has_index,
    }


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
        access_token_provider: Callable[[], str] | None = None,
        http_get: Callable[[str, str], bytes] | None = None,
    ) -> None:
        self.folder_id = validate_drive_id(folder_id) if folder_id else None
        self.folder_name = folder_name
        self.credentials_path = Path(credentials_path).expanduser()
        self.token_path = Path(token_path).expanduser()
        self._service = service
        self._access_token_provider = access_token_provider
        self._http_get = http_get
        self._relpath_to_file_id: dict[str, str] = {}
        self._relpath_to_mime: dict[str, str] = {}

    def _get_service(self) -> Any:
        if self._service is not None:
            return self._service
        if self._access_token_provider is not None:
            self._service = _RestDriveService(self._access_token_provider, http_get=self._http_get)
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
                        "Run `knowgraph gdrive-auth` or sign in via the GUI."
                    )
                flow = InstalledAppFlow.from_client_secrets_file(
                    str(self.credentials_path), READONLY_SCOPES
                )
                creds = flow.run_local_server(port=0)
            self.token_path.parent.mkdir(parents=True, exist_ok=True)
            self.token_path.write_text(creds.to_json(), encoding="utf-8")
            try:
                import os

                os.chmod(self.token_path, 0o600)
            except OSError:
                pass

        self._service = build("drive", "v3", credentials=creds, cache_discovery=False)
        return self._service

    def _resolve_root_folder_id(self, service: Any) -> str:
        if self.folder_id:
            return validate_drive_id(self.folder_id)
        safe_name = _escape_drive_query_literal(self.folder_name)
        query = f"name = '{safe_name}' and mimeType = '{FOLDER_MIME}' and trashed = false"
        res = (
            service.files()
            .list(q=query, fields="files(id,name)", pageSize=10, spaces="drive")
            .execute()
        )
        files = res.get("files", [])
        if not files:
            raise StorageError(f"Drive folder not found: {self.folder_name}")
        self.folder_id = validate_drive_id(str(files[0]["id"]))
        return self.folder_id

    def _list_children_batch(self, service: Any, parent_ids: list[str]) -> list[dict[str, Any]]:
        if not parent_ids:
            return []
        safe_parents = [validate_drive_id(pid) for pid in parent_ids]
        parent_clause = " or ".join(f"'{pid}' in parents" for pid in safe_parents)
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
            if "/" in name or "\\" in name or name in ("", ".", ".."):
                continue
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
                item_name = str(item.get("name", ""))
                if "/" in item_name or "\\" in item_name or item_name in ("", ".", ".."):
                    continue
                parents = item.get("parents") or []
                subdir_name = next(
                    (subdir_id_to_name[p] for p in parents if p in subdir_id_to_name),
                    None,
                )
                if subdir_name:
                    raw_entries.append((f"{subdir_name}/{item_name}", item))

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
            fid = validate_drive_id(str(item["id"]))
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
        norm = relpath.replace("\\", "/").lstrip("/")
        if ".." in norm.split("/"):
            raise StorageError(f"Path traversal blocked: {relpath}")
        if norm not in self._relpath_to_file_id:
            self.list_files()
        file_id = self._relpath_to_file_id.get(norm)
        if not file_id:
            raise StorageError(f"Drive file not found: {norm}")

        service = self._get_service()
        mime = self._relpath_to_mime.get(norm, "")
        if getattr(service, "is_rest_shim", False):
            if mime.startswith("application/vnd.google-apps."):
                return bytes(service.files().export_media(fileId=file_id, mimeType="text/plain").execute())
            return bytes(service.files().get_media(fileId=file_id).execute())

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
            raise StorageError(f"Failed downloading Drive file {norm}: {exc}") from exc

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
