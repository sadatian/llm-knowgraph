//! Lock-free `ServedWorkspace` store wrapping `knowgraph_core::WorkspaceIndex`,
//! pre-compressed JSON/binary artifacts, bounded LRU projection cache, and async `StoreHandle`.

use arc_swap::ArcSwapOption;
use chrono::Utc;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use knowgraph_core::fingerprint::{compute_fingerprint, diff_manifest, scan_inventory};
use knowgraph_core::layout::normalize_layout_name;
use knowgraph_core::projection::build_combined_binary;
use knowgraph_core::workspace::{RawPartitionInput, WorkspaceIndex};

use crate::storage::{StorageBackend, StorageError};
use crate::store::precompressed::PrecompressedBytes;

const MAX_LRU_ENTRIES: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildReport {
    pub cache_hit: bool,
    pub full_rebuild: bool,
    pub dirty_partitions: Vec<String>,
    pub deleted_partitions: Vec<String>,
    pub total_partitions: usize,
    pub elapsed_ms: f64,
    pub global_hash: String,
    pub built_at: String,
}

#[derive(Debug, Default)]
pub struct ListRecordsParams<'a> {
    pub record_type: Option<&'a str>,
    pub node_type: Option<&'a str>,
    pub edge_rel: Option<&'a str>,
    pub status: Option<&'a str>,
    pub polarity: Option<&'a str>,
    pub evidence_tier: Option<&'a str>,
    pub min_confidence: Option<f64>,
    pub q: Option<&'a str>,
    pub sort_by: &'a str,
    pub sort_dir: &'a str,
    pub offset: usize,
    pub limit: usize,
    pub include_record: bool,
}

pub struct ServedPartitionArtifacts {
    pub force_json: PrecompressedBytes,
    pub force_bin: PrecompressedBytes,
    pub insights_json: PrecompressedBytes,
}

pub struct ServedWorkspace {
    pub index: Arc<WorkspaceIndex>,
    pub built_at: String,
    pub last_report: BuildReport,
    pub precompress: bool,
    pub schema: PrecompressedBytes,
    pub catalog: PrecompressedBytes,
    pub combined_json: PrecompressedBytes,
    pub combined_bin: PrecompressedBytes,
    pub diagnostics: PrecompressedBytes,
    pub partitions: BTreeMap<String, ServedPartitionArtifacts>,
    lru: Mutex<VecDeque<(String, PrecompressedBytes)>>,
}

impl ServedWorkspace {
    pub fn from_index(index: Arc<WorkspaceIndex>, last_report: BuildReport, precompress: bool) -> Self {
        let schema = PrecompressedBytes::from_json(&index.schema_artifact, precompress);
        let catalog = PrecompressedBytes::from_json(&index.catalog_json, precompress);
        let combined_json = PrecompressedBytes::from_json(&index.combined_json, precompress);
        let combined_bin = PrecompressedBytes::from_vec(index.combined_bin.clone(), precompress);
        let diagnostics = PrecompressedBytes::from_json(&index.diagnostics_json, precompress);

        let mut partitions = BTreeMap::new();
        for (gid, cp) in &index.partitions {
            let force_val = cp.topology_json("force", None, "pagerank", None);
            let force_bytes = cp.topology_bin("force", None, "pagerank", None);
            partitions.insert(
                gid.clone(),
                ServedPartitionArtifacts {
                    force_json: PrecompressedBytes::from_json(&force_val, precompress),
                    force_bin: PrecompressedBytes::from_vec(force_bytes, precompress),
                    insights_json: PrecompressedBytes::from_json(&cp.insights_json, precompress),
                },
            );
        }

        Self {
            built_at: last_report.built_at.clone(),
            index,
            last_report,
            precompress,
            schema,
            catalog,
            combined_json,
            combined_bin,
            diagnostics,
            partitions,
            lru: Mutex::new(VecDeque::with_capacity(MAX_LRU_ENTRIES)),
        }
    }

    pub fn etag(&self, graph_id: Option<&str>, variant: &str, tenant_key: &str) -> String {
        let hash = graph_id
            .and_then(|gid| self.index.fingerprint.partition_hashes.get(gid))
            .map(String::as_str)
            .unwrap_or(self.index.fingerprint.global_hash.as_str());
        let short_h = &hash[..hash.len().min(16)];
        let tk = &tenant_key[..tenant_key.len().min(12)];
        format!("\"{tk}-{short_h}-{variant}\"")
    }

