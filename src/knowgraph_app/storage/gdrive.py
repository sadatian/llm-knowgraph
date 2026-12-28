"""Read-only Google Drive API v3 backend with single-pass metadata fingerprinting and REST folder browser."""

from __future__ import annotations

import http.client
import json
import logging
import os
import re
import threading
import urllib.error
import urllib.parse
from collections import Counter, OrderedDict
from collections.abc import Callable
from datetime import datetime
from io import BytesIO
from pathlib import Path
from typing import Any

from knowgraph_app._json import loads
from knowgraph_app.storage.base import FileStat, StorageError

logger = logging.getLogger("knowgraph_app.gdrive")

READONLY_SCOPES = ["https://www.googleapis.com/auth/drive.readonly"]
FOLDER_MIME = "application/vnd.google-apps.folder"
KNOWN_SUBDIRS = ("graphs", "deltas", "archive")
DRIVE_API_BASE = "https://www.googleapis.com/drive/v3"
DRIVE_API_HOST = "www.googleapis.com"
DRIVE_ID_RE = re.compile(r"^[A-Za-z0-9_-]{1,128}$")
_HTTP_TIMEOUT_S = 20
_DEFAULT_CONN_POOL_SIZE = 16
_DEFAULT_READ_CACHE_MAX_BYTES = 16 * 1024 * 1024  # 16 MiB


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


class _HTTPSConnectionPool:
    """Thread-safe keep-alive HTTPSConnection pool for Google Drive API v3."""

    def __init__(
        self,
        host: str = DRIVE_API_HOST,
        *,
        max_size: int = _DEFAULT_CONN_POOL_SIZE,
        timeout: int = _HTTP_TIMEOUT_S,
    ) -> None:
        self._host = host
        self._max_size = max(1, max_size)
        self._timeout = timeout
        self._lock = threading.Lock()
        self._idle: list[http.client.HTTPSConnection] = []

    def acquire(self) -> tuple[http.client.HTTPSConnection, bool]:
        with self._lock:
            if self._idle:
                return self._idle.pop(), True
        return http.client.HTTPSConnection(self._host, 443, timeout=self._timeout), False

    def release(self, conn: http.client.HTTPSConnection) -> None:
        with self._lock:
            if len(self._idle) < self._max_size:
                self._idle.append(conn)
                return
        conn.close()

    def close_all(self) -> None:
        with self._lock:
            conns = self._idle
            self._idle = []
        for conn in conns:
            try:
                conn.close()
            except OSError:
                pass


_SHARED_DRIVE_POOL = _HTTPSConnectionPool()


def _drive_http_get(
    url: str,
    access_token: str,
    *,
    timeout: int = _HTTP_TIMEOUT_S,
    pool: _HTTPSConnectionPool | None = None,
) -> bytes:
    """Perform a strictly read-only authenticated GET request against Google Drive API v3."""
    if not url.startswith("https://www.googleapis.com/drive/v3/"):
        raise StorageError("Blocked non-Drive API URL")
    parsed = urllib.parse.urlsplit(url)
    target = parsed.path + (f"?{parsed.query}" if parsed.query else "")
    headers = {
        "Authorization": f"Bearer {access_token}",
        "Accept": "application/json",
        "Connection": "keep-alive",
    }
    active_pool = pool or _SHARED_DRIVE_POOL
    max_attempts = 2
    for attempt in range(max_attempts):
        conn, reused = active_pool.acquire()
        if conn.timeout != timeout:
            conn.timeout = timeout
        try:
            conn.request("GET", target, headers=headers)
            resp = conn.getresponse()
            body = resp.read()
            status = resp.status
            conn_hdr = (resp.getheader("Connection") or "").lower()
            if conn_hdr == "close":
                conn.close()
            else:
                active_pool.release(conn)
        except (
            http.client.RemoteDisconnected,
            http.client.BadStatusLine,
            ConnectionResetError,
            BrokenPipeError,
        ) as exc:
            try:
                conn.close()
            except OSError:
                pass
            if reused and attempt == 0:
                continue
            raise StorageError("Google Drive network request failed") from exc
        except (http.client.HTTPException, OSError) as exc:
            try:
                conn.close()
            except OSError:
                pass
            raise StorageError("Google Drive network request failed") from exc

        if 200 <= status < 300:
            return body
        if status in (401, 403):
            raise StorageError("Google Drive authorization failed or access denied")
        if status == 404:
            raise StorageError("Google Drive resource not found")
        raise StorageError(f"Google Drive API error (HTTP {status})")

    raise StorageError("Google Drive network request failed")


