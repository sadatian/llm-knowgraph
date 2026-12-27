"""AOT Pre-Run Compiler orchestrator with incremental rebuilds and atomic os.replace swaps."""

from __future__ import annotations

import gzip
import os
import shutil
import sqlite3
import time
import uuid
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from knowgraph_app import COMPILER_VERSION
from knowgraph_app._json import dumps_bytes, loads
from knowgraph_app.compiler.audit import audit_graph_state, audit_repository
from knowgraph_app.compiler.fingerprint import (
    RepoInventory,
    compute_fingerprint,
    diff_manifest,
    scan_inventory,
)
from knowgraph_app.compiler.fold import GraphState, build_canonical_state, fold_graph_with_deltas
from knowgraph_app.compiler.loader import (
    ParsedDeltaFile,
    ParsedGraphFile,
    ParseErrorItem,
    parse_delta_jsonl,
    parse_graph_jsonl,
    parse_json_bytes,
)
from knowgraph_app.compiler.projection import (
    build_meta_graph,
    build_overview_supergraph,
    build_slim_projection,
    compile_schema_artifact,
)
from knowgraph_app.compiler.sqlite_store import (
    delete_slug_data,
    init_db,
    replace_archive_index,
    write_audit_row,
    write_deltas_rows,
    write_graph_state_rows,
)
from knowgraph_app.models import ARCHIVE_FILENAME_RE
from knowgraph_app.storage.base import FileStat, StorageBackend


@dataclass(slots=True)
class BuildReport:
    """Telemetry returned by CompilerBuilder.build()."""

    cache_hit: bool
    full_rebuild: bool
    dirty_slugs: list[str] = field(default_factory=list)
    deleted_slugs: list[str] = field(default_factory=list)
    total_slugs: int = 0
    elapsed_ms: float = 0.0
    global_hash: str = ""
    built_at: str = ""


def _atomic_write_bytes(dest: Path, data: bytes, *, precompress_gzip: bool = False) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.parent / f".{dest.name}.tmp_{uuid.uuid4().hex[:8]}"
    tmp.write_bytes(data)
    os.replace(tmp, dest)
    if precompress_gzip:
        gz_dest = dest.with_name(dest.name + ".gz")
        gz_tmp = dest.parent / f".{gz_dest.name}.tmp_{uuid.uuid4().hex[:8]}"
        gz_tmp.write_bytes(gzip.compress(data, compresslevel=6))
        os.replace(gz_tmp, gz_dest)


def _classify_archive_file(st: FileStat) -> dict[str, Any]:
    fname = st.relpath.split("/")[-1]
    m = ARCHIVE_FILENAME_RE.match(fname)
    if m:
        stem = m.group("stem")
        archived_at = m.group("ts")
        ext = (m.group("ext") or "").lower()
    else:
        stem = fname.rsplit(".", 1)[0] if "." in fname else fname
        archived_at = None
        ext = fname.rsplit(".", 1)[1].lower() if "." in fname else ""

    if stem == "schema":
        kind = "schema"
    elif stem == "index":
        kind = "index"
    elif ext == "jsonl" and "__" in stem:
        kind = "delta"
    elif ext == "jsonl":
        kind = "graph"
    else:
        kind = "other"

    return {
        "filename": fname,
        "stem": stem,
        "archived_at": archived_at,
        "artifact_kind": kind,
        "size_bytes": st.size_bytes,
        "mime_type": st.mime_type,
        "diff_summary": None,
    }


