//! Stateful WASM engine (`KnowGraphEngine`) keeping the compact SoA `WorkspaceIndex`
//! alive inside WASM linear memory and exporting zero-copy `KGB1` binary buffers!
//!
//! Eliminates v4's multi-MB JSON serialization wall and JS re-implementations of
//! PageRank, BM25, ego BFS, shortest path, and record pagination.

use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

use crate::fingerprint::scan_inventory;
use crate::ingest::parse_json_bytes;
use crate::projection::build_combined_binary;
use crate::schema::{parse_date_yyyymmdd, FileStat};
use crate::science::{extract_ego, find_shortest_path, EgoOptions, PathOptions, TraversalDirection};
use crate::search::SearchQuery;
use crate::workspace::{RawPartitionInput, WorkspaceIndex};
use crate::CORE_VERSION;

#[derive(Debug, Deserialize)]
struct InputFile {
    relpath: String,
    #[serde(default)]
    content: String,
    size_bytes: Option<u64>,
    mime_type: Option<String>,
    mtime_ns: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct InputFilesWrapper {
    files: Vec<InputFile>,
}

fn normalize_relpath(raw: &str) -> Option<String> {
    let replaced = raw.trim().replace('\\', "/");
    let parts: Vec<&str> = replaced
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    Some(parts.join("/"))
}

fn infer_mime(relpath: &str) -> &'static str {
    let lower = relpath.to_ascii_lowercase();
    if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".jsonl") || lower.ends_with(".ndjson") {
        "application/x-ndjson"
    } else {
        "application/octet-stream"
    }
}

/// Core stateful engine usable directly from native Rust tests and wrapped by `wasm_bindgen`.
pub struct EngineInner {
    workspace: WorkspaceIndex,
    raw_files: HashMap<String, Vec<u8>>,
}

impl EngineInner {
    pub fn from_files_json(files_json: &str) -> Result<Self, String> {
        let trimmed = files_json.trim();
        let items: Vec<InputFile> = if trimmed.is_empty() {
            Vec::new()
        } else if trimmed.starts_with('{') {
            serde_json::from_str::<InputFilesWrapper>(trimmed)
                .map_err(|e| format!("Invalid files wrapper JSON: {e}"))?
                .files
        } else {
            serde_json::from_str(trimmed).map_err(|e| format!("Invalid files JSON: {e}"))?
        };

        let mut stats = Vec::with_capacity(items.len());
        let mut raw_files: HashMap<String, Vec<u8>> = HashMap::with_capacity(items.len());
        let mut dup_counts: HashMap<String, usize> = HashMap::new();

        for item in items {
            let Some(rel) = normalize_relpath(&item.relpath) else {
                continue;
            };
            let cnt = dup_counts.entry(rel.clone()).or_insert(0);
            *cnt += 1;
            let bytes = item.content.into_bytes();
            let size = item.size_bytes.unwrap_or(bytes.len() as u64);
            let mime = item
                .mime_type
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| infer_mime(&rel).to_string());
            stats.push(FileStat {
                relpath: rel.clone(),
                size_bytes: size,
                mtime_ns: item.mtime_ns.unwrap_or(0),
                checksum: None,
                mime_type: mime,
                file_id: None,
                duplicate_count: *cnt,
            });
            raw_files.insert(rel, bytes);
        }

        let inv = scan_inventory(stats);
        let raw_schema = inv
            .schema_file
            .as_ref()
            .and_then(|f| raw_files.get(&f.relpath))
            .and_then(|b| parse_json_bytes(b).ok());
        let raw_index = inv
            .index_file
            .as_ref()
            .and_then(|f| raw_files.get(&f.relpath))
            .and_then(|b| parse_json_bytes(b).ok());

        let mut fetched = Vec::with_capacity(inv.graph_files.len());
        for (gid, gf) in &inv.graph_files {
            let Some(gbytes) = raw_files.get(&gf.relpath) else {
                continue;
            };
            let mut legacy_deltas = Vec::new();
            if let Some(dlist) = inv.delta_files.get(gid) {
                for df in dlist {
                    if let Some(db) = raw_files.get(&df.relpath) {
                        legacy_deltas.push((df.relpath.clone(), db.clone()));
                    }
                }
            }
            fetched.push(RawPartitionInput {
                graph_id: gid.clone(),
                relpath: gf.relpath.clone(),
                graph_bytes: gbytes.clone(),
                legacy_deltas,
            });
        }

