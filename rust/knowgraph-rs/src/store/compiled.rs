//! Immutable lock-free CompiledStore (ArcSwap) and incremental AOT compiler orchestrator.

use arc_swap::ArcSwapOption;
use chrono::Utc;
use parking_lot::RwLock;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;

use crate::compiler::audit::{audit_graph_state, audit_repository};
use crate::compiler::fingerprint::{
    compute_fingerprint, diff_manifest, scan_inventory, RepoFingerprint, RepoInventory,
};
use crate::compiler::fold::{
    build_canonical_state, fold_graph_with_deltas, GraphState, MaterializedRecord, ProcessedDelta,
};
use crate::compiler::loader::{
    parse_delta_jsonl, parse_graph_jsonl, parse_json_bytes, ParsedDeltaFile, ParsedGraphFile,
    ParseErrorItem,
};
use crate::compiler::projection::{
    build_meta_graph, build_overview_supergraph, build_slim_projection_bundle,
    compile_schema_artifact, compute_layout_coords, hydrate_skeleton_layout,
};
use crate::config::cold_store_threshold_from_env;
use crate::models::archive_filename_re;
use crate::storage::{FileStat, StorageBackend, StorageError};
use crate::store::cold_store::{create_default_cold_store, ColdRecordStore, CsrTopology};
use crate::store::precompressed::PrecompressedBytes;
use crate::store::search::{SearchIndex, SearchQuery};
use crate::COMPILER_VERSION;

#[derive(Debug, Clone)]
pub struct BuildReport {
    pub cache_hit: bool,
    pub full_rebuild: bool,
    pub dirty_slugs: Vec<String>,
    pub deleted_slugs: Vec<String>,
    pub total_slugs: usize,
    pub elapsed_ms: f64,
    pub global_hash: String,
    pub built_at: String,
    pub clean_slug_reconstructions: usize,
}

#[derive(Debug, Clone)]
pub struct StoredRecord {
    pub record_id: String,
    pub record_type: String,
    pub node_type: Option<String>,
    pub edge_rel: Option<String>,
    pub edge_src: Option<String>,
    pub edge_dst: Option<String>,
    pub label: String,
    pub status: Option<String>,
    pub polarity: Option<String>,
    pub evidence_tier: Option<String>,
    pub confidence: Option<f64>,
    pub delta_state: String,
    pub origin_file: String,
    pub origin_line: usize,
    pub record: Arc<Map<String, Value>>,
    pub lineage: Vec<Value>,
}

#[derive(Debug, Clone)]
pub struct IncidentEdge {
    pub id: String,
    pub src: String,
    pub dst: String,
    pub rel: String,
    pub direction: &'static str,
    pub other_id: String,
    pub status: String,
    pub polarity: String,
    pub confidence: Option<f64>,
    pub delta_state: String,
}

impl IncidentEdge {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "src": self.src,
            "dst": self.dst,
            "rel": self.rel,
            "direction": self.direction,
            "other_id": self.other_id,
            "status": self.status,
            "polarity": self.polarity,
            "confidence": self.confidence,
            "delta_state": self.delta_state,
        })
    }
}

#[derive(Debug, Clone)]
pub struct SlugMetaSummary {
    pub graph_id: String,
    pub title: String,
    pub domain: String,
    pub tags: Value,
    pub updated_at: String,
    pub summary: String,
    pub node_count: usize,
    pub edge_count: usize,
    pub conflict_count: usize,
    pub open_conflict_count: usize,
    pub delta_count: usize,
    pub xrefs: Vec<Value>,
}

type LazyLayoutEntry = (PrecompressedBytes, HashMap<String, [f64; 2]>);
type LazyLayoutCache = RwLock<HashMap<&'static str, LazyLayoutEntry>>;

#[derive(Debug)]
pub struct ModeData {
    pub records: HashMap<String, StoredRecord>,
    pub incident_edges: HashMap<String, Vec<IncidentEdge>>,
    pub force_skeleton: PrecompressedBytes,
    pub force_coords: HashMap<String, [f64; 2]>,
    pub node_ids: Vec<String>,
    pub skeleton_edges: Vec<(String, String, String)>, // (id, src, dst)
    pub csr_topology: Option<CsrTopology>,
    pub cold_store: Option<Arc<dyn ColdRecordStore>>,
    lazy_layouts: LazyLayoutCache,
    pub audit_summary: Value,
    pub audit_findings: Vec<Value>,
}

impl ModeData {
    /// Returns `true` if cold record JSON payloads were offloaded to a [`ColdRecordStore`].
    pub fn is_cold_offloaded(&self) -> bool {
        self.cold_store.is_some()
    }

    /// Resolves the full JSON object for `rec`, transparently reading from the
    /// [`ColdRecordStore`] when offloaded.
    pub fn resolve_record_map(&self, rec: &StoredRecord) -> Map<String, Value> {
        if let Some(ref cold) = self.cold_store {
            if let Some(payload) = cold.get_payload(&rec.record_id) {
                if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&payload) {
                    return map;
                }
            }
        }
        (*rec.record).clone()
    }

    /// Searches the offloaded [`ColdRecordStore`] (e.g. SQLite FTS5 when enabled),
    /// returning `None` if this slug was not offloaded.
    pub fn search_cold_store(&self, query: &str, limit: usize) -> Option<Vec<String>> {
        self.cold_store.as_ref().map(|cold| cold.search(query, limit))
    }

    /// Non-blocking cache hit fast path for `get_skeleton`.
    /// Returns `Some(PrecompressedBytes)` if `"force"` or if the requested secondary layout is already memoized.
    pub fn try_get_cached_skeleton(&self, layout: &str) -> Option<PrecompressedBytes> {
        match layout {
            "force" => Some(self.force_skeleton.clone()),
            "hierarchical" | "concentric" => self
                .lazy_layouts
                .read()
                .get(layout)
                .map(|(bytes, _)| bytes.clone()),
            _ => None,
        }
    }

    /// Return precompressed skeleton bytes for the requested layout (`force`, `hierarchical`, `concentric`).
    /// `"force"` is computed AOT; `"hierarchical"` and `"concentric"` are computed and memoized lazily on first request.
    pub fn get_skeleton(&self, layout: &str, precompress: bool) -> Option<PrecompressedBytes> {
        if let Some(cached) = self.try_get_cached_skeleton(layout) {
            return Some(cached);
        }
        let static_layout: &'static str = match layout {
            "hierarchical" => "hierarchical",
            "concentric" => "concentric",
            _ => return None,
        };

        // Compute outside the lock so concurrent readers are never blocked.
        let layout_edges: Vec<(String, String)> = self
            .skeleton_edges
            .iter()
            .map(|(_, s, d)| (s.clone(), d.clone()))
            .collect();
        let coords = compute_layout_coords(static_layout, &self.node_ids, &layout_edges);
        let base_val: Value = serde_json::from_slice(&self.force_skeleton.raw).ok()?;
        let hydrated = hydrate_skeleton_layout(&base_val, static_layout, &coords);
        let bytes = PrecompressedBytes::from_json(&hydrated, precompress);

        let mut wguard = self.lazy_layouts.write();
        wguard
            .entry(static_layout)
            .or_insert_with(|| (bytes.clone(), coords));
        Some(wguard.get(static_layout).unwrap().0.clone())
    }
}

#[derive(Debug)]
pub struct CompiledSlug {
    pub slug: String,
    pub canonical_state: GraphState,
    pub canonical_offloaded: bool,
    pub parsed_deltas: Vec<ParsedDeltaFile>,
    pub folded: Arc<ModeData>,
    pub canonical: Arc<ModeData>,
    pub meta_summary: SlugMetaSummary,
    pub canonical_counts: Value,
}

