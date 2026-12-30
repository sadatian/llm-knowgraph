//! Unified `WorkspaceIndex` orchestrating parallel partition builds, incremental updates,
//! catalog/combined universe projections, diagnostics, archive inventory, and BM25F search.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock};

use crate::diagnostics::{diagnose_partition, diagnose_repository};
use crate::fingerprint::{compute_fingerprint, diff_manifest, RepoFingerprint, RepoInventory};
use crate::graph::GraphPartition;
use crate::ingest::ingest_partition;
use crate::layout::{compute_catalog_layout, compute_combined_offsets, compute_layout, normalize_layout_name};
use crate::projection::{build_combined_binary, build_insights_json, build_topology_binary, build_topology_json};
use crate::schema::{compile_schema_artifact, parse_archive_filename, SCHEMA_VERSION};
use crate::science::{compute_graph_analytics, GraphAnalytics};
use crate::search::{SearchIndex, SearchQuery};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveEntry {
    pub filename: String,
    pub relpath: String,
    pub stem: String,
    pub kind: String, // "graph" | "delta" | "other"
    pub archived_at: String,
    pub size_bytes: u64,
}

/// Single compiled partition with cached analytics, primary `force` coordinates,
/// lazily-computed secondary layouts (`hierarchical`, `radial`, `clustered`), and diagnostics.
#[derive(Debug)]
pub struct CompiledPartition {
    pub partition: GraphPartition,
    pub analytics: GraphAnalytics,
    pub force_coords: Vec<[f32; 2]>,
    lazy_coords: RwLock<HashMap<&'static str, Vec<[f32; 2]>>>,
    pub diagnostics_summary: Value,
    pub diagnostics_findings: Vec<Value>,
    pub insights_json: Value,
}

impl CompiledPartition {
    pub fn compile(
        graph_id: String,
        relpath: String,
        graph_bytes: &[u8],
        legacy_deltas: &[(String, &[u8])],
        schema: Option<&Map<String, Value>>,
        index_entry: Option<&Map<String, Value>>,
    ) -> Self {
        let partition = ingest_partition(&graph_id, &relpath, graph_bytes, legacy_deltas, schema);
        let analytics = compute_graph_analytics(&partition);
        let force_coords = compute_layout(&partition, &analytics, "force");
        let (diagnostics_summary, diagnostics_findings) =
            diagnose_partition(&partition, &analytics.epistemic, schema, index_entry);
        let insights_json = build_insights_json(&partition, &analytics);
        Self {
            partition,
            analytics,
            force_coords,
            lazy_coords: RwLock::new(HashMap::new()),
            diagnostics_summary,
            diagnostics_findings,
            insights_json,
        }
    }

    pub fn coords_for(&self, layout: &str) -> Vec<[f32; 2]> {
        let norm = normalize_layout_name(Some(layout));
        if norm == "force" {
            return self.force_coords.clone();
        }
        if let Ok(guard) = self.lazy_coords.read() {
            if let Some(c) = guard.get(norm) {
                return c.clone();
            }
        }
        let computed = compute_layout(&self.partition, &self.analytics, norm);
        if let Ok(mut guard) = self.lazy_coords.write() {
            guard.entry(norm).or_insert_with(|| computed.clone());
        }
        computed
    }

    pub fn topology_json(
        &self,
        layout: &str,
        max_nodes: Option<usize>,
        rank: &str,
        as_of: Option<i32>,
    ) -> Value {
        let norm = normalize_layout_name(Some(layout));
        let coords = self.coords_for(norm);
        build_topology_json(&self.partition, &self.analytics, &coords, norm, max_nodes, rank, as_of)
    }

    pub fn topology_bin(
        &self,
        layout: &str,
        max_nodes: Option<usize>,
        rank: &str,
        as_of: Option<i32>,
    ) -> Vec<u8> {
        let norm = normalize_layout_name(Some(layout));
        let coords = self.coords_for(norm);
        build_topology_binary(&self.partition, &self.analytics, &coords, max_nodes, rank, as_of)
    }
}

