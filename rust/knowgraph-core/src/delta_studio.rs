//! Read-Only Delta Draft Studio: validate, in-memory dry-run fold, and compile v1.1.1 delta JSONL.

#[cfg(not(target_arch = "wasm32"))]
use chrono::Utc;
use serde_json::{json, Map, Value};
use std::collections::HashSet;

use crate::compiler::fold::{
    build_canonical_state, fold_graph_with_deltas, symmetric_rels_from_schema, GraphState,
};
use crate::compiler::loader::{ParsedDeltaFile, ParsedRecord};
use crate::models::{
    conflict_id_re, edge_id_re, has_cross_record_alias, node_id_re, slug_re, DeltaDraftRequest,
    DEFAULT_ALLOWED_CONFLICT_KINDS, DEFAULT_ALLOWED_CONFLICT_STATUSES, DEFAULT_ALLOWED_DELTA_OPS,
    DEFAULT_ALLOWED_POLARITY, DEFAULT_ALLOWED_STATUSES, DEFAULT_CHAR_CAP_CONFLICT_NOTE,
    DEFAULT_CHAR_CAP_DELTA_REASON, DEFAULT_CHAR_CAP_NODE_SUMMARY, DEFAULT_CHAR_CAP_PROPERTY_STRING,
    DEFAULT_EVIDENCE_TIERS, DEFAULT_NODE_TYPES,
};

/// Explicit UTC timestamp bundle for deterministic / WASM-compatible Delta Draft preview.
#[derive(Debug, Clone)]
pub struct DeltaPreviewTimestamps {
    pub iso_now: String,
    pub file_ts: String,
    pub today_date: String,
}

