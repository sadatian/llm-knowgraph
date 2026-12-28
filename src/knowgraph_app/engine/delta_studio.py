"""Read-Only Delta Draft Studio: validate, SQLite dry-run fold, and compile v1.1.1 delta JSONL."""

from __future__ import annotations

import copy
from datetime import UTC, datetime
from typing import Any

from knowgraph_app._json import dumps_str
from knowgraph_app.compiler.fold import (
    build_canonical_state,
    build_canonical_state_from_sqlite,
    fold_graph_with_deltas,
    parsed_deltas_from_sqlite,
)
from knowgraph_app.compiler.loader import (
    ParsedDeltaFile,
    ParsedRecord,
    parse_delta_jsonl,
    parse_graph_jsonl,
)
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.models import (
    CONFLICT_ID_RE,
    CROSS_RECORD_ALIAS_RE,
    DEFAULT_ALLOWED_CONFLICT_KINDS,
    DEFAULT_ALLOWED_CONFLICT_STATUSES,
    DEFAULT_ALLOWED_DELTA_OPS,
    DEFAULT_ALLOWED_POLARITY,
    DEFAULT_ALLOWED_STATUSES,
    DEFAULT_CHAR_CAPS,
    DEFAULT_EVIDENCE_TIERS,
    DEFAULT_NODE_TYPES,
    DEFAULT_SYMMETRIC_EDGE_TYPES,
    EDGE_ID_RE,
    NODE_ID_RE,
    SLUG_RE,
    DeltaDraftRequest,
)
from knowgraph_app.storage.base import StorageBackend


def _walk_strings(obj: Any, prefix: str = "") -> list[tuple[str, str]]:
    out: list[tuple[str, str]] = []
    if isinstance(obj, str):
        out.append((prefix, obj))
    elif isinstance(obj, dict):
        for k, v in obj.items():
            out.extend(_walk_strings(v, f"{prefix}.{k}" if prefix else str(k)))
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            out.extend(_walk_strings(v, f"{prefix}[{i}]"))
    return out


def _validate_confidence(val: Any, idx: int, errors: list[dict[str, Any]]) -> None:
    if isinstance(val, bool) or not isinstance(val, (int, float)):
        errors.append(
            {"index": idx, "field": "data.confidence", "message": "confidence must be a number in [0.0, 1.0]"}
        )
        return
    fval = float(val)
    if fval < 0.0 or fval > 1.0:
        errors.append(
            {"index": idx, "field": "data.confidence", "message": f"confidence {fval} out of range [0.0, 1.0]"}
        )


