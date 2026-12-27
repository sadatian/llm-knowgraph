"""Versioned read-only REST API (/api/v1) with zero-re-serialization precompressed bytes & ETag/304."""

from __future__ import annotations

from typing import Any

from fastapi import APIRouter, HTTPException, Query, Request, Response

from knowgraph_app import __version__
from knowgraph_app._json import dumps_bytes, loads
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


def _json_bytes_response(
    request: Request,
    payload: bytes,
    *,
    etag: str | None = None,
    content_encoding: str | None = None,
) -> Response:
    if etag and request.headers.get("if-none-match") == etag:
        return Response(status_code=304, headers={"ETag": etag, "Cache-Control": "no-cache"})
    headers = {"Cache-Control": "no-cache", "Vary": "Accept-Encoding"}
    if etag:
        headers["ETag"] = etag
    if content_encoding:
        headers["Content-Encoding"] = content_encoding
    return Response(content=payload, media_type="application/json", headers=headers)


def _json_obj_response(
    request: Request,
    obj: Any,
    *,
    etag: str | None = None,
) -> Response:
    if etag and request.headers.get("if-none-match") == etag:
        return Response(status_code=304, headers={"ETag": etag, "Cache-Control": "no-cache"})
    headers = {"Cache-Control": "no-cache"}
    if etag:
        headers["ETag"] = etag
    return Response(content=dumps_bytes(obj), media_type="application/json", headers=headers)


@router.get("/health")
def get_health(request: Request) -> Response:
    reader = request.app.state.reader
    storage = request.app.state.storage
    last_report = request.app.state.last_build_report
    manifest = reader.get_manifest()
    payload = {
        "status": "ok",
        "version": __version__,
        "read_only": True,
        "backend": storage.describe(),
        "schema_version": manifest.get("schema_version", "1.1.1"),
        "compiler_version": manifest.get("compiler_version", __version__),
        "slug_count": len(manifest.get("slug_hashes") or {}),
        "slugs": sorted((manifest.get("slug_hashes") or {}).keys()),
        "built_at": manifest.get("built_at", ""),
        "last_build_ms": last_report.elapsed_ms if last_report else manifest.get("last_build_ms", 0.0),
        "cache_hit": last_report.cache_hit if last_report else True,
        "dirty_slugs": last_report.dirty_slugs if last_report else [],
        "global_hash": manifest.get("global_hash", ""),
    }
    return _json_obj_response(request, payload)


@router.get("/schema")
def get_schema(request: Request) -> Response:
    reader = request.app.state.reader
    ae = request.headers.get("accept-encoding", "")
    raw, enc = reader.get_precompressed_artifact("schema_compiled.json", accept_encoding=ae)
    if raw is None:
        raise HTTPException(status_code=404, detail="Compiled schema not found")
    return _json_bytes_response(
        request,
        raw,
        etag=reader.get_etag(suffix=f"schema:{enc or 'raw'}"),
        content_encoding=enc,
    )


@router.get("/meta")
def get_meta(request: Request) -> Response:
    reader = request.app.state.reader
    ae = request.headers.get("accept-encoding", "")
    raw, enc = reader.get_precompressed_artifact("meta_graph.json", accept_encoding=ae)
    if raw is None:
        raise HTTPException(status_code=404, detail="Meta-graph cache not found")
    return _json_bytes_response(
        request,
        raw,
        etag=reader.get_etag(suffix=f"meta:{enc or 'raw'}"),
        content_encoding=enc,
    )


@router.get("/overview")
def get_overview(request: Request) -> Response:
    reader = request.app.state.reader
    ae = request.headers.get("accept-encoding", "")
    raw, enc = reader.get_precompressed_artifact("overview_supergraph.slim.json", accept_encoding=ae)
    if raw is None:
        raise HTTPException(status_code=404, detail="Overview supergraph cache not found")
    return _json_bytes_response(
        request,
        raw,
        etag=reader.get_etag(suffix=f"overview:{enc or 'raw'}"),
        content_encoding=enc,
    )


@router.get("/graphs/{slug}/skeleton")
def get_graph_skeleton(
    request: Request,
    slug: str,
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
    layout: str = Query("force", pattern="^(force|hierarchical|concentric)$"),
) -> Response:
    _validate_slug(slug)
    reader = request.app.state.reader
    ae = request.headers.get("accept-encoding", "")
    raw, enc = reader.get_skeleton_precompressed(slug, mode=mode, layout=layout, accept_encoding=ae)
    if raw is None:
        raise HTTPException(status_code=404, detail=f"Graph '{slug}' not found")
    etag = reader.get_etag(slug, suffix=f"skel:{mode}:{layout}:{enc or 'raw'}")
    return _json_bytes_response(request, raw, etag=etag, content_encoding=enc)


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
) -> Response:
    _validate_slug(slug)
    reader = request.app.state.reader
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
    )
    return _json_obj_response(request, res)


