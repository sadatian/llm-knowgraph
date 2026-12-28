//! Browser WASM entrypoints backed by the pure-Rust `knowgraph-core` compiler.
//!
//! Pure-Rust JSON entrypoints (`*_json`) are available on both native x86_64
//! (for unit/parity testing) and `wasm32-unknown-unknown`. The `#[wasm_bindgen]`
//! bindings are compiled on `wasm32-unknown-unknown`.

use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::compiler::audit::{audit_graph_state, audit_repository};
use crate::compiler::fingerprint::{compute_fingerprint, scan_inventory, RepoInventory};
use crate::compiler::fold::{build_canonical_state, fold_graph_with_deltas, GraphState, MaterializedRecord};
use crate::compiler::loader::{
    parse_delta_jsonl, parse_graph_jsonl, parse_json_bytes, ParseErrorItem, ParsedDeltaFile,
    ParsedGraphFile,
};
use crate::compiler::projection::{
    build_meta_graph, build_overview_supergraph, build_slim_projection_bundle,
    build_slim_projection_pinned, build_slim_projections, compile_schema_artifact,
};
use crate::delta_studio::{validate_and_preview_delta_at, DeltaPreviewTimestamps};
use crate::models::{archive_filename_re, DeltaDraftRequest, FileStat};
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

#[derive(Debug, Deserialize)]
struct GraphInputWrapper {
    slug: Option<String>,
    relpath: Option<String>,
    #[serde(default)]
    graph_jsonl: String,
    schema: Option<Map<String, Value>>,
    pinned_coords: Option<HashMap<String, [f64; 2]>>,
    timestamps: Option<TimestampsInput>,
}

#[derive(Debug, Deserialize)]
struct TimestampsInput {
    iso_now: Option<String>,
    file_ts: Option<String>,
    today_date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DeltaInputItem {
    filename: Option<String>,
    relpath: Option<String>,
    #[serde(default)]
    content: String,
}

#[derive(Debug, Deserialize)]
struct ArchiveInputWrapper {
    filename: Option<String>,
    #[serde(default)]
    content: String,
    diff_with_live: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct CurrentGraphWrapper {
    slug: Option<String>,
    relpath: Option<String>,
    graph_jsonl: Option<String>,
    deltas: Option<Vec<DeltaInputItem>>,
    schema: Option<Map<String, Value>>,
    live_nodes: Option<Vec<String>>,
    live_edges: Option<Vec<String>>,
}

fn normalize_relpath(raw: &str) -> Option<String> {
    let replaced = raw.trim().replace('\\', "/");
    let parts: Vec<&str> = replaced
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if parts.is_empty() || parts.iter().any(|seg| *seg == "..") {
        return None;
    }
    Some(parts.join("/"))
}

fn infer_mime_type(relpath: &str) -> &'static str {
    let lower = relpath.to_ascii_lowercase();
    if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".jsonl") || lower.ends_with(".ndjson") {
        "application/x-ndjson"
    } else {
        "application/octet-stream"
    }
}

fn parse_workspace_files(files_json: &str) -> Result<(Vec<FileStat>, HashMap<String, String>), String> {
    let trimmed = files_json.trim();
    if trimmed.is_empty() {
        return Ok((Vec::new(), HashMap::new()));
    }
    let items: Vec<InputFile> = if trimmed.starts_with('{') {
        let wrapper: InputFilesWrapper = serde_json::from_str(trimmed)
            .map_err(|e| format!("Invalid workspace files wrapper JSON: {e}"))?;
        wrapper.files
    } else {
        serde_json::from_str(trimmed).map_err(|e| format!("Invalid workspace files JSON: {e}"))?
    };

    let mut stats_by_path: BTreeMap<String, FileStat> = BTreeMap::new();
    let mut dup_counts: HashMap<String, usize> = HashMap::new();
    let mut contents: HashMap<String, String> = HashMap::with_capacity(items.len());

    for item in items {
        let Some(relpath) = normalize_relpath(&item.relpath) else {
            continue;
        };
        let count = dup_counts.entry(relpath.clone()).or_insert(0);
        *count += 1;

        let mime_type = item
            .mime_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| infer_mime_type(&relpath).to_string());
        let size_bytes = item.size_bytes.unwrap_or(item.content.len() as u64);
        let mtime_ns = item.mtime_ns.unwrap_or(0);

        stats_by_path.insert(
            relpath.clone(),
            FileStat {
                relpath: relpath.clone(),
                size_bytes,
                mtime_ns,
                checksum: None,
                mime_type,
                file_id: None,
                duplicate_count: *count,
            },
        );
        contents.insert(relpath, item.content);
    }

    let stats: Vec<FileStat> = stats_by_path.into_values().collect();
    Ok((stats, contents))
}

fn build_index_by_slug(index_data: Option<&Map<String, Value>>) -> HashMap<String, Map<String, Value>> {
    let mut out = HashMap::new();
    if let Some(Value::Array(graphs)) = index_data.and_then(|m| m.get("graphs")) {
        for entry in graphs {
            if let Some(obj) = entry.as_object() {
                if let Some(gid) = obj.get("graph_id").and_then(|v| v.as_str()) {
                    out.insert(gid.to_string(), obj.clone());
                }
            }
        }
    }
    out
}

fn build_audit_report(
    mode: &str,
    repo_summary: &Value,
    repo_findings: &[Value],
    slug_summaries: &[Value],
    slug_findings: &[Value],
) -> Value {
    let mut graphs = Vec::with_capacity(1 + slug_summaries.len());
    graphs.push(repo_summary.clone());
    graphs.extend(slug_summaries.iter().cloned());

    let mut findings = Vec::with_capacity(repo_findings.len() + slug_findings.len());
    findings.extend(repo_findings.iter().cloned());
    findings.extend(slug_findings.iter().cloned());

    let fail_count: u64 = graphs
        .iter()
        .map(|s| s["fail_count"].as_u64().unwrap_or(0))
        .sum();
    let warn_count: u64 = graphs
        .iter()
        .map(|s| s["warn_count"].as_u64().unwrap_or(0))
        .sum();
    let info_count: u64 = graphs
        .iter()
        .map(|s| s["info_count"].as_u64().unwrap_or(0))
        .sum();
    let overall_status = if fail_count > 0 {
        "fail"
    } else if warn_count > 0 {
        "warn"
    } else {
        "pass"
    };

    json!({
        "mode": mode,
        "overall_status": overall_status,
        "fail_count": fail_count,
        "warn_count": warn_count,
        "info_count": info_count,
        "graphs": graphs,
        "findings": findings,
    })
}