def _compile_single_slug_payload(
    slug: str,
    graph_relpath: str | None,
    graph_bytes: bytes | None,
    delta_items: list[tuple[str, bytes]],
    schema: dict[str, Any] | None,
    index_entry: dict[str, Any] | None,
    layout_engine: str,
    slug_hash: str,
) -> dict[str, Any]:
    """Pure function compiling one slug (picklable for ProcessPoolExecutor)."""
    parse_errors: list[ParseErrorItem] = []
    parsed_graph: ParsedGraphFile | None = None
    if graph_relpath and graph_bytes is not None:
        parsed_graph = parse_graph_jsonl(slug, graph_relpath, graph_bytes)
        parse_errors.extend(parsed_graph.parse_errors)

    parsed_deltas: list[ParsedDeltaFile] = []
    for drel, dbytes in delta_items:
        pd = parse_delta_jsonl(slug, drel, dbytes)
        parse_errors.extend(pd.parse_errors)
        parsed_deltas.append(pd)

    canonical_state = build_canonical_state(parsed_graph, slug)
    folded_state = fold_graph_with_deltas(canonical_state, parsed_deltas, schema=schema)

    folded_proj = build_slim_projection(
        folded_state, schema=schema, layout_engine=layout_engine, slug_hash=slug_hash
    )
    canonical_proj = build_slim_projection(
        canonical_state, schema=schema, layout_engine=layout_engine, slug_hash=slug_hash
    )

    graph_size = len(graph_bytes) if graph_bytes is not None else 0
    can_audit_sum, can_audit_find = audit_graph_state(
        canonical_state,
        schema=schema,
        graph_size_bytes=graph_size,
        delta_count=len(parsed_deltas),
        parse_errors=parse_errors,
        index_entry=index_entry,
    )
    fold_audit_sum, fold_audit_find = audit_graph_state(
        folded_state,
        schema=schema,
        graph_size_bytes=graph_size,
        delta_count=len(parsed_deltas),
        parse_errors=parse_errors,
        index_entry=index_entry,
    )

    return {
        "slug": slug,
        "canonical_state": canonical_state,
        "folded_state": folded_state,
        "folded_proj": folded_proj,
        "canonical_proj": canonical_proj,
        "can_audit": (can_audit_sum, can_audit_find),
        "fold_audit": (fold_audit_sum, fold_audit_find),
    }