impl CompiledSlug {
    /// Returns the canonical [`GraphState`], borrowing when hot or reconstructing
    /// on demand from the cold-offloaded `canonical` [`ModeData`].
    pub fn resolve_canonical_state(&self) -> std::borrow::Cow<'_, GraphState> {
        if self.canonical_offloaded {
            let mut state = graph_state_from_mode_data(&self.slug, &self.canonical);
            state.mode = "canonical".to_string();
            std::borrow::Cow::Owned(state)
        } else {
            std::borrow::Cow::Borrowed(&self.canonical_state)
        }
    }

    /// Derive processed delta logs on demand (zero retained duplication in CompiledSlug).
    pub fn processed_deltas(&self, schema: Option<&Map<String, Value>>) -> Vec<ProcessedDelta> {
        if self.parsed_deltas.is_empty() {
            return Vec::new();
        }
        let canon = self.resolve_canonical_state();
        let folded = fold_graph_with_deltas(canon.as_ref(), &self.parsed_deltas, schema, None);
        folded.processed_deltas
    }
}

const TOP_K_CACHE_MAX_ENTRIES: usize = 64;

#[derive(Debug)]
pub struct CompiledStore {
    pub fingerprint: RepoFingerprint,
    pub schema_version: String,
    pub built_at: String,
    pub last_build_ms: f64,
    pub last_report: BuildReport,
    pub raw_schema: Option<Map<String, Value>>,
    pub schema_compiled: PrecompressedBytes,
    pub meta_graph: PrecompressedBytes,
    pub overview_supergraph: PrecompressedBytes,
    pub slugs: BTreeMap<String, Arc<CompiledSlug>>,
    pub repo_audit: (Value, Vec<Value>),
    pub archive_index: Vec<Value>,
    pub search_index: Arc<SearchIndex>,
    top_k_cache: RwLock<HashMap<String, Value>>,
}

impl CompiledStore {
    pub fn get_cached_top_k(&self, key: &str) -> Option<Value> {
        self.top_k_cache.read().get(key).cloned()
    }

    pub fn insert_cached_top_k(&self, key: String, val: Value) {
        let mut guard = self.top_k_cache.write();
        if guard.len() >= TOP_K_CACHE_MAX_ENTRIES && !guard.contains_key(&key) {
            if let Some(evict) = guard.keys().next().cloned() {
                guard.remove(&evict);
            }
        }
        guard.insert(key, val);
    }
}

#[derive(Debug)]
pub struct ListRecordsParams<'a> {
    pub mode: &'a str,
    pub record_type: Option<&'a str>,
    pub node_type: Option<&'a str>,
    pub edge_rel: Option<&'a str>,
    pub status: Option<&'a str>,
    pub polarity: Option<&'a str>,
    pub evidence_tier: Option<&'a str>,
    pub delta_state: Option<&'a str>,
    pub min_confidence: Option<f64>,
    pub q: Option<&'a str>,
    pub sort_by: &'a str,
    pub sort_dir: &'a str,
    pub offset: usize,
    pub limit: usize,
    pub include_record: bool,
}

impl<'a> Default for ListRecordsParams<'a> {
    fn default() -> Self {
        Self {
            mode: "folded",
            record_type: None,
            node_type: None,
            edge_rel: None,
            status: None,
            polarity: None,
            evidence_tier: None,
            delta_state: None,
            min_confidence: None,
            q: None,
            sort_by: "record_id",
            sort_dir: "asc",
            offset: 0,
            limit: 100,
            include_record: true,
        }
    }
}

impl CompiledStore {
    pub fn search(&self, query: &SearchQuery<'_>) -> Vec<Value> {
        self.search_index.search(query)
    }

    /// Extracts an ego subgraph around `node_id` for `slug` in the given `mode` (`"folded"` or `"canonical"`).
    /// Returns `None` if `slug` does not exist in this store.
    pub fn ego(&self, slug: &str, mode: &str, node_id: &str, hops: usize) -> Option<Value> {
        let entry = self.slugs.get(slug)?;
        let mdata = if mode == "canonical" {
            &entry.canonical
        } else {
            &entry.folded
        };
        Some(crate::engine::analytics::extract_ego(mdata, node_id, hops))
    }

    /// Finds the shortest path between `source_id` and `target_id` for `slug` in the given `mode`.
    /// Returns `None` if `slug` does not exist in this store.
    pub fn shortest_path(
        &self,
        slug: &str,
        mode: &str,
        source_id: &str,
        target_id: &str,
    ) -> Option<Value> {
        let entry = self.slugs.get(slug)?;
        let mdata = if mode == "canonical" {
            &entry.canonical
        } else {
            &entry.folded
        };
        Some(crate::engine::analytics::find_shortest_path(
            mdata, source_id, target_id,
        ))
    }

    pub fn get_etag(
        &self,
        slug: Option<&str>,
        suffix: Option<&str>,
        tenant_salt: Option<&str>,
    ) -> String {
        let base_full = match slug {
            Some(s) => self
                .fingerprint
                .slug_hashes
                .get(s)
                .map(|h| h.as_str())
                .unwrap_or(&self.fingerprint.global_hash),
            None => &self.fingerprint.global_hash,
        };
        let base = &base_full[..base_full.len().min(24)];

        if let Some(salt) = tenant_salt {
            let mut h = Sha256::new();
            h.update(format!("{salt}|{base}|{}", suffix.unwrap_or("")).as_bytes());
            let hex = hex::encode(h.finalize());
            return format!("\"{}\"", &hex[..32]);
        }
        if let Some(sfx) = suffix {
            let mut h = Sha256::new();
            h.update(sfx.as_bytes());
            let hex = hex::encode(h.finalize());
            return format!("\"{base}:{}\"", &hex[..16]);
        }
        format!("\"{base}\"")
    }

    pub fn get_record(&self, slug: &str, record_id: &str, mode: &str) -> Option<Value> {
        let sdata = self.slugs.get(slug)?;
        let safe_mode = if mode == "canonical" { "canonical" } else { "folded" };
        let mdata = if safe_mode == "canonical" {
            &sdata.canonical
        } else {
            &sdata.folded
        };
        let rec = mdata.records.get(record_id)?;
        let record_map = mdata.resolve_record_map(rec);
        let mut out = json!({
            "graph_id": slug,
            "mode": safe_mode,
            "record_id": rec.record_id,
            "record_type": rec.record_type,
            "delta_state": rec.delta_state,
            "origin_file": rec.origin_file,
            "origin_line": rec.origin_line,
            "record": record_map,
            "lineage": rec.lineage,
        });
        if rec.record_type == "node" {
            let inc: Vec<Value> = if !mdata.incident_edges.is_empty() {
                mdata
                    .incident_edges
                    .get(record_id)
                    .map(|v| v.iter().map(|e| e.to_json()).collect())
                    .unwrap_or_default()
            } else {
                reconstruct_incident_edges(mdata, record_id)
                    .into_iter()
                    .map(|e| e.to_json())
                    .collect()
            };
            out.as_object_mut()
                .unwrap()
                .insert("incident_edges".to_string(), Value::Array(inc));
        }
        Some(out)
    }