fn parse_slug_inputs(
    slug: &str,
    inv: &RepoInventory,
    contents: &HashMap<String, String>,
) -> (
    Option<ParsedGraphFile>,
    Vec<ParsedDeltaFile>,
    Vec<ParseErrorItem>,
    usize,
    String,
    Vec<Value>,
) {
    let mut parse_errors = Vec::new();
    let mut graph_size = 0usize;
    let mut raw_graph_jsonl = String::new();
    let parsed_graph = if let Some(gf) = inv.graph_files.get(slug) {
        let content = contents.get(&gf.relpath).map(String::as_str).unwrap_or("");
        raw_graph_jsonl = content.to_string();
        graph_size = content.len();
        let pg = parse_graph_jsonl(slug, &gf.relpath, content.as_bytes());
        parse_errors.extend(pg.parse_errors.iter().cloned());
        Some(pg)
    } else {
        None
    };

    let mut parsed_deltas = Vec::new();
    let mut raw_deltas = Vec::new();
    if let Some(dfiles) = inv.delta_files.get(slug) {
        for df in dfiles {
            let content = contents.get(&df.relpath).map(String::as_str).unwrap_or("");
            let filename = df
                .relpath
                .rsplit('/')
                .next()
                .unwrap_or(&df.relpath)
                .to_string();
            let pd = parse_delta_jsonl(slug, &df.relpath, content.as_bytes());
            parse_errors.extend(pd.parse_errors.iter().cloned());
            parsed_deltas.push(pd);
            raw_deltas.push(json!({
                "filename": filename,
                "relpath": df.relpath,
                "content": content,
            }));
        }
    }

    (
        parsed_graph,
        parsed_deltas,
        parse_errors,
        graph_size,
        raw_graph_jsonl,
        raw_deltas,
    )
}

fn build_record_entry(
    slug: &str,
    mode: &str,
    rec: &MaterializedRecord,
    label: &str,
    node_type: Option<&str>,
    edge_rel: Option<&str>,
    status_override: Option<&str>,
    incident_edges: Option<&[Value]>,
) -> Value {
    let d = &rec.data;
    let status = status_override
        .map(|s| s.to_string())
        .or_else(|| d.get("status").and_then(|v| v.as_str()).map(|s| s.to_string()));
    let polarity = d.get("polarity").and_then(|v| v.as_str()).map(|s| s.to_string());
    let evidence_tier = d
        .get("evidence_tier")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let confidence = d.get("confidence").and_then(|v| v.as_f64());

    let mut obj = Map::new();
    obj.insert("graph_id".to_string(), json!(slug));
    obj.insert("mode".to_string(), json!(mode));
    obj.insert("record_id".to_string(), json!(rec.record_id));
    obj.insert("record_type".to_string(), json!(rec.record_type));
    obj.insert("node_type".to_string(), json!(node_type));
    obj.insert("edge_rel".to_string(), json!(edge_rel));
    obj.insert("label".to_string(), json!(label));
    obj.insert("status".to_string(), json!(status));
    obj.insert("polarity".to_string(), json!(polarity));
    obj.insert("evidence_tier".to_string(), json!(evidence_tier));
    obj.insert("confidence".to_string(), json!(confidence));
    obj.insert("delta_state".to_string(), json!(rec.delta_state));
    obj.insert("origin_file".to_string(), json!(rec.origin_file));
    obj.insert("origin_line".to_string(), json!(rec.origin_line));
    obj.insert("record".to_string(), Value::Object(rec.data.clone()));
    obj.insert("lineage".to_string(), Value::Array(rec.lineage.clone()));
    if let Some(inc) = incident_edges {
        obj.insert("incident_edges".to_string(), Value::Array(inc.to_vec()));
    }
    Value::Object(obj)
}