    fn lru_get(&self, key: &str) -> Option<PrecompressedBytes> {
        let mut guard = self.lru.lock();
        let pos = guard.iter().position(|(k, _)| k == key)?;
        let item = guard.remove(pos)?;
        let cloned = item.1.clone();
        guard.push_back(item);
        Some(cloned)
    }

    fn lru_put(&self, key: String, val: PrecompressedBytes) {
        let mut guard = self.lru.lock();
        if let Some(pos) = guard.iter().position(|(k, _)| *k == key) {
            guard.remove(pos);
        } else if guard.len() >= MAX_LRU_ENTRIES {
            guard.pop_front();
        }
        guard.push_back((key, val));
    }

    /// Return precompressed combined universe overview (`max_nodes` / `rank` cached in LRU).
    pub fn get_overview(&self, max_nodes: Option<usize>, rank: &str, binary: bool) -> PrecompressedBytes {
        if max_nodes.is_none() {
            return if binary {
                self.combined_bin.clone()
            } else {
                self.combined_json.clone()
            };
        }
        let key = format!(
            "ov:k={}:r={rank}:b={}",
            max_nodes.unwrap_or(0),
            if binary { 1 } else { 0 }
        );
        if let Some(hit) = self.lru_get(&key) {
            return hit;
        }
        let sizes: Vec<(String, usize)> = self
            .index
            .partitions
            .iter()
            .map(|(gid, cp)| (gid.clone(), cp.partition.nodes.len()))
            .collect();
        let mut pairs = Vec::new();
        for cp in self.index.partitions.values() {
            for xr in &cp.partition.xrefs {
                if self.index.partitions.contains_key(&xr.target_graph) {
                    pairs.push((cp.partition.graph_id.clone(), xr.target_graph.clone()));
                }
            }
        }
        let offsets = knowgraph_core::layout::compute_combined_offsets(&sizes, &pairs);
        let entries: Vec<knowgraph_core::projection::CombinedPartitionEntry<'_>> = self
            .index
            .partitions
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
        let (bin, json_val) = build_combined_binary(&entries, max_nodes, rank);
        let built = if binary {
            PrecompressedBytes::from_vec(bin, self.precompress)
        } else {
            PrecompressedBytes::from_json(&json_val, self.precompress)
        };
        self.lru_put(key, built.clone());
        built
    }

    /// Return precompressed partition topology (`force` default prebuilt; others cached in LRU).
    pub fn get_topology(
        &self,
        graph_id: &str,
        layout: &str,
        max_nodes: Option<usize>,
        rank: &str,
        as_of: Option<i32>,
        binary: bool,
    ) -> Option<PrecompressedBytes> {
        let cp = self.index.partitions.get(graph_id)?;
        let norm = normalize_layout_name(Some(layout));
        if norm == "force" && max_nodes.is_none() && as_of.is_none() {
            let art = self.partitions.get(graph_id)?;
            return Some(if binary {
                art.force_bin.clone()
            } else {
                art.force_json.clone()
            });
        }
        let key = format!(
            "topo:{graph_id}:{norm}:k={}:r={rank}:t={}:b={}",
            max_nodes.unwrap_or(0),
            as_of.unwrap_or(0),
            if binary { 1 } else { 0 }
        );
        if let Some(hit) = self.lru_get(&key) {
            return Some(hit);
        }
        let built = if binary {
            let bytes = cp.topology_bin(norm, max_nodes, rank, as_of);
            PrecompressedBytes::from_vec(bytes, self.precompress)
        } else {
            let val = cp.topology_json(norm, max_nodes, rank, as_of);
            PrecompressedBytes::from_json(&val, self.precompress)
        };
        self.lru_put(key, built.clone());
        Some(built)
    }

    /// Paginated, filterable records table backed by compact SoA columns.
    /// Hydrates full JSON payloads from the LZ4 slab ONLY for the returned page slice.
    /// Returns `None` when `graph_id` does not exist (caller returns HTTP 404).
    pub fn list_records(&self, graph_id: &str, p: &ListRecordsParams<'_>) -> Option<Value> {
        let cp = self.index.partitions.get(graph_id)?;
        let part = &cp.partition;
        let q_lower = p.q.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);

