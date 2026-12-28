"""Section 7 hygiene auditor for canonical, folded, and repository-wide checks."""

from __future__ import annotations

from collections import defaultdict
from typing import Any

from knowgraph_app._json import dumps_bytes
from knowgraph_app.compiler.fingerprint import RepoInventory
from knowgraph_app.compiler.fold import GraphState
from knowgraph_app.compiler.loader import ParseErrorItem
from knowgraph_app.models import (
    CONFLICT_ID_RE,
    CROSS_RECORD_ALIAS_RE,
    DATE_RE,
    DEFAULT_ALLOWED_AUDIT_STATUSES,
    DEFAULT_ALLOWED_DEATH_TYPES,
    DEFAULT_ALLOWED_MIMES,
    DEFAULT_ALLOWED_STATUSES,
    DEFAULT_CHAR_CAPS,
    DEFAULT_EDGE_TYPES,
    DEFAULT_EVIDENCE_TIERS,
    DEFAULT_NODE_TYPES,
    DEFAULT_PARTITION_LIMITS,
    DEFAULT_SYMMETRIC_EDGE_TYPES,
    EDGE_ID_RE,
    ISO_UTC_RE,
    NODE_ID_RE,
    XREF_RE,
    validate_record_model,
)

DEFAULT_POLARITIES: frozenset[str] = frozenset({"asserted", "refuted"})
DEFAULT_CONFLICT_KINDS: frozenset[str] = frozenset(
    {"contradiction", "entity_ambiguity", "delta_collision"}
)
DEFAULT_CONFLICT_STATUSES: frozenset[str] = frozenset({"open", "resolved", "dismissed"})


def _walk_strings(obj: Any, prefix: str = "") -> list[tuple[str, str]]:
    out: list[tuple[str, str]] = []
    if isinstance(obj, str):
        out.append((prefix, obj))
    elif isinstance(obj, dict):
        for k, v in obj.items():
            sub = f"{prefix}.{k}" if prefix else str(k)
            out.extend(_walk_strings(v, sub))
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            out.extend(_walk_strings(v, f"{prefix}[{i}]"))
    return out


def estimate_state_jsonl_bytes(state: GraphState) -> int:
    """Compute compacted JSONL byte size of a GraphState (exact serialized lines + LF)."""
    total = len(dumps_bytes(state.meta.data)) + 1
    for nrec in state.nodes.values():
        total += len(dumps_bytes(nrec.data)) + 1
    for erec in state.edges.values():
        total += len(dumps_bytes(erec.data)) + 1
    for crec in state.conflicts.values():
        total += len(dumps_bytes(crec.data)) + 1
    return total


def _finding(
    *,
    code: str,
    severity: str,  # "fail" | "warn" | "info"
    graph_id: str,
    message: str,
    target_id: str | None = None,
    record_type: str | None = None,
    origin_file: str | None = None,
    origin_line: int | None = None,
    details: dict[str, Any] | None = None,
) -> dict[str, Any]:
    return {
        "code": code,
        "severity": severity,
        "graph_id": graph_id,
        "target_id": target_id,
        "record_type": record_type,
        "origin_file": origin_file,
        "origin_line": origin_line,
        "message": message,
        "details": details or {},
    }


def _extract_enum_set(
    schema: dict[str, Any] | None,
    keys: str | tuple[str, ...],
    default: frozenset[str] | tuple[str, ...],
) -> frozenset[str]:
    default_set = frozenset(default)
    if not schema:
        return default_set
    key_list = (keys,) if isinstance(keys, str) else keys
    enums = schema.get("enums")
    for key in key_list:
        raw = schema.get(key)
        if isinstance(raw, dict) and raw:
            return frozenset(str(k) for k in raw.keys())
        if isinstance(raw, list) and raw:
            return frozenset(str(v) for v in raw)
        if isinstance(enums, dict):
            eraw = enums.get(key)
            if isinstance(eraw, list) and eraw:
                return frozenset(str(v) for v in eraw)
    return default_set


