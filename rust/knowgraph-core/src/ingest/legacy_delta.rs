//! Read-only load-time compactor for legacy Schema v1.1/v1.2 `deltas/*.jsonl` files.
//!
//! When a store contains legacy delta logs, this module merges them once during ingest
//! into the authoritative partition state (fixing timezone sort order, symmetric edge
//! canonicalization across all ops, and accurate collision notes) so every downstream
//! component operates purely on a single unified graph.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::schema::{date_prefix, parse_iso_epoch_ms, symmetric_rels_from_schema};

const SET_UNION_ARRAY_KEYS: &[&str] = &["aliases", "tags", "xrefs"];

#[derive(Debug, Clone)]
pub struct LegacyRecord {
    pub data: Map<String, Value>,
    pub origin_file: String,
    pub origin_line: usize,
}

#[derive(Debug, Clone)]
struct DeltaEntry {
    sort_epoch: i64,
    sort_created: String,
    filename: String,
    ops: Vec<(usize, Map<String, Value>)>,
}

fn canonicalize_symmetric(edge: &mut Map<String, Value>, symmetric_rels: &HashSet<String>) -> bool {
    let rel = edge.get("rel").and_then(Value::as_str).unwrap_or("").to_string();
    if !symmetric_rels.contains(&rel) {
        return false;
    }
    let (Some(src), Some(dst)) = (
        edge.get("src").and_then(Value::as_str).map(str::to_string),
        edge.get("dst").and_then(Value::as_str).map(str::to_string),
    ) else {
        return false;
    };
    if src > dst {
        edge.insert("src".to_string(), Value::String(dst.clone()));
        edge.insert("dst".to_string(), Value::String(src.clone()));
        if let Some(Value::String(cur_id)) = edge.get("id").cloned() {
            let old_mid = format!("edge:{src}__{rel}__{dst}__");
            let new_mid = format!("edge:{dst}__{rel}__{src}__");
            if let Some(rest) = cur_id.strip_prefix(&old_mid) {
                edge.insert("id".to_string(), Value::String(format!("{new_mid}{rest}")));
            }
        }
        return true;
    }
    false
}

/// Canonicalize a target edge ID if it matches a reversed symmetric edge pattern.
fn resolve_edge_target(
    edges: &BTreeMap<String, LegacyRecord>,
    target_id: &str,
    symmetric_rels: &HashSet<String>,
) -> Option<String> {
    if edges.contains_key(target_id) {
        return Some(target_id.to_string());
    }
    let rest = target_id.strip_prefix("edge:")?;
    let parts: Vec<&str> = rest.split("__").collect();
    if parts.len() == 4 && symmetric_rels.contains(parts[1]) && parts[0] > parts[2] {
        let flipped = format!("edge:{}__{}__{}__{}", parts[2], parts[1], parts[0], parts[3]);
        if edges.contains_key(&flipped) {
            return Some(flipped);
        }
    }
    None
}