/// Immutable compiled workspace snapshot (swapped atomically via `ArcSwap` in `knowgraph-rs`).
#[derive(Debug)]
pub struct WorkspaceIndex {
    pub fingerprint: RepoFingerprint,
    pub schema_version: String,
    pub raw_schema: Option<Map<String, Value>>,
    pub schema_artifact: Value,
    pub partitions: BTreeMap<String, Arc<CompiledPartition>>,
    pub search: Arc<SearchIndex>,
    pub catalog_json: Value,
    pub combined_bin: Vec<u8>,
    pub combined_json: Value,
    pub diagnostics_json: Value,
    pub workspace_diagnostics_summary: Value,
    pub workspace_diagnostics_findings: Vec<Value>,
    pub archive_entries: Vec<ArchiveEntry>,
    pub index_by_partition: BTreeMap<String, Map<String, Value>>,
}

pub struct RawPartitionInput {
    pub graph_id: String,
    pub relpath: String,
    pub graph_bytes: Vec<u8>,
    pub legacy_deltas: Vec<(String, Vec<u8>)>,
}

impl WorkspaceIndex {
    /// Build or incrementally update a `WorkspaceIndex` from fetched dirty partition payloads.
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        inv: &RepoInventory,
        prev: Option<&WorkspaceIndex>,
        raw_schema: Option<Map<String, Value>>,
        raw_index: Option<Map<String, Value>>,
        fetched_partitions: Vec<RawPartitionInput>,
        force_full: bool,
    ) -> Self {
        let fp = compute_fingerprint(inv);
        let diff = diff_manifest(&fp, if force_full { None } else { prev.map(|p| &p.fingerprint) });

        let mut index_by_partition = BTreeMap::new();
        if let Some(Value::Array(graphs)) = raw_index.as_ref().and_then(|m| m.get("graphs")) {
            for entry in graphs {
                if let Some(obj) = entry.as_object() {
                    if let Some(gid) = obj.get("graph_id").and_then(Value::as_str) {
                        index_by_partition.insert(gid.to_string(), obj.clone());
                    }
                }
            }
        }

        let schema_ref = raw_schema.as_ref();

        // Compile dirty partitions in parallel on native (rayon) or sequentially on WASM.
        #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
        let newly_compiled: Vec<(String, Arc<CompiledPartition>)> = {
            use rayon::prelude::*;
            fetched_partitions
                .into_par_iter()
                .map(|inp| {
                    let deltas_ref: Vec<(String, &[u8])> = inp
                        .legacy_deltas
                        .iter()
                        .map(|(p, b)| (p.clone(), b.as_slice()))
                        .collect();
                    let ie = index_by_partition.get(&inp.graph_id);
                    let cp = CompiledPartition::compile(
                        inp.graph_id.clone(),
                        inp.relpath,
                        &inp.graph_bytes,
                        &deltas_ref,
                        schema_ref,
                        ie,
                    );
                    (inp.graph_id, Arc::new(cp))
                })
                .collect()
        };

        #[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
        let newly_compiled: Vec<(String, Arc<CompiledPartition>)> = fetched_partitions
            .into_iter()
            .map(|inp| {
                let deltas_ref: Vec<(String, &[u8])> = inp
                    .legacy_deltas
                    .iter()
                    .map(|(p, b)| (p.clone(), b.as_slice()))
                    .collect();
                let ie = index_by_partition.get(&inp.graph_id);
                let cp = CompiledPartition::compile(
                    inp.graph_id.clone(),
                    inp.relpath,
                    &inp.graph_bytes,
                    &deltas_ref,
                    schema_ref,
                    ie,
                );
                (inp.graph_id, Arc::new(cp))
            })
            .collect();

        // Carry forward unchanged partitions with zero re-parsing!
        let mut partitions: BTreeMap<String, Arc<CompiledPartition>> = BTreeMap::new();
        let mut search = if let Some(p) = prev.filter(|_| !diff.full_rebuild && !force_full) {
            (*p.search).clone()
        } else {
            SearchIndex::default()
        };

        if let Some(p) = prev.filter(|_| !diff.full_rebuild && !force_full) {
            for (gid, cp) in &p.partitions {
                if !diff.deleted_partitions.contains(gid) && !diff.dirty_partitions.contains(gid) {
                    partitions.insert(gid.clone(), Arc::clone(cp));
                }
            }
            for del in &diff.deleted_partitions {
                search.remove_partition(del);
            }
        }

        for (gid, cp) in newly_compiled {
            search.replace_partition(&gid, &cp.partition);
            partitions.insert(gid, cp);
        }

        // Observed live type/predicate counts for Schema & Ontology view.
        let mut obs_nodes: BTreeMap<String, usize> = BTreeMap::new();
        let mut obs_edges: BTreeMap<String, usize> = BTreeMap::new();
        for cp in partitions.values() {
            for ni in 0..cp.partition.nodes.len() {
                *obs_nodes
                    .entry(cp.partition.node_type(ni as u32).to_string())
                    .or_insert(0) += 1;
            }
            for ei in 0..cp.partition.edges.len() {
                *obs_edges
                    .entry(cp.partition.edge_rel(ei as u32).to_string())
                    .or_insert(0) += 1;
            }
        }
        let schema_artifact = compile_schema_artifact(schema_ref, &obs_nodes, &obs_edges);
        let schema_version = schema_artifact["schema_version"]
            .as_str()
            .unwrap_or(SCHEMA_VERSION)
            .to_string();

        // Cross-graph links & Catalog view
        let graph_ids: Vec<String> = partitions.keys().cloned().collect();
        let mut edge_weights: BTreeMap<(String, String), usize> = BTreeMap::new();
        let mut pair_list: Vec<(String, String)> = Vec::new();
        for cp in partitions.values() {
            for xr in &cp.partition.xrefs {
                if partitions.contains_key(&xr.target_graph) {
                    let key = (cp.partition.graph_id.clone(), xr.target_graph.clone());
                    *edge_weights.entry(key.clone()).or_insert(0) += 1;
                    pair_list.push(key);
                }
            }
        }
        let catalog_coords = compute_catalog_layout(&graph_ids, &pair_list);
        let mut catalog_items = Vec::with_capacity(partitions.len());
        let mut total_nodes = 0usize;
        let mut total_edges = 0usize;
        let mut total_open_conflicts = 0usize;
        let mut total_legacy_deltas = 0usize;

        for (gid, cp) in &partitions {
            let p = &cp.partition;
            let [x, y] = catalog_coords.get(gid).copied().unwrap_or([0.0, 0.0]);
            total_nodes += p.nodes.len();
            total_edges += p.edges.len();
            total_open_conflicts += p.open_conflict_count;
            total_legacy_deltas += p.meta.legacy_deltas_merged;

            let ie = index_by_partition.get(gid);
            let mut drift_flags = Vec::new();
            if let Some(m) = ie {
                if let Some(n) = m.get("node_count").and_then(Value::as_u64) {
                    if n as usize != p.nodes.len() {
                        drift_flags.push(format!("nodes {n}->{}", p.nodes.len()));
                    }
                }
                if let Some(e) = m.get("edge_count").and_then(Value::as_u64) {
                    if e as usize != p.edges.len() {
                        drift_flags.push(format!("edges {e}->{}", p.edges.len()));
                    }
                }
            }

            catalog_items.push(json!({
                "graph_id": gid,
                "title": p.meta.title,
                "domain": p.meta.domain,
                "summary": p.meta.summary,
                "tags": p.meta.tags,
                "updated_at": p.meta.updated_at,
                "node_count": p.nodes.len(),
                "edge_count": p.edges.len(),
                "conflict_count": p.conflicts.len(),
                "open_conflict_count": p.open_conflict_count,
                "community_count": cp.analytics.community_count,
                "modularity": (cp.analytics.modularity * 10_000.0).round() / 10_000.0,
                "contradiction_count": cp.analytics.epistemic.total_contradictions,
                "legacy_deltas_merged": p.meta.legacy_deltas_merged,
                "diagnostics_status": cp.diagnostics_summary["status"],
                "fail_count": cp.diagnostics_summary["fail_count"],
                "warn_count": cp.diagnostics_summary["warn_count"],
                "index_drift": drift_flags,
                "x": (x * 10.0).round() / 10.0,
                "y": (y * 10.0).round() / 10.0,
            }));
        }

        let catalog_links: Vec<Value> = edge_weights
            .into_iter()
            .map(|((src, dst), weight)| json!({ "src": src, "dst": dst, "weight": weight }))
            .collect();

        let catalog_json = json!({
            "schema_version": schema_version,
            "graph_count": partitions.len(),
            "kpis": {
                "graph_count": partitions.len(),
                "node_count": total_nodes,
                "edge_count": total_edges,
                "open_conflict_count": total_open_conflicts,
                "cross_graph_links": catalog_links.len(),
                "legacy_deltas_merged": total_legacy_deltas,
            },
            "graphs": catalog_items,
            "links": catalog_links,
        });

        // Combined Universe layout & binary
        let sizes: Vec<(String, usize)> = partitions
            .iter()
            .map(|(gid, cp)| (gid.clone(), cp.partition.nodes.len()))
            .collect();
        let offsets = compute_combined_offsets(&sizes, &pair_list);
        let parts_slice: Vec<crate::projection::CombinedPartitionEntry<'_>> = partitions
            .iter()
            .map(|(gid, cp)| {
                (
                    &cp.partition,
                    &cp.analytics,
                    cp.force_coords.as_slice(),
                    offsets.get(gid).copied().unwrap_or([0.0, 0.0]),
                )
            })
            .collect();
        let (combined_bin, combined_json) = build_combined_binary(&parts_slice, None, "pagerank");

        // Workspace-wide diagnostics report (single unified schema!)
        let (ws_sum, ws_findings) =
            diagnose_repository(inv, raw_index.as_ref(), schema_ref);
        let mut all_summaries = vec![ws_sum.clone()];
        let mut all_findings = ws_findings.clone();
        for cp in partitions.values() {
            all_summaries.push(cp.diagnostics_summary.clone());
            all_findings.extend(cp.diagnostics_findings.iter().cloned());
        }
        let fail_count: usize = all_summaries
            .iter()
            .map(|s| s["fail_count"].as_u64().unwrap_or(0) as usize)
            .sum();
        let warn_count: usize = all_summaries
            .iter()
            .map(|s| s["warn_count"].as_u64().unwrap_or(0) as usize)
            .sum();
        let info_count: usize = all_summaries
            .iter()
            .map(|s| s["info_count"].as_u64().unwrap_or(0) as usize)
            .sum();
        let overall_status = if fail_count > 0 {
            "fail"
        } else if warn_count > 0 {
            "warn"
        } else {
            "pass"
        };
        let diagnostics_json = json!({
            "overall_status": overall_status,
            "fail_count": fail_count,
            "warn_count": warn_count,
            "info_count": info_count,
            "graphs": all_summaries,
            "findings": all_findings,
        });

        // Archive inventory (zero upfront file downloads!)
        let mut archive_entries: Vec<ArchiveEntry> = inv
            .archive_files
            .iter()
            .map(|st| {
                let filename = st
                    .relpath
                    .strip_prefix("archive/")
                    .unwrap_or(&st.relpath)
                    .to_string();
                let (stem, ts) = match parse_archive_filename(&filename) {
                    Some((s, t, _)) => (s.to_string(), t.to_string()),
                    None => (filename.clone(), String::new()),
                };
                let kind = if stem.contains("__") {
                    "delta"
                } else if filename.ends_with(".jsonl") {
                    "graph"
                } else {
                    "other"
                };
                ArchiveEntry {
                    filename,
                    relpath: st.relpath.clone(),
                    stem,
                    kind: kind.to_string(),
                    archived_at: ts,
                    size_bytes: st.size_bytes,
                }
            })
            .collect();
        archive_entries.sort_by(|a, b| {
            b.archived_at
                .cmp(&a.archived_at)
                .then_with(|| a.filename.cmp(&b.filename))
        });

        Self {
            fingerprint: fp,
            schema_version,
            raw_schema,
            schema_artifact,
            partitions,
            search: Arc::new(search),
            catalog_json,
            combined_bin,
            combined_json,
            diagnostics_json,
            workspace_diagnostics_summary: ws_sum,
            workspace_diagnostics_findings: ws_findings,
            archive_entries,
            index_by_partition,
        }
    }

    pub fn search(&self, query: &SearchQuery<'_>) -> Vec<Value> {
        self.search.search(query)
    }

    /// Unified diagnostics JSON for either one partition or the entire workspace.
    pub fn diagnostics_for(&self, graph_id: Option<&str>) -> Option<Value> {
        let Some(gid) = graph_id else {
            return Some(self.diagnostics_json.clone());
        };
        let cp = self.partitions.get(gid)?;
        let fail_count = cp.diagnostics_summary["fail_count"].as_u64().unwrap_or(0);
        let warn_count = cp.diagnostics_summary["warn_count"].as_u64().unwrap_or(0);
        let info_count = cp.diagnostics_summary["info_count"].as_u64().unwrap_or(0);
        let status = cp.diagnostics_summary["status"].as_str().unwrap_or("pass");
        Some(json!({
            "overall_status": status,
            "fail_count": fail_count,
            "warn_count": warn_count,
            "info_count": info_count,
            "graphs": [cp.diagnostics_summary],
            "findings": cp.diagnostics_findings,
        }))
    }

    /// Structural diff between a live partition and an archived JSONL snapshot.
    pub fn diff_archive_bytes(&self, filename: &str, raw_bytes: &[u8]) -> Value {
        let stem = filename
            .split_once("__archived_")
            .map(|(s, _)| s)
            .unwrap_or(filename);
        if stem.contains("__") {
            return Value::Null;
        }
        let Some(cp) = self.partitions.get(stem) else {
            return Value::Null;
        };
        let archived = ingest_partition(stem, &format!("archive/{filename}"), raw_bytes, &[], self.raw_schema.as_ref());
        let arch_nodes: HashSet<String> = (0..archived.nodes.len() as u32)
            .map(|i| archived.node_id(i).to_string())
            .collect();
        let arch_edges: HashSet<String> = (0..archived.edges.len() as u32)
            .map(|i| archived.edge_id(i).to_string())
            .collect();
        let live_nodes: HashSet<String> = (0..cp.partition.nodes.len() as u32)
            .map(|i| cp.partition.node_id(i).to_string())
            .collect();
        let live_edges: HashSet<String> = (0..cp.partition.edges.len() as u32)
            .map(|i| cp.partition.edge_id(i).to_string())
            .collect();

        let mut added_nodes: Vec<String> = live_nodes.difference(&arch_nodes).cloned().collect();
        let mut removed_nodes: Vec<String> = arch_nodes.difference(&live_nodes).cloned().collect();
        let mut added_edges: Vec<String> = live_edges.difference(&arch_edges).cloned().collect();
        let mut removed_edges: Vec<String> = arch_edges.difference(&live_edges).cloned().collect();
        added_nodes.sort();
        removed_nodes.sort();
        added_edges.sort();
        removed_edges.sort();

        json!({
            "graph_id": stem,
            "archived_node_count": arch_nodes.len(),
            "live_node_count": live_nodes.len(),
            "added_nodes": added_nodes,
            "removed_nodes": removed_nodes,
            "archived_edge_count": arch_edges.len(),
            "live_edge_count": live_edges.len(),
            "added_edges": added_edges,
            "removed_edges": removed_edges,
        })
    }

    pub fn estimated_ram_bytes(&self) -> usize {
        self.partitions
            .values()
            .map(|cp| cp.partition.estimated_ram_bytes())
            .sum()
    }
}
