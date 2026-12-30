//! Direct JSON projection builders (zero `serde_json::from_slice` roundtrips).

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{json, Value};

use crate::binary::{
    encode_kgb1, encode_partition_kgb1, BinaryEdgeInput, BinaryNodeInput, ClusterBox, EF_CONFLICT,
    EF_DIRECTED, EF_REFUTED, EF_STATUS_SHIFT, EF_XREF_BRIDGE, NF_ARTICULATION, NF_AUDIT_SHIFT,
    NF_CONFLICT, NF_HAS_XREF, NF_STATUS_MASK,
};
use crate::graph::{GraphPartition, INVALID_NODE_IDX};
use crate::science::GraphAnalytics;

/// Select top-K node indices ranked by `"pagerank"` (default), `"betweenness"`, or `"degree"`.
pub fn select_top_k_indices(
    part: &GraphPartition,
    analytics: &GraphAnalytics,
    max_nodes: Option<usize>,
    rank: &str,
    as_of: Option<i32>,
) -> Option<Vec<u32>> {
    let total_visible: usize = (0..part.nodes.len() as u32)
        .filter(|&i| part.node_visible_at(i, as_of))
        .count();
    let limit = max_nodes?;
    if limit == 0 || limit >= total_visible {
        return None;
    }

    let mut indices: Vec<u32> = (0..part.nodes.len() as u32)
        .filter(|&i| part.node_visible_at(i, as_of))
        .collect();
    match rank {
        "betweenness" => indices.sort_by(|&a, &b| {
            analytics.betweenness[b as usize]
                .total_cmp(&analytics.betweenness[a as usize])
                .then_with(|| analytics.degree[b as usize].cmp(&analytics.degree[a as usize]))
                .then_with(|| a.cmp(&b))
        }),
        "degree" => indices.sort_by(|&a, &b| {
            analytics.degree[b as usize]
                .cmp(&analytics.degree[a as usize])
                .then_with(|| analytics.pagerank[b as usize].total_cmp(&analytics.pagerank[a as usize]))
                .then_with(|| a.cmp(&b))
        }),
        _ => indices.sort_by(|&a, &b| {
            analytics.pagerank[b as usize]
                .total_cmp(&analytics.pagerank[a as usize])
                .then_with(|| analytics.degree[b as usize].cmp(&analytics.degree[a as usize]))
                .then_with(|| a.cmp(&b))
        }),
    }
    indices.truncate(limit);
    Some(indices)
}