class CompilerBuilder:
    """Runs the AOT compilation pipeline from a read-only StorageBackend into cache_dir."""

    def __init__(
        self,
        storage: StorageBackend,
        cache_dir: Path | str,
        *,
        layout_engine: str = "auto",
        parallel_workers: int = 0,
        precompress_gzip: bool = True,
    ) -> None:
        self.storage = storage
        self.cache_dir = Path(cache_dir).expanduser().resolve()
        self.layout_engine = layout_engine
        self.parallel_workers = parallel_workers
        self.precompress_gzip = precompress_gzip

    def _read_cached_manifest(self) -> dict[str, Any] | None:
        mpath = self.cache_dir / "manifest.json"
        if not mpath.is_file():
            return None
        try:
            data = loads(mpath.read_bytes())
            return data if isinstance(data, dict) else None
        except Exception:
            return None

    def _cache_artifacts_intact(self) -> bool:
        required = [
            self.cache_dir / "manifest.json",
            self.cache_dir / "meta_graph.json",
            self.cache_dir / "overview_supergraph.slim.json",
            self.cache_dir / "schema_compiled.json",
            self.cache_dir / "store.sqlite",
        ]
        return all(p.is_file() for p in required)

    def build(self, *, force: bool = False) -> BuildReport:
        """Fingerprint storage, incrementally compile dirty slugs, and atomically swap manifest."""
        t0 = time.perf_counter()
        self.cache_dir.mkdir(parents=True, exist_ok=True)
        proj_dir = self.cache_dir / "projections"
        proj_dir.mkdir(parents=True, exist_ok=True)

        files = self.storage.list_files()
        inv: RepoInventory = scan_inventory(files)
        fp = compute_fingerprint(inv)

        cached_manifest = None if force else self._read_cached_manifest()
        if cached_manifest and not self._cache_artifacts_intact():
            cached_manifest = None

        cdiff = diff_manifest(fp, cached_manifest)

        if cdiff.is_clean_hit:
            elapsed = (time.perf_counter() - t0) * 1000.0
            return BuildReport(
                cache_hit=True,
                full_rebuild=False,
                dirty_slugs=[],
                deleted_slugs=[],
                total_slugs=len(fp.slug_hashes),
                elapsed_ms=round(elapsed, 3),
                global_hash=fp.global_hash,
                built_at=str(cached_manifest.get("built_at", "")) if cached_manifest else "",
            )

        # Read schema.json and index.json (only when needed)
        schema_data: dict[str, Any] | None = None
        if inv.schema_file:
            schema_data, _ = parse_json_bytes(self.storage.read_bytes("schema.json"), "schema.json")
        if cdiff.full_rebuild or not (self.cache_dir / "schema_compiled.json").is_file():
            schema_compiled = compile_schema_artifact(schema_data)
            _atomic_write_bytes(
                self.cache_dir / "schema_compiled.json",
                dumps_bytes(schema_compiled),
                precompress_gzip=self.precompress_gzip,
            )

        index_data: dict[str, Any] | None = None
        index_by_slug: dict[str, dict[str, Any]] = {}
        if inv.index_file:
            index_data, _ = parse_json_bytes(self.storage.read_bytes("index.json"), "index.json")
            if index_data and isinstance(index_data.get("graphs"), list):
                for entry in index_data["graphs"]:
                    if isinstance(entry, dict) and entry.get("graph_id"):
                        index_by_slug[str(entry["graph_id"])] = entry

        # Prepare raw bytes for dirty slugs (strictly minimal reads!)
        dirty_sorted = sorted(cdiff.dirty_slugs)
        work_args: list[tuple[Any, ...]] = []
        for slug in dirty_sorted:
            gfile = inv.graph_files.get(slug)
            g_rel = gfile.relpath if gfile else None
            g_bytes = self.storage.read_bytes(g_rel) if g_rel else None
            d_items: list[tuple[str, bytes]] = [
                (d.relpath, self.storage.read_bytes(d.relpath))
                for d in inv.delta_files.get(slug, [])
            ]
            work_args.append(
                (
                    slug,
                    g_rel,
                    g_bytes,
                    d_items,
                    schema_data,
                    index_by_slug.get(slug),
                    self.layout_engine,
                    fp.slug_hashes[slug],
                )
            )

        # Compile dirty slugs (parallel pool when >= 4 dirty slugs)
        compiled_results: list[dict[str, Any]] = []
        if len(work_args) >= 4:
            max_workers = self.parallel_workers or min(4, os.cpu_count() or 2)
            with ProcessPoolExecutor(max_workers=max_workers) as pool:
                futures = [pool.submit(_compile_single_slug_payload, *args) for args in work_args]
                compiled_results = [f.result() for f in futures]
        else:
            compiled_results = [_compile_single_slug_payload(*args) for args in work_args]

        # Full rebuild writes to temp DB and swaps atomically; incremental updates in single transaction
        db_path = self.cache_dir / "store.sqlite"
        if cdiff.full_rebuild:
            tmp_dir = self.cache_dir / f".tmp_{uuid.uuid4().hex[:8]}"
            tmp_dir.mkdir(parents=True, exist_ok=True)
            work_db_path = tmp_dir / "store.sqlite"
        else:
            tmp_dir = None
            work_db_path = db_path

        conn = init_db(work_db_path)
        try:
            conn.execute("BEGIN IMMEDIATE")
            for slug in cdiff.deleted_slugs:
                delete_slug_data(conn, slug)
                for suffix in ("__folded.slim.json", "__canonical.slim.json"):
                    for ext in ("", ".gz"):
                        p = proj_dir / f"{slug}{suffix}{ext}"
                        if p.exists():
                            p.unlink()

            for res in compiled_results:
                slug = res["slug"]
                delete_slug_data(conn, slug)
                write_graph_state_rows(conn, res["canonical_state"])
                write_graph_state_rows(conn, res["folded_state"])
                write_deltas_rows(conn, res["folded_state"])
                write_audit_row(
                    conn,
                    graph_id=slug,
                    mode="canonical",
                    summary=res["can_audit"][0],
                    findings=res["can_audit"][1],
                )
                write_audit_row(
                    conn,
                    graph_id=slug,
                    mode="folded",
                    summary=res["fold_audit"][0],
                    findings=res["fold_audit"][1],
                )

                # Write slim projections atomically
                _atomic_write_bytes(
                    proj_dir / f"{slug}__folded.slim.json",
                    dumps_bytes(res["folded_proj"]),
                    precompress_gzip=self.precompress_gzip,
                )
                _atomic_write_bytes(
                    proj_dir / f"{slug}__canonical.slim.json",
                    dumps_bytes(res["canonical_proj"]),
                    precompress_gzip=self.precompress_gzip,
                )

            # Repo-wide audit
            if cdiff.full_rebuild or cdiff.repo_meta_dirty:
                repo_sum, repo_find = audit_repository(inv, schema_data)
                write_audit_row(
                    conn,
                    graph_id="__repo__",
                    mode="repo",
                    summary=repo_sum,
                    findings=repo_find,
                )

            # Archive metadata index (zero raw archive file downloads!)
            if cdiff.full_rebuild or cdiff.archive_dirty:
                archive_entries = [_classify_archive_file(st) for st in inv.archive_files]
                replace_archive_index(conn, archive_entries)

            conn.commit()
        except Exception:
            conn.rollback()
            conn.close()
            if tmp_dir and tmp_dir.exists():
                shutil.rmtree(tmp_dir, ignore_errors=True)
            raise
        else:
            # Checkpoint WAL before atomic swap on full rebuild
            if cdiff.full_rebuild:
                conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
            conn.close()

        if cdiff.full_rebuild and tmp_dir is not None:
            os.replace(work_db_path, db_path)
            # Clean stale WAL/SHM from prior DB if any
            for suffix in ("-wal", "-shm"):
                stale = Path(str(db_path) + suffix)
                if stale.exists():
                    stale.unlink(missing_ok=True)
            shutil.rmtree(tmp_dir, ignore_errors=True)

        # Assemble meta_graph.json + overview_supergraph.slim.json from all active projections
        folded_projs: dict[str, dict[str, Any]] = {}
        canonical_counts: dict[str, dict[str, int]] = {}
        audit_summaries: dict[str, dict[str, Any]] = {}

        read_conn = sqlite3.connect(str(db_path))
        try:
            for slug in sorted(fp.slug_hashes.keys()):
                fp_file = proj_dir / f"{slug}__folded.slim.json"
                cp_file = proj_dir / f"{slug}__canonical.slim.json"
                if fp_file.is_file():
                    folded_projs[slug] = loads(fp_file.read_bytes())
                if cp_file.is_file():
                    cp = loads(cp_file.read_bytes())
                    canonical_counts[slug] = {
                        "nodes": cp["meta"]["node_count"],
                        "edges": cp["meta"]["edge_count"],
                        "conflicts": cp["meta"]["conflict_count"],
                    }
                row = read_conn.execute(
                    "SELECT summary_json FROM audits WHERE graph_id = ? AND mode = 'folded'",
                    (slug,),
                ).fetchone()
                if row:
                    audit_summaries[slug] = loads(row[0])
        finally:
            read_conn.close()

        meta_graph = build_meta_graph(
            folded_projs,
            canonical_counts=canonical_counts,
            audit_summaries=audit_summaries,
            index_data=index_data,
            archive_count=len(inv.archive_files),
        )
        _atomic_write_bytes(
            self.cache_dir / "meta_graph.json",
            dumps_bytes(meta_graph),
            precompress_gzip=self.precompress_gzip,
        )

        overview = build_overview_supergraph(folded_projs)
        _atomic_write_bytes(
            self.cache_dir / "overview_supergraph.slim.json",
            dumps_bytes(overview),
            precompress_gzip=self.precompress_gzip,
        )

        elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 3)
        built_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        manifest = {
            "compiler_version": COMPILER_VERSION,
            "schema_version": (schema_data or {}).get("schema_version", "1.1.1"),
            "backend": self.storage.backend_name,
            "schema_hash": fp.schema_hash,
            "index_hash": fp.index_hash,
            "archive_hash": fp.archive_hash,
            "repo_meta_hash": fp.repo_meta_hash,
            "global_hash": fp.global_hash,
            "slug_hashes": fp.slug_hashes,
            "built_at": built_at,
            "last_build_ms": elapsed_ms,
        }
        _atomic_write_bytes(self.cache_dir / "manifest.json", dumps_bytes(manifest, indent=True))

        return BuildReport(
            cache_hit=False,
            full_rebuild=cdiff.full_rebuild,
            dirty_slugs=dirty_sorted,
            deleted_slugs=sorted(cdiff.deleted_slugs),
            total_slugs=len(fp.slug_hashes),
            elapsed_ms=elapsed_ms,
            global_hash=fp.global_hash,
            built_at=built_at,
        )
