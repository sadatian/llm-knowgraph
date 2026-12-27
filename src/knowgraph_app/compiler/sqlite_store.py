"""Atomic WAL + mmap SQLite cache store and FTS5 full-text search index."""

from __future__ import annotations

import sqlite3
from pathlib import Path
from typing import Any

from knowgraph_app._json import dumps_bytes
from knowgraph_app.compiler.fold import GraphState

SCHEMA_SQL = """
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA temp_store = MEMORY;
PRAGMA mmap_size = 268435456;

CREATE TABLE IF NOT EXISTS records (
    graph_id TEXT NOT NULL,
    mode TEXT NOT NULL,
    record_id TEXT NOT NULL,
    record_type TEXT NOT NULL,
    node_type TEXT,
    edge_rel TEXT,
    edge_src TEXT,
    edge_dst TEXT,
    label TEXT,
    status TEXT,
    polarity TEXT,
    evidence_tier TEXT,
    confidence REAL,
    delta_state TEXT,
    origin_file TEXT NOT NULL,
    origin_line INTEGER NOT NULL,
    payload_json BLOB NOT NULL,
    lineage_json BLOB NOT NULL,
    PRIMARY KEY (graph_id, mode, record_id)
);

CREATE INDEX IF NOT EXISTS idx_records_graph_mode_type
    ON records (graph_id, mode, record_type);
CREATE INDEX IF NOT EXISTS idx_records_filters
    ON records (graph_id, mode, node_type, status, evidence_tier);
CREATE INDEX IF NOT EXISTS idx_records_edge_src
    ON records (graph_id, mode, edge_src) WHERE record_type = 'edge';
CREATE INDEX IF NOT EXISTS idx_records_edge_dst
    ON records (graph_id, mode, edge_dst) WHERE record_type = 'edge';

CREATE TABLE IF NOT EXISTS deltas (
    graph_id TEXT NOT NULL,
    delta_seq INTEGER NOT NULL,
    filename TEXT NOT NULL,
    meta_json BLOB NOT NULL,
    ops_json BLOB NOT NULL,
    PRIMARY KEY (graph_id, delta_seq)
);

CREATE TABLE IF NOT EXISTS audits (
    graph_id TEXT NOT NULL,
    mode TEXT NOT NULL,
    summary_json BLOB NOT NULL,
    findings_json BLOB NOT NULL,
    PRIMARY KEY (graph_id, mode)
);

CREATE TABLE IF NOT EXISTS archive_index (
    filename TEXT PRIMARY KEY,
    stem TEXT NOT NULL,
    archived_at TEXT,
    artifact_kind TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    mime_type TEXT NOT NULL,
    diff_summary_json BLOB
);

CREATE VIRTUAL TABLE IF NOT EXISTS search_fts USING fts5(
    graph_id UNINDEXED,
    record_id UNINDEXED,
    record_type UNINDEXED,
    node_type UNINDEXED,
    label,
    aliases,
    summary,
    properties_text,
    tokenize='porter unicode61'
);
"""


def _flatten_text(obj: Any) -> str:
    parts: list[str] = []

    def _walk(x: Any) -> None:
        if x is None or isinstance(x, bool):
            return
        if isinstance(x, (str, int, float)):
            parts.append(str(x))
        elif isinstance(x, dict):
            for k, v in x.items():
                parts.append(str(k))
                _walk(v)
        elif isinstance(x, list):
            for item in x:
                _walk(item)

    _walk(obj)
    return " ".join(parts)


def init_db(db_path: Path) -> sqlite3.Connection:
    """Open/initialize SQLite DB in WAL + mmap mode."""
    db_path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(str(db_path), timeout=30.0)
    conn.executescript(SCHEMA_SQL)
    return conn


def delete_slug_data(conn: sqlite3.Connection, slug: str) -> None:
    """Remove all rows for a deleted or dirty slug prior to re-insertion."""
    conn.execute("DELETE FROM records WHERE graph_id = ?", (slug,))
    conn.execute("DELETE FROM deltas WHERE graph_id = ?", (slug,))
    conn.execute("DELETE FROM audits WHERE graph_id = ?", (slug,))
    conn.execute("DELETE FROM search_fts WHERE graph_id = ?", (slug,))


