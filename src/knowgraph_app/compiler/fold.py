"""Deterministic Section 6 delta fold engine (read-only in-memory materialization)."""

from __future__ import annotations

import copy
import hashlib
from dataclasses import dataclass, field
from typing import Any

from knowgraph_app._json import dumps_bytes
from knowgraph_app.compiler.loader import ParsedDeltaFile, ParsedGraphFile
from knowgraph_app.models import DEFAULT_SYMMETRIC_EDGE_TYPES

SET_UNION_ARRAY_KEYS: frozenset[str] = frozenset({"aliases", "tags", "xrefs"})


@dataclass(slots=True)
class MaterializedRecord:
    """In-memory materialized record with provenance, delta state, and lineage."""

    record_type: str  # "_meta" | "node" | "edge" | "conflict"
    record_id: str
    data: dict[str, Any]
    origin_file: str
    origin_line: int
    delta_state: str = "base"  # "base" | "added" | "updated" | "status_changed"
    lineage: list[dict[str, Any]] = field(default_factory=list)


@dataclass(slots=True)
class DeltaOpLog:
    """Fold outcome for a single delta operation."""

    line: int
    op: str
    target_id: str
    outcome: str  # "applied" | "noop_duplicate" | "collision" | "missing_target" | "invalid"
    reason: str
    source: str
    ts: str
    data: dict[str, Any]
    collision_id: str | None = None
    diff_summary: list[str] = field(default_factory=list)


@dataclass(slots=True)
class ProcessedDelta:
    """Ordered delta file with per-op fold outcomes."""

    delta_seq: int
    filename: str
    relpath: str
    meta: dict[str, Any]
    meta_missing: bool = False
    meta_line: int = 1
    ops: list[DeltaOpLog] = field(default_factory=list)


@dataclass(slots=True)
class GraphState:
    """Complete materialized graph state (either canonical base or folded live)."""

    slug: str
    mode: str  # "canonical" | "folded"
    meta: MaterializedRecord
    nodes: dict[str, MaterializedRecord] = field(default_factory=dict)
    edges: dict[str, MaterializedRecord] = field(default_factory=dict)
    conflicts: dict[str, MaterializedRecord] = field(default_factory=dict)
    processed_deltas: list[ProcessedDelta] = field(default_factory=list)
    duplicate_base_ids: list[tuple[str, str, int, str]] = field(default_factory=list)
    other_records: list[tuple[str, int, str]] = field(default_factory=list)


def _symmetric_rels_from_schema(schema: dict[str, Any] | None) -> frozenset[str]:
    if not schema:
        return DEFAULT_SYMMETRIC_EDGE_TYPES
    edge_dir = schema.get("edge_directionality")
    if not isinstance(edge_dir, dict):
        return DEFAULT_SYMMETRIC_EDGE_TYPES
    return frozenset(
        rel
        for rel, spec in edge_dir.items()
        if isinstance(spec, dict) and spec.get("dir") == "symmetric"
    )


def _canonicalize_symmetric_edge(edge: dict[str, Any], symmetric_rels: frozenset[str]) -> bool:
    """Swap src/dst when rel is symmetric and src > dst, and rewrite reversed edge.id (P1-2/S3)."""
    rel = edge.get("rel")
    src = edge.get("src")
    dst = edge.get("dst")
    if rel in symmetric_rels and isinstance(src, str) and isinstance(dst, str) and src > dst:
        edge["src"], edge["dst"] = dst, src
        cur_id = edge.get("id")
        if isinstance(cur_id, str):
            old_prefix = f"edge:{src}__{rel}__{dst}__"
            new_prefix = f"edge:{dst}__{rel}__{src}__"
            if cur_id.startswith(old_prefix):
                edge["id"] = new_prefix + cur_id[len(old_prefix) :]
        return True
    return False


