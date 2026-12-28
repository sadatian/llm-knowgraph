"""Ultra-fast read-only CacheReader backed by pre-serialized bytes and mmap WAL SQLite."""

from __future__ import annotations

import hashlib
import re
import sqlite3
import threading
import time
from collections import OrderedDict
from pathlib import Path
from typing import Any

from knowgraph_app._json import dumps_bytes, loads
from knowgraph_app.compiler.projection import hydrate_skeleton_layout

_FTS_TOKEN_RE = re.compile(r"[\w]+", re.UNICODE)
_ALLOWED_LAYOUTS: frozenset[str] = frozenset({"force", "hierarchical", "concentric"})
_ALLOWED_SORT_COLS: dict[str, str] = {
    "record_id": "record_id",
    "label": "label",
    "node_type": "node_type",
    "edge_rel": "edge_rel",
    "status": "status",
    "confidence": "confidence",
    "evidence_tier": "evidence_tier",
    "delta_state": "delta_state",
    "origin_line": "origin_line",
}


def _sanitize_fts_query(raw: str) -> str:
    tokens = _FTS_TOKEN_RE.findall(raw.strip())
    if not tokens:
        return ""
    return " AND ".join(f'"{t}"*' for t in tokens[:12])


def _accepts_encoding(accept_encoding: str, encoding: str) -> bool:
    """Parse HTTP Accept-Encoding header respecting q=0 exclusions."""
    if not accept_encoding:
        return False
    target = encoding.lower()
    for part in accept_encoding.split(","):
        pieces = [p.strip().lower() for p in part.split(";") if p.strip()]
        if not pieces:
            continue
        name = pieces[0]
        if name != target:
            continue
        q = 1.0
        for param in pieces[1:]:
            if param.startswith("q="):
                try:
                    q = float(param[2:])
                except ValueError:
                    q = 0.0
        return q > 0.0
    return False