impl DeltaPreviewTimestamps {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn now_utc() -> Self {
        let now = Utc::now();
        Self {
            iso_now: now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            file_ts: now.format("%Y%m%dT%H%M%SZ").to_string(),
            today_date: now.format("%Y-%m-%d").to_string(),
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn now_utc() -> Self {
        Self {
            iso_now: "1970-01-01T00:00:00Z".to_string(),
            file_ts: "19700101T000000Z".to_string(),
            today_date: "1970-01-01".to_string(),
        }
    }
}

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

fn validate_confidence(val: Option<&Value>, idx: usize, errors: &mut Vec<Value>) {
    match val {
        Some(Value::Number(n)) => {
            if let Some(f) = n.as_f64() {
                if !(0.0..=1.0).contains(&f) {
                    errors.push(json!({
                        "index": idx,
                        "field": "data.confidence",
                        "message": format!("confidence {f} out of range [0.0, 1.0]"),
                    }));
                }
            } else {
                errors.push(json!({
                    "index": idx,
                    "field": "data.confidence",
                    "message": "confidence must be a number in [0.0, 1.0]",
                }));
            }
        }
        _ => {
            errors.push(json!({
                "index": idx,
                "field": "data.confidence",
                "message": "confidence must be a number in [0.0, 1.0]",
            }));
        }
    }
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

pub fn validate_and_preview_delta_with_state(
    draft: &DeltaDraftRequest,
    schema: Option<&Map<String, Value>>,
    canonical_state: Option<&GraphState>,
    existing_deltas: &[ParsedDeltaFile],
) -> Value {
    let ts = DeltaPreviewTimestamps::now_utc();
    validate_and_preview_delta_at(draft, schema, canonical_state, existing_deltas, &ts)
}

pub fn validate_and_preview_delta_at(
    draft: &DeltaDraftRequest,
    schema: Option<&Map<String, Value>>,
    canonical_state: Option<&GraphState>,
    existing_deltas: &[ParsedDeltaFile],
    timestamps: &DeltaPreviewTimestamps,
) -> Value {
    let cap_node = cap_from_schema(schema, "node_summary", DEFAULT_CHAR_CAP_NODE_SUMMARY);
    let cap_prop = cap_from_schema(schema, "property_string", DEFAULT_CHAR_CAP_PROPERTY_STRING);
    let cap_conf = cap_from_schema(schema, "conflict_note", DEFAULT_CHAR_CAP_CONFLICT_NOTE);
    let cap_delta = cap_from_schema(schema, "delta_reason", DEFAULT_CHAR_CAP_DELTA_REASON);

    let node_types: HashSet<String> = schema
        .and_then(|s| s.get("node_types"))
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_else(|| DEFAULT_NODE_TYPES.iter().map(|s| (*s).to_string()).collect());

    let symmetric_rels = symmetric_rels_from_schema(schema);
    let allowed_edge_types: HashSet<String> = schema
        .and_then(|s| s.get("edge_types"))
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .or_else(|| {
            schema
                .and_then(|s| s.get("edge_directionality"))
                .and_then(|v| v.as_object())
                .map(|m| m.keys().cloned().collect())
        })
        .unwrap_or_default();

    let iso_now = timestamps.iso_now.clone();
    let file_ts = timestamps.file_ts.clone();
    let today_date = timestamps.today_date.clone();

    let mut errors: Vec<Value> = Vec::new();
    let mut warnings: Vec<Value> = Vec::new();

    let target_graph = draft.target_graph.trim();
    if target_graph.is_empty() {
        errors.push(json!({"index": -1, "field": "target_graph", "message": "target_graph is required"}));
    } else if !slug_re().is_match(target_graph) {
        errors.push(json!({"index": -1, "field": "target_graph", "message": "target_graph must be a valid snake_case slug"}));
    }

    let summary_trim = draft.summary.trim();
    if summary_trim.is_empty() {
        errors.push(json!({"index": -1, "field": "summary", "message": "_delta_meta.summary is required"}));
    } else if draft.summary.chars().count() > cap_node {
        warnings.push(json!({
            "index": -1,
            "field": "summary",
            "message": format!("_delta_meta.summary exceeds {cap_node} chars ({})", draft.summary.chars().count()),
        }));
    }
    if has_cross_record_alias(&draft.summary) {
        errors.push(json!({
            "index": -1,
            "field": "summary",
            "message": "_delta_meta.summary contains forbidden cross-record '::' alias",
        }));
    }

    if draft.ops.is_empty() {
        errors.push(json!({"index": -1, "field": "ops", "message": "At least one delta operation is required"}));
    }

    let schema_ver = schema
        .and_then(|s| s.get("schema_version"))
        .and_then(|v| v.as_str())
        .unwrap_or("1.1.1");
    let source_chat = if draft.source_chat.trim().is_empty() {
        "knowgraph-app:delta-studio"
    } else {
        draft.source_chat.trim()
    };

    let mut delta_meta = Map::new();
    delta_meta.insert("record_type".to_string(), json!("_delta_meta"));
    delta_meta.insert("schema_version".to_string(), json!(schema_ver));
    delta_meta.insert("target_graph".to_string(), json!(target_graph));
    delta_meta.insert("created_at".to_string(), json!(iso_now));
    delta_meta.insert("actor".to_string(), json!(draft.actor));
    delta_meta.insert("source_chat".to_string(), json!(source_chat));
    delta_meta.insert("summary".to_string(), json!(summary_trim));

    let mut normalized_ops: Vec<Map<String, Value>> = Vec::new();
    for (idx, raw_op) in draft.ops.iter().enumerate() {
        let Some(op_obj) = raw_op.as_object() else {
            errors.push(json!({"index": idx, "field": "op", "message": "Invalid op object"}));
            continue;
        };
        let op_name = op_obj
            .get("op")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let mut target_id = op_obj
            .get("target_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let reason = op_obj
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let source = op_obj
            .get("source")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("knowgraph-app:delta-studio")
            .to_string();
        let ts = op_obj
            .get("ts")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&iso_now)
            .to_string();
        let mut data = match op_obj.get("data") {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        };

        if !DEFAULT_ALLOWED_DELTA_OPS.contains(&op_name.as_str()) {
            errors.push(json!({"index": idx, "field": "op", "message": format!("Invalid op '{op_name}'")}));
            continue;
        }
        if target_id.is_empty() && op_name != "add_edge" {
            errors.push(json!({"index": idx, "field": "target_id", "message": "target_id is required"}));
        }
        if reason.is_empty() {
            errors.push(json!({"index": idx, "field": "reason", "message": "reason is required"}));
        } else if reason.chars().count() > cap_delta {
            warnings.push(json!({
                "index": idx,
                "field": "reason",
                "message": format!("reason exceeds {cap_delta} chars ({})", reason.chars().count()),
            }));
        }
        if has_cross_record_alias(&reason) {
            errors.push(json!({"index": idx, "field": "reason", "message": "reason contains forbidden '::' alias"}));
        }

        match op_name.as_str() {
            "add_node" => {
                data.entry("record_type".to_string()).or_insert_with(|| json!("node"));
                data.entry("id".to_string()).or_insert_with(|| json!(target_id));
                data.entry("aliases".to_string()).or_insert_with(|| json!([]));
                data.entry("properties".to_string()).or_insert_with(|| json!({}));
                data.entry("source".to_string()).or_insert_with(|| json!(source));
                data.entry("confidence".to_string()).or_insert_with(|| json!(0.9));
                data.entry("evidence_tier".to_string()).or_insert_with(|| json!("user_assertion"));
                data.entry("valid_from".to_string()).or_insert_with(|| json!(today_date));
                data.entry("valid_to".to_string()).or_insert(Value::Null);
                data.entry("recorded_at".to_string()).or_insert_with(|| json!(ts));
                data.entry("updated_at".to_string()).or_insert_with(|| json!(ts));
                data.entry("status".to_string()).or_insert_with(|| json!("active"));

                let nid_str = data.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if !node_id_re().is_match(nid_str) {
                    errors.push(json!({"index": idx, "field": "target_id", "message": "Node ID must match <type>:<snake_case>"}));
                }
                let ntype = data.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if !node_types.contains(ntype) {
                    errors.push(json!({"index": idx, "field": "data.type", "message": format!("Unknown node type '{ntype}'")}));
                } else if !target_id.is_empty() && !target_id.starts_with(&format!("{ntype}:")) {
                    warnings.push(json!({"index": idx, "field": "target_id", "message": format!("Node ID prefix should start with '{ntype}:'")}));
                }
                if data.get("label").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
                    errors.push(json!({"index": idx, "field": "data.label", "message": "Node label is required"}));
                }
                let nsum = data.get("summary").and_then(|v| v.as_str()).unwrap_or("").trim();
                if nsum.is_empty() {
                    errors.push(json!({"index": idx, "field": "data.summary", "message": "Node summary is required"}));
                } else if nsum.chars().count() > cap_node {
                    warnings.push(json!({
                        "index": idx,
                        "field": "data.summary",
                        "message": format!("Node summary exceeds {cap_node} chars ({})", nsum.chars().count()),
                    }));
                }
                validate_confidence(data.get("confidence"), idx, &mut errors);
                if !data
                    .get("evidence_tier")
                    .and_then(|v| v.as_str())
                    .map(|s| DEFAULT_EVIDENCE_TIERS.contains(&s))
                    .unwrap_or(false)
                {
                    errors.push(json!({"index": idx, "field": "data.evidence_tier", "message": "Invalid evidence_tier"}));
                }
                if !data
                    .get("status")
                    .and_then(|v| v.as_str())
                    .map(|s| DEFAULT_ALLOWED_STATUSES.contains(&s))
                    .unwrap_or(false)
                {
                    errors.push(json!({"index": idx, "field": "data.status", "message": "Invalid status"}));
                }
            }
            "update_node" => {
                if data.is_empty() {
                    errors.push(json!({"index": idx, "field": "data", "message": "update_node requires a non-empty data payload"}));
                }
                if let Some(conf) = data.get("confidence") {
                    if !conf.is_null() {
                        validate_confidence(Some(conf), idx, &mut errors);
                    }
                }
            }
            "add_edge" => {
                data.entry("record_type".to_string()).or_insert_with(|| json!("edge"));
                data.entry("polarity".to_string()).or_insert_with(|| json!("asserted"));
                data.entry("properties".to_string()).or_insert_with(|| json!({}));
                data.entry("source".to_string()).or_insert_with(|| json!(source));
                data.entry("confidence".to_string()).or_insert_with(|| json!(0.85));
                data.entry("evidence_tier".to_string()).or_insert_with(|| json!("user_assertion"));
                data.entry("valid_from".to_string()).or_insert_with(|| json!(today_date));
                data.entry("valid_to".to_string()).or_insert(Value::Null);
                data.entry("recorded_at".to_string()).or_insert_with(|| json!(ts));
                data.entry("updated_at".to_string()).or_insert_with(|| json!(ts));
                data.entry("status".to_string()).or_insert_with(|| json!("active"));
                data.entry("superseded_by".to_string()).or_insert(Value::Null);

                let mut src = data.get("src").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                let mut dst = data.get("dst").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                let rel = data.get("rel").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                if src.is_empty() || dst.is_empty() {
                    errors.push(json!({"index": idx, "field": "data.src/dst", "message": "Edge src and dst are required"}));
                }
                if !allowed_edge_types.is_empty() && !allowed_edge_types.contains(&rel) {
                    errors.push(json!({"index": idx, "field": "data.rel", "message": format!("Unknown edge rel '{rel}'")}));
                }
                if symmetric_rels.contains(&rel) && !src.is_empty() && !dst.is_empty() && src > dst {
                    if draft.auto_canonicalize_symmetric {
                        let old_src = src.clone();
                        let old_dst = dst.clone();
                        std::mem::swap(&mut src, &mut dst);
                        data.insert("src".to_string(), json!(src));
                        data.insert("dst".to_string(), json!(dst));
                        let old_prefix = format!("edge:{old_src}__{rel}__{old_dst}__");
                        let new_prefix = format!("edge:{src}__{rel}__{dst}__");
                        if let Some(rest) = target_id.strip_prefix(&old_prefix) {
                            target_id = format!("{new_prefix}{rest}");
                        }
                        warnings.push(json!({
                            "index": idx,
                            "field": "data.src/dst",
                            "message": format!("Auto-canonicalized symmetric edge ({rel}) to src < dst: {src} <-> {dst}"),
                        }));
                    } else {
                        errors.push(json!({
                            "index": idx,
                            "field": "data.src/dst",
                            "message": format!("Symmetric edge ({rel}) violates src < dst"),
                        }));
                    }
                }
                if target_id.is_empty() && !src.is_empty() && !rel.is_empty() && !dst.is_empty() {
                    target_id = format!("edge:{src}__{rel}__{dst}__{today_date}");
                }
                data.insert("id".to_string(), json!(target_id));
                if !target_id.is_empty() && !edge_id_re().is_match(&target_id) {
                    warnings.push(json!({
                        "index": idx,
                        "field": "target_id",
                        "message": "Edge ID should follow edge:<src>__<rel>__<dst>__<YYYY-MM-DD>",
                    }));
                }
                validate_confidence(data.get("confidence"), idx, &mut errors);
                if !data
                    .get("evidence_tier")
                    .and_then(|v| v.as_str())
                    .map(|s| DEFAULT_EVIDENCE_TIERS.contains(&s))
                    .unwrap_or(false)
                {
                    errors.push(json!({"index": idx, "field": "data.evidence_tier", "message": "Invalid evidence_tier"}));
                }
                if !data
                    .get("status")
                    .and_then(|v| v.as_str())
                    .map(|s| DEFAULT_ALLOWED_STATUSES.contains(&s))
                    .unwrap_or(false)
                {
                    errors.push(json!({"index": idx, "field": "data.status", "message": "Invalid status"}));
                }
                if !data
                    .get("polarity")
                    .and_then(|v| v.as_str())
                    .map(|s| DEFAULT_ALLOWED_POLARITY.contains(&s))
                    .unwrap_or(false)
                {
                    errors.push(json!({"index": idx, "field": "data.polarity", "message": "Invalid polarity"}));
                }
                if rel == "related_to" {
                    let detail = data
                        .get("properties")
                        .and_then(|p| p.get("relation_detail"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if detail.is_empty() {
                        errors.push(json!({
                            "index": idx,
                            "field": "data.properties.relation_detail",
                            "message": "related_to edges require properties.relation_detail",
                        }));
                    }
                }
            }
            "update_edge" => {
                if data.is_empty() {
                    errors.push(json!({"index": idx, "field": "data", "message": "update_edge requires a non-empty data payload"}));
                }
                if let Some(conf) = data.get("confidence") {
                    if !conf.is_null() {
                        validate_confidence(Some(conf), idx, &mut errors);
                    }
                }
                if let Some(st) = data.get("status").and_then(|v| v.as_str()) {
                    if !DEFAULT_ALLOWED_STATUSES.contains(&st) {
                        errors.push(json!({"index": idx, "field": "data.status", "message": "Invalid status"}));
                    }
                }
                if let Some(pol) = data.get("polarity").and_then(|v| v.as_str()) {
                    if !DEFAULT_ALLOWED_POLARITY.contains(&pol) {
                        errors.push(json!({"index": idx, "field": "data.polarity", "message": "Invalid polarity"}));
                    }
                }
                if let Some(tier) = data.get("evidence_tier").and_then(|v| v.as_str()) {
                    if !DEFAULT_EVIDENCE_TIERS.contains(&tier) {
                        errors.push(json!({"index": idx, "field": "data.evidence_tier", "message": "Invalid evidence_tier"}));
                    }
                }
            }
            "supersede_edge" => {
                let new_eid = data.get("new_edge_id").and_then(|v| v.as_str()).unwrap_or("").trim();
                if new_eid.is_empty() {
                    errors.push(json!({"index": idx, "field": "data.new_edge_id", "message": "supersede_edge requires data.new_edge_id"}));
                } else if !edge_id_re().is_match(new_eid) {
                    warnings.push(json!({
                        "index": idx,
                        "field": "data.new_edge_id",
                        "message": "data.new_edge_id should follow edge:<src>__<rel>__<dst>__<YYYY-MM-DD>",
                    }));
                }
            }
            "flag_conflict" => {
                data.entry("record_type".to_string()).or_insert_with(|| json!("conflict"));
                data.entry("id".to_string()).or_insert_with(|| json!(target_id));
                data.entry("status".to_string()).or_insert_with(|| json!("open"));
                data.entry("source".to_string()).or_insert_with(|| json!(source));
                data.entry("created_at".to_string()).or_insert_with(|| json!(ts));
                data.entry("resolved_at".to_string()).or_insert(Value::Null);
                data.entry("resolution_note".to_string()).or_insert(Value::Null);
                data.entry("resolved_by".to_string()).or_insert(Value::Null);

                if !target_id.is_empty() && !conflict_id_re().is_match(&target_id) {
                    errors.push(json!({"index": idx, "field": "target_id", "message": "Conflict ID must match conflict:<snake_case>"}));
                }
                if !data
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .map(|s| DEFAULT_ALLOWED_CONFLICT_KINDS.contains(&s))
                    .unwrap_or(false)
                {
                    errors.push(json!({"index": idx, "field": "data.kind", "message": "Invalid conflict kind"}));
                }
                let has_refs = data
                    .get("refs")
                    .and_then(|v| v.as_array())
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                if !has_refs {
                    errors.push(json!({"index": idx, "field": "data.refs", "message": "Conflict refs list is required"}));
                }
                let cnote = data.get("note").and_then(|v| v.as_str()).unwrap_or("").trim();
                if cnote.is_empty() {
                    errors.push(json!({"index": idx, "field": "data.note", "message": "Conflict note is required"}));
                } else if cnote.chars().count() > cap_conf {
                    warnings.push(json!({
                        "index": idx,
                        "field": "data.note",
                        "message": format!("Conflict note exceeds {cap_conf} chars ({})", cnote.chars().count()),
                    }));
                }
            }
            "resolve_conflict" => {
                let st = data
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("resolved")
                    .to_string();
                if !DEFAULT_ALLOWED_CONFLICT_STATUSES.contains(&st.as_str()) || st == "open" {
                    errors.push(json!({"index": idx, "field": "data.status", "message": "resolve_conflict status must be resolved|dismissed"}));
                }
                data.insert("status".to_string(), json!(st));
            }
            _ => {}
        }

        let mut strs = Vec::new();
        walk_strings(&Value::Object(data.clone()), "data", &mut strs);
        for (ppath, val) in strs {
            if has_cross_record_alias(&val) {
                errors.push(json!({"index": idx, "field": ppath, "message": format!("{ppath} contains forbidden '::' alias")}));
            }
            if ppath.starts_with("data.properties.") && val.chars().count() > cap_prop {
                warnings.push(json!({
                    "index": idx,
                    "field": ppath,
                    "message": format!("{ppath} exceeds {cap_prop} chars ({})", val.chars().count()),
                }));
            }
        }

        let mut norm = Map::new();
        norm.insert("record_type".to_string(), json!("delta"));
        norm.insert("op".to_string(), json!(op_name));
        norm.insert("target_id".to_string(), json!(target_id));
        norm.insert("data".to_string(), Value::Object(data));
        norm.insert("reason".to_string(), json!(reason));
        norm.insert("source".to_string(), json!(source));
        norm.insert("ts".to_string(), json!(ts));
        normalized_ops.push(norm);
    }

    let suggested_filename = format!("{target_graph}__{file_ts}__{}.jsonl", draft.actor);
    let mut jsonl_lines = Vec::with_capacity(1 + normalized_ops.len());
    jsonl_lines.push(serde_json::to_string(&delta_meta).unwrap_or_default());
    for op in &normalized_ops {
        jsonl_lines.push(serde_json::to_string(op).unwrap_or_default());
    }
    let compiled_jsonl = format!("{}\n", jsonl_lines.join("\n"));

    // In-memory dry-run fold
    let dry_run = if !target_graph.is_empty() && slug_re().is_match(target_graph) {
        let canonical = match canonical_state {
            Some(c) => c.clone(),
            None => build_canonical_state(None, target_graph),
        };
        let before_state = fold_graph_with_deltas(&canonical, existing_deltas, schema, None);

        let draft_delta_file = ParsedDeltaFile {
            slug: target_graph.to_string(),
            filename: suggested_filename.clone(),
            relpath: format!("deltas/{suggested_filename}"),
            size_bytes: compiled_jsonl.len(),
            meta: Some(ParsedRecord {
                line_no: 1,
                data: delta_meta,
            }),
            ops: normalized_ops
                .into_iter()
                .enumerate()
                .map(|(i, data)| ParsedRecord {
                    line_no: i + 2,
                    data,
                })
                .collect(),
            parse_errors: Vec::new(),
        };

        let mut all_deltas = existing_deltas.to_vec();
        all_deltas.push(draft_delta_file);
        let after_state = fold_graph_with_deltas(&canonical, &all_deltas, schema, None);
        let op_outcomes: Vec<Value> = after_state
            .processed_deltas
            .last()
            .map(|pd| {
                pd.ops
                    .iter()
                    .map(|o| {
                        json!({
                            "line": o.line,
                            "op": o.op,
                            "target_id": o.target_id,
                            "outcome": o.outcome,
                            "collision_id": o.collision_id,
                            "diff_summary": o.diff_summary,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut added_ids: Vec<String> = Vec::new();
        let mut updated_ids: Vec<String> = Vec::new();
        for (id, rec) in &after_state.nodes {
            match before_state.nodes.get(id) {
                None => added_ids.push(id.clone()),
                Some(prev) if prev.data != rec.data => updated_ids.push(id.clone()),
                _ => {}
            }
        }
        for (id, rec) in &after_state.edges {
            match before_state.edges.get(id) {
                None => added_ids.push(id.clone()),
                Some(prev) if prev.data != rec.data => updated_ids.push(id.clone()),
                _ => {}
            }
        }
        let mut conflict_set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for (cid, crec) in &after_state.conflicts {
            if !before_state.conflicts.contains_key(cid) {
                conflict_set.insert(cid.clone());
                if let Some(refs) = crec.data.get("refs").and_then(|v| v.as_array()) {
                    for r in refs {
                        if let Some(s) = r.as_str() {
                            if !s.is_empty() {
                                conflict_set.insert(s.to_string());
                            }
                        }
                    }
                }
            }
        }
        for o in &op_outcomes {
            if o.get("outcome").and_then(|v| v.as_str()) == Some("collision") {
                if let Some(tid) = o.get("target_id").and_then(|v| v.as_str()) {
                    if !tid.is_empty() {
                        conflict_set.insert(tid.to_string());
                    }
                }
            }
        }
        added_ids.sort();
        updated_ids.sort();
        let conflict_ids: Vec<String> = conflict_set.into_iter().collect();

        let preview_obj = json!({
            "added_ids": added_ids,
            "updated_ids": updated_ids,
            "conflict_ids": conflict_ids,
        });

        (
            json!({
                "before": {
                    "nodes": before_state.nodes.len(),
                    "edges": before_state.edges.len(),
                    "conflicts": before_state.conflicts.len(),
                },
                "after": {
                    "nodes": after_state.nodes.len(),
                    "edges": after_state.edges.len(),
                    "conflicts": after_state.conflicts.len(),
                },
                "op_outcomes": op_outcomes,
            }),
            preview_obj,
        )
    } else {
        (Value::Null, Value::Null)
    };

    let (dry_run, preview) = dry_run;

    json!({
        "valid": errors.is_empty(),
        "suggested_filename": suggested_filename,
        "suggested_relpath": format!("deltas/{suggested_filename}"),
        "errors": errors,
        "warnings": warnings,
        "compiled_jsonl": compiled_jsonl,
        "dry_run": dry_run,
        "preview": preview,
    })
}