def _records_equivalent(a: dict[str, Any], b: dict[str, Any]) -> bool:
    """Exact payload equality ignoring volatile timestamps."""
    ignore = {"updated_at", "recorded_at"}
    clean_a = {k: v for k, v in a.items() if k not in ignore}
    clean_b = {k: v for k, v in b.items() if k not in ignore}
    return dumps_bytes(clean_a, sort_keys=True) == dumps_bytes(clean_b, sort_keys=True)


def _make_collision_id(slug: str, target_id: str, suffix: str) -> str:
    digest = hashlib.sha256(f"{slug}:{target_id}:{suffix}".encode()).hexdigest()[:10]
    safe = "".join(c if c.isalnum() or c == "_" else "_" for c in target_id.lower())[:36]
    return f"conflict:delta_collision_{safe}_{digest}"


def _set_union_list(existing: list[Any], incoming: list[Any]) -> list[Any]:
    out = list(existing)
    seen = {dumps_bytes(item, sort_keys=True) for item in out}
    for item in incoming:
        key = dumps_bytes(item, sort_keys=True)
        if key not in seen:
            out.append(item)
            seen.add(key)
    return out


def _date_from_iso(ts: str) -> str:
    if len(ts) >= 10 and ts[4:5] == "-" and ts[7:8] == "-":
        return ts[:10]
    return ts


def _deep_merge_properties(
    target: dict[str, Any],
    patch: dict[str, Any],
    *,
    prefix: str,
    delta_filename: str,
    ts: str,
    prior_writes: dict[str, tuple[Any, str, str]],
    collisions: list[tuple[str, Any, str, Any, str]],
    diffs: list[str],
) -> None:
    """Deep-merge properties dict following Section 6 rules."""
    for key, val in patch.items():
        path = f"{prefix}.{key}" if prefix else key
        if val is None:
            if key in target:
                del target[key]
                diffs.append(f"del {path}")
            # P1-4: Clear prior write tracking after explicit null delete.
            prior_writes.pop(path, None)
            continue

        if isinstance(val, dict) and isinstance(target.get(key), dict):
            _deep_merge_properties(
                target[key],
                val,
                prefix=path,
                delta_filename=delta_filename,
                ts=ts,
                prior_writes=prior_writes,
                collisions=collisions,
                diffs=diffs,
            )
            continue

        if key in SET_UNION_ARRAY_KEYS and isinstance(val, list):
            existing_list = target.get(key) if isinstance(target.get(key), list) else []
            merged = _set_union_list(existing_list, val)
            if merged != existing_list:
                target[key] = merged
                diffs.append(f"union {path} (+{len(merged) - len(existing_list)})")
            continue

        # Scalar or non-union replacement: detect uncompacted cross-delta leaf collision
        keep_incoming = True
        prev_write = prior_writes.get(path)
        if (
            prev_write is not None
            and prev_write[1] != delta_filename
            and prev_write[0] != val
        ):
            collisions.append((path, prev_write[0], prev_write[1], val, delta_filename))
            if prev_write[2] and ts < prev_write[2]:
                keep_incoming = False

        if keep_incoming:
            old_val = target.get(key)
            target[key] = copy.deepcopy(val)
            prior_writes[path] = (copy.deepcopy(val), delta_filename, ts)
            if old_val != val:
                diffs.append(f"set {path}")