class CacheReader:
    """Thread-safe read-only reader over .knowgraph_cache/ with in-memory LRU artifact cache."""

    _MAX_MEM_ARTIFACTS: int = 128
    _MAX_MEM_BYTES: int = 16 * 1024 * 1024  # 16 MB per tenant
    _MANIFEST_STAT_TTL_S: float = 1.0

    def __init__(self, cache_dir: Path | str) -> None:
        self.cache_dir = Path(cache_dir).expanduser().resolve()
        self._local = threading.local()
        self._conns_lock = threading.Lock()
        self._all_conns: set[sqlite3.Connection] = set()
        self._mem_lock = threading.Lock()
        self._manifest_sig: tuple[int, int] | None = None
        self._manifest_checked_at: float = 0.0
        self._manifest_cache: dict[str, Any] = {}
        self._artifact_cache: OrderedDict[str, bytes] = OrderedDict()
        self._artifact_cache_bytes: int = 0

    def _conn(self) -> sqlite3.Connection:
        db_path = self.cache_dir / "store.sqlite"
        conn: sqlite3.Connection | None = getattr(self._local, "conn", None)
        bound_inode: int | None = getattr(self._local, "inode", None)
        cur_inode = db_path.stat().st_ino if db_path.exists() else None
        if conn is not None and bound_inode == cur_inode:
            return conn
        if conn is not None:
            with self._conns_lock:
                self._all_conns.discard(conn)
            try:
                conn.close()
            except Exception:
                pass
        uri = f"file:{db_path}?mode=ro"
        conn = sqlite3.connect(uri, uri=True, check_same_thread=False, timeout=15.0)
        conn.row_factory = sqlite3.Row
        conn.execute("PRAGMA mmap_size = 33554432")
        conn.execute("PRAGMA query_only = ON")
        with self._conns_lock:
            self._all_conns.add(conn)
        self._local.conn = conn
        self._local.inode = cur_inode
        return conn

    def close_thread_conn(self) -> None:
        conn: sqlite3.Connection | None = getattr(self._local, "conn", None)
        if conn is not None:
            with self._conns_lock:
                self._all_conns.discard(conn)
            try:
                conn.close()
            except Exception:
                pass
            self._local.conn = None
            self._local.inode = None

    def invalidate_memory_cache(self) -> None:
        """Clear in-memory manifest and precompressed artifact caches."""
        with self._mem_lock:
            self._manifest_sig = None
            self._manifest_checked_at = 0.0
            self._manifest_cache = {}
            self._artifact_cache.clear()
            self._artifact_cache_bytes = 0

    def close_all_conns(self) -> None:
        """Close all tracked SQLite connections across worker threads and clear RAM caches."""
        self.invalidate_memory_cache()
        with self._conns_lock:
            conns = list(self._all_conns)
            self._all_conns.clear()
        for conn in conns:
            try:
                conn.close()
            except Exception:
                pass
        self._local.conn = None
        self._local.inode = None

    def _put_cached_locked(self, key: str, data: bytes) -> None:
        size = len(data)
        if size > self._MAX_MEM_BYTES:
            return
        old = self._artifact_cache.pop(key, None)
        if old is not None:
            self._artifact_cache_bytes -= len(old)
        while self._artifact_cache and (
            len(self._artifact_cache) >= self._MAX_MEM_ARTIFACTS
            or self._artifact_cache_bytes + size > self._MAX_MEM_BYTES
        ):
            _k, evicted = self._artifact_cache.popitem(last=False)
            self._artifact_cache_bytes -= len(evicted)
        self._artifact_cache[key] = data
        self._artifact_cache_bytes += size

    def _sync_manifest_locked(self) -> dict[str, Any]:
        now = time.monotonic()
        if (
            self._manifest_sig is not None
            and (now - self._manifest_checked_at) < self._MANIFEST_STAT_TTL_S
        ):
            return self._manifest_cache
        self._manifest_checked_at = now
        mpath = self.cache_dir / "manifest.json"
        try:
            st = mpath.stat()
        except OSError:
            self._manifest_sig = None
            self._manifest_cache = {}
            self._artifact_cache.clear()
            self._artifact_cache_bytes = 0
            return {}
        sig = (st.st_mtime_ns, st.st_size)
        if sig != self._manifest_sig:
            self._manifest_cache = loads(mpath.read_bytes())
            self._artifact_cache.clear()
            self._artifact_cache_bytes = 0
            self._manifest_sig = sig
        return self._manifest_cache

    def get_manifest(self) -> dict[str, Any]:
        with self._mem_lock:
            return self._sync_manifest_locked()

    def get_etag(
        self,
        slug: str | None = None,
        *,
        suffix: str | None = None,
        tenant_salt: str | None = None,
    ) -> str:
        """Build a safe, RFC-compliant quoted ETag scoped to optional tenant_salt + suffix."""
        m = self.get_manifest()
        if slug:
            base = str((m.get("slug_hashes") or {}).get(slug) or m.get("global_hash", ""))[:24]
        else:
            base = str(m.get("global_hash", ""))[:24]
        if tenant_salt:
            opaque = hashlib.sha256(f"{tenant_salt}|{base}|{suffix or ''}".encode()).hexdigest()[:32]
            return f'"{opaque}"'
        if suffix:
            sh = hashlib.sha256(suffix.encode()).hexdigest()[:16]
            return f'"{base}:{sh}"'
        return f'"{base}"'

    def _safe_artifact_path(self, relpath: str) -> Path | None:
        norm = relpath.replace("\\", "/").lstrip("/")
        if ".." in norm.split("/"):
            return None
        target = (self.cache_dir / norm).resolve()
        try:
            target.relative_to(self.cache_dir)
        except ValueError:
            return None
        return target

    def read_raw_artifact(self, relpath: str) -> bytes | None:
        target = self._safe_artifact_path(relpath)
        if target is None:
            return None
        with self._mem_lock:
            self._sync_manifest_locked()
            cached = self._artifact_cache.get(relpath)
            if cached is not None:
                self._artifact_cache.move_to_end(relpath)
                return cached
        if not target.is_file():
            return None
        data = target.read_bytes()
        with self._mem_lock:
            self._put_cached_locked(relpath, data)
        return data

    def get_precompressed_artifact(
        self, relpath: str, accept_encoding: str = ""
    ) -> tuple[bytes | None, str | None]:
        """Return (raw_or_compressed_bytes, content_encoding) from RAM-cached pre-compiled files."""
        if _accepts_encoding(accept_encoding, "br"):
            br_bytes = self.read_raw_artifact(relpath + ".br")
            if br_bytes is not None:
                return br_bytes, "br"
        if _accepts_encoding(accept_encoding, "gzip"):
            gz_bytes = self.read_raw_artifact(relpath + ".gz")
            if gz_bytes is not None:
                return gz_bytes, "gzip"
        raw = self.read_raw_artifact(relpath)
        if raw is not None:
            return raw, None
        return None, None

    @staticmethod
    def skeleton_relpath(slug: str, mode: str = "folded", layout: str = "force") -> str:
        safe_mode = "canonical" if mode == "canonical" else "folded"
        safe_layout = layout if layout in _ALLOWED_LAYOUTS else "force"
        if safe_layout == "force":
            return f"projections/{slug}__{safe_mode}.slim.json"
        return f"projections/{slug}__{safe_mode}__{safe_layout}.slim.json"

    def _effective_mode(self, slug: str, mode: str) -> str:
        safe_mode = "canonical" if mode == "canonical" else "folded"
        if safe_mode == "canonical":
            zd = self.get_manifest().get("zero_deltas")
            if isinstance(zd, dict) and zd.get(slug) is True:
                return "folded"
            if isinstance(zd, list) and slug in zd:
                return "folded"
        return safe_mode

    def get_skeleton_bytes(
        self, slug: str, mode: str = "folded", layout: str = "force"
    ) -> bytes | None:
        eff_mode = self._effective_mode(slug, mode)
        safe_layout = layout if layout in _ALLOWED_LAYOUTS else "force"
        if safe_layout == "force":
            return self.read_raw_artifact(self.skeleton_relpath(slug, mode=eff_mode, layout="force"))

        hydrated_key = f"__hydrated__:{slug}__{eff_mode}__{safe_layout}"
        with self._mem_lock:
            self._sync_manifest_locked()
            cached = self._artifact_cache.get(hydrated_key)
            if cached is not None:
                self._artifact_cache.move_to_end(hydrated_key)
                return cached

        raw_layout = self.read_raw_artifact(
            self.skeleton_relpath(slug, mode=eff_mode, layout=safe_layout)
        )
        if raw_layout is None:
            return None
        parsed_layout = loads(raw_layout)
        if isinstance(parsed_layout, dict) and "nodes" in parsed_layout:
            return raw_layout

        base_bytes = self.read_raw_artifact(
            self.skeleton_relpath(slug, mode=eff_mode, layout="force")
        )
        if base_bytes is None:
            return None
        hydrated = hydrate_skeleton_layout(loads(base_bytes), parsed_layout, safe_layout)
        out = dumps_bytes(hydrated)
        with self._mem_lock:
            self._put_cached_locked(hydrated_key, out)
        return out

    def get_skeleton_precompressed(
        self, slug: str, mode: str = "folded", layout: str = "force", accept_encoding: str = ""
    ) -> tuple[bytes | None, str | None]:
        eff_mode = self._effective_mode(slug, mode)
        safe_layout = layout if layout in _ALLOWED_LAYOUTS else "force"
        if safe_layout == "force":
            return self.get_precompressed_artifact(
                self.skeleton_relpath(slug, mode=eff_mode, layout="force"),
                accept_encoding=accept_encoding,
            )
        raw = self.get_skeleton_bytes(slug, mode=mode, layout=safe_layout)
        if raw is None:
            return None, None
        return raw, None

    def get_meta_bytes(self) -> bytes | None:
        return self.read_raw_artifact("meta_graph.json")

    def get_overview_bytes(self) -> bytes | None:
        return self.read_raw_artifact("overview_supergraph.slim.json")

    def get_schema_bytes(self) -> bytes | None:
        return self.read_raw_artifact("schema_compiled.json")

    def get_schema_dict(self) -> dict[str, Any]:
        raw = self.get_schema_bytes()
        if not raw:
            return {}
        return loads(raw)

    def get_all_canonical_records(self, slug: str) -> list[dict[str, Any]]:
        """Read all canonical records for a slug directly from SQLite (zero storage reads)."""
        rows = self._conn().execute(
            """
            SELECT record_id, record_type, origin_file, origin_line, payload_json
            FROM records
            WHERE graph_id = ? AND mode = 'canonical'
            ORDER BY origin_line ASC, record_id ASC
            """,
            (slug,),
        ).fetchall()
        return [
            {
                "record_id": r["record_id"],
                "record_type": r["record_type"],
                "origin_file": r["origin_file"],
                "origin_line": r["origin_line"],
                "record": loads(r["payload_json"]),
            }
            for r in rows
        ]

    def get_incident_edges(
        self, slug: str, node_id: str, mode: str = "folded"
    ) -> list[dict[str, Any]]:
        """Return all incident edges (incoming and outgoing) for a node using indexed edge_src/edge_dst."""
        safe_mode = "canonical" if mode == "canonical" else "folded"
        rows = self._conn().execute(
            """
            SELECT record_id, edge_rel, edge_src, edge_dst, status, polarity, confidence, delta_state
            FROM records
            WHERE graph_id = ? AND mode = ? AND record_type = 'edge'
              AND (edge_src = ? OR edge_dst = ?)
            """,
            (slug, safe_mode, node_id, node_id),
        ).fetchall()
        out: list[dict[str, Any]] = []
        for r in rows:
            src = str(r["edge_src"] or "")
            dst = str(r["edge_dst"] or "")
            out.append(
                {
                    "id": r["record_id"],
                    "src": src,
                    "dst": dst,
                    "rel": r["edge_rel"] or "",
                    "direction": "out" if src == node_id else "in",
                    "other_id": dst if src == node_id else src,
                    "status": r["status"] or "active",
                    "polarity": r["polarity"] or "asserted",
                    "confidence": r["confidence"],
                    "delta_state": r["delta_state"] or "base",
                }
            )
        out.sort(key=lambda e: (e["direction"], e["rel"], e["other_id"]))
        return out

    def get_record(self, slug: str, record_id: str, mode: str = "folded") -> dict[str, Any] | None:
        """O(1) SQLite primary-key hydration for node/edge/conflict/_meta."""
        safe_mode = "canonical" if mode == "canonical" else "folded"
        row = self._conn().execute(
            """
            SELECT record_id, record_type, node_type, edge_rel, status, polarity,
                   evidence_tier, confidence, delta_state, origin_file, origin_line,
                   payload_json, lineage_json
            FROM records
            WHERE graph_id = ? AND mode = ? AND record_id = ?
            """,
            (slug, safe_mode, record_id),
        ).fetchone()
        if row is None:
            return None
        res: dict[str, Any] = {
            "graph_id": slug,
            "mode": safe_mode,
            "record_id": row["record_id"],
            "record_type": row["record_type"],
            "delta_state": row["delta_state"],
            "origin_file": row["origin_file"],
            "origin_line": row["origin_line"],
            "record": loads(row["payload_json"]),
            "lineage": loads(row["lineage_json"]),
        }
        if row["record_type"] == "node":
            res["incident_edges"] = self.get_incident_edges(slug, record_id, mode=safe_mode)
        return res

    def list_records(
        self,
        slug: str,
        *,
        mode: str = "folded",
        record_type: str | None = None,
        node_type: str | None = None,
        edge_rel: str | None = None,
        status: str | None = None,
        polarity: str | None = None,
        evidence_tier: str | None = None,
        delta_state: str | None = None,
        min_confidence: float | None = None,
        q: str | None = None,
        sort_by: str = "record_id",
        sort_dir: str = "asc",
        offset: int = 0,
        limit: int = 100,
        include_record: bool = True,
    ) -> dict[str, Any]:
        """Paginated, filtered records query for Virtualized Table Explorer & Conflicts tab."""
        safe_mode = "canonical" if mode == "canonical" else "folded"
        clauses = ["graph_id = ?", "mode = ?"]
        params: list[Any] = [slug, safe_mode]

        if record_type:
            clauses.append("record_type = ?")
            params.append(record_type)
        if node_type:
            clauses.append("node_type = ?")
            params.append(node_type)
        if edge_rel:
            clauses.append("edge_rel = ?")
            params.append(edge_rel)
        if status:
            clauses.append("status = ?")
            params.append(status)
        if polarity:
            clauses.append("polarity = ?")
            params.append(polarity)
        if evidence_tier:
            clauses.append("evidence_tier = ?")
            params.append(evidence_tier)
        if delta_state:
            clauses.append("delta_state = ?")
            params.append(delta_state)
        if min_confidence is not None:
            clauses.append("confidence >= ?")
            params.append(min_confidence)
        if q and q.strip():
            fts_q = _sanitize_fts_query(q)
            if fts_q and safe_mode == "folded":
                clauses.append(
                    "record_id IN (SELECT record_id FROM search_fts WHERE graph_id = ? AND search_fts MATCH ?)"
                )
                params.extend([slug, fts_q])
            else:
                like = f"%{q.strip()}%"
                clauses.append("(record_id LIKE ? OR label LIKE ?)")
                params.extend([like, like])

        where_sql = " AND ".join(clauses)
        col = _ALLOWED_SORT_COLS.get(sort_by, "record_id")
        direction = "DESC" if sort_dir.lower() == "desc" else "ASC"

        conn = self._conn()
        total = conn.execute(
            f"SELECT COUNT(*) FROM records WHERE {where_sql}", params
        ).fetchone()[0]

        safe_limit = max(1, min(limit, 500))
        safe_offset = max(0, offset)
        payload_col = ", payload_json" if include_record else ""
        rows = conn.execute(
            f"""
            SELECT record_id, record_type, node_type, edge_rel, label, status, polarity,
                   evidence_tier, confidence, delta_state, origin_file, origin_line{payload_col}
            FROM records
            WHERE {where_sql}
            ORDER BY {col} {direction}, record_id ASC
            LIMIT ? OFFSET ?
            """,
            [*params, safe_limit, safe_offset],
        ).fetchall()

        items: list[dict[str, Any]] = []
        for r in rows:
            item: dict[str, Any] = {
                "record_id": r["record_id"],
                "record_type": r["record_type"],
                "node_type": r["node_type"],
                "edge_rel": r["edge_rel"],
                "label": r["label"],
                "status": r["status"],
                "polarity": r["polarity"],
                "evidence_tier": r["evidence_tier"],
                "confidence": r["confidence"],
                "delta_state": r["delta_state"],
                "origin_file": r["origin_file"],
                "origin_line": r["origin_line"],
            }
            if include_record:
                item["record"] = loads(r["payload_json"])
            items.append(item)
        return {
            "graph_id": slug,
            "mode": safe_mode,
            "total": total,
            "offset": safe_offset,
            "limit": safe_limit,
            "items": items,
        }

    def get_deltas(self, slug: str) -> list[dict[str, Any]]:
        rows = self._conn().execute(
            """
            SELECT delta_seq, filename, meta_json, ops_json
            FROM deltas
            WHERE graph_id = ?
            ORDER BY delta_seq ASC
            """,
            (slug,),
        ).fetchall()
        return [
            {
                "delta_seq": r["delta_seq"],
                "filename": r["filename"],
                "meta": loads(r["meta_json"]),
                "ops": loads(r["ops_json"]),
            }
            for r in rows
        ]

    def get_audit(self, slug: str | None = None, mode: str = "folded") -> dict[str, Any]:
        conn = self._conn()
        safe_mode = "canonical" if mode == "canonical" else "folded"
        if slug:
            row = conn.execute(
                "SELECT summary_json, findings_json FROM audits WHERE graph_id = ? AND mode = ?",
                (slug, safe_mode),
            ).fetchone()
            if not row:
                return {"summary": None, "findings": []}
            return {
                "summary": loads(row["summary_json"]),
                "findings": loads(row["findings_json"]),
            }

        rows = conn.execute(
            """
            SELECT graph_id, mode, summary_json, findings_json
            FROM audits
            WHERE mode = ? OR graph_id = '__repo__'
            ORDER BY CASE WHEN graph_id = '__repo__' THEN 0 ELSE 1 END, graph_id ASC
            """,
            (safe_mode,),
        ).fetchall()
        summaries = []
        findings = []
        for r in rows:
            summaries.append(loads(r["summary_json"]))
            findings.extend(loads(r["findings_json"]))
        total_fail = sum(s.get("fail_count", 0) for s in summaries)
        total_warn = sum(s.get("warn_count", 0) for s in summaries)
        total_info = sum(s.get("info_count", 0) for s in summaries)
        overall_status = "fail" if total_fail > 0 else ("warn" if total_warn > 0 else "pass")
        return {
            "mode": safe_mode,
            "overall_status": overall_status,
            "fail_count": total_fail,
            "warn_count": total_warn,
            "info_count": total_info,
            "graphs": summaries,
            "findings": findings,
        }

    def search_fts(
        self,
        q: str,
        *,
        graph: str | None = None,
        record_type: str | None = None,
        node_type: str | None = None,
        status: str | None = None,
        polarity: str | None = None,
        evidence_tier: str | None = None,
        min_confidence: float | None = None,
        limit: int = 40,
    ) -> list[dict[str, Any]]:
        """Sub-millisecond FTS5 cross-graph full-text + faceted search."""
        fts_q = _sanitize_fts_query(q)
        safe_limit = max(1, min(limit, 200))
        conn = self._conn()

        if not fts_q:
            clauses = ["mode = 'folded'", "record_type != '_meta'"]
            params: list[Any] = []
            if graph:
                clauses.append("graph_id = ?")
                params.append(graph)
            if record_type:
                clauses.append("record_type = ?")
                params.append(record_type)
            if node_type:
                clauses.append("node_type = ?")
                params.append(node_type)
            if status:
                clauses.append("status = ?")
                params.append(status)
            if polarity:
                clauses.append("polarity = ?")
                params.append(polarity)
            if evidence_tier:
                clauses.append("evidence_tier = ?")
                params.append(evidence_tier)
            if min_confidence is not None:
                clauses.append("confidence >= ?")
                params.append(min_confidence)
            rows = conn.execute(
                f"""
                SELECT graph_id, record_id, record_type, node_type, edge_rel, label,
                       status, polarity, evidence_tier, confidence, delta_state
                FROM records
                WHERE {' AND '.join(clauses)}
                ORDER BY confidence DESC NULLS LAST, record_id ASC
                LIMIT ?
                """,
                [*params, safe_limit],
            ).fetchall()
            return [dict(r) for r in rows]

        clauses = ["search_fts MATCH ?", "r.mode = 'folded'"]
        params = [fts_q]
        if graph:
            clauses.append("r.graph_id = ?")
            params.append(graph)
        if record_type:
            clauses.append("r.record_type = ?")
            params.append(record_type)
        if node_type:
            clauses.append("r.node_type = ?")
            params.append(node_type)
        if status:
            clauses.append("r.status = ?")
            params.append(status)
        if polarity:
            clauses.append("r.polarity = ?")
            params.append(polarity)
        if evidence_tier:
            clauses.append("r.evidence_tier = ?")
            params.append(evidence_tier)
        if min_confidence is not None:
            clauses.append("r.confidence >= ?")
            params.append(min_confidence)

        rows = conn.execute(
            f"""
            SELECT r.graph_id, r.record_id, r.record_type, r.node_type, r.edge_rel, r.label,
                   r.status, r.polarity, r.evidence_tier, r.confidence, r.delta_state,
                   snippet(search_fts, 6, '[', ']', '...', 18) AS summary_snippet,
                   bm25(search_fts) AS rank
            FROM search_fts
            JOIN records r
              ON r.graph_id = search_fts.graph_id
             AND r.record_id = search_fts.record_id
            WHERE {' AND '.join(clauses)}
            ORDER BY rank ASC
            LIMIT ?
            """,
            [*params, safe_limit],
        ).fetchall()
        return [dict(r) for r in rows]

    def list_archive(self) -> list[dict[str, Any]]:
        rows = self._conn().execute(
            """
            SELECT filename, stem, archived_at, artifact_kind, size_bytes, mime_type, diff_summary_json
            FROM archive_index
            ORDER BY stem ASC, archived_at DESC
            """
        ).fetchall()
        return [
            {
                "filename": r["filename"],
                "stem": r["stem"],
                "archived_at": r["archived_at"],
                "artifact_kind": r["artifact_kind"],
                "size_bytes": r["size_bytes"],
                "mime_type": r["mime_type"],
                "diff_summary": loads(r["diff_summary_json"]) if r["diff_summary_json"] else None,
            }
            for r in rows
        ]
