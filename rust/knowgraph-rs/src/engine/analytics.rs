//! On-demand graph analytics: 1-2 hop ego, shortest path, in-memory delta scrubber, archive diff.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};

use crate::compiler::fold::fold_graph_with_deltas;
use crate::compiler::loader::parse_graph_jsonl;
use crate::compiler::projection::build_slim_projections;
use crate::storage::{StorageBackend, StorageError};
use crate::store::compiled::{CompiledSlug, CompiledStore, ModeData};

pub fn extract_ego(mdata: &ModeData, node_id: &str, hops: usize) -> Value {
    let max_hops = if hops >= 2 { 2 } else { 1 };
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for (_, src, dst) in &mdata.skeleton_edges {
        adj.entry(src.as_str()).or_default().push(dst.as_str());
        adj.entry(dst.as_str()).or_default().push(src.as_str());
    }

    let mut visited: HashMap<String, usize> = HashMap::new();
    visited.insert(node_id.to_string(), 0);
    let mut queue = VecDeque::new();
    queue.push_back((node_id.to_string(), 0usize));

    while let Some((cur, dist)) = queue.pop_front() {
        if dist >= max_hops {
            continue;
        }
        if let Some(neighbors) = adj.get(cur.as_str()) {
            for &nxt in neighbors {
                if !visited.contains_key(nxt) {
                    visited.insert(nxt.to_string(), dist + 1);
                    queue.push_back((nxt.to_string(), dist + 1));
                }
            }
        }
    }

    let mut node_ids: Vec<String> = visited.keys().cloned().collect();
    node_ids.sort();
    let edge_ids: Vec<String> = mdata
        .skeleton_edges
        .iter()
        .filter(|(_, src, dst)| visited.contains_key(src) && visited.contains_key(dst))
        .map(|(eid, _, _)| eid.clone())
        .collect();

    json!({
        "center": node_id,
        "hops": max_hops,
        "node_ids": node_ids,
        "edge_ids": edge_ids,
        "distances": visited,
    })
}

pub fn find_shortest_path(mdata: &ModeData, source_id: &str, target_id: &str) -> Value {
    if source_id == target_id {
        return json!({
            "found": true,
            "length": 0,
            "node_ids": [source_id],
            "edge_ids": [],
        });
    }

    let mut adj: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for (eid, src, dst) in &mdata.skeleton_edges {
        adj.entry(src.as_str())
            .or_default()
            .push((dst.as_str(), eid.as_str()));
        adj.entry(dst.as_str())
            .or_default()
            .push((src.as_str(), eid.as_str()));
    }

    let mut parent: HashMap<String, (String, String)> = HashMap::new();
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(source_id.to_string());
    let mut queue = VecDeque::new();
    queue.push_back(source_id.to_string());
    let mut found = false;

    while let Some(cur) = queue.pop_front() {
        if let Some(neighbors) = adj.get(cur.as_str()) {
            for &(nxt, eid) in neighbors {
                if visited.insert(nxt.to_string()) {
                    parent.insert(nxt.to_string(), (cur.clone(), eid.to_string()));
                    if nxt == target_id {
                        found = true;
                        queue.clear();
                        break;
                    }
                    queue.push_back(nxt.to_string());
                }
            }
        }
    }

    if !found {
        return json!({
            "found": false,
            "length": -1,
            "node_ids": [],
            "edge_ids": [],
        });
    }

    let mut node_path = vec![target_id.to_string()];
    let mut edge_path = Vec::new();
    let mut cur = target_id.to_string();
    while cur != source_id {
        let (prev, eid) = parent.get(&cur).unwrap().clone();
        node_path.push(prev.clone());
        edge_path.push(eid);
        cur = prev;
    }
    node_path.reverse();
    edge_path.reverse();

    json!({
        "found": true,
        "length": edge_path.len(),
        "node_ids": node_path,
        "edge_ids": edge_path,
    })
}

pub fn replay_graph_up_to(
    store: &CompiledStore,
    sdata: &CompiledSlug,
    up_to_delta: usize,
) -> Value {
    let total_deltas = sdata.parsed_deltas.len();
    let clamped = up_to_delta.min(total_deltas);
    let replayed = fold_graph_with_deltas(
        &sdata.canonical_state,
        &sdata.parsed_deltas,
        store.raw_schema.as_ref(),
        Some(clamped),
    );
    let mut projs = build_slim_projections(&replayed, store.raw_schema.as_ref());
    let mut proj = projs.remove("force").unwrap_or_else(|| json!({}));
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("up_to_delta".to_string(), json!(clamped));
        obj.insert("total_deltas".to_string(), json!(total_deltas));
    }
    proj
}

pub async fn compute_archive_diff(
    storage: &dyn StorageBackend,
    store: &CompiledStore,
    filename: &str,
    diff_with_live: bool,
) -> Result<Value, StorageError> {
    let relpath = format!("archive/{filename}");
    let raw_bytes = storage.read_bytes(&relpath).await?;
    let text = String::from_utf8_lossy(&raw_bytes);
    let line_count = text.lines().count();
    let preview: String = text.chars().take(12_000).collect();
    let truncated = text.chars().count() > 12_000;

    let mut diff_val = Value::Null;
    if diff_with_live && filename.ends_with(".jsonl") {
        let stem = filename
            .split_once("__archived_")
            .map(|(s, _)| s)
            .unwrap_or(filename);
        if !stem.contains("__") {
            if let Some(live_slug) = store.slugs.get(stem) {
                let archived_graph = parse_graph_jsonl(stem, &relpath, &raw_bytes);
                let arch_nodes: HashSet<String> = archived_graph
                    .nodes
                    .iter()
                    .filter_map(|n| n.data.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    .collect();
                let arch_edges: HashSet<String> = archived_graph
                    .edges
                    .iter()
                    .filter_map(|e| e.data.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    .collect();
                let live_nodes: HashSet<String> = live_slug.folded_state.nodes.keys().cloned().collect();
                let live_edges: HashSet<String> = live_slug.folded_state.edges.keys().cloned().collect();

                let mut added_nodes: Vec<String> = live_nodes.difference(&arch_nodes).cloned().collect();
                let mut removed_nodes: Vec<String> = arch_nodes.difference(&live_nodes).cloned().collect();
                let mut added_edges: Vec<String> = live_edges.difference(&arch_edges).cloned().collect();
                let mut removed_edges: Vec<String> = arch_edges.difference(&live_edges).cloned().collect();
                added_nodes.sort();
                removed_nodes.sort();
                added_edges.sort();
                removed_edges.sort();

                diff_val = json!({
                    "live_slug": stem,
                    "archived_node_count": arch_nodes.len(),
                    "live_node_count": live_nodes.len(),
                    "added_nodes": added_nodes,
                    "removed_nodes": removed_nodes,
                    "archived_edge_count": arch_edges.len(),
                    "live_edge_count": live_edges.len(),
                    "added_edges": added_edges,
                    "removed_edges": removed_edges,
                });
            }
        }
    }

    Ok(json!({
        "filename": filename,
        "size_bytes": raw_bytes.len(),
        "line_count": line_count,
        "preview": preview,
        "truncated": truncated,
        "diff": diff_val,
    }))
}