/// Build slim JSON topology payload directly from SoA arrays (no re-parsing).
pub fn build_topology_json(
    part: &GraphPartition,
    analytics: &GraphAnalytics,
    coords: &[[f32; 2]],
    layout_name: &str,
    max_nodes: Option<usize>,
    rank: &str,
    as_of: Option<i32>,
) -> Value {
    let selected = select_top_k_indices(part, analytics, max_nodes, rank, as_of);
    let truncated = selected.is_some();
    let art_set: FxHashSet<u32> = analytics.articulation_nodes.iter().copied().collect();
    let bridge_set: FxHashSet<u32> = analytics.bridge_edges.iter().copied().collect();

    let node_list: Vec<u32> = match &selected {
        Some(list) => list.clone(),
        None => (0..part.nodes.len() as u32)
            .filter(|&i| part.node_visible_at(i, as_of))
            .collect(),
    };
    let node_set: FxHashSet<u32> = node_list.iter().copied().collect();

    let mut nodes_json = Vec::with_capacity(node_list.len());
    for ni in &node_list {
        let i = *ni as usize;
        let [x, y] = coords.get(i).copied().unwrap_or([0.0, 0.0]);
        let audit_status = match part.nodes.audit_flag[i] {
            1 => Some("alive"),
            2 => Some("dead"),
            3 => Some("uncertain"),
            _ => None,
        };
        nodes_json.push(json!({
            "id": part.node_id(*ni),
            "label": part.node_label(*ni),
            "type": part.node_type(*ni),
            "x": (x * 10.0).round() / 10.0,
            "y": (y * 10.0).round() / 10.0,
            "degree": analytics.degree[i],
            "pagerank": ((analytics.pagerank[i] as f64) * 1_000_000.0).round() / 1_000_000.0,
            "betweenness": ((analytics.betweenness[i] as f64) * 100_000.0).round() / 100_000.0,
            "clustering": ((analytics.clustering[i] as f64) * 10_000.0).round() / 10_000.0,
            "community": analytics.community_ids[i],
            "confidence": part.nodes.confidence[i],
            "status": part.nodes.status[i].as_str(),
            "audit_status": audit_status,
            "conflict_flag": part.nodes.has_conflict[i],
            "is_articulation": art_set.contains(ni),
            "xref_count": part.nodes.xref_count[i],
        }));
    }

    let mut edges_json = Vec::with_capacity(part.edges.len());
    for ei in 0..part.edges.len() {
        let eu = ei as u32;
        if !part.edge_visible_at(eu, as_of) {
            continue;
        }
        let s = part.edges.src[ei];
        let d = part.edges.dst[ei];
        if s == INVALID_NODE_IDX || d == INVALID_NODE_IDX {
            continue;
        }
        if !node_set.contains(&s) || !node_set.contains(&d) {
            continue;
        }
        let f = part.edges.flags[ei];
        edges_json.push(json!({
            "id": part.edge_id(eu),
            "src": part.node_id(s),
            "dst": part.node_id(d),
            "rel": part.edge_rel(eu),
            "dir": if f.is_directed() { "directed" } else { "symmetric" },
            "polarity": f.polarity().as_str(),
            "status": f.status().as_str(),
            "confidence": part.edges.confidence[ei],
            "conflict_flag": f.has_conflict(),
            "is_bridge": bridge_set.contains(&eu),
        }));
    }

    let xrefs: Vec<Value> = part
        .xrefs
        .iter()
        .map(|xr| {
            json!({
                "src_node": xr.src_node,
                "target_graph": xr.target_graph,
                "target_node": xr.target_node,
            })
        })
        .collect();

    json!({
        "graph_id": part.graph_id,
        "layout": layout_name,
        "truncated": truncated,
        "rank": rank,
        "total_nodes": part.nodes.len(),
        "total_edges": part.edges.len(),
        "shown_nodes": nodes_json.len(),
        "shown_edges": edges_json.len(),
        "meta": {
            "graph_id": part.graph_id,
            "title": part.meta.title,
            "domain": part.meta.domain,
            "tags": part.meta.tags,
            "updated_at": part.meta.updated_at,
            "node_count": part.nodes.len(),
            "edge_count": part.edges.len(),
            "conflict_count": part.conflicts.len(),
            "open_conflict_count": part.open_conflict_count,
            "legacy_deltas_merged": part.meta.legacy_deltas_merged,
            "community_count": analytics.community_count,
            "modularity": (analytics.modularity * 10_000.0).round() / 10_000.0,
        },
        "nodes": nodes_json,
        "edges": edges_json,
        "xrefs": xrefs,
    })
}

pub fn build_topology_binary(
    part: &GraphPartition,
    analytics: &GraphAnalytics,
    coords: &[[f32; 2]],
    max_nodes: Option<usize>,
    rank: &str,
    as_of: Option<i32>,
) -> Vec<u8> {
    let selected = select_top_k_indices(part, analytics, max_nodes, rank, as_of);
    encode_partition_kgb1(part, analytics, coords, selected.as_deref(), as_of)
}