        let want_type = p.record_type.map(str::trim).filter(|s| !s.is_empty());
        let want_ntype = p.node_type.map(str::trim).filter(|s| !s.is_empty());
        let want_rel = p.edge_rel.map(str::trim).filter(|s| !s.is_empty());
        let want_status = p.status.map(str::trim).filter(|s| !s.is_empty());
        let want_pol = p.polarity.map(str::trim).filter(|s| !s.is_empty());
        let want_ev = p.evidence_tier.map(str::trim).filter(|s| !s.is_empty());

        #[derive(Clone, Copy)]
        enum Ref<'a> {
            Node(u32, &'a str, &'a str, f32, &'a str, i32),
            Edge(u32, &'a str, &'a str, f32, &'a str, i32),
            Conflict(u32, &'a str, &'a str, &'a str, i32),
        }
        impl<'a> Ref<'a> {
            fn id(&self) -> &'a str {
                match self {
                    Ref::Node(_, id, ..) | Ref::Edge(_, id, ..) | Ref::Conflict(_, id, ..) => id,
                }
            }
            fn label(&self) -> &'a str {
                match self {
                    Ref::Node(_, _, l, ..) | Ref::Edge(_, _, l, ..) | Ref::Conflict(_, _, l, ..) => l,
                }
            }
            fn confidence(&self) -> f32 {
                match self {
                    Ref::Node(_, _, _, c, ..) | Ref::Edge(_, _, _, c, ..) => *c,
                    Ref::Conflict(..) => -1.0,
                }
            }
            fn status(&self) -> &'a str {
                match self {
                    Ref::Node(_, _, _, _, s, _) | Ref::Edge(_, _, _, _, s, _) | Ref::Conflict(_, _, _, s, _) => s,
                }
            }
            fn origin_line(&self) -> i32 {
                match self {
                    Ref::Node(_, _, _, _, _, l) | Ref::Edge(_, _, _, _, _, l) | Ref::Conflict(_, _, _, _, l) => *l,
                }
            }
        }

        let mut rows: Vec<Ref<'_>> = Vec::new();
        let include_nodes = want_type.is_none_or(|t| t == "node") && want_rel.is_none() && want_pol.is_none();
        let include_edges = want_type.is_none_or(|t| t == "edge") && want_ntype.is_none();
        let include_conflicts = want_type.is_none_or(|t| t == "conflict")
            && want_ntype.is_none()
            && want_rel.is_none()
            && want_pol.is_none()
            && want_ev.is_none()
            && p.min_confidence.is_none();

        if include_nodes {
            for ni in 0..part.nodes.len() {
                let nu = ni as u32;
                let id = part.node_id(nu);
                let label = part.node_label(nu);
                let ntype = part.node_type(nu);
                let status = part.nodes.status[ni].as_str();
                let ev = part.nodes.evidence_tier[ni].as_str();
                let conf = part.nodes.confidence[ni];
                if let Some(nt) = want_ntype {
                    if ntype != nt {
                        continue;
                    }
                }
                if let Some(st) = want_status {
                    if status != st {
                        continue;
                    }
                }
                if let Some(e) = want_ev {
                    if ev != e {
                        continue;
                    }
                }
                if let Some(mc) = p.min_confidence {
                    if (conf as f64) < mc {
                        continue;
                    }
                }
                if let Some(ref ql) = q_lower {
                    if !id.to_ascii_lowercase().contains(ql)
                        && !label.to_ascii_lowercase().contains(ql)
                        && !ntype.to_ascii_lowercase().contains(ql)
                    {
                        continue;
                    }
                }
                rows.push(Ref::Node(nu, id, label, conf, status, part.nodes.origin_line[ni] as i32));
            }
        }

        if include_edges {
            for ei in 0..part.edges.len() {
                let eu = ei as u32;
                let id = part.edge_id(eu);
                let rel = part.edge_rel(eu);
                let flags = part.edges.flags[ei];
                let status = flags.status().as_str();
                let pol = flags.polarity().as_str();
                let ev = part.edges.evidence_tier[ei].as_str();
                let conf = part.edges.confidence[ei];
                if let Some(wr) = want_rel {
                    if rel != wr {
                        continue;
                    }
                }
                if let Some(st) = want_status {
                    if status != st {
                        continue;
                    }
                }
                if let Some(wp) = want_pol {
                    if pol != wp {
                        continue;
                    }
                }
                if let Some(e) = want_ev {
                    if ev != e {
                        continue;
                    }
                }
                if let Some(mc) = p.min_confidence {
                    if (conf as f64) < mc {
                        continue;
                    }
                }
                if let Some(ref ql) = q_lower {
                    let src = part.interner.resolve(part.edges.src_sym[ei]);
                    let dst = part.interner.resolve(part.edges.dst_sym[ei]);
                    if !id.to_ascii_lowercase().contains(ql)
                        && !rel.to_ascii_lowercase().contains(ql)
                        && !src.to_ascii_lowercase().contains(ql)
                        && !dst.to_ascii_lowercase().contains(ql)
                    {
                        continue;
                    }
                }
                rows.push(Ref::Edge(eu, id, rel, conf, status, part.edges.origin_line[ei] as i32));
            }
        }

        if include_conflicts {
            for ci in 0..part.conflicts.len() {
                let cu = ci as u32;
                let id = part.conflict_id(cu);
                let status = part.conflicts.status[ci].as_str();
                let kind = part.conflicts.kind[ci].as_str();
                if let Some(st) = want_status {
                    if status != st {
                        continue;
                    }
                }
                if let Some(ref ql) = q_lower {
                    if !id.to_ascii_lowercase().contains(ql) && !kind.to_ascii_lowercase().contains(ql) {
                        continue;
                    }
                }
                rows.push(Ref::Conflict(cu, id, kind, status, part.conflicts.origin_line[ci] as i32));
            }
        }

        let desc = p.sort_dir.eq_ignore_ascii_case("desc");
        rows.sort_by(|a, b| {
            let ord = match p.sort_by {
                "label" => a.label().cmp(b.label()).then_with(|| a.id().cmp(b.id())),
                "confidence" => a.confidence().total_cmp(&b.confidence()).then_with(|| a.id().cmp(b.id())),
                "status" => a.status().cmp(b.status()).then_with(|| a.id().cmp(b.id())),
                "origin_line" => a.origin_line().cmp(&b.origin_line()).then_with(|| a.id().cmp(b.id())),
                _ => a.id().cmp(b.id()),
            };
            if desc { ord.reverse() } else { ord }
        });

        let total = rows.len();
        let start = p.offset.min(total);
        let end = start.saturating_add(p.limit).min(total);
        let mut items = Vec::with_capacity(end - start);

        for r in &rows[start..end] {
            match *r {
                Ref::Node(nu, id, label, conf, status, line) => {
                    let ni = nu as usize;
                    let origin_file = part.interner.resolve(part.nodes.origin_file[ni]);
                    let mut obj = json!({
                        "record_id": id,
                        "record_type": "node",
                        "node_type": part.node_type(nu),
                        "label": label,
                        "status": status,
                        "evidence_tier": part.nodes.evidence_tier[ni].as_str(),
                        "confidence": conf,
                        "degree": cp.analytics.degree[ni],
                        "pagerank": ((cp.analytics.pagerank[ni] as f64) * 1_000_000.0).round() / 1_000_000.0,
                        "community": cp.analytics.community_ids[ni],
                        "origin_file": origin_file,
                        "origin_line": line,
                    });
                    if p.include_record {
                        let map = part.slab.get_json_map(part.nodes.payload[ni]);
                        obj["record"] = Value::Object(map);
                    }
                    items.push(obj);
                }
                Ref::Edge(eu, id, rel, conf, status, line) => {
                    let ei = eu as usize;
                    let origin_file = part.interner.resolve(part.edges.origin_file[ei]);
                    let flags = part.edges.flags[ei];
                    let mut obj = json!({
                        "record_id": id,
                        "record_type": "edge",
                        "edge_rel": rel,
                        "src": part.interner.resolve(part.edges.src_sym[ei]),
                        "dst": part.interner.resolve(part.edges.dst_sym[ei]),
                        "label": rel,
                        "status": status,
                        "polarity": flags.polarity().as_str(),
                        "evidence_tier": part.edges.evidence_tier[ei].as_str(),
                        "confidence": conf,
                        "origin_file": origin_file,
                        "origin_line": line,
                    });
                    if p.include_record {
                        let map = part.slab.get_json_map(part.edges.payload[ei]);
                        obj["record"] = Value::Object(map);
                    }
                    items.push(obj);
                }
                Ref::Conflict(cu, id, kind, status, line) => {
                    let ci = cu as usize;
                    let origin_file = part.interner.resolve(part.conflicts.origin_file[ci]);
                    let mut obj = json!({
                        "record_id": id,
                        "record_type": "conflict",
                        "conflict_kind": kind,
                        "label": id,
                        "status": status,
                        "origin_file": origin_file,
                        "origin_line": line,
                    });
                    if p.include_record {
                        let map = part.slab.get_json_map(part.conflicts.payload[ci]);
                        obj["record"] = Value::Object(map);
                    }
                    items.push(obj);
                }
            }
        }

        Some(json!({
            "graph_id": graph_id,
            "total": total,
            "offset": p.offset,
            "limit": p.limit,
            "items": items,
        }))
    }

    pub fn get_record(&self, graph_id: &str, record_id: &str) -> Option<Value> {
        let cp = self.index.partitions.get(graph_id)?;
        let part = &cp.partition;
        let (rtype, line, record_val) = part.resolve_record_map(record_id)?;
        let mut out = json!({
            "graph_id": graph_id,
            "record_id": record_id,
            "record_type": rtype,
            "origin_line": line,
            "record": record_val,
        });
        if rtype == "node" {
            if let Some(nidx) = part.node_idx(record_id) {
                let ni = nidx as usize;
                let (incident, total_incident) = part.incident_edges_json(nidx, 50);
                out["origin_file"] = json!(part.interner.resolve(part.nodes.origin_file[ni]));
                out["incident_edges"] = Value::Array(incident);
                out["incident_edge_count"] = json!(total_incident);
                out["analytics"] = json!({
                    "degree": cp.analytics.degree[ni],
                    "pagerank": ((cp.analytics.pagerank[ni] as f64) * 1_000_000.0).round() / 1_000_000.0,
                    "betweenness": ((cp.analytics.betweenness[ni] as f64) * 100_000.0).round() / 100_000.0,
                    "clustering": ((cp.analytics.clustering[ni] as f64) * 10_000.0).round() / 10_000.0,
                    "community": cp.analytics.community_ids[ni],
                });
            }
        } else if rtype == "edge" {
            if let Some(eidx) = part.edge_idx(record_id) {
                let ei = eidx as usize;
                out["origin_file"] = json!(part.interner.resolve(part.edges.origin_file[ei]));
            }
        } else if rtype == "conflict" {
            if let Some(cidx) = part.conflict_idx(record_id) {
                let ci = cidx as usize;
                out["origin_file"] = json!(part.interner.resolve(part.conflicts.origin_file[ci]));
            }
        } else {
            out["origin_file"] = json!(part.meta.origin_file);
        }
        Some(out)
    }

    pub fn get_records_batch(&self, graph_id: &str, ids: &[String]) -> Option<Value> {
        if !self.index.partitions.contains_key(graph_id) {
            return None;
        }
        let mut records = Vec::with_capacity(ids.len().min(100));
        let mut missing = Vec::new();
        for id in ids.iter().take(100) {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                continue;
            }
            match self.get_record(graph_id, trimmed) {
                Some(rec) => records.push(rec),
                None => missing.push(trimmed.to_string()),
            }
        }
        Some(json!({
            "graph_id": graph_id,
            "count": records.len(),
            "records": records,
            "missing": missing,
        }))
    }
}

