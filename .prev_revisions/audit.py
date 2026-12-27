"""Section 7 hygiene auditor for canonical, folded, and repository-wide checks."""

from __future__ import annotations

from collections import defaultdict
from typing import Any

from knowgraph_app.compiler.fingerprint import RepoInventory
from knowgraph_app.compiler.fold import GraphState
from knowgraph_app.compiler.loader import ParseErrorItem
from knowgraph_app.models import (
    CROSS_RECORD_ALIAS_RE,
    DEFAULT_ALLOWED_MIMES,
    DEFAULT_CHAR_CAPS,
    DEFAULT_PARTITION_LIMITS,
    DEFAULT_SYMMETRIC_EDGE_TYPES,
)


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


def audit_graph_state(
    state: GraphState,
    *,
    schema: dict[str, Any] | None,
    graph_size_bytes: int,
    delta_count: int,
    parse_errors: list[ParseErrorItem] | None = None,
    index_entry: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """Run all Section 7 hygiene checks for a single graph state."""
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

    # 1. _meta char cap & :: alias check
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

        ntype = str(d.get("type") or "")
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

        src = str(d.get("src") or "")
        dst = str(d.get("dst") or "")
        rel = str(d.get("rel") or "")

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
        if d.get("status") == "open":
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

    # 6. Delta reason char caps & uncompacted backlog
    for pdelta in state.processed_deltas:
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

    if delta_count > limits["compaction_delta_threshold"]:
        findings.append(
            _finding(
                code="delta_backlog_exceeded",
                severity="warn",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                message=(
                    f"Uncompacted delta backlog ({delta_count}) exceeds threshold "
                    f"({limits['compaction_delta_threshold']}); compaction recommended"
                ),
            )
        )

    # 7. Partition ceilings (<= 350 records, <= 150 KB)
    total_records = 1 + len(state.nodes) + len(state.edges) + len(state.conflicts)
    if total_records > limits["soft_max_records"]:
        findings.append(
            _finding(
                code="partition_record_ceiling",
                severity="warn",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                message=(
                    f"Graph {slug} has {total_records} records (ceiling: {limits['soft_max_records']}); "
                    "consider subdomain split w/ xrefs"
                ),
            )
        )
    if graph_size_bytes > limits["soft_max_bytes"]:
        findings.append(
            _finding(
                code="partition_size_ceiling",
                severity="warn",
                graph_id=slug,
                target_id="_meta",
                record_type="_meta",
                message=(
                    f"Graph {slug} file size is {graph_size_bytes:,} bytes "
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
        "size_bytes": graph_size_bytes,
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
            findings.append(
                _finding(
                    code="mime_violation",
                    severity="fail",
                    graph_id="__repo__",
                    origin_file=st.relpath,
                    message=(
                        f"MIME violation on {st.relpath}: '{st.mime_type}' not in "
                        f"{sorted(allowed_mimes)}"
                    ),
                )
            )

    for orphan_delta in inv.orphan_deltas:
        findings.append(
            _finding(
                code="malformed_delta_filename",
                severity="warn",
                graph_id="__repo__",
                origin_file=orphan_delta.relpath,
                message=f"Delta filename does not match <slug>__<ts>__<actor>.jsonl: {orphan_delta.relpath}",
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
