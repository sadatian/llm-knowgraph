//! Zero-allocation structural and epistemic diagnostics (replaces legacy "Section 7 Hygiene Audit").

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write};

use crate::fingerprint::RepoInventory;
use crate::graph::{GraphPartition, INVALID_NODE_IDX};
use crate::schema::{
    default_edge_types, has_cross_record_alias, is_valid_conflict_id, is_valid_edge_id,
    is_valid_gregorian_date, is_valid_iso8601_utc, is_valid_node_id, is_valid_xref,
    parse_date_yyyymmdd, validate_record_fields, ConflictStatus, DEFAULT_ALLOWED_CONFLICT_KINDS,
    DEFAULT_ALLOWED_CONFLICT_STATUSES, DEFAULT_ALLOWED_MIMES, DEFAULT_ALLOWED_POLARITY,
    DEFAULT_ALLOWED_STATUSES, DEFAULT_CHAR_CAP_CONFLICT_NOTE, DEFAULT_CHAR_CAP_META_SUMMARY,
    DEFAULT_CHAR_CAP_NODE_SUMMARY, DEFAULT_CHAR_CAP_PROPERTY_STRING, DEFAULT_EVIDENCE_TIERS,
    DEFAULT_NODE_TYPES, DEFAULT_SOFT_MAX_BYTES, DEFAULT_SOFT_MAX_RECORDS,
};
use crate::science::EpistemicReport;

const LEGACY_AUDIT_STATUSES: &[&str] = &["alive", "dead", "uncertain"];
const LEGACY_DEATH_TYPES: &[&str] = &["fundamental", "circumstantial"];

struct CountingWriter(usize);

impl Write for CountingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn json_byte_len(val: &Map<String, Value>) -> usize {
    let mut cw = CountingWriter(0);
    let _ = serde_json::to_writer(&mut cw, val);
    cw.0
}

/// Zero-allocation recursive visitor over all string values in a JSON tree.
fn visit_strings<F: FnMut(&str)>(val: &Value, f: &mut F) {
    match val {
        Value::String(s) => f(s),
        Value::Object(map) => {
            for v in map.values() {
                visit_strings(v, f);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                visit_strings(v, f);
            }
        }
        _ => {}
    }
}

#[inline]
fn exceeds_char_cap(s: &str, cap: usize) -> Option<usize> {
    if s.len() <= cap {
        return None;
    }
    let count = s.chars().count();
    (count > cap).then_some(count)
}

#[allow(clippy::too_many_arguments)]
fn finding(
    code: &str,
    severity: &str,
    graph_id: &str,
    message: String,
    target_id: Option<&str>,
    record_type: Option<&str>,
    origin_file: Option<&str>,
    origin_line: Option<usize>,
    details: Option<Value>,
) -> Value {
    json!({
        "code": code,
        "severity": severity,
        "graph_id": graph_id,
        "target_id": target_id,
        "record_type": record_type,
        "origin_file": origin_file,
        "origin_line": origin_line,
        "message": message,
        "details": details.unwrap_or_else(|| json!({})),
    })
}

fn extract_enum_set(
    schema: Option<&Map<String, Value>>,
    keys: &[&str],
    default: &[&str],
) -> HashSet<String> {
    let default_set: HashSet<String> = default.iter().map(|s| (*s).to_string()).collect();
    let Some(s) = schema else {
        return default_set;
    };
    let enums = s.get("enums").and_then(Value::as_object);
    for &key in keys {
        if let Some(raw) = s.get(key) {
            if let Some(obj) = raw.as_object() {
                if !obj.is_empty() {
                    return obj.keys().cloned().collect();
                }
            }
            if let Some(arr) = raw.as_array() {
                if !arr.is_empty() {
                    return arr
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect();
                }
            }
        }
        if let Some(em) = enums {
            if let Some(arr) = em.get(key).and_then(Value::as_array) {
                if !arr.is_empty() {
                    return arr
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect();
                }
            }
        }
    }
    default_set
}

fn cap_from_schema(schema: Option<&Map<String, Value>>, key: &str, default: usize) -> usize {
    schema
        .and_then(|s| s.get("text_style_policy"))
        .and_then(|v| v.get("char_caps"))
        .and_then(|v| v.get(key))
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(default)
}