def validate_and_preview_delta(
    draft: DeltaDraftRequest,
    *,
    storage: StorageBackend | None = None,
    reader: CacheReader | None = None,
    schema: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Validate a proposed delta draft against schema v1.1.1 and dry-run fold in memory.

    Strictly read-only: NEVER writes to knowledge-graphs/.
    Uses SQLite cache for dry-run fold (zero storage reads when reader has cached canonical rows).
    """
    if schema is None and reader is not None:
        sa = reader.get_schema_dict()
        schema = sa.get("raw") if isinstance(sa, dict) else None

    caps = dict(DEFAULT_CHAR_CAPS)
    if schema and isinstance(schema.get("text_style_policy", {}).get("char_caps"), dict):
        caps.update(schema["text_style_policy"]["char_caps"])

    node_types = (
        set(schema["node_types"].keys())
        if schema and isinstance(schema.get("node_types"), dict)
        else set(DEFAULT_NODE_TYPES)
    )
    edge_dir = schema.get("edge_directionality") if schema else None
    symmetric_rels = (
        {
            rel
            for rel, spec in edge_dir.items()
            if isinstance(spec, dict) and spec.get("dir") == "symmetric"
        }
        if isinstance(edge_dir, dict)
        else set(DEFAULT_SYMMETRIC_EDGE_TYPES)
    )
    allowed_edge_types = (
        set(schema["edge_types"].keys())
        if schema and isinstance(schema.get("edge_types"), dict)
        else set(edge_dir.keys()) if isinstance(edge_dir, dict) else set()
    )

    now = datetime.now(UTC)
    iso_now = now.strftime("%Y-%m-%dT%H:%M:%SZ")
    file_ts = now.strftime("%Y%m%dT%H%M%SZ")
    today_date = now.strftime("%Y-%m-%d")

    errors: list[dict[str, Any]] = []
    warnings: list[dict[str, Any]] = []

    if not draft.target_graph.strip():
        errors.append({"index": -1, "field": "target_graph", "message": "target_graph is required"})
    elif not SLUG_RE.match(draft.target_graph.strip()):
        errors.append({"index": -1, "field": "target_graph", "message": "target_graph must be a valid snake_case slug"})

    if not draft.summary.strip():
        errors.append({"index": -1, "field": "summary", "message": "_delta_meta.summary is required"})
    elif len(draft.summary) > caps["node_summary"]:
        warnings.append(
            {
                "index": -1,
                "field": "summary",
                "message": f"_delta_meta.summary exceeds {caps['node_summary']} chars ({len(draft.summary)})",
            }
        )
    if CROSS_RECORD_ALIAS_RE.search(draft.summary):
        errors.append(
            {
                "index": -1,
                "field": "summary",
                "message": "_delta_meta.summary contains forbidden cross-record '::' alias",
            }
        )

    if not draft.ops:
        errors.append({"index": -1, "field": "ops", "message": "At least one delta operation is required"})

    delta_meta = {
        "record_type": "_delta_meta",
        "schema_version": (schema or {}).get("schema_version", "1.1.1"),
        "target_graph": draft.target_graph.strip(),
        "created_at": iso_now,
        "actor": draft.actor,
        "source_chat": draft.source_chat.strip() or "knowgraph-app:delta-studio",
        "summary": draft.summary.strip(),
    }

    normalized_ops: list[dict[str, Any]] = []
    for idx, raw_op in enumerate(draft.ops):
        op_obj = copy.deepcopy(raw_op)
        op_name = str(op_obj.get("op") or "").strip()
        target_id = str(op_obj.get("target_id") or "").strip()
        reason = str(op_obj.get("reason") or "").strip()
        source = str(op_obj.get("source") or "knowgraph-app:delta-studio").strip()
        ts = str(op_obj.get("ts") or iso_now).strip()
        data = op_obj.get("data") if isinstance(op_obj.get("data"), dict) else {}

        if op_name not in DEFAULT_ALLOWED_DELTA_OPS:
            errors.append({"index": idx, "field": "op", "message": f"Invalid op '{op_name}'"})
            continue
        if not target_id and op_name != "add_edge":
            errors.append({"index": idx, "field": "target_id", "message": "target_id is required"})
        if not reason:
            errors.append({"index": idx, "field": "reason", "message": "reason is required"})
        elif len(reason) > caps["delta_reason"]:
            warnings.append(
                {
                    "index": idx,
                    "field": "reason",
                    "message": f"reason exceeds {caps['delta_reason']} chars ({len(reason)})",
                }
            )
        if CROSS_RECORD_ALIAS_RE.search(reason):
            errors.append({"index": idx, "field": "reason", "message": "reason contains forbidden '::' alias"})

        if op_name == "add_node":
            data.setdefault("record_type", "node")
            data.setdefault("id", target_id)
            data.setdefault("aliases", [])
            data.setdefault("properties", {})
            data.setdefault("source", source)
            data.setdefault("confidence", 0.9)
            data.setdefault("evidence_tier", "user_assertion")
            data.setdefault("valid_from", today_date)
            data.setdefault("valid_to", None)
            data.setdefault("recorded_at", ts)
            data.setdefault("updated_at", ts)
            data.setdefault("status", "active")

            if not NODE_ID_RE.match(str(data.get("id", ""))):
                errors.append(
                    {"index": idx, "field": "target_id", "message": "Node ID must match <type>:<snake_case>"}
                )
            ntype = str(data.get("type") or "")
            if ntype not in node_types:
                errors.append({"index": idx, "field": "data.type", "message": f"Unknown node type '{ntype}'"})
            elif target_id and not target_id.startswith(f"{ntype}:"):
                warnings.append(
                    {"index": idx, "field": "target_id", "message": f"Node ID prefix should start with '{ntype}:'"}
                )
            if not str(data.get("label") or "").strip():
                errors.append({"index": idx, "field": "data.label", "message": "Node label is required"})
            nsum = str(data.get("summary") or "").strip()
            if not nsum:
                errors.append({"index": idx, "field": "data.summary", "message": "Node summary is required"})
            elif len(nsum) > caps["node_summary"]:
                warnings.append(
                    {
                        "index": idx,
                        "field": "data.summary",
                        "message": f"Node summary exceeds {caps['node_summary']} chars ({len(nsum)})",
                    }
                )
            _validate_confidence(data.get("confidence"), idx, errors)
            if data.get("evidence_tier") not in DEFAULT_EVIDENCE_TIERS:
                errors.append({"index": idx, "field": "data.evidence_tier", "message": "Invalid evidence_tier"})
            if data.get("status") not in DEFAULT_ALLOWED_STATUSES:
                errors.append({"index": idx, "field": "data.status", "message": "Invalid status"})

        elif op_name == "update_node":
            if not data:
                errors.append(
                    {"index": idx, "field": "data", "message": "update_node requires a non-empty data payload"}
                )
            if "confidence" in data and data["confidence"] is not None:
                _validate_confidence(data["confidence"], idx, errors)

        elif op_name == "add_edge":
            data.setdefault("record_type", "edge")
            data.setdefault("polarity", "asserted")
            data.setdefault("properties", {})
            data.setdefault("source", source)
            data.setdefault("confidence", 0.85)
            data.setdefault("evidence_tier", "user_assertion")
            data.setdefault("valid_from", today_date)
            data.setdefault("valid_to", None)
            data.setdefault("recorded_at", ts)
            data.setdefault("updated_at", ts)
            data.setdefault("status", "active")
            data.setdefault("superseded_by", None)

            src = str(data.get("src") or "").strip()
            dst = str(data.get("dst") or "").strip()
            rel = str(data.get("rel") or "").strip()
            if not src or not dst:
                errors.append({"index": idx, "field": "data.src/dst", "message": "Edge src and dst are required"})
            if allowed_edge_types and rel not in allowed_edge_types:
                errors.append({"index": idx, "field": "data.rel", "message": f"Unknown edge rel '{rel}'"})
            if rel in symmetric_rels and src and dst and src > dst:
                if draft.auto_canonicalize_symmetric:
                    old_src, old_dst = src, dst
                    data["src"], data["dst"] = dst, src
                    src, dst = dst, src
                    old_prefix = f"edge:{old_src}__{rel}__{old_dst}__"
                    new_prefix = f"edge:{src}__{rel}__{dst}__"
                    if target_id.startswith(old_prefix):
                        target_id = new_prefix + target_id[len(old_prefix) :]
                    warnings.append(
                        {
                            "index": idx,
                            "field": "data.src/dst",
                            "message": f"Auto-canonicalized symmetric edge ({rel}) to src < dst: {src} <-> {dst}",
                        }
                    )
                else:
                    errors.append(
                        {
                            "index": idx,
                            "field": "data.src/dst",
                            "message": f"Symmetric edge ({rel}) violates src < dst",
                        }
                    )
            if not target_id and src and rel and dst:
                target_id = f"edge:{src}__{rel}__{dst}__{today_date}"
            data["id"] = target_id
            if target_id and not EDGE_ID_RE.match(target_id):
                warnings.append(
                    {
                        "index": idx,
                        "field": "target_id",
                        "message": "Edge ID should follow edge:<src>__<rel>__<dst>__<YYYY-MM-DD>",
                    }
                )
            _validate_confidence(data.get("confidence"), idx, errors)
            if data.get("evidence_tier") not in DEFAULT_EVIDENCE_TIERS:
                errors.append({"index": idx, "field": "data.evidence_tier", "message": "Invalid evidence_tier"})
            if data.get("status") not in DEFAULT_ALLOWED_STATUSES:
                errors.append({"index": idx, "field": "data.status", "message": "Invalid status"})
            if data.get("polarity") not in DEFAULT_ALLOWED_POLARITY:
                errors.append({"index": idx, "field": "data.polarity", "message": "Invalid polarity"})
            if rel == "related_to":
                props = data.get("properties") if isinstance(data.get("properties"), dict) else {}
                if not str(props.get("relation_detail") or "").strip():
                    errors.append(
                        {
                            "index": idx,
                            "field": "data.properties.relation_detail",
                            "message": "related_to edges require properties.relation_detail",
                        }
                    )

        elif op_name == "update_edge":
            if not data:
                errors.append(
                    {"index": idx, "field": "data", "message": "update_edge requires a non-empty data payload"}
                )
            if "confidence" in data and data["confidence"] is not None:
                _validate_confidence(data["confidence"], idx, errors)
            if "status" in data and data["status"] is not None and data["status"] not in DEFAULT_ALLOWED_STATUSES:
                errors.append({"index": idx, "field": "data.status", "message": "Invalid status"})
            if "polarity" in data and data["polarity"] is not None and data["polarity"] not in DEFAULT_ALLOWED_POLARITY:
                errors.append({"index": idx, "field": "data.polarity", "message": "Invalid polarity"})
            if (
                "evidence_tier" in data
                and data["evidence_tier"] is not None
                and data["evidence_tier"] not in DEFAULT_EVIDENCE_TIERS
            ):
                errors.append({"index": idx, "field": "data.evidence_tier", "message": "Invalid evidence_tier"})

        elif op_name == "supersede_edge":
            new_eid = str(data.get("new_edge_id") or "").strip()
            if not new_eid:
                errors.append(
                    {
                        "index": idx,
                        "field": "data.new_edge_id",
                        "message": "supersede_edge requires data.new_edge_id",
                    }
                )
            elif not EDGE_ID_RE.match(new_eid):
                warnings.append(
                    {
                        "index": idx,
                        "field": "data.new_edge_id",
                        "message": "data.new_edge_id should follow edge:<src>__<rel>__<dst>__<YYYY-MM-DD>",
                    }
                )

        elif op_name == "flag_conflict":
            data.setdefault("record_type", "conflict")
            data.setdefault("id", target_id)
            data.setdefault("status", "open")
            data.setdefault("source", source)
            data.setdefault("created_at", ts)
            data.setdefault("resolved_at", None)
            data.setdefault("resolution_note", None)
            data.setdefault("resolved_by", None)
            if target_id and not CONFLICT_ID_RE.match(target_id):
                errors.append(
                    {"index": idx, "field": "target_id", "message": "Conflict ID must match conflict:<snake_case>"}
                )
            if data.get("kind") not in DEFAULT_ALLOWED_CONFLICT_KINDS:
                errors.append({"index": idx, "field": "data.kind", "message": "Invalid conflict kind"})
            if not isinstance(data.get("refs"), list) or not data["refs"]:
                errors.append({"index": idx, "field": "data.refs", "message": "Conflict refs list is required"})
            cnote = str(data.get("note") or "").strip()
            if not cnote:
                errors.append({"index": idx, "field": "data.note", "message": "Conflict note is required"})
            elif len(cnote) > caps["conflict_note"]:
                warnings.append(
                    {
                        "index": idx,
                        "field": "data.note",
                        "message": f"Conflict note exceeds {caps['conflict_note']} chars ({len(cnote)})",
                    }
                )

        elif op_name == "resolve_conflict":
            st = str(data.get("status") or "resolved")
            if st not in DEFAULT_ALLOWED_CONFLICT_STATUSES or st == "open":
                errors.append(
                    {"index": idx, "field": "data.status", "message": "resolve_conflict status must be resolved|dismissed"}
                )
            data["status"] = st

        for ppath, val in _walk_strings(data, "data"):
            if CROSS_RECORD_ALIAS_RE.search(val):
                errors.append(
                    {"index": idx, "field": ppath, "message": f"{ppath} contains forbidden '::' alias"}
                )
            if ppath.startswith("data.properties.") and len(val) > caps["property_string"]:
                warnings.append(
                    {
                        "index": idx,
                        "field": ppath,
                        "message": f"{ppath} exceeds {caps['property_string']} chars ({len(val)})",
                    }
                )

        normalized_ops.append(
            {
                "record_type": "delta",
                "op": op_name,
                "target_id": target_id,
                "data": data,
                "reason": reason,
                "source": source,
                "ts": ts,
            }
        )

    suggested_filename = f"{draft.target_graph.strip()}__{file_ts}__{draft.actor}.jsonl"
    jsonl_lines = [dumps_str(delta_meta), *[dumps_str(op) for op in normalized_ops]]
    compiled_jsonl = "\n".join(jsonl_lines) + "\n"

    # Dry-run fold against SQLite cache (zero storage reads when cached)
    dry_run: dict[str, Any] | None = None
    if reader is not None and draft.target_graph.strip() and SLUG_RE.match(draft.target_graph.strip()):
        slug = draft.target_graph.strip()
        canon_rows = reader.get_all_canonical_records(slug)
        delta_rows = reader.get_deltas(slug)

        if canon_rows:
            canonical = build_canonical_state_from_sqlite(slug, canon_rows)
            existing_deltas = parsed_deltas_from_sqlite(slug, delta_rows)
        elif storage is not None:
            graph_rel = f"graphs/{slug}.jsonl"
            try:
                g_bytes = storage.read_bytes(graph_rel)
                parsed_graph = parse_graph_jsonl(slug, graph_rel, g_bytes)
            except Exception:
                parsed_graph = None
            canonical = build_canonical_state(parsed_graph, slug)
            existing_deltas = []
            for d in delta_rows:
                drel = f"deltas/{d['filename']}"
                try:
                    existing_deltas.append(parse_delta_jsonl(slug, drel, storage.read_bytes(drel)))
                except Exception:
                    continue
        else:
            canonical = build_canonical_state(None, slug)
            existing_deltas = []

        before_state = fold_graph_with_deltas(canonical, existing_deltas, schema=schema)

        draft_delta_file = ParsedDeltaFile(
            slug=slug,
            filename=suggested_filename,
            relpath=f"deltas/{suggested_filename}",
            size_bytes=len(compiled_jsonl.encode("utf-8")),
            meta=ParsedRecord(line_no=1, data=delta_meta),
            ops=[
                ParsedRecord(line_no=i + 2, data=op)
                for i, op in enumerate(normalized_ops)
            ],
        )
        after_state = fold_graph_with_deltas(
            canonical, [*existing_deltas, draft_delta_file], schema=schema
        )
        draft_log = after_state.processed_deltas[-1] if after_state.processed_deltas else None
        added_ids: list[str] = []
        updated_ids: list[str] = []
        for nid, rec in after_state.nodes.items():
            prev = before_state.nodes.get(nid)
            if prev is None:
                added_ids.append(nid)
            elif prev.data != rec.data:
                updated_ids.append(nid)
        for eid, rec in after_state.edges.items():
            prev = before_state.edges.get(eid)
            if prev is None:
                added_ids.append(eid)
            elif prev.data != rec.data:
                updated_ids.append(eid)
        conflict_set: set[str] = set()
        for cid, crec in after_state.conflicts.items():
            if cid not in before_state.conflicts:
                conflict_set.add(cid)
                refs = crec.data.get("refs")
                if isinstance(refs, list):
                    for r in refs:
                        if isinstance(r, str) and r:
                            conflict_set.add(r)
        op_outcomes_list = [
            {
                "line": o.line,
                "op": o.op,
                "target_id": o.target_id,
                "outcome": o.outcome,
                "collision_id": o.collision_id,
                "diff_summary": o.diff_summary,
            }
            for o in (draft_log.ops if draft_log else [])
        ]
        for o in op_outcomes_list:
            if o["outcome"] == "collision" and o["target_id"]:
                conflict_set.add(str(o["target_id"]))
        added_ids.sort()
        updated_ids.sort()
        preview = {
            "added_ids": added_ids,
            "updated_ids": updated_ids,
            "conflict_ids": sorted(conflict_set),
        }
        dry_run = {
            "before": {
                "nodes": len(before_state.nodes),
                "edges": len(before_state.edges),
                "conflicts": len(before_state.conflicts),
            },
            "after": {
                "nodes": len(after_state.nodes),
                "edges": len(after_state.edges),
                "conflicts": len(after_state.conflicts),
            },
            "op_outcomes": op_outcomes_list,
        }
    else:
        preview = None

    return {
        "valid": len(errors) == 0,
        "suggested_filename": suggested_filename,
        "suggested_relpath": f"deltas/{suggested_filename}",
        "errors": errors,
        "warnings": warnings,
        "compiled_jsonl": compiled_jsonl,
        "dry_run": dry_run,
        "preview": preview,
    }