fn records_equivalent(a: &Map<String, Value>, b: &Map<String, Value>) -> bool {
    let strip = |m: &Map<String, Value>| -> Map<String, Value> {
        m.iter()
            .filter(|(k, _)| k.as_str() != "updated_at" && k.as_str() != "recorded_at")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    strip(a) == strip(b)
}

fn set_union(existing: &[Value], incoming: &[Value]) -> Vec<Value> {
    let mut out = existing.to_vec();
    let mut seen: HashSet<String> = out
        .iter()
        .map(|v| serde_json::to_string(v).unwrap_or_default())
        .collect();
    for item in incoming {
        let key = serde_json::to_string(item).unwrap_or_default();
        if seen.insert(key) {
            out.push(item.clone());
        }
    }
    out
}

fn make_collision_id(graph_id: &str, target_id: &str, suffix: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{graph_id}:{target_id}:{suffix}").as_bytes());
    let digest = &hex::encode(hasher.finalize())[..10];
    let safe: String = target_id
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .take(36)
        .collect();
    format!("conflict:delta_collision_{safe}_{digest}")
}

#[derive(Clone)]
struct PriorWrite {
    val: Value,
    epoch_ms: i64,
    ts_str: String,
    delta_file: String,
}

#[allow(clippy::too_many_arguments)]
fn deep_merge_props(
    target: &mut Map<String, Value>,
    patch: &Map<String, Value>,
    prefix: &str,
    delta_file: &str,
    ts_str: &str,
    epoch_ms: i64,
    prior: &mut HashMap<String, PriorWrite>,
    collisions: &mut Vec<(String, Value, String, Value, String)>,
) {
    for (key, val) in patch {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if val.is_null() {
            target.remove(key);
            prior.remove(&path);
            continue;
        }
        if let Value::Object(patch_obj) = val {
            if let Some(Value::Object(target_obj)) = target.get_mut(key) {
                deep_merge_props(target_obj, patch_obj, &path, delta_file, ts_str, epoch_ms, prior, collisions);
                continue;
            }
        }
        if SET_UNION_ARRAY_KEYS.contains(&key.as_str()) {
            if let Value::Array(incoming) = val {
                let existing = match target.get(key) {
                    Some(Value::Array(arr)) => arr.clone(),
                    _ => Vec::new(),
                };
                target.insert(key.clone(), Value::Array(set_union(&existing, incoming)));
                continue;
            }
        }

        let mut keep_incoming = true;
        if let Some(prev) = prior.get(&path) {
            if prev.delta_file != delta_file && prev.val != *val {
                let incoming_key = (epoch_ms, delta_file);
                let prev_key = (prev.epoch_ms, prev.delta_file.as_str());
                let kept_ts = if incoming_key >= prev_key {
                    ts_str
                } else {
                    keep_incoming = false;
                    prev.ts_str.as_str()
                };
                collisions.push((
                    path.clone(),
                    prev.val.clone(),
                    format!("{}@{kept_ts}", prev.delta_file),
                    val.clone(),
                    delta_file.to_string(),
                ));
            }
        }
        if keep_incoming {
            target.insert(key.clone(), val.clone());
            prior.insert(
                path,
                PriorWrite {
                    val: val.clone(),
                    epoch_ms,
                    ts_str: ts_str.to_string(),
                    delta_file: delta_file.to_string(),
                },
            );
        }
    }
}

/// Merge legacy delta files into `(nodes, edges, conflicts)` maps in place.
/// Returns the number of delta files processed.
pub fn fold_legacy_deltas(
    graph_id: &str,
    nodes: &mut BTreeMap<String, LegacyRecord>,
    edges: &mut BTreeMap<String, LegacyRecord>,
    conflicts: &mut BTreeMap<String, LegacyRecord>,
    delta_files: &[(String, &[u8])],
    schema: Option<&Map<String, Value>>,
) -> usize {
    if delta_files.is_empty() {
        return 0;
    }
    let sym_rels = symmetric_rels_from_schema(schema);

    let mut parsed: Vec<DeltaEntry> = Vec::with_capacity(delta_files.len());
    for (relpath, bytes) in delta_files {
        let filename = relpath.rsplit('/').next().unwrap_or(relpath).to_string();
        let text = String::from_utf8_lossy(bytes);
        let mut created_at = String::new();
        let mut ops = Vec::new();
        for (idx, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            match obj.get("record_type").and_then(Value::as_str) {
                Some("_delta_meta") => {
                    if let Some(ts) = obj.get("created_at").and_then(Value::as_str) {
                        created_at = ts.to_string();
                    }
                }
                Some("delta") => ops.push((idx + 1, obj)),
                _ => {}
            }
        }
        let epoch = parse_iso_epoch_ms(&created_at).unwrap_or(0);
        parsed.push(DeltaEntry {
            sort_epoch: epoch,
            sort_created: created_at,
            filename,
            ops,
        });
    }

    parsed.sort_by(|a, b| {
        a.sort_epoch
            .cmp(&b.sort_epoch)
            .then_with(|| a.sort_created.cmp(&b.sort_created))
            .then_with(|| a.filename.cmp(&b.filename))
    });

    let mut node_writes: HashMap<String, HashMap<String, PriorWrite>> = HashMap::new();
    let mut edge_writes: HashMap<String, HashMap<String, PriorWrite>> = HashMap::new();
    let delta_count = parsed.len();

    for entry in parsed {
        let fname = &entry.filename;
        for (line_no, op_obj) in entry.ops {
            let op = op_obj.get("op").and_then(Value::as_str).unwrap_or("");
            let target_id = op_obj
                .get("target_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let reason = op_obj.get("reason").and_then(Value::as_str).unwrap_or("");
            let source = op_obj.get("source").and_then(Value::as_str).unwrap_or("");
            let ts = op_obj.get("ts").and_then(Value::as_str).unwrap_or(&entry.sort_created);
            let epoch_ms = parse_iso_epoch_ms(ts).unwrap_or(entry.sort_epoch);
            let data = op_obj
                .get("data")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();

            match op {
                "add_node" => {
                    let mut rec = data;
                    rec.entry("record_type".to_string())
                        .or_insert_with(|| Value::String("node".to_string()));
                    let id = rec
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or(target_id);
                    if id.is_empty() {
                        continue;
                    }
                    rec.insert("id".to_string(), Value::String(id.clone()));
                    if let Some(existing) = nodes.get(&id) {
                        if !records_equivalent(&existing.data, &rec) {
                            let cid = make_collision_id(graph_id, &id, "add_node");
                            let note = format!("Legacy delta add_node collision on {id} from {fname}");
                            conflicts.entry(cid.clone()).or_insert_with(|| LegacyRecord {
                                data: json!({
                                    "record_type": "conflict",
                                    "id": cid,
                                    "kind": "legacy_delta_collision",
                                    "refs": [id],
                                    "note": note,
                                    "source": source,
                                    "status": "open",
                                    "created_at": ts,
                                })
                                .as_object()
                                .unwrap()
                                .clone(),
                                origin_file: fname.clone(),
                                origin_line: line_no,
                            });
                        }
                    } else {
                        nodes.insert(
                            id,
                            LegacyRecord {
                                data: rec,
                                origin_file: fname.clone(),
                                origin_line: line_no,
                            },
                        );
                    }
                }
                "update_node" => {
                    let Some(existing) = nodes.get_mut(&target_id) else {
                        continue;
                    };
                    let prior = node_writes.entry(target_id.clone()).or_default();
                    let mut collisions = Vec::new();
                    for (k, v) in &data {
                        if k == "properties" {
                            if let Value::Object(patch_props) = v {
                                let props_entry = existing
                                    .data
                                    .entry("properties".to_string())
                                    .or_insert_with(|| Value::Object(Map::new()));
                                if let Value::Object(t_props) = props_entry {
                                    deep_merge_props(
                                        t_props,
                                        patch_props,
                                        "properties",
                                        fname,
                                        ts,
                                        epoch_ms,
                                        prior,
                                        &mut collisions,
                                    );
                                }
                            }
                            continue;
                        }
                        if v.is_null() {
                            existing.data.remove(k);
                            prior.remove(k);
                            continue;
                        }
                        if SET_UNION_ARRAY_KEYS.contains(&k.as_str()) {
                            if let Value::Array(inc) = v {
                                let cur = match existing.data.get(k) {
                                    Some(Value::Array(a)) => a.clone(),
                                    _ => Vec::new(),
                                };
                                existing.data.insert(k.clone(), Value::Array(set_union(&cur, inc)));
                                continue;
                            }
                        }
                        let mut keep = true;
                        if let Some(prev) = prior.get(k) {
                            if prev.delta_file != *fname && prev.val != *v {
                                let kept_ts = if (epoch_ms, fname.as_str()) >= (prev.epoch_ms, prev.delta_file.as_str()) {
                                    ts
                                } else {
                                    keep = false;
                                    prev.ts_str.as_str()
                                };
                                collisions.push((
                                    k.clone(),
                                    prev.val.clone(),
                                    format!("{}@{kept_ts}", prev.delta_file),
                                    v.clone(),
                                    fname.clone(),
                                ));
                            }
                        }
                        if keep {
                            existing.data.insert(k.clone(), v.clone());
                            prior.insert(
                                k.clone(),
                                PriorWrite {
                                    val: v.clone(),
                                    epoch_ms,
                                    ts_str: ts.to_string(),
                                    delta_file: fname.clone(),
                                },
                            );
                        }
                    }
                    existing.data.insert("updated_at".to_string(), Value::String(ts.to_string()));
                    for (field, old_v, old_src, new_v, new_src) in collisions {
                        let cid = make_collision_id(graph_id, &target_id, &format!("upd:{field}"));
                        let kept_info = old_src.split_once('@').map(|(_, t)| t).unwrap_or(ts);
                        let note = format!(
                            "{target_id}.{field}: {} vs {} (kept {kept_info})",
                            old_v, new_v
                        );
                        conflicts.insert(
                            cid.clone(),
                            LegacyRecord {
                                data: json!({
                                    "record_type": "conflict",
                                    "id": cid,
                                    "kind": "legacy_delta_collision",
                                    "refs": [target_id],
                                    "note": note.chars().take(240).collect::<String>(),
                                    "source": new_src,
                                    "status": "open",
                                    "created_at": ts,
                                })
                                .as_object()
                                .unwrap()
                                .clone(),
                                origin_file: fname.clone(),
                                origin_line: line_no,
                            },
                        );
                    }
                }
                "add_edge" => {
                    let mut rec = data;
                    rec.entry("record_type".to_string())
                        .or_insert_with(|| Value::String("edge".to_string()));
                    if !target_id.is_empty() && !rec.contains_key("id") {
                        rec.insert("id".to_string(), Value::String(target_id.clone()));
                    }
                    canonicalize_symmetric(&mut rec, &sym_rels);
                    let id = rec
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or(target_id);
                    if id.is_empty() {
                        continue;
                    }
                    rec.insert("id".to_string(), Value::String(id.clone()));
                    if let Some(existing) = edges.get(&id) {
                        if !records_equivalent(&existing.data, &rec) {
                            let cid = make_collision_id(graph_id, &id, "add_edge");
                            conflicts.entry(cid.clone()).or_insert_with(|| LegacyRecord {
                                data: json!({
                                    "record_type": "conflict",
                                    "id": cid,
                                    "kind": "legacy_delta_collision",
                                    "refs": [id],
                                    "note": format!("Legacy delta add_edge collision on {id} from {fname}"),
                                    "source": source,
                                    "status": "open",
                                    "created_at": ts,
                                })
                                .as_object()
                                .unwrap()
                                .clone(),
                                origin_file: fname.clone(),
                                origin_line: line_no,
                            });
                        }
                    } else {
                        edges.insert(
                            id,
                            LegacyRecord {
                                data: rec,
                                origin_file: fname.clone(),
                                origin_line: line_no,
                            },
                        );
                    }
                }
                "update_edge" => {
                    let Some(resolved_id) = resolve_edge_target(edges, &target_id, &sym_rels) else {
                        continue;
                    };
                    let existing = edges.get_mut(&resolved_id).unwrap();
                    let prior = edge_writes.entry(resolved_id.clone()).or_default();
                    let mut collisions = Vec::new();
                    for (k, v) in &data {
                        if k == "properties" {
                            if let Value::Object(patch_props) = v {
                                let props_entry = existing
                                    .data
                                    .entry("properties".to_string())
                                    .or_insert_with(|| Value::Object(Map::new()));
                                if let Value::Object(t_props) = props_entry {
                                    deep_merge_props(
                                        t_props,
                                        patch_props,
                                        "properties",
                                        fname,
                                        ts,
                                        epoch_ms,
                                        prior,
                                        &mut collisions,
                                    );
                                }
                            }
                            continue;
                        }
                        if v.is_null() {
                            existing.data.remove(k);
                            prior.remove(k);
                            continue;
                        }
                        if SET_UNION_ARRAY_KEYS.contains(&k.as_str()) {
                            if let Value::Array(inc) = v {
                                let cur = match existing.data.get(k) {
                                    Some(Value::Array(a)) => a.clone(),
                                    _ => Vec::new(),
                                };
                                existing.data.insert(k.clone(), Value::Array(set_union(&cur, inc)));
                                continue;
                            }
                        }
                        let mut keep = true;
                        if let Some(prev) = prior.get(k) {
                            if prev.delta_file != *fname && prev.val != *v {
                                let kept_ts = if (epoch_ms, fname.as_str()) >= (prev.epoch_ms, prev.delta_file.as_str()) {
                                    ts
                                } else {
                                    keep = false;
                                    prev.ts_str.as_str()
                                };
                                collisions.push((
                                    k.clone(),
                                    prev.val.clone(),
                                    format!("{}@{kept_ts}", prev.delta_file),
                                    v.clone(),
                                    fname.clone(),
                                ));
                            }
                        }
                        if keep {
                            existing.data.insert(k.clone(), v.clone());
                            prior.insert(
                                k.clone(),
                                PriorWrite {
                                    val: v.clone(),
                                    epoch_ms,
                                    ts_str: ts.to_string(),
                                    delta_file: fname.clone(),
                                },
                            );
                        }
                    }
                    existing.data.insert("updated_at".to_string(), Value::String(ts.to_string()));
                    for (field, old_v, old_src, new_v, new_src) in collisions {
                        let cid = make_collision_id(graph_id, &resolved_id, &format!("upd:{field}"));
                        let kept_info = old_src.split_once('@').map(|(_, t)| t).unwrap_or(ts);
                        let note = format!(
                            "{resolved_id}.{field}: {} vs {} (kept {kept_info})",
                            old_v, new_v
                        );
                        conflicts.insert(
                            cid.clone(),
                            LegacyRecord {
                                data: json!({
                                    "record_type": "conflict",
                                    "id": cid,
                                    "kind": "legacy_delta_collision",
                                    "refs": [resolved_id],
                                    "note": note.chars().take(240).collect::<String>(),
                                    "source": new_src,
                                    "status": "open",
                                    "created_at": ts,
                                })
                                .as_object()
                                .unwrap()
                                .clone(),
                                origin_file: fname.clone(),
                                origin_line: line_no,
                            },
                        );
                    }
                }
                "supersede_edge" => {
                    let Some(resolved_id) = resolve_edge_target(edges, &target_id, &sym_rels) else {
                        continue;
                    };
                    let existing = edges.get_mut(&resolved_id).unwrap();
                    existing
                        .data
                        .insert("status".to_string(), Value::String("superseded".to_string()));
                    let vt = data
                        .get("valid_to")
                        .and_then(Value::as_str)
                        .unwrap_or_else(|| date_prefix(ts));
                    existing
                        .data
                        .insert("valid_to".to_string(), Value::String(vt.to_string()));
                    if let Some(new_id) = data.get("new_edge_id").cloned() {
                        existing.data.insert("superseded_by".to_string(), new_id);
                    }
                    existing
                        .data
                        .insert("updated_at".to_string(), Value::String(ts.to_string()));
                }
                "retract_edge" => {
                    let Some(resolved_id) = resolve_edge_target(edges, &target_id, &sym_rels) else {
                        continue;
                    };
                    let existing = edges.get_mut(&resolved_id).unwrap();
                    existing
                        .data
                        .insert("status".to_string(), Value::String("retracted".to_string()));
                    let vt = data
                        .get("valid_to")
                        .and_then(Value::as_str)
                        .unwrap_or_else(|| date_prefix(ts));
                    existing
                        .data
                        .insert("valid_to".to_string(), Value::String(vt.to_string()));
                    if !reason.is_empty() {
                        let props = existing
                            .data
                            .entry("properties".to_string())
                            .or_insert_with(|| Value::Object(Map::new()));
                        if let Value::Object(m) = props {
                            m.insert(
                                "retraction_reason".to_string(),
                                Value::String(reason.to_string()),
                            );
                        }
                    }
                    existing
                        .data
                        .insert("updated_at".to_string(), Value::String(ts.to_string()));
                }
                "flag_conflict" => {
                    let mut rec = data;
                    rec.entry("record_type".to_string())
                        .or_insert_with(|| Value::String("conflict".to_string()));
                    let cid = rec
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or(target_id);
                    if cid.is_empty() {
                        continue;
                    }
                    rec.insert("id".to_string(), Value::String(cid.clone()));
                    rec.entry("status".to_string())
                        .or_insert_with(|| Value::String("open".to_string()));
                    conflicts.insert(
                        cid,
                        LegacyRecord {
                            data: rec,
                            origin_file: fname.clone(),
                            origin_line: line_no,
                        },
                    );
                }
                "resolve_conflict" => {
                    if let Some(existing) = conflicts.get_mut(&target_id) {
                        let st = data
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("resolved");
                        existing
                            .data
                            .insert("status".to_string(), Value::String(st.to_string()));
                        existing
                            .data
                            .insert("resolved_at".to_string(), Value::String(ts.to_string()));
                        existing.data.insert(
                            "resolution_note".to_string(),
                            Value::String(reason.to_string()),
                        );
                        existing.data.insert(
                            "resolved_by".to_string(),
                            Value::String(source.to_string()),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    delta_count
}
