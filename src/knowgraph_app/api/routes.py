"""Versioned read-only REST API (/api/v1) with tenant-isolated caching, precompressed bytes, and ETag/304."""

from __future__ import annotations

import hmac
from typing import Any

from fastapi import APIRouter, HTTPException, Query, Request, Response

from knowgraph_app import COMPILER_VERSION, __version__
from knowgraph_app._json import dumps_bytes, loads
from knowgraph_app.auth.oauth import OAuthError
from knowgraph_app.auth.session import SESSION_COOKIE
from knowgraph_app.auth.tenant_cache import TenantContext
from knowgraph_app.engine.analytics import (
    compute_archive_diff,
    extract_ego,
    find_shortest_path,
    replay_graph_up_to,
)
from knowgraph_app.engine.delta_studio import validate_and_preview_delta
from knowgraph_app.models import SLUG_RE, DeltaDraftRequest
from knowgraph_app.storage.base import StorageError

router = APIRouter(prefix="/api/v1", tags=["knowgraph-v1"])


def _validate_slug(slug: str) -> str:
    if not SLUG_RE.match(slug):
        raise HTTPException(status_code=400, detail=f"Invalid graph slug '{slug}'")
    return slug


def _resolve_context(request: Request, *, require_ready: bool = True) -> TenantContext | None:
    """Resolve the strictly isolated TenantContext for the caller's session (never leaking across users)."""
    session_manager = request.app.state.session_manager
    tenant_manager = request.app.state.tenant_manager
    sess = session_manager.get_session(request.cookies.get(SESSION_COOKIE))

    if sess is not None and sess.active_mode == "gdrive":
        if not sess.selected_folder_id:
            if require_ready:
                raise HTTPException(
                    status_code=409,
                    detail="Authenticated with Google Drive, but no directory is selected yet",
                )
            return None
        ctx = tenant_manager.get_existing_gdrive_context(sess, session_manager)
        if ctx is None:
            try:
                ctx = tenant_manager.get_or_build_gdrive_context(
                    sess,
                    session_manager,
                    sess.selected_folder_id,
                    sess.selected_folder_name or sess.selected_folder_id,
                )
            except (StorageError, OAuthError) as exc:
                raise HTTPException(status_code=401, detail=str(exc)) from exc
        if ctx.owner_sub != sess.user_sub:
            raise HTTPException(status_code=403, detail="Tenant isolation check failed")
        return ctx

    if tenant_manager.default_context is not None:
        return tenant_manager.default_context

    if require_ready:
        raise HTTPException(
            status_code=401,
            detail="Google Drive sign-in and directory selection required",
        )
    return None


def _enforce_csrf_if_authenticated(request: Request) -> None:
    fetch_site = (request.headers.get("sec-fetch-site") or "").strip().lower()
    if fetch_site == "cross-site":
        raise HTTPException(status_code=403, detail="Cross-site POST request blocked")
    session_manager = request.app.state.session_manager
    sess = session_manager.get_session(request.cookies.get(SESSION_COOKIE))
    if sess is not None:
        provided = request.headers.get("x-csrf-token")
        if not session_manager.verify_csrf(sess, provided):
            raise HTTPException(status_code=403, detail="Invalid or missing CSRF token")


def _etag_matches(if_none_match: str | None, etag: str | None) -> bool:
    """RFC 9110 weak-comparison check supporting comma-separated lists, W/ prefix, and *."""
    if not if_none_match or not etag:
        return False
    norm_target = etag[2:] if etag.startswith("W/") else etag
    for raw_tag in if_none_match.split(","):
        tag = raw_tag.strip()
        if tag == "*":
            return True
        if tag.startswith("W/"):
            tag = tag[2:]
        if tag == norm_target:
            return True
    return False