fn build_records_map(state: &GraphState) -> Value {
    let mut incident: HashMap<String, Vec<(&'static str, String, String, Value)>> = HashMap::new();
    for (eid, erec) in &state.edges {
        let d = &erec.data;
        let src = d.get("src").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let dst = d.get("dst").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let rel = d.get("rel").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let status = d
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("active")
            .to_string();
        let polarity = d
            .get("polarity")
            .and_then(|v| v.as_str())
            .unwrap_or("asserted")
            .to_string();
        let confidence = d.get("confidence").and_then(|v| v.as_f64());

        incident.entry(src.clone()).or_default().push((
            "out",
            rel.clone(),
            dst.clone(),
            json!({
                "id": eid,
                "src": src,
                "dst": dst,
                "rel": rel,
                "direction": "out",
                "other_id": dst,
                "status": status,
                "polarity": polarity,
                "confidence": confidence,
                "delta_state": erec.delta_state,
            }),
        ));
        if dst != src {
            incident.entry(dst.clone()).or_default().push((
                "in",
                rel.clone(),
                src.clone(),
                json!({
                    "id": eid,
                    "src": src,
                    "dst": dst,
                    "rel": rel,
                    "direction": "in",
                    "other_id": src,
                    "status": status,
                    "polarity": polarity,
                    "confidence": confidence,
                    "delta_state": erec.delta_state,
                }),
            ));
        }
    }

    let mut incident_sorted: HashMap<String, Vec<Value>> = HashMap::with_capacity(incident.len());
    for (nid, mut list) in incident {
        list.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
        incident_sorted.insert(nid, list.into_iter().map(|(_, _, _, v)| v).collect());
    }

    let mut records = Map::new();
    let meta_title = state
        .meta
        .data
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(&state.slug);
    records.insert(
        "_meta".to_string(),
        build_record_entry(
            &state.slug,
            &state.mode,
            &state.meta,
            meta_title,
            None,
            None,
            Some("active"),
            None,
        ),
    );

    for (nid, nrec) in &state.nodes {
        let label = nrec.data.get("label").and_then(|v| v.as_str()).unwrap_or(nid);
        let ntype = nrec.data.get("type").and_then(|v| v.as_str());
        let inc_slice = incident_sorted
            .get(nid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        records.insert(
            nid.clone(),
            build_record_entry(
                &state.slug,
                &state.mode,
                nrec,
                label,
                ntype,
                None,
                None,
                Some(inc_slice),
            ),
        );
    }

    for (eid, erec) in &state.edges {
        let src = erec.data.get("src").and_then(|v| v.as_str()).unwrap_or("");
        let dst = erec.data.get("dst").and_then(|v| v.as_str()).unwrap_or("");
        let rel = erec.data.get("rel").and_then(|v| v.as_str()).unwrap_or("");
        let label = format!("{src} {rel} {dst}");
        records.insert(
            eid.clone(),
            build_record_entry(
                &state.slug,
                &state.mode,
                erec,
                &label,
                None,
                Some(rel),
                None,
                None,
            ),
        );
    }

    for (cid, crec) in &state.conflicts {
        let kind = crec.data.get("kind").and_then(|v| v.as_str());
        records.insert(
            cid.clone(),
            build_record_entry(
                &state.slug,
                &state.mode,
                crec,
                cid,
                kind,
                None,
                None,
                None,
            ),
        );
    }

    Value::Object(records)
}

fn projections_map_to_json(mut map: HashMap<&'static str, Value>) -> Value {
    json!({
        "force": map.remove("force").unwrap_or_else(|| json!({})),
        "hierarchical": map.remove("hierarchical").unwrap_or_else(|| json!({})),
        "concentric": map.remove("concentric").unwrap_or_else(|| json!({})),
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

fn build_archive_payload(
    inv: &RepoInventory,
    contents: &HashMap<String, String>,
    folded_ids_by_slug: &HashMap<String, (HashSet<String>, HashSet<String>)>,
) -> Value {
    let mut items: Vec<Value> = inv
        .archive_files
        .iter()
        .map(classify_archive_file)
        .collect();

    for entry in &mut items {
        if entry["artifact_kind"].as_str() != Some("graph") {
            continue;
        }
        let stem = entry["stem"].as_str().unwrap_or("").to_string();
        let fname = entry["filename"].as_str().unwrap_or("").to_string();
        let Some(arch_content) = contents.get(&format!("archive/{fname}")) else {
            continue;
        };
        let (arch_nodes, arch_edges) = extract_ids_from_jsonl(arch_content.as_bytes());
        let cur_pair = if let Some(pair) = folded_ids_by_slug.get(&stem) {
            Some(pair.clone())
        } else if let Some(gf) = inv.graph_files.get(&stem) {
            contents
                .get(&gf.relpath)
                .map(|c| extract_ids_from_jsonl(c.as_bytes()))
        } else {
            None
        };
        if let Some((cur_nodes, cur_edges)) = cur_pair {
            let mut added_nodes: Vec<String> = cur_nodes.difference(&arch_nodes).cloned().collect();
            let mut removed_nodes: Vec<String> = arch_nodes.difference(&cur_nodes).cloned().collect();
            let mut added_edges: Vec<String> = cur_edges.difference(&arch_edges).cloned().collect();
            let mut removed_edges: Vec<String> = arch_edges.difference(&cur_edges).cloned().collect();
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

    items.sort_by(|a, b| {
        let sa = a["stem"].as_str().unwrap_or("");
        let sb = b["stem"].as_str().unwrap_or("");
        let ta = a["archived_at"].as_str().unwrap_or("");
        let tb = b["archived_at"].as_str().unwrap_or("");
        sa.cmp(sb).then_with(|| tb.cmp(ta))
    });

    let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for item in &items {
        let stem = item["stem"].as_str().unwrap_or("").to_string();
        grouped.entry(stem).or_default().push(item.clone());
    }
    let grouped_map: Map<String, Value> = grouped
        .into_iter()
        .map(|(k, v)| (k, Value::Array(v)))
        .collect();

    json!({
        "total": items.len(),
        "items": items,
        "grouped": Value::Object(grouped_map),
    })
}

fn parse_graph_input(
    graph_json: &str,
    default_slug: &str,
) -> (
    String,
    String,
    String,
    Option<Map<String, Value>>,
    Option<HashMap<String, [f64; 2]>>,
    Option<TimestampsInput>,
) {
    let trimmed = graph_json.trim();
    if trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let Some(obj) = val.as_object() {
                let is_raw_jsonl_record = obj.contains_key("record_type");
                if !is_raw_jsonl_record
                    && (obj.contains_key("graph_jsonl")
                        || obj.contains_key("schema")
                        || obj.contains_key("pinned_coords")
                        || obj.contains_key("timestamps")
                        || obj.contains_key("slug"))
                {
                    if let Ok(w) = serde_json::from_value::<GraphInputWrapper>(val) {
                        let slug = w
                            .slug
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| default_slug.to_string());
                        let relpath = w
                            .relpath
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| format!("graphs/{slug}.jsonl"));
                        return (
                            slug,
                            relpath,
                            w.graph_jsonl,
                            w.schema,
                            w.pinned_coords,
                            w.timestamps,
                        );
                    }
                }
            }
        }
    }
    (
        default_slug.to_string(),
        format!("graphs/{default_slug}.jsonl"),
        graph_json.to_string(),
        None,
        None,
        None,
    )
}

fn parse_deltas_input(slug: &str, deltas_json: &str) -> Result<Vec<ParsedDeltaFile>, String> {
    let trimmed = deltas_json.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('[') {
        let items: Vec<DeltaInputItem> = serde_json::from_str(trimmed)
            .map_err(|e| format!("Invalid deltas JSON array: {e}"))?;
        let mut out = Vec::with_capacity(items.len());
        for (idx, item) in items.into_iter().enumerate() {
            let relpath = item
                .relpath
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    item.filename
                        .filter(|s| !s.trim().is_empty())
                        .map(|f| {
                            if f.starts_with("deltas/") {
                                f
                            } else {
                                format!("deltas/{f}")
                            }
                        })
                })
                .unwrap_or_else(|| format!("deltas/{slug}__{idx}.jsonl"));
            out.push(parse_delta_jsonl(slug, &relpath, item.content.as_bytes()));
        }
        return Ok(out);
    }
    if trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let Some(obj) = val.as_object() {
                if !obj.contains_key("record_type") {
                    if let Some(arr) = obj.get("deltas") {
                        return parse_deltas_input(slug, &arr.to_string());
                    }
                    if obj.contains_key("content") {
                        let item: DeltaInputItem = serde_json::from_value(val)
                            .map_err(|e| format!("Invalid delta object JSON: {e}"))?;
                        let relpath = item
                            .relpath
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| item.filename.map(|f| format!("deltas/{f}")))
                            .unwrap_or_else(|| format!("deltas/{slug}__0.jsonl"));
                        return Ok(vec![parse_delta_jsonl(slug, &relpath, item.content.as_bytes())]);
                    }
                }
            }
        }
    }
    Ok(vec![parse_delta_jsonl(
        slug,
        &format!("deltas/{slug}__0.jsonl"),
        deltas_json.as_bytes(),
    )])
}

