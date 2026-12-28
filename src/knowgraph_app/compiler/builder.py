"""AOT Pre-Run Compiler orchestrator with incremental rebuilds, RLock, and atomic staging."""

from __future__ import annotations

import gzip
import multiprocessing
import os
import shutil
import sqlite3
import threading
import time
import uuid
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from dataclasses import dataclass, field
from datetime import UTC, datetime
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
from knowgraph_app.compiler.fold import (
    build_canonical_state,
    fold_graph_with_deltas,
)
from knowgraph_app.compiler.loader import (
    ParsedDeltaFile,
    ParsedGraphFile,
    ParseErrorItem,
    parse_delta_jsonl,
    parse_graph_jsonl,
    parse_json_bytes,
)
from knowgraph_app.compiler.projection import (
    LAYOUT_NAMES,
    build_meta_graph,
    build_overview_supergraph,
    build_slim_projections,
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

try:
    import brotli as _brotli
except ImportError:  # pragma: no cover - optional dependency
    _brotli = None  # type: ignore[assignment]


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


def _projection_filename(slug: str, mode: str, layout: str) -> str:
    if layout == "force":
        return f"{slug}__{mode}.slim.json"
    return f"{slug}__{mode}__{layout}.slim.json"


def _write_staged_bytes(dest: Path, data: bytes, *, precompress: bool = False) -> None:
    """Write bytes + optional .gz / .br siblings directly into a staged directory."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_bytes(data)
    if precompress:
        dest.with_name(dest.name + ".gz").write_bytes(gzip.compress(data, compresslevel=6))
        if _brotli is not None:
            dest.with_name(dest.name + ".br").write_bytes(_brotli.compress(data, quality=5))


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
        if _brotli is not None:
            br_dest = dest.with_name(dest.name + ".br")
            br_tmp = dest.parent / f".{br_dest.name}.tmp_{uuid.uuid4().hex[:8]}"
            br_tmp.write_bytes(_brotli.compress(data, quality=5))
            os.replace(br_tmp, br_dest)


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


def _extract_ids_from_jsonl(raw_bytes: bytes) -> tuple[set[str], set[str]]:
    nodes: set[str] = set()
    edges: set[str] = set()
    for line in raw_bytes.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            obj = loads(line)
        except Exception:
            continue
        if not isinstance(obj, dict):
            continue
        rt = obj.get("record_type")
        rid = obj.get("id")
        if rt == "node" and rid:
            nodes.add(str(rid))
        elif rt == "edge" and rid:
            edges.add(str(rid))
    return nodes, edges


def _compute_local_archive_diffs(
    storage: StorageBackend,
    inv: RepoInventory,
    entries: list[dict[str, Any]],
) -> None:
    """Pre-compute archive_index.diff_summary for local filesystem archives (zero Drive downloads)."""
    if storage.backend_name != "local":
        return
    current_ids_cache: dict[str, tuple[set[str], set[str]]] = {}
    for entry in entries:
        if entry["artifact_kind"] != "graph":
            continue
        stem = entry["stem"]
        arch_rel = f"archive/{entry['filename']}"
        try:
            arch_nodes, arch_edges = _extract_ids_from_jsonl(storage.read_bytes(arch_rel))
        except Exception:
            continue
        if stem in inv.graph_files:
            if stem not in current_ids_cache:
                try:
                    current_ids_cache[stem] = _extract_ids_from_jsonl(
                        storage.read_bytes(inv.graph_files[stem].relpath)
                    )
                except Exception:
                    continue
            cur_nodes, cur_edges = current_ids_cache[stem]
            entry["diff_summary"] = {
                "compared_to": f"graphs/{stem}.jsonl",
                "added_nodes": sorted(cur_nodes - arch_nodes),
                "removed_nodes": sorted(arch_nodes - cur_nodes),
                "added_edges": sorted(cur_edges - arch_edges),
                "removed_edges": sorted(arch_edges - cur_edges),
                "archive_node_count": len(arch_nodes),
                "archive_edge_count": len(arch_edges),
            }


def _refresh_index_drift_in_db(
    conn: sqlite3.Connection,
    slugs: list[str],
    index_by_slug: dict[str, dict[str, Any]],
) -> None:
    """Refresh index_drift audit findings when only index.json changed."""
    for slug in slugs:
        for mode in ("canonical", "folded"):
            row = conn.execute(
                "SELECT summary_json, findings_json FROM audits WHERE graph_id = ? AND mode = ?",
                (slug, mode),
            ).fetchone()
            if not row:
                continue
            summary = loads(row[0])
            findings = [f for f in loads(row[1]) if f.get("code") != "index_drift"]
            idx_entry = index_by_slug.get(slug)
            n_cnt = summary.get("node_count", 0)
            e_cnt = summary.get("edge_count", 0)
            c_cnt = summary.get("conflict_count", 0)
            if idx_entry is None:
                findings.append(
                    {
                        "code": "index_drift",
                        "severity": "info",
                        "graph_id": slug,
                        "target_id": "_meta",
                        "record_type": "_meta",
                        "origin_file": None,
                        "origin_line": None,
                        "message": f"Graph {slug} is absent from index.json (stale index; graphs/ + deltas/ used as truth)",
                        "details": {},
                    }
                )
            else:
                diffs: list[str] = []
                if idx_entry.get("node_count") != n_cnt:
                    diffs.append(f"nodes: index={idx_entry.get('node_count')} vs {mode}={n_cnt}")
                if idx_entry.get("edge_count") != e_cnt:
                    diffs.append(f"edges: index={idx_entry.get('edge_count')} vs {mode}={e_cnt}")
                if idx_entry.get("conflict_count") != c_cnt:
                    diffs.append(f"conflicts: index={idx_entry.get('conflict_count')} vs {mode}={c_cnt}")
                if diffs:
                    findings.append(
                        {
                            "code": "index_drift",
                            "severity": "info",
                            "graph_id": slug,
                            "target_id": "_meta",
                            "record_type": "_meta",
                            "origin_file": None,
                            "origin_line": None,
                            "message": f"index.json drift for {slug} ({'; '.join(diffs)})",
                            "details": {},
                        }
                    )
            summary["fail_count"] = sum(1 for f in findings if f["severity"] == "fail")
            summary["warn_count"] = sum(1 for f in findings if f["severity"] == "warn")
            summary["info_count"] = sum(1 for f in findings if f["severity"] == "info")
            summary["total_findings"] = len(findings)
            summary["status"] = (
                "fail" if summary["fail_count"] > 0 else ("warn" if summary["warn_count"] > 0 else "pass")
            )
            write_audit_row(conn, graph_id=slug, mode=mode, summary=summary, findings=findings)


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

    zero_deltas = len(parsed_deltas) == 0
    folded_projs = build_slim_projections(
        folded_state, schema=schema, layout_engine=layout_engine, slug_hash=slug_hash
    )
    canonical_projs = (
        None
        if zero_deltas
        else build_slim_projections(
            canonical_state, schema=schema, layout_engine=layout_engine, slug_hash=slug_hash
        )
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
        "zero_deltas": zero_deltas,
        "canonical_state": canonical_state,
        "folded_state": folded_state,
        "folded_projs": folded_projs,
        "canonical_projs": canonical_projs,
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
        restrict_permissions: bool = False,
    ) -> None:
        self.storage = storage
        self.cache_dir = Path(cache_dir).expanduser().resolve()
        self.layout_engine = layout_engine
        self.parallel_workers = parallel_workers
        self.precompress_gzip = precompress_gzip
        self.restrict_permissions = restrict_permissions
        self._build_lock = threading.RLock()

    def _read_cached_manifest(self) -> dict[str, Any] | None:
        mpath = self.cache_dir / "manifest.json"
        if not mpath.is_file():
            return None
        try:
            data = loads(mpath.read_bytes())
            return data if isinstance(data, dict) else None
        except Exception:
            return None

    def _cache_artifacts_intact(self, manifest: dict[str, Any] | None = None) -> bool:
        required = [
            self.cache_dir / "manifest.json",
            self.cache_dir / "meta_graph.json",
            self.cache_dir / "overview_supergraph.slim.json",
            self.cache_dir / "schema_compiled.json",
            self.cache_dir / "store.sqlite",
        ]
        if not all(p.is_file() for p in required):
            return False
        if manifest and isinstance(manifest.get("slug_hashes"), dict):
            proj_dir = self.cache_dir / "projections"
            zero_deltas_map = manifest.get("zero_deltas") if isinstance(manifest.get("zero_deltas"), dict) else {}
            for slug in manifest["slug_hashes"]:
                modes = ("folded",) if zero_deltas_map.get(slug) is True else ("folded", "canonical")
                for mode in modes:
                    if not (proj_dir / _projection_filename(slug, mode, "force")).is_file():
                        return False
        return True

    def _promote_staged_dir(self, stage_dir: Path) -> None:
        """Atomically promote all staged artifacts into cache_dir after full build succeeds."""
        proj_stage = stage_dir / "projections"
        proj_dest = self.cache_dir / "projections"
        proj_dest.mkdir(parents=True, exist_ok=True)
        if proj_stage.is_dir():
            expected_names = {p.name for p in proj_stage.iterdir() if p.is_file()}
            for p in proj_stage.iterdir():
                if p.is_file():
                    os.replace(p, proj_dest / p.name)
            for existing in proj_dest.iterdir():
                if existing.is_file() and existing.name not in expected_names:
                    existing.unlink(missing_ok=True)

        # Promote SQLite DB first, clear stale WAL/SHM, then promote JSON artifacts, manifest last
        db_stage = stage_dir / "store.sqlite"
        db_dest = self.cache_dir / "store.sqlite"
        if db_stage.is_file():
            os.replace(db_stage, db_dest)
            for suffix in ("-wal", "-shm"):
                stale = Path(str(db_dest) + suffix)
                if stale.exists():
                    stale.unlink(missing_ok=True)

        for p in sorted(stage_dir.iterdir()):
            if not p.is_file() or p.name in ("store.sqlite", "manifest.json"):
                continue
            os.replace(p, self.cache_dir / p.name)

        manifest_stage = stage_dir / "manifest.json"
        if manifest_stage.is_file():
            os.replace(manifest_stage, self.cache_dir / "manifest.json")

    def build(self, *, force: bool = False) -> BuildReport:
        """Fingerprint storage, incrementally compile dirty slugs, and atomically swap cache."""
        with self._build_lock:
            return self._build_locked(force=force)

    def _build_locked(self, *, force: bool = False) -> BuildReport:
        t0 = time.perf_counter()
        self.cache_dir.mkdir(parents=True, exist_ok=True)
        proj_dir = self.cache_dir / "projections"
        proj_dir.mkdir(parents=True, exist_ok=True)

        files = self.storage.list_files()
        inv: RepoInventory = scan_inventory(files)
        fp = compute_fingerprint(inv)

        cached_manifest = None if force else self._read_cached_manifest()
        if cached_manifest and not self._cache_artifacts_intact(cached_manifest):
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

        stage_dir: Path | None = None
        if cdiff.full_rebuild:
            stage_dir = self.cache_dir / f".tmp_{uuid.uuid4().hex[:8]}"
            (stage_dir / "projections").mkdir(parents=True, exist_ok=True)

        try:
            # Read schema.json and index.json (only when needed)
            schema_data: dict[str, Any] | None = None
            if inv.schema_file:
                schema_data, _ = parse_json_bytes(self.storage.read_bytes("schema.json"), "schema.json")
            if cdiff.full_rebuild or not (self.cache_dir / "schema_compiled.json").is_file():
                schema_compiled = compile_schema_artifact(schema_data)
                if stage_dir is not None:
                    _write_staged_bytes(
                        stage_dir / "schema_compiled.json",
                        dumps_bytes(schema_compiled),
                        precompress=self.precompress_gzip,
                    )
                else:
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

            # Prepare raw bytes for dirty slugs (strictly minimal reads; parallelized for GDrive!)
            dirty_sorted = sorted(cdiff.dirty_slugs)
            prefetched: dict[str, bytes] = {}
            if self.storage.backend_name == "gdrive" and dirty_sorted:
                relpaths_to_fetch: list[str] = []
                for slug in dirty_sorted:
                    gfile = inv.graph_files.get(slug)
                    if gfile:
                        relpaths_to_fetch.append(gfile.relpath)
                    for d in inv.delta_files.get(slug, []):
                        relpaths_to_fetch.append(d.relpath)
                if len(relpaths_to_fetch) > 1:
                    with ThreadPoolExecutor(max_workers=min(4, len(relpaths_to_fetch))) as io_pool:
                        futs = {
                            rp: io_pool.submit(self.storage.read_bytes, rp)
                            for rp in relpaths_to_fetch
                        }
                        for rp, fut in futs.items():
                            prefetched[rp] = fut.result()

            def _read_rel(rel: str) -> bytes:
                return prefetched[rel] if rel in prefetched else self.storage.read_bytes(rel)

            work_args: list[tuple[Any, ...]] = []
            for slug in dirty_sorted:
                gfile = inv.graph_files.get(slug)
                g_rel = gfile.relpath if gfile else None
                g_bytes = _read_rel(g_rel) if g_rel else None
                d_items: list[tuple[str, bytes]] = [
                    (d.relpath, _read_rel(d.relpath))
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

            # Compile dirty slugs (parallel pool when >= 4 dirty slugs and max_workers > 1;
            # use 'spawn' so workers never fork-inherit in-memory user OAuth tokens or locks)
            compiled_results: list[dict[str, Any]] = []
            max_workers = self.parallel_workers if self.parallel_workers > 0 else min(4, os.cpu_count() or 2)
            if len(work_args) >= 4 and max_workers > 1:
                mp_ctx = multiprocessing.get_context("spawn")
                with ProcessPoolExecutor(max_workers=max_workers, mp_context=mp_ctx) as pool:
                    futures = [pool.submit(_compile_single_slug_payload, *args) for args in work_args]
                    compiled_results = [f.result() for f in futures]
            else:
                compiled_results = [_compile_single_slug_payload(*args) for args in work_args]

            work_db_path = (stage_dir / "store.sqlite") if stage_dir is not None else (self.cache_dir / "store.sqlite")
            work_proj_dir = (stage_dir / "projections") if stage_dir is not None else proj_dir

            conn = init_db(work_db_path)
            try:
                conn.execute("BEGIN IMMEDIATE")
                for slug in cdiff.deleted_slugs:
                    delete_slug_data(conn, slug)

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

                # Refresh index_drift rows when only index.json changed on clean slugs
                if cdiff.index_dirty and not cdiff.full_rebuild:
                    clean_slugs = [s for s in sorted(fp.slug_hashes.keys()) if s not in cdiff.dirty_slugs]
                    if clean_slugs:
                        _refresh_index_drift_in_db(conn, clean_slugs, index_by_slug)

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

                # Archive metadata index (pre-computes local diffs; zero raw Drive archive downloads!)
                if cdiff.full_rebuild or cdiff.archive_dirty:
                    archive_entries = [_classify_archive_file(st) for st in inv.archive_files]
                    _compute_local_archive_diffs(self.storage, inv, archive_entries)
                    replace_archive_index(conn, archive_entries)

                conn.commit()
            except Exception:
                conn.rollback()
                conn.close()
                raise
            else:
                if cdiff.full_rebuild:
                    conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
                conn.close()

            # Write/delete projection files ONLY after SQLite transaction commits cleanly
            for slug in cdiff.deleted_slugs:
                for mode in ("folded", "canonical"):
                    for layout in LAYOUT_NAMES:
                        base_name = _projection_filename(slug, mode, layout)
                        for ext in ("", ".gz", ".br"):
                            p = work_proj_dir / f"{base_name}{ext}"
                            if p.exists():
                                p.unlink()

            for res in compiled_results:
                slug = res["slug"]
                if res["zero_deltas"]:
                    # Clean up any stale canonical.* files if slug transitioned from >0 to 0 deltas
                    for layout in LAYOUT_NAMES:
                        base_name = _projection_filename(slug, "canonical", layout)
                        for ext in ("", ".gz", ".br"):
                            p = work_proj_dir / f"{base_name}{ext}"
                            if p.exists():
                                p.unlink()
                    mode_items: tuple[tuple[str, dict[str, Any]], ...] = (
                        ("folded", res["folded_projs"]),
                    )
                else:
                    mode_items = (
                        ("folded", res["folded_projs"]),
                        ("canonical", res["canonical_projs"]),
                    )
                for mode_key, proj_map in mode_items:
                    for layout_name, proj_obj in proj_map.items():
                        dest = work_proj_dir / _projection_filename(slug, mode_key, layout_name)
                        if stage_dir is not None:
                            _write_staged_bytes(
                                dest,
                                dumps_bytes(proj_obj),
                                precompress=self.precompress_gzip,
                            )
                        else:
                            _atomic_write_bytes(
                                dest,
                                dumps_bytes(proj_obj),
                                precompress_gzip=self.precompress_gzip,
                            )

            # Build zero_deltas map (carry forward clean slugs from cached manifest)
            prev_zero_deltas = (
                cached_manifest.get("zero_deltas")
                if cached_manifest and isinstance(cached_manifest.get("zero_deltas"), dict)
                else {}
            )
            compiled_by_slug = {res["slug"]: res for res in compiled_results}
            zero_deltas_map: dict[str, bool] = {}
            for slug in sorted(fp.slug_hashes.keys()):
                if slug in compiled_by_slug:
                    zero_deltas_map[slug] = bool(compiled_by_slug[slug]["zero_deltas"])
                else:
                    zero_deltas_map[slug] = bool(prev_zero_deltas.get(slug, False))

            # Assemble meta_graph.json + overview_supergraph.slim.json
            # Reuse in-memory compiled_results for dirty slugs and batch SQLite reads into 2 bulk SELECTs
            folded_projs: dict[str, dict[str, Any]] = {}
            canonical_counts: dict[str, dict[str, int]] = {}
            audit_summaries: dict[str, dict[str, Any]] = {}
            meta_summaries: dict[str, str] = {}

            for slug in sorted(fp.slug_hashes.keys()):
                in_mem = compiled_by_slug.get(slug)
                if in_mem is not None:
                    fp_obj = in_mem["folded_projs"]["force"]
                    folded_projs[slug] = fp_obj
                    cp_obj = fp_obj if in_mem["zero_deltas"] else in_mem["canonical_projs"]["force"]
                    canonical_counts[slug] = {
                        "nodes": cp_obj["meta"]["node_count"],
                        "edges": cp_obj["meta"]["edge_count"],
                        "conflicts": cp_obj["meta"]["conflict_count"],
                    }
                    continue

                fp_file = work_proj_dir / _projection_filename(slug, "folded", "force")
                if fp_file.is_file():
                    fp_obj = loads(fp_file.read_bytes())
                    folded_projs[slug] = fp_obj
                else:
                    fp_obj = None

                if zero_deltas_map.get(slug) is True and fp_obj is not None:
                    canonical_counts[slug] = {
                        "nodes": fp_obj["meta"]["node_count"],
                        "edges": fp_obj["meta"]["edge_count"],
                        "conflicts": fp_obj["meta"]["conflict_count"],
                    }
                else:
                    cp_file = work_proj_dir / _projection_filename(slug, "canonical", "force")
                    if cp_file.is_file():
                        cp = loads(cp_file.read_bytes())
                        canonical_counts[slug] = {
                            "nodes": cp["meta"]["node_count"],
                            "edges": cp["meta"]["edge_count"],
                            "conflicts": cp["meta"]["conflict_count"],
                        }

            read_conn = sqlite3.connect(str(work_db_path))
            try:
                for gid, summary_blob in read_conn.execute(
                    "SELECT graph_id, summary_json FROM audits WHERE mode = 'folded'"
                ):
                    audit_summaries[gid] = loads(summary_blob)
                for gid, payload_blob in read_conn.execute(
                    "SELECT graph_id, payload_json FROM records WHERE mode = 'folded' AND record_type = '_meta'"
                ):
                    if payload_blob:
                        meta_summaries[gid] = str((loads(payload_blob) or {}).get("summary", ""))
            finally:
                read_conn.close()

            meta_graph = build_meta_graph(
                folded_projs,
                canonical_counts=canonical_counts,
                audit_summaries=audit_summaries,
                index_data=index_data,
                archive_count=len(inv.archive_files),
                meta_summaries=meta_summaries,
            )
            overview = build_overview_supergraph(folded_projs)

            elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 3)
            built_at = datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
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
                "zero_deltas": zero_deltas_map,
                "built_at": built_at,
                "last_build_ms": elapsed_ms,
            }

            if stage_dir is not None:
                _write_staged_bytes(
                    stage_dir / "meta_graph.json",
                    dumps_bytes(meta_graph),
                    precompress=self.precompress_gzip,
                )
                _write_staged_bytes(
                    stage_dir / "overview_supergraph.slim.json",
                    dumps_bytes(overview),
                    precompress=self.precompress_gzip,
                )
                (stage_dir / "manifest.json").write_bytes(dumps_bytes(manifest, indent=True))
                # Promote all staged files atomically ONLY after complete success
                self._promote_staged_dir(stage_dir)
                shutil.rmtree(stage_dir, ignore_errors=True)
            else:
                _atomic_write_bytes(
                    self.cache_dir / "meta_graph.json",
                    dumps_bytes(meta_graph),
                    precompress_gzip=self.precompress_gzip,
                )
                _atomic_write_bytes(
                    self.cache_dir / "overview_supergraph.slim.json",
                    dumps_bytes(overview),
                    precompress_gzip=self.precompress_gzip,
                )
                _atomic_write_bytes(
                    self.cache_dir / "manifest.json", dumps_bytes(manifest, indent=True)
                )

            if self.restrict_permissions:
                self._apply_restricted_permissions()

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
        except Exception:
            if stage_dir is not None and stage_dir.exists():
                shutil.rmtree(stage_dir, ignore_errors=True)
            raise

    def _apply_restricted_permissions(self) -> None:
        """Enforce 0700 on dirs and 0600 on all compiled artifacts in private tenant caches."""
        for root, dirs, files in os.walk(self.cache_dir):
            root_path = Path(root)
            try:
                os.chmod(root_path, 0o700)
            except OSError:
                pass
            for d in dirs:
                try:
                    os.chmod(root_path / d, 0o700)
                except OSError:
                    pass
            for f in files:
                try:
                    os.chmod(root_path / f, 0o600)
                except OSError:
                    pass