class _RestDriveFilesResource:
    """Minimal read-only Drive v3 files() shim backed by per-user OAuth access tokens."""

    def __init__(
        self,
        token_provider: Callable[[], str],
        http_get: Callable[[str, str], bytes] | None = None,
        pool: _HTTPSConnectionPool | None = None,
    ) -> None:
        self._token_provider = token_provider
        self._pool = pool
        if http_get is not None:
            self._http_get = http_get
        else:
            use_pool = pool or _SHARED_DRIVE_POOL
            self._http_get = lambda url, token: _drive_http_get(url, token, pool=use_pool)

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
        pool: _HTTPSConnectionPool | None = None,
    ) -> None:
        self._pool = pool
        self._files = _RestDriveFilesResource(token_provider, http_get=http_get, pool=pool)

    def files(self) -> _RestDriveFilesResource:
        return self._files

    def set_token_provider(self, token_provider: Callable[[], str]) -> None:
        self._files._token_provider = token_provider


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

    Supports both local OAuth2 desktop flows and headless cloud authentication
    (inline token JSON, service account JSON/file, or Application Default Credentials).
    """

    backend_name: str = "gdrive"

    def __init__(
        self,
        *,
        folder_id: str | None = None,
        folder_name: str = "knowledge-graphs",
        credentials_path: Path | str = Path("credentials.json"),
        token_path: Path | str = Path("token.json"),
        token_json: str | None = None,
        service_account: str | None = None,
        headless: bool = False,
        service: Any | None = None,
        access_token_provider: Callable[[], str] | None = None,
        http_get: Callable[[str, str], bytes] | None = None,
        read_cache_max_bytes: int = _DEFAULT_READ_CACHE_MAX_BYTES,
    ) -> None:
        self.folder_id = validate_drive_id(folder_id) if folder_id else None
        self.folder_name = folder_name
        self.credentials_path = Path(credentials_path).expanduser()
        self.token_path = Path(token_path).expanduser()
        self.token_json = token_json
        self.service_account = service_account
        self.headless = headless
        self._service = service
        self._access_token_provider = access_token_provider
        self._http_get = http_get
        self._creds: Any | None = None
        self._creds_lock = threading.Lock()
        self._local = threading.local()
        self._relpath_to_file_id: dict[str, str] = {}
        self._relpath_to_mime: dict[str, str] = {}
        self._relpath_to_mtime_ns: dict[str, int] = {}
        self._read_cache_max_bytes = max(0, int(read_cache_max_bytes))
        self._read_cache: OrderedDict[tuple[str, int], bytes] = OrderedDict()
        self._read_cache_bytes = 0
        self._read_cache_lock = threading.Lock()

    def _resolve_credentials(self) -> Any:
        try:
            import google.auth
            from google.auth.transport.requests import Request
            from google.oauth2 import service_account as sa_mod
            from google.oauth2.credentials import Credentials
            from google_auth_oauthlib.flow import InstalledAppFlow
        except ImportError as exc:
            raise StorageError(
                "Google Drive extra not installed. Run: uv sync --extra gdrive"
            ) from exc

        # 1. Inline OAuth token JSON (Secret Manager / env var)
        if self.token_json:
            try:
                info = json.loads(self.token_json)
            except ValueError as exc:
                raise StorageError("Invalid JSON in KNOWGRAPH_GDRIVE_TOKEN_JSON") from exc
            creds = Credentials.from_authorized_user_info(info, READONLY_SCOPES)
            if not creds.valid and creds.expired and creds.refresh_token:
                creds.refresh(Request())
            return creds

        # 2. Service account (inline JSON string or file path)
        if self.service_account:
            sa_raw = self.service_account.strip()
            if sa_raw.startswith("{"):
                try:
                    info = json.loads(sa_raw)
                except ValueError as exc:
                    raise StorageError("Invalid JSON in KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT") from exc
                return sa_mod.Credentials.from_service_account_info(info, scopes=READONLY_SCOPES)
            sa_path = Path(sa_raw).expanduser()
            if not sa_path.is_file():
                raise StorageError(f"Service account file not found: {sa_path}")
            return sa_mod.Credentials.from_service_account_file(str(sa_path), scopes=READONLY_SCOPES)

        # 3. Local OAuth token file (with safe read-only secret mount refresh)
        creds = None
        if self.token_path.exists():
            creds = Credentials.from_authorized_user_file(str(self.token_path), READONLY_SCOPES)
            if not creds.valid and creds.expired and creds.refresh_token:
                creds.refresh(Request())
                try:
                    self.token_path.parent.mkdir(parents=True, exist_ok=True)
                    self.token_path.write_text(creds.to_json(), encoding="utf-8")
                    os.chmod(self.token_path, 0o600)
                except OSError as exc:
                    logger.warning("Could not persist refreshed Drive token to %s: %s", self.token_path, exc)
            if creds.valid:
                return creds

        # 4. Application Default Credentials (Cloud Run / GKE Workload Identity / GCE)
        if self.headless or not self.credentials_path.exists():
            try:
                adc_creds, _ = google.auth.default(scopes=READONLY_SCOPES)
                if adc_creds is not None:
                    return adc_creds
            except Exception as adc_exc:
                if self.headless:
                    raise StorageError(
                        "Headless Google Drive auth failed: provide KNOWGRAPH_GDRIVE_TOKEN_JSON, "
                        "KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT, a mounted token.json, or Cloud ADC."
                    ) from adc_exc

        # 5. Interactive desktop OAuth flow (local dev only)
        if not self.credentials_path.exists():
            raise StorageError(
                f"OAuth credentials file not found: {self.credentials_path}. "
                "Run `knowgraph gdrive-auth`, sign in via the GUI, or set "
                "KNOWGRAPH_GDRIVE_TOKEN_JSON / KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT."
            )
        flow = InstalledAppFlow.from_client_secrets_file(
            str(self.credentials_path), READONLY_SCOPES
        )
        creds = flow.run_local_server(port=0)
        try:
            self.token_path.parent.mkdir(parents=True, exist_ok=True)
            self.token_path.write_text(creds.to_json(), encoding="utf-8")
            os.chmod(self.token_path, 0o600)
        except OSError as exc:
            logger.warning("Could not persist Drive token to %s: %s", self.token_path, exc)
        return creds

    def _live_access_token(self) -> str:
        if self._access_token_provider is None:
            raise StorageError("Google Drive access token provider is not configured")
        return self._access_token_provider()

    def rebind_token_provider(self, token_provider: Callable[[], str]) -> None:
        """Update the live OAuth token provider for this backend and any cached REST service."""
        self._access_token_provider = token_provider
        svc = self._service
        if svc is not None and getattr(svc, "is_rest_shim", False) and hasattr(svc, "set_token_provider"):
            svc.set_token_provider(token_provider)

    def _get_service(self) -> Any:
        if self._service is not None:
            return self._service
        if self._access_token_provider is not None:
            self._service = _RestDriveService(self._live_access_token, http_get=self._http_get)
            return self._service
        svc = getattr(self._local, "service", None)
        if svc is not None:
            return svc
        try:
            from googleapiclient.discovery import build
        except ImportError as exc:
            raise StorageError(
                "Google Drive extra not installed. Run: uv sync --extra gdrive"
            ) from exc
        with self._creds_lock:
            if self._creds is None:
                self._creds = self._resolve_credentials()
            creds = self._creds
        # googleapiclient httplib2 transport is not thread-safe; build one client per worker thread
        svc = build("drive", "v3", credentials=creds, cache_discovery=False)
        self._local.service = svc
        return svc

    def _resolve_root_folder_id(self, service: Any) -> str:
        if self.folder_id:
            return validate_drive_id(self.folder_id)
        safe_name = _escape_drive_query_literal(self.folder_name)
        query = f"name = '{safe_name}' and mimeType = '{FOLDER_MIME}' and trashed = false"
        res = (
            service.files()
            .list(
                q=query,
                fields="files(id,name)",
                pageSize=10,
                spaces="drive",
                includeItemsFromAllDrives=True,
                supportsAllDrives=True,
            )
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
                    includeItemsFromAllDrives=True,
                    supportsAllDrives=True,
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

        new_file_ids: dict[str, str] = {}
        new_mimes: dict[str, str] = {}
        new_mtimes: dict[str, int] = {}
        stats: list[FileStat] = []
        for rel, item in sorted(best_by_relpath.items()):
            fid = validate_drive_id(str(item["id"]))
            mime = item.get("mimeType", "application/octet-stream")
            mtime_ns = _rfc3339_to_ns(item.get("modifiedTime"))
            new_file_ids[rel] = fid
            new_mimes[rel] = mime
            new_mtimes[rel] = mtime_ns
            stats.append(
                FileStat(
                    relpath=rel,
                    size_bytes=int(item.get("size") or 0),
                    mtime_ns=mtime_ns,
                    checksum=item.get("md5Checksum"),
                    mime_type=mime,
                    file_id=fid,
                    duplicate_count=counts[rel],
                )
            )
        self._relpath_to_file_id = new_file_ids
        self._relpath_to_mime = new_mimes
        self._relpath_to_mtime_ns = new_mtimes
        return stats

    def _cache_get(self, key: tuple[str, int]) -> bytes | None:
        if self._read_cache_max_bytes <= 0:
            return None
        with self._read_cache_lock:
            cached = self._read_cache.get(key)
            if cached is not None:
                self._read_cache.move_to_end(key)
            return cached

    def _cache_put(self, key: tuple[str, int], data: bytes) -> None:
        size = len(data)
        if self._read_cache_max_bytes <= 0 or size > self._read_cache_max_bytes:
            return
        with self._read_cache_lock:
            prev = self._read_cache.pop(key, None)
            if prev is not None:
                self._read_cache_bytes -= len(prev)
            self._read_cache[key] = data
            self._read_cache_bytes += size
            self._read_cache.move_to_end(key)
            while self._read_cache_bytes > self._read_cache_max_bytes and self._read_cache:
                _, evicted = self._read_cache.popitem(last=False)
                self._read_cache_bytes -= len(evicted)

    def read_bytes(self, relpath: str) -> bytes:
        norm = relpath.replace("\\", "/").lstrip("/")
        if ".." in norm.split("/"):
            raise StorageError(f"Path traversal blocked: {relpath}")
        if norm not in self._relpath_to_file_id:
            self.list_files()
        file_id = self._relpath_to_file_id.get(norm)
        if not file_id:
            raise StorageError(f"Drive file not found: {norm}")

        mtime_ns = self._relpath_to_mtime_ns.get(norm, 0)
        cache_key = (file_id, mtime_ns)
        cached = self._cache_get(cache_key)
        if cached is not None:
            return cached

        service = self._get_service()
        mime = self._relpath_to_mime.get(norm, "")
        if getattr(service, "is_rest_shim", False):
            if mime.startswith("application/vnd.google-apps."):
                data = bytes(service.files().export_media(fileId=file_id, mimeType="text/plain").execute())
            else:
                data = bytes(service.files().get_media(fileId=file_id).execute())
            self._cache_put(cache_key, data)
            return data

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
            data = buf.getvalue()
            self._cache_put(cache_key, data)
            return data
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