    pub fn list_records(&self, slug: &str, params: &ListRecordsParams<'_>) -> Value {
        let safe_mode = if params.mode == "canonical" {
            "canonical"
        } else {
            "folded"
        };
        let safe_limit = params.limit.clamp(1, 500);
        let safe_offset = params.offset;
        let Some(sdata) = self.slugs.get(slug) else {
            return json!({
                "graph_id": slug,
                "mode": safe_mode,
                "total": 0,
                "offset": safe_offset,
                "limit": safe_limit,
                "items": [],
            });
        };
        let mdata = if safe_mode == "canonical" {
            &sdata.canonical
        } else {
            &sdata.folded
        };
        let q_raw = params.q.map(str::trim).filter(|s| !s.is_empty());
        let q_lower = q_raw.map(|s| s.to_lowercase());

        // Fast path: route offloaded slugs (both folded and canonical) through cold store FTS5
        // to avoid full-table SQLite payload scans; route hot folded slugs through SearchIndex.
        let search_candidates: Option<HashSet<String>> = if mdata.cold_store.is_some() {
            q_raw.and_then(|qr| {
                mdata
                    .search_cold_store(qr, 500)
                    .map(|ids| ids.into_iter().collect())
            })
        } else if safe_mode == "folded" {
            q_raw.and_then(|qr| {
                let has_alnum = qr.chars().any(|c| c.is_alphanumeric() || c == '_');
                if !has_alnum {
                    return None;
                }
                let hits = self.search_index.search(&SearchQuery {
                    q: qr,
                    graph: Some(slug),
                    record_type: params.record_type,
                    node_type: params.node_type,
                    status: params.status,
                    polarity: params.polarity,
                    evidence_tier: params.evidence_tier,
                    min_confidence: params.min_confidence,
                    limit: 200,
                });
                if hits.len() < 200 {
                    let set: HashSet<String> = hits
                        .into_iter()
                        .filter_map(|v| {
                            v.get("record_id")
                                .and_then(|rid| rid.as_str())
                                .map(|s| s.to_string())
                        })
                        .collect();
                    Some(set)
                } else {
                    None
                }
            })
        } else {
            None
        };

        let mut filtered: Vec<&StoredRecord> = mdata
            .records
            .values()
            .filter(|r| {
                if let Some(rt) = params.record_type {
                    if r.record_type != rt {
                        return false;
                    }
                }
                if let Some(nt) = params.node_type {
                    if r.node_type.as_deref() != Some(nt) {
                        return false;
                    }
                }
                if let Some(er) = params.edge_rel {
                    if r.edge_rel.as_deref() != Some(er) {
                        return false;
                    }
                }
                if let Some(st) = params.status {
                    if r.status.as_deref() != Some(st) {
                        return false;
                    }
                }
                if let Some(pol) = params.polarity {
                    if r.polarity.as_deref() != Some(pol) {
                        return false;
                    }
                }
                if let Some(et) = params.evidence_tier {
                    if r.evidence_tier.as_deref() != Some(et) {
                        return false;
                    }
                }
                if let Some(ds) = params.delta_state {
                    if r.delta_state != ds {
                        return false;
                    }
                }
                if let Some(mc) = params.min_confidence {
                    match r.confidence {
                        Some(c) if c >= mc => {}
                        _ => return false,
                    }
                }
                if let Some(ref ql) = q_lower {
                    if let Some(ref cset) = search_candidates {
                        if !cset.contains(&r.record_id)
                            && !r.record_id.to_lowercase().contains(ql)
                            && !r.label.to_lowercase().contains(ql)
                        {
                            return false;
                        }
                    } else {
                        let in_id = r.record_id.to_lowercase().contains(ql);
                        let in_label = !in_id && r.label.to_lowercase().contains(ql);
                        let in_json = !in_id && !in_label && {
                            if mdata.cold_store.is_some() {
                                let resolved = mdata.resolve_record_map(r);
                                map_contains_lower(&resolved, ql)
                            } else {
                                map_contains_lower(&r.record, ql)
                            }
                        };
                        if !in_id && !in_label && !in_json {
                            return false;
                        }
                    }
                }
                true
            })
            .collect();

        let desc = params.sort_dir.eq_ignore_ascii_case("desc");
        filtered.sort_by(|a, b| {
            let ord = match params.sort_by {
                "label" => a.label.cmp(&b.label),
                "node_type" => a.node_type.cmp(&b.node_type),
                "edge_rel" => a.edge_rel.cmp(&b.edge_rel),
                "status" => a.status.cmp(&b.status),
                "confidence" => a
                    .confidence
                    .partial_cmp(&b.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal),
                "evidence_tier" => a.evidence_tier.cmp(&b.evidence_tier),
                "delta_state" => a.delta_state.cmp(&b.delta_state),
                "origin_line" => a.origin_line.cmp(&b.origin_line),
                _ => a.record_id.cmp(&b.record_id),
            };
            let primary = if desc { ord.reverse() } else { ord };
            primary.then_with(|| a.record_id.cmp(&b.record_id))
        });

        let total = filtered.len();
        let include_record = params.include_record;
        let items: Vec<Value> = filtered
            .into_iter()
            .skip(safe_offset)
            .take(safe_limit)
            .map(|r| {
                let mut item = json!({
                    "record_id": r.record_id,
                    "record_type": r.record_type,
                    "node_type": r.node_type,
                    "edge_rel": r.edge_rel,
                    "label": r.label,
                    "status": r.status,
                    "polarity": r.polarity,
                    "evidence_tier": r.evidence_tier,
                    "confidence": r.confidence,
                    "delta_state": r.delta_state,
                    "origin_file": r.origin_file,
                    "origin_line": r.origin_line,
                });
                if include_record {
                    let record_map = mdata.resolve_record_map(r);
                    item.as_object_mut()
                        .unwrap()
                        .insert("record".to_string(), Value::Object(record_map));
                }
                item
            })
            .collect();

        json!({
            "graph_id": slug,
            "mode": safe_mode,
            "total": total,
            "offset": safe_offset,
            "limit": safe_limit,
            "items": items,
        })
    }

    pub fn get_audit(&self, slug: Option<&str>, mode: &str) -> Value {
        let safe_mode = if mode == "canonical" {
            "canonical"
        } else {
            "folded"
        };
        if let Some(s) = slug {
            let Some(sdata) = self.slugs.get(s) else {
                return json!({ "summary": null, "findings": [] });
            };
            let mdata = if safe_mode == "canonical" {
                &sdata.canonical
            } else {
                &sdata.folded
            };
            return json!({
                "summary": mdata.audit_summary,
                "findings": mdata.audit_findings,
            });
        }

        let mut summaries = Vec::with_capacity(self.slugs.len() + 1);
        let mut findings = Vec::new();
        summaries.push(self.repo_audit.0.clone());
        findings.extend(self.repo_audit.1.iter().cloned());

        for sdata in self.slugs.values() {
            let mdata = if safe_mode == "canonical" {
                &sdata.canonical
            } else {
                &sdata.folded
            };
            summaries.push(mdata.audit_summary.clone());
            findings.extend(mdata.audit_findings.iter().cloned());
        }

        let total_fail: u64 = summaries
            .iter()
            .map(|s| s["fail_count"].as_u64().unwrap_or(0))
            .sum();
        let total_warn: u64 = summaries
            .iter()
            .map(|s| s["warn_count"].as_u64().unwrap_or(0))
            .sum();
        let total_info: u64 = summaries
            .iter()
            .map(|s| s["info_count"].as_u64().unwrap_or(0))
            .sum();
        let overall_status = if total_fail > 0 {
            "fail"
        } else if total_warn > 0 {
            "warn"
        } else {
            "pass"
        };

        json!({
            "mode": safe_mode,
            "overall_status": overall_status,
            "fail_count": total_fail,
            "warn_count": total_warn,
            "info_count": total_info,
            "graphs": summaries,
            "findings": findings,
        })
    }
}

/// Thread-safe handle managing atomic ArcSwap updates and serialized rebuilds.
pub struct StoreHandle {
    storage: Arc<dyn StorageBackend>,
    precompress: bool,
    cold_store_threshold: usize,
    current: ArcSwapOption<CompiledStore>,
    build_lock: Mutex<()>,
}

impl StoreHandle {
    pub fn new(storage: Arc<dyn StorageBackend>, precompress: bool) -> Self {
        Self::with_cold_store_threshold(storage, precompress, cold_store_threshold_from_env())
    }

    pub fn with_cold_store_threshold(
        storage: Arc<dyn StorageBackend>,
        precompress: bool,
        cold_store_threshold: usize,
    ) -> Self {
        Self {
            storage,
            precompress,
            cold_store_threshold,
            current: ArcSwapOption::empty(),
            build_lock: Mutex::new(()),
        }
    }

    pub fn cold_store_threshold(&self) -> usize {
        self.cold_store_threshold
    }

    pub fn load(&self) -> Option<Arc<CompiledStore>> {
        self.current.load_full()
    }

    pub fn storage(&self) -> &Arc<dyn StorageBackend> {
        &self.storage
    }

