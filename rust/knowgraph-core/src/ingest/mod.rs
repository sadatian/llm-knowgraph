//! Single-pass JSONL parser materializing directly into a compact SoA `GraphPartition`.

pub mod legacy_delta;

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};

use crate::arena::{PropertySlab, StringInterner, SymId};
use crate::graph::{
    ConflictTable, CrossGraphLink, DualCsr, EdgeFlags, EdgeTable, GraphMeta, GraphPartition,
    NodeTable, ParseErrorItem, INVALID_NODE_IDX,
};
use crate::ingest::legacy_delta::{fold_legacy_deltas, LegacyRecord};
use crate::schema::{
    is_valid_xref, parse_date_yyyymmdd, symmetric_rels_from_schema, ConflictKind, ConflictStatus,
    EvidenceTier, Polarity, RecordStatus, SCHEMA_VERSION,
};

pub fn parse_json_bytes(raw: &[u8]) -> Result<Map<String, Value>, String> {
    let val: Value = serde_json::from_slice(raw).map_err(|e| format!("JSON parse error: {e}"))?;
    match val {
        Value::Object(m) => Ok(m),
        _ => Err("Expected top-level JSON object".to_string()),
    }
}

/// Ingest a partition JSONL file plus optional read-only legacy delta logs into a single `GraphPartition`.
pub fn ingest_partition(
    graph_id: &str,
    relpath: &str,
    graph_bytes: &[u8],
    legacy_delta_files: &[(String, &[u8])],
    schema: Option<&Map<String, Value>>,
) -> GraphPartition {
    let sym_rels = symmetric_rels_from_schema(schema);
    let mut parse_errors = Vec::new();
    let mut duplicate_ids = Vec::new();
    let mut other_records = Vec::new();
    let mut meta = GraphMeta::empty(graph_id, relpath);
    let mut seen_meta = false;

    let mut nodes_map: BTreeMap<String, LegacyRecord> = BTreeMap::new();
    let mut edges_map: BTreeMap<String, LegacyRecord> = BTreeMap::new();
    let mut conflicts_map: BTreeMap<String, LegacyRecord> = BTreeMap::new();

    let text = String::from_utf8_lossy(graph_bytes);
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                parse_errors.push(ParseErrorItem {
                    file: relpath.to_string(),
                    line_no,
                    error: e.to_string(),
                    raw_preview: trimmed.chars().take(120).collect(),
                });
                continue;
            }
        };
        let Value::Object(obj) = val else {
            parse_errors.push(ParseErrorItem {
                file: relpath.to_string(),
                line_no,
                error: "Line is not a JSON object".to_string(),
                raw_preview: trimmed.chars().take(120).collect(),
            });
            continue;
        };

        let rt = obj
            .get("record_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        match rt {
            "_meta" => {
                if seen_meta {
                    other_records.push(("_meta".to_string(), line_no, relpath.to_string()));
                } else {
                    seen_meta = true;
                    meta = extract_meta(graph_id, relpath, line_no, obj);
                }
            }
            "node" => {
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() {
                    other_records.push(("node_missing_id".to_string(), line_no, relpath.to_string()));
                    continue;
                }
                if nodes_map.contains_key(&id) {
                    duplicate_ids.push(("node".to_string(), id.clone(), line_no, relpath.to_string()));
                }
                nodes_map.insert(
                    id,
                    LegacyRecord {
                        data: obj,
                        origin_file: relpath.to_string(),
                        origin_line: line_no,
                    },
                );
            }
            "edge" => {
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() {
                    other_records.push(("edge_missing_id".to_string(), line_no, relpath.to_string()));
                    continue;
                }
                if edges_map.contains_key(&id) {
                    duplicate_ids.push(("edge".to_string(), id.clone(), line_no, relpath.to_string()));
                }
                edges_map.insert(
                    id,
                    LegacyRecord {
                        data: obj,
                        origin_file: relpath.to_string(),
                        origin_line: line_no,
                    },
                );
            }
            "conflict" => {
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() {
                    other_records.push(("conflict_missing_id".to_string(), line_no, relpath.to_string()));
                    continue;
                }
                if conflicts_map.contains_key(&id) {
                    duplicate_ids.push(("conflict".to_string(), id.clone(), line_no, relpath.to_string()));
                }
                conflicts_map.insert(
                    id,
                    LegacyRecord {
                        data: obj,
                        origin_file: relpath.to_string(),
                        origin_line: line_no,
                    },
                );
            }
            other => {
                other_records.push((other.to_string(), line_no, relpath.to_string()));
            }
        }
    }

    let delta_filenames: Vec<String> = legacy_delta_files
        .iter()
        .map(|(p, _)| p.clone())
        .collect();
    if !legacy_delta_files.is_empty() {
        let merged = fold_legacy_deltas(
            graph_id,
            &mut nodes_map,
            &mut edges_map,
            &mut conflicts_map,
            legacy_delta_files,
            schema,
        );
        meta.legacy_deltas_merged = merged;
    }

    materialize_partition(
        graph_id,
        meta,
        nodes_map,
        edges_map,
        conflicts_map,
        &sym_rels,
        parse_errors,
        duplicate_ids,
        other_records,
        graph_bytes.len(),
        delta_filenames,
    )
}