/// Compile an entire in-memory `knowledge-graphs/` workspace snapshot into the exact
/// artifact structures served by `knowgraph-rs`.
pub fn compile_workspace_json(files_json: &str) -> Result<String, String> {
    let (stats, contents) = parse_workspace_files(files_json)?;
    let inv = scan_inventory(stats);
    let fp = compute_fingerprint(&inv);

    let schema_data: Option<Map<String, Value>> = inv.schema_file.as_ref().and_then(|sf| {
        contents
            .get(&sf.relpath)
            .and_then(|c| parse_json_bytes(c.as_bytes(), &sf.relpath).0)
    });
    let index_data: Option<Map<String, Value>> = inv.index_file.as_ref().and_then(|idx_f| {
        contents
            .get(&idx_f.relpath)
            .and_then(|c| parse_json_bytes(c.as_bytes(), &idx_f.relpath).0)
    });
    let index_by_slug = build_index_by_slug(index_data.as_ref());

    let mut all_slugs: BTreeSet<String> = inv.graph_files.keys().cloned().collect();
    all_slugs.extend(inv.delta_files.keys().cloned());

    let (repo_summary, repo_findings) = audit_repository(&inv, schema_data.as_ref());

    let mut can_audit_summaries = Vec::with_capacity(all_slugs.len());
    let mut can_audit_findings = Vec::new();
    let mut fold_audit_summaries = Vec::with_capacity(all_slugs.len());
    let mut fold_audit_findings = Vec::new();

    let mut folded_projs_map = BTreeMap::new();
    let mut canonical_counts_map = HashMap::new();
    let mut audit_summaries_map = HashMap::new();
    let mut meta_summaries_map = HashMap::new();
    let mut folded_ids_by_slug: HashMap<String, (HashSet<String>, HashSet<String>)> = HashMap::new();
    let mut slugs_out = Map::new();

    for slug in &all_slugs {
        let (parsed_graph, parsed_deltas, parse_errors, graph_size, raw_graph_jsonl, raw_deltas) =
            parse_slug_inputs(slug, &inv, &contents);
        let canonical_state = build_canonical_state(parsed_graph.as_ref(), slug);
        let idx_entry = index_by_slug.get(slug);

        let canonical_counts = json!({
            "nodes": canonical_state.nodes.len(),
            "edges": canonical_state.edges.len(),
            "conflicts": canonical_state.conflicts.len(),
        });

        let (
            can_projs_json,
            fold_projs_json,
            force_proj_val,
            can_records,
            fold_records,
            can_sum,
            can_find,
            fold_sum,
            fold_find,
            deltas_json,
            meta_summary_txt,
            folded_node_ids,
            folded_edge_ids,
        ) = if parsed_deltas.is_empty() {
            let can_projs = build_slim_projections(&canonical_state, schema_data.as_ref());
            let force_val = can_projs.get("force").cloned().unwrap_or_else(|| json!({}));
            let projs_json = projections_map_to_json(can_projs);
            let mut folded_projs_clone = projs_json.clone();
            if let Some(obj) = folded_projs_clone.as_object_mut() {
                for layout_val in obj.values_mut() {
                    if let Some(lo) = layout_val.as_object_mut() {
                        lo.insert("mode".to_string(), json!("folded"));
                    }
                }
            }
            let (can_sum, can_find) = audit_graph_state(
                &canonical_state,
                schema_data.as_ref(),
                graph_size,
                0,
                &parse_errors,
                idx_entry,
            );
            let mut fold_sum = can_sum.clone();
            if let Some(so) = fold_sum.as_object_mut() {
                so.insert("mode".to_string(), json!("folded"));
            }
            let fold_find = can_find.clone();
            let can_records = build_records_map(&canonical_state);
            let mut fold_records = can_records.clone();
            if let Some(ro) = fold_records.as_object_mut() {
                for rec_val in ro.values_mut() {
                    if let Some(entry) = rec_val.as_object_mut() {
                        entry.insert("mode".to_string(), json!("folded"));
                    }
                }
            }
            let summary_txt = canonical_state
                .meta
                .data
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let nids: HashSet<String> = canonical_state.nodes.keys().cloned().collect();
            let eids: HashSet<String> = canonical_state.edges.keys().cloned().collect();
            (
                projs_json,
                folded_projs_clone,
                force_val,
                can_records,
                fold_records,
                can_sum,
                can_find,
                fold_sum,
                fold_find,
                Vec::new(),
                summary_txt,
                nids,
                eids,
            )
        } else {
            let folded_state = fold_graph_with_deltas(
                &canonical_state,
                &parsed_deltas,
                schema_data.as_ref(),
                None,
            );
            let can_projs = build_slim_projections(&canonical_state, schema_data.as_ref());
            let fold_projs = build_slim_projections(&folded_state, schema_data.as_ref());
            let force_val = fold_projs.get("force").cloned().unwrap_or_else(|| json!({}));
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
            let can_records = build_records_map(&canonical_state);
            let fold_records = build_records_map(&folded_state);
            let deltas_json: Vec<Value> =
                folded_state.processed_deltas.iter().map(|d| d.to_json()).collect();
            let summary_txt = folded_state
                .meta
                .data
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let nids: HashSet<String> = folded_state.nodes.keys().cloned().collect();
            let eids: HashSet<String> = folded_state.edges.keys().cloned().collect();
            (
                projections_map_to_json(can_projs),
                projections_map_to_json(fold_projs),
                force_val,
                can_records,
                fold_records,
                can_sum,
                can_find,
                fold_sum,
                fold_find,
                deltas_json,
                summary_txt,
                nids,
                eids,
            )
        };

        folded_projs_map.insert(slug.clone(), force_proj_val);
        canonical_counts_map.insert(slug.clone(), canonical_counts);
        audit_summaries_map.insert(slug.clone(), fold_sum.clone());
        meta_summaries_map.insert(slug.clone(), meta_summary_txt);
        folded_ids_by_slug.insert(slug.clone(), (folded_node_ids, folded_edge_ids));

        can_audit_summaries.push(can_sum);
        can_audit_findings.extend(can_find);
        fold_audit_summaries.push(fold_sum);
        fold_audit_findings.extend(fold_find);

        slugs_out.insert(
            slug.clone(),
            json!({
                "skeletons": {
                    "canonical": can_projs_json,
                    "folded": fold_projs_json,
                },
                "records": {
                    "canonical": can_records,
                    "folded": fold_records,
                },
                "deltas": deltas_json,
                "raw_graph_jsonl": raw_graph_jsonl,
                "raw_deltas": raw_deltas,
            }),
        );
    }

    let meta_graph = build_meta_graph(
        &folded_projs_map,
        &canonical_counts_map,
        &audit_summaries_map,
        index_data.as_ref(),
        inv.archive_files.len(),
        &meta_summaries_map,
    );
    let overview = build_overview_supergraph(&folded_projs_map);
    let schema_compiled = compile_schema_artifact(schema_data.as_ref());
    let archive = build_archive_payload(&inv, &contents, &folded_ids_by_slug);

    let canonical_audit = build_audit_report(
        "canonical",
        &repo_summary,
        &repo_findings,
        &can_audit_summaries,
        &can_audit_findings,
    );
    let folded_audit = build_audit_report(
        "folded",
        &repo_summary,
        &repo_findings,
        &fold_audit_summaries,
        &fold_audit_findings,
    );

    let output = json!({
        "version": CORE_VERSION,
        "schema_version": schema_compiled["schema_version"],
        "global_hash": fp.global_hash,
        "schema": schema_compiled,
        "meta": meta_graph,
        "overview": overview,
        "archive": archive,
        "audit": {
            "canonical": canonical_audit,
            "folded": folded_audit,
        },
        "slugs": Value::Object(slugs_out),
    });

    serde_json::to_string(&output).map_err(|e| format!("Failed serializing workspace JSON: {e}"))
}