def _cache_headers(
    *,
    is_private: bool,
    vary_encoding: bool = False,
    etag: str | None = None,
    content_encoding: str | None = None,
) -> dict[str, str]:
    headers: dict[str, str] = {}
    if is_private:
        headers["Cache-Control"] = "private, no-store, max-age=0"
        headers["Pragma"] = "no-cache"
        headers["Vary"] = "Cookie, Accept-Encoding" if vary_encoding else "Cookie"
    else:
        headers["Cache-Control"] = "no-cache"
        if vary_encoding:
            headers["Vary"] = "Accept-Encoding"
    if etag:
        headers["ETag"] = etag
    if content_encoding:
        headers["Content-Encoding"] = content_encoding
    return headers


def _not_modified(etag: str, *, is_private: bool = False, vary_encoding: bool = False) -> Response:
    return Response(
        status_code=304,
        headers=_cache_headers(is_private=is_private, vary_encoding=vary_encoding, etag=etag),
    )


def _json_bytes_response(
    request: Request,
    payload: bytes,
    *,
    etag: str | None = None,
    content_encoding: str | None = None,
    is_private: bool = False,
) -> Response:
    if etag and _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=is_private, vary_encoding=True)
    headers = _cache_headers(
        is_private=is_private,
        vary_encoding=True,
        etag=etag,
        content_encoding=content_encoding,
    )
    return Response(content=payload, media_type="application/json", headers=headers)


def _json_obj_response(
    request: Request,
    obj: Any,
    *,
    etag: str | None = None,
    is_private: bool = False,
) -> Response:
    if etag and _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=is_private)
    headers = _cache_headers(is_private=is_private, etag=etag)
    return Response(content=dumps_bytes(obj), media_type="application/json", headers=headers)


@router.get("/health")
def get_health(request: Request) -> Response:
    ctx = _resolve_context(request, require_ready=False)
    cfg = request.app.state.config
    expected_token = getattr(cfg, "reload_token", None)
    session_manager = request.app.state.session_manager
    tenant_manager = request.app.state.tenant_manager
    sess = session_manager.get_session(request.cookies.get(SESSION_COOKIE))
    global_build_error = getattr(request.app.state, "build_error", None)

    if ctx is None:
        payload = {
            "status": "auth_required",
            "version": __version__,
            "read_only": True,
            "ready": bool(getattr(request.app.state, "ready", True)),
            "build_error": global_build_error,
            "reload_requires_token": bool(expected_token),
            "backend": {"backend": "gdrive", "read_only": True, "selected": False},
            "schema_version": "1.1.1",
            "compiler_version": COMPILER_VERSION,
            "slug_count": 0,
            "slugs": [],
            "built_at": "",
            "last_build_ms": 0.0,
            "cache_hit": False,
            "dirty_slugs": [],
            "global_hash": "",
        }
        return _json_obj_response(request, payload, is_private=True)

    is_default = ctx is tenant_manager.default_context
    is_own_tenant = (
        sess is not None
        and ctx.owner_sub is not None
        and ctx.owner_sub == sess.user_sub
        and not is_default
    )
    reader = ctx.reader
    storage = ctx.storage
    last_report = ctx.last_build_report
    manifest = reader.get_manifest()
    backend_info = dict(storage.describe())
    if getattr(cfg, "hide_paths", False):
        backend_info.pop("root", None)
        if backend_info.get("folder_id"):
            backend_info["folder_id"] = "<redacted>"
    payload = {
        "status": "ok",
        "version": __version__,
        "read_only": True,
        "ready": bool(getattr(request.app.state, "ready", True) or manifest),
        "build_error": global_build_error if is_default else None,
        "reload_requires_token": bool(expected_token) and not is_own_tenant,
        "backend": backend_info,
        "schema_version": manifest.get("schema_version", "1.1.1"),
        "compiler_version": manifest.get("compiler_version", COMPILER_VERSION),
        "slug_count": len(manifest.get("slug_hashes") or {}),
        "slugs": sorted((manifest.get("slug_hashes") or {}).keys()),
        "built_at": manifest.get("built_at", ""),
        "last_build_ms": last_report.elapsed_ms if last_report else manifest.get("last_build_ms", 0.0),
        "cache_hit": last_report.cache_hit if last_report else True,
        "dirty_slugs": last_report.dirty_slugs if last_report else [],
        "global_hash": manifest.get("global_hash", ""),
    }
    return _json_obj_response(request, payload, is_private=ctx.is_private)