def build_canonical_state(parsed_graph: ParsedGraphFile | None, slug: str) -> GraphState:
    """Construct the un-folded canonical base GraphState from graphs/<slug>.jsonl."""
    if parsed_graph and parsed_graph.meta:
        meta_data = copy.deepcopy(parsed_graph.meta.data)
        meta_rec = MaterializedRecord(
            record_type="_meta",
            record_id="_meta",
            data=meta_data,
            origin_file=parsed_graph.relpath,
            origin_line=parsed_graph.meta.line_no,
            delta_state="base",
        )
    else:
        meta_rec = MaterializedRecord(
            record_type="_meta",
            record_id="_meta",
            data={
                "record_type": "_meta",
                "schema_version": "1.1.1",
                "graph_id": slug,
                "title": slug.replace("_", " ").title(),
                "domain": "",
                "summary": "",
                "node_count": 0,
                "edge_count": 0,
                "conflict_count": 0,
                "open_questions": [],
                "created_at": "",
                "updated_at": "",
                "source_chats": [],
                "tags": [],
            },
            origin_file=f"graphs/{slug}.jsonl",
            origin_line=0,
            delta_state="base",
        )

    state = GraphState(slug=slug, mode="canonical", meta=meta_rec)
    if not parsed_graph:
        return state

    for n in parsed_graph.nodes:
        nid = str(n.data.get("id") or f"__missing_id_line_{n.line_no}")
        if nid in state.nodes:
            state.duplicate_base_ids.append(("node", nid, n.line_no, parsed_graph.relpath))
        state.nodes[nid] = MaterializedRecord(
            record_type="node",
            record_id=nid,
            data=copy.deepcopy(n.data),
            origin_file=parsed_graph.relpath,
            origin_line=n.line_no,
            delta_state="base",
        )

    for e in parsed_graph.edges:
        eid = str(e.data.get("id") or f"__missing_id_line_{e.line_no}")
        if eid in state.edges:
            state.duplicate_base_ids.append(("edge", eid, e.line_no, parsed_graph.relpath))
        state.edges[eid] = MaterializedRecord(
            record_type="edge",
            record_id=eid,
            data=copy.deepcopy(e.data),
            origin_file=parsed_graph.relpath,
            origin_line=e.line_no,
            delta_state="base",
        )

    for c in parsed_graph.conflicts:
        cid = str(c.data.get("id") or f"__missing_id_line_{c.line_no}")
        if cid in state.conflicts:
            state.duplicate_base_ids.append(("conflict", cid, c.line_no, parsed_graph.relpath))
        state.conflicts[cid] = MaterializedRecord(
            record_type="conflict",
            record_id=cid,
            data=copy.deepcopy(c.data),
            origin_file=parsed_graph.relpath,
            origin_line=c.line_no,
            delta_state="base",
        )

    for other in parsed_graph.other_records:
        rt = str(other.data.get("record_type") or "")
        state.other_records.append((rt, other.line_no, parsed_graph.relpath))

    return state