/// Run full Section 7 hygiene audit (repository + canonical & folded graph states).
pub fn audit_workspace_json(files_json: &str) -> Result<String, String> {
    let (stats, contents) = parse_workspace_files(files_json)?;
    let inv = scan_inventory(stats);

    let schema_data: Option<Map<String, Value>> = inv.schema_file.as_ref().and_then(|sf| {
        contents
            .get(&sf.relpath)
            .and_then(|c| parse_json_bytes(c.as_bytes(), &sf.relpath).0)
    });
    let index_data: Option<Map<String, Value>> = inv.index_file.as_ref().and_then(|idx_f| {
        contents
            .get(&idx_f.relpath)
            .and_then(|c| parse_json_bytes(c.as_bytes(), &idx_f.relpath).0)
    });
    let index_by_slug = build_index_by_slug(index_data.as_ref());

    let (repo_summary, repo_findings) = audit_repository(&inv, schema_data.as_ref());

    let mut all_slugs: BTreeSet<String> = inv.graph_files.keys().cloned().collect();
    all_slugs.extend(inv.delta_files.keys().cloned());

    let mut can_summaries = Vec::with_capacity(all_slugs.len());
    let mut can_findings = Vec::new();
    let mut fold_summaries = Vec::with_capacity(all_slugs.len());
    let mut fold_findings = Vec::new();

    for slug in &all_slugs {
        let (parsed_graph, parsed_deltas, parse_errors, graph_size, _, _) =
            parse_slug_inputs(slug, &inv, &contents);
        let canonical_state = build_canonical_state(parsed_graph.as_ref(), slug);
        let idx_entry = index_by_slug.get(slug);
        let (can_sum, can_find) = audit_graph_state(
            &canonical_state,
            schema_data.as_ref(),
            graph_size,
            parsed_deltas.len(),
            &parse_errors,
            idx_entry,
        );
        can_summaries.push(can_sum.clone());
        can_findings.extend(can_find.clone());

        if parsed_deltas.is_empty() {
            let mut fold_sum = can_sum;
            if let Some(so) = fold_sum.as_object_mut() {
                so.insert("mode".to_string(), json!("folded"));
            }
            fold_summaries.push(fold_sum);
            fold_findings.extend(can_find);
        } else {
            let folded_state = fold_graph_with_deltas(
                &canonical_state,
                &parsed_deltas,
                schema_data.as_ref(),
                None,
            );
            let (fold_sum, fold_find) = audit_graph_state(
                &folded_state,
                schema_data.as_ref(),
                graph_size,
                parsed_deltas.len(),
                &parse_errors,
                idx_entry,
            );
            fold_summaries.push(fold_sum);
            fold_findings.extend(fold_find);
        }
    }

    let canonical_audit = build_audit_report(
        "canonical",
        &repo_summary,
        &repo_findings,
        &can_summaries,
        &can_findings,
    );
    let folded_audit = build_audit_report(
        "folded",
        &repo_summary,
        &repo_findings,
        &fold_summaries,
        &fold_findings,
    );

    let output = json!({
        "mode": folded_audit["mode"],
        "overall_status": folded_audit["overall_status"],
        "fail_count": folded_audit["fail_count"],
        "warn_count": folded_audit["warn_count"],
        "info_count": folded_audit["info_count"],
        "graphs": folded_audit["graphs"],
        "findings": folded_audit["findings"],
        "canonical": canonical_audit,
        "folded": folded_audit,
    });

    serde_json::to_string(&output).map_err(|e| format!("Failed serializing audit JSON: {e}"))
}

/// Replay a graph deterministically up to `up_to` delta files using pinned force coordinates.
pub fn replay_graph_json(graph_json: &str, deltas_json: &str, up_to: usize) -> Result<String, String> {
    let (slug, relpath, graph_jsonl, schema, pinned_opt, _) = parse_graph_input(graph_json, "graph");
    let parsed_graph = if graph_jsonl.trim().is_empty() {
        None
    } else {
        Some(parse_graph_jsonl(&slug, &relpath, graph_jsonl.as_bytes()))
    };
    let parsed_deltas = parse_deltas_input(&slug, deltas_json)?;
    let canonical_state = build_canonical_state(parsed_graph.as_ref(), &slug);

    let pinned_coords = match pinned_opt {
        Some(coords) => coords,
        None => {
            let full_folded = fold_graph_with_deltas(
                &canonical_state,
                &parsed_deltas,
                schema.as_ref(),
                None,
            );
            let bundle = build_slim_projection_bundle(
                &full_folded,
                schema.as_ref(),
                Some(&["force"]),
            );
            bundle.coords.get("force").cloned().unwrap_or_default()
        }
    };

    let total_deltas = parsed_deltas.len();
    let clamped = up_to.min(total_deltas);
    let replayed = fold_graph_with_deltas(
        &canonical_state,
        &parsed_deltas,
        schema.as_ref(),
        Some(clamped),
    );
    let mut proj = build_slim_projection_pinned(&replayed, schema.as_ref(), &pinned_coords);
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("up_to_delta".to_string(), json!(clamped));
        obj.insert("total_deltas".to_string(), json!(total_deltas));
    }

    serde_json::to_string(&proj).map_err(|e| format!("Failed serializing replay JSON: {e}"))
}

/// Validate and dry-run preview a Delta Draft Studio submission against a graph & its deltas.
pub fn validate_delta_json(
    graph_json: &str,
    deltas_json: &str,
    draft_json: &str,
) -> Result<String, String> {
    let draft: DeltaDraftRequest = serde_json::from_str(draft_json)
        .map_err(|e| format!("Invalid DeltaDraftRequest JSON: {e}"))?;
    let default_slug = if draft.target_graph.trim().is_empty() {
        "graph"
    } else {
        draft.target_graph.trim()
    };
    let (slug, relpath, graph_jsonl, schema, _, ts_opt) =
        parse_graph_input(graph_json, default_slug);
    let parsed_deltas = parse_deltas_input(&slug, deltas_json)?;
    let canonical_state = if graph_jsonl.trim().is_empty() {
        None
    } else {
        let pg = parse_graph_jsonl(&slug, &relpath, graph_jsonl.as_bytes());
        Some(build_canonical_state(Some(&pg), &slug))
    };

    let fallback_ts = DeltaPreviewTimestamps::now_utc();
    let timestamps = match ts_opt {
        Some(t) => DeltaPreviewTimestamps {
            iso_now: t
                .iso_now
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(fallback_ts.iso_now),
            file_ts: t
                .file_ts
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(fallback_ts.file_ts),
            today_date: t
                .today_date
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(fallback_ts.today_date),
        },
        None => fallback_ts,
    };

    let result = validate_and_preview_delta_at(
        &draft,
        schema.as_ref(),
        canonical_state.as_ref(),
        &parsed_deltas,
        &timestamps,
    );

    serde_json::to_string(&result).map_err(|e| format!("Failed serializing delta validation JSON: {e}"))
}