fn extract_meta(graph_id: &str, relpath: &str, line_no: usize, m: Map<String, Value>) -> GraphMeta {
    let get_str = |k: &str| {
        m.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let get_str_vec = |k: &str| -> Vec<String> {
        m.get(k)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let title = {
        let t = get_str("title");
        if t.is_empty() {
            graph_id.to_string()
        } else {
            t
        }
    };
    GraphMeta {
        graph_id: graph_id.to_string(),
        title,
        domain: get_str("domain"),
        summary: get_str("summary"),
        tags: get_str_vec("tags"),
        open_questions: get_str_vec("open_questions"),
        created_at: get_str("created_at"),
        updated_at: {
            let u = get_str("updated_at");
            if u.is_empty() {
                get_str("created_at")
            } else {
                u
            }
        },
        schema_version: {
            let v = get_str("schema_version");
            if v.is_empty() {
                SCHEMA_VERSION.to_string()
            } else {
                v
            }
        },
        origin_file: relpath.to_string(),
        origin_line: line_no,
        declared_node_count: m.get("node_count").and_then(Value::as_u64),
        declared_edge_count: m.get("edge_count").and_then(Value::as_u64),
        declared_conflict_count: m.get("conflict_count").and_then(Value::as_u64),
        legacy_deltas_merged: 0,
        raw_meta: m,
    }
}

#[allow(clippy::too_many_arguments)]
fn materialize_partition(
    graph_id: &str,
    meta: GraphMeta,
    nodes_map: BTreeMap<String, LegacyRecord>,
    edges_map: BTreeMap<String, LegacyRecord>,
    conflicts_map: BTreeMap<String, LegacyRecord>,
    sym_rels: &HashSet<String>,
    parse_errors: Vec<ParseErrorItem>,
    duplicate_ids: Vec<(String, String, usize, String)>,
    other_records: Vec<(String, usize, String)>,
    raw_jsonl_bytes: usize,
    legacy_delta_files: Vec<String>,
) -> GraphPartition {
    let n_nodes = nodes_map.len();
    let n_edges = edges_map.len();
    let n_conflicts = conflicts_map.len();

    let mut interner = StringInterner::with_capacity(n_nodes * 3 + n_edges * 2, raw_jsonl_bytes / 2);
    let mut slab = PropertySlab::with_capacity(raw_jsonl_bytes);

    // Pre-scan open conflict refs so node/edge conflict flags can be set in O(1).
    let mut open_conflict_refs: HashSet<String> = HashSet::new();
    let mut open_conflict_count = 0usize;
    for crec in conflicts_map.values() {
        let status = crec
            .data
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("open");
        if status == "open" {
            open_conflict_count += 1;
            if let Some(Value::Array(refs)) = crec.data.get("refs") {
                for r in refs {
                    if let Some(s) = r.as_str() {
                        open_conflict_refs.insert(s.to_string());
                    }
                }
            }
        }
    }

    let mut nodes = NodeTable {
        id: Vec::with_capacity(n_nodes),
        node_type: Vec::with_capacity(n_nodes),
        label: Vec::with_capacity(n_nodes),
        status: Vec::with_capacity(n_nodes),
        evidence_tier: Vec::with_capacity(n_nodes),
        confidence: Vec::with_capacity(n_nodes),
        valid_from: Vec::with_capacity(n_nodes),
        valid_to: Vec::with_capacity(n_nodes),
        has_conflict: Vec::with_capacity(n_nodes),
        xref_count: Vec::with_capacity(n_nodes),
        audit_flag: Vec::with_capacity(n_nodes),
        origin_line: Vec::with_capacity(n_nodes),
        origin_file: Vec::with_capacity(n_nodes),
        payload: Vec::with_capacity(n_nodes),
    };
    let mut node_index: FxHashMap<SymId, u32> =
        FxHashMap::with_capacity_and_hasher(n_nodes, Default::default());
    let mut xrefs = Vec::new();

    for (nid, nrec) in nodes_map {
        let d = &nrec.data;
        let idx = nodes.len() as u32;
        let id_sym = interner.intern(&nid);
        let nt_str = d
            .get("type")
            .and_then(Value::as_str)
            .or_else(|| nid.split_once(':').map(|(p, _)| p))
            .unwrap_or("concept");
        let nt_sym = interner.intern(nt_str);
        let lbl_str = d.get("label").and_then(Value::as_str).unwrap_or(&nid);
        let lbl_sym = interner.intern(lbl_str);
        let status = d
            .get("status")
            .and_then(Value::as_str)
            .and_then(RecordStatus::parse)
            .unwrap_or(RecordStatus::Active);
        let tier = d
            .get("evidence_tier")
            .and_then(Value::as_str)
            .map(EvidenceTier::parse)
            .unwrap_or(EvidenceTier::Unknown);
        let conf = d
            .get("confidence")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0) as f32;
        let vf = d
            .get("valid_from")
            .and_then(Value::as_str)
            .and_then(parse_date_yyyymmdd)
            .unwrap_or(0);
        let vt = d
            .get("valid_to")
            .and_then(Value::as_str)
            .and_then(parse_date_yyyymmdd)
            .unwrap_or(i32::MAX);

        let props = d.get("properties").and_then(Value::as_object);
        let mut xcount = 0u16;
        if let Some(Value::Array(xlist)) = props.and_then(|p| p.get("xrefs")) {
            for xr in xlist {
                if let Some(s) = xr.as_str() {
                    if is_valid_xref(s) {
                        if let Some(rest) = s.strip_prefix("xref:") {
                            if let Some((tg, tn)) = rest.split_once(':') {
                                xrefs.push(CrossGraphLink {
                                    src_node_idx: idx,
                                    src_node: nid.clone(),
                                    target_graph: tg.to_string(),
                                    target_node: tn.to_string(),
                                });
                                xcount = xcount.saturating_add(1);
                            }
                        }
                    }
                }
            }
        }
        let audit_flag = match props.and_then(|p| p.get("audit_status")).and_then(Value::as_str) {
            Some("alive") => 1u8,
            Some("dead") => 2u8,
            Some("uncertain") => 3u8,
            _ => 0u8,
        };
        let of_sym = interner.intern(&nrec.origin_file);
        let pref = slab.push_json_map(d);

        nodes.id.push(id_sym);
        nodes.node_type.push(nt_sym);
        nodes.label.push(lbl_sym);
        nodes.status.push(status);
        nodes.evidence_tier.push(tier);
        nodes.confidence.push(conf);
        nodes.valid_from.push(vf);
        nodes.valid_to.push(vt);
        nodes.has_conflict.push(open_conflict_refs.contains(&nid));
        nodes.xref_count.push(xcount);
        nodes.audit_flag.push(audit_flag);
        nodes.origin_line.push(nrec.origin_line as u32);
        nodes.origin_file.push(of_sym);
        nodes.payload.push(pref);
        node_index.insert(id_sym, idx);
    }

    let mut edges = EdgeTable {
        id: Vec::with_capacity(n_edges),
        src_sym: Vec::with_capacity(n_edges),
        dst_sym: Vec::with_capacity(n_edges),
        src: Vec::with_capacity(n_edges),
        dst: Vec::with_capacity(n_edges),
        rel: Vec::with_capacity(n_edges),
        flags: Vec::with_capacity(n_edges),
        evidence_tier: Vec::with_capacity(n_edges),
        confidence: Vec::with_capacity(n_edges),
        valid_from: Vec::with_capacity(n_edges),
        valid_to: Vec::with_capacity(n_edges),
        superseded_by: Vec::with_capacity(n_edges),
        has_relation_detail: Vec::with_capacity(n_edges),
        origin_line: Vec::with_capacity(n_edges),
        origin_file: Vec::with_capacity(n_edges),
        payload: Vec::with_capacity(n_edges),
    };
    let mut edge_index: FxHashMap<SymId, u32> =
        FxHashMap::with_capacity_and_hasher(n_edges, Default::default());

    for (eid, erec) in edges_map {
        let d = &erec.data;
        let idx = edges.len() as u32;
        let id_sym = interner.intern(&eid);
        let src_str = d.get("src").and_then(Value::as_str).unwrap_or("");
        let dst_str = d.get("dst").and_then(Value::as_str).unwrap_or("");
        let src_sym = interner.intern(src_str);
        let dst_sym = interner.intern(dst_str);
        let src_idx = node_index.get(&src_sym).copied().unwrap_or(INVALID_NODE_IDX);
        let dst_idx = node_index.get(&dst_sym).copied().unwrap_or(INVALID_NODE_IDX);
        let rel_str = d.get("rel").and_then(Value::as_str).unwrap_or("related_to");
        let rel_sym = interner.intern(rel_str);
        let directed = !sym_rels.contains(rel_str);
        let polarity = d
            .get("polarity")
            .and_then(Value::as_str)
            .and_then(Polarity::parse)
            .unwrap_or(Polarity::Asserted);
        let status = d
            .get("status")
            .and_then(Value::as_str)
            .and_then(RecordStatus::parse)
            .unwrap_or(RecordStatus::Active);
        let flags = EdgeFlags::new(directed, polarity, status, open_conflict_refs.contains(&eid));
        let tier = d
            .get("evidence_tier")
            .and_then(Value::as_str)
            .map(EvidenceTier::parse)
            .unwrap_or(EvidenceTier::Unknown);
        let conf = d
            .get("confidence")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0) as f32;
        let vf = d
            .get("valid_from")
            .and_then(Value::as_str)
            .and_then(parse_date_yyyymmdd)
            .unwrap_or(0);
        let vt = d
            .get("valid_to")
            .and_then(Value::as_str)
            .and_then(parse_date_yyyymmdd)
            .unwrap_or(i32::MAX);
        let sup_sym = d
            .get("superseded_by")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| interner.intern(s))
            .unwrap_or(SymId(0));
        let has_rel_detail = d
            .get("properties")
            .and_then(|p| p.get("relation_detail"))
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let of_sym = interner.intern(&erec.origin_file);
        let pref = slab.push_json_map(d);

        edges.id.push(id_sym);
        edges.src_sym.push(src_sym);
        edges.dst_sym.push(dst_sym);
        edges.src.push(src_idx);
        edges.dst.push(dst_idx);
        edges.rel.push(rel_sym);
        edges.flags.push(flags);
        edges.evidence_tier.push(tier);
        edges.confidence.push(conf);
        edges.valid_from.push(vf);
        edges.valid_to.push(vt);
        edges.superseded_by.push(sup_sym);
        edges.has_relation_detail.push(has_rel_detail);
        edges.origin_line.push(erec.origin_line as u32);
        edges.origin_file.push(of_sym);
        edges.payload.push(pref);
        edge_index.insert(id_sym, idx);
    }

    let mut conflicts = ConflictTable {
        id: Vec::with_capacity(n_conflicts),
        kind: Vec::with_capacity(n_conflicts),
        status: Vec::with_capacity(n_conflicts),
        refs: Vec::with_capacity(n_conflicts),
        origin_line: Vec::with_capacity(n_conflicts),
        origin_file: Vec::with_capacity(n_conflicts),
        payload: Vec::with_capacity(n_conflicts),
    };
    let mut conflict_index: FxHashMap<SymId, u32> =
        FxHashMap::with_capacity_and_hasher(n_conflicts, Default::default());

    for (cid, crec) in conflicts_map {
        let d = &crec.data;
        let idx = conflicts.len() as u32;
        let id_sym = interner.intern(&cid);
        let kind = d
            .get("kind")
            .and_then(Value::as_str)
            .map(ConflictKind::parse)
            .unwrap_or(ConflictKind::Other);
        let status = d
            .get("status")
            .and_then(Value::as_str)
            .and_then(ConflictStatus::parse)
            .unwrap_or(ConflictStatus::Open);
        let refs = d
            .get("refs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|r| interner.intern(r))
                    .collect()
            })
            .unwrap_or_default();
        let of_sym = interner.intern(&crec.origin_file);
        let pref = slab.push_json_map(d);

        conflicts.id.push(id_sym);
        conflicts.kind.push(kind);
        conflicts.status.push(status);
        conflicts.refs.push(refs);
        conflicts.origin_line.push(crec.origin_line as u32);
        conflicts.origin_file.push(of_sym);
        conflicts.payload.push(pref);
        conflict_index.insert(id_sym, idx);
    }

    let csr = DualCsr::build(nodes.len(), &edges.src, &edges.dst, &edges.flags);
    interner.shrink_to_fit();
    slab.finalize();

    GraphPartition {
        graph_id: graph_id.to_string(),
        interner,
        slab,
        meta,
        nodes,
        edges,
        conflicts,
        csr,
        node_index,
        edge_index,
        conflict_index,
        xrefs,
        parse_errors,
        duplicate_ids,
        other_records,
        raw_jsonl_bytes,
        open_conflict_count,
        legacy_delta_files,
    }
}
