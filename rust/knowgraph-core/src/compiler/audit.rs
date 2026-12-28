//! Section 7 hygiene auditor for canonical, folded, and repository-wide checks.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::compiler::fingerprint::RepoInventory;
use crate::compiler::fold::{symmetric_rels_from_schema, GraphState};
use crate::compiler::loader::ParseErrorItem;
use crate::models::{
    conflict_id_re, date_re, default_edge_types, edge_id_re, has_cross_record_alias, iso_utc_re,
    node_id_re, validate_record_model, xref_re, DEFAULT_ALLOWED_AUDIT_STATUSES,
    DEFAULT_ALLOWED_CONFLICT_KINDS, DEFAULT_ALLOWED_CONFLICT_STATUSES, DEFAULT_ALLOWED_DEATH_TYPES,
    DEFAULT_ALLOWED_MIMES, DEFAULT_ALLOWED_POLARITY, DEFAULT_ALLOWED_STATUSES,
    DEFAULT_CHAR_CAP_CONFLICT_NOTE, DEFAULT_CHAR_CAP_DELTA_REASON, DEFAULT_CHAR_CAP_META_SUMMARY,
    DEFAULT_CHAR_CAP_NODE_SUMMARY, DEFAULT_CHAR_CAP_PROPERTY_STRING,
    DEFAULT_COMPACTION_DELTA_THRESHOLD, DEFAULT_EVIDENCE_TIERS, DEFAULT_NODE_TYPES,
    DEFAULT_SOFT_MAX_BYTES, DEFAULT_SOFT_MAX_RECORDS,
};

fn walk_strings(val: &Value, prefix: &str, out: &mut Vec<(String, String)>) {
    match val {
        Value::String(s) => out.push((prefix.to_string(), s.clone())),
        Value::Object(map) => {
            for (k, v) in map {
                let sub = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                walk_strings(v, &sub, out);
            }
        }
        Value::Array(arr) => {
            for (i, v) in arr.iter().enumerate() {
                walk_strings(v, &format!("{prefix}[{i}]"), out);
            }
        }
        _ => {}
    }
}

pub fn estimate_state_jsonl_bytes(state: &GraphState) -> usize {
    let mut total = serde_json::to_vec(&state.meta.data).map(|v| v.len()).unwrap_or(0) + 1;
    for nrec in state.nodes.values() {
        total += serde_json::to_vec(&nrec.data).map(|v| v.len()).unwrap_or(0) + 1;
    }
    for erec in state.edges.values() {
        total += serde_json::to_vec(&erec.data).map(|v| v.len()).unwrap_or(0) + 1;
    }
    for crec in state.conflicts.values() {
        total += serde_json::to_vec(&crec.data).map(|v| v.len()).unwrap_or(0) + 1;
    }
    total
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
    let enums = s.get("enums").and_then(|v| v.as_object());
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
                        .filter_map(|v| v.as_str().map(|x| x.to_string()))
                        .collect();
                }
            }
        }
        if let Some(em) = enums {
            if let Some(arr) = em.get(key).and_then(|v| v.as_array()) {
                if !arr.is_empty() {
                    return arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|x| x.to_string()))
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
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(default)
}

fn limit_from_schema(schema: Option<&Map<String, Value>>, key: &str, default: usize) -> usize {
    schema
        .and_then(|s| s.get("partition_limits"))
        .and_then(|v| v.get(key))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(default)
}

fn required_fields(schema: Option<&Map<String, Value>>, key: &str, default: &[&str]) -> Vec<String> {
    if let Some(arr) = schema.and_then(|s| s.get(key)).and_then(|v| v.as_array()) {
        return arr
            .iter()
            .filter_map(|v| v.as_str().map(|x| x.to_string()))
            .collect();
    }
    default.iter().map(|s| (*s).to_string()).collect()
}

fn missing_fields(data: &Map<String, Value>, req: &[String]) -> Vec<String> {
    req.iter()
        .filter(|f| match data.get(f.as_str()) {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.is_empty(),
            _ => false,
        })
        .cloned()
        .collect()
}