    pub async fn build(&self, force: bool) -> Result<BuildReport, StorageError> {
        let _guard = self.build_lock.lock().await;
        let t0 = Instant::now();

        let files = self.storage.list_files().await?;
        let inv = scan_inventory(files);
        let fp = compute_fingerprint(&inv);

        let prev_opt = if force { None } else { self.current.load_full() };
        let prev_fp = prev_opt.as_ref().map(|s| &s.fingerprint);
        let cdiff = diff_manifest(&fp, prev_fp);

        if cdiff.is_clean_hit() {
            if let Some(prev) = prev_opt {
                let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0;
                return Ok(BuildReport {
                    cache_hit: true,
                    full_rebuild: false,
                    dirty_slugs: Vec::new(),
                    deleted_slugs: Vec::new(),
                    total_slugs: fp.slug_hashes.len(),
                    elapsed_ms,
                    global_hash: fp.global_hash,
                    built_at: prev.built_at.clone(),
                    clean_slug_reconstructions: 0,
                });
            }
        }

        // Read schema.json and index.json
        let schema_data: Option<Map<String, Value>> = if let Some(ref sf) = inv.schema_file {
            let bytes = self.storage.read_bytes(&sf.relpath).await?;
            parse_json_bytes(&bytes, &sf.relpath).0
        } else {
            None
        };

        let index_data: Option<Map<String, Value>> = if let Some(ref idx_f) = inv.index_file {
            let bytes = self.storage.read_bytes(&idx_f.relpath).await?;
            parse_json_bytes(&bytes, &idx_f.relpath).0
        } else {
            None
        };

        let mut index_by_slug: HashMap<String, Map<String, Value>> = HashMap::new();
        if let Some(Value::Array(graphs)) = index_data.as_ref().and_then(|m| m.get("graphs")) {
            for entry in graphs {
                if let Some(obj) = entry.as_object() {
                    if let Some(gid) = obj.get("graph_id").and_then(|v| v.as_str()) {
                        index_by_slug.insert(gid.to_string(), obj.clone());
                    }
                }
            }
        }

        let mut dirty_sorted: Vec<String> = cdiff.dirty_slugs.iter().cloned().collect();
        dirty_sorted.sort();

        // Batch-fetch dirty files concurrently (especially important for HTTP/2 GDrive)
        let mut to_fetch: Vec<String> = Vec::new();
        for slug in &dirty_sorted {
            if let Some(gf) = inv.graph_files.get(slug) {
                to_fetch.push(gf.relpath.clone());
            }
            if let Some(deltas) = inv.delta_files.get(slug) {
                for d in deltas {
                    to_fetch.push(d.relpath.clone());
                }
            }
        }
        let fetched = self.storage.read_bytes_batch(&to_fetch).await?;

        // Archive index (skip archive I/O + diffing when archive_dirty == false on incremental builds)
        let should_rebuild_archive = cdiff.full_rebuild || cdiff.archive_dirty || prev_opt.is_none();
        let archive_entries: Vec<Value> = if should_rebuild_archive {
            let mut entries: Vec<Value> = inv
                .archive_files
                .iter()
                .map(classify_archive_file)
                .collect();
            if self.storage.backend_name() == "local" {
                compute_local_archive_diffs(self.storage.as_ref(), &inv, &mut entries).await;
            }
            entries.sort_by(|a, b| {
                let sa = a["stem"].as_str().unwrap_or("");
                let sb = b["stem"].as_str().unwrap_or("");
                let ta = a["archived_at"].as_str().unwrap_or("");
                let tb = b["archived_at"].as_str().unwrap_or("");
                sa.cmp(sb).then_with(|| tb.cmp(ta))
            });
            entries
        } else {
            prev_opt
                .as_ref()
                .map(|p| p.archive_index.clone())
                .unwrap_or_default()
        };

        let precompress = self.precompress;
        let cold_store_threshold = self.cold_store_threshold;
        let full_rebuild = cdiff.full_rebuild;
        let repo_meta_dirty = cdiff.repo_meta_dirty;
        let slugs_changed = !cdiff.dirty_slugs.is_empty() || !cdiff.deleted_slugs.is_empty();
        let prev_for_cpu = prev_opt.clone();
        let dirty_set = cdiff.dirty_slugs.clone();
        let deleted_set = cdiff.deleted_slugs.clone();
        let dirty_sorted_for_cpu = dirty_sorted.clone();
        let mut deleted_sorted: Vec<String> = cdiff.deleted_slugs.iter().cloned().collect();
        deleted_sorted.sort();
        let deleted_sorted_for_cpu = deleted_sorted.clone();
        let fp_for_cpu = fp.clone();

        // Offload all CPU-bound parsing, folding, layout, audit, projection, and gzip compression
        // off Tokio async worker threads (task 7.3.1).
        let (store, report) = tokio::task::spawn_blocking(move || {
            // Reuse clean slugs via Arc::clone
            let mut new_slugs: BTreeMap<String, Arc<CompiledSlug>> = BTreeMap::new();
            if let Some(ref prev) = prev_for_cpu {
                if !full_rebuild {
                    for (slug, sdata) in &prev.slugs {
                        if !dirty_set.contains(slug) && !deleted_set.contains(slug) {
                            new_slugs.insert(slug.clone(), Arc::clone(sdata));
                        }
                    }
                }
            }

            // Retain freshly computed force projections and folded states only for the duration of this build
            // so we don't duplicate them on CompiledSlug (task 7.1.2).
            let mut dirty_folded_states: HashMap<String, GraphState> =
                HashMap::with_capacity(dirty_sorted_for_cpu.len());
            let mut dirty_force_projs: HashMap<String, Value> =
                HashMap::with_capacity(dirty_sorted_for_cpu.len());

            // Compile dirty slugs
            for slug in &dirty_sorted_for_cpu {
                let mut parse_errors: Vec<ParseErrorItem> = Vec::new();
                let mut graph_size = 0usize;
                let parsed_graph: Option<ParsedGraphFile> = if let Some(gf) = inv.graph_files.get(slug) {
                    let gbytes = fetched
                        .get(&gf.relpath)
                        .map(|v| v.as_slice())
                        .unwrap_or(&[]);
                    graph_size = gbytes.len();
                    let pg = parse_graph_jsonl(slug, &gf.relpath, gbytes);
                    parse_errors.extend(pg.parse_errors.iter().cloned());
                    Some(pg)
                } else {
                    None
                };

                let mut parsed_deltas: Vec<ParsedDeltaFile> = Vec::new();
                if let Some(dfiles) = inv.delta_files.get(slug) {
                    for df in dfiles {
                        let dbytes = fetched
                            .get(&df.relpath)
                            .map(|v| v.as_slice())
                            .unwrap_or(&[]);
                        let pd = parse_delta_jsonl(slug, &df.relpath, dbytes);
                        parse_errors.extend(pd.parse_errors.iter().cloned());
                        parsed_deltas.push(pd);
                    }
                }

                let canonical_state = build_canonical_state(parsed_graph.as_ref(), slug);
                let idx_entry = index_by_slug.get(slug);
                let canonical_counts = json!({
                    "nodes": canonical_state.nodes.len(),
                    "edges": canonical_state.edges.len(),
                    "conflicts": canonical_state.conflicts.len(),
                });

                // Task 7.1.1: When there are 0 deltas, build ModeData + audit + projection ONCE
                // and share the Arc<ModeData> between canonical and folded.
                let (canonical_mode, folded_mode, meta_summary, folded_state_for_search, force_proj_val) =
                    if parsed_deltas.is_empty() {
                        let bundle = build_slim_projection_bundle(
                            &canonical_state,
                            schema_data.as_ref(),
                            Some(&["force"]),
                        );
                        let (can_sum, can_find) = audit_graph_state(
                            &canonical_state,
                            schema_data.as_ref(),
                            graph_size,
                            0,
                            &parse_errors,
                            idx_entry,
                        );
                        let summary = extract_slug_meta_summary(&canonical_state, &bundle.xrefs);
                        let force_val = bundle.base_skeleton;
                        let force_coords = bundle.coords.get("force").cloned().unwrap_or_default();
                        let shared_mode = Arc::new(build_mode_data(
                            &canonical_state,
                            None,
                            &force_val,
                            force_coords,
                            bundle.node_ids,
                            can_sum,
                            can_find,
                            precompress,
                            cold_store_threshold,
                        ));
                        let folded_for_search = if shared_mode.is_cold_offloaded() {
                            None
                        } else {
                            Some(canonical_state.clone())
                        };
                        (
                            Arc::clone(&shared_mode),
                            shared_mode,
                            summary,
                            folded_for_search,
                            force_val,
                        )
                    } else {
                        let folded_state = fold_graph_with_deltas(
                            &canonical_state,
                            &parsed_deltas,
                            schema_data.as_ref(),
                            None,
                        );
                        let can_bundle = build_slim_projection_bundle(
                            &canonical_state,
                            schema_data.as_ref(),
                            Some(&["force"]),
                        );
                        let fold_bundle = build_slim_projection_bundle(
                            &folded_state,
                            schema_data.as_ref(),
                            Some(&["force"]),
                        );
                        let (can_sum, can_find) = audit_graph_state(
                            &canonical_state,
                            schema_data.as_ref(),
                            graph_size,
                            parsed_deltas.len(),
                            &parse_errors,
                            idx_entry,
                        );
                        let (fold_sum, fold_find) = audit_graph_state(
                            &folded_state,
                            schema_data.as_ref(),
                            graph_size,
                            parsed_deltas.len(),
                            &parse_errors,
                            idx_entry,
                        );
                        let summary = extract_slug_meta_summary(&folded_state, &fold_bundle.xrefs);
                        let can_force_val = can_bundle.base_skeleton;
                        let can_force_coords =
                            can_bundle.coords.get("force").cloned().unwrap_or_default();
                        let canonical_mode = Arc::new(build_mode_data(
                            &canonical_state,
                            None,
                            &can_force_val,
                            can_force_coords,
                            can_bundle.node_ids,
                            can_sum,
                            can_find,
                            precompress,
                            cold_store_threshold,
                        ));
                        let fold_force_val = fold_bundle.base_skeleton;
                        let fold_force_coords =
                            fold_bundle.coords.get("force").cloned().unwrap_or_default();
                        // Share Arc<Map<String, Value>> with canonical for unchanged ("base") records
                        // unless canonical payloads were offloaded to a ColdRecordStore.
                        let shared_can_records = if canonical_mode.is_cold_offloaded() {
                            None
                        } else {
                            Some(&canonical_mode.records)
                        };
                        let folded_mode = Arc::new(build_mode_data(
                            &folded_state,
                            shared_can_records,
                            &fold_force_val,
                            fold_force_coords,
                            fold_bundle.node_ids,
                            fold_sum,
                            fold_find,
                            precompress,
                            cold_store_threshold,
                        ));
                        let folded_for_search = if folded_mode.is_cold_offloaded() {
                            None
                        } else {
                            Some(folded_state)
                        };
                        (
                            canonical_mode,
                            folded_mode,
                            summary,
                            folded_for_search,
                            fold_force_val,
                        )
                    };

                if let Some(fs) = folded_state_for_search {
                    dirty_folded_states.insert(slug.clone(), fs);
                }
                dirty_force_projs.insert(slug.clone(), force_proj_val);

                let canonical_offloaded = canonical_mode.is_cold_offloaded();
                let retained_canonical_state = if canonical_offloaded {
                    build_canonical_state(None, slug)
                } else {
                    canonical_state
                };

                new_slugs.insert(
                    slug.clone(),
                    Arc::new(CompiledSlug {
                        slug: slug.clone(),
                        canonical_state: retained_canonical_state,
                        canonical_offloaded,
                        parsed_deltas,
                        folded: folded_mode,
                        canonical: canonical_mode,
                        meta_summary,
                        canonical_counts,
                    }),
                );
            }

            // Task 7.3.6: Gate repo-wide audit when repo_meta_dirty == false and no slugs changed.
            let repo_audit = if !full_rebuild && !repo_meta_dirty && !slugs_changed {
                if let Some(ref prev) = prev_for_cpu {
                    prev.repo_audit.clone()
                } else {
                    audit_repository(&inv, schema_data.as_ref())
                }
            } else {
                audit_repository(&inv, schema_data.as_ref())
            };

            // Assemble meta_graph & overview_supergraph from dirty projections or deserialized clean force_skeletons.
            let mut folded_projs_map = BTreeMap::new();
            let mut canonical_counts_map = HashMap::new();
            let mut audit_summaries_map = HashMap::new();
            let mut meta_summaries_map = HashMap::new();
            for (slug, sdata) in &new_slugs {
                let proj_val = if let Some(val) = dirty_force_projs.remove(slug) {
                    val
                } else {
                    serde_json::from_slice::<Value>(&sdata.folded.force_skeleton.raw)
                        .unwrap_or_else(|_| json!({}))
                };
                folded_projs_map.insert(slug.clone(), proj_val);
                canonical_counts_map.insert(slug.clone(), sdata.canonical_counts.clone());
                audit_summaries_map.insert(slug.clone(), sdata.folded.audit_summary.clone());
                meta_summaries_map.insert(slug.clone(), sdata.meta_summary.summary.clone());
            }

            let meta_graph_val = build_meta_graph(
                &folded_projs_map,
                &canonical_counts_map,
                &audit_summaries_map,
                index_data.as_ref(),
                inv.archive_files.len(),
                &meta_summaries_map,
            );
            let overview_val = build_overview_supergraph(&folded_projs_map);
            let schema_compiled_val = compile_schema_artifact(schema_data.as_ref());

            // Task 7.3.6 & 4.3.1 (REM-016): Skip SearchIndex rebuild when unchanged, or
            // incrementally patch only dirty/deleted slugs while reusing clean Arc<SlugSearchIndex>
            // partitions (zero graph_state_from_mode_data reconstructions for clean slugs).
            let search_index = if !full_rebuild && !slugs_changed {
                if let Some(ref prev) = prev_for_cpu {
                    Arc::clone(&prev.search_index)
                } else {
                    Arc::new(SearchIndex::default())
                }
            } else if !full_rebuild {
                if let Some(ref prev) = prev_for_cpu {
                    let mut idx = (*prev.search_index).clone();
                    for slug in &deleted_sorted_for_cpu {
                        idx.remove_slug(slug);
                    }
                    for slug in &dirty_sorted_for_cpu {
                        if let Some(sdata) = new_slugs.get(slug) {
                            if let Some(ref cold) = sdata.folded.cold_store {
                                idx.register_cold_slug(slug, Arc::clone(cold));
                            } else if let Some(state) = dirty_folded_states.get(slug) {
                                idx.replace_slug(slug, state);
                            }
                        } else {
                            idx.remove_slug(slug);
                        }
                    }
                    drop(dirty_folded_states);
                    Arc::new(idx)
                } else {
                    let mut idx = SearchIndex::default();
                    for (slug, sdata) in &new_slugs {
                        if let Some(ref cold) = sdata.folded.cold_store {
                            idx.register_cold_slug(slug, Arc::clone(cold));
                        } else if let Some(state) = dirty_folded_states.get(slug) {
                            idx.replace_slug(slug, state);
                        }
                    }
                    drop(dirty_folded_states);
                    Arc::new(idx)
                }
            } else {
                let mut idx = SearchIndex::default();
                for (slug, sdata) in &new_slugs {
                    if let Some(ref cold) = sdata.folded.cold_store {
                        idx.register_cold_slug(slug, Arc::clone(cold));
                    } else if let Some(state) = dirty_folded_states.get(slug) {
                        idx.replace_slug(slug, state);
                    }
                }
                drop(dirty_folded_states);
                Arc::new(idx)
            };

            let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0;
            let built_at = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

            let report = BuildReport {
                cache_hit: false,
                full_rebuild,
                dirty_slugs: dirty_sorted_for_cpu,
                deleted_slugs: deleted_sorted_for_cpu,
                total_slugs: fp_for_cpu.slug_hashes.len(),
                elapsed_ms,
                global_hash: fp_for_cpu.global_hash.clone(),
                built_at: built_at.clone(),
                clean_slug_reconstructions: 0,
            };

            let schema_version = schema_data
                .as_ref()
                .and_then(|s| s.get("schema_version"))
                .and_then(|v| v.as_str())
                .unwrap_or("1.1.1")
                .to_string();

            let store = CompiledStore {
                fingerprint: fp_for_cpu,
                schema_version,
                built_at,
                last_build_ms: elapsed_ms,
                last_report: report.clone(),
                raw_schema: schema_data,
                schema_compiled: PrecompressedBytes::from_json(&schema_compiled_val, precompress),
                meta_graph: PrecompressedBytes::from_json(&meta_graph_val, precompress),
                overview_supergraph: PrecompressedBytes::from_json(&overview_val, precompress),
                slugs: new_slugs,
                repo_audit,
                archive_index: archive_entries,
                search_index,
                top_k_cache: RwLock::new(HashMap::new()),
            };
            (store, report)
        })
        .await
        .map_err(|e| StorageError(format!("Compiler worker failed: {e}")))?;

        self.current.store(Some(Arc::new(store)));
        crate::metrics::global().record_compile_duration(t0.elapsed());
        Ok(report)
    }
}