@router.get("/schema")
def get_schema(request: Request) -> Response:
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    ae = request.headers.get("accept-encoding", "")
    raw, enc = reader.get_precompressed_artifact("schema_compiled.json", accept_encoding=ae)
    if raw is None:
        raise HTTPException(status_code=404, detail="Compiled schema not found")
    return _json_bytes_response(
        request,
        raw,
        etag=reader.get_etag(suffix=f"schema:{enc or 'raw'}", tenant_salt=ctx.tenant_key),
        content_encoding=enc,
        is_private=ctx.is_private,
    )


@router.get("/meta")
def get_meta(request: Request) -> Response:
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    ae = request.headers.get("accept-encoding", "")
    raw, enc = reader.get_precompressed_artifact("meta_graph.json", accept_encoding=ae)
    if raw is None:
        raise HTTPException(status_code=404, detail="Meta-graph cache not found")
    return _json_bytes_response(
        request,
        raw,
        etag=reader.get_etag(suffix=f"meta:{enc or 'raw'}", tenant_salt=ctx.tenant_key),
        content_encoding=enc,
        is_private=ctx.is_private,
    )


@router.get("/overview")
def get_overview(request: Request) -> Response:
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    ae = request.headers.get("accept-encoding", "")
    raw, enc = reader.get_precompressed_artifact("overview_supergraph.slim.json", accept_encoding=ae)
    if raw is None:
        raise HTTPException(status_code=404, detail="Overview supergraph cache not found")
    return _json_bytes_response(
        request,
        raw,
        etag=reader.get_etag(suffix=f"overview:{enc or 'raw'}", tenant_salt=ctx.tenant_key),
        content_encoding=enc,
        is_private=ctx.is_private,
    )


@router.get("/graphs/{slug}/skeleton")
def get_graph_skeleton(
    request: Request,
    slug: str,
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
    layout: str = Query("force", pattern="^(force|hierarchical|concentric)$"),
) -> Response:
    _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    ae = request.headers.get("accept-encoding", "")
    raw, enc = reader.get_skeleton_precompressed(slug, mode=mode, layout=layout, accept_encoding=ae)
    if raw is None:
        raise HTTPException(status_code=404, detail=f"Graph '{slug}' not found")
    etag = reader.get_etag(
        slug,
        suffix=f"skel:{mode}:{layout}:{enc or 'raw'}",
        tenant_salt=ctx.tenant_key,
    )
    return _json_bytes_response(
        request,
        raw,
        etag=etag,
        content_encoding=enc,
        is_private=ctx.is_private,
    )


@router.get("/graphs/{slug}/records")
def list_graph_records(
    request: Request,
    slug: str,
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
    record_type: str | None = None,
    node_type: str | None = None,
    edge_rel: str | None = None,
    status: str | None = None,
    polarity: str | None = None,
    evidence_tier: str | None = None,
    delta_state: str | None = None,
    min_confidence: float | None = Query(None, ge=0.0, le=1.0),
    q: str | None = None,
    sort_by: str = "record_id",
    sort_dir: str = Query("asc", pattern="^(asc|desc)$"),
    offset: int = Query(0, ge=0),
    limit: int = Query(100, ge=1, le=500),
    include_record: bool = Query(True),
) -> Response:
    _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    etag = reader.get_etag(
        slug,
        suffix=(
            f"recs:{mode}:{record_type}:{node_type}:{edge_rel}:{status}:{polarity}:"
            f"{evidence_tier}:{delta_state}:{min_confidence}:{q}:{sort_by}:{sort_dir}:"
            f"{offset}:{limit}:{include_record}"
        ),
        tenant_salt=ctx.tenant_key,
    )
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    res = reader.list_records(
        slug,
        mode=mode,
        record_type=record_type,
        node_type=node_type,
        edge_rel=edge_rel,
        status=status,
        polarity=polarity,
        evidence_tier=evidence_tier,
        delta_state=delta_state,
        min_confidence=min_confidence,
        q=q,
        sort_by=sort_by,
        sort_dir=sort_dir,
        offset=offset,
        limit=limit,
        include_record=include_record,
    )
    return _json_obj_response(request, res, etag=etag, is_private=ctx.is_private)