pub fn audit_graph_state(
    state: &GraphState,
    schema: Option<&Map<String, Value>>,
    graph_size_bytes: usize,
    delta_count: usize,
    parse_errors: &[ParseErrorItem],
    index_entry: Option<&Map<String, Value>>,
) -> (Value, Vec<Value>) {
    let mut findings = Vec::new();
    let slug = &state.slug;

    let cap_meta = cap_from_schema(schema, "meta_summary", DEFAULT_CHAR_CAP_META_SUMMARY);
    let cap_node = cap_from_schema(schema, "node_summary", DEFAULT_CHAR_CAP_NODE_SUMMARY);
    let cap_prop = cap_from_schema(schema, "property_string", DEFAULT_CHAR_CAP_PROPERTY_STRING);
    let cap_conf = cap_from_schema(schema, "conflict_note", DEFAULT_CHAR_CAP_CONFLICT_NOTE);
    let cap_delta = cap_from_schema(schema, "delta_reason", DEFAULT_CHAR_CAP_DELTA_REASON);

    let soft_max_records = limit_from_schema(schema, "soft_max_records", DEFAULT_SOFT_MAX_RECORDS);
    let soft_max_bytes = limit_from_schema(schema, "soft_max_bytes", DEFAULT_SOFT_MAX_BYTES);
    let compaction_threshold = limit_from_schema(
        schema,
        "compaction_delta_threshold",
        DEFAULT_COMPACTION_DELTA_THRESHOLD,
    );

    let req_node = required_fields(
        schema,
        "required_node_fields",
        &[
            "record_type",
            "id",
            "type",
            "label",
            "summary",
            "source",
            "confidence",
            "evidence_tier",
            "valid_from",
            "recorded_at",
            "status",
        ],
    );
    let req_edge = required_fields(
        schema,
        "required_edge_fields",
        &[
            "record_type",
            "id",
            "src",
            "rel",
            "dst",
            "polarity",
            "source",
            "confidence",
            "evidence_tier",
            "valid_from",
            "recorded_at",
            "status",
        ],
    );
    let req_conflict = required_fields(
        schema,
        "required_conflict_fields",
        &[
            "record_type",
            "id",
            "kind",
            "refs",
            "note",
            "source",
            "status",
            "created_at",
        ],
    );

    let allowed_node_types = extract_enum_set(schema, &["node_types"], DEFAULT_NODE_TYPES);
    let default_edges_vec: Vec<&str> = default_edge_types().into_iter().map(|_| "").collect();
    let _ = default_edges_vec;
    let allowed_edge_types = {
        let mut s = extract_enum_set(schema, &["edge_types"], &[]);
        if s.is_empty() {
            s = default_edge_types();
        }
        s
    };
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
    let symmetric_rels = symmetric_rels_from_schema(schema);

    // 0. Parse errors
    for pe in parse_errors {
        findings.push(finding(
            "parse_error",
            "fail",
            slug,
            format!("JSONL parse error at {}:{}: {}", pe.file, pe.line_no, pe.error),
            None,
            None,
            Some(&pe.file),
            Some(pe.line_no),
            Some(json!({ "preview": pe.raw_preview })),
        ));
    }

    // 1. _meta checks
    let meta_errs = validate_record_model("_meta", &state.meta.data);
    if !meta_errs.is_empty() {
        findings.push(finding(
            "schema_validation_error",
            "fail",
            slug,
            format!(
                "_meta failed schema validation: {}",
                meta_errs.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
            ),
            Some("_meta"),
            Some("_meta"),
            Some(&state.meta.origin_file),
            Some(state.meta.origin_line),
            Some(json!({ "errors": meta_errs })),
        ));
    }
    let meta_summary = state
        .meta
        .data
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if meta_summary.chars().count() > cap_meta {
        findings.push(finding(
            "char_cap_exceeded",
            "warn",
            slug,
            format!(
                "_meta.summary exceeds {cap_meta} chars ({})",
                meta_summary.chars().count()
            ),
            Some("_meta"),
            Some("_meta"),
            Some(&state.meta.origin_file),
            Some(state.meta.origin_line),
            None,
        ));
    }
    if has_cross_record_alias(meta_summary) {
        findings.push(finding(
            "cross_record_alias",
            "fail",
            slug,
            "_meta.summary contains forbidden cross-record '::' alias".to_string(),
            Some("_meta"),
            Some("_meta"),
            Some(&state.meta.origin_file),
            Some(state.meta.origin_line),
            None,
        ));
    }
    if let Some(Value::Array(oqs)) = state.meta.data.get("open_questions") {
        for (i, item) in oqs.iter().enumerate() {
            if let Some(oq) = item.as_str() {
                if oq.chars().count() > cap_prop {
                    findings.push(finding(
                        "char_cap_exceeded",
                        "warn",
                        slug,
                        format!(
                            "_meta.open_questions[{i}] exceeds {cap_prop} chars ({})",
                            oq.chars().count()
                        ),
                        Some("_meta"),
                        Some("_meta"),
                        Some(&state.meta.origin_file),
                        Some(state.meta.origin_line),
                        None,
                    ));
                }
                if has_cross_record_alias(oq) {
                    findings.push(finding(
                        "cross_record_alias",
                        "fail",
                        slug,
                        format!("_meta.open_questions[{i}] contains forbidden cross-record '::' alias"),
                        Some("_meta"),
                        Some("_meta"),
                        Some(&state.meta.origin_file),
                        Some(state.meta.origin_line),
                        None,
                    ));
                }
            }
        }
    }
    // P2-2: Duplicate base IDs & unexpected/extra record types in graphs/<slug>.jsonl
    for (rt, dup_id, line_no, origin_file) in &state.duplicate_base_ids {
        findings.push(finding(
            "duplicate_record_id",
            "warn",
            slug,
            format!("Duplicate {rt} id '{dup_id}' in {origin_file}:{line_no} (later record overwrote earlier)"),
            Some(dup_id),
            Some(rt),
            Some(origin_file),
            Some(*line_no),
            None,
        ));
    }
    for (rt, line_no, origin_file) in &state.other_records {
        let msg = if rt == "_meta" {
            format!("Extra _meta record at {origin_file}:{line_no} ignored")
        } else {
            format!("Unexpected record_type '{rt}' at {origin_file}:{line_no}")
        };
        findings.push(finding(
            "unexpected_record_type",
            "warn",
            slug,
            msg,
            None,
            Some(rt),
            Some(origin_file),
            Some(*line_no),
            None,
        ));
    }
    // P2-5: _meta internal count drift (canonical mode only; folded mode recomputes counts)
    if state.mode == "canonical" {
        let mut meta_diffs = Vec::new();
        if let Some(n) = state.meta.data.get("node_count").and_then(|v| v.as_u64()) {
            if n as usize != state.nodes.len() {
                meta_diffs.push(format!("node_count: meta={n} vs actual={}", state.nodes.len()));
            }
        }
        if let Some(e) = state.meta.data.get("edge_count").and_then(|v| v.as_u64()) {
            if e as usize != state.edges.len() {
                meta_diffs.push(format!("edge_count: meta={e} vs actual={}", state.edges.len()));
            }
        }
        if let Some(c) = state.meta.data.get("conflict_count").and_then(|v| v.as_u64()) {
            if c as usize != state.conflicts.len() {
                meta_diffs.push(format!("conflict_count: meta={c} vs actual={}", state.conflicts.len()));
            }
        }
        if !meta_diffs.is_empty() {
            findings.push(finding(
                "meta_count_drift",
                "info",
                slug,
                format!("_meta count drift for {slug} ({})", meta_diffs.join("; ")),
                Some("_meta"),
                Some("_meta"),
                Some(&state.meta.origin_file),
                Some(state.meta.origin_line),
                None,
            ));
        }
    }

    let mut incident_counts: HashMap<&str, usize> =
        state.nodes.keys().map(|k| (k.as_str(), 0)).collect();
    let mut label_buckets: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();

    // 2. Node checks
    for (nid, nrec) in &state.nodes {
        let d = &nrec.data;
        let missing = missing_fields(d, &req_node);
        if !missing.is_empty() {
            findings.push(finding(
                "missing_required_fields",
                "fail",
                slug,
                format!("Node {nid} missing required v1.1 fields: {}", missing.join(", ")),
                Some(nid),
                Some("node"),
                Some(&nrec.origin_file),
                Some(nrec.origin_line),
                Some(json!({ "missing": missing })),
            ));
        } else {
            let model_errs = validate_record_model("node", d);
            if !model_errs.is_empty() {
                findings.push(finding(
                    "schema_validation_error",
                    "fail",
                    slug,
                    format!(
                        "Node {nid} failed schema validation: {}",
                        model_errs.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
                    ),
                    Some(nid),
                    Some("node"),
                    Some(&nrec.origin_file),
                    Some(nrec.origin_line),
                    Some(json!({ "errors": model_errs })),
                ));
            }
        }

        let ntype = d.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if !ntype.is_empty() && !allowed_node_types.contains(ntype) {
            findings.push(finding(
                "invalid_enum_value",
                "warn",
                slug,
                format!("Node {nid} has unknown type '{ntype}'"),
                Some(nid),
                Some("node"),
                Some(&nrec.origin_file),
                Some(nrec.origin_line),
                None,
            ));
        }
        let nstatus = d.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if !nstatus.is_empty() && !allowed_statuses.contains(nstatus) {
            findings.push(finding(
                "invalid_enum_value",
                "fail",
                slug,
                format!("Node {nid} has invalid status '{nstatus}'"),
                Some(nid),
                Some("node"),
                Some(&nrec.origin_file),
                Some(nrec.origin_line),
                None,
            ));
        }
        let ntier = d.get("evidence_tier").and_then(|v| v.as_str()).unwrap_or("");
        if !ntier.is_empty() && !allowed_tiers.contains(ntier) {
            findings.push(finding(
                "invalid_enum_value",
                "fail",
                slug,
                format!("Node {nid} has invalid evidence_tier '{ntier}'"),
                Some(nid),
                Some("node"),
                Some(&nrec.origin_file),
                Some(nrec.origin_line),
                None,
            ));
        }

        let nsum = d.get("summary").and_then(|v| v.as_str()).unwrap_or("");
        if nsum.chars().count() > cap_node {
            findings.push(finding(
                "char_cap_exceeded",
                "warn",
                slug,
                format!(
                    "Node {nid} summary exceeds {cap_node} chars ({})",
                    nsum.chars().count()
                ),
                Some(nid),
                Some("node"),
                Some(&nrec.origin_file),
                Some(nrec.origin_line),
                None,
            ));
        }
        if has_cross_record_alias(nsum) {
            findings.push(finding(
                "cross_record_alias",
                "fail",
                slug,
                format!("Node {nid} summary contains forbidden '::' alias"),
                Some(nid),
                Some("node"),
                Some(&nrec.origin_file),
                Some(nrec.origin_line),
                None,
            ));
        }

        if let Some(props) = d.get("properties") {
            let mut strs = Vec::new();
            walk_strings(props, "properties", &mut strs);
            for (ppath, val) in strs {
                if val.chars().count() > cap_prop {
                    findings.push(finding(
                        "char_cap_exceeded",
                        "warn",
                        slug,
                        format!(
                            "Node {nid} {ppath} exceeds {cap_prop} chars ({})",
                            val.chars().count()
                        ),
                        Some(nid),
                        Some("node"),
                        Some(&nrec.origin_file),
                        Some(nrec.origin_line),
                        None,
                    ));
                }
                if has_cross_record_alias(&val) {
                    findings.push(finding(
                        "cross_record_alias",
                        "fail",
                        slug,
                        format!("Node {nid} {ppath} contains forbidden '::' alias"),
                        Some(nid),
                        Some("node"),
                        Some(&nrec.origin_file),
                        Some(nrec.origin_line),
                        None,
                    ));
                }
            }
            if let Some(Value::Array(xrefs)) = props.get("xrefs") {
                let re = xref_re();
                for (i, item) in xrefs.iter().enumerate() {
                    if let Some(xr) = item.as_str() {
                        if !re.is_match(xr) {
                            findings.push(finding(
                                "invalid_xref_format",
                                "warn",
                                slug,
                                format!("Node {nid} properties.xrefs[{i}] invalid format '{xr}' (expected xref:<graph_id>:<node_id>)"),
                                Some(nid),
                                Some("node"),
                                Some(&nrec.origin_file),
                                Some(nrec.origin_line),
                                None,
                            ));
                        }
                    }
                }
            }
            // P3-1: audit_status & death_type enum validation + dead-idea lint
            let audit_st = props.get("audit_status").and_then(|v| v.as_str()).unwrap_or("");
            if !audit_st.is_empty() && !DEFAULT_ALLOWED_AUDIT_STATUSES.contains(&audit_st) {
                findings.push(finding(
                    "invalid_enum_value",
                    "warn",
                    slug,
                    format!("Node {nid} has invalid properties.audit_status '{audit_st}'"),
                    Some(nid),
                    Some("node"),
                    Some(&nrec.origin_file),
                    Some(nrec.origin_line),
                    None,
                ));
            }
            let death_type = props.get("death_type").and_then(|v| v.as_str()).unwrap_or("");
            if !death_type.is_empty() && !DEFAULT_ALLOWED_DEATH_TYPES.contains(&death_type) {
                findings.push(finding(
                    "invalid_enum_value",
                    "warn",
                    slug,
                    format!("Node {nid} has invalid properties.death_type '{death_type}'"),
                    Some(nid),
                    Some("node"),
                    Some(&nrec.origin_file),
                    Some(nrec.origin_line),
                    None,
                ));
            } else if audit_st == "dead" && death_type.is_empty() {
                findings.push(finding(
                    "missing_death_type",
                    "info",
                    slug,
                    format!("Node {nid} has audit_status='dead' without properties.death_type (fundamental|circumstantial)"),
                    Some(nid),
                    Some("node"),
                    Some(&nrec.origin_file),
                    Some(nrec.origin_line),
                    None,
                ));
            }
        }
        // P2-4: Node ID & bitemporal date format checks
        if !node_id_re().is_match(nid) {
            findings.push(finding(
                "invalid_id_format",
                "warn",
                slug,
                format!("Node id '{nid}' does not match <type>:<lowercase_snake_case>"),
                Some(nid),
                Some("node"),
                Some(&nrec.origin_file),
                Some(nrec.origin_line),
                None,
            ));
        }
        if let Some(vf) = d.get("valid_from").and_then(|v| v.as_str()) {
            if !vf.is_empty() && !date_re().is_match(vf) {
                findings.push(finding(
                    "invalid_date_format",
                    "warn",
                    slug,
                    format!("Node {nid} valid_from '{vf}' does not match YYYY-MM-DD"),
                    Some(nid),
                    Some("node"),
                    Some(&nrec.origin_file),
                    Some(nrec.origin_line),
                    None,
                ));
            }
        }
        if let Some(vt) = d.get("valid_to").and_then(|v| v.as_str()) {
            if !vt.is_empty() && !date_re().is_match(vt) {
                findings.push(finding(
                    "invalid_date_format",
                    "warn",
                    slug,
                    format!("Node {nid} valid_to '{vt}' does not match YYYY-MM-DD"),
                    Some(nid),
                    Some("node"),
                    Some(&nrec.origin_file),
                    Some(nrec.origin_line),
                    None,
                ));
            }
        }
        if let Some(ra) = d.get("recorded_at").and_then(|v| v.as_str()) {
            if !ra.is_empty() && !iso_utc_re().is_match(ra) {
                findings.push(finding(
                    "invalid_date_format",
                    "warn",
                    slug,
                    format!("Node {nid} recorded_at '{ra}' does not match ISO-8601 UTC"),
                    Some(nid),
                    Some("node"),
                    Some(&nrec.origin_file),
                    Some(nrec.origin_line),
                    None,
                ));
            }
        }

        let nlabel = d
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if !ntype.is_empty() && !nlabel.is_empty() {
            label_buckets
                .entry((ntype.to_string(), nlabel))
                .or_default()
                .push(nid.clone());
        }
    }

    for ((ntype, nlabel), nids) in label_buckets {
        if nids.len() > 1 {
            let first = &state.nodes[&nids[0]];
            findings.push(finding(
                "duplicate_label",
                "warn",
                slug,
                format!(
                    "Duplicate label '{nlabel}' within type '{ntype}': {}",
                    nids.join(", ")
                ),
                Some(&nids[0]),
                Some("node"),
                Some(&first.origin_file),
                Some(first.origin_line),
                Some(json!({ "node_ids": nids, "type": ntype, "label": nlabel })),
            ));
        }
    }

    // 3. Edge checks
    let mut same_as_pairs = Vec::new();
    for (eid, erec) in &state.edges {
        let d = &erec.data;
        let missing = missing_fields(d, &req_edge);
        if !missing.is_empty() {
            findings.push(finding(
                "missing_required_fields",
                "fail",
                slug,
                format!("Edge {eid} missing required v1.1 fields: {}", missing.join(", ")),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                Some(json!({ "missing": missing })),
            ));
        } else {
            let model_errs = validate_record_model("edge", d);
            if !model_errs.is_empty() {
                findings.push(finding(
                    "schema_validation_error",
                    "fail",
                    slug,
                    format!(
                        "Edge {eid} failed schema validation: {}",
                        model_errs.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
                    ),
                    Some(eid),
                    Some("edge"),
                    Some(&erec.origin_file),
                    Some(erec.origin_line),
                    Some(json!({ "errors": model_errs })),
                ));
            }
        }

        let src = d.get("src").and_then(|v| v.as_str()).unwrap_or("");
        let dst = d.get("dst").and_then(|v| v.as_str()).unwrap_or("");
        let rel = d.get("rel").and_then(|v| v.as_str()).unwrap_or("");

        if !rel.is_empty() && !allowed_edge_types.contains(rel) {
            findings.push(finding(
                "invalid_enum_value",
                "warn",
                slug,
                format!("Edge {eid} has unknown rel '{rel}'"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }
        let estatus = d.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if !estatus.is_empty() && !allowed_statuses.contains(estatus) {
            findings.push(finding(
                "invalid_enum_value",
                "fail",
                slug,
                format!("Edge {eid} has invalid status '{estatus}'"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }
        let epol = d.get("polarity").and_then(|v| v.as_str()).unwrap_or("");
        if !epol.is_empty() && !allowed_polarities.contains(epol) {
            findings.push(finding(
                "invalid_enum_value",
                "fail",
                slug,
                format!("Edge {eid} has invalid polarity '{epol}'"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }
        let etier = d.get("evidence_tier").and_then(|v| v.as_str()).unwrap_or("");
        if !etier.is_empty() && !allowed_tiers.contains(etier) {
            findings.push(finding(
                "invalid_enum_value",
                "fail",
                slug,
                format!("Edge {eid} has invalid evidence_tier '{etier}'"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }

        if let Some(c) = incident_counts.get_mut(src) {
            *c += 1;
        } else {
            findings.push(finding(
                "dangling_edge",
                "fail",
                slug,
                format!("Edge {eid} references missing src node '{src}'"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }

        if let Some(c) = incident_counts.get_mut(dst) {
            *c += 1;
        } else {
            findings.push(finding(
                "dangling_edge",
                "fail",
                slug,
                format!("Edge {eid} references missing dst node '{dst}'"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }

        if symmetric_rels.contains(rel) && src > dst {
            findings.push(finding(
                "non_canonical_symmetric_edge",
                "fail",
                slug,
                format!("Symmetric edge {eid} ({rel}) violates src < dst: '{src}' > '{dst}'"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }

        let props = d.get("properties");
        if rel == "related_to" {
            let detail = props
                .and_then(|p| p.get("relation_detail"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if detail.is_empty() {
                findings.push(finding(
                    "related_to_missing_detail",
                    "fail",
                    slug,
                    format!("related_to edge {eid} missing required properties.relation_detail"),
                    Some(eid),
                    Some("edge"),
                    Some(&erec.origin_file),
                    Some(erec.origin_line),
                    None,
                ));
            }
        }

        if rel == "same_as_candidate" {
            same_as_pairs.push(eid.clone());
            findings.push(finding(
                "same_as_candidate",
                "warn",
                slug,
                format!("Unresolved same_as_candidate edge {eid}: {src} <-> {dst}"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }

        // P3-1: Soft RoT info lints for isomorphic_to and refuted edges
        if rel == "isomorphic_to" {
            let holds = props
                .and_then(|p| p.get("holds_where"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let breaks = props
                .and_then(|p| p.get("breaks_where"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if holds.is_empty() || breaks.is_empty() {
                findings.push(finding(
                    "isomorphic_missing_bounds",
                    "info",
                    slug,
                    format!("isomorphic_to edge {eid} should include properties.holds_where and properties.breaks_where"),
                    Some(eid),
                    Some("edge"),
                    Some(&erec.origin_file),
                    Some(erec.origin_line),
                    None,
                ));
            }
        }
        if epol == "refuted" {
            let excerpt = props
                .and_then(|p| p.get("evidence_excerpt"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if excerpt.is_empty() {
                findings.push(finding(
                    "refuted_missing_evidence_excerpt",
                    "info",
                    slug,
                    format!("Refuted edge {eid} should include properties.evidence_excerpt"),
                    Some(eid),
                    Some("edge"),
                    Some(&erec.origin_file),
                    Some(erec.origin_line),
                    None,
                ));
            }
        }
        // P2-4: Edge ID & bitemporal date format checks
        if !edge_id_re().is_match(eid) {
            findings.push(finding(
                "invalid_id_format",
                "warn",
                slug,
                format!("Edge id '{eid}' does not match edge:<src>__<rel>__<dst>__<YYYY-MM-DD>"),
                Some(eid),
                Some("edge"),
                Some(&erec.origin_file),
                Some(erec.origin_line),
                None,
            ));
        }
        if let Some(vf) = d.get("valid_from").and_then(|v| v.as_str()) {
            if !vf.is_empty() && !date_re().is_match(vf) {
                findings.push(finding(
                    "invalid_date_format",
                    "warn",
                    slug,
                    format!("Edge {eid} valid_from '{vf}' does not match YYYY-MM-DD"),
                    Some(eid),
                    Some("edge"),
                    Some(&erec.origin_file),
                    Some(erec.origin_line),
                    None,
                ));
            }
        }
        if let Some(vt) = d.get("valid_to").and_then(|v| v.as_str()) {
            if !vt.is_empty() && !date_re().is_match(vt) {
                findings.push(finding(
                    "invalid_date_format",
                    "warn",
                    slug,
                    format!("Edge {eid} valid_to '{vt}' does not match YYYY-MM-DD"),
                    Some(eid),
                    Some("edge"),
                    Some(&erec.origin_file),
                    Some(erec.origin_line),
                    None,
                ));
            }
        }
        if let Some(ra) = d.get("recorded_at").and_then(|v| v.as_str()) {
            if !ra.is_empty() && !iso_utc_re().is_match(ra) {
                findings.push(finding(
                    "invalid_date_format",
                    "warn",
                    slug,
                    format!("Edge {eid} recorded_at '{ra}' does not match ISO-8601 UTC"),
                    Some(eid),
                    Some("edge"),
                    Some(&erec.origin_file),
                    Some(erec.origin_line),
                    None,
                ));
            }
        }

        if let Some(p) = props {
            let mut strs = Vec::new();
            walk_strings(p, "properties", &mut strs);
            for (ppath, val) in strs {
                if val.chars().count() > cap_prop {
                    findings.push(finding(
                        "char_cap_exceeded",
                        "warn",
                        slug,
                        format!(
                            "Edge {eid} {ppath} exceeds {cap_prop} chars ({})",
                            val.chars().count()
                        ),
                        Some(eid),
                        Some("edge"),
                        Some(&erec.origin_file),
                        Some(erec.origin_line),
                        None,
                    ));
                }
                if has_cross_record_alias(&val) {
                    findings.push(finding(
                        "cross_record_alias",
                        "fail",
                        slug,
                        format!("Edge {eid} {ppath} contains forbidden '::' alias"),
                        Some(eid),
                        Some("edge"),
                        Some(&erec.origin_file),
                        Some(erec.origin_line),
                        None,
                    ));
                }
            }
        }
    }

    // 4. Orphan nodes
    for (nid, nrec) in &state.nodes {
        if incident_counts.get(nid.as_str()).copied().unwrap_or(0) == 0 {
            findings.push(finding(
                "orphan_node",
                "warn",
                slug,
                format!("Orphan node {nid} has 0 incident edges"),
                Some(nid),
                Some("node"),
                Some(&nrec.origin_file),
                Some(nrec.origin_line),
                None,
            ));
        }
    }

    // 5. Conflict checks
    let mut open_conflicts = 0usize;
    for (cid, crec) in &state.conflicts {
        let d = &crec.data;
        let missing = missing_fields(d, &req_conflict);
        if !missing.is_empty() {
            findings.push(finding(
                "missing_required_fields",
                "fail",
                slug,
                format!("Conflict {cid} missing required fields: {}", missing.join(", ")),
                Some(cid),
                Some("conflict"),
                Some(&crec.origin_file),
                Some(crec.origin_line),
                None,
            ));
        } else {
            let model_errs = validate_record_model("conflict", d);
            if !model_errs.is_empty() {
                findings.push(finding(
                    "schema_validation_error",
                    "fail",
                    slug,
                    format!(
                        "Conflict {cid} failed schema validation: {}",
                        model_errs.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
                    ),
                    Some(cid),
                    Some("conflict"),
                    Some(&crec.origin_file),
                    Some(crec.origin_line),
                    Some(json!({ "errors": model_errs })),
                ));
            }
        }

        let ckind = d.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        if !ckind.is_empty() && !allowed_conflict_kinds.contains(ckind) {
            findings.push(finding(
                "invalid_enum_value",
                "fail",
                slug,
                format!("Conflict {cid} has invalid kind '{ckind}'"),
                Some(cid),
                Some("conflict"),
                Some(&crec.origin_file),
                Some(crec.origin_line),
                None,
            ));
        }
        let cstatus = d.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if !cstatus.is_empty() && !allowed_conflict_statuses.contains(cstatus) {
            findings.push(finding(
                "invalid_enum_value",
                "fail",
                slug,
                format!("Conflict {cid} has invalid status '{cstatus}'"),
                Some(cid),
                Some("conflict"),
                Some(&crec.origin_file),
                Some(crec.origin_line),
                None,
            ));
        }

        let cnote = d.get("note").and_then(|v| v.as_str()).unwrap_or("");
        if cnote.chars().count() > cap_conf {
            findings.push(finding(
                "char_cap_exceeded",
                "warn",
                slug,
                format!(
                    "Conflict {cid} note exceeds {cap_conf} chars ({})",
                    cnote.chars().count()
                ),
                Some(cid),
                Some("conflict"),
                Some(&crec.origin_file),
                Some(crec.origin_line),
                None,
            ));
        }
        if has_cross_record_alias(cnote) {
            findings.push(finding(
                "cross_record_alias",
                "fail",
                slug,
                format!("Conflict {cid} note contains forbidden '::' alias"),
                Some(cid),
                Some("conflict"),
                Some(&crec.origin_file),
                Some(crec.origin_line),
                None,
            ));
        }
        if let Some(Value::Array(refs)) = d.get("refs") {
            for r in refs {
                if let Some(rs) = r.as_str() {
                    if !state.nodes.contains_key(rs) && !state.edges.contains_key(rs) {
                        findings.push(finding(
                            "dangling_conflict_ref",
                            "warn",
                            slug,
                            format!("Conflict {cid} references unknown node/edge '{rs}'"),
                            Some(cid),
                            Some("conflict"),
                            Some(&crec.origin_file),
                            Some(crec.origin_line),
                            None,
                        ));
                    }
                }
            }
        }
        if cstatus == "open" {
            open_conflicts += 1;
            let short_note: String = cnote.chars().take(120).collect();
            findings.push(finding(
                "open_conflict",
                "warn",
                slug,
                format!(
                    "Open {} {cid}: {short_note}",
                    if ckind.is_empty() { "conflict" } else { ckind }
                ),
                Some(cid),
                Some("conflict"),
                Some(&crec.origin_file),
                Some(crec.origin_line),
                None,
            ));
        }
        // P2-4: Conflict ID & created_at format checks
        if !conflict_id_re().is_match(cid) {
            findings.push(finding(
                "invalid_id_format",
                "warn",
                slug,
                format!("Conflict id '{cid}' does not match conflict:<lowercase_snake_case>"),
                Some(cid),
                Some("conflict"),
                Some(&crec.origin_file),
                Some(crec.origin_line),
                None,
            ));
        }
        if let Some(ca) = d.get("created_at").and_then(|v| v.as_str()) {
            if !ca.is_empty() && !iso_utc_re().is_match(ca) {
                findings.push(finding(
                    "invalid_date_format",
                    "warn",
                    slug,
                    format!("Conflict {cid} created_at '{ca}' does not match ISO-8601 UTC"),
                    Some(cid),
                    Some("conflict"),
                    Some(&crec.origin_file),
                    Some(crec.origin_line),
                    None,
                ));
            }
        }
    }

    // 6. Delta meta header, summary, reason char caps, :: alias & backlog
    for pdelta in &state.processed_deltas {
        // P2-3: Detect missing or misplaced _delta_meta header
        if pdelta.meta_missing {
            findings.push(finding(
                "missing_delta_meta",
                "warn",
                slug,
                format!("Delta file {} is missing _delta_meta header line", pdelta.filename),
                Some("_delta_meta"),
                Some("_delta_meta"),
                Some(&pdelta.relpath),
                None,
                None,
            ));
        } else if pdelta.meta_line > 1 {
            findings.push(finding(
                "delta_meta_misplaced",
                "info",
                slug,
                format!(
                    "_delta_meta in {} appears on line {} instead of line 1",
                    pdelta.filename, pdelta.meta_line
                ),
                Some("_delta_meta"),
                Some("_delta_meta"),
                Some(&pdelta.relpath),
                Some(pdelta.meta_line),
                None,
            ));
        }
        let dmeta_summary = pdelta
            .meta
            .get("summary")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if dmeta_summary.chars().count() > cap_node {
            findings.push(finding(
                "char_cap_exceeded",
                "warn",
                slug,
                format!(
                    "_delta_meta.summary in {} exceeds {cap_node} chars ({})",
                    pdelta.filename,
                    dmeta_summary.chars().count()
                ),
                Some("_delta_meta"),
                Some("_delta_meta"),
                Some(&pdelta.relpath),
                Some(1),
                None,
            ));
        }
        if has_cross_record_alias(dmeta_summary) {
            findings.push(finding(
                "cross_record_alias",
                "fail",
                slug,
                format!(
                    "_delta_meta.summary in {} contains forbidden '::' alias",
                    pdelta.filename
                ),
                Some("_delta_meta"),
                Some("_delta_meta"),
                Some(&pdelta.relpath),
                Some(1),
                None,
            ));
        }
        for op_log in &pdelta.ops {
            if op_log.reason.chars().count() > cap_delta {
                findings.push(finding(
                    "char_cap_exceeded",
                    "warn",
                    slug,
                    format!(
                        "Delta op reason at {}:{} exceeds {cap_delta} chars ({})",
                        pdelta.filename,
                        op_log.line,
                        op_log.reason.chars().count()
                    ),
                    Some(&op_log.target_id),
                    Some("delta"),
                    Some(&pdelta.relpath),
                    Some(op_log.line),
                    None,
                ));
            }
            if has_cross_record_alias(&op_log.reason) {
                findings.push(finding(
                    "cross_record_alias",
                    "fail",
                    slug,
                    format!(
                        "Delta op reason at {}:{} contains forbidden '::' alias",
                        pdelta.filename, op_log.line
                    ),
                    Some(&op_log.target_id),
                    Some("delta"),
                    Some(&pdelta.relpath),
                    Some(op_log.line),
                    None,
                ));
            }
        }
    }

    if delta_count > compaction_threshold {
        findings.push(finding(
            "delta_backlog_exceeded",
            "warn",
            slug,
            format!(
                "Uncompacted delta backlog ({delta_count}) exceeds threshold ({compaction_threshold}); compaction recommended"
            ),
            Some("_meta"),
            Some("_meta"),
            Some(&state.meta.origin_file),
            Some(state.meta.origin_line),
            None,
        ));
    }

    // 7. Partition ceilings
    let effective_size_bytes = if state.mode == "folded" {
        estimate_state_jsonl_bytes(state)
    } else {
        graph_size_bytes
    };
    let total_records = 1 + state.nodes.len() + state.edges.len() + state.conflicts.len();
    if total_records > soft_max_records {
        findings.push(finding(
            "partition_record_ceiling",
            "warn",
            slug,
            format!(
                "Graph {slug} has {total_records} records (ceiling: {soft_max_records}); consider subdomain split w/ xrefs"
            ),
            Some("_meta"),
            Some("_meta"),
            Some(&state.meta.origin_file),
            Some(state.meta.origin_line),
            None,
        ));
    }
    if effective_size_bytes > soft_max_bytes {
        findings.push(finding(
            "partition_size_ceiling",
            "warn",
            slug,
            format!(
                "Graph {slug} ({}) size is {effective_size_bytes} bytes (ceiling: {soft_max_bytes} bytes)",
                state.mode
            ),
            Some("_meta"),
            Some("_meta"),
            Some(&state.meta.origin_file),
            Some(state.meta.origin_line),
            None,
        ));
    }

    // 8. Index drift check (RULE_TRUTH)
    if let Some(ie) = index_entry {
        let mut diffs = Vec::new();
        let idx_n = ie.get("node_count").and_then(|v| v.as_u64()).map(|n| n as usize);
        let idx_e = ie.get("edge_count").and_then(|v| v.as_u64()).map(|n| n as usize);
        let idx_c = ie.get("conflict_count").and_then(|v| v.as_u64()).map(|n| n as usize);
        if idx_n != Some(state.nodes.len()) {
            diffs.push(format!("nodes: index={idx_n:?} vs {}={}", state.mode, state.nodes.len()));
        }
        if idx_e != Some(state.edges.len()) {
            diffs.push(format!("edges: index={idx_e:?} vs {}={}", state.mode, state.edges.len()));
        }
        if idx_c != Some(state.conflicts.len()) {
            diffs.push(format!("conflicts: index={idx_c:?} vs {}={}", state.mode, state.conflicts.len()));
        }
        if !diffs.is_empty() {
            findings.push(finding(
                "index_drift",
                "info",
                slug,
                format!("index.json drift for {slug} ({})", diffs.join("; ")),
                Some("_meta"),
                Some("_meta"),
                Some(&state.meta.origin_file),
                Some(state.meta.origin_line),
                None,
            ));
        }
    } else {
        findings.push(finding(
            "index_drift",
            "info",
            slug,
            format!("Graph {slug} is absent from index.json (stale index; graphs/ + deltas/ used as truth)"),
            Some("_meta"),
            Some("_meta"),
            Some(&state.meta.origin_file),
            Some(state.meta.origin_line),
            None,
        ));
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
        "graph_id": slug,
        "mode": state.mode,
        "status": status,
        "fail_count": fail_count,
        "warn_count": warn_count,
        "info_count": info_count,
        "total_findings": findings.len(),
        "node_count": state.nodes.len(),
        "edge_count": state.edges.len(),
        "conflict_count": state.conflicts.len(),
        "open_conflict_count": open_conflicts,
        "delta_count": delta_count,
        "same_as_candidate_count": same_as_pairs.len(),
        "size_bytes": effective_size_bytes,
    });
    (summary, findings)
}

pub fn audit_repository(
    inv: &RepoInventory,
    schema: Option<&Map<String, Value>>,
) -> (Value, Vec<Value>) {
    let mut findings = Vec::new();
    let allowed_mimes: HashSet<String> = schema
        .and_then(|s| s.get("mime_policy"))
        .and_then(|v| v.get("allowed"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|x| x.to_string()))
                .collect()
        })
        .unwrap_or_else(|| DEFAULT_ALLOWED_MIMES.iter().map(|s| (*s).to_string()).collect());

    for st in &inv.all_files {
        if st.relpath.starts_with("archive/") {
            continue;
        }
        if st.duplicate_count > 1 {
            findings.push(finding(
                "duplicate_filename",
                "fail",
                "__repo__",
                format!("Duplicate filename in folder: {} ({} copies)", st.relpath, st.duplicate_count),
                None,
                None,
                Some(&st.relpath),
                None,
                None,
            ));
        }
        if !allowed_mimes.contains(&st.mime_type) {
            let mut sorted: Vec<&String> = allowed_mimes.iter().collect();
            sorted.sort();
            // P3-2: Drive/Python uploaders sometimes default .jsonl to octet-stream; warn rather than hard-fail.
            let sev = if st.relpath.ends_with(".jsonl") && st.mime_type == "application/octet-stream" {
                "warn"
            } else {
                "fail"
            };
            findings.push(finding(
                "mime_violation",
                sev,
                "__repo__",
                format!("MIME violation on {}: '{}' not in {:?}", st.relpath, st.mime_type, sorted),
                None,
                None,
                Some(&st.relpath),
                None,
                None,
            ));
        }
    }

    let mut seen_malformed = HashSet::new();
    for bad in inv.malformed_deltas.iter().chain(inv.orphan_deltas.iter()) {
        if seen_malformed.insert(bad.relpath.clone()) {
            findings.push(finding(
                "malformed_delta_filename",
                "warn",
                "__repo__",
                format!(
                    "Delta filename does not match <slug>__<ts>__<actor>.jsonl: {}",
                    bad.relpath
                ),
                None,
                None,
                Some(&bad.relpath),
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
        "graph_id": "__repo__",
        "mode": "repo",
        "status": status,
        "fail_count": fail_count,
        "warn_count": warn_count,
        "info_count": info_count,
        "total_findings": findings.len(),
        "total_files": inv.all_files.len(),
    });
    (summary, findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::fold::{build_canonical_state, fold_graph_with_deltas};
    use crate::compiler::loader::{parse_delta_jsonl, parse_graph_jsonl};

    #[test]
    fn test_audit_skill_md_alignment_checks() {
        let long_oq = "x".repeat(245);
        let graph_text = format!(
            "{}\n{}\n",
            json!({
                "record_type": "_meta",
                "schema_version": "1.1.1",
                "graph_id": "skill_align",
                "title": "Skill Alignment Test",
                "domain": "testing",
                "summary": "Compact summary",
                "node_count": 1,
                "edge_count": 0,
                "conflict_count": 0,
                "open_questions": ["Check ::forbidden_alias in open question", long_oq],
                "created_at": "2026-12-28T00:00:00Z",
                "updated_at": "2026-12-28T00:00:00Z"
            }),
            json!({
                "record_type": "node",
                "id": "concept:alpha",
                "type": "concept",
                "label": "Alpha",
                "summary": "Valid compact node summary",
                "aliases": [],
                "properties": {
                    "xrefs": ["xref:other_graph:tool:valid_node", "xref:bad_format"]
                },
                "source": "doc:skill",
                "confidence": 0.9,
                "evidence_tier": "primary_empirical",
                "valid_from": "2026-12-28",
                "recorded_at": "2026-12-28T00:00:00Z",
                "status": "active"
            })
        );
        let pg = parse_graph_jsonl("skill_align", "graphs/skill_align.jsonl", graph_text.as_bytes());
        let canonical = build_canonical_state(Some(&pg), "skill_align");

        let delta_text = format!(
            "{}\n",
            json!({
                "record_type": "_delta_meta",
                "schema_version": "1.1.1",
                "target_graph": "skill_align",
                "created_at": "2026-12-28T01:00:00Z",
                "actor": "gemini",
                "source_chat": "chat:test",
                "summary": format!("Delta w/ ::bad_alias {}", "y".repeat(180))
            })
        );
        let pd = parse_delta_jsonl(
            "skill_align",
            "deltas/skill_align__20261228T010000Z__gemini.jsonl",
            delta_text.as_bytes(),
        );
        let folded = fold_graph_with_deltas(&canonical, &[pd], None, None);

        let (summary, findings) =
            audit_graph_state(&folded, None, graph_text.len(), 1, &[], None);
        assert_eq!(summary["status"], "fail");
        assert!(findings.iter().any(|f| f["code"] == "cross_record_alias"
            && f["target_id"] == "_meta"
            && f["message"].as_str().unwrap_or("").contains("open_questions[0]")));
        assert!(findings.iter().any(|f| f["code"] == "char_cap_exceeded"
            && f["target_id"] == "_meta"
            && f["message"].as_str().unwrap_or("").contains("open_questions[1]")));
        assert!(findings.iter().any(|f| f["code"] == "invalid_xref_format"
            && f["target_id"] == "concept:alpha"
            && f["message"].as_str().unwrap_or("").contains("xref:bad_format")));
        assert!(findings
            .iter()
            .any(|f| f["code"] == "cross_record_alias" && f["target_id"] == "_delta_meta"));
        assert!(findings
            .iter()
            .any(|f| f["code"] == "char_cap_exceeded" && f["target_id"] == "_delta_meta"));
    }
}