        let workspace = WorkspaceIndex::build(&inv, None, raw_schema, raw_index, fetched, true);
        Ok(Self { workspace, raw_files })
    }

    pub fn health_json(&self) -> String {
        json!({
            "status": "ok",
            "local_mode": true,
            "wasm": true,
            "version": CORE_VERSION,
            "schema_version": self.workspace.schema_version,
            "graph_count": self.workspace.partitions.len(),
            "graphs": self.workspace.partitions.keys().collect::<Vec<_>>(),
            "ram_bytes": self.workspace.estimated_ram_bytes(),
        })
        .to_string()
    }

    pub fn schema_json(&self) -> String {
        self.workspace.schema_artifact.to_string()
    }

    pub fn catalog_json(&self) -> String {
        self.workspace.catalog_json.to_string()
    }

    pub fn overview_bin(&self, max_nodes: u32, rank: &str) -> Vec<u8> {
        if max_nodes == 0 && (rank.is_empty() || rank == "pagerank") {
            return self.workspace.combined_bin.clone();
        }
        let sizes: Vec<(String, usize)> = self
            .workspace
            .partitions
            .iter()
            .map(|(gid, cp)| (gid.clone(), cp.partition.nodes.len()))
            .collect();
        let pairs: Vec<(String, String)> = self
            .workspace
            .partitions
            .values()
            .flat_map(|cp| {
                cp.partition
                    .xrefs
                    .iter()
                    .map(|x| (cp.partition.graph_id.clone(), x.target_graph.clone()))
            })
            .collect();
        let offsets = crate::layout::compute_combined_offsets(&sizes, &pairs);
        let parts_slice: Vec<_> = self
            .workspace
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
        let limit = (max_nodes > 0).then_some(max_nodes as usize);
        let (bin, _) = build_combined_binary(&parts_slice, limit, if rank.is_empty() { "pagerank" } else { rank });
        bin
    }

    pub fn overview_json(&self) -> String {
        self.workspace.combined_json.to_string()
    }

    pub fn topology_bin(
        &self,
        graph_id: &str,
        layout: &str,
        max_nodes: u32,
        rank: &str,
        as_of: &str,
    ) -> Result<Vec<u8>, String> {
        let cp = self
            .workspace
            .partitions
            .get(graph_id)
            .ok_or_else(|| format!("Unknown graph_id: {graph_id}"))?;
        let limit = (max_nodes > 0).then_some(max_nodes as usize);
        let as_of_i = if as_of.is_empty() {
            None
        } else {
            parse_date_yyyymmdd(as_of)
        };
        let r = if rank.is_empty() { "pagerank" } else { rank };
        Ok(cp.topology_bin(layout, limit, r, as_of_i))
    }

    pub fn topology_json(
        &self,
        graph_id: &str,
        layout: &str,
        max_nodes: u32,
        rank: &str,
        as_of: &str,
    ) -> Result<String, String> {
        let cp = self
            .workspace
            .partitions
            .get(graph_id)
            .ok_or_else(|| format!("Unknown graph_id: {graph_id}"))?;
        let limit = (max_nodes > 0).then_some(max_nodes as usize);
        let as_of_i = if as_of.is_empty() {
            None
        } else {
            parse_date_yyyymmdd(as_of)
        };
        let r = if rank.is_empty() { "pagerank" } else { rank };
        Ok(cp.topology_json(layout, limit, r, as_of_i).to_string())
    }

    pub fn insights_json(&self, graph_id: &str) -> Result<String, String> {
        let cp = self
            .workspace
            .partitions
            .get(graph_id)
            .ok_or_else(|| format!("Unknown graph_id: {graph_id}"))?;
        Ok(cp.insights_json.to_string())
    }

    pub fn record_json(&self, graph_id: &str, record_id: &str) -> Result<String, String> {
        let cp = self
            .workspace
            .partitions
            .get(graph_id)
            .ok_or_else(|| format!("Unknown graph_id: {graph_id}"))?;
        let p = &cp.partition;
        let (rtype, line, record) = p
            .resolve_record_map(record_id)
            .ok_or_else(|| format!("Record not found: {record_id}"))?;
        let mut incident = Value::Array(Vec::new());
        let mut incident_total = 0usize;
        let mut metrics = Value::Null;
        if rtype == "node" {
            if let Some(ni) = p.node_idx(record_id) {
                let (list, total) = p.incident_edges_json(ni, 100);
                incident = Value::Array(list);
                incident_total = total;
                let i = ni as usize;
                metrics = json!({
                    "degree": cp.analytics.degree[i],
                    "pagerank": cp.analytics.pagerank[i],
                    "betweenness": cp.analytics.betweenness[i],
                    "clustering": cp.analytics.clustering[i],
                    "community": cp.analytics.community_ids[i],
                });
            }
        }
        Ok(json!({
            "graph_id": graph_id,
            "record_id": record_id,
            "record_type": rtype,
            "origin_file": format!("graphs/{graph_id}.jsonl"),
            "origin_line": line,
            "record": record,
            "metrics": metrics,
            "incident_edges": incident,
            "incident_total": incident_total,
        })
        .to_string())
    }

    pub fn records_batch_json(&self, graph_id: &str, ids_json: &str) -> Result<String, String> {
        let ids: Vec<String> =
            serde_json::from_str(ids_json).map_err(|e| format!("Invalid ids JSON: {e}"))?;
        let mut items = Vec::with_capacity(ids.len().min(200));
        for id in ids.into_iter().take(200) {
            if let Ok(s) = self.record_json(graph_id, &id) {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    items.push(v);
                }
            }
        }
        Ok(json!({ "graph_id": graph_id, "items": items }).to_string())
    }

    pub fn list_records_json(&self, graph_id: &str, params_json: &str) -> Result<String, String> {
        let cp = self
            .workspace
            .partitions
            .get(graph_id)
            .ok_or_else(|| format!("Unknown graph_id: {graph_id}"))?;
        let params: Map<String, Value> = serde_json::from_str(params_json).unwrap_or_default();
        let rtype_flt = params.get("record_type").and_then(Value::as_str).filter(|s| !s.is_empty());
        let status_flt = params.get("status").and_then(Value::as_str).filter(|s| !s.is_empty());
        let q_flt = params.get("q").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let sort_by = params.get("sort_by").and_then(Value::as_str).unwrap_or("id");
        let desc = params.get("sort_dir").and_then(Value::as_str) == Some("desc");
        let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1, 2000) as usize;
        let include_record = params.get("include_record").and_then(Value::as_bool).unwrap_or(false);

        let p = &cp.partition;
        let mut search_allow: Option<std::collections::HashSet<String>> = None;
        if let Some(q) = q_flt {
            let hits = self.workspace.search(&SearchQuery {
                q,
                graph: Some(graph_id),
                record_type: rtype_flt,
                status: status_flt,
                limit: 200,
                ..Default::default()
            });
            search_allow = Some(
                hits.into_iter()
                    .filter_map(|h| h["record_id"].as_str().map(str::to_string))
                    .collect(),
            );
        }

        struct RecordRow {
            id: String,
            record_type: String,
            subtype: String,
            label: String,
            status: String,
            confidence: f32,
            record: Option<Value>,
        }
        let mut rows: Vec<RecordRow> = Vec::new();
        let mut push_node = |ni: usize| {
            let id = p.node_id(ni as u32);
            if let Some(ref allow) = search_allow {
                if !allow.contains(id) {
                    return;
                }
            }
            let st = p.nodes.status[ni].as_str();
            if status_flt.is_some_and(|s| s != st) {
                return;
            }
            let rec = include_record.then(|| Value::Object(p.slab.get_json_map(p.nodes.payload[ni])));
            rows.push(RecordRow {
                id: id.to_string(),
                record_type: "node".to_string(),
                subtype: p.node_type(ni as u32).to_string(),
                label: p.node_label(ni as u32).to_string(),
                status: st.to_string(),
                confidence: p.nodes.confidence[ni],
                record: rec,
            });
        };
        if rtype_flt.is_none() || rtype_flt == Some("node") {
            for ni in 0..p.nodes.len() {
                push_node(ni);
            }
        }
        if rtype_flt.is_none() || rtype_flt == Some("edge") {
            for ei in 0..p.edges.len() {
                let id = p.edge_id(ei as u32);
                if let Some(ref allow) = search_allow {
                    if !allow.contains(id) {
                        continue;
                    }
                }
                let st = p.edges.flags[ei].status().as_str();
                if status_flt.is_some_and(|s| s != st) {
                    continue;
                }
                let label = format!(
                    "{} {} {}",
                    p.interner.resolve(p.edges.src_sym[ei]),
                    p.edge_rel(ei as u32),
                    p.interner.resolve(p.edges.dst_sym[ei])
                );
                let rec = include_record.then(|| Value::Object(p.slab.get_json_map(p.edges.payload[ei])));
                rows.push(RecordRow {
                    id: id.to_string(),
                    record_type: "edge".to_string(),
                    subtype: p.edge_rel(ei as u32).to_string(),
                    label,
                    status: st.to_string(),
                    confidence: p.edges.confidence[ei],
                    record: rec,
                });
            }
        }
        if rtype_flt.is_none() || rtype_flt == Some("conflict") {
            for ci in 0..p.conflicts.len() {
                let id = p.conflict_id(ci as u32);
                if let Some(ref allow) = search_allow {
                    if !allow.contains(id) {
                        continue;
                    }
                }
                let st = p.conflicts.status[ci].as_str();
                if status_flt.is_some_and(|s| s != st) {
                    continue;
                }
                let rec = include_record.then(|| Value::Object(p.slab.get_json_map(p.conflicts.payload[ci])));
                rows.push(RecordRow {
                    id: id.to_string(),
                    record_type: "conflict".to_string(),
                    subtype: p.conflicts.kind[ci].as_str().to_string(),
                    label: id.to_string(),
                    status: st.to_string(),
                    confidence: 0.0,
                    record: rec,
                });
            }
        }

        rows.sort_by(|a, b| {
            let ord = match sort_by {
                "record_type" | "type" => a.record_type.cmp(&b.record_type).then_with(|| a.subtype.cmp(&b.subtype)),
                "label" => a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()),
                "status" => a.status.cmp(&b.status),
                "confidence" => a.confidence.total_cmp(&b.confidence),
                _ => a.id.cmp(&b.id),
            };
            if desc { ord.reverse() } else { ord }
        });

        let total = rows.len();
        let items: Vec<Value> = rows
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|r| {
                let mut m = Map::new();
                m.insert("record_id".to_string(), json!(r.id));
                m.insert("record_type".to_string(), json!(r.record_type));
                m.insert("subtype".to_string(), json!(r.subtype));
                m.insert("label".to_string(), json!(r.label));
                m.insert("status".to_string(), json!(r.status));
                m.insert("confidence".to_string(), json!(r.confidence));
                if let Some(rec) = r.record {
                    m.insert("record".to_string(), rec);
                }
                Value::Object(m)
            })
            .collect();

        Ok(json!({
            "graph_id": graph_id,
            "total": total,
            "offset": offset,
            "limit": limit,
            "items": items,
        })
        .to_string())
    }

    pub fn ego_json(
        &self,
        graph_id: &str,
        node_id: &str,
        hops: u8,
        direction: &str,
        include_inactive: bool,
        as_of: &str,
    ) -> Result<String, String> {
        let cp = self
            .workspace
            .partitions
            .get(graph_id)
            .ok_or_else(|| format!("Unknown graph_id: {graph_id}"))?;
        let res = extract_ego(
            &cp.partition,
            node_id,
            EgoOptions {
                hops,
                direction: TraversalDirection::parse(Some(direction)),
                include_inactive,
                as_of: if as_of.is_empty() { None } else { parse_date_yyyymmdd(as_of) },
            },
        );
        Ok(serde_json::to_string(&res).unwrap_or_default())
    }

    pub fn shortest_path_json(
        &self,
        graph_id: &str,
        src: &str,
        dst: &str,
        weighted: bool,
        directed: bool,
        include_inactive: bool,
        as_of: &str,
    ) -> Result<String, String> {
        let cp = self
            .workspace
            .partitions
            .get(graph_id)
            .ok_or_else(|| format!("Unknown graph_id: {graph_id}"))?;
        let res = find_shortest_path(
            &cp.partition,
            src,
            dst,
            PathOptions {
                weighted,
                directed,
                include_inactive,
                as_of: if as_of.is_empty() { None } else { parse_date_yyyymmdd(as_of) },
            },
        );
        Ok(serde_json::to_string(&res).unwrap_or_default())
    }

    pub fn search_json(&self, params_json: &str) -> String {
        let params: Map<String, Value> = serde_json::from_str(params_json).unwrap_or_default();
        let q = params.get("q").and_then(Value::as_str).unwrap_or("");
        let graph = params.get("graph").and_then(Value::as_str).filter(|s| !s.is_empty());
        let record_type = params.get("record_type").and_then(Value::as_str).filter(|s| !s.is_empty());
        let node_type = params.get("node_type").and_then(Value::as_str).filter(|s| !s.is_empty());
        let status = params.get("status").and_then(Value::as_str).filter(|s| !s.is_empty());
        let polarity = params.get("polarity").and_then(Value::as_str).filter(|s| !s.is_empty());
        let evidence_tier = params.get("evidence_tier").and_then(Value::as_str).filter(|s| !s.is_empty());
        let min_confidence = params.get("min_confidence").and_then(Value::as_f64);
        let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(30) as usize;
        let hits = self.workspace.search(&SearchQuery {
            q,
            graph,
            record_type,
            node_type,
            status,
            polarity,
            evidence_tier,
            min_confidence,
            limit,
        });
        json!({
            "q": q,
            "count": hits.len(),
            "hits": hits,
        })
        .to_string()
    }

    pub fn diagnostics_json(&self, graph_id: &str) -> Result<String, String> {
        let gid = (!graph_id.is_empty()).then_some(graph_id);
        let val = self
            .workspace
            .diagnostics_for(gid)
            .ok_or_else(|| format!("Unknown graph_id: {graph_id}"))?;
        Ok(val.to_string())
    }

    pub fn raw_lines_json(&self, graph_id: &str, line_start: usize, line_end: usize) -> Result<String, String> {
        let rel = format!("graphs/{graph_id}.jsonl");
        let bytes = self
            .raw_files
            .get(&rel)
            .ok_or_else(|| format!("File not found: {rel}"))?;
        let text = String::from_utf8_lossy(bytes);
        let all: Vec<&str> = text.lines().collect();
        let total = all.len();
        let s = line_start.max(1);
        let e = line_end.max(s).min(total.max(1));
        let mut lines = Vec::new();
        for (i, line) in all.iter().enumerate() {
            let ln = i + 1;
            if ln >= s && ln <= e {
                lines.push(json!({ "line": ln, "text": line }));
            }
        }
        Ok(json!({
            "graph_id": graph_id,
            "relpath": rel,
            "total_lines": total,
            "line_start": s,
            "line_end": e,
            "lines": lines,
        })
        .to_string())
    }

    pub fn archive_list_json(&self) -> String {
        json!({
            "total": self.workspace.archive_entries.len(),
            "items": self.workspace.archive_entries,
        })
        .to_string()
    }

    pub fn archive_file_json(&self, filename: &str, diff_with_live: bool) -> Result<String, String> {
        let rel = format!("archive/{filename}");
        let bytes = self
            .raw_files
            .get(&rel)
            .ok_or_else(|| format!("Archive not found: {filename}"))?;
        let text = String::from_utf8_lossy(bytes);
        let line_count = text.lines().count();
        let preview: String = text.chars().take(12_000).collect();
        let truncated = text.chars().count() > 12_000;
        let diff = if diff_with_live && filename.ends_with(".jsonl") {
            self.workspace.diff_archive_bytes(filename, bytes)
        } else {
            Value::Null
        };
        Ok(json!({
            "filename": filename,
            "size_bytes": bytes.len(),
            "line_count": line_count,
            "preview": preview,
            "truncated": truncated,
            "diff": diff,
        })
        .to_string())
    }
}