def fold_graph_with_deltas(
    canonical: GraphState,
    deltas: list[ParsedDeltaFile],
    *,
    schema: dict[str, Any] | None = None,
    up_to_delta: int | None = None,
) -> GraphState:
    """Fold sorted delta files onto a deep copy of canonical state (Section 6 rules)."""
    symmetric_rels = _symmetric_rels_from_schema(schema)
    sorted_deltas = sorted(deltas, key=lambda d: d.sort_key)
    if up_to_delta is not None:
        sorted_deltas = sorted_deltas[: max(0, up_to_delta)]

    folded = GraphState(
        slug=canonical.slug,
        mode="folded",
        meta=copy.deepcopy(canonical.meta),
        nodes=copy.deepcopy(canonical.nodes),
        edges=copy.deepcopy(canonical.edges),
        conflicts=copy.deepcopy(canonical.conflicts),
        processed_deltas=[],
        duplicate_base_ids=list(canonical.duplicate_base_ids),
        other_records=list(canonical.other_records),
    )

    # Track per-node and per-edge leaf writes across uncompacted deltas for delta_collision detection
    node_delta_writes: dict[str, dict[str, tuple[Any, str, str]]] = {}
    edge_delta_writes: dict[str, dict[str, tuple[Any, str, str]]] = {}
    latest_ts = str(folded.meta.data.get("updated_at") or "")

    for seq, dfile in enumerate(sorted_deltas, start=1):
        meta_missing = dfile.meta is None
        meta_line = dfile.meta.line_no if dfile.meta is not None else 0
        dmeta = copy.deepcopy(dfile.meta.data) if dfile.meta else {
            "record_type": "_delta_meta",
            "schema_version": "1.2.0",
            "target_graph": canonical.slug,
            "created_at": "",
            "actor": "unknown",
            "source_chat": "",
            "summary": "",
        }
        proc_delta = ProcessedDelta(
            delta_seq=seq,
            filename=dfile.filename,
            relpath=dfile.relpath,
            meta=dmeta,
            meta_missing=meta_missing,
            meta_line=meta_line,
            ops=[],
        )

        # Merge source_chat into folded _meta.source_chats (non-destructive)
        src_chat = dmeta.get("source_chat")
        if isinstance(src_chat, str) and src_chat:
            chats = folded.meta.data.setdefault("source_chats", [])
            if isinstance(chats, list) and src_chat not in chats:
                chats.append(src_chat)

        for op_rec in dfile.ops:
            raw_op = op_rec.data
            op = str(raw_op.get("op") or "")
            target_id = str(raw_op.get("target_id") or "")
            payload = copy.deepcopy(raw_op.get("data") or {})
            reason = str(raw_op.get("reason") or "")
            source = str(raw_op.get("source") or "")
            ts = str(raw_op.get("ts") or dmeta.get("created_at") or "")
            if ts and ts > latest_ts:
                latest_ts = ts

            log = DeltaOpLog(
                line=op_rec.line_no,
                op=op,
                target_id=target_id,
                outcome="applied",
                reason=reason,
                source=source,
                ts=ts,
                data=payload,
            )

            lineage_entry = {
                "delta_seq": seq,
                "delta_file": dfile.filename,
                "line": op_rec.line_no,
                "op": op,
                "reason": reason,
                "source": source,
                "ts": ts,
            }

            if op == "add_node":
                node_obj = dict(payload)
                node_obj.setdefault("record_type", "node")
                node_obj.setdefault("id", target_id)
                nid = str(node_obj["id"])
                if nid not in folded.nodes:
                    folded.nodes[nid] = MaterializedRecord(
                        record_type="node",
                        record_id=nid,
                        data=node_obj,
                        origin_file=dfile.relpath,
                        origin_line=op_rec.line_no,
                        delta_state="added",
                        lineage=[{**lineage_entry, "outcome": "applied"}],
                    )
                    log.diff_summary.append(f"added node {nid}")
                elif _records_equivalent(folded.nodes[nid].data, node_obj):
                    log.outcome = "noop_duplicate"
                    folded.nodes[nid].lineage.append({**lineage_entry, "outcome": "noop_duplicate"})
                else:
                    cid = _make_collision_id(canonical.slug, nid, f"add_node_{seq}_{op_rec.line_no}")
                    log.outcome = "collision"
                    log.collision_id = cid
                    folded.nodes[nid].lineage.append(
                        {**lineage_entry, "outcome": "collision", "collision_id": cid}
                    )
                    folded.conflicts[cid] = MaterializedRecord(
                        record_type="conflict",
                        record_id=cid,
                        data={
                            "record_type": "conflict",
                            "id": cid,
                            "kind": "delta_collision",
                            "refs": [nid],
                            "note": (
                                f"add_node collision on {nid} in {dfile.filename}:{op_rec.line_no}; "
                                "existing node retained"
                            )[:240],
                            "source": source or dfile.filename,
                            "status": "open",
                            "created_at": ts,
                            "resolved_at": None,
                            "resolution_note": None,
                            "resolved_by": None,
                        },
                        origin_file=dfile.relpath,
                        origin_line=op_rec.line_no,
                        delta_state="added",
                        lineage=[{**lineage_entry, "outcome": "synthetic_collision"}],
                    )

            elif op == "update_node":
                existing = folded.nodes.get(target_id)
                if existing is None:
                    log.outcome = "missing_target"
                else:
                    prior_writes = node_delta_writes.setdefault(target_id, {})
                    collisions: list[tuple[str, Any, str, Any, str]] = []
                    diffs: list[str] = []
                    node_data = existing.data

                    for k, v in payload.items():
                        if k == "properties" and isinstance(v, dict):
                            props = node_data.setdefault("properties", {})
                            if not isinstance(props, dict):
                                props = {}
                                node_data["properties"] = props
                            _deep_merge_properties(
                                props,
                                v,
                                prefix="properties",
                                delta_filename=dfile.filename,
                                ts=ts,
                                prior_writes=prior_writes,
                                collisions=collisions,
                                diffs=diffs,
                            )
                        elif k in SET_UNION_ARRAY_KEYS and isinstance(v, list):
                            cur_list = node_data.get(k) if isinstance(node_data.get(k), list) else []
                            merged = _set_union_list(cur_list, v)
                            if merged != cur_list:
                                node_data[k] = merged
                                diffs.append(f"union {k} (+{len(merged) - len(cur_list)})")
                        elif v is None:
                            if k in {"valid_to", "updated_at"}:
                                node_data[k] = None
                                diffs.append(f"set {k}=null")
                            elif k in node_data and k not in {"id", "record_type", "type", "label"}:
                                del node_data[k]
                                diffs.append(f"del {k}")
                            prior_writes.pop(k, None)
                        else:
                            keep_incoming = True
                            prev_write = prior_writes.get(k)
                            if (
                                prev_write is not None
                                and prev_write[1] != dfile.filename
                                and prev_write[0] != v
                            ):
                                collisions.append((k, prev_write[0], prev_write[1], v, dfile.filename))
                                if prev_write[2] and ts < prev_write[2]:
                                    keep_incoming = False
                            if keep_incoming:
                                old_v = node_data.get(k)
                                node_data[k] = copy.deepcopy(v)
                                prior_writes[k] = (copy.deepcopy(v), dfile.filename, ts)
                                if old_v != v:
                                    diffs.append(f"set {k}")

                    if ts:
                        node_data["updated_at"] = ts
                    if existing.delta_state == "base":
                        existing.delta_state = "updated"
                    log.diff_summary = diffs

                    if collisions:
                        log.outcome = "collision"
                        for path, old_val, old_df, new_val, new_df in collisions:
                            cid = _make_collision_id(
                                canonical.slug, target_id, f"update_{path}_{seq}_{op_rec.line_no}"
                            )
                            log.collision_id = cid
                            note = (
                                f"Uncompacted update_node collision on {target_id}.{path}: "
                                f"{old_df}={old_val!r} vs {new_df}={new_val!r}; kept latest ({ts})"
                            )[:240]
                            folded.conflicts[cid] = MaterializedRecord(
                                record_type="conflict",
                                record_id=cid,
                                data={
                                    "record_type": "conflict",
                                    "id": cid,
                                    "kind": "delta_collision",
                                    "refs": [target_id],
                                    "note": note,
                                    "source": source or dfile.filename,
                                    "status": "open",
                                    "created_at": ts,
                                    "resolved_at": None,
                                    "resolution_note": None,
                                    "resolved_by": None,
                                },
                                origin_file=dfile.relpath,
                                origin_line=op_rec.line_no,
                                delta_state="added",
                                lineage=[{**lineage_entry, "outcome": "synthetic_collision"}],
                            )
                    existing.lineage.append({**lineage_entry, "outcome": log.outcome, "diffs": diffs})

            elif op == "add_edge":
                edge_obj = dict(payload)
                edge_obj.setdefault("record_type", "edge")
                edge_obj.setdefault("id", target_id)
                swapped = _canonicalize_symmetric_edge(edge_obj, symmetric_rels)
                eid = str(edge_obj["id"])
                if eid not in folded.edges:
                    folded.edges[eid] = MaterializedRecord(
                        record_type="edge",
                        record_id=eid,
                        data=edge_obj,
                        origin_file=dfile.relpath,
                        origin_line=op_rec.line_no,
                        delta_state="added",
                        lineage=[{**lineage_entry, "outcome": "applied", "canonicalized_src_dst": swapped}],
                    )
                    log.diff_summary.append(
                        f"added edge {eid}" + (" (canonicalized src<dst)" if swapped else "")
                    )
                elif _records_equivalent(folded.edges[eid].data, edge_obj):
                    log.outcome = "noop_duplicate"
                    folded.edges[eid].lineage.append({**lineage_entry, "outcome": "noop_duplicate"})
                else:
                    cid = _make_collision_id(canonical.slug, eid, f"add_edge_{seq}_{op_rec.line_no}")
                    log.outcome = "collision"
                    log.collision_id = cid
                    folded.edges[eid].lineage.append(
                        {**lineage_entry, "outcome": "collision", "collision_id": cid}
                    )
                    folded.conflicts[cid] = MaterializedRecord(
                        record_type="conflict",
                        record_id=cid,
                        data={
                            "record_type": "conflict",
                            "id": cid,
                            "kind": "delta_collision",
                            "refs": [eid],
                            "note": (
                                f"add_edge collision on {eid} in {dfile.filename}:{op_rec.line_no}; "
                                "existing edge retained"
                            )[:240],
                            "source": source or dfile.filename,
                            "status": "open",
                            "created_at": ts,
                            "resolved_at": None,
                            "resolution_note": None,
                            "resolved_by": None,
                        },
                        origin_file=dfile.relpath,
                        origin_line=op_rec.line_no,
                        delta_state="added",
                        lineage=[{**lineage_entry, "outcome": "synthetic_collision"}],
                    )

            elif op == "update_edge":
                existing = folded.edges.get(target_id)
                if existing is None:
                    log.outcome = "missing_target"
                else:
                    prior_writes = edge_delta_writes.setdefault(target_id, {})
                    collisions = []
                    diffs = []
                    edge_data = existing.data

                    for k, v in payload.items():
                        if k == "properties" and isinstance(v, dict):
                            props = edge_data.setdefault("properties", {})
                            if not isinstance(props, dict):
                                props = {}
                                edge_data["properties"] = props
                            _deep_merge_properties(
                                props,
                                v,
                                prefix="properties",
                                delta_filename=dfile.filename,
                                ts=ts,
                                prior_writes=prior_writes,
                                collisions=collisions,
                                diffs=diffs,
                            )
                        elif v is None:
                            if k in {"valid_to", "updated_at", "superseded_by"}:
                                edge_data[k] = None
                                diffs.append(f"set {k}=null")
                            elif k in edge_data and k not in {"id", "record_type", "src", "rel", "dst"}:
                                del edge_data[k]
                                diffs.append(f"del {k}")
                            prior_writes.pop(k, None)
                        else:
                            keep_incoming = True
                            prev_write = prior_writes.get(k)
                            if (
                                prev_write is not None
                                and prev_write[1] != dfile.filename
                                and prev_write[0] != v
                            ):
                                collisions.append((k, prev_write[0], prev_write[1], v, dfile.filename))
                                if prev_write[2] and ts < prev_write[2]:
                                    keep_incoming = False
                            if keep_incoming:
                                old_v = edge_data.get(k)
                                edge_data[k] = copy.deepcopy(v)
                                prior_writes[k] = (copy.deepcopy(v), dfile.filename, ts)
                                if old_v != v:
                                    diffs.append(f"set {k}")

                    if ts:
                        edge_data["updated_at"] = ts
                    if existing.delta_state == "base":
                        existing.delta_state = "updated"
                    log.diff_summary = diffs

                    if collisions:
                        log.outcome = "collision"
                        for path, old_val, old_df, new_val, new_df in collisions:
                            cid = _make_collision_id(
                                canonical.slug, target_id, f"update_edge_{path}_{seq}_{op_rec.line_no}"
                            )
                            log.collision_id = cid
                            note = (
                                f"Uncompacted update_edge collision on {target_id}.{path}: "
                                f"{old_df}={old_val!r} vs {new_df}={new_val!r}; kept latest ({ts})"
                            )[:240]
                            folded.conflicts[cid] = MaterializedRecord(
                                record_type="conflict",
                                record_id=cid,
                                data={
                                    "record_type": "conflict",
                                    "id": cid,
                                    "kind": "delta_collision",
                                    "refs": [target_id],
                                    "note": note,
                                    "source": source or dfile.filename,
                                    "status": "open",
                                    "created_at": ts,
                                    "resolved_at": None,
                                    "resolution_note": None,
                                    "resolved_by": None,
                                },
                                origin_file=dfile.relpath,
                                origin_line=op_rec.line_no,
                                delta_state="added",
                                lineage=[{**lineage_entry, "outcome": "synthetic_collision"}],
                            )

                    existing.lineage.append({**lineage_entry, "outcome": log.outcome, "diffs": diffs})

            elif op == "supersede_edge":
                existing = folded.edges.get(target_id)
                if existing is None:
                    log.outcome = "missing_target"
                else:
                    existing.data["status"] = "superseded"
                    existing.data["valid_to"] = payload.get("valid_to") or _date_from_iso(ts)
                    existing.data["superseded_by"] = payload.get("new_edge_id") or payload.get("superseded_by")
                    if ts:
                        existing.data["updated_at"] = ts
                    existing.delta_state = "status_changed"
                    log.diff_summary.append(
                        f"status=superseded, superseded_by={existing.data.get('superseded_by')}"
                    )
                    existing.lineage.append({**lineage_entry, "outcome": "applied"})

            elif op == "retract_edge":
                existing = folded.edges.get(target_id)
                if existing is None:
                    log.outcome = "missing_target"
                else:
                    existing.data["status"] = "retracted"
                    existing.data["valid_to"] = payload.get("valid_to") or _date_from_iso(ts)
                    if ts:
                        existing.data["updated_at"] = ts
                    props = existing.data.setdefault("properties", {})
                    if isinstance(props, dict):
                        props["retraction_reason"] = reason
                    existing.delta_state = "status_changed"
                    log.diff_summary.append("status=retracted")
                    existing.lineage.append({**lineage_entry, "outcome": "applied"})

            elif op == "flag_conflict":
                conf_obj = dict(payload)
                conf_obj.setdefault("record_type", "conflict")
                conf_obj.setdefault("id", target_id)
                conf_obj.setdefault("status", "open")
                conf_obj.setdefault("created_at", ts)
                conf_obj.setdefault("source", source)
                conf_obj.setdefault("note", reason)
                cid = str(conf_obj["id"])
                if cid not in folded.conflicts:
                    folded.conflicts[cid] = MaterializedRecord(
                        record_type="conflict",
                        record_id=cid,
                        data=conf_obj,
                        origin_file=dfile.relpath,
                        origin_line=op_rec.line_no,
                        delta_state="added",
                        lineage=[{**lineage_entry, "outcome": "applied"}],
                    )
                    log.diff_summary.append(f"flagged conflict {cid}")
                elif _records_equivalent(folded.conflicts[cid].data, conf_obj):
                    log.outcome = "noop_duplicate"
                    folded.conflicts[cid].lineage.append({**lineage_entry, "outcome": "noop_duplicate"})
                else:
                    col_id = _make_collision_id(canonical.slug, cid, f"flag_conflict_{seq}_{op_rec.line_no}")
                    log.outcome = "collision"
                    log.collision_id = col_id
                    folded.conflicts[cid].lineage.append(
                        {**lineage_entry, "outcome": "collision", "collision_id": col_id}
                    )
                    folded.conflicts[col_id] = MaterializedRecord(
                        record_type="conflict",
                        record_id=col_id,
                        data={
                            "record_type": "conflict",
                            "id": col_id,
                            "kind": "delta_collision",
                            "refs": [cid],
                            "note": (
                                f"flag_conflict collision on {cid} in {dfile.filename}:{op_rec.line_no}; "
                                "existing conflict retained"
                            )[:240],
                            "source": source or dfile.filename,
                            "status": "open",
                            "created_at": ts,
                            "resolved_at": None,
                            "resolution_note": None,
                            "resolved_by": None,
                        },
                        origin_file=dfile.relpath,
                        origin_line=op_rec.line_no,
                        delta_state="added",
                        lineage=[{**lineage_entry, "outcome": "synthetic_collision"}],
                    )

            elif op == "resolve_conflict":
                existing = folded.conflicts.get(target_id)
                if existing is None:
                    log.outcome = "missing_target"
                else:
                    new_status = str(payload.get("status") or "resolved")
                    existing.data["status"] = new_status
                    existing.data["resolved_at"] = ts
                    existing.data["resolution_note"] = reason or payload.get("resolution_note")
                    existing.data["resolved_by"] = source or payload.get("resolved_by")
                    existing.delta_state = "status_changed"
                    log.diff_summary.append(f"conflict status={new_status}")
                    existing.lineage.append({**lineage_entry, "outcome": "applied"})

            else:
                log.outcome = "invalid"

            proc_delta.ops.append(log)

        folded.processed_deltas.append(proc_delta)

    # Recompute folded _meta counters cleanly
    folded.meta.data["node_count"] = len(folded.nodes)
    folded.meta.data["edge_count"] = len(folded.edges)
    folded.meta.data["conflict_count"] = len(folded.conflicts)
    if latest_ts:
        folded.meta.data["updated_at"] = latest_ts
    if folded.processed_deltas:
        folded.meta.delta_state = "updated"

    return folded