@router.get("/graphs/{slug}/records/{record_id:path}")
def get_graph_record(
    request: Request,
    slug: str,
    record_id: str,
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
) -> Response:
    _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    etag = reader.get_etag(slug, suffix=f"rec:{mode}:{record_id}", tenant_salt=ctx.tenant_key)
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    rec = reader.get_record(slug, record_id, mode=mode)
    if rec is None:
        raise HTTPException(status_code=404, detail=f"Record '{record_id}' not found in '{slug}'")
    return _json_obj_response(request, rec, etag=etag, is_private=ctx.is_private)


@router.get("/graphs/{slug}/replay")
def replay_graph(
    request: Request,
    slug: str,
    up_to_delta: int = Query(0, ge=0),
) -> Response:
    _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    storage = ctx.storage
    reader = ctx.reader
    cfg = request.app.state.config
    etag = reader.get_etag(slug, suffix=f"replay:{up_to_delta}", tenant_salt=ctx.tenant_key)
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    if reader.get_skeleton_bytes(slug, mode="folded") is None:
        raise HTTPException(status_code=404, detail=f"Graph '{slug}' not found")
    proj = replay_graph_up_to(
        storage,
        reader,
        slug,
        up_to_delta=up_to_delta,
        layout_engine=getattr(cfg, "layout_engine", "auto"),
    )
    return _json_obj_response(request, proj, etag=etag, is_private=ctx.is_private)


@router.get("/graphs/{slug}/ego/{node_id:path}")
def get_graph_ego(
    request: Request,
    slug: str,
    node_id: str,
    hops: int = Query(1, ge=1, le=2),
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
) -> Response:
    _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    etag = reader.get_etag(slug, suffix=f"ego:{mode}:{hops}:{node_id}", tenant_salt=ctx.tenant_key)
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    raw = reader.get_skeleton_bytes(slug, mode=mode)
    if raw is None:
        raise HTTPException(status_code=404, detail=f"Graph '{slug}' not found")
    skel = loads(raw)
    return _json_obj_response(
        request,
        extract_ego(skel, node_id, hops=hops),
        etag=etag,
        is_private=ctx.is_private,
    )


@router.get("/graphs/{slug}/path")
def get_shortest_path(
    request: Request,
    slug: str,
    src: str = Query(..., min_length=1),
    dst: str = Query(..., min_length=1),
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
) -> Response:
    _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    etag = reader.get_etag(slug, suffix=f"path:{mode}:{src}:{dst}", tenant_salt=ctx.tenant_key)
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    raw = reader.get_skeleton_bytes(slug, mode=mode)
    if raw is None:
        raise HTTPException(status_code=404, detail=f"Graph '{slug}' not found")
    skel = loads(raw)
    return _json_obj_response(
        request,
        find_shortest_path(skel, src, dst),
        etag=etag,
        is_private=ctx.is_private,
    )


@router.get("/graphs/{slug}/deltas")
def get_graph_deltas(request: Request, slug: str) -> Response:
    _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    etag = reader.get_etag(slug, suffix="deltas", tenant_salt=ctx.tenant_key)
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    return _json_obj_response(
        request,
        {"graph_id": slug, "deltas": reader.get_deltas(slug)},
        etag=etag,
        is_private=ctx.is_private,
    )