#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
mod bindings {
    use super::EngineInner;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    pub struct KnowGraphEngine {
        inner: EngineInner,
    }

    #[wasm_bindgen]
    impl KnowGraphEngine {
        #[wasm_bindgen(constructor)]
        pub fn new(files_json: &str) -> Result<KnowGraphEngine, JsValue> {
            let inner = EngineInner::from_files_json(files_json).map_err(|e| JsValue::from_str(&e))?;
            Ok(Self { inner })
        }

        pub fn health_json(&self) -> String {
            self.inner.health_json()
        }

        pub fn schema_json(&self) -> String {
            self.inner.schema_json()
        }

        pub fn catalog_json(&self) -> String {
            self.inner.catalog_json()
        }

        pub fn overview_bin(&self, max_nodes: u32, rank: &str) -> Vec<u8> {
            self.inner.overview_bin(max_nodes, rank)
        }

        pub fn overview_json(&self) -> String {
            self.inner.overview_json()
        }

        pub fn topology_bin(
            &self,
            graph_id: &str,
            layout: &str,
            max_nodes: u32,
            rank: &str,
            as_of: &str,
        ) -> Result<Vec<u8>, JsValue> {
            self.inner
                .topology_bin(graph_id, layout, max_nodes, rank, as_of)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn topology_json(
            &self,
            graph_id: &str,
            layout: &str,
            max_nodes: u32,
            rank: &str,
            as_of: &str,
        ) -> Result<String, JsValue> {
            self.inner
                .topology_json(graph_id, layout, max_nodes, rank, as_of)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn insights_json(&self, graph_id: &str) -> Result<String, JsValue> {
            self.inner
                .insights_json(graph_id)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn record_json(&self, graph_id: &str, record_id: &str) -> Result<String, JsValue> {
            self.inner
                .record_json(graph_id, record_id)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn records_batch_json(&self, graph_id: &str, ids_json: &str) -> Result<String, JsValue> {
            self.inner
                .records_batch_json(graph_id, ids_json)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn list_records_json(&self, graph_id: &str, params_json: &str) -> Result<String, JsValue> {
            self.inner
                .list_records_json(graph_id, params_json)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn ego_json(
            &self,
            graph_id: &str,
            node_id: &str,
            hops: u8,
            direction: &str,
            include_inactive: bool,
            as_of: &str,
        ) -> Result<String, JsValue> {
            self.inner
                .ego_json(graph_id, node_id, hops, direction, include_inactive, as_of)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn shortest_path_json(
            &self,
            graph_id: &str,
            src: &str,
            dst: &str,
            weighted: bool,
            directed: bool,
            include_inactive: bool,
            as_of: &str,
        ) -> Result<String, JsValue> {
            self.inner
                .shortest_path_json(graph_id, src, dst, weighted, directed, include_inactive, as_of)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn search_json(&self, params_json: &str) -> String {
            self.inner.search_json(params_json)
        }

        pub fn diagnostics_json(&self, graph_id: &str) -> Result<String, JsValue> {
            self.inner
                .diagnostics_json(graph_id)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn raw_lines_json(
            &self,
            graph_id: &str,
            line_start: usize,
            line_end: usize,
        ) -> Result<String, JsValue> {
            self.inner
                .raw_lines_json(graph_id, line_start, line_end)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn archive_list_json(&self) -> String {
            self.inner.archive_list_json()
        }

        pub fn archive_file_json(
            &self,
            filename: &str,
            diff_with_live: bool,
        ) -> Result<String, JsValue> {
            self.inner
                .archive_file_json(filename, diff_with_live)
                .map_err(|e| JsValue::from_str(&e))
        }
    }
}