def audit_graph_state(
    state: GraphState,
    *,
    schema: dict[str, Any] | None,
    graph_size_bytes: int,
    delta_count: int,
    parse_errors: list[ParseErrorItem] | None = None,
    index_entry: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """Run all Section 7 hygiene checks + Pydantic/enum validation for a single graph state."""
    findings: list[dict[str, Any]] = []
    slug = state.slug

    # Load schema-driven rules with v1.1.1 defaults
    caps = dict(DEFAULT_CHAR_CAPS)
    if schema and isinstance(schema.get("text_style_policy", {}).get("char_caps"), dict):
        caps.update(schema["text_style_policy"]["char_caps"])

    limits = dict(DEFAULT_PARTITION_LIMITS)
    if schema and isinstance(schema.get("partition_limits"), dict):
        limits.update(schema["partition_limits"])

    req_node_fields = (
        schema.get("required_node_fields")
        if schema and isinstance(schema.get("required_node_fields"), list)
        else [
            "record_type", "id", "type", "label", "summary", "source",
            "confidence", "evidence_tier", "valid_from", "recorded_at", "status",
        ]
    )
    req_edge_fields = (
        schema.get("required_edge_fields")
        if schema and isinstance(schema.get("required_edge_fields"), list)
        else [
            "record_type", "id", "src", "rel", "dst", "polarity", "source",
            "confidence", "evidence_tier", "valid_from", "recorded_at", "status",
        ]
    )
    req_conflict_fields = (
        schema.get("required_conflict_fields")
        if schema and isinstance(schema.get("required_conflict_fields"), list)
        else [
            "record_type", "id", "kind", "refs", "note", "source", "status", "created_at",
        ]
    )

    allowed_node_types = _extract_enum_set(schema, "node_types", DEFAULT_NODE_TYPES)
    allowed_edge_types = _extract_enum_set(schema, "edge_types", DEFAULT_EDGE_TYPES)
    allowed_statuses = _extract_enum_set(schema, ("allowed_statuses", "status"), DEFAULT_ALLOWED_STATUSES)
    allowed_evidence_tiers = _extract_enum_set(
        schema, ("evidence_tiers", "evidence_tier"), DEFAULT_EVIDENCE_TIERS
    )
    allowed_polarities = _extract_enum_set(schema, ("allowed_polarity", "polarity"), DEFAULT_POLARITIES)
    allowed_conflict_kinds = _extract_enum_set(
        schema, ("allowed_conflict_kinds", "conflict_kind"), DEFAULT_CONFLICT_KINDS
    )
    allowed_conflict_statuses = _extract_enum_set(
        schema, ("allowed_conflict_statuses", "conflict_status"), DEFAULT_CONFLICT_STATUSES
    )

    edge_dir = schema.get("edge_directionality") if schema else None
    symmetric_rels = (
        frozenset(
            rel
            for rel, spec in edge_dir.items()
            if isinstance(spec, dict) and spec.get("dir") == "symmetric"
        )
        if isinstance(edge_dir, dict)
        else DEFAULT_SYMMETRIC_EDGE_TYPES
    )

    # 0. Parse errors
    for pe in parse_errors or []:
        findings.append(
            _finding(
                code="parse_error",
                severity="fail",
                graph_id=slug,
                origin_file=pe.file,
                origin_line=pe.line_no,
                message=f"JSONL parse error at {pe.file}:{pe.line_no}: {pe.error}",
                details={"preview": pe.raw_preview},
            )
        )

    # 1. _meta validation, char cap & :: alias check
    meta_errs = validate_record_model("_meta", state.meta.data)
    if meta_errs:
        findings.append(
            _finding(
                code="schema_validation_error",
                severity="fail",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                origin_file=state.meta.origin_file,
                origin_line=state.meta.origin_line,
                message=f"_meta failed schema validation: {'; '.join(meta_errs[:3])}",
                details={"errors": meta_errs},
            )
        )

    meta_summary = str(state.meta.data.get("summary") or "")
    if len(meta_summary) > caps["meta_summary"]:
        findings.append(
            _finding(
                code="char_cap_exceeded",
                severity="warn",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                origin_file=state.meta.origin_file,
                origin_line=state.meta.origin_line,
                message=f"_meta.summary exceeds {caps['meta_summary']} chars ({len(meta_summary)})",
            )
        )
    if CROSS_RECORD_ALIAS_RE.search(meta_summary):
        findings.append(
            _finding(
                code="cross_record_alias",
                severity="fail",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                origin_file=state.meta.origin_file,
                origin_line=state.meta.origin_line,
                message="_meta.summary contains forbidden cross-record '::' alias",
            )
        )
    open_questions = state.meta.data.get("open_questions")
    if isinstance(open_questions, list):
        for i, item in enumerate(open_questions):
            if isinstance(item, str):
                if len(item) > caps["property_string"]:
                    findings.append(
                        _finding(
                            code="char_cap_exceeded",
                            severity="warn",
                            graph_id=slug,
                            target_id="_meta",
                            record_type="_meta",
                            origin_file=state.meta.origin_file,
                            origin_line=state.meta.origin_line,
                            message=(
                                f"_meta.open_questions[{i}] exceeds {caps['property_string']} chars ({len(item)})"
                            ),
                        )
                    )
                if CROSS_RECORD_ALIAS_RE.search(item):
                    findings.append(
                        _finding(
                            code="cross_record_alias",
                            severity="fail",
                            graph_id=slug,
                            target_id="_meta",
                            record_type="_meta",
                            origin_file=state.meta.origin_file,
                            origin_line=state.meta.origin_line,
                            message=f"_meta.open_questions[{i}] contains forbidden cross-record '::' alias",
                        )
                    )
    # P2-2: Duplicate base IDs & unexpected/extra record types in graphs/<slug>.jsonl
    for rt, dup_id, line_no, origin_file in state.duplicate_base_ids:
        findings.append(
            _finding(
                code="duplicate_record_id",
                severity="warn",
                graph_id=slug,
                target_id=dup_id,
                record_type=rt,
                origin_file=origin_file,
                origin_line=line_no,
                message=f"Duplicate {rt} id '{dup_id}' in {origin_file}:{line_no} (later record overwrote earlier)",
            )
        )
    for rt, line_no, origin_file in state.other_records:
        msg = (
            f"Extra _meta record at {origin_file}:{line_no} ignored"
            if rt == "_meta"
            else f"Unexpected record_type '{rt}' at {origin_file}:{line_no}"
        )
        findings.append(
            _finding(
                code="unexpected_record_type",
                severity="warn",
                graph_id=slug,
                record_type=rt,
                origin_file=origin_file,
                origin_line=line_no,
                message=msg,
            )
        )
    # P2-5: _meta internal count drift (canonical mode only)
    if state.mode == "canonical":
        meta_diffs: list[str] = []
        if isinstance(state.meta.data.get("node_count"), int) and state.meta.data["node_count"] != len(state.nodes):
            meta_diffs.append(f"node_count: meta={state.meta.data['node_count']} vs actual={len(state.nodes)}")
        if isinstance(state.meta.data.get("edge_count"), int) and state.meta.data["edge_count"] != len(state.edges):
            meta_diffs.append(f"edge_count: meta={state.meta.data['edge_count']} vs actual={len(state.edges)}")
        if isinstance(state.meta.data.get("conflict_count"), int) and state.meta.data["conflict_count"] != len(state.conflicts):
            meta_diffs.append(f"conflict_count: meta={state.meta.data['conflict_count']} vs actual={len(state.conflicts)}")
        if meta_diffs:
            findings.append(
                _finding(
                    code="meta_count_drift",
                    severity="info",
                    graph_id=slug,
                    target_id="_meta",
                    record_type="_meta",
                    origin_file=state.meta.origin_file,
                    origin_line=state.meta.origin_line,
                    message=f"_meta count drift for {slug} ({'; '.join(meta_diffs)})",
                )
            )

    # Track incident degrees & duplicate labels
    incident_counts: dict[str, int] = {nid: 0 for nid in state.nodes}
    label_buckets: dict[tuple[str, str], list[str]] = defaultdict(list)

    # 2. Node checks
    for nid, nrec in state.nodes.items():
        d = nrec.data
        missing = [f for f in req_node_fields if f not in d or d.get(f) in (None, "")]
        if missing:
            findings.append(
                _finding(
                    code="missing_required_fields",
                    severity="fail",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} missing required v1.1 fields: {', '.join(missing)}",
                    details={"missing": missing},
                )
            )
        else:
            model_errs = validate_record_model("node", d)
            if model_errs:
                findings.append(
                    _finding(
                        code="schema_validation_error",
                        severity="fail",
                        graph_id=slug,
                        target_id=nid,
                        record_type="node",
                        origin_file=nrec.origin_file,
                        origin_line=nrec.origin_line,
                        message=f"Node {nid} failed schema validation: {'; '.join(model_errs[:3])}",
                        details={"errors": model_errs},
                    )
                )

        # Enum checks
        ntype = str(d.get("type") or "")
        if ntype and ntype not in allowed_node_types:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="warn",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} has unknown type '{ntype}'",
                )
            )
        nstatus = str(d.get("status") or "")
        if nstatus and nstatus not in allowed_statuses:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="fail",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} has invalid status '{nstatus}'",
                )
            )
        ntier = str(d.get("evidence_tier") or "")
        if ntier and ntier not in allowed_evidence_tiers:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="fail",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} has invalid evidence_tier '{ntier}'",
                )
            )

        nsum = str(d.get("summary") or "")
        if len(nsum) > caps["node_summary"]:
            findings.append(
                _finding(
                    code="char_cap_exceeded",
                    severity="warn",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} summary exceeds {caps['node_summary']} chars ({len(nsum)})",
                )
            )
        if CROSS_RECORD_ALIAS_RE.search(nsum):
            findings.append(
                _finding(
                    code="cross_record_alias",
                    severity="fail",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} summary contains forbidden '::' alias",
                )
            )

        for prop_path, val in _walk_strings(d.get("properties") or {}, "properties"):
            if len(val) > caps["property_string"]:
                findings.append(
                    _finding(
                        code="char_cap_exceeded",
                        severity="warn",
                        graph_id=slug,
                        target_id=nid,
                        record_type="node",
                        origin_file=nrec.origin_file,
                        origin_line=nrec.origin_line,
                        message=(
                            f"Node {nid} {prop_path} exceeds {caps['property_string']} chars ({len(val)})"
                        ),
                    )
                )
            if CROSS_RECORD_ALIAS_RE.search(val):
                findings.append(
                    _finding(
                        code="cross_record_alias",
                        severity="fail",
                        graph_id=slug,
                        target_id=nid,
                        record_type="node",
                        origin_file=nrec.origin_file,
                        origin_line=nrec.origin_line,
                        message=f"Node {nid} {prop_path} contains forbidden '::' alias",
                    )
                )
        props = d.get("properties")
        if isinstance(props, dict):
            if isinstance(props.get("xrefs"), list):
                for i, xr in enumerate(props["xrefs"]):
                    if isinstance(xr, str) and not XREF_RE.match(xr):
                        findings.append(
                            _finding(
                                code="invalid_xref_format",
                                severity="warn",
                                graph_id=slug,
                                target_id=nid,
                                record_type="node",
                                origin_file=nrec.origin_file,
                                origin_line=nrec.origin_line,
                                message=(
                                    f"Node {nid} properties.xrefs[{i}] invalid format '{xr}' "
                                    "(expected xref:<graph_id>:<node_id>)"
                                ),
                            )
                        )
            audit_st = str(props.get("audit_status") or "")
            if audit_st and audit_st not in DEFAULT_ALLOWED_AUDIT_STATUSES:
                findings.append(
                    _finding(
                        code="invalid_enum_value",
                        severity="warn",
                        graph_id=slug,
                        target_id=nid,
                        record_type="node",
                        origin_file=nrec.origin_file,
                        origin_line=nrec.origin_line,
                        message=f"Node {nid} has invalid properties.audit_status '{audit_st}'",
                    )
                )
            death_type = str(props.get("death_type") or "")
            if death_type and death_type not in DEFAULT_ALLOWED_DEATH_TYPES:
                findings.append(
                    _finding(
                        code="invalid_enum_value",
                        severity="warn",
                        graph_id=slug,
                        target_id=nid,
                        record_type="node",
                        origin_file=nrec.origin_file,
                        origin_line=nrec.origin_line,
                        message=f"Node {nid} has invalid properties.death_type '{death_type}'",
                    )
                )
            elif audit_st == "dead" and not death_type:
                findings.append(
                    _finding(
                        code="missing_death_type",
                        severity="info",
                        graph_id=slug,
                        target_id=nid,
                        record_type="node",
                        origin_file=nrec.origin_file,
                        origin_line=nrec.origin_line,
                        message=f"Node {nid} has audit_status='dead' without properties.death_type (fundamental|circumstantial)",
                    )
                )
        if not NODE_ID_RE.match(nid):
            findings.append(
                _finding(
                    code="invalid_id_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node id '{nid}' does not match <type>:<lowercase_snake_case>",
                )
            )
        vf = d.get("valid_from")
        if isinstance(vf, str) and vf and not DATE_RE.match(vf):
            findings.append(
                _finding(
                    code="invalid_date_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} valid_from '{vf}' does not match YYYY-MM-DD",
                )
            )
        vt = d.get("valid_to")
        if isinstance(vt, str) and vt and not DATE_RE.match(vt):
            findings.append(
                _finding(
                    code="invalid_date_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} valid_to '{vt}' does not match YYYY-MM-DD",
                )
            )
        ra = d.get("recorded_at")
        if isinstance(ra, str) and ra and not ISO_UTC_RE.match(ra):
            findings.append(
                _finding(
                    code="invalid_date_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Node {nid} recorded_at '{ra}' does not match ISO-8601 UTC",
                )
            )

        nlabel = str(d.get("label") or "").strip().lower()
        if ntype and nlabel:
            label_buckets[(ntype, nlabel)].append(nid)

    # Duplicate labels within same type
    for (ntype, nlabel), nids in label_buckets.items():
        if len(nids) > 1:
            findings.append(
                _finding(
                    code="duplicate_label",
                    severity="warn",
                    graph_id=slug,
                    target_id=nids[0],
                    record_type="node",
                    origin_file=state.nodes[nids[0]].origin_file,
                    origin_line=state.nodes[nids[0]].origin_line,
                    message=f"Duplicate label '{nlabel}' within type '{ntype}': {', '.join(nids)}",
                    details={"node_ids": nids, "type": ntype, "label": nlabel},
                )
            )

    # 3. Edge checks
    same_as_pairs: list[str] = []
    for eid, erec in state.edges.items():
        d = erec.data
        missing = [f for f in req_edge_fields if f not in d or d.get(f) in (None, "")]
        if missing:
            findings.append(
                _finding(
                    code="missing_required_fields",
                    severity="fail",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} missing required v1.1 fields: {', '.join(missing)}",
                    details={"missing": missing},
                )
            )
        else:
            model_errs = validate_record_model("edge", d)
            if model_errs:
                findings.append(
                    _finding(
                        code="schema_validation_error",
                        severity="fail",
                        graph_id=slug,
                        target_id=eid,
                        record_type="edge",
                        origin_file=erec.origin_file,
                        origin_line=erec.origin_line,
                        message=f"Edge {eid} failed schema validation: {'; '.join(model_errs[:3])}",
                        details={"errors": model_errs},
                    )
                )

        src = str(d.get("src") or "")
        dst = str(d.get("dst") or "")
        rel = str(d.get("rel") or "")

        if rel and rel not in allowed_edge_types:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="warn",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} has unknown rel '{rel}'",
                )
            )
        estatus = str(d.get("status") or "")
        if estatus and estatus not in allowed_statuses:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="fail",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} has invalid status '{estatus}'",
                )
            )
        epol = str(d.get("polarity") or "")
        if epol and epol not in allowed_polarities:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="fail",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} has invalid polarity '{epol}'",
                )
            )
        etier = str(d.get("evidence_tier") or "")
        if etier and etier not in allowed_evidence_tiers:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="fail",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} has invalid evidence_tier '{etier}'",
                )
            )

        if src in incident_counts:
            incident_counts[src] += 1
        else:
            findings.append(
                _finding(
                    code="dangling_edge",
                    severity="fail",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} references missing src node '{src}'",
                )
            )

        if dst in incident_counts:
            incident_counts[dst] += 1
        else:
            findings.append(
                _finding(
                    code="dangling_edge",
                    severity="fail",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} references missing dst node '{dst}'",
                )
            )

        if rel in symmetric_rels and src > dst:
            findings.append(
                _finding(
                    code="non_canonical_symmetric_edge",
                    severity="fail",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Symmetric edge {eid} ({rel}) violates src < dst: '{src}' > '{dst}'",
                )
            )

        props = d.get("properties") if isinstance(d.get("properties"), dict) else {}
        if rel == "related_to" and not str(props.get("relation_detail") or "").strip():
            findings.append(
                _finding(
                    code="related_to_missing_detail",
                    severity="fail",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"related_to edge {eid} missing required properties.relation_detail",
                )
            )

        if rel == "same_as_candidate":
            same_as_pairs.append(eid)
            findings.append(
                _finding(
                    code="same_as_candidate",
                    severity="warn",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Unresolved same_as_candidate edge {eid}: {src} <-> {dst}",
                )
            )
        if rel == "isomorphic_to":
            p = props if isinstance(props, dict) else {}
            if not str(p.get("holds_where") or "").strip() or not str(p.get("breaks_where") or "").strip():
                findings.append(
                    _finding(
                        code="isomorphic_missing_bounds",
                        severity="info",
                        graph_id=slug,
                        target_id=eid,
                        record_type="edge",
                        origin_file=erec.origin_file,
                        origin_line=erec.origin_line,
                        message=f"isomorphic_to edge {eid} should include properties.holds_where and properties.breaks_where",
                    )
                )
        if epol == "refuted":
            p = props if isinstance(props, dict) else {}
            if not str(p.get("evidence_excerpt") or "").strip():
                findings.append(
                    _finding(
                        code="refuted_missing_evidence_excerpt",
                        severity="info",
                        graph_id=slug,
                        target_id=eid,
                        record_type="edge",
                        origin_file=erec.origin_file,
                        origin_line=erec.origin_line,
                        message=f"Refuted edge {eid} should include properties.evidence_excerpt",
                    )
                )
        if not EDGE_ID_RE.match(eid):
            findings.append(
                _finding(
                    code="invalid_id_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge id '{eid}' does not match edge:<src>__<rel>__<dst>__<YYYY-MM-DD>",
                )
            )
        vf = d.get("valid_from")
        if isinstance(vf, str) and vf and not DATE_RE.match(vf):
            findings.append(
                _finding(
                    code="invalid_date_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} valid_from '{vf}' does not match YYYY-MM-DD",
                )
            )
        vt = d.get("valid_to")
        if isinstance(vt, str) and vt and not DATE_RE.match(vt):
            findings.append(
                _finding(
                    code="invalid_date_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} valid_to '{vt}' does not match YYYY-MM-DD",
                )
            )
        ra = d.get("recorded_at")
        if isinstance(ra, str) and ra and not ISO_UTC_RE.match(ra):
            findings.append(
                _finding(
                    code="invalid_date_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=eid,
                    record_type="edge",
                    origin_file=erec.origin_file,
                    origin_line=erec.origin_line,
                    message=f"Edge {eid} recorded_at '{ra}' does not match ISO-8601 UTC",
                )
            )

        for prop_path, val in _walk_strings(props, "properties"):
            if len(val) > caps["property_string"]:
                findings.append(
                    _finding(
                        code="char_cap_exceeded",
                        severity="warn",
                        graph_id=slug,
                        target_id=eid,
                        record_type="edge",
                        origin_file=erec.origin_file,
                        origin_line=erec.origin_line,
                        message=(
                            f"Edge {eid} {prop_path} exceeds {caps['property_string']} chars ({len(val)})"
                        ),
                    )
                )
            if CROSS_RECORD_ALIAS_RE.search(val):
                findings.append(
                    _finding(
                        code="cross_record_alias",
                        severity="fail",
                        graph_id=slug,
                        target_id=eid,
                        record_type="edge",
                        origin_file=erec.origin_file,
                        origin_line=erec.origin_line,
                        message=f"Edge {eid} {prop_path} contains forbidden '::' alias",
                    )
                )

    # 4. Orphan nodes (0 incident edges)
    for nid, deg in incident_counts.items():
        if deg == 0:
            nrec = state.nodes[nid]
            findings.append(
                _finding(
                    code="orphan_node",
                    severity="warn",
                    graph_id=slug,
                    target_id=nid,
                    record_type="node",
                    origin_file=nrec.origin_file,
                    origin_line=nrec.origin_line,
                    message=f"Orphan node {nid} has 0 incident edges",
                )
            )

    # 5. Conflict checks
    open_conflicts = 0
    for cid, crec in state.conflicts.items():
        d = crec.data
        missing = [f for f in req_conflict_fields if f not in d or d.get(f) in (None, "")]
        if missing:
            findings.append(
                _finding(
                    code="missing_required_fields",
                    severity="fail",
                    graph_id=slug,
                    target_id=cid,
                    record_type="conflict",
                    origin_file=crec.origin_file,
                    origin_line=crec.origin_line,
                    message=f"Conflict {cid} missing required fields: {', '.join(missing)}",
                )
            )
        else:
            model_errs = validate_record_model("conflict", d)
            if model_errs:
                findings.append(
                    _finding(
                        code="schema_validation_error",
                        severity="fail",
                        graph_id=slug,
                        target_id=cid,
                        record_type="conflict",
                        origin_file=crec.origin_file,
                        origin_line=crec.origin_line,
                        message=f"Conflict {cid} failed schema validation: {'; '.join(model_errs[:3])}",
                        details={"errors": model_errs},
                    )
                )

        ckind = str(d.get("kind") or "")
        if ckind and ckind not in allowed_conflict_kinds:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="fail",
                    graph_id=slug,
                    target_id=cid,
                    record_type="conflict",
                    origin_file=crec.origin_file,
                    origin_line=crec.origin_line,
                    message=f"Conflict {cid} has invalid kind '{ckind}'",
                )
            )
        cstatus = str(d.get("status") or "")
        if cstatus and cstatus not in allowed_conflict_statuses:
            findings.append(
                _finding(
                    code="invalid_enum_value",
                    severity="fail",
                    graph_id=slug,
                    target_id=cid,
                    record_type="conflict",
                    origin_file=crec.origin_file,
                    origin_line=crec.origin_line,
                    message=f"Conflict {cid} has invalid status '{cstatus}'",
                )
            )

        cnote = str(d.get("note") or "")
        if len(cnote) > caps["conflict_note"]:
            findings.append(
                _finding(
                    code="char_cap_exceeded",
                    severity="warn",
                    graph_id=slug,
                    target_id=cid,
                    record_type="conflict",
                    origin_file=crec.origin_file,
                    origin_line=crec.origin_line,
                    message=f"Conflict {cid} note exceeds {caps['conflict_note']} chars ({len(cnote)})",
                )
            )
        if CROSS_RECORD_ALIAS_RE.search(cnote):
            findings.append(
                _finding(
                    code="cross_record_alias",
                    severity="fail",
                    graph_id=slug,
                    target_id=cid,
                    record_type="conflict",
                    origin_file=crec.origin_file,
                    origin_line=crec.origin_line,
                    message=f"Conflict {cid} note contains forbidden '::' alias",
                )
            )
        refs = d.get("refs")
        if isinstance(refs, list):
            for ref in refs:
                ref_s = str(ref)
                if ref_s not in state.nodes and ref_s not in state.edges:
                    findings.append(
                        _finding(
                            code="dangling_conflict_ref",
                            severity="warn",
                            graph_id=slug,
                            target_id=cid,
                            record_type="conflict",
                            origin_file=crec.origin_file,
                            origin_line=crec.origin_line,
                            message=f"Conflict {cid} references unknown node/edge '{ref_s}'",
                        )
                    )
        if cstatus == "open":
            open_conflicts += 1
            findings.append(
                _finding(
                    code="open_conflict",
                    severity="warn",
                    graph_id=slug,
                    target_id=cid,
                    record_type="conflict",
                    origin_file=crec.origin_file,
                    origin_line=crec.origin_line,
                    message=f"Open {d.get('kind', 'conflict')} {cid}: {cnote[:120]}",
                )
            )
        if not CONFLICT_ID_RE.match(cid):
            findings.append(
                _finding(
                    code="invalid_id_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=cid,
                    record_type="conflict",
                    origin_file=crec.origin_file,
                    origin_line=crec.origin_line,
                    message=f"Conflict id '{cid}' does not match conflict:<lowercase_snake_case>",
                )
            )
        ca = d.get("created_at")
        if isinstance(ca, str) and ca and not ISO_UTC_RE.match(ca):
            findings.append(
                _finding(
                    code="invalid_date_format",
                    severity="warn",
                    graph_id=slug,
                    target_id=cid,
                    record_type="conflict",
                    origin_file=crec.origin_file,
                    origin_line=crec.origin_line,
                    message=f"Conflict {cid} created_at '{ca}' does not match ISO-8601 UTC",
                )
            )

    # 6. Delta meta header, summary, reason char caps, :: alias check & uncompacted backlog
    for pdelta in state.processed_deltas:
        if pdelta.meta_missing:
            findings.append(
                _finding(
                    code="missing_delta_meta",
                    severity="warn",
                    graph_id=slug,
                    target_id="_delta_meta",
                    record_type="_delta_meta",
                    origin_file=pdelta.relpath,
                    message=f"Delta file {pdelta.filename} is missing _delta_meta header line",
                )
            )
        elif pdelta.meta_line > 1:
            findings.append(
                _finding(
                    code="delta_meta_misplaced",
                    severity="info",
                    graph_id=slug,
                    target_id="_delta_meta",
                    record_type="_delta_meta",
                    origin_file=pdelta.relpath,
                    origin_line=pdelta.meta_line,
                    message=f"_delta_meta in {pdelta.filename} appears on line {pdelta.meta_line} instead of line 1",
                )
            )
        dmeta_summary = str((pdelta.meta or {}).get("summary") or "")
        if len(dmeta_summary) > caps["node_summary"]:
            findings.append(
                _finding(
                    code="char_cap_exceeded",
                    severity="warn",
                    graph_id=slug,
                    target_id="_delta_meta",
                    record_type="_delta_meta",
                    origin_file=pdelta.relpath,
                    origin_line=1,
                    message=(
                        f"_delta_meta.summary in {pdelta.filename} exceeds "
                        f"{caps['node_summary']} chars ({len(dmeta_summary)})"
                    ),
                )
            )
        if CROSS_RECORD_ALIAS_RE.search(dmeta_summary):
            findings.append(
                _finding(
                    code="cross_record_alias",
                    severity="fail",
                    graph_id=slug,
                    target_id="_delta_meta",
                    record_type="_delta_meta",
                    origin_file=pdelta.relpath,
                    origin_line=1,
                    message=(
                        f"_delta_meta.summary in {pdelta.filename} contains forbidden '::' alias"
                    ),
                )
            )
        for op_log in pdelta.ops:
            if len(op_log.reason) > caps["delta_reason"]:
                findings.append(
                    _finding(
                        code="char_cap_exceeded",
                        severity="warn",
                        graph_id=slug,
                        target_id=op_log.target_id,
                        record_type="delta",
                        origin_file=pdelta.relpath,
                        origin_line=op_log.line,
                        message=(
                            f"Delta op reason at {pdelta.filename}:{op_log.line} exceeds "
                            f"{caps['delta_reason']} chars ({len(op_log.reason)})"
                        ),
                    )
                )
            if CROSS_RECORD_ALIAS_RE.search(op_log.reason):
                findings.append(
                    _finding(
                        code="cross_record_alias",
                        severity="fail",
                        graph_id=slug,
                        target_id=op_log.target_id,
                        record_type="delta",
                        origin_file=pdelta.relpath,
                        origin_line=op_log.line,
                        message=(
                            f"Delta op reason at {pdelta.filename}:{op_log.line} contains forbidden '::' alias"
                        ),
                    )
                )

    if delta_count > limits["compaction_delta_threshold"]:
        findings.append(
            _finding(
                code="delta_backlog_exceeded",
                severity="warn",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                origin_file=state.meta.origin_file,
                origin_line=state.meta.origin_line,
                message=(
                    f"Uncompacted delta backlog ({delta_count}) exceeds threshold "
                    f"({limits['compaction_delta_threshold']}); compaction recommended"
                ),
            )
        )

    # 7. Partition ceilings (<= 350 records, <= 150 KB)
    effective_size_bytes = (
        estimate_state_jsonl_bytes(state) if state.mode == "folded" else graph_size_bytes
    )
    total_records = 1 + len(state.nodes) + len(state.edges) + len(state.conflicts)
    if total_records > limits["soft_max_records"]:
        findings.append(
            _finding(
                code="partition_record_ceiling",
                severity="warn",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                origin_file=state.meta.origin_file,
                origin_line=state.meta.origin_line,
                message=(
                    f"Graph {slug} has {total_records} records (ceiling: {limits['soft_max_records']}); "
                    "consider subdomain split w/ xrefs"
                ),
            )
        )
    if effective_size_bytes > limits["soft_max_bytes"]:
        findings.append(
            _finding(
                code="partition_size_ceiling",
                severity="warn",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                origin_file=state.meta.origin_file,
                origin_line=state.meta.origin_line,
                message=(
                    f"Graph {slug} ({state.mode}) size is {effective_size_bytes:,} bytes "
                    f"(ceiling: {limits['soft_max_bytes']:,} bytes)"
                ),
            )
        )

    # 8. Index drift check (RULE_TRUTH)
    if index_entry is None:
        findings.append(
            _finding(
                code="index_drift",
                severity="info",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                origin_file=state.meta.origin_file,
                origin_line=state.meta.origin_line,
                message=f"Graph {slug} is absent from index.json (stale index; graphs/ + deltas/ used as truth)",
            )
        )
    else:
        diffs: list[str] = []
        if index_entry.get("node_count") != len(state.nodes):
            diffs.append(f"nodes: index={index_entry.get('node_count')} vs {state.mode}={len(state.nodes)}")
        if index_entry.get("edge_count") != len(state.edges):
            diffs.append(f"edges: index={index_entry.get('edge_count')} vs {state.mode}={len(state.edges)}")
        if index_entry.get("conflict_count") != len(state.conflicts):
            diffs.append(
                f"conflicts: index={index_entry.get('conflict_count')} vs {state.mode}={len(state.conflicts)}"
            )
        if diffs:
            findings.append(
                _finding(
                    code="index_drift",
                    severity="info",
                    graph_id=slug,
                    target_id="_meta",
                    record_type="_meta",
                    origin_file=state.meta.origin_file,
                    origin_line=state.meta.origin_line,
                    message=f"index.json drift for {slug} ({'; '.join(diffs)})",
                )
            )

    fail_count = sum(1 for f in findings if f["severity"] == "fail")
    warn_count = sum(1 for f in findings if f["severity"] == "warn")
    info_count = sum(1 for f in findings if f["severity"] == "info")
    status = "fail" if fail_count > 0 else ("warn" if warn_count > 0 else "pass")

    summary = {
        "graph_id": slug,
        "mode": state.mode,
        "status": status,
        "fail_count": fail_count,
        "warn_count": warn_count,
        "info_count": info_count,
        "total_findings": len(findings),
        "node_count": len(state.nodes),
        "edge_count": len(state.edges),
        "conflict_count": len(state.conflicts),
        "open_conflict_count": open_conflicts,
        "delta_count": delta_count,
        "same_as_candidate_count": len(same_as_pairs),
        "size_bytes": effective_size_bytes,
    }
    return summary, findings