def build_canonical_state_from_sqlite(slug: str, rows: list[dict[str, Any]]) -> GraphState:
    """Reconstruct canonical GraphState directly from store.sqlite rows (zero storage reads)."""
    meta_rec: MaterializedRecord | None = None
    nodes: dict[str, MaterializedRecord] = {}
    edges: dict[str, MaterializedRecord] = {}
    conflicts: dict[str, MaterializedRecord] = {}

    for r in rows:
        rtype = r["record_type"]
        rid = r["record_id"]
        rec = MaterializedRecord(
            record_type=rtype,
            record_id=rid,
            data=copy.deepcopy(r["record"]),
            origin_file=r["origin_file"],
            origin_line=int(r["origin_line"]),
            delta_state="base",
            lineage=copy.deepcopy(r.get("lineage") or []),
        )
        if rtype == "_meta":
            meta_rec = rec
        elif rtype == "node":
            nodes[rid] = rec
        elif rtype == "edge":
            edges[rid] = rec
        elif rtype == "conflict":
            conflicts[rid] = rec

    if meta_rec is None:
        state = build_canonical_state(None, slug)
        state.nodes = nodes
        state.edges = edges
        state.conflicts = conflicts
        return state

    return GraphState(
        slug=slug,
        mode="canonical",
        meta=meta_rec,
        nodes=nodes,
        edges=edges,
        conflicts=conflicts,
    )


def parsed_deltas_from_sqlite(slug: str, delta_rows: list[dict[str, Any]]) -> list[ParsedDeltaFile]:
    """Reconstruct ParsedDeltaFile objects from store.sqlite deltas table (zero storage reads)."""
    from knowgraph_app.compiler.loader import ParsedRecord

    out: list[ParsedDeltaFile] = []
    for d in delta_rows:
        fname = d["filename"]
        meta_data = copy.deepcopy(d.get("meta") or {})
        ops: list[ParsedRecord] = []
        for op in d.get("ops") or []:
            ops.append(
                ParsedRecord(
                    line_no=int(op.get("line") or 0),
                    data={
                        "record_type": "delta",
                        "op": op.get("op"),
                        "target_id": op.get("target_id"),
                        "data": copy.deepcopy(op.get("data") or {}),
                        "reason": op.get("reason") or "",
                        "source": op.get("source") or "",
                        "ts": op.get("ts") or "",
                    },
                )
            )
        out.append(
            ParsedDeltaFile(
                slug=slug,
                filename=fname,
                relpath=f"deltas/{fname}",
                size_bytes=0,
                meta=ParsedRecord(line_no=1, data=meta_data),
                ops=ops,
            )
        )
    return out