def write_graph_state_rows(conn: sqlite3.Connection, state: GraphState) -> None:
    """Insert all _meta, node, edge, and conflict records for one (slug, mode) state."""
    slug = state.slug
    mode = state.mode

    rows: list[tuple[Any, ...]] = []
    fts_rows: list[tuple[Any, ...]] = []

    # _meta record
    m = state.meta
    rows.append(
        (
            slug,
            mode,
            "_meta",
            "_meta",
            None,
            None,
            None,
            None,
            str(m.data.get("title") or slug),
            "active",
            None,
            None,
            None,
            m.delta_state,
            m.origin_file,
            m.origin_line,
            dumps_bytes(m.data),
            dumps_bytes(m.lineage),
        )
    )

    # Nodes
    for nid, nrec in state.nodes.items():
        d = nrec.data
        conf = d.get("confidence")
        conf_val = float(conf) if isinstance(conf, (int, float)) else None
        rows.append(
            (
                slug,
                mode,
                nid,
                "node",
                d.get("type"),
                None,
                None,
                None,
                d.get("label") or nid,
                d.get("status"),
                None,
                d.get("evidence_tier"),
                conf_val,
                nrec.delta_state,
                nrec.origin_file,
                nrec.origin_line,
                dumps_bytes(d),
                dumps_bytes(nrec.lineage),
            )
        )
        if mode == "folded":
            aliases = d.get("aliases") if isinstance(d.get("aliases"), list) else []
            fts_rows.append(
                (
                    slug,
                    nid,
                    "node",
                    str(d.get("type") or ""),
                    str(d.get("label") or nid),
                    " ".join(str(a) for a in aliases),
                    str(d.get("summary") or ""),
                    _flatten_text(d.get("properties") or {}),
                )
            )

    # Edges
    for eid, erec in state.edges.items():
        d = erec.data
        conf = d.get("confidence")
        conf_val = float(conf) if isinstance(conf, (int, float)) else None
        edge_label = f"{d.get('src', '')} {d.get('rel', '')} {d.get('dst', '')}"
        rows.append(
            (
                slug,
                mode,
                eid,
                "edge",
                None,
                d.get("rel"),
                str(d.get("src") or ""),
                str(d.get("dst") or ""),
                edge_label,
                d.get("status"),
                d.get("polarity"),
                d.get("evidence_tier"),
                conf_val,
                erec.delta_state,
                erec.origin_file,
                erec.origin_line,
                dumps_bytes(d),
                dumps_bytes(erec.lineage),
            )
        )
        if mode == "folded":
            fts_rows.append(
                (
                    slug,
                    eid,
                    "edge",
                    str(d.get("rel") or ""),
                    edge_label,
                    "",
                    str((d.get("properties") or {}).get("evidence_excerpt") or ""),
                    _flatten_text(d.get("properties") or {}),
                )
            )

    # Conflicts
    for cid, crec in state.conflicts.items():
        d = crec.data
        rows.append(
            (
                slug,
                mode,
                cid,
                "conflict",
                d.get("kind"),
                None,
                None,
                None,
                cid,
                d.get("status"),
                None,
                None,
                None,
                crec.delta_state,
                crec.origin_file,
                crec.origin_line,
                dumps_bytes(d),
                dumps_bytes(crec.lineage),
            )
        )
        if mode == "folded":
            fts_rows.append(
                (
                    slug,
                    cid,
                    "conflict",
                    str(d.get("kind") or ""),
                    cid,
                    " ".join(str(r) for r in (d.get("refs") or [])),
                    str(d.get("note") or ""),
                    str(d.get("resolution_note") or ""),
                )
            )

    conn.executemany(
        """
        INSERT OR REPLACE INTO records (
            graph_id, mode, record_id, record_type, node_type, edge_rel,
            edge_src, edge_dst, label,
            status, polarity, evidence_tier, confidence, delta_state,
            origin_file, origin_line, payload_json, lineage_json
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        rows,
    )

    if fts_rows:
        conn.executemany(
            """
            INSERT INTO search_fts (
                graph_id, record_id, record_type, node_type,
                label, aliases, summary, properties_text
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            """,
            fts_rows,
        )


def write_deltas_rows(conn: sqlite3.Connection, state: GraphState) -> None:
    """Persist ordered delta headers and fold outcomes for a graph."""
    rows = []
    for pdelta in state.processed_deltas:
        ops_payload = [
            {
                "line": op.line,
                "op": op.op,
                "target_id": op.target_id,
                "outcome": op.outcome,
                "reason": op.reason,
                "source": op.source,
                "ts": op.ts,
                "data": op.data,
                "collision_id": op.collision_id,
                "diff_summary": op.diff_summary,
            }
            for op in pdelta.ops
        ]
        rows.append(
            (
                state.slug,
                pdelta.delta_seq,
                pdelta.filename,
                dumps_bytes(pdelta.meta),
                dumps_bytes(ops_payload),
            )
        )
    if rows:
        conn.executemany(
            """
            INSERT OR REPLACE INTO deltas (graph_id, delta_seq, filename, meta_json, ops_json)
            VALUES (?, ?, ?, ?, ?)
            """,
            rows,
        )


def write_audit_row(
    conn: sqlite3.Connection,
    *,
    graph_id: str,
    mode: str,
    summary: dict[str, Any],
    findings: list[dict[str, Any]],
) -> None:
    conn.execute(
        """
        INSERT OR REPLACE INTO audits (graph_id, mode, summary_json, findings_json)
        VALUES (?, ?, ?, ?)
        """,
        (graph_id, mode, dumps_bytes(summary), dumps_bytes(findings)),
    )


def replace_archive_index(conn: sqlite3.Connection, entries: list[dict[str, Any]]) -> None:
    conn.execute("DELETE FROM archive_index")
    if not entries:
        return
    rows = [
        (
            e["filename"],
            e["stem"],
            e.get("archived_at"),
            e["artifact_kind"],
            int(e["size_bytes"]),
            e["mime_type"],
            dumps_bytes(e["diff_summary"]) if e.get("diff_summary") is not None else None,
        )
        for e in entries
    ]
    conn.executemany(
        """
        INSERT INTO archive_index (
            filename, stem, archived_at, artifact_kind, size_bytes, mime_type, diff_summary_json
        ) VALUES (?, ?, ?, ?, ?, ?, ?)
        """,
        rows,
    )