@router.get("/graphs/{slug}/records/{record_id:path}")
def get_graph_record(
    request: Request,
    slug: str,
    record_id: str,
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
) -> Response:
    _validate_slug(slug)
    reader = request.app.state.reader
    rec = reader.get_record(slug, record_id, mode=mode)
    if rec is None:
        raise HTTPException(status_code=404, detail=f"Record '{record_id}' not found in '{slug}'")
    etag = reader.get_etag(slug, suffix=f"rec:{mode}:{record_id}")
    return _json_obj_response(request, rec, etag=etag)


@router.get("/graphs/{slug}/replay")
def replay_graph(
    request: Request,
    slug: str,
    up_to_delta: int = Query(0, ge=0),
) -> Response:
    _validate_slug(slug)
    storage = request.app.state.storage
    reader = request.app.state.reader
    if reader.get_skeleton_bytes(slug, mode="folded") is None:
        raise HTTPException(status_code=404, detail=f"Graph '{slug}' not found")
    proj = replay_graph_up_to(storage, reader, slug, up_to_delta=up_to_delta)
    return _json_obj_response(request, proj)


@router.get("/graphs/{slug}/ego/{node_id:path}")
def get_graph_ego(
    request: Request,
    slug: str,
    node_id: str,
    hops: int = Query(1, ge=1, le=2),
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
) -> Response:
    _validate_slug(slug)
    reader = request.app.state.reader
    raw = reader.get_skeleton_bytes(slug, mode=mode)
    if raw is None:
        raise HTTPException(status_code=404, detail=f"Graph '{slug}' not found")
    skel = loads(raw)
    return _json_obj_response(request, extract_ego(skel, node_id, hops=hops))


@router.get("/graphs/{slug}/path")
def get_shortest_path(
    request: Request,
    slug: str,
    src: str = Query(..., min_length=1),
    dst: str = Query(..., min_length=1),
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
) -> Response:
    _validate_slug(slug)
    reader = request.app.state.reader
    raw = reader.get_skeleton_bytes(slug, mode=mode)
    if raw is None:
        raise HTTPException(status_code=404, detail=f"Graph '{slug}' not found")
    skel = loads(raw)
    return _json_obj_response(request, find_shortest_path(skel, src, dst))


@router.get("/graphs/{slug}/deltas")
def get_graph_deltas(request: Request, slug: str) -> Response:
    _validate_slug(slug)
    reader = request.app.state.reader
    return _json_obj_response(
        request,
        {"graph_id": slug, "deltas": reader.get_deltas(slug)},
        etag=reader.get_etag(slug, suffix="deltas"),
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
    storage = request.app.state.storage
    if file == "graph":
        relpath = f"graphs/{slug}.jsonl"
    elif file.startswith("deltas/") or file.startswith("graphs/") or file in {"schema.json", "index.json"}:
        relpath = file
    else:
        relpath = f"deltas/{file}"

    try:
        sliced, total = storage.read_lines(relpath, line_start=line_start, line_end=line_end)
    except StorageError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc

    return _json_obj_response(
        request,
        {
            "relpath": relpath,
            "total_lines": total,
            "line_start": line_start,
            "line_end": line_end or total,
            "lines": [{"line": ln, "text": txt} for ln, txt in sliced],
        },
    )


@router.get("/audit")
def get_audit(
    request: Request,
    slug: str | None = None,
    mode: str = Query("folded", pattern="^(folded|canonical)$"),
) -> Response:
    if slug is not None:
        _validate_slug(slug)
    reader = request.app.state.reader
    data = reader.get_audit(slug=slug, mode=mode)
    etag = reader.get_etag(slug, suffix=f"audit:{mode}")
    return _json_obj_response(request, data, etag=etag)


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
    reader = request.app.state.reader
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
    return _json_obj_response(request, {"q": q, "count": len(hits), "hits": hits})


@router.get("/archive")
def list_archive(request: Request) -> Response:
    reader = request.app.state.reader
    items = reader.list_archive()
    grouped: dict[str, list[dict[str, Any]]] = {}
    for item in items:
        grouped.setdefault(item["stem"], []).append(item)
    return _json_obj_response(
        request,
        {"total": len(items), "items": items, "grouped": grouped},
        etag=reader.get_etag(suffix="archive"),
    )


@router.get("/archive/{filename}")
def get_archive_file(
    request: Request,
    filename: str,
    diff_with_live: bool = Query(True),
) -> Response:
    storage = request.app.state.storage
    reader = request.app.state.reader
    try:
        res = compute_archive_diff(storage, reader, filename, diff_with_live=diff_with_live)
    except StorageError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc
    return _json_obj_response(request, res)


@router.post("/reload")
def post_reload(
    request: Request,
    force: bool = Query(False),
) -> Response:
    builder = request.app.state.builder
    reader = request.app.state.reader
    with builder._build_lock:
        report = builder.build(force=force)
        reader.close_thread_conn()
        request.app.state.last_build_report = report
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
    )


@router.post("/delta-studio/validate")
def post_delta_studio_validate(
    request: Request,
    draft: DeltaDraftRequest,
) -> Response:
    """Strictly read-only Delta Draft Studio: validate, dry-run fold, and compile JSONL."""
    storage = request.app.state.storage
    reader = request.app.state.reader
    res = validate_and_preview_delta(draft, storage=storage, reader=reader)
    return _json_obj_response(request, res)