@router.get("/graphs/{slug}/raw")
def get_graph_raw(
    request: Request,
    slug: str,
    file: str = Query("graph"),
    line_start: int = Query(1, ge=1),
    line_end: int | None = Query(None, ge=1),
) -> Response:
    _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    storage = ctx.storage
    reader = ctx.reader

    raw_file = file.strip()
    if ".." in raw_file or "\\" in raw_file or raw_file.startswith("/"):
        raise HTTPException(status_code=400, detail="Invalid raw file path")

    if raw_file == "graph" or raw_file == f"graphs/{slug}.jsonl":
        relpath = f"graphs/{slug}.jsonl"
    elif raw_file in {"schema.json", "index.json"}:
        relpath = raw_file
    elif raw_file.startswith("deltas/"):
        delta_name = raw_file[len("deltas/") :]
        if "/" in delta_name or not delta_name.startswith(f"{slug}__") or not delta_name.endswith(".jsonl"):
            raise HTTPException(status_code=400, detail="Invalid delta file for requested graph slug")
        relpath = raw_file
    elif "/" not in raw_file and raw_file.startswith(f"{slug}__") and raw_file.endswith(".jsonl"):
        relpath = f"deltas/{raw_file}"
    else:
        raise HTTPException(status_code=400, detail="Requested raw file is not associated with this graph slug")

    etag = reader.get_etag(
        slug,
        suffix=f"raw:{relpath}:{line_start}:{line_end}",
        tenant_salt=ctx.tenant_key,
    )
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)

    if line_end is not None and line_end < line_start:
        raise HTTPException(status_code=422, detail="line_end must be >= line_start")

    try:
        sliced, total = storage.read_lines(relpath, line_start=line_start, line_end=line_end)
    except StorageError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc

    clamped_end = total if line_end is None else min(total, max(line_start, line_end))
    return _json_obj_response(
        request,
        {
            "relpath": relpath,
            "total_lines": total,
            "line_start": line_start,
            "line_end": clamped_end,
            "lines": [{"line": ln, "text": txt} for ln, txt in sliced],
        },
        etag=etag,
        is_private=ctx.is_private,
    )


@router.get("/audit")
def get_audit(
    request: Request,
    slug: str | None = None,
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
) -> Response:
    if slug is not None:
        _validate_slug(slug)
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    etag = reader.get_etag(slug, suffix=f"audit:{mode}", tenant_salt=ctx.tenant_key)
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    data = reader.get_audit(slug=slug, mode=mode)
    return _json_obj_response(request, data, etag=etag, is_private=ctx.is_private)


@router.get("/search")
def search_records(
    request: Request,
    q: str = Query(""),
    graph: str | None = None,
    record_type: str | None = None,
    node_type: str | None = None,
    status: str | None = None,
    polarity: str | None = None,
    evidence_tier: str | None = None,
    min_confidence: float | None = Query(None, ge=0.0, le=1.0),
    limit: int = Query(40, ge=1, le=200),
) -> Response:
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    etag = reader.get_etag(
        graph,
        suffix=(
            f"search:{q}:{graph}:{record_type}:{node_type}:{status}:"
            f"{polarity}:{evidence_tier}:{min_confidence}:{limit}"
        ),
        tenant_salt=ctx.tenant_key,
    )
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    hits = reader.search_fts(
        q,
        graph=graph,
        record_type=record_type,
        node_type=node_type,
        status=status,
        polarity=polarity,
        evidence_tier=evidence_tier,
        min_confidence=min_confidence,
        limit=limit,
    )
    return _json_obj_response(
        request,
        {"q": q, "count": len(hits), "hits": hits},
        etag=etag,
        is_private=ctx.is_private,
    )


@router.get("/archive")
def list_archive(request: Request) -> Response:
    ctx = _resolve_context(request)
    assert ctx is not None
    reader = ctx.reader
    etag = reader.get_etag(suffix="archive", tenant_salt=ctx.tenant_key)
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    items = reader.list_archive()
    grouped: dict[str, list[dict[str, Any]]] = {}
    for item in items:
        grouped.setdefault(item["stem"], []).append(item)
    return _json_obj_response(
        request,
        {"total": len(items), "items": items, "grouped": grouped},
        etag=etag,
        is_private=ctx.is_private,
    )