/// Compute archive preview and structural node/edge ID diff against a live graph.
pub fn diff_archive_json(current_json: &str, archive_json: &str) -> Result<String, String> {
    let arch_trimmed = archive_json.trim();
    let (filename, arch_content, diff_with_live) = if arch_trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(arch_trimmed) {
            if let Some(obj) = val.as_object() {
                if !obj.contains_key("record_type") && obj.contains_key("content") {
                    let w: ArchiveInputWrapper = serde_json::from_value(val)
                        .map_err(|e| format!("Invalid archive wrapper JSON: {e}"))?;
                    (
                        w.filename
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| "archived.jsonl".to_string()),
                        w.content,
                        w.diff_with_live.unwrap_or(true),
                    )
                } else {
                    ("archived.jsonl".to_string(), archive_json.to_string(), true)
                }
            } else {
                ("archived.jsonl".to_string(), archive_json.to_string(), true)
            }
        } else {
            ("archived.jsonl".to_string(), archive_json.to_string(), true)
        }
    } else {
        ("archived.jsonl".to_string(), archive_json.to_string(), true)
    };

    let line_count = arch_content.lines().count();
    let preview: String = arch_content.chars().take(12_000).collect();
    let truncated = arch_content.chars().count() > 12_000;

    let mut diff_val = Value::Null;
    let cur_trimmed = current_json.trim();
    if diff_with_live && filename.ends_with(".jsonl") && !cur_trimmed.is_empty() && cur_trimmed != "null" {
        let stem = filename
            .split_once("__archived_")
            .map(|(s, _)| s)
            .unwrap_or_else(|| filename.strip_suffix(".jsonl").unwrap_or(&filename));

        if !stem.contains("__") {
            let mut live_slug = stem.to_string();
            let live_ids: Option<(HashSet<String>, HashSet<String>)> = if cur_trimmed.starts_with('{') {
                if let Ok(val) = serde_json::from_str::<Value>(cur_trimmed) {
                    if let Some(obj) = val.as_object() {
                        if !obj.contains_key("record_type")
                            && (obj.contains_key("graph_jsonl")
                                || obj.contains_key("live_nodes")
                                || obj.contains_key("live_edges")
                                || obj.contains_key("slug"))
                        {
                            let w: CurrentGraphWrapper = serde_json::from_value(val)
                                .map_err(|e| format!("Invalid current graph wrapper JSON: {e}"))?;
                            if let Some(s) = w.slug.filter(|s| !s.trim().is_empty()) {
                                live_slug = s;
                            }
                            if w.live_nodes.is_some() || w.live_edges.is_some() {
                                let nset: HashSet<String> =
                                    w.live_nodes.unwrap_or_default().into_iter().collect();
                                let eset: HashSet<String> =
                                    w.live_edges.unwrap_or_default().into_iter().collect();
                                Some((nset, eset))
                            } else if let Some(gjsonl) = w.graph_jsonl {
                                let rel = w
                                    .relpath
                                    .unwrap_or_else(|| format!("graphs/{live_slug}.jsonl"));
                                let pg = parse_graph_jsonl(&live_slug, &rel, gjsonl.as_bytes());
                                let can = build_canonical_state(Some(&pg), &live_slug);
                                let deltas_raw = w
                                    .deltas
                                    .map(|items| {
                                        items
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, it)| {
                                                let r = it
                                                    .relpath
                                                    .or_else(|| {
                                                        it.filename.map(|f| format!("deltas/{f}"))
                                                    })
                                                    .unwrap_or_else(|| {
                                                        format!("deltas/{live_slug}__{i}.jsonl")
                                                    });
                                                parse_delta_jsonl(
                                                    &live_slug,
                                                    &r,
                                                    it.content.as_bytes(),
                                                )
                                            })
                                            .collect::<Vec<_>>()
                                    })
                                    .unwrap_or_default();
                                let state = if deltas_raw.is_empty() {
                                    can
                                } else {
                                    fold_graph_with_deltas(&can, &deltas_raw, w.schema.as_ref(), None)
                                };
                                Some((
                                    state.nodes.keys().cloned().collect(),
                                    state.edges.keys().cloned().collect(),
                                ))
                            } else {
                                None
                            }
                        } else {
                            Some(extract_ids_from_jsonl(current_json.as_bytes()))
                        }
                    } else {
                        None
                    }
                } else {
                    Some(extract_ids_from_jsonl(current_json.as_bytes()))
                }
            } else {
                Some(extract_ids_from_jsonl(current_json.as_bytes()))
            };

            if let Some((live_nodes, live_edges)) = live_ids {
                let relpath = format!("archive/{filename}");
                let archived_graph = parse_graph_jsonl(stem, &relpath, arch_content.as_bytes());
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

                let mut added_nodes: Vec<String> = live_nodes.difference(&arch_nodes).cloned().collect();
                let mut removed_nodes: Vec<String> = arch_nodes.difference(&live_nodes).cloned().collect();
                let mut added_edges: Vec<String> = live_edges.difference(&arch_edges).cloned().collect();
                let mut removed_edges: Vec<String> = arch_edges.difference(&live_edges).cloned().collect();
                added_nodes.sort();
                removed_nodes.sort();
                added_edges.sort();
                removed_edges.sort();

                diff_val = json!({
                    "live_slug": live_slug,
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

    let output = json!({
        "filename": filename,
        "size_bytes": arch_content.len(),
        "line_count": line_count,
        "preview": preview,
        "truncated": truncated,
        "diff": diff_val,
    });

    serde_json::to_string(&output).map_err(|e| format!("Failed serializing archive diff JSON: {e}"))
}

#[cfg(target_arch = "wasm32")]
mod bindings {
    use super::*;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    pub fn wasm_compile_workspace(files_json: &str) -> Result<String, JsValue> {
        compile_workspace_json(files_json).map_err(|e| JsValue::from_str(&e))
    }

    #[wasm_bindgen]
    pub fn wasm_audit_workspace(files_json: &str) -> Result<String, JsValue> {
        audit_workspace_json(files_json).map_err(|e| JsValue::from_str(&e))
    }

    #[wasm_bindgen]
    pub fn wasm_replay_graph(
        graph_json: &str,
        deltas_json: &str,
        up_to: usize,
    ) -> Result<String, JsValue> {
        replay_graph_json(graph_json, deltas_json, up_to).map_err(|e| JsValue::from_str(&e))
    }

    #[wasm_bindgen]
    pub fn wasm_validate_delta(
        graph_json: &str,
        deltas_json: &str,
        draft_json: &str,
    ) -> Result<String, JsValue> {
        validate_delta_json(graph_json, deltas_json, draft_json)
            .map_err(|e| JsValue::from_str(&e))
    }

    #[wasm_bindgen]
    pub fn wasm_diff_archive(current_json: &str, archive_json: &str) -> Result<String, JsValue> {
        diff_archive_json(current_json, archive_json).map_err(|e| JsValue::from_str(&e))
    }
}

#[cfg(target_arch = "wasm32")]
pub use bindings::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn fixture_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sample_kg")
    }

    fn collect_files(root: &Path, dir: &Path, out: &mut Vec<Value>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                collect_files(root, &path, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let content = std::fs::read_to_string(&path).unwrap();
                let size_bytes = content.len() as u64;
                out.push(json!({
                    "relpath": rel,
                    "content": content,
                    "size_bytes": size_bytes,
                }));
            }
        }
    }

    fn load_sample_kg_json() -> String {
        let root = fixture_root();
        let mut files = Vec::new();
        collect_files(&root, &root, &mut files);
        serde_json::to_string(&files).unwrap()
    }

    fn read_fixture_file(rel: &str) -> String {
        std::fs::read_to_string(fixture_root().join(rel)).unwrap()
    }

    #[test]
    fn test_compile_workspace_sample_kg() {
        let raw = load_sample_kg_json();
        let out_str = compile_workspace_json(&raw).expect("compile succeeds");
        let out: Value = serde_json::from_str(&out_str).unwrap();

        assert_eq!(out["version"], CORE_VERSION);
        assert!(out["schema"]["visual"]["node_styles"].is_object());
        assert_eq!(out["meta"]["kpis"]["graph_count"], 2);
        assert!(out["overview"]["nodes"].as_array().unwrap().len() >= 2);
        assert_eq!(out["archive"]["total"], 1);
        assert!(out["archive"]["grouped"]["alpha_pipeline"].is_array());

        let alpha = &out["slugs"]["alpha_pipeline"];
        for mode in ["canonical", "folded"] {
            for layout in ["force", "hierarchical", "concentric"] {
                let skel = &alpha["skeletons"][mode][layout];
                assert_eq!(skel["mode"], mode);
                assert_eq!(skel["layout"], layout);
                assert!(!skel["nodes"].as_array().unwrap().is_empty());
            }
        }
        assert_eq!(alpha["deltas"].as_array().unwrap().len(), 2);
        assert!(alpha["raw_graph_jsonl"].as_str().unwrap().contains("_meta"));
        assert_eq!(alpha["raw_deltas"].as_array().unwrap().len(), 2);

        // Verify record schema matches knowgraph-rs CompiledStore::get_record
        let folded_records = alpha["records"]["folded"].as_object().unwrap();
        let first_node = folded_records
            .values()
            .find(|r| r["record_type"] == "node")
            .expect("at least one node");
        for key in [
            "node_type",
            "edge_rel",
            "label",
            "status",
            "polarity",
            "evidence_tier",
            "confidence",
            "delta_state",
            "origin_file",
            "origin_line",
            "record",
            "lineage",
            "incident_edges",
        ] {
            assert!(first_node.get(key).is_some(), "missing record field: {key}");
        }

        // Verify audit shape matches /api/v1/audit
        for mode in ["canonical", "folded"] {
            let aud = &out["audit"][mode];
            assert_eq!(aud["mode"], mode);
            assert!(aud["overall_status"].is_string());
            assert!(aud["fail_count"].is_u64());
            assert!(aud["warn_count"].is_u64());
            assert!(aud["info_count"].is_u64());
            assert!(aud["graphs"].as_array().unwrap().len() >= 3); // __repo__ + 2 graphs
            assert!(aud["findings"].is_array());
        }
    }

    #[test]
    fn test_audit_workspace_sample_kg() {
        let raw = load_sample_kg_json();
        let out_str = audit_workspace_json(&raw).expect("audit succeeds");
        let out: Value = serde_json::from_str(&out_str).unwrap();

        assert_eq!(out["mode"], "folded");
        assert!(out["overall_status"].is_string());
        assert_eq!(out["canonical"]["mode"], "canonical");
        assert_eq!(out["folded"]["mode"], "folded");
        assert!(out["graphs"].as_array().unwrap().iter().any(|g| g["graph_id"] == "__repo__"));
        assert!(out["graphs"].as_array().unwrap().iter().any(|g| g["graph_id"] == "alpha_pipeline"));
        assert!(out["graphs"].as_array().unwrap().iter().any(|g| g["graph_id"] == "beta_chemistry"));
    }

    #[test]
    fn test_replay_graph_sample_kg() {
        let schema: Value = serde_json::from_str(&read_fixture_file("schema.json")).unwrap();
        let graph_jsonl = read_fixture_file("graphs/alpha_pipeline.jsonl");
        let d1 = read_fixture_file("deltas/alpha_pipeline__20261227T010000Z__gemini.jsonl");
        let d2 = read_fixture_file("deltas/alpha_pipeline__20261227T020000Z__user.jsonl");

        let graph_req = serde_json::to_string(&json!({
            "slug": "alpha_pipeline",
            "graph_jsonl": graph_jsonl,
            "schema": schema,
        }))
        .unwrap();
        let deltas_req = serde_json::to_string(&json!([
            { "relpath": "deltas/alpha_pipeline__20261227T010000Z__gemini.jsonl", "content": d1 },
            { "relpath": "deltas/alpha_pipeline__20261227T020000Z__user.jsonl", "content": d2 },
        ]))
        .unwrap();

        let snap0: Value =
            serde_json::from_str(&replay_graph_json(&graph_req, &deltas_req, 0).unwrap()).unwrap();
        let snap1: Value =
            serde_json::from_str(&replay_graph_json(&graph_req, &deltas_req, 1).unwrap()).unwrap();
        let snap2: Value =
            serde_json::from_str(&replay_graph_json(&graph_req, &deltas_req, 99).unwrap()).unwrap();

        assert_eq!(snap0["up_to_delta"], 0);
        assert_eq!(snap0["total_deltas"], 2);
        assert_eq!(snap1["up_to_delta"], 1);
        assert_eq!(snap2["up_to_delta"], 2);
        assert_eq!(snap0["layout"], "force");
        assert!(snap0["meta"]["node_count"].as_u64().unwrap() <= snap2["meta"]["node_count"].as_u64().unwrap());
    }

    #[test]
    fn test_validate_delta_sample_kg() {
        let schema: Value = serde_json::from_str(&read_fixture_file("schema.json")).unwrap();
        let graph_jsonl = read_fixture_file("graphs/alpha_pipeline.jsonl");
        let d1 = read_fixture_file("deltas/alpha_pipeline__20261227T010000Z__gemini.jsonl");
        let d2 = read_fixture_file("deltas/alpha_pipeline__20261227T020000Z__user.jsonl");

        let graph_req = serde_json::to_string(&json!({
            "slug": "alpha_pipeline",
            "graph_jsonl": graph_jsonl,
            "schema": schema,
            "timestamps": {
                "iso_now": "2026-12-28T12:00:00Z",
                "file_ts": "20261228T120000Z",
                "today_date": "2026-12-28",
            }
        }))
        .unwrap();
        let deltas_req = serde_json::to_string(&json!([
            { "relpath": "deltas/alpha_pipeline__20261227T010000Z__gemini.jsonl", "content": d1 },
            { "relpath": "deltas/alpha_pipeline__20261227T020000Z__user.jsonl", "content": d2 },
        ]))
        .unwrap();
        let draft_req = serde_json::to_string(&json!({
            "target_graph": "alpha_pipeline",
            "actor": "user",
            "summary": "Add WASM parity test concept node",
            "ops": [
                {
                    "op": "add_node",
                    "target_id": "concept:wasm_parity",
                    "reason": "Verify browser WASM delta studio",
                    "data": {
                        "type": "concept",
                        "label": "WASM Parity",
                        "summary": "Client-side validation mirrors knowgraph-rs exactly."
                    }
                }
            ]
        }))
        .unwrap();

        let res: Value = serde_json::from_str(
            &validate_delta_json(&graph_req, &deltas_req, &draft_req).unwrap(),
        )
        .unwrap();

        assert_eq!(res["valid"], true, "unexpected errors: {}", res["errors"]);
        assert_eq!(
            res["suggested_filename"],
            "alpha_pipeline__20261228T120000Z__user.jsonl"
        );
        assert!(res["compiled_jsonl"].as_str().unwrap().contains("concept:wasm_parity"));
        assert_eq!(
            res["dry_run"]["after"]["nodes"].as_u64().unwrap(),
            res["dry_run"]["before"]["nodes"].as_u64().unwrap() + 1
        );
        assert!(res["preview"]["added_ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "concept:wasm_parity"));
    }

    #[test]
    fn test_diff_archive_sample_kg() {
        let compiled: Value =
            serde_json::from_str(&compile_workspace_json(&load_sample_kg_json()).unwrap()).unwrap();
        let folded_nodes: Vec<String> = compiled["slugs"]["alpha_pipeline"]["records"]["folded"]
            .as_object()
            .unwrap()
            .values()
            .filter(|r| r["record_type"] == "node")
            .map(|r| r["record_id"].as_str().unwrap().to_string())
            .collect();
        let folded_edges: Vec<String> = compiled["slugs"]["alpha_pipeline"]["records"]["folded"]
            .as_object()
            .unwrap()
            .values()
            .filter(|r| r["record_type"] == "edge")
            .map(|r| r["record_id"].as_str().unwrap().to_string())
            .collect();

        let cur_req = serde_json::to_string(&json!({
            "slug": "alpha_pipeline",
            "live_nodes": folded_nodes,
            "live_edges": folded_edges,
        }))
        .unwrap();
        let arch_content =
            read_fixture_file("archive/alpha_pipeline__archived_20261226T120000Z.jsonl");
        let arch_req = serde_json::to_string(&json!({
            "filename": "alpha_pipeline__archived_20261226T120000Z.jsonl",
            "content": arch_content,
            "diff_with_live": true,
        }))
        .unwrap();

        let res: Value =
            serde_json::from_str(&diff_archive_json(&cur_req, &arch_req).unwrap()).unwrap();
        assert_eq!(
            res["filename"],
            "alpha_pipeline__archived_20261226T120000Z.jsonl"
        );
        assert_eq!(res["diff"]["live_slug"], "alpha_pipeline");
        assert_eq!(res["diff"]["live_node_count"], folded_nodes.len());
        assert!(res["diff"]["archived_node_count"].as_u64().unwrap() > 0);
        assert!(res["preview"].as_str().unwrap().contains("_meta"));
    }

    #[test]
    fn test_compile_workspace_handles_update_edge_and_symmetric_canonicalization() {
        let graph = [
            json!({
                "record_type": "_meta",
                "schema_version": "1.2.0",
                "graph_id": "sym_test",
                "title": "Sym Test",
                "domain": "test",
                "summary": "Symmetric edge & update_edge test"
            }),
            json!({
                "record_type": "node",
                "id": "concept:alpha",
                "type": "concept",
                "label": "Alpha",
                "summary": "Alpha node",
                "source": "doc:1",
                "confidence": 0.9,
                "evidence_tier": "primary_empirical",
                "valid_from": "2026-12-01",
                "recorded_at": "2026-12-01T00:00:00Z",
                "status": "active"
            }),
            json!({
                "record_type": "node",
                "id": "concept:zeta",
                "type": "concept",
                "label": "Zeta",
                "summary": "Zeta node",
                "source": "doc:1",
                "confidence": 0.9,
                "evidence_tier": "primary_empirical",
                "valid_from": "2026-12-01",
                "recorded_at": "2026-12-01T00:00:00Z",
                "status": "active"
            }),
        ]
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n");

        let delta = [
            json!({
                "record_type": "_delta_meta",
                "schema_version": "1.2.0",
                "target_graph": "sym_test",
                "created_at": "2026-12-02T00:00:00Z",
                "actor": "user",
                "source_chat": "chat:test",
                "summary": "Add reversed symmetric edge then update_edge"
            }),
            json!({
                "record_type": "delta",
                "op": "add_edge",
                "target_id": "edge:concept:zeta__contradicts__concept:alpha__2026-12-02",
                "reason": "Reversed symmetric test",
                "source": "doc:2",
                "ts": "2026-12-02T00:00:00Z",
                "data": {
                    "src": "concept:zeta",
                    "rel": "contradicts",
                    "dst": "concept:alpha",
                    "polarity": "asserted",
                    "source": "doc:2",
                    "confidence": 0.7,
                    "evidence_tier": "inference",
                    "valid_from": "2026-12-02",
                    "recorded_at": "2026-12-02T00:00:00Z",
                    "status": "active"
                }
            }),
            json!({
                "record_type": "delta",
                "op": "update_edge",
                "target_id": "edge:concept:alpha__contradicts__concept:zeta__2026-12-02",
                "reason": "Raise confidence via update_edge",
                "source": "doc:3",
                "ts": "2026-12-02T01:00:00Z",
                "data": {
                    "confidence": 0.95
                }
            }),
        ]
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n");

        let files = serde_json::to_string(&json!([
            { "relpath": "graphs/sym_test.jsonl", "content": graph },
            { "relpath": "deltas/sym_test__20261202T000000Z__user.jsonl", "content": delta }
        ]))
        .unwrap();

        let out: Value = serde_json::from_str(&compile_workspace_json(&files).unwrap()).unwrap();
        let canonical_eid = "edge:concept:alpha__contradicts__concept:zeta__2026-12-02";
        let edge_rec = &out["slugs"]["sym_test"]["records"]["folded"][canonical_eid];
        assert_eq!(edge_rec["record"]["src"], "concept:alpha");
        assert_eq!(edge_rec["record"]["dst"], "concept:zeta");
        assert_eq!(edge_rec["record"]["confidence"], 0.95);
        assert_eq!(edge_rec["lineage"].as_array().unwrap().len(), 2);
    }
}
