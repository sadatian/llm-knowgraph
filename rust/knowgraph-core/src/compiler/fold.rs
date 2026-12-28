//! Deterministic Section 6 delta fold engine (read-only in-memory materialization).

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::compiler::loader::{ParsedDeltaFile, ParsedGraphFile};
use crate::models::default_symmetric_edge_types;

const SET_UNION_ARRAY_KEYS: &[&str] = &["aliases", "tags", "xrefs"];

#[derive(Debug, Clone)]
pub struct MaterializedRecord {
    pub record_type: String, // "_meta" | "node" | "edge" | "conflict"
    pub record_id: String,
    pub data: Map<String, Value>,
    pub origin_file: String,
    pub origin_line: usize,
    pub delta_state: String, // "base" | "added" | "updated" | "status_changed"
    pub lineage: Vec<Value>,
}

#[derive(Debug, Clone)]
pub struct DeltaOpLog {
    pub line: usize,
    pub op: String,
    pub target_id: String,
    pub outcome: String, // "applied" | "noop_duplicate" | "collision" | "missing_target" | "invalid"
    pub reason: String,
    pub source: String,
    pub ts: String,
    pub data: Map<String, Value>,
    pub collision_id: Option<String>,
    pub diff_summary: Vec<String>,
}

impl DeltaOpLog {
    pub fn to_json(&self) -> Value {
        json!({
            "line": self.line,
            "op": self.op,
            "target_id": self.target_id,
            "outcome": self.outcome,
            "reason": self.reason,
            "source": self.source,
            "ts": self.ts,
            "data": Value::Object(self.data.clone()),
            "collision_id": self.collision_id,
            "diff_summary": self.diff_summary,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ProcessedDelta {
    pub delta_seq: usize,
    pub filename: String,
    pub relpath: String,
    pub meta: Map<String, Value>,
    pub meta_missing: bool,
    pub meta_line: usize,
    pub ops: Vec<DeltaOpLog>,
}

impl ProcessedDelta {
    pub fn to_json(&self) -> Value {
        json!({
            "delta_seq": self.delta_seq,
            "filename": self.filename,
            "meta": Value::Object(self.meta.clone()),
            "ops": self.ops.iter().map(|o| o.to_json()).collect::<Vec<_>>(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct GraphState {
    pub slug: String,
    pub mode: String, // "canonical" | "folded"
    pub meta: MaterializedRecord,
    pub nodes: BTreeMap<String, MaterializedRecord>,
    pub edges: BTreeMap<String, MaterializedRecord>,
    pub conflicts: BTreeMap<String, MaterializedRecord>,
    pub processed_deltas: Vec<ProcessedDelta>,
    pub duplicate_base_ids: Vec<(String, String, usize, String)>, // (record_type, id, line_no, origin_file)
    pub other_records: Vec<(String, usize, String)>, // (record_type, line_no, origin_file)
}

pub fn symmetric_rels_from_schema(schema: Option<&Map<String, Value>>) -> HashSet<String> {
    let Some(s) = schema else {
        return default_symmetric_edge_types();
    };
    let Some(Value::Object(edge_dir)) = s.get("edge_directionality") else {
        return default_symmetric_edge_types();
    };
    edge_dir
        .iter()
        .filter_map(|(rel, spec)| {
            if spec.get("dir").and_then(|v| v.as_str()) == Some("symmetric") {
                Some(rel.clone())
            } else {
                None
            }
        })
        .collect()
}

pub fn canonicalize_symmetric_edge(
    edge: &mut Map<String, Value>,
    symmetric_rels: &HashSet<String>,
) -> bool {
    let rel = edge.get("rel").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let src = edge.get("src").and_then(|v| v.as_str()).map(|s| s.to_string());
    let dst = edge.get("dst").and_then(|v| v.as_str()).map(|s| s.to_string());
    if symmetric_rels.contains(&rel) {
        if let (Some(old_src), Some(old_dst)) = (src, dst) {
            if old_src > old_dst {
                edge.insert("src".to_string(), Value::String(old_dst.clone()));
                edge.insert("dst".to_string(), Value::String(old_src.clone()));
                // P1-2 / S3: Rewrite reversed <src>__<rel>__<dst> inside edge.id when it matches.
                if let Some(Value::String(cur_id)) = edge.get("id").cloned() {
                    let old_mid = format!("edge:{old_src}__{rel}__{old_dst}__");
                    let new_mid = format!("edge:{old_dst}__{rel}__{old_src}__");
                    if let Some(rest) = cur_id.strip_prefix(&old_mid) {
                        edge.insert("id".to_string(), Value::String(format!("{new_mid}{rest}")));
                    }
                }
                return true;
            }
        }
    }
    false
}

fn canonical_json_str(v: &Value) -> String {
    // serde_json::Map uses BTreeMap by default (unless preserve_order is enabled),
    // so keys are deterministically sorted.
    serde_json::to_string(v).unwrap_or_default()
}

fn records_equivalent(a: &Map<String, Value>, b: &Map<String, Value>) -> bool {
    let mut clean_a = Map::new();
    for (k, v) in a {
        if k != "updated_at" && k != "recorded_at" {
            clean_a.insert(k.clone(), v.clone());
        }
    }
    let mut clean_b = Map::new();
    for (k, v) in b {
        if k != "updated_at" && k != "recorded_at" {
            clean_b.insert(k.clone(), v.clone());
        }
    }
    canonical_json_str(&Value::Object(clean_a)) == canonical_json_str(&Value::Object(clean_b))
}

fn make_collision_id(slug: &str, target_id: &str, suffix: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{slug}:{target_id}:{suffix}").as_bytes());
    let digest = &hex::encode(hasher.finalize())[..10];
    let safe: String = target_id
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .take(36)
        .collect();
    format!("conflict:delta_collision_{safe}_{digest}")
}

fn set_union_list(existing: &[Value], incoming: &[Value]) -> Vec<Value> {
    let mut out = existing.to_vec();
    let mut seen: HashSet<String> = out.iter().map(canonical_json_str).collect();
    for item in incoming {
        let key = canonical_json_str(item);
        if seen.insert(key) {
            out.push(item.clone());
        }
    }
    out
}

fn date_from_iso(ts: &str) -> String {
    if ts.len() >= 10
        && ts.is_char_boundary(10)
        && ts.as_bytes()[4] == b'-'
        && ts.as_bytes()[7] == b'-'
    {
        ts[..10].to_string()
    } else {
        ts.to_string()
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[allow(clippy::too_many_arguments)]
fn deep_merge_properties(
    target: &mut Map<String, Value>,
    patch: &Map<String, Value>,
    prefix: &str,
    delta_filename: &str,
    ts: &str,
    prior_writes: &mut HashMap<String, (Value, String, String)>,
    collisions: &mut Vec<(String, Value, String, Value, String)>,
    diffs: &mut Vec<String>,
) {
    for (key, val) in patch {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };

        if val.is_null() {
            if target.remove(key).is_some() {
                diffs.push(format!("del {path}"));
            }
            // P1-4: Clearing prior tracking prevents false delta_collision after explicit null delete.
            prior_writes.remove(&path);
            continue;
        }

        if let Value::Object(patch_obj) = val {
            if let Some(Value::Object(target_obj)) = target.get_mut(key) {
                deep_merge_properties(
                    target_obj,
                    patch_obj,
                    &path,
                    delta_filename,
                    ts,
                    prior_writes,
                    collisions,
                    diffs,
                );
                continue;
            }
        }

        if SET_UNION_ARRAY_KEYS.contains(&key.as_str()) {
            if let Value::Array(incoming) = val {
                let existing_list = match target.get(key) {
                    Some(Value::Array(arr)) => arr.clone(),
                    _ => Vec::new(),
                };
                let merged = set_union_list(&existing_list, incoming);
                if merged != existing_list {
                    let added = merged.len().saturating_sub(existing_list.len());
                    target.insert(key.clone(), Value::Array(merged));
                    diffs.push(format!("union {path} (+{added})"));
                }
                continue;
            }
        }

        // P1-3 / S2: Keep latest by (delta.ts, delta_filename) on cross-delta leaf collision.
        let mut keep_incoming = true;
        if let Some((prev_val, prev_df, prev_ts)) = prior_writes.get(&path) {
            if prev_df != delta_filename && prev_val != val {
                collisions.push((
                    path.clone(),
                    prev_val.clone(),
                    prev_df.clone(),
                    val.clone(),
                    delta_filename.to_string(),
                ));
                if !prev_ts.is_empty() && ts < prev_ts.as_str() {
                    keep_incoming = false;
                }
            }
        }

        if keep_incoming {
            let old_val = target.get(key).cloned();
            target.insert(key.clone(), val.clone());
            prior_writes.insert(path.clone(), (val.clone(), delta_filename.to_string(), ts.to_string()));
            if old_val.as_ref() != Some(val) {
                diffs.push(format!("set {path}"));
            }
        }
    }
}

fn title_case_slug(slug: &str) -> String {
    slug.split('_')
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn build_canonical_state(parsed_graph: Option<&ParsedGraphFile>, slug: &str) -> GraphState {
    let meta_rec = if let Some(pg) = parsed_graph {
        if let Some(ref m) = pg.meta {
            MaterializedRecord {
                record_type: "_meta".to_string(),
                record_id: "_meta".to_string(),
                data: m.data.clone(),
                origin_file: pg.relpath.clone(),
                origin_line: m.line_no,
                delta_state: "base".to_string(),
                lineage: Vec::new(),
            }
        } else {
            default_meta_record(slug)
        }
    } else {
        default_meta_record(slug)
    };

    let mut state = GraphState {
        slug: slug.to_string(),
        mode: "canonical".to_string(),
        meta: meta_rec,
        nodes: BTreeMap::new(),
        edges: BTreeMap::new(),
        conflicts: BTreeMap::new(),
        processed_deltas: Vec::new(),
        duplicate_base_ids: Vec::new(),
        other_records: Vec::new(),
    };

    let Some(pg) = parsed_graph else {
        return state;
    };

    for n in &pg.nodes {
        let nid = n
            .data
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("__missing_id_line_{}", n.line_no));
        if state.nodes.contains_key(&nid) {
            state
                .duplicate_base_ids
                .push(("node".to_string(), nid.clone(), n.line_no, pg.relpath.clone()));
        }
        state.nodes.insert(
            nid.clone(),
            MaterializedRecord {
                record_type: "node".to_string(),
                record_id: nid,
                data: n.data.clone(),
                origin_file: pg.relpath.clone(),
                origin_line: n.line_no,
                delta_state: "base".to_string(),
                lineage: Vec::new(),
            },
        );
    }

    for e in &pg.edges {
        let eid = e
            .data
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("__missing_id_line_{}", e.line_no));
        if state.edges.contains_key(&eid) {
            state
                .duplicate_base_ids
                .push(("edge".to_string(), eid.clone(), e.line_no, pg.relpath.clone()));
        }
        state.edges.insert(
            eid.clone(),
            MaterializedRecord {
                record_type: "edge".to_string(),
                record_id: eid,
                data: e.data.clone(),
                origin_file: pg.relpath.clone(),
                origin_line: e.line_no,
                delta_state: "base".to_string(),
                lineage: Vec::new(),
            },
        );
    }

    for c in &pg.conflicts {
        let cid = c
            .data
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("__missing_id_line_{}", c.line_no));
        if state.conflicts.contains_key(&cid) {
            state
                .duplicate_base_ids
                .push(("conflict".to_string(), cid.clone(), c.line_no, pg.relpath.clone()));
        }
        state.conflicts.insert(
            cid.clone(),
            MaterializedRecord {
                record_type: "conflict".to_string(),
                record_id: cid,
                data: c.data.clone(),
                origin_file: pg.relpath.clone(),
                origin_line: c.line_no,
                delta_state: "base".to_string(),
                lineage: Vec::new(),
            },
        );
    }

    for other in &pg.other_records {
        let rt = other
            .data
            .get("record_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        state.other_records.push((rt, other.line_no, pg.relpath.clone()));
    }

    state
}

fn default_meta_record(slug: &str) -> MaterializedRecord {
    let mut data = Map::new();
    data.insert("record_type".to_string(), json!("_meta"));
    data.insert("schema_version".to_string(), json!("1.1.1"));
    data.insert("graph_id".to_string(), json!(slug));
    data.insert("title".to_string(), json!(title_case_slug(slug)));
    data.insert("domain".to_string(), json!(""));
    data.insert("summary".to_string(), json!(""));
    data.insert("node_count".to_string(), json!(0));
    data.insert("edge_count".to_string(), json!(0));
    data.insert("conflict_count".to_string(), json!(0));
    data.insert("open_questions".to_string(), json!([]));
    data.insert("created_at".to_string(), json!(""));
    data.insert("updated_at".to_string(), json!(""));
    data.insert("source_chats".to_string(), json!([]));
    data.insert("tags".to_string(), json!([]));
    MaterializedRecord {
        record_type: "_meta".to_string(),
        record_id: "_meta".to_string(),
        data,
        origin_file: format!("graphs/{slug}.jsonl"),
        origin_line: 0,
        delta_state: "base".to_string(),
        lineage: Vec::new(),
    }
}

pub fn fold_graph_with_deltas(
    canonical: &GraphState,
    deltas: &[ParsedDeltaFile],
    schema: Option<&Map<String, Value>>,
    up_to_delta: Option<usize>,
) -> GraphState {
    let symmetric_rels = symmetric_rels_from_schema(schema);
    let mut sorted_deltas = deltas.to_vec();
    sorted_deltas.sort_by_key(|d| d.sort_key());
    if let Some(limit) = up_to_delta {
        sorted_deltas.truncate(limit);
    }

    let mut folded = GraphState {
        slug: canonical.slug.clone(),
        mode: "folded".to_string(),
        meta: canonical.meta.clone(),
        nodes: canonical.nodes.clone(),
        edges: canonical.edges.clone(),
        conflicts: canonical.conflicts.clone(),
        processed_deltas: Vec::new(),
        duplicate_base_ids: canonical.duplicate_base_ids.clone(),
        other_records: canonical.other_records.clone(),
    };

    let mut node_delta_writes: HashMap<String, HashMap<String, (Value, String, String)>> =
        HashMap::new();
    let mut edge_delta_writes: HashMap<String, HashMap<String, (Value, String, String)>> =
        HashMap::new();
    let mut latest_ts = folded
        .meta
        .data
        .get("updated_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    for (idx, dfile) in sorted_deltas.iter().enumerate() {
        let seq = idx + 1;
        let (meta_missing, meta_line, dmeta): (bool, usize, Map<String, Value>) = match &dfile.meta {
            Some(m) => (false, m.line_no, m.data.clone()),
            None => {
                let mut m = Map::new();
                m.insert("record_type".to_string(), json!("_delta_meta"));
                m.insert("schema_version".to_string(), json!("1.2.0"));
                m.insert("target_graph".to_string(), json!(canonical.slug));
                m.insert("created_at".to_string(), json!(""));
                m.insert("actor".to_string(), json!("unknown"));
                m.insert("source_chat".to_string(), json!(""));
                m.insert("summary".to_string(), json!(""));
                (true, 0, m)
            }
        };

        if let Some(src_chat) = dmeta.get("source_chat").and_then(|v| v.as_str()) {
            if !src_chat.is_empty() {
                let chats = folded
                    .meta
                    .data
                    .entry("source_chats".to_string())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Value::Array(arr) = chats {
                    let val = Value::String(src_chat.to_string());
                    if !arr.contains(&val) {
                        arr.push(val);
                    }
                }
            }
        }

        let mut proc_delta = ProcessedDelta {
            delta_seq: seq,
            filename: dfile.filename.clone(),
            relpath: dfile.relpath.clone(),
            meta: dmeta.clone(),
            meta_missing,
            meta_line,
            ops: Vec::new(),
        };

        for op_rec in &dfile.ops {
            let raw_op = &op_rec.data;
            let op = raw_op
                .get("op")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let target_id = raw_op
                .get("target_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let payload = match raw_op.get("data") {
                Some(Value::Object(m)) => m.clone(),
                _ => Map::new(),
            };
            let reason = raw_op
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let source = raw_op
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let ts = raw_op
                .get("ts")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| dmeta.get("created_at").and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_string();
            if !ts.is_empty() && ts > latest_ts {
                latest_ts = ts.clone();
            }

            let mut log = DeltaOpLog {
                line: op_rec.line_no,
                op: op.clone(),
                target_id: target_id.clone(),
                outcome: "applied".to_string(),
                reason: reason.clone(),
                source: source.clone(),
                ts: ts.clone(),
                data: payload.clone(),
                collision_id: None,
                diff_summary: Vec::new(),
            };

            let make_lineage = |outcome: &str, extra: Option<(&str, Value)>| -> Value {
                let mut m = Map::new();
                m.insert("delta_seq".to_string(), json!(seq));
                m.insert("delta_file".to_string(), json!(dfile.filename));
                m.insert("line".to_string(), json!(op_rec.line_no));
                m.insert("op".to_string(), json!(op));
                m.insert("reason".to_string(), json!(reason));
                m.insert("source".to_string(), json!(source));
                m.insert("ts".to_string(), json!(ts));
                m.insert("outcome".to_string(), json!(outcome));
                if let Some((k, v)) = extra {
                    m.insert(k.to_string(), v);
                }
                Value::Object(m)
            };

            match op.as_str() {
                "add_node" => {
                    let mut node_obj = payload.clone();
                    node_obj
                        .entry("record_type".to_string())
                        .or_insert_with(|| json!("node"));
                    node_obj
                        .entry("id".to_string())
                        .or_insert_with(|| json!(target_id));
                    let nid = node_obj
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&target_id)
                        .to_string();

                    if !folded.nodes.contains_key(&nid) {
                        folded.nodes.insert(
                            nid.clone(),
                            MaterializedRecord {
                                record_type: "node".to_string(),
                                record_id: nid.clone(),
                                data: node_obj,
                                origin_file: dfile.relpath.clone(),
                                origin_line: op_rec.line_no,
                                delta_state: "added".to_string(),
                                lineage: vec![make_lineage("applied", None)],
                            },
                        );
                        log.diff_summary.push(format!("added node {nid}"));
                    } else if records_equivalent(&folded.nodes[&nid].data, &node_obj) {
                        log.outcome = "noop_duplicate".to_string();
                        folded
                            .nodes
                            .get_mut(&nid)
                            .unwrap()
                            .lineage
                            .push(make_lineage("noop_duplicate", None));
                    } else {
                        let cid = make_collision_id(
                            &canonical.slug,
                            &nid,
                            &format!("add_node_{seq}_{}", op_rec.line_no),
                        );
                        log.outcome = "collision".to_string();
                        log.collision_id = Some(cid.clone());
                        folded.nodes.get_mut(&nid).unwrap().lineage.push(make_lineage(
                            "collision",
                            Some(("collision_id", json!(cid))),
                        ));
                        let note = truncate_chars(
                            &format!(
                                "add_node collision on {nid} in {}:{}; existing node retained",
                                dfile.filename, op_rec.line_no
                            ),
                            240,
                        );
                        let src_eff = if source.is_empty() {
                            dfile.filename.clone()
                        } else {
                            source.clone()
                        };
                        folded.conflicts.insert(
                            cid.clone(),
                            synthetic_collision_record(
                                &cid,
                                vec![nid],
                                note,
                                src_eff,
                                ts.clone(),
                                dfile.relpath.clone(),
                                op_rec.line_no,
                                make_lineage("synthetic_collision", None),
                            ),
                        );
                    }
                }

                "update_node" => {
                    if let Some(existing) = folded.nodes.get_mut(&target_id) {
                        let prior_writes = node_delta_writes.entry(target_id.clone()).or_default();
                        let mut collisions: Vec<(String, Value, String, Value, String)> = Vec::new();
                        let mut diffs: Vec<String> = Vec::new();
                        let node_data = &mut existing.data;

                        for (k, v) in &payload {
                            if k == "properties" {
                                if let Value::Object(patch_props) = v {
                                    if !matches!(node_data.get("properties"), Some(Value::Object(_))) {
                                        node_data.insert("properties".to_string(), Value::Object(Map::new()));
                                    }
                                    if let Some(Value::Object(props)) = node_data.get_mut("properties") {
                                        deep_merge_properties(
                                            props,
                                            patch_props,
                                            "properties",
                                            &dfile.filename,
                                            &ts,
                                            prior_writes,
                                            &mut collisions,
                                            &mut diffs,
                                        );
                                    }
                                    continue;
                                }
                            }

                            if SET_UNION_ARRAY_KEYS.contains(&k.as_str()) {
                                if let Value::Array(incoming) = v {
                                    let cur_list = match node_data.get(k) {
                                        Some(Value::Array(arr)) => arr.clone(),
                                        _ => Vec::new(),
                                    };
                                    let merged = set_union_list(&cur_list, incoming);
                                    if merged != cur_list {
                                        let added = merged.len().saturating_sub(cur_list.len());
                                        node_data.insert(k.clone(), Value::Array(merged));
                                        diffs.push(format!("union {k} (+{added})"));
                                    }
                                    continue;
                                }
                            }

                            if v.is_null() {
                                if k == "valid_to" || k == "updated_at" {
                                    node_data.insert(k.clone(), Value::Null);
                                    diffs.push(format!("set {k}=null"));
                                } else if !matches!(
                                    k.as_str(),
                                    "id" | "record_type" | "type" | "label"
                                ) && node_data.remove(k).is_some()
                                {
                                    diffs.push(format!("del {k}"));
                                }
                                // P1-4: Clearing prior tracking prevents false delta_collision after null delete.
                                prior_writes.remove(k);
                                continue;
                            }

                            // P1-3 / S2: Keep latest by (delta.ts, delta_filename) on cross-delta leaf collision.
                            let mut keep_incoming = true;
                            if let Some((prev_val, prev_df, prev_ts)) = prior_writes.get(k) {
                                if prev_df != &dfile.filename && prev_val != v {
                                    collisions.push((
                                        k.clone(),
                                        prev_val.clone(),
                                        prev_df.clone(),
                                        v.clone(),
                                        dfile.filename.clone(),
                                    ));
                                    if !prev_ts.is_empty() && ts.as_str() < prev_ts.as_str() {
                                        keep_incoming = false;
                                    }
                                }
                            }
                            if keep_incoming {
                                let old_v = node_data.get(k).cloned();
                                node_data.insert(k.clone(), v.clone());
                                prior_writes.insert(
                                    k.clone(),
                                    (v.clone(), dfile.filename.clone(), ts.clone()),
                                );
                                if old_v.as_ref() != Some(v) {
                                    diffs.push(format!("set {k}"));
                                }
                            }
                        }

                        if !ts.is_empty() {
                            node_data.insert("updated_at".to_string(), json!(ts));
                        }
                        if existing.delta_state == "base" {
                            existing.delta_state = "updated".to_string();
                        }
                        log.diff_summary = diffs.clone();

                        if !collisions.is_empty() {
                            log.outcome = "collision".to_string();
                            let src_eff = if source.is_empty() {
                                dfile.filename.clone()
                            } else {
                                source.clone()
                            };
                            for (path, old_val, old_df, new_val, new_df) in collisions {
                                let cid = make_collision_id(
                                    &canonical.slug,
                                    &target_id,
                                    &format!("update_{path}_{seq}_{}", op_rec.line_no),
                                );
                                log.collision_id = Some(cid.clone());
                                let note = truncate_chars(
                                    &format!(
                                        "Uncompacted update_node collision on {target_id}.{path}: {old_df}={old_val} vs {new_df}={new_val}; kept latest ({ts})"
                                    ),
                                    240,
                                );
                                folded.conflicts.insert(
                                    cid.clone(),
                                    synthetic_collision_record(
                                        &cid,
                                        vec![target_id.clone()],
                                        note,
                                        src_eff.clone(),
                                        ts.clone(),
                                        dfile.relpath.clone(),
                                        op_rec.line_no,
                                        make_lineage("synthetic_collision", None),
                                    ),
                                );
                            }
                        }

                        existing
                            .lineage
                            .push(make_lineage(&log.outcome, Some(("diffs", json!(diffs)))));
                    } else {
                        log.outcome = "missing_target".to_string();
                    }
                }

                "add_edge" => {
                    let mut edge_obj = payload.clone();
                    edge_obj
                        .entry("record_type".to_string())
                        .or_insert_with(|| json!("edge"));
                    edge_obj
                        .entry("id".to_string())
                        .or_insert_with(|| json!(target_id));
                    let swapped = canonicalize_symmetric_edge(&mut edge_obj, &symmetric_rels);
                    let eid = edge_obj
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&target_id)
                        .to_string();

                    if !folded.edges.contains_key(&eid) {
                        folded.edges.insert(
                            eid.clone(),
                            MaterializedRecord {
                                record_type: "edge".to_string(),
                                record_id: eid.clone(),
                                data: edge_obj,
                                origin_file: dfile.relpath.clone(),
                                origin_line: op_rec.line_no,
                                delta_state: "added".to_string(),
                                lineage: vec![make_lineage(
                                    "applied",
                                    Some(("canonicalized_src_dst", json!(swapped))),
                                )],
                            },
                        );
                        log.diff_summary.push(if swapped {
                            format!("added edge {eid} (canonicalized src<dst)")
                        } else {
                            format!("added edge {eid}")
                        });
                    } else if records_equivalent(&folded.edges[&eid].data, &edge_obj) {
                        log.outcome = "noop_duplicate".to_string();
                        folded
                            .edges
                            .get_mut(&eid)
                            .unwrap()
                            .lineage
                            .push(make_lineage("noop_duplicate", None));
                    } else {
                        let cid = make_collision_id(
                            &canonical.slug,
                            &eid,
                            &format!("add_edge_{seq}_{}", op_rec.line_no),
                        );
                        log.outcome = "collision".to_string();
                        log.collision_id = Some(cid.clone());
                        folded.edges.get_mut(&eid).unwrap().lineage.push(make_lineage(
                            "collision",
                            Some(("collision_id", json!(cid))),
                        ));
                        let note = truncate_chars(
                            &format!(
                                "add_edge collision on {eid} in {}:{}; existing edge retained",
                                dfile.filename, op_rec.line_no
                            ),
                            240,
                        );
                        let src_eff = if source.is_empty() {
                            dfile.filename.clone()
                        } else {
                            source.clone()
                        };
                        folded.conflicts.insert(
                            cid.clone(),
                            synthetic_collision_record(
                                &cid,
                                vec![eid],
                                note,
                                src_eff,
                                ts.clone(),
                                dfile.relpath.clone(),
                                op_rec.line_no,
                                make_lineage("synthetic_collision", None),
                            ),
                        );
                    }
                }

                "update_edge" => {
                    if let Some(existing) = folded.edges.get_mut(&target_id) {
                        let prior_writes = edge_delta_writes.entry(target_id.clone()).or_default();
                        let mut collisions: Vec<(String, Value, String, Value, String)> = Vec::new();
                        let mut diffs: Vec<String> = Vec::new();
                        let edge_data = &mut existing.data;

                        for (k, v) in &payload {
                            if k == "properties" {
                                if let Value::Object(patch_props) = v {
                                    if !matches!(edge_data.get("properties"), Some(Value::Object(_))) {
                                        edge_data.insert("properties".to_string(), Value::Object(Map::new()));
                                    }
                                    if let Some(Value::Object(props)) = edge_data.get_mut("properties") {
                                        deep_merge_properties(
                                            props,
                                            patch_props,
                                            "properties",
                                            &dfile.filename,
                                            &ts,
                                            prior_writes,
                                            &mut collisions,
                                            &mut diffs,
                                        );
                                    }
                                    continue;
                                }
                            }

                            if v.is_null() {
                                if k == "valid_to" || k == "updated_at" || k == "superseded_by" {
                                    edge_data.insert(k.clone(), Value::Null);
                                    diffs.push(format!("set {k}=null"));
                                } else if !matches!(
                                    k.as_str(),
                                    "id" | "record_type" | "src" | "rel" | "dst"
                                ) && edge_data.remove(k).is_some()
                                {
                                    diffs.push(format!("del {k}"));
                                }
                                prior_writes.remove(k);
                                continue;
                            }

                            let mut keep_incoming = true;
                            if let Some((prev_val, prev_df, prev_ts)) = prior_writes.get(k) {
                                if prev_df != &dfile.filename && prev_val != v {
                                    collisions.push((
                                        k.clone(),
                                        prev_val.clone(),
                                        prev_df.clone(),
                                        v.clone(),
                                        dfile.filename.clone(),
                                    ));
                                    if !prev_ts.is_empty() && ts.as_str() < prev_ts.as_str() {
                                        keep_incoming = false;
                                    }
                                }
                            }
                            if keep_incoming {
                                let old_v = edge_data.get(k).cloned();
                                edge_data.insert(k.clone(), v.clone());
                                prior_writes.insert(
                                    k.clone(),
                                    (v.clone(), dfile.filename.clone(), ts.clone()),
                                );
                                if old_v.as_ref() != Some(v) {
                                    diffs.push(format!("set {k}"));
                                }
                            }
                        }

                        if !ts.is_empty() {
                            edge_data.insert("updated_at".to_string(), json!(ts));
                        }
                        if existing.delta_state == "base" {
                            existing.delta_state = "updated".to_string();
                        }
                        log.diff_summary = diffs.clone();

                        if !collisions.is_empty() {
                            log.outcome = "collision".to_string();
                            let src_eff = if source.is_empty() {
                                dfile.filename.clone()
                            } else {
                                source.clone()
                            };
                            for (path, old_val, old_df, new_val, new_df) in collisions {
                                let cid = make_collision_id(
                                    &canonical.slug,
                                    &target_id,
                                    &format!("update_edge_{path}_{seq}_{}", op_rec.line_no),
                                );
                                log.collision_id = Some(cid.clone());
                                let note = truncate_chars(
                                    &format!(
                                        "Uncompacted update_edge collision on {target_id}.{path}: {old_df}={old_val} vs {new_df}={new_val}; kept latest ({ts})"
                                    ),
                                    240,
                                );
                                folded.conflicts.insert(
                                    cid.clone(),
                                    synthetic_collision_record(
                                        &cid,
                                        vec![target_id.clone()],
                                        note,
                                        src_eff.clone(),
                                        ts.clone(),
                                        dfile.relpath.clone(),
                                        op_rec.line_no,
                                        make_lineage("synthetic_collision", None),
                                    ),
                                );
                            }
                        }

                        existing
                            .lineage
                            .push(make_lineage(&log.outcome, Some(("diffs", json!(diffs)))));
                    } else {
                        log.outcome = "missing_target".to_string();
                    }
                }

                "supersede_edge" => {
                    if let Some(existing) = folded.edges.get_mut(&target_id) {
                        existing.data.insert("status".to_string(), json!("superseded"));
                        let vto = payload
                            .get("valid_to")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| date_from_iso(&ts));
                        existing.data.insert("valid_to".to_string(), json!(vto));
                        let sup_by = payload
                            .get("new_edge_id")
                            .or_else(|| payload.get("superseded_by"))
                            .cloned()
                            .unwrap_or(Value::Null);
                        existing.data.insert("superseded_by".to_string(), sup_by.clone());
                        if !ts.is_empty() {
                            existing.data.insert("updated_at".to_string(), json!(ts));
                        }
                        existing.delta_state = "status_changed".to_string();
                        log.diff_summary.push(format!(
                            "status=superseded, superseded_by={}",
                            sup_by.as_str().unwrap_or("")
                        ));
                        existing.lineage.push(make_lineage("applied", None));
                    } else {
                        log.outcome = "missing_target".to_string();
                    }
                }

                "retract_edge" => {
                    if let Some(existing) = folded.edges.get_mut(&target_id) {
                        existing.data.insert("status".to_string(), json!("retracted"));
                        let vto = payload
                            .get("valid_to")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| date_from_iso(&ts));
                        existing.data.insert("valid_to".to_string(), json!(vto));
                        if !ts.is_empty() {
                            existing.data.insert("updated_at".to_string(), json!(ts));
                        }
                        let props = existing
                            .data
                            .entry("properties".to_string())
                            .or_insert_with(|| Value::Object(Map::new()));
                        if let Value::Object(pm) = props {
                            pm.insert("retraction_reason".to_string(), json!(reason));
                        }
                        existing.delta_state = "status_changed".to_string();
                        log.diff_summary.push("status=retracted".to_string());
                        existing.lineage.push(make_lineage("applied", None));
                    } else {
                        log.outcome = "missing_target".to_string();
                    }
                }

                "flag_conflict" => {
                    let mut conf_obj = payload.clone();
                    conf_obj
                        .entry("record_type".to_string())
                        .or_insert_with(|| json!("conflict"));
                    conf_obj
                        .entry("id".to_string())
                        .or_insert_with(|| json!(target_id));
                    conf_obj
                        .entry("status".to_string())
                        .or_insert_with(|| json!("open"));
                    conf_obj
                        .entry("created_at".to_string())
                        .or_insert_with(|| json!(ts));
                    conf_obj
                        .entry("source".to_string())
                        .or_insert_with(|| json!(source));
                    conf_obj
                        .entry("note".to_string())
                        .or_insert_with(|| json!(reason));
                    let cid = conf_obj
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&target_id)
                        .to_string();

                    if !folded.conflicts.contains_key(&cid) {
                        folded.conflicts.insert(
                            cid.clone(),
                            MaterializedRecord {
                                record_type: "conflict".to_string(),
                                record_id: cid.clone(),
                                data: conf_obj,
                                origin_file: dfile.relpath.clone(),
                                origin_line: op_rec.line_no,
                                delta_state: "added".to_string(),
                                lineage: vec![make_lineage("applied", None)],
                            },
                        );
                        log.diff_summary.push(format!("flagged conflict {cid}"));
                    } else if records_equivalent(&folded.conflicts[&cid].data, &conf_obj) {
                        log.outcome = "noop_duplicate".to_string();
                        folded
                            .conflicts
                            .get_mut(&cid)
                            .unwrap()
                            .lineage
                            .push(make_lineage("noop_duplicate", None));
                    } else {
                        let col_id = make_collision_id(
                            &canonical.slug,
                            &cid,
                            &format!("flag_conflict_{seq}_{}", op_rec.line_no),
                        );
                        log.outcome = "collision".to_string();
                        log.collision_id = Some(col_id.clone());
                        folded.conflicts.get_mut(&cid).unwrap().lineage.push(make_lineage(
                            "collision",
                            Some(("collision_id", json!(col_id))),
                        ));
                        let note = truncate_chars(
                            &format!(
                                "flag_conflict collision on {cid} in {}:{}; existing conflict retained",
                                dfile.filename, op_rec.line_no
                            ),
                            240,
                        );
                        let src_eff = if source.is_empty() {
                            dfile.filename.clone()
                        } else {
                            source.clone()
                        };
                        folded.conflicts.insert(
                            col_id.clone(),
                            synthetic_collision_record(
                                &col_id,
                                vec![cid],
                                note,
                                src_eff,
                                ts.clone(),
                                dfile.relpath.clone(),
                                op_rec.line_no,
                                make_lineage("synthetic_collision", None),
                            ),
                        );
                    }
                }

                "resolve_conflict" => {
                    if let Some(existing) = folded.conflicts.get_mut(&target_id) {
                        let new_status = payload
                            .get("status")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("resolved")
                            .to_string();
                        existing.data.insert("status".to_string(), json!(new_status));
                        existing.data.insert("resolved_at".to_string(), json!(ts));
                        let rnote = if !reason.is_empty() {
                            json!(reason)
                        } else {
                            payload
                                .get("resolution_note")
                                .cloned()
                                .unwrap_or(Value::Null)
                        };
                        existing.data.insert("resolution_note".to_string(), rnote);
                        let rby = if !source.is_empty() {
                            json!(source)
                        } else {
                            payload.get("resolved_by").cloned().unwrap_or(Value::Null)
                        };
                        existing.data.insert("resolved_by".to_string(), rby);
                        existing.delta_state = "status_changed".to_string();
                        log.diff_summary.push(format!("conflict status={new_status}"));
                        existing.lineage.push(make_lineage("applied", None));
                    } else {
                        log.outcome = "missing_target".to_string();
                    }
                }

                _ => {
                    log.outcome = "invalid".to_string();
                }
            }

            proc_delta.ops.push(log);
        }

        folded.processed_deltas.push(proc_delta);
    }

    folded
        .meta
        .data
        .insert("node_count".to_string(), json!(folded.nodes.len()));
    folded
        .meta
        .data
        .insert("edge_count".to_string(), json!(folded.edges.len()));
    folded
        .meta
        .data
        .insert("conflict_count".to_string(), json!(folded.conflicts.len()));
    if !latest_ts.is_empty() {
        folded
            .meta
            .data
            .insert("updated_at".to_string(), json!(latest_ts));
    }
    if !folded.processed_deltas.is_empty() {
        folded.meta.delta_state = "updated".to_string();
    }

    folded
}

#[allow(clippy::too_many_arguments)]
fn synthetic_collision_record(
    cid: &str,
    refs: Vec<String>,
    note: String,
    source: String,
    created_at: String,
    origin_file: String,
    origin_line: usize,
    lineage_entry: Value,
) -> MaterializedRecord {
    let mut data = Map::new();
    data.insert("record_type".to_string(), json!("conflict"));
    data.insert("id".to_string(), json!(cid));
    data.insert("kind".to_string(), json!("delta_collision"));
    data.insert("refs".to_string(), json!(refs));
    data.insert("note".to_string(), json!(note));
    data.insert("source".to_string(), json!(source));
    data.insert("status".to_string(), json!("open"));
    data.insert("created_at".to_string(), json!(created_at));
    data.insert("resolved_at".to_string(), Value::Null);
    data.insert("resolution_note".to_string(), Value::Null);
    data.insert("resolved_by".to_string(), Value::Null);
    MaterializedRecord {
        record_type: "conflict".to_string(),
        record_id: cid.to_string(),
        data,
        origin_file,
        origin_line,
        delta_state: "added".to_string(),
        lineage: vec![lineage_entry],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::loader::{parse_delta_jsonl, parse_graph_jsonl};

    #[test]
    fn test_date_from_iso_multibyte_utf8_no_panic() {
        assert_eq!(date_from_iso("2026-01-15T12:00:00Z"), "2026-01-15");
        // Byte 4 is '-', byte 7 is '-', byte 10 falls inside a 4-byte emoji
        assert_eq!(date_from_iso("2026-01-🔥"), "2026-01-🔥");
        assert_eq!(date_from_iso("aé-b-éé"), "aé-b-éé");
        // Byte 4 is '-', byte 7 is '-', byte 10 falls inside 'é' (2 bytes starting at byte 9)
        assert_eq!(date_from_iso("abcd-ef-gép"), "abcd-ef-gép");
    }

    #[test]
    fn test_fold_graph_with_multibyte_timestamp_no_panic() {
        let graph_text = br#"{"record_type":"graph_meta","slug":"utf8-test","title":"UTF8","schema_version":"1.1.1"}"#;
        let parsed_graph = parse_graph_jsonl("utf8-test", "graphs/utf8-test.jsonl", graph_text);
        let canonical = build_canonical_state(Some(&parsed_graph), "utf8-test");

        let delta_text = concat!(
            r#"{"record_type":"_delta_meta","delta_id":"d1","created_at":"2026-01-🔥","actor":"test"}"#,
            "\n",
            r#"{"record_type":"delta","op":"add_node","target_id":"node:u1","data":{"id":"node:u1","type":"concept","label":"UTF8 Safe"}}"#,
            "\n"
        );
        let delta = parse_delta_jsonl(
            "utf8-test",
            "deltas/utf8-test/2026-01-01-01-utf8.jsonl",
            delta_text.as_bytes(),
        );

        let folded = fold_graph_with_deltas(&canonical, &[delta], None, None);
        assert!(folded.nodes.contains_key("node:u1"));
    }
}