@router.get("/archive/{filename}")
def get_archive_file(
    request: Request,
    filename: str,
    diff_with_live: bool = Query(True),
) -> Response:
    if not filename or "/" in filename or "\\" in filename or ".." in filename:
        raise HTTPException(status_code=400, detail="Invalid archive filename")
    ctx = _resolve_context(request)
    assert ctx is not None
    storage = ctx.storage
    reader = ctx.reader
    etag = reader.get_etag(
        suffix=f"archive:{filename}:{diff_with_live}",
        tenant_salt=ctx.tenant_key,
    )
    if _etag_matches(request.headers.get("if-none-match"), etag):
        return _not_modified(etag, is_private=ctx.is_private)
    try:
        res = compute_archive_diff(storage, reader, filename, diff_with_live=diff_with_live)
    except StorageError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc
    return _json_obj_response(request, res, etag=etag, is_private=ctx.is_private)


def _verify_reload_token(request: Request, expected_token: str) -> None:
    auth_header = request.headers.get("authorization", "")
    bearer = auth_header[7:].strip() if auth_header.lower().startswith("bearer ") else ""
    provided = bearer or request.headers.get("x-knowgraph-reload-token", "")
    if not provided or not hmac.compare_digest(provided, expected_token):
        raise HTTPException(status_code=401, detail="Invalid or missing reload token")


@router.post("/reload")
def post_reload(
    request: Request,
    force: bool = Query(False),
) -> Response:
    _enforce_csrf_if_authenticated(request)
    cfg = request.app.state.config
    expected_token = getattr(cfg, "reload_token", None)
    session_manager = request.app.state.session_manager
    tenant_manager = request.app.state.tenant_manager
    sess = session_manager.get_session(request.cookies.get(SESSION_COOKIE))
    is_own_gdrive_session = (
        sess is not None
        and sess.active_mode == "gdrive"
        and bool(sess.selected_folder_id)
    )
    if expected_token and not is_own_gdrive_session:
        _verify_reload_token(request, expected_token)

    ctx = _resolve_context(request)
    assert ctx is not None
    is_default = ctx is tenant_manager.default_context
    is_own_tenant = (
        sess is not None
        and ctx.owner_sub is not None
        and ctx.owner_sub == sess.user_sub
        and not is_default
    )
    if expected_token and not is_own_tenant:
        _verify_reload_token(request, expected_token)

    builder = ctx.builder
    reader = ctx.reader
    with builder._build_lock:
        report = builder.build(force=force)
        reader.close_all_conns()
        ctx.last_build_report = report
        if not ctx.is_private:
            request.app.state.last_build_report = report
        if is_default or tenant_manager.default_context is None:
            request.app.state.ready = True
    return _json_obj_response(
        request,
        {
            "status": "ok",
            "cache_hit": report.cache_hit,
            "full_rebuild": report.full_rebuild,
            "dirty_slugs": report.dirty_slugs,
            "deleted_slugs": report.deleted_slugs,
            "total_slugs": report.total_slugs,
            "elapsed_ms": report.elapsed_ms,
            "global_hash": report.global_hash,
            "built_at": report.built_at,
        },
        is_private=ctx.is_private,
    )


@router.post("/delta-studio/validate")
def post_delta_studio_validate(
    request: Request,
    draft: DeltaDraftRequest,
) -> Response:
    """Strictly read-only Delta Draft Studio: validate, dry-run fold, and compile JSONL."""
    _enforce_csrf_if_authenticated(request)
    ctx = _resolve_context(request)
    assert ctx is not None
    storage = ctx.storage
    reader = ctx.reader
    res = validate_and_preview_delta(draft, storage=storage, reader=reader)
    return _json_obj_response(request, res, is_private=ctx.is_private)
