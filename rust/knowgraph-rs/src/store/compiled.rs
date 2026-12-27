//! Immutable lock-free CompiledStore (ArcSwap) and incremental AOT compiler orchestrator.

use arc_swap::ArcSwapOption;
use chrono::Utc;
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
    build_meta_graph, build_overview_supergraph, build_slim_projections, compile_schema_artifact,
    LAYOUT_NAMES,
};
use crate::models::archive_filename_re;
use crate::storage::{FileStat, StorageBackend, StorageError};
use crate::store::precompressed::PrecompressedBytes;
use crate::store::search::SearchIndex;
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
    pub record: Value,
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
pub struct ModeData {
    pub records: HashMap<String, StoredRecord>,
    pub incident_edges: HashMap<String, Vec<IncidentEdge>>,
    pub skeletons: HashMap<&'static str, PrecompressedBytes>,
    pub skeleton_edges: Vec<(String, String, String)>, // (id, src, dst)
    pub audit_summary: Value,
    pub audit_findings: Vec<Value>,
}

#[derive(Debug)]
pub struct CompiledSlug {
    pub slug: String,
    pub canonical_state: GraphState,
    pub folded_state: GraphState,
    pub parsed_deltas: Vec<ParsedDeltaFile>,
    pub processed_deltas: Vec<ProcessedDelta>,
    pub folded: ModeData,
    pub canonical: ModeData,
    pub folded_force_projection: Value,
    pub canonical_counts: Value,
    pub meta_summary: String,
}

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
    pub search_index: SearchIndex,
}

#[derive(Debug, Default)]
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
}