/// Build the Insights workspace JSON payload for a partition.
pub fn build_insights_json(part: &GraphPartition, analytics: &GraphAnalytics) -> Value {
    let n = part.nodes.len();
    let rank_indices = |sort_by: &str| -> Vec<Value> {
        let mut idxs: Vec<usize> = (0..n).collect();
        match sort_by {
            "betweenness" => idxs.sort_by(|&a, &b| {
                analytics.betweenness[b]
                    .total_cmp(&analytics.betweenness[a])
                    .then_with(|| analytics.degree[b].cmp(&analytics.degree[a]))
            }),
            "degree" => idxs.sort_by(|&a, &b| {
                analytics.degree[b]
                    .cmp(&analytics.degree[a])
                    .then_with(|| analytics.pagerank[b].total_cmp(&analytics.pagerank[a]))
            }),
            _ => idxs.sort_by(|&a, &b| {
                analytics.pagerank[b]
                    .total_cmp(&analytics.pagerank[a])
                    .then_with(|| analytics.degree[b].cmp(&analytics.degree[a]))
            }),
        }
        idxs.into_iter()
            .take(50)
            .map(|i| {
                let ni = i as u32;
                json!({
                    "id": part.node_id(ni),
                    "label": part.node_label(ni),
                    "type": part.node_type(ni),
                    "pagerank": ((analytics.pagerank[i] as f64) * 1_000_000.0).round() / 1_000_000.0,
                    "betweenness": ((analytics.betweenness[i] as f64) * 100_000.0).round() / 100_000.0,
                    "degree": analytics.degree[i],
                    "clustering": ((analytics.clustering[i] as f64) * 10_000.0).round() / 10_000.0,
                    "community": analytics.community_ids[i],
                })
            })
            .collect()
    };

    // Group Louvain community summaries.
    let mut comm_members: Vec<Vec<usize>> = vec![Vec::new(); analytics.community_count];
    for (i, &c) in analytics.community_ids.iter().enumerate() {
        if (c as usize) < comm_members.len() {
            comm_members[c as usize].push(i);
        }
    }
    let communities: Vec<Value> = comm_members
        .into_iter()
        .enumerate()
        .map(|(cid, mut members)| {
            members.sort_by(|&a, &b| {
                analytics.pagerank[b]
                    .total_cmp(&analytics.pagerank[a])
                    .then_with(|| analytics.degree[b].cmp(&analytics.degree[a]))
            });
            let top_nodes: Vec<Value> = members
                .iter()
                .take(5)
                .map(|&i| {
                    json!({
                        "id": part.node_id(i as u32),
                        "label": part.node_label(i as u32),
                        "type": part.node_type(i as u32),
                    })
                })
                .collect();
            let member_ids: Vec<&str> = members.iter().map(|&i| part.node_id(i as u32)).collect();
            json!({
                "id": cid,
                "size": member_ids.len(),
                "top_nodes": top_nodes,
                "node_ids": member_ids,
            })
        })
        .collect();

    let articulations: Vec<Value> = analytics
        .articulation_nodes
        .iter()
        .map(|&ni| {
            json!({
                "id": part.node_id(ni),
                "label": part.node_label(ni),
                "type": part.node_type(ni),
                "degree": analytics.degree[ni as usize],
            })
        })
        .collect();

    let bridges: Vec<Value> = analytics
        .bridge_edges
        .iter()
        .map(|&ei| {
            let i = ei as usize;
            json!({
                "id": part.edge_id(ei),
                "src": part.interner.resolve(part.edges.src_sym[i]),
                "dst": part.interner.resolve(part.edges.dst_sym[i]),
                "rel": part.edge_rel(ei),
                "confidence": part.edges.confidence[i],
            })
        })
        .collect();

    let ep = &analytics.epistemic;
    let active_edges = (0..part.edges.len())
        .filter(|&i| part.edges.flags[i].is_active())
        .count();

    json!({
        "graph_id": part.graph_id,
        "title": part.meta.title,
        "summary": {
            "node_count": n,
            "edge_count": part.edges.len(),
            "active_edge_count": active_edges,
            "density": (analytics.density * 100_000.0).round() / 100_000.0,
            "community_count": analytics.community_count,
            "modularity": (analytics.modularity * 10_000.0).round() / 10_000.0,
            "avg_clustering": (analytics.avg_clustering * 10_000.0).round() / 10_000.0,
            "triangle_count": analytics.triangle_count,
            "wcc_count": analytics.wcc_count,
            "largest_wcc_size": analytics.largest_wcc_size,
            "scc_count": analytics.scc_count,
            "nontrivial_scc_count": analytics.nontrivial_sccs.len(),
            "articulation_count": articulations.len(),
            "bridge_count": bridges.len(),
            "contradiction_count": ep.total_contradictions,
            "open_conflict_count": part.open_conflict_count,
            "causal_cycle_count": ep.causal_cycles.len(),
            "calibration_anomaly_count": ep.calibration_anomalies.len(),
        },
        "centrality": {
            "pagerank": rank_indices("pagerank"),
            "betweenness": rank_indices("betweenness"),
            "degree": rank_indices("degree"),
        },
        "communities": communities,
        "structural": {
            "articulation_points": articulations,
            "bridges": bridges,
        },
        "epistemic": {
            "confidence_bands": ep.confidence_bands,
            "evidence_tier_counts": ep.evidence_tier_counts,
            "min_valid_from": ep.min_valid_from,
            "max_valid_from": ep.max_valid_from,
            "opposing_polarity_pairs": ep.opposing_polarity_pairs,
            "unflagged_contradicts": ep.unflagged_contradicts,
            "supersession_issues": ep.supersession_issues,
            "causal_cycles": ep.causal_cycles,
            "calibration_anomalies": ep.calibration_anomalies,
        }
    })
}