fn map_contains_lower(map: &Map<String, Value>, q_lower: &str) -> bool {
    for (k, v) in map {
        if k.to_lowercase().contains(q_lower) || value_contains_lower(v, q_lower) {
            return true;
        }
    }
    false
}

fn value_contains_lower(val: &Value, q_lower: &str) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => (if *b { "true" } else { "false" }).contains(q_lower),
        Value::Number(n) => n.to_string().contains(q_lower),
        Value::String(s) => s.to_lowercase().contains(q_lower),
        Value::Array(arr) => arr.iter().any(|item| value_contains_lower(item, q_lower)),
        Value::Object(map) => map_contains_lower(map, q_lower),
    }
}

fn extract_slug_meta_summary(state: &GraphState, xrefs: &[Value]) -> SlugMetaSummary {
    let open_conflicts = state
        .conflicts
        .values()
        .filter(|c| c.data.get("status").and_then(|v| v.as_str()) == Some("open"))
        .count();
    let m = &state.meta.data;
    let updated_at = m
        .get("updated_at")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| m.get("created_at").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    SlugMetaSummary {
        graph_id: state.slug.clone(),
        title: m
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(&state.slug)
            .to_string(),
        domain: m
            .get("domain")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        tags: m
            .get("tags")
            .filter(|v| v.is_array())
            .cloned()
            .unwrap_or_else(|| json!([])),
        updated_at,
        summary: m
            .get("summary")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        node_count: state.nodes.len(),
        edge_count: state.edges.len(),
        conflict_count: state.conflicts.len(),
        open_conflict_count: open_conflicts,
        delta_count: state.processed_deltas.len(),
        xrefs: xrefs.to_vec(),
    }
}