def audit_repository(
    inv: RepoInventory,
    schema: dict[str, Any] | None,
) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """Run repository-wide Drive & MIME hygiene checks (Section 7)."""
    findings: list[dict[str, Any]] = []
    allowed_mimes = set(DEFAULT_ALLOWED_MIMES)
    if schema and isinstance(schema.get("mime_policy", {}).get("allowed"), list):
        allowed_mimes = set(schema["mime_policy"]["allowed"])

    for st in inv.all_files:
        # Skip archive files for strict active MIME policy (archive may hold legacy READMEs)
        if st.relpath.startswith("archive/"):
            continue
        if st.duplicate_count > 1:
            findings.append(
                _finding(
                    code="duplicate_filename",
                    severity="fail",
                    graph_id="__repo__",
                    origin_file=st.relpath,
                    message=f"Duplicate filename in folder: {st.relpath} ({st.duplicate_count} copies)",
                )
            )
        if st.mime_type not in allowed_mimes:
            sev = (
                "warn"
                if st.relpath.endswith(".jsonl") and st.mime_type == "application/octet-stream"
                else "fail"
            )
            findings.append(
                _finding(
                    code="mime_violation",
                    severity=sev,
                    graph_id="__repo__",
                    origin_file=st.relpath,
                    message=(
                        f"MIME violation on {st.relpath}: '{st.mime_type}' not in "
                        f"{sorted(allowed_mimes)}"
                    ),
                )
            )

    seen_malformed: set[str] = set()
    for bad_delta in [*inv.malformed_deltas, *inv.orphan_deltas]:
        if bad_delta.relpath in seen_malformed:
            continue
        seen_malformed.add(bad_delta.relpath)
        findings.append(
            _finding(
                code="malformed_delta_filename",
                severity="warn",
                graph_id="__repo__",
                origin_file=bad_delta.relpath,
                message=f"Delta filename does not match <slug>__<ts>__<actor>.jsonl: {bad_delta.relpath}",
            )
        )

    fail_count = sum(1 for f in findings if f["severity"] == "fail")
    warn_count = sum(1 for f in findings if f["severity"] == "warn")
    info_count = sum(1 for f in findings if f["severity"] == "info")
    status = "fail" if fail_count > 0 else ("warn" if warn_count > 0 else "pass")

    summary = {
        "graph_id": "__repo__",
        "mode": "repo",
        "status": status,
        "fail_count": fail_count,
        "warn_count": warn_count,
        "info_count": info_count,
        "total_findings": len(findings),
        "total_files": len(inv.all_files),
    }
    return summary, findings