pub struct StoreHandle {
    pub storage: Arc<dyn StorageBackend>,
    pub precompress: bool,
    snapshot: ArcSwapOption<ServedWorkspace>,
    build_lock: tokio::sync::Mutex<()>,
}

impl StoreHandle {
    pub fn new(storage: Arc<dyn StorageBackend>, precompress: bool) -> Self {
        Self {
            storage,
            precompress,
            snapshot: ArcSwapOption::empty(),
            build_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn load(&self) -> Option<Arc<ServedWorkspace>> {
        self.snapshot.load_full()
    }

    pub async fn build(&self, force: bool) -> Result<BuildReport, StorageError> {
        let _guard = self.build_lock.lock().await;
        let started = Instant::now();
        let files = self.storage.list_files().await?;
        let inv = scan_inventory(files);
        let fp = compute_fingerprint(&inv);
        let prev = self.snapshot.load_full();
        let diff = diff_manifest(&fp, if force { None } else { prev.as_ref().map(|p| &p.index.fingerprint) });

        if !force && diff.is_clean_hit() {
            if let Some(existing) = prev {
                let rep = BuildReport {
                    cache_hit: true,
                    full_rebuild: false,
                    dirty_partitions: Vec::new(),
                    deleted_partitions: Vec::new(),
                    total_partitions: existing.index.partitions.len(),
                    elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
                    global_hash: fp.global_hash,
                    built_at: existing.built_at.clone(),
                };
                return Ok(rep);
            }
        }

        // Batch-fetch ONLY schema.json, index.json, and dirty partitions (graph + legacy deltas)
        let mut to_fetch: Vec<String> = Vec::new();
        if let Some(ref sf) = inv.schema_file {
            to_fetch.push(sf.relpath.clone());
        }
        if let Some(ref ix) = inv.index_file {
            to_fetch.push(ix.relpath.clone());
        }
        let mut dirty_sorted: Vec<String> = diff.dirty_partitions.iter().cloned().collect();
        dirty_sorted.sort();
        for gid in &dirty_sorted {
            if let Some(gf) = inv.graph_files.get(gid) {
                to_fetch.push(gf.relpath.clone());
            }
            if let Some(dlist) = inv.delta_files.get(gid) {
                for df in dlist {
                    to_fetch.push(df.relpath.clone());
                }
            }
        }

        let mut fetched_map: HashMap<String, Vec<u8>> = if to_fetch.is_empty() {
            HashMap::new()
        } else {
            self.storage.read_bytes_batch(&to_fetch).await?
        };

        let raw_schema = inv
            .schema_file
            .as_ref()
            .and_then(|sf| fetched_map.remove(&sf.relpath))
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.as_object().cloned());
        let raw_index = inv
            .index_file
            .as_ref()
            .and_then(|ix| fetched_map.remove(&ix.relpath))
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.as_object().cloned());

        let mut inputs = Vec::with_capacity(dirty_sorted.len());
        for gid in &dirty_sorted {
            let (relpath, graph_bytes) = if let Some(gf) = inv.graph_files.get(gid) {
                (
                    gf.relpath.clone(),
                    fetched_map.remove(&gf.relpath).unwrap_or_default(),
                )
            } else {
                (format!("graphs/{gid}.jsonl"), Vec::new())
            };
            let mut legacy_deltas = Vec::new();
            if let Some(dlist) = inv.delta_files.get(gid) {
                for df in dlist {
                    if let Some(bytes) = fetched_map.remove(&df.relpath) {
                        legacy_deltas.push((df.relpath.clone(), bytes));
                    }
                }
            }
            inputs.push(RawPartitionInput {
                graph_id: gid.clone(),
                relpath,
                graph_bytes,
                legacy_deltas,
            });
        }

        let mut deleted_sorted: Vec<String> = diff.deleted_partitions.iter().cloned().collect();
        deleted_sorted.sort();
        let full_rebuild = diff.full_rebuild || force;
        let precompress = self.precompress;
        let prev_idx = prev.as_ref().map(|p| Arc::clone(&p.index));

        let served = tokio::task::spawn_blocking(move || {
            let built_index = Arc::new(WorkspaceIndex::build(
                &inv,
                if full_rebuild { None } else { prev_idx.as_deref() },
                raw_schema,
                raw_index,
                inputs,
                full_rebuild,
            ));
            let built_at = Utc::now().to_rfc3339();
            let elapsed = started.elapsed();
            let report = BuildReport {
                cache_hit: false,
                full_rebuild,
                dirty_partitions: dirty_sorted,
                deleted_partitions: deleted_sorted,
                total_partitions: built_index.partitions.len(),
                elapsed_ms: (elapsed.as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0,
                global_hash: built_index.fingerprint.global_hash.clone(),
                built_at,
            };
            let ws = ServedWorkspace::from_index(built_index, report.clone(), precompress);
            (Arc::new(ws), report, elapsed)
        })
        .await
        .map_err(|e| StorageError(format!("Workspace build task failed: {e}")))?;

        crate::metrics::global().record_compile_duration(served.2);
        self.snapshot.store(Some(served.0));
        Ok(served.1)
    }
}