fn limit_from_schema(schema: Option<&Map<String, Value>>, key: &str, default: usize) -> usize {
    schema
        .and_then(|s| s.get("partition_limits"))
        .and_then(|v| v.get(key))
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(default)
}

fn missing_required(data: &Map<String, Value>, req: &[&str]) -> Vec<String> {
    req.iter()
        .filter(|&&f| match data.get(f) {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.is_empty(),
            _ => false,
        })
        .map(|&s| s.to_string())
        .collect()
}

/// Run comprehensive structural and epistemic diagnostics on a compiled `GraphPartition`.
pub fn diagnose_partition(
    part: &GraphPartition,
    epistemic: &EpistemicReport,
    schema: Option<&Map<String, Value>>,
    index_entry: Option<&Map<String, Value>>,
) -> (Value, Vec<Value>) {
    let mut findings = Vec::new();
    let gid = &part.graph_id;

    let cap_meta = cap_from_schema(schema, "meta_summary", DEFAULT_CHAR_CAP_META_SUMMARY);
    let cap_node = cap_from_schema(schema, "node_summary", DEFAULT_CHAR_CAP_NODE_SUMMARY);
    let cap_prop = cap_from_schema(schema, "property_string", DEFAULT_CHAR_CAP_PROPERTY_STRING);
    let cap_conf = cap_from_schema(schema, "conflict_note", DEFAULT_CHAR_CAP_CONFLICT_NOTE);
    let soft_max_records = limit_from_schema(schema, "soft_max_records", DEFAULT_SOFT_MAX_RECORDS);
    let soft_max_bytes = limit_from_schema(schema, "soft_max_bytes", DEFAULT_SOFT_MAX_BYTES);

    let allowed_node_types = extract_enum_set(schema, &["node_types"], DEFAULT_NODE_TYPES);
    let mut allowed_edge_types = extract_enum_set(schema, &["edge_types"], &[]);
    if allowed_edge_types.is_empty() {
        allowed_edge_types = default_edge_types();
    }
    // Always allow canonical v5 `analogous_to` and legacy `isomorphic_to`.
    allowed_edge_types.insert("analogous_to".to_string());
    allowed_edge_types.insert("isomorphic_to".to_string());

    let allowed_statuses =
        extract_enum_set(schema, &["allowed_statuses", "status"], DEFAULT_ALLOWED_STATUSES);
    let allowed_tiers = extract_enum_set(
        schema,
        &["evidence_tiers", "evidence_tier"],
        DEFAULT_EVIDENCE_TIERS,
    );
    let allowed_polarities = extract_enum_set(
        schema,
        &["allowed_polarity", "polarity"],
        DEFAULT_ALLOWED_POLARITY,
    );
    let allowed_conflict_kinds = extract_enum_set(
        schema,
        &["allowed_conflict_kinds", "conflict_kind"],
        DEFAULT_ALLOWED_CONFLICT_KINDS,
    );
    let allowed_conflict_statuses = extract_enum_set(
        schema,
        &["allowed_conflict_statuses", "conflict_status"],
        DEFAULT_ALLOWED_CONFLICT_STATUSES,
    );

    // 0. Parse errors & duplicates
    for pe in &part.parse_errors {
        findings.push(finding(
            "parse_error",
            "fail",
            gid,
            format!("JSONL parse error at {}:{}: {}", pe.file, pe.line_no, pe.error),
            None,
            None,
            Some(&pe.file),
            Some(pe.line_no),
            Some(json!({ "preview": pe.raw_preview })),
        ));
    }
    for (rt, dup_id, line_no, file) in &part.duplicate_ids {
        findings.push(finding(
            "duplicate_record_id",
            "warn",
            gid,
            format!("Duplicate {rt} ID '{dup_id}' (later entry overwrote earlier)."),
            Some(dup_id),
            Some(rt),
            Some(file),
            Some(*line_no),
            None,
        ));
    }
    for (rt, line_no, file) in &part.other_records {
        findings.push(finding(
            "unexpected_record_type",
            "warn",
            gid,
            format!("Unexpected record_type '{rt}' at line {line_no} ignored."),
            None,
            Some(rt),
            Some(file),
            Some(*line_no),
            None,
        ));
    }

    // Legacy delta merge notice (informational)
    if part.meta.legacy_deltas_merged > 0 {
        findings.push(finding(
            "legacy_deltas_merged",
            "info",
            gid,
            format!(
                "Merged {} legacy delta file(s) read-only at load time. Consider compacting into graphs/{gid}.jsonl.",
                part.meta.legacy_deltas_merged
            ),
            None,
            Some("_meta"),
            Some(&part.meta.origin_file),
            Some(part.meta.origin_line),
            Some(json!({ "files": part.legacy_delta_files })),
        ));
    }

    // 1. Metadata checks
    let meta_errs = validate_record_fields("_meta", &part.meta.raw_meta);
    if !meta_errs.is_empty() {
        findings.push(finding(
            "schema_validation_error",
            "fail",
            gid,
            format!("Partition header failed validation: {}", meta_errs.join("; ")),
            Some("_meta"),
            Some("_meta"),
            Some(&part.meta.origin_file),
            Some(part.meta.origin_line),
            Some(json!({ "errors": meta_errs })),
        ));
    }
    if let Some(len) = exceeds_char_cap(&part.meta.summary, cap_meta) {
        findings.push(finding(
            "char_cap_exceeded",
            "warn",
            gid,
            format!("Partition summary exceeds {cap_meta} chars ({len})."),
            Some("_meta"),
            Some("_meta"),
            Some(&part.meta.origin_file),
            Some(part.meta.origin_line),
            None,
        ));
    }
    if has_cross_record_alias(&part.meta.summary) {
        findings.push(finding(
            "cross_record_alias",
            "fail",
            gid,
            "Partition summary contains forbidden cross-record '::' alias.".to_string(),
            Some("_meta"),
            Some("_meta"),
            Some(&part.meta.origin_file),
            Some(part.meta.origin_line),
            None,
        ));
    }

    // Declared count drift vs actual
    let mut drift_parts = Vec::new();
    if let Some(n) = part.meta.declared_node_count {
        if n as usize != part.nodes.len() {
            drift_parts.push(format!("nodes {n}->{}", part.nodes.len()));
        }
    }
    if let Some(e) = part.meta.declared_edge_count {
        if e as usize != part.edges.len() {
            drift_parts.push(format!("edges {e}->{}", part.edges.len()));
        }
    }
    if let Some(c) = part.meta.declared_conflict_count {
        if c as usize != part.conflicts.len() {
            drift_parts.push(format!("conflicts {c}->{}", part.conflicts.len()));
        }
    }
    if !drift_parts.is_empty() {
        findings.push(finding(
            "metadata_count_drift",
            "info",
            gid,
            format!("Header counts differ from records ({}).", drift_parts.join(", ")),
            Some("_meta"),
            Some("_meta"),
            Some(&part.meta.origin_file),
            Some(part.meta.origin_line),
            None,
        ));
    }

    // 2. Node checks
    let mut incident_count = vec![0usize; part.nodes.len()];
    for ei in 0..part.edges.len() {
        let u = part.edges.src[ei];
        let v = part.edges.dst[ei];
        if u != INVALID_NODE_IDX {
            incident_count[u as usize] += 1;
        }
        if v != INVALID_NODE_IDX && v != u {
            incident_count[v as usize] += 1;
        }
    }

    let req_node = [
        "record_type", "id", "type", "label", "summary", "source", "confidence", "evidence_tier",
        "valid_from", "recorded_at", "status",
    ];
    let mut label_buckets: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();

    for ni in 0..part.nodes.len() {
        let nid = part.node_id(ni as u32);
        let ntype = part.node_type(ni as u32);
        let label = part.node_label(ni as u32);
        let origin_file = part.interner.resolve(part.nodes.origin_file[ni]);
        let origin_line = part.nodes.origin_line[ni] as usize;
        let data = part.slab.get_json_map(part.nodes.payload[ni]);

        let missing = missing_required(&data, &req_node);
        if !missing.is_empty() {
            findings.push(finding(
                "missing_required_fields",
                "fail",
                gid,
                format!("Node '{nid}' missing required field(s): {}.", missing.join(", ")),
                Some(nid),
                Some("node"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if !is_valid_node_id(nid) {
            findings.push(finding(
                "invalid_node_id",
                "warn",
                gid,
                format!("Node ID '{nid}' does not match <type>:<snake_case> format."),
                Some(nid),
                Some("node"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if !allowed_node_types.contains(ntype) {
            findings.push(finding(
                "unknown_node_type",
                "warn",
                gid,
                format!("Node '{nid}' uses unknown type '{ntype}'."),
                Some(nid),
                Some("node"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if let Some(status) = data.get("status").and_then(Value::as_str) {
            if !allowed_statuses.contains(status) {
                findings.push(finding(
                    "invalid_status",
                    "fail",
                    gid,
                    format!("Node '{nid}' has invalid status '{status}'."),
                    Some(nid),
                    Some("node"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
        }
        if let Some(tier) = data.get("evidence_tier").and_then(Value::as_str) {
            if !allowed_tiers.contains(tier) {
                findings.push(finding(
                    "invalid_evidence_tier",
                    "warn",
                    gid,
                    format!("Node '{nid}' uses unknown evidence tier '{tier}'."),
                    Some(nid),
                    Some("node"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
        }
        if let Some(vf) = data.get("valid_from").and_then(Value::as_str) {
            if !is_valid_gregorian_date(vf) {
                findings.push(finding(
                    "invalid_date",
                    "fail",
                    gid,
                    format!("Node '{nid}' has invalid calendar date valid_from='{vf}'."),
                    Some(nid),
                    Some("node"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
            if let Some(vt) = data.get("valid_to").and_then(Value::as_str) {
                if !is_valid_gregorian_date(vt) {
                    findings.push(finding(
                        "invalid_date",
                        "fail",
                        gid,
                        format!("Node '{nid}' has invalid calendar date valid_to='{vt}'."),
                        Some(nid),
                        Some("node"),
                        Some(origin_file),
                        Some(origin_line),
                        None,
                    ));
                } else if let (Some(a), Some(b)) = (parse_date_yyyymmdd(vf), parse_date_yyyymmdd(vt)) {
                    if a > b {
                        findings.push(finding(
                            "inverted_validity_window",
                            "fail",
                            gid,
                            format!("Node '{nid}' has valid_from '{vf}' after valid_to '{vt}'."),
                            Some(nid),
                            Some("node"),
                            Some(origin_file),
                            Some(origin_line),
                            None,
                        ));
                    }
                }
            }
        }
        if let Some(ra) = data.get("recorded_at").and_then(Value::as_str) {
            if !is_valid_iso8601_utc(ra) {
                findings.push(finding(
                    "invalid_timestamp",
                    "warn",
                    gid,
                    format!("Node '{nid}' has invalid ISO-8601 timestamp recorded_at='{ra}'."),
                    Some(nid),
                    Some("node"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
        }
        let summary = data.get("summary").and_then(Value::as_str).unwrap_or("");
        if let Some(len) = exceeds_char_cap(summary, cap_node) {
            findings.push(finding(
                "char_cap_exceeded",
                "warn",
                gid,
                format!("Node '{nid}' summary exceeds {cap_node} chars ({len})."),
                Some(nid),
                Some("node"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if has_cross_record_alias(summary) {
            findings.push(finding(
                "cross_record_alias",
                "fail",
                gid,
                format!("Node '{nid}' summary contains forbidden cross-record '::' alias."),
                Some(nid),
                Some("node"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if let Some(props) = data.get("properties") {
            let mut alias_hit = false;
            let mut over_cap = None;
            visit_strings(props, &mut |s| {
                if has_cross_record_alias(s) {
                    alias_hit = true;
                }
                if over_cap.is_none() {
                    over_cap = exceeds_char_cap(s, cap_prop);
                }
            });
            if alias_hit {
                findings.push(finding(
                    "cross_record_alias",
                    "fail",
                    gid,
                    format!("Node '{nid}' properties contain forbidden cross-record '::' alias."),
                    Some(nid),
                    Some("node"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
            if let Some(len) = over_cap {
                findings.push(finding(
                    "char_cap_exceeded",
                    "warn",
                    gid,
                    format!("Node '{nid}' has a property string exceeding {cap_prop} chars ({len})."),
                    Some(nid),
                    Some("node"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
            if let Some(Value::Array(xrefs)) = props.get("xrefs") {
                for xr in xrefs {
                    if let Some(s) = xr.as_str() {
                        if !is_valid_xref(s) {
                            findings.push(finding(
                                "invalid_xref",
                                "warn",
                                gid,
                                format!("Node '{nid}' has malformed cross-graph link '{s}'."),
                                Some(nid),
                                Some("node"),
                                Some(origin_file),
                                Some(origin_line),
                                None,
                            ));
                        }
                    }
                }
            }
            if let Some(ast) = props.get("audit_status").and_then(Value::as_str) {
                if !LEGACY_AUDIT_STATUSES.contains(&ast) {
                    findings.push(finding(
                        "invalid_audit_status",
                        "warn",
                        gid,
                        format!("Node '{nid}' has invalid audit_status '{ast}'."),
                        Some(nid),
                        Some("node"),
                        Some(origin_file),
                        Some(origin_line),
                        None,
                    ));
                }
            }
            if let Some(dt) = props.get("death_type").and_then(Value::as_str) {
                if !LEGACY_DEATH_TYPES.contains(&dt) {
                    findings.push(finding(
                        "invalid_death_type",
                        "warn",
                        gid,
                        format!("Node '{nid}' has invalid death_type '{dt}'."),
                        Some(nid),
                        Some("node"),
                        Some(origin_file),
                        Some(origin_line),
                        None,
                    ));
                }
            }
        }
        if incident_count[ni] == 0 {
            findings.push(finding(
                "orphan_node",
                "warn",
                gid,
                format!("Node '{nid}' has zero incident edges."),
                Some(nid),
                Some("node"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        label_buckets
            .entry((ntype.to_string(), label.to_ascii_lowercase()))
            .or_default()
            .push(nid.to_string());
    }

    for ((ntype, lbl), mut ids) in label_buckets {
        if ids.len() > 1 {
            ids.sort();
            findings.push(finding(
                "duplicate_label",
                "warn",
                gid,
                format!("Duplicate label '{lbl}' within type '{ntype}': {}.", ids.join(", ")),
                Some(&ids[0]),
                Some("node"),
                None,
                None,
                Some(json!({ "ids": ids })),
            ));
        }
    }

    // 3. Edge checks
    let req_edge = [
        "record_type", "id", "src", "rel", "dst", "polarity", "source", "confidence",
        "evidence_tier", "valid_from", "recorded_at", "status",
    ];
    for ei in 0..part.edges.len() {
        let eid = part.edge_id(ei as u32);
        let rel = part.edge_rel(ei as u32);
        let src_str = part.interner.resolve(part.edges.src_sym[ei]);
        let dst_str = part.interner.resolve(part.edges.dst_sym[ei]);
        let flags = part.edges.flags[ei];
        let origin_file = part.interner.resolve(part.edges.origin_file[ei]);
        let origin_line = part.edges.origin_line[ei] as usize;
        let data = part.slab.get_json_map(part.edges.payload[ei]);

        let missing = missing_required(&data, &req_edge);
        if !missing.is_empty() {
            findings.push(finding(
                "missing_required_fields",
                "fail",
                gid,
                format!("Edge '{eid}' missing required field(s): {}.", missing.join(", ")),
                Some(eid),
                Some("edge"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if !is_valid_edge_id(eid) {
            findings.push(finding(
                "invalid_edge_id",
                "warn",
                gid,
                format!("Edge ID '{eid}' does not match edge:<src>__<rel>__<dst>__<YYYY-MM-DD>."),
                Some(eid),
                Some("edge"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if !allowed_edge_types.contains(rel) {
            findings.push(finding(
                "unknown_edge_type",
                "warn",
                gid,
                format!("Edge '{eid}' uses unknown predicate '{rel}'."),
                Some(eid),
                Some("edge"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if let Some(pol) = data.get("polarity").and_then(Value::as_str) {
            if !allowed_polarities.contains(pol) {
                findings.push(finding(
                    "invalid_polarity",
                    "fail",
                    gid,
                    format!("Edge '{eid}' has invalid polarity '{pol}'."),
                    Some(eid),
                    Some("edge"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
        }
        if part.edges.src[ei] == INVALID_NODE_IDX || part.edges.dst[ei] == INVALID_NODE_IDX {
            findings.push(finding(
                "dangling_edge",
                "fail",
                gid,
                format!("Edge '{eid}' references missing node ({src_str} -> {dst_str})."),
                Some(eid),
                Some("edge"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if !flags.is_directed() {
            if src_str == dst_str {
                findings.push(finding(
                    "symmetric_self_loop",
                    "warn",
                    gid,
                    format!("Symmetric edge '{eid}' connects '{src_str}' to itself."),
                    Some(eid),
                    Some("edge"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            } else if src_str > dst_str {
                findings.push(finding(
                    "non_canonical_symmetric_edge",
                    "warn",
                    gid,
                    format!("Symmetric edge '{eid}' should be ordered src < dst ('{dst_str}' < '{src_str}')."),
                    Some(eid),
                    Some("edge"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
        }
        if rel == "related_to" && !part.edges.has_relation_detail[ei] {
            findings.push(finding(
                "missing_relation_detail",
                "warn",
                gid,
                format!("Generic 'related_to' edge '{eid}' requires properties.relation_detail."),
                Some(eid),
                Some("edge"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if let Some(vf) = data.get("valid_from").and_then(Value::as_str) {
            if !is_valid_gregorian_date(vf) {
                findings.push(finding(
                    "invalid_date",
                    "fail",
                    gid,
                    format!("Edge '{eid}' has invalid calendar date valid_from='{vf}'."),
                    Some(eid),
                    Some("edge"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
            if let Some(vt) = data.get("valid_to").and_then(Value::as_str) {
                if !is_valid_gregorian_date(vt) {
                    findings.push(finding(
                        "invalid_date",
                        "fail",
                        gid,
                        format!("Edge '{eid}' has invalid calendar date valid_to='{vt}'."),
                        Some(eid),
                        Some("edge"),
                        Some(origin_file),
                        Some(origin_line),
                        None,
                    ));
                } else if let (Some(a), Some(b)) = (parse_date_yyyymmdd(vf), parse_date_yyyymmdd(vt)) {
                    if a > b {
                        findings.push(finding(
                            "inverted_validity_window",
                            "fail",
                            gid,
                            format!("Edge '{eid}' has valid_from '{vf}' after valid_to '{vt}'."),
                            Some(eid),
                            Some("edge"),
                            Some(origin_file),
                            Some(origin_line),
                            None,
                        ));
                    }
                }
            }
        }
        if rel == "same_as_candidate" {
            findings.push(finding(
                "entity_resolution_candidate",
                "info",
                gid,
                format!("Candidate duplicate pair: {src_str} <-> {dst_str}."),
                Some(eid),
                Some("edge"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if let Some(props) = data.get("properties") {
            let mut alias_hit = false;
            visit_strings(props, &mut |s| {
                if has_cross_record_alias(s) {
                    alias_hit = true;
                }
            });
            if alias_hit {
                findings.push(finding(
                    "cross_record_alias",
                    "fail",
                    gid,
                    format!("Edge '{eid}' properties contain forbidden cross-record '::' alias."),
                    Some(eid),
                    Some("edge"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
        }
    }

    // 4. Conflict checks
    let req_conflict = ["record_type", "id", "kind", "refs", "note", "source", "status", "created_at"];
    for ci in 0..part.conflicts.len() {
        let cid = part.conflict_id(ci as u32);
        let origin_file = part.interner.resolve(part.conflicts.origin_file[ci]);
        let origin_line = part.conflicts.origin_line[ci] as usize;
        let data = part.slab.get_json_map(part.conflicts.payload[ci]);

        let missing = missing_required(&data, &req_conflict);
        if !missing.is_empty() {
            findings.push(finding(
                "missing_required_fields",
                "fail",
                gid,
                format!("Conflict '{cid}' missing required field(s): {}.", missing.join(", ")),
                Some(cid),
                Some("conflict"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if !is_valid_conflict_id(cid) {
            findings.push(finding(
                "invalid_conflict_id",
                "warn",
                gid,
                format!("Conflict ID '{cid}' does not match conflict:<snake_case>."),
                Some(cid),
                Some("conflict"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if let Some(kind) = data.get("kind").and_then(Value::as_str) {
            if !allowed_conflict_kinds.contains(kind) {
                findings.push(finding(
                    "invalid_conflict_kind",
                    "warn",
                    gid,
                    format!("Conflict '{cid}' has unknown kind '{kind}'."),
                    Some(cid),
                    Some("conflict"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
        }
        if let Some(status) = data.get("status").and_then(Value::as_str) {
            if !allowed_conflict_statuses.contains(status) {
                findings.push(finding(
                    "invalid_conflict_status",
                    "fail",
                    gid,
                    format!("Conflict '{cid}' has invalid status '{status}'."),
                    Some(cid),
                    Some("conflict"),
                    Some(origin_file),
                    Some(origin_line),
                    None,
                ));
            }
        }
        let note = data.get("note").and_then(Value::as_str).unwrap_or("");
        if let Some(len) = exceeds_char_cap(note, cap_conf) {
            findings.push(finding(
                "char_cap_exceeded",
                "warn",
                gid,
                format!("Conflict '{cid}' note exceeds {cap_conf} chars ({len})."),
                Some(cid),
                Some("conflict"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
        if part.conflicts.status[ci] == ConflictStatus::Open {
            findings.push(finding(
                "open_conflict",
                "info",
                gid,
                format!("Open conflict '{cid}': {note}"),
                Some(cid),
                Some("conflict"),
                Some(origin_file),
                Some(origin_line),
                None,
            ));
        }
    }

    // 5. Epistemic science findings
    for issue in &epistemic.opposing_polarity_pairs {
        findings.push(finding(
            &issue.kind,
            &issue.severity,
            gid,
            issue.message.clone(),
            issue.target_ids.first().map(String::as_str),
            Some("edge"),
            None,
            None,
            Some(json!({ "target_ids": issue.target_ids })),
        ));
    }
    for issue in &epistemic.unflagged_contradicts {
        findings.push(finding(
            &issue.kind,
            &issue.severity,
            gid,
            issue.message.clone(),
            issue.target_ids.first().map(String::as_str),
            Some("edge"),
            None,
            None,
            Some(json!({ "target_ids": issue.target_ids })),
        ));
    }
    for issue in &epistemic.supersession_issues {
        findings.push(finding(
            &issue.kind,
            &issue.severity,
            gid,
            issue.message.clone(),
            issue.target_ids.first().map(String::as_str),
            Some("edge"),
            None,
            None,
            Some(json!({ "target_ids": issue.target_ids })),
        ));
    }
    for cycle in &epistemic.causal_cycles {
        findings.push(finding(
            "causal_cycle",
            "warn",
            gid,
            format!("Causal/containment cycle detected: {}", cycle.join(" -> ")),
            cycle.first().map(String::as_str),
            Some("node"),
            None,
            None,
            Some(json!({ "nodes": cycle })),
        ));
    }
    for issue in &epistemic.calibration_anomalies {
        findings.push(finding(
            &issue.kind,
            &issue.severity,
            gid,
            issue.message.clone(),
            issue.target_ids.first().map(String::as_str),
            None,
            None,
            None,
            None,
        ));
    }

    // 6. Partition size advisory
    let total_records = part.nodes.len() + part.edges.len() + part.conflicts.len() + 1;
    if total_records > soft_max_records || part.raw_jsonl_bytes > soft_max_bytes {
        findings.push(finding(
            "partition_size_advisory",
            "info",
            gid,
            format!(
                "Partition '{gid}' has {total_records} records ({} bytes); soft threshold is {soft_max_records} records / {soft_max_bytes} bytes.",
                part.raw_jsonl_bytes
            ),
            Some("_meta"),
            Some("_meta"),
            Some(&part.meta.origin_file),
            Some(part.meta.origin_line),
            None,
        ));
    }

    // 7. Catalog index.json drift check
    if let Some(ie) = index_entry {
        let mut diffs = Vec::new();
        if let Some(n) = ie.get("node_count").and_then(Value::as_u64) {
            if n as usize != part.nodes.len() {
                diffs.push(format!("nodes {n}->{}", part.nodes.len()));
            }
        }
        if let Some(e) = ie.get("edge_count").and_then(Value::as_u64) {
            if e as usize != part.edges.len() {
                diffs.push(format!("edges {e}->{}", part.edges.len()));
            }
        }
        if !diffs.is_empty() {
            findings.push(finding(
                "index_drift",
                "info",
                gid,
                format!("index.json out of sync with partition ({}).", diffs.join(", ")),
                Some("_meta"),
                Some("_meta"),
                Some("index.json"),
                None,
                None,
            ));
        }
    }

    let fail_count = findings.iter().filter(|f| f["severity"] == "fail").count();
    let warn_count = findings.iter().filter(|f| f["severity"] == "warn").count();
    let info_count = findings.iter().filter(|f| f["severity"] == "info").count();
    let status = if fail_count > 0 {
        "fail"
    } else if warn_count > 0 {
        "warn"
    } else {
        "pass"
    };

    let summary = json!({
        "graph_id": gid,
        "status": status,
        "fail_count": fail_count,
        "warn_count": warn_count,
        "info_count": info_count,
        "node_count": part.nodes.len(),
        "edge_count": part.edges.len(),
        "conflict_count": part.conflicts.len(),
        "open_conflict_count": part.open_conflict_count,
        "legacy_deltas_merged": part.meta.legacy_deltas_merged,
    });

    (summary, findings)
}

/// Workspace-level file hygiene diagnostics (MIME policy, duplicates, orphan legacy deltas).
pub fn diagnose_repository(
    inv: &RepoInventory,
    index_data: Option<&Map<String, Value>>,
    schema: Option<&Map<String, Value>>,
) -> (Value, Vec<Value>) {
    let mut findings = Vec::new();
    let allowed_mimes = extract_enum_set(schema, &["allowed"], DEFAULT_ALLOWED_MIMES);
    for st in &inv.all_files {
        if st.relpath.starts_with("archive/") {
            continue;
        }
        if st.duplicate_count > 1 {
            findings.push(finding(
                "duplicate_filename",
                "fail",
                "_workspace",
                format!("Duplicate filename detected: '{}' ({} copies).", st.relpath, st.duplicate_count),
                None,
                None,
                Some(&st.relpath),
                None,
                None,
            ));
        }
        if !allowed_mimes.is_empty()
            && !st.mime_type.is_empty()
            && (st.relpath.ends_with(".json") || st.relpath.ends_with(".jsonl") || st.relpath.ends_with(".ndjson"))
            && !allowed_mimes.contains(&st.mime_type)
        {
            findings.push(finding(
                "mime_violation",
                "warn",
                "_workspace",
                format!("File '{}' has unexpected MIME type '{}'.", st.relpath, st.mime_type),
                None,
                None,
                Some(&st.relpath),
                None,
                None,
            ));
        }
    }

    for st in &inv.orphan_deltas {
        findings.push(finding(
            "orphan_legacy_delta",
            "warn",
            "_workspace",
            format!("Legacy delta '{}' does not match any graph partition.", st.relpath),
            None,
            None,
            Some(&st.relpath),
            None,
            None,
        ));
    }

    if let Some(Value::Array(graphs)) = index_data.and_then(|m| m.get("graphs")) {
        for g in graphs {
            if let Some(gid) = g.get("graph_id").and_then(Value::as_str) {
                if !inv.graph_files.contains_key(gid) {
                    findings.push(finding(
                        "index_missing_partition",
                        "warn",
                        "_workspace",
                        format!("index.json lists partition '{gid}', which is missing from graphs/."),
                        Some(gid),
                        None,
                        Some("index.json"),
                        None,
                        None,
                    ));
                }
            }
        }
    }

    let fail_count = findings.iter().filter(|f| f["severity"] == "fail").count();
    let warn_count = findings.iter().filter(|f| f["severity"] == "warn").count();
    let info_count = findings.iter().filter(|f| f["severity"] == "info").count();
    let status = if fail_count > 0 {
        "fail"
    } else if warn_count > 0 {
        "warn"
    } else {
        "pass"
    };

    let summary = json!({
        "graph_id": "_workspace",
        "status": status,
        "fail_count": fail_count,
        "warn_count": warn_count,
        "info_count": info_count,
    });
    (summary, findings)
}