static GRAPH_STATE_RECONSTRUCT_COUNT: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Returns the cumulative number of [`graph_state_from_mode_data`] reconstructions performed.
pub fn graph_state_reconstruct_count() -> u64 {
    GRAPH_STATE_RECONSTRUCT_COUNT.load(std::sync::atomic::Ordering::Relaxed)
}

fn reconstruct_incident_edges(mdata: &ModeData, node_id: &str) -> Vec<IncidentEdge> {
    let Some(ref csr) = mdata.csr_topology else {
        return Vec::new();
    };
    let Some(nidx) = csr.node_index(node_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (_nbr_idx, eidx) in csr.incident_entries(nidx) {
        let Some(eid) = csr.edge_id(eidx) else {
            continue;
        };
        let Some(erec) = mdata.records.get(eid) else {
            continue;
        };
        let src = erec.edge_src.as_deref().unwrap_or("");
        let dst = erec.edge_dst.as_deref().unwrap_or("");
        let rel = erec.edge_rel.as_deref().unwrap_or("");
        let (direction, other_id) = if src == node_id {
            ("out", dst)
        } else {
            ("in", src)
        };
        out.push(IncidentEdge {
            id: erec.record_id.clone(),
            src: src.to_string(),
            dst: dst.to_string(),
            rel: rel.to_string(),
            direction,
            other_id: other_id.to_string(),
            status: erec.status.as_deref().unwrap_or("active").to_string(),
            polarity: erec.polarity.as_deref().unwrap_or("asserted").to_string(),
            confidence: erec.confidence,
            delta_state: erec.delta_state.clone(),
        });
    }
    out.sort_by(|a, b| {
        a.direction
            .cmp(b.direction)
            .then_with(|| a.rel.cmp(&b.rel))
            .then_with(|| a.other_id.cmp(&b.other_id))
    });
    out
}

/// Reconstruct a temporary GraphState view from retained ModeData records.
fn graph_state_from_mode_data(slug: &str, mdata: &ModeData) -> GraphState {
    GRAPH_STATE_RECONSTRUCT_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut nodes = BTreeMap::new();
    let mut edges = BTreeMap::new();
    let mut conflicts = BTreeMap::new();
    let mut meta = MaterializedRecord {
        record_type: "_meta".to_string(),
        record_id: "_meta".to_string(),
        data: Map::new(),
        origin_file: String::new(),
        origin_line: 0,
        delta_state: "base".to_string(),
        lineage: Vec::new(),
    };
    for (rid, rec) in &mdata.records {
        let mat = MaterializedRecord {
            record_type: rec.record_type.clone(),
            record_id: rec.record_id.clone(),
            data: mdata.resolve_record_map(rec),
            origin_file: rec.origin_file.clone(),
            origin_line: rec.origin_line,
            delta_state: rec.delta_state.clone(),
            lineage: rec.lineage.clone(),
        };
        match rec.record_type.as_str() {
            "node" => {
                nodes.insert(rid.clone(), mat);
            }
            "edge" => {
                edges.insert(rid.clone(), mat);
            }
            "conflict" => {
                conflicts.insert(rid.clone(), mat);
            }
            "_meta" => {
                meta = mat;
            }
            _ => {}
        }
    }
    GraphState {
        slug: slug.to_string(),
        mode: "folded".to_string(),
        meta,
        nodes,
        edges,
        conflicts,
        processed_deltas: Vec::new(),
        duplicate_base_ids: Vec::new(),
        other_records: Vec::new(),
    }
}

fn stored_from_mat(
    m: &MaterializedRecord,
    shared_record: Option<Arc<Map<String, Value>>>,
    label: String,
    node_type: Option<String>,
    edge_rel: Option<String>,
    edge_src: Option<String>,
    edge_dst: Option<String>,
) -> StoredRecord {
    let d = &m.data;
    let record_arc = match shared_record {
        Some(existing) if m.delta_state == "base" => existing,
        _ => Arc::new(m.data.clone()),
    };
    StoredRecord {
        record_id: m.record_id.clone(),
        record_type: m.record_type.clone(),
        node_type,
        edge_rel,
        edge_src,
        edge_dst,
        label,
        status: d.get("status").and_then(|v| v.as_str()).map(|s| s.to_string()),
        polarity: d.get("polarity").and_then(|v| v.as_str()).map(|s| s.to_string()),
        evidence_tier: d.get("evidence_tier").and_then(|v| v.as_str()).map(|s| s.to_string()),
        confidence: d.get("confidence").and_then(|v| v.as_f64()),
        delta_state: m.delta_state.clone(),
        origin_file: m.origin_file.clone(),
        origin_line: m.origin_line,
        record: record_arc,
        lineage: m.lineage.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_mode_data(
    state: &GraphState,
    shared_records: Option<&HashMap<String, StoredRecord>>,
    force_proj: &Value,
    force_coords: HashMap<String, [f64; 2]>,
    node_ids: Vec<String>,
    audit_summary: Value,
    audit_findings: Vec<Value>,
    precompress: bool,
    cold_store_threshold: usize,
) -> ModeData {
    let mut records = HashMap::with_capacity(
        1 + state.nodes.len() + state.edges.len() + state.conflicts.len(),
    );

    let shared_arc = |id: &str| -> Option<Arc<Map<String, Value>>> {
        shared_records
            .and_then(|sr| sr.get(id))
            .map(|r| Arc::clone(&r.record))
    };

    let meta_title = state
        .meta
        .data
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(&state.slug)
        .to_string();
    let mut meta_stored = stored_from_mat(
        &state.meta,
        shared_arc("_meta"),
        meta_title,
        None,
        None,
        None,
        None,
    );
    meta_stored.status = Some("active".to_string());
    records.insert("_meta".to_string(), meta_stored);

    for (nid, nrec) in &state.nodes {
        let label = nrec
            .data
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or(nid)
            .to_string();
        let ntype = nrec.data.get("type").and_then(|v| v.as_str()).map(|s| s.to_string());
        records.insert(
            nid.clone(),
            stored_from_mat(nrec, shared_arc(nid), label, ntype, None, None, None),
        );
    }

    let mut incident_edges: HashMap<String, Vec<IncidentEdge>> = HashMap::new();
    let mut skeleton_edges = Vec::with_capacity(state.edges.len());

    for (eid, erec) in &state.edges {
        let src = erec.data.get("src").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let dst = erec.data.get("dst").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let rel = erec.data.get("rel").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let label = format!("{src} {rel} {dst}");
        let status = erec.data.get("status").and_then(|v| v.as_str()).unwrap_or("active").to_string();
        let polarity = erec.data.get("polarity").and_then(|v| v.as_str()).unwrap_or("asserted").to_string();
        let confidence = erec.data.get("confidence").and_then(|v| v.as_f64());

        skeleton_edges.push((eid.clone(), src.clone(), dst.clone()));

        incident_edges.entry(src.clone()).or_default().push(IncidentEdge {
            id: eid.clone(),
            src: src.clone(),
            dst: dst.clone(),
            rel: rel.clone(),
            direction: "out",
            other_id: dst.clone(),
            status: status.clone(),
            polarity: polarity.clone(),
            confidence,
            delta_state: erec.delta_state.clone(),
        });
        if dst != src {
            incident_edges.entry(dst.clone()).or_default().push(IncidentEdge {
                id: eid.clone(),
                src: src.clone(),
                dst: dst.clone(),
                rel: rel.clone(),
                direction: "in",
                other_id: src.clone(),
                status,
                polarity,
                confidence,
                delta_state: erec.delta_state.clone(),
            });
        }

        records.insert(
            eid.clone(),
            stored_from_mat(
                erec,
                shared_arc(eid),
                label,
                None,
                Some(rel),
                Some(src),
                Some(dst),
            ),
        );
    }

    for list in incident_edges.values_mut() {
        list.sort_by(|a, b| {
            a.direction
                .cmp(b.direction)
                .then_with(|| a.rel.cmp(&b.rel))
                .then_with(|| a.other_id.cmp(&b.other_id))
        });
    }

    for (cid, crec) in &state.conflicts {
        let kind = crec.data.get("kind").and_then(|v| v.as_str()).map(|s| s.to_string());
        records.insert(
            cid.clone(),
            stored_from_mat(crec, shared_arc(cid), cid.clone(), kind, None, None, None),
        );
    }

    let csr_topology = Some(CsrTopology::from_undirected_edges(
        node_ids.clone(),
        &skeleton_edges,
    ));

    // Offload cold record JSON payloads when record count exceeds cold_store_threshold
    // AND a real disk-backed cold store (sqlite-cold-store) is compiled in.
    let cold_store: Option<Arc<dyn ColdRecordStore>> = if records.len() > cold_store_threshold {
        if let Some(store) = create_default_cold_store(&state.slug) {
            let serialized: Vec<(String, String)> = records
                .iter()
                .filter_map(|(id, rec)| {
                    serde_json::to_string(&*rec.record)
                        .ok()
                        .map(|payload| (id.clone(), payload))
                })
                .collect();
            let batch_refs: Vec<(&str, &str)> = serialized
                .iter()
                .map(|(id, payload)| (id.as_str(), payload.as_str()))
                .collect();
            let delta_state_refs: Vec<(&str, &str)> = records
                .iter()
                .map(|(id, rec)| (id.as_str(), rec.delta_state.as_str()))
                .collect();
            if store.put_batch(&batch_refs).is_ok()
                && store.put_delta_states(&delta_state_refs).is_ok()
            {
                let empty_map = Arc::new(Map::new());
                for rec in records.values_mut() {
                    rec.record = Arc::clone(&empty_map);
                }
                incident_edges.clear();
                incident_edges.shrink_to_fit();
                Some(store)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    ModeData {
        records,
        incident_edges,
        force_skeleton: PrecompressedBytes::from_json(force_proj, precompress),
        force_coords,
        node_ids,
        skeleton_edges,
        csr_topology,
        cold_store,
        lazy_layouts: RwLock::new(HashMap::new()),
        audit_summary,
        audit_findings,
    }
}

fn classify_archive_file(st: &FileStat) -> Value {
    let fname = st.relpath.rsplit('/').next().unwrap_or(&st.relpath);
    let (stem, archived_at, ext) = if let Some(caps) = archive_filename_re().captures(fname) {
        (
            caps.name("stem").map(|m| m.as_str().to_string()).unwrap_or_default(),
            caps.name("ts").map(|m| m.as_str().to_string()),
            caps.name("ext").map(|m| m.as_str().to_ascii_lowercase()).unwrap_or_default(),
        )
    } else if let Some((s, e)) = fname.rsplit_once('.') {
        (s.to_string(), None, e.to_ascii_lowercase())
    } else {
        (fname.to_string(), None, String::new())
    };

    let kind = if stem == "schema" {
        "schema"
    } else if stem == "index" {
        "index"
    } else if ext == "jsonl" && stem.contains("__") {
        "delta"
    } else if ext == "jsonl" {
        "graph"
    } else {
        "other"
    };

    json!({
        "filename": fname,
        "stem": stem,
        "archived_at": archived_at,
        "artifact_kind": kind,
        "size_bytes": st.size_bytes,
        "mime_type": st.mime_type,
        "diff_summary": Value::Null,
    })
}

fn extract_ids_from_jsonl(raw: &[u8]) -> (HashSet<String>, HashSet<String>) {
    let mut nodes = HashSet::new();
    let mut edges = HashSet::new();
    for line in raw.split(|&b| b == b'\n') {
        if let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(line) {
            let rt = obj.get("record_type").and_then(|v| v.as_str());
            let rid = obj.get("id").and_then(|v| v.as_str());
            match (rt, rid) {
                (Some("node"), Some(id)) => {
                    nodes.insert(id.to_string());
                }
                (Some("edge"), Some(id)) => {
                    edges.insert(id.to_string());
                }
                _ => {}
            }
        }
    }
    (nodes, edges)
}

async fn compute_local_archive_diffs(
    storage: &dyn StorageBackend,
    inv: &RepoInventory,
    entries: &mut [Value],
) {
    let mut cur_cache: HashMap<String, (HashSet<String>, HashSet<String>)> = HashMap::new();
    for entry in entries.iter_mut() {
        if entry["artifact_kind"].as_str() != Some("graph") {
            continue;
        }
        let stem = entry["stem"].as_str().unwrap_or("").to_string();
        let fname = entry["filename"].as_str().unwrap_or("").to_string();
        let Ok(arch_bytes) = storage.read_bytes(&format!("archive/{fname}")).await else {
            continue;
        };
        let (arch_nodes, arch_edges) = extract_ids_from_jsonl(&arch_bytes);
        let Some(gf) = inv.graph_files.get(&stem) else {
            continue;
        };
        if !cur_cache.contains_key(&stem) {
            if let Ok(cur_bytes) = storage.read_bytes(&gf.relpath).await {
                cur_cache.insert(stem.clone(), extract_ids_from_jsonl(&cur_bytes));
            }
        }
        if let Some((cur_nodes, cur_edges)) = cur_cache.get(&stem) {
            let mut added_nodes: Vec<String> = cur_nodes.difference(&arch_nodes).cloned().collect();
            let mut removed_nodes: Vec<String> = arch_nodes.difference(cur_nodes).cloned().collect();
            let mut added_edges: Vec<String> = cur_edges.difference(&arch_edges).cloned().collect();
            let mut removed_edges: Vec<String> = arch_edges.difference(cur_edges).cloned().collect();
            added_nodes.sort();
            removed_nodes.sort();
            added_edges.sort();
            removed_edges.sort();
            entry["diff_summary"] = json!({
                "compared_to": format!("graphs/{stem}.jsonl"),
                "added_nodes": added_nodes,
                "removed_nodes": removed_nodes,
                "added_edges": added_edges,
                "removed_edges": removed_edges,
                "archive_node_count": arch_nodes.len(),
                "archive_edge_count": arch_edges.len(),
            });
        }
    }
}

pub fn compiler_version() -> &'static str {
    COMPILER_VERSION
}

#[cfg(test)]
mod cold_store_threshold_tests {
    use super::*;
    use crate::storage::local_fs::LocalFSBackend;

    fn write_sample_repo(dir: &std::path::Path) {
        std::fs::create_dir_all(dir.join("graphs")).unwrap();
        let graph_jsonl = concat!(
            r#"{"record_type":"_meta","graph_id":"demo","title":"Demo Graph","domain":"testing","summary":"Cold store test graph","updated_at":"2026-01-01T00:00:00Z","tags":["test"]}"#,
            "\n",
            r#"{"record_type":"node","id":"node:a","type":"concept","label":"Alpha Node","summary":"Quantum resonance payload","status":"active","confidence":0.95}"#,
            "\n",
            r#"{"record_type":"node","id":"node:b","type":"concept","label":"Beta Node","summary":"Sparse matrix payload","status":"active","confidence":0.85}"#,
            "\n",
            r#"{"record_type":"edge","id":"edge:ab","src":"node:a","dst":"node:b","rel":"influences","status":"active","polarity":"asserted","confidence":0.9}"#,
            "\n"
        );
        std::fs::write(dir.join("graphs/demo.jsonl"), graph_jsonl).unwrap();
    }

    #[tokio::test]
    async fn threshold_offloading_preserves_csr_topology_and_transparent_lookups() {
        let tmp = tempfile::tempdir().unwrap();
        write_sample_repo(tmp.path());

        let storage: Arc<dyn StorageBackend> = Arc::new(LocalFSBackend::new(tmp.path()).unwrap());

        // 1. Below threshold (default 50_000): payloads remain in RAM, cold_store is None.
        let handle_hot = StoreHandle::with_cold_store_threshold(Arc::clone(&storage), false, 50_000);
        handle_hot.build(true).await.unwrap();
        let store_hot = handle_hot.load().unwrap();
        let slug_hot = &store_hot.slugs["demo"];
        assert!(!slug_hot.folded.is_cold_offloaded());
        assert!(!slug_hot.canonical_offloaded);
        assert!(slug_hot.folded.cold_store.is_none());
        let hot_csr = slug_hot
            .folded
            .csr_topology
            .as_ref()
            .expect("csr_topology must be built for hot slugs");
        let hot_a = hot_csr.node_index("node:a").unwrap();
        let hot_b = hot_csr.node_index("node:b").unwrap();
        assert_eq!(hot_csr.degree(hot_a), 1);
        assert_eq!(hot_csr.neighbors_of(hot_a), &[hot_b]);

        // 2. Above threshold (threshold = 2, graph has 4 records):
        //    - With sqlite-cold-store feature: offloads to SqliteColdStore.
        //    - Without sqlite-cold-store (--no-default-features): stays in RAM (no InMemoryColdStore bloat).
        let handle_cold = StoreHandle::with_cold_store_threshold(Arc::clone(&storage), false, 2);
        handle_cold.build(true).await.unwrap();
        let store_cold = handle_cold.load().unwrap();
        let slug_cold = &store_cold.slugs["demo"];
        let cold_csr = slug_cold
            .folded
            .csr_topology
            .as_ref()
            .expect("csr_topology must be preserved when cold-offloaded");
        let cold_a = cold_csr.node_index("node:a").unwrap();
        let cold_b = cold_csr.node_index("node:b").unwrap();
        assert_eq!(cold_csr.degree(cold_a), 1);
        assert_eq!(cold_csr.neighbors_of(cold_a), &[cold_b]);

        #[cfg(feature = "sqlite-cold-store")]
        {
            assert!(slug_cold.folded.is_cold_offloaded());
            assert!(slug_cold.canonical_offloaded);
            assert!(slug_cold.canonical_state.nodes.is_empty());
            assert!(slug_cold.canonical_state.edges.is_empty());
            assert!(slug_cold.folded.incident_edges.is_empty());
            let cold = slug_cold
                .folded
                .cold_store
                .as_ref()
                .expect("cold_store must be populated above threshold");
            assert_eq!(cold.len(), 4);
            assert_eq!(cold.backend_name(), "sqlite");
            assert!(slug_cold.folded.records["node:a"].record.is_empty());

            // Direct cold store search finds matching record IDs.
            let cold_hits = slug_cold
                .folded
                .search_cold_store("Quantum resonance", 10)
                .unwrap();
            assert_eq!(cold_hits, vec!["node:a".to_string()]);
        }

        #[cfg(not(feature = "sqlite-cold-store"))]
        {
            assert!(!slug_cold.folded.is_cold_offloaded());
            assert!(!slug_cold.canonical_offloaded);
            assert!(slug_cold.folded.cold_store.is_none());
            assert!(!slug_cold.folded.records["node:a"].record.is_empty());
        }

        // Transparent get_record reads full payload identically to hot store.
        let rec_hot = store_hot.get_record("demo", "node:a", "folded").unwrap();
        let rec_cold = store_cold.get_record("demo", "node:a", "folded").unwrap();
        assert_eq!(rec_cold, rec_hot);
        assert_eq!(
            rec_cold["record"]["summary"].as_str(),
            Some("Quantum resonance payload")
        );

        // Transparent list_records with include_record=true and text query.
        let list_cold = store_cold.list_records(
            "demo",
            &ListRecordsParams {
                mode: "canonical",
                q: Some("resonance"),
                include_record: true,
                ..ListRecordsParams::default()
            },
        );
        assert_eq!(list_cold["total"].as_u64(), Some(1));
        assert_eq!(
            list_cold["items"][0]["record"]["summary"].as_str(),
            Some("Quantum resonance payload")
        );

        // Hard invariant: knowledge-graphs directory remains 100% read-only (no extra files written).
        let entries: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(entries, vec!["graphs".to_string()]);
    }

    #[cfg(feature = "sqlite-cold-store")]
    #[tokio::test]
    async fn sqlite_cold_store_threshold_offloading_supports_fts5_and_deltas() {
        let tmp = tempfile::tempdir().unwrap();
        write_sample_repo(tmp.path());
        std::fs::create_dir_all(tmp.path().join("deltas")).unwrap();
        let delta_jsonl = concat!(
            r#"{"record_type":"_delta_meta","id":"_delta_meta","target_graph":"demo","author":"tester","ts":"2026-01-02T00:00:00Z"}"#,
            "\n",
            r#"{"record_type":"delta","op":"add_node","target_id":"node:c","data":{"record_type":"node","id":"node:c","type":"concept","label":"Gamma Node","summary":"Delta added hyperspace payload","status":"active"}}"#,
            "\n"
        );
        std::fs::write(tmp.path().join("deltas/demo__20260102T000000Z__tester.jsonl"), delta_jsonl).unwrap();

        let storage: Arc<dyn StorageBackend> = Arc::new(LocalFSBackend::new(tmp.path()).unwrap());
        let handle = StoreHandle::with_cold_store_threshold(storage, false, 2);
        handle.build(true).await.unwrap();
        let store = handle.load().unwrap();
        let slug = &store.slugs["demo"];

        assert_eq!(
            slug.canonical.cold_store.as_ref().unwrap().backend_name(),
            "sqlite"
        );
        assert_eq!(
            slug.folded.cold_store.as_ref().unwrap().backend_name(),
            "sqlite"
        );

        // Canonical does not have node:c, while folded resolves it from SQLite cold store.
        assert!(store.get_record("demo", "node:c", "canonical").is_none());
        let fold_c = store.get_record("demo", "node:c", "folded").unwrap();
        assert_eq!(
            fold_c["record"]["summary"].as_str(),
            Some("Delta added hyperspace payload")
        );

        // FTS5 search on folded cold store matches the delta-added text.
        let hits = slug.folded.search_cold_store("hyperspace", 10).unwrap();
        assert_eq!(hits, vec!["node:c".to_string()]);
    }
}