/// Combined Universe partition input slice item.
pub type CombinedPartitionEntry<'a> = (&'a GraphPartition, &'a GraphAnalytics, &'a [[f32; 2]], [f32; 2]);

/// Combined Universe binary encoder spanning multiple partitions with cluster bounding boxes.
pub fn build_combined_binary(
    partitions: &[CombinedPartitionEntry<'_>],
    max_nodes: Option<usize>,
    rank: &str,
) -> (Vec<u8>, Value) {
    let mut all_nodes = Vec::new();
    let mut all_edges = Vec::new();
    let mut clusters = Vec::new();
    let mut global_map: FxHashMap<(String, String), u32> = FxHashMap::default();
    let mut total_nodes = 0usize;
    let mut total_edges = 0usize;

    // If max_nodes is specified, allocate proportionally across partitions without exceeding max_nodes.
    let raw_total: usize = partitions.iter().map(|(p, ..)| p.nodes.len()).sum();
    let truncating = max_nodes.is_some_and(|m| m > 0 && m < raw_total);
    let mut quotas: Vec<Option<usize>> = Vec::with_capacity(partitions.len());
    if truncating {
        let budget = max_nodes.unwrap();
        let mut allocated = 0usize;
        let mut caps: Vec<usize> = partitions
            .iter()
            .map(|(p, ..)| {
                let share = ((p.nodes.len() as f64 / raw_total.max(1) as f64) * budget as f64)
                    .floor() as usize;
                let c = share.min(p.nodes.len());
                allocated += c;
                c
            })
            .collect();
        // Distribute any leftover budget round-robin (or at least 1 per non-empty partition).
        let mut rem = budget.saturating_sub(allocated);
        for (i, (p, ..)) in partitions.iter().enumerate() {
            if rem == 0 {
                break;
            }
            if caps[i] < p.nodes.len() {
                caps[i] += 1;
                rem -= 1;
            }
        }
        // Handle edge case where all partitions had floor==0 and rem remained > 0.
        let mut idx = 0usize;
        while rem > 0 && !partitions.is_empty() {
            let p_len = partitions[idx % partitions.len()].0.nodes.len();
            if caps[idx % partitions.len()] < p_len {
                caps[idx % partitions.len()] += 1;
                rem -= 1;
            }
            idx += 1;
            if idx > partitions.len() * (budget + 1) {
                break;
            }
        }
        for c in caps {
            quotas.push(Some(c));
        }
    } else {
        quotas.resize(partitions.len(), None);
    }

    for (p_idx, &(part, analytics, coords, offset)) in partitions.iter().enumerate() {
        total_nodes += part.nodes.len();
        total_edges += part.edges.len();
        let quota = quotas[p_idx];
        let idxs: Vec<u32> = if quota == Some(0) {
            Vec::new()
        } else {
            let selected = select_top_k_indices(part, analytics, quota, rank, None);
            match selected {
                Some(list) => list,
                None => (0..part.nodes.len() as u32).collect(),
            }
        };

        let art_set: FxHashSet<u32> = analytics.articulation_nodes.iter().copied().collect();
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut local_to_global: FxHashMap<u32, u32> = FxHashMap::default();

        for ni in idxs {
            let nu = ni as usize;
            let [lx, ly] = coords.get(nu).copied().unwrap_or([0.0, 0.0]);
            let x = lx + offset[0];
            let y = ly + offset[1];
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);

            let g_idx = all_nodes.len() as u32;
            local_to_global.insert(ni, g_idx);
            let raw_id = part.node_id(ni).to_string();
            let combined_id = format!("{}::{}", part.graph_id, raw_id);
            global_map.insert((part.graph_id.clone(), raw_id), g_idx);

            let mut nf = (part.nodes.status[nu] as u16) & NF_STATUS_MASK;
            if part.nodes.has_conflict[nu] {
                nf |= NF_CONFLICT;
            }
            if art_set.contains(&ni) {
                nf |= NF_ARTICULATION;
            }
            nf |= (part.nodes.audit_flag[nu] as u16 & 0b11) << NF_AUDIT_SHIFT;
            if part.nodes.xref_count[nu] > 0 {
                nf |= NF_HAS_XREF;
            }

            all_nodes.push(BinaryNodeInput {
                id: combined_id,
                label: part.node_label(ni).to_string(),
                type_name: part.node_type(ni).to_string(),
                x,
                y,
                pagerank: analytics.pagerank.get(nu).copied().unwrap_or(0.0),
                betweenness: analytics.betweenness.get(nu).copied().unwrap_or(0.0),
                confidence: part.nodes.confidence[nu],
                degree: analytics.degree.get(nu).copied().unwrap_or(0),
                community: 0,
                flags: nf,
            });
        }

        if min_x.is_finite() {
            clusters.push(ClusterBox {
                id: part.graph_id.clone(),
                label: part.meta.title.clone(),
                min_x: min_x - 60.0,
                min_y: min_y - 60.0,
                max_x: max_x + 60.0,
                max_y: max_y + 60.0,
            });
        }

        for ei in 0..part.edges.len() {
            let s = part.edges.src[ei];
            let d = part.edges.dst[ei];
            let (Some(&gs), Some(&gd)) = (local_to_global.get(&s), local_to_global.get(&d)) else {
                continue;
            };
            let f = part.edges.flags[ei];
            let mut ef = 0u16;
            if f.is_directed() {
                ef |= EF_DIRECTED;
            }
            if f.is_refuted() {
                ef |= EF_REFUTED;
            }
            ef |= ((f.status() as u16) & 0b11) << EF_STATUS_SHIFT;
            if f.has_conflict() {
                ef |= EF_CONFLICT;
            }
            all_edges.push(BinaryEdgeInput {
                id: format!("{}::{}", part.graph_id, part.edge_id(ei as u32)),
                src: gs,
                dst: gd,
                rel_name: part.edge_rel(ei as u32).to_string(),
                confidence: part.edges.confidence[ei],
                flags: ef,
            });
        }
    }

    // Add cross-graph xref bridges.
    let mut xref_bridges = 0usize;
    for &(part, ..) in partitions {
        for xr in &part.xrefs {
            if let (Some(&gs), Some(&gd)) = (
                global_map.get(&(part.graph_id.clone(), xr.src_node.clone())),
                global_map.get(&(xr.target_graph.clone(), xr.target_node.clone())),
            ) {
                all_edges.push(BinaryEdgeInput {
                    id: format!("xref::{}::{}->{}:{}", part.graph_id, xr.src_node, xr.target_graph, xr.target_node),
                    src: gs,
                    dst: gd,
                    rel_name: "xref".to_string(),
                    confidence: 0.9,
                    flags: EF_XREF_BRIDGE,
                });
                xref_bridges += 1;
            }
        }
    }

    let nodes_json: Vec<Value> = all_nodes
        .iter()
        .map(|nd| {
            json!({
                "id": nd.id,
                "label": nd.label,
                "type": nd.type_name,
                "x": (nd.x * 10.0).round() / 10.0,
                "y": (nd.y * 10.0).round() / 10.0,
                "pagerank": nd.pagerank,
                "betweenness": nd.betweenness,
                "confidence": nd.confidence,
                "degree": nd.degree,
            })
        })
        .collect();
    let edges_json: Vec<Value> = all_edges
        .iter()
        .map(|ed| {
            json!({
                "id": ed.id,
                "src": all_nodes[ed.src as usize].id,
                "dst": all_nodes[ed.dst as usize].id,
                "rel": ed.rel_name,
                "is_xref": (ed.flags & EF_XREF_BRIDGE) != 0,
                "confidence": ed.confidence,
            })
        })
        .collect();
    let clusters_json: Vec<Value> = clusters
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "label": c.label,
                "min_x": c.min_x,
                "min_y": c.min_y,
                "max_x": c.max_x,
                "max_y": c.max_y,
            })
        })
        .collect();

    let bin = encode_kgb1(&all_nodes, &all_edges, 1, &clusters);
    let json_val = json!({
        "truncated": truncating,
        "rank": rank,
        "total_nodes": total_nodes,
        "total_edges": total_edges,
        "shown_nodes": all_nodes.len(),
        "shown_edges": all_edges.len(),
        "xref_bridges": xref_bridges,
        "clusters": clusters_json,
        "nodes": nodes_json,
        "edges": edges_json,
    });
    (bin, json_val)
}