impl CompiledStore {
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
        let mut out = json!({
            "graph_id": slug,
            "mode": safe_mode,
            "record_id": rec.record_id,
            "record_type": rec.record_type,
            "delta_state": rec.delta_state,
            "origin_file": rec.origin_file,
            "origin_line": rec.origin_line,
            "record": rec.record,
            "lineage": rec.lineage,
        });
        if rec.record_type == "node" {
            let inc: Vec<Value> = mdata
                .incident_edges
                .get(record_id)
                .map(|v| v.iter().map(|e| e.to_json()).collect())
                .unwrap_or_default();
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
        let q_lower = params
            .q
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());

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
                    let in_id = r.record_id.to_lowercase().contains(ql);
                    let in_label = r.label.to_lowercase().contains(ql);
                    let in_json = !in_id
                        && !in_label
                        && serde_json::to_string(&r.record)
                            .map(|s| s.to_lowercase().contains(ql))
                            .unwrap_or(false);
                    if !in_id && !in_label && !in_json {
                        return false;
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
        let items: Vec<Value> = filtered
            .into_iter()
            .skip(safe_offset)
            .take(safe_limit)
            .map(|r| {
                json!({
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
                    "record": r.record,
                })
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
    current: ArcSwapOption<CompiledStore>,
    build_lock: Mutex<()>,
}

impl StoreHandle {
    pub fn new(storage: Arc<dyn StorageBackend>, precompress: bool) -> Self {
        Self {
            storage,
            precompress,
            current: ArcSwapOption::empty(),
            build_lock: Mutex::new(()),
        }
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

        // Reuse clean slugs via Arc::clone
        let mut new_slugs: BTreeMap<String, Arc<CompiledSlug>> = BTreeMap::new();
        if let Some(ref prev) = prev_opt {
            if !cdiff.full_rebuild {
                for (slug, sdata) in &prev.slugs {
                    if !cdiff.dirty_slugs.contains(slug) && !cdiff.deleted_slugs.contains(slug) {
                        new_slugs.insert(slug.clone(), Arc::clone(sdata));
                    }
                }
            }
        }

        // Compile dirty slugs
        for slug in &dirty_sorted {
            let mut parse_errors: Vec<ParseErrorItem> = Vec::new();
            let mut graph_size = 0usize;
            let parsed_graph: Option<ParsedGraphFile> = if let Some(gf) = inv.graph_files.get(slug)
            {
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
            let folded_state =
                fold_graph_with_deltas(&canonical_state, &parsed_deltas, schema_data.as_ref(), None);

            let folded_projs = build_slim_projections(&folded_state, schema_data.as_ref());
            let canonical_projs = build_slim_projections(&canonical_state, schema_data.as_ref());

            let idx_entry = index_by_slug.get(slug);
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

            let folded_force_projection = folded_projs["force"].clone();
            let canonical_counts = json!({
                "nodes": canonical_state.nodes.len(),
                "edges": canonical_state.edges.len(),
                "conflicts": canonical_state.conflicts.len(),
            });
            let meta_summary = folded_state
                .meta
                .data
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let folded_mode =
                build_mode_data(&folded_state, &folded_projs, fold_sum, fold_find, self.precompress);
            let canonical_mode = build_mode_data(
                &canonical_state,
                &canonical_projs,
                can_sum,
                can_find,
                self.precompress,
            );
            let processed_deltas = folded_state.processed_deltas.clone();

            new_slugs.insert(
                slug.clone(),
                Arc::new(CompiledSlug {
                    slug: slug.clone(),
                    canonical_state,
                    folded_state,
                    parsed_deltas,
                    processed_deltas,
                    folded: folded_mode,
                    canonical: canonical_mode,
                    folded_force_projection,
                    canonical_counts,
                    meta_summary,
                }),
            );
        }

        // Repo-wide audit
        let repo_audit = audit_repository(&inv, schema_data.as_ref());

        // Archive index
        let mut archive_entries: Vec<Value> = inv
            .archive_files
            .iter()
            .map(classify_archive_file)
            .collect();
        if self.storage.backend_name() == "local" {
            compute_local_archive_diffs(self.storage.as_ref(), &inv, &mut archive_entries).await;
        }
        archive_entries.sort_by(|a, b| {
            let sa = a["stem"].as_str().unwrap_or("");
            let sb = b["stem"].as_str().unwrap_or("");
            let ta = a["archived_at"].as_str().unwrap_or("");
            let tb = b["archived_at"].as_str().unwrap_or("");
            sa.cmp(sb).then_with(|| tb.cmp(ta))
        });

        // Assemble meta_graph & overview_supergraph
        let mut folded_projs_map = BTreeMap::new();
        let mut canonical_counts_map = HashMap::new();
        let mut audit_summaries_map = HashMap::new();
        let mut meta_summaries_map = HashMap::new();
        for (slug, sdata) in &new_slugs {
            folded_projs_map.insert(slug.clone(), sdata.folded_force_projection.clone());
            canonical_counts_map.insert(slug.clone(), sdata.canonical_counts.clone());
            audit_summaries_map.insert(slug.clone(), sdata.folded.audit_summary.clone());
            meta_summaries_map.insert(slug.clone(), sdata.meta_summary.clone());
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
        let search_index = SearchIndex::build(new_slugs.values().map(|s| &s.folded_state));

        let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0;
        let built_at = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let mut deleted_sorted: Vec<String> = cdiff.deleted_slugs.iter().cloned().collect();
        deleted_sorted.sort();

        let report = BuildReport {
            cache_hit: false,
            full_rebuild: cdiff.full_rebuild,
            dirty_slugs: dirty_sorted,
            deleted_slugs: deleted_sorted,
            total_slugs: fp.slug_hashes.len(),
            elapsed_ms,
            global_hash: fp.global_hash.clone(),
            built_at: built_at.clone(),
        };

        let schema_version = schema_data
            .as_ref()
            .and_then(|s| s.get("schema_version"))
            .and_then(|v| v.as_str())
            .unwrap_or("1.1.1")
            .to_string();

        let store = CompiledStore {
            fingerprint: fp,
            schema_version,
            built_at,
            last_build_ms: elapsed_ms,
            last_report: report.clone(),
            raw_schema: schema_data,
            schema_compiled: PrecompressedBytes::from_json(&schema_compiled_val, self.precompress),
            meta_graph: PrecompressedBytes::from_json(&meta_graph_val, self.precompress),
            overview_supergraph: PrecompressedBytes::from_json(&overview_val, self.precompress),
            slugs: new_slugs,
            repo_audit,
            archive_index: archive_entries,
            search_index,
        };

        self.current.store(Some(Arc::new(store)));
        Ok(report)
    }
}

fn stored_from_mat(m: &MaterializedRecord, label: String, node_type: Option<String>, edge_rel: Option<String>, edge_src: Option<String>, edge_dst: Option<String>) -> StoredRecord {
    let d = &m.data;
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
        record: Value::Object(m.data.clone()),
        lineage: m.lineage.clone(),
    }
}

fn build_mode_data(
    state: &GraphState,
    projs: &HashMap<&'static str, Value>,
    audit_summary: Value,
    audit_findings: Vec<Value>,
    precompress: bool,
) -> ModeData {
    let mut records = HashMap::with_capacity(
        1 + state.nodes.len() + state.edges.len() + state.conflicts.len(),
    );

    let meta_title = state
        .meta
        .data
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(&state.slug)
        .to_string();
    let mut meta_stored = stored_from_mat(&state.meta, meta_title, None, None, None, None);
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
            stored_from_mat(nrec, label, ntype, None, None, None),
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
            stored_from_mat(erec, label, None, Some(rel), Some(src), Some(dst)),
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
            stored_from_mat(crec, cid.clone(), kind, None, None, None),
        );
    }

    let mut skeletons = HashMap::with_capacity(LAYOUT_NAMES.len());
    for &layout in LAYOUT_NAMES {
        if let Some(val) = projs.get(layout) {
            skeletons.insert(layout, PrecompressedBytes::from_json(val, precompress));
        }
    }

    ModeData {
        records,
        incident_edges,
        skeletons,
        skeleton_edges,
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
