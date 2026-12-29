//! Slim topology projection, meta_graph, overview_supergraph, and schema_compiled builders.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::compiler::fold::{symmetric_rels_from_schema, GraphState};
use crate::compiler::layout::{
    compute_force_layout_pinned, compute_graph_layouts_filtered, compute_meta_graph_layout,
    compute_overview_cluster_offsets, compute_single_layout, Point,
};
use crate::models::{default_symmetric_edge_types, xref_re};

pub const LAYOUT_NAMES: &[&str] = &["force", "hierarchical", "concentric"];

fn node_palette() -> BTreeMap<&'static str, (&'static str, &'static str, &'static str, &'static str)> {
    BTreeMap::from([
        ("method", ("round-rectangle", "#38bdf8", "#0284c7", "M")),
        ("tool", ("hexagon", "#a78bfa", "#7c3aed", "T")),
        ("concept", ("ellipse", "#34d399", "#059669", "C")),
        ("dataset", ("barrel", "#fbbf24", "#d97706", "D")),
        ("compound", ("diamond", "#f472b6", "#db2777", "X")),
        ("claim", ("tag", "#fb923c", "#ea580c", "!")),
        ("source", ("rectangle", "#94a3b8", "#475569", "S")),
        ("event", ("star", "#facc15", "#ca8a04", "E")),
        ("person", ("ellipse", "#60a5fa", "#2563eb", "P")),
        ("org", ("octagon", "#2dd4bf", "#0d9488", "O")),
        ("location", ("triangle", "#c084fc", "#9333ea", "L")),
    ])
}

fn edge_palette() -> BTreeMap<&'static str, (&'static str, &'static str)> {
    BTreeMap::from([
        ("uses", ("#60a5fa", "solid")),
        ("supports", ("#34d399", "solid")),
        ("contradicts", ("#f87171", "dashed")),
        ("failed_because", ("#ef4444", "dashed")),
        ("supersedes", ("#fbbf24", "solid")),
        ("isomorphic_to", ("#c084fc", "dotted")),
        ("related_to", ("#94a3b8", "dotted")),
        ("part_of", ("#38bdf8", "solid")),
        ("produced_by", ("#a78bfa", "solid")),
        ("interacts_with", ("#f472b6", "solid")),
        ("alternative_to", ("#fb923c", "dashed")),
        ("same_as_candidate", ("#facc15", "dotted")),
        ("causes", ("#f97316", "solid")),
        ("applies_to", ("#2dd4bf", "solid")),
    ])
}

pub fn compile_schema_artifact(schema: Option<&Map<String, Value>>) -> Value {
    let raw = schema.cloned().unwrap_or_default();
    let palette_n = node_palette();
    let palette_e = edge_palette();
    let sym_defaults = default_symmetric_edge_types();

    let mut all_node_types: BTreeSet<String> =
        palette_n.keys().map(|s| (*s).to_string()).collect();
    if let Some(Value::Object(nt)) = raw.get("node_types") {
        all_node_types.extend(nt.keys().cloned());
    }

    let fallback_colors = ["#22d3ee", "#818cf8", "#4ade80", "#fb7185", "#fcd34d"];
    let mut node_styles = Map::new();
    for (idx, ntype) in all_node_types.into_iter().enumerate() {
        let style = if let Some(&(shape, color, border, badge)) = palette_n.get(ntype.as_str()) {
            json!({ "shape": shape, "color": color, "border": border, "badge": badge })
        } else {
            let c = fallback_colors[idx % fallback_colors.len()];
            let badge: String = ntype.chars().take(1).collect::<String>().to_uppercase();
            json!({ "shape": "round-rectangle", "color": c, "border": c, "badge": badge })
        };
        node_styles.insert(ntype, style);
    }

    let edge_dir = raw.get("edge_directionality").and_then(|v| v.as_object());
    let mut all_edge_types: BTreeSet<String> =
        palette_e.keys().map(|s| (*s).to_string()).collect();
    if let Some(Value::Object(et)) = raw.get("edge_types") {
        all_edge_types.extend(et.keys().cloned());
    }

    let mut edge_styles = Map::new();
    for rel in all_edge_types {
        let (color, style) = palette_e
            .get(rel.as_str())
            .copied()
            .unwrap_or(("#94a3b8", "solid"));
        let dir_spec = edge_dir.and_then(|ed| ed.get(&rel));
        let dir = dir_spec
            .and_then(|v| v.get("dir"))
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| {
                if sym_defaults.contains(&rel) {
                    "symmetric"
                } else {
                    "directed"
                }
            });
        let pattern = dir_spec
            .and_then(|v| v.get("pattern"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        edge_styles.insert(
            rel,
            json!({
                "color": color,
                "style": style,
                "dir": dir,
                "pattern": pattern,
            }),
        );
    }

    let schema_version = raw
        .get("schema_version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.1.1")
        .to_string();

    json!({
        "schema_version": schema_version,
        "raw": Value::Object(raw),
        "visual": {
            "node_styles": Value::Object(node_styles),
            "edge_styles": Value::Object(edge_styles),
        }
    })
}

fn extract_xrefs(state: &GraphState) -> Vec<(String, String, String)> {
    let re = xref_re();
    let mut out = Vec::new();
    for (nid, nrec) in &state.nodes {
        let Some(Value::Array(xrefs)) = nrec.data.get("properties").and_then(|p| p.get("xrefs")) else {
            continue;
        };
        for xr in xrefs {
            let Some(s) = xr.as_str() else { continue };
            if re.is_match(s) {
                if let Some((_, rest)) = s.split_once(':') {
                    if let Some((tg, tn)) = rest.split_once(':') {
                        out.push((nid.clone(), tg.to_string(), tn.to_string()));
                    }
                }
            }
        }
    }
    out
}

/// Compact projection result holding a single topology skeleton plus per-layout coordinate maps.
#[derive(Debug)]
pub struct ProjectionBundle {
    pub base_skeleton: Value,
    pub node_ids: Vec<String>,
    pub coords: HashMap<&'static str, HashMap<String, [f64; 2]>>,
    pub xrefs: Vec<Value>,
}

fn points_to_compact_coords(pts: &HashMap<String, Point>) -> HashMap<String, [f64; 2]> {
    pts.iter()
        .map(|(k, pt)| (k.clone(), [pt.x.round(), pt.y.round()]))
        .collect()
}

/// Compute compact `{node_id: [x, y]}` coordinate map for a single layout name.
pub fn compute_layout_coords(
    layout_name: &str,
    node_ids: &[String],
    edges: &[(String, String)],
) -> HashMap<String, [f64; 2]> {
    let pts = compute_single_layout(layout_name, node_ids, edges);
    points_to_compact_coords(&pts)
}

/// Hydrate a base topology skeleton JSON with coordinates for the requested layout name.
pub fn hydrate_skeleton_layout(
    base_skeleton: &Value,
    layout_name: &str,
    coords: &HashMap<String, [f64; 2]>,
) -> Value {
    let mut out = base_skeleton.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("layout".to_string(), json!(layout_name));
        if let Some(Value::Array(nodes)) = obj.get_mut("nodes") {
            for node in nodes {
                if let Some(nobj) = node.as_object_mut() {
                    let nid = nobj.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let (x, y) = coords
                        .get(nid)
                        .map(|c| (c[0].round() as i64, c[1].round() as i64))
                        .unwrap_or((0, 0));
                    nobj.insert("x".to_string(), json!(x));
                    nobj.insert("y".to_string(), json!(y));
                }
            }
        }
    }
    out
}

type TopologyParts = (Vec<String>, Vec<(String, String)>, Value, Vec<Value>);

fn build_topology_parts(
    state: &GraphState,
    schema: Option<&Map<String, Value>>,
) -> TopologyParts {
    let symmetric_rels = symmetric_rels_from_schema(schema);

    let mut open_conflict_refs: HashSet<String> = HashSet::new();
    for crec in state.conflicts.values() {
        if crec.data.get("status").and_then(|v| v.as_str()) == Some("open") {
            if let Some(Value::Array(refs)) = crec.data.get("refs") {
                for r in refs {
                    if let Some(s) = r.as_str() {
                        open_conflict_refs.insert(s.to_string());
                    }
                }
            }
        }
    }

    let mut degrees: HashMap<String, usize> =
        state.nodes.keys().map(|nid| (nid.clone(), 0)).collect();
    let mut layout_edges: Vec<(String, String)> = Vec::new();
    for erec in state.edges.values() {
        let src = erec.data.get("src").and_then(|v| v.as_str()).unwrap_or("");
        let dst = erec.data.get("dst").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(d) = degrees.get_mut(src) {
            *d += 1;
        }
        if let Some(d) = degrees.get_mut(dst) {
            *d += 1;
        }
        if state.nodes.contains_key(src) && state.nodes.contains_key(dst) {
            layout_edges.push((src.to_string(), dst.to_string()));
        }
    }

    let node_ids: Vec<String> = state.nodes.keys().cloned().collect();

    let mut base_nodes: Vec<Value> = Vec::with_capacity(state.nodes.len());
    for (nid, nrec) in &state.nodes {
        let d = &nrec.data;
        let props = d.get("properties").and_then(|v| v.as_object());
        let xrefs_len = props
            .and_then(|p| p.get("xrefs"))
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let deg = degrees.get(nid).copied().unwrap_or(0);
        let ntype = d.get("type").and_then(|v| v.as_str()).unwrap_or("concept");

        let mut entry = Map::new();
        entry.insert("id".to_string(), json!(nid));
        entry.insert(
            "label".to_string(),
            d.get("label").cloned().unwrap_or_else(|| json!(nid)),
        );
        if !nid.starts_with(&format!("{ntype}:")) {
            entry.insert("type".to_string(), json!(ntype));
        }
        if deg > 0 {
            entry.insert("degree".to_string(), json!(deg));
        }
        let status = d.get("status").and_then(|v| v.as_str()).unwrap_or("active");
        if status != "active" {
            entry.insert("status".to_string(), json!(status));
        }
        if let Some(audit_status) = props.and_then(|p| p.get("audit_status")) {
            if !audit_status.is_null() && audit_status.as_str() != Some("") {
                entry.insert("audit_status".to_string(), audit_status.clone());
            }
        }
        if open_conflict_refs.contains(nid) {
            entry.insert("conflict_flag".to_string(), json!(true));
        }
        if nrec.delta_state != "base" {
            entry.insert("delta_state".to_string(), json!(nrec.delta_state));
        }
        if xrefs_len > 0 {
            entry.insert("xref_count".to_string(), json!(xrefs_len));
        }
        entry.insert("x".to_string(), json!(0));
        entry.insert("y".to_string(), json!(0));
        base_nodes.push(Value::Object(entry));
    }

    let mut slim_edges: Vec<Value> = Vec::with_capacity(state.edges.len());
    for (eid, erec) in &state.edges {
        let d = &erec.data;
        let rel = d.get("rel").and_then(|v| v.as_str()).unwrap_or("related_to");
        let mut entry = Map::new();
        entry.insert("id".to_string(), json!(eid));
        entry.insert(
            "src".to_string(),
            json!(d.get("src").and_then(|v| v.as_str()).unwrap_or("")),
        );
        entry.insert(
            "dst".to_string(),
            json!(d.get("dst").and_then(|v| v.as_str()).unwrap_or("")),
        );
        entry.insert("rel".to_string(), json!(rel));
        if symmetric_rels.contains(rel) {
            entry.insert("dir".to_string(), json!("symmetric"));
        }
        let polarity = d.get("polarity").and_then(|v| v.as_str()).unwrap_or("asserted");
        if polarity != "asserted" {
            entry.insert("polarity".to_string(), json!(polarity));
        }
        let status = d.get("status").and_then(|v| v.as_str()).unwrap_or("active");
        if status != "active" {
            entry.insert("status".to_string(), json!(status));
        }
        if open_conflict_refs.contains(eid) {
            entry.insert("conflict_flag".to_string(), json!(true));
        }
        if erec.delta_state != "base" {
            entry.insert("delta_state".to_string(), json!(erec.delta_state));
        }
        slim_edges.push(Value::Object(entry));
    }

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
        .unwrap_or("");
    let meta_summary = json!({
        "graph_id": state.slug,
        "title": m.get("title").and_then(|v| v.as_str()).unwrap_or(&state.slug),
        "domain": m.get("domain").and_then(|v| v.as_str()).unwrap_or(""),
        "tags": m.get("tags").filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([])),
        "updated_at": updated_at,
        "node_count": state.nodes.len(),
        "edge_count": state.edges.len(),
        "conflict_count": state.conflicts.len(),
        "open_conflict_count": open_conflicts,
        "delta_count": state.processed_deltas.len(),
    });

    let xref_list: Vec<Value> = extract_xrefs(state)
        .into_iter()
        .map(|(s, tg, tn)| {
            json!({
                "src_node": s,
                "target_graph": tg,
                "target_node": tn,
            })
        })
        .collect();

    let mut payload = Map::new();
    payload.insert("graph_id".to_string(), json!(state.slug));
    payload.insert("mode".to_string(), json!(state.mode));
    payload.insert("layout".to_string(), json!("force"));
    payload.insert("meta".to_string(), meta_summary);
    payload.insert("nodes".to_string(), Value::Array(base_nodes));
    payload.insert("edges".to_string(), Value::Array(slim_edges));
    if !xref_list.is_empty() {
        payload.insert("xrefs".to_string(), Value::Array(xref_list.clone()));
    }

    (node_ids, layout_edges, Value::Object(payload), xref_list)
}

pub fn build_slim_projection_bundle(
    state: &GraphState,
    schema: Option<&Map<String, Value>>,
    layouts: Option<&[&str]>,
) -> ProjectionBundle {
    let (node_ids, layout_edges, mut base_skeleton, xrefs) = build_topology_parts(state, schema);
    let raw_layouts = compute_graph_layouts_filtered(&node_ids, &layout_edges, layouts);

    let mut coords: HashMap<&'static str, HashMap<String, [f64; 2]>> =
        HashMap::with_capacity(raw_layouts.len());
    for (name, pts) in raw_layouts {
        coords.insert(name, points_to_compact_coords(&pts));
    }

    // Apply primary layout coords directly onto base_skeleton (no extra clone for "force").
    if let Some(force_coords) = coords.get("force") {
        if let Some(nodes) = base_skeleton.get_mut("nodes").and_then(|v| v.as_array_mut()) {
            for node in nodes {
                if let Some(nobj) = node.as_object_mut() {
                    let nid = nobj.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let (x, y) = force_coords
                        .get(nid)
                        .map(|c| (c[0].round() as i64, c[1].round() as i64))
                        .unwrap_or((0, 0));
                    nobj.insert("x".to_string(), json!(x));
                    nobj.insert("y".to_string(), json!(y));
                }
            }
        }
    }

    ProjectionBundle {
        base_skeleton,
        node_ids,
        coords,
        xrefs,
    }
}

pub fn build_slim_projections_with_layouts(
    state: &GraphState,
    schema: Option<&Map<String, Value>>,
    layouts: Option<&[&str]>,
) -> HashMap<&'static str, Value> {
    let bundle = build_slim_projection_bundle(state, schema, layouts);
    let target_layouts: &[&str] = layouts.unwrap_or(LAYOUT_NAMES);
    let mut result = HashMap::with_capacity(target_layouts.len());
    for &layout_name in target_layouts {
        let static_name = match layout_name {
            "force" => "force",
            "hierarchical" => "hierarchical",
            "concentric" => "concentric",
            _ => continue,
        };
        if let Some(cmap) = bundle.coords.get(static_name) {
            if static_name == "force" {
                result.insert(static_name, bundle.base_skeleton.clone());
            } else {
                result.insert(
                    static_name,
                    hydrate_skeleton_layout(&bundle.base_skeleton, static_name, cmap),
                );
            }
        }
    }
    result
}

pub fn build_slim_projections(
    state: &GraphState,
    schema: Option<&Map<String, Value>>,
) -> HashMap<&'static str, Value> {
    build_slim_projections_with_layouts(state, schema, None)
}

/// Build a single `"force"` projection for `/replay`, pinning surviving nodes to precomputed
/// coordinates and placing only delta-added nodes relative to their neighbors (task 7.3.4).
pub fn build_slim_projection_pinned(
    state: &GraphState,
    schema: Option<&Map<String, Value>>,
    pinned_coords: &HashMap<String, [f64; 2]>,
) -> Value {
    let (node_ids, layout_edges, mut base_skeleton, _xrefs) = build_topology_parts(state, schema);
    let pts = compute_force_layout_pinned(&node_ids, &layout_edges, pinned_coords);
    let coords = points_to_compact_coords(&pts);
    if let Some(nodes) = base_skeleton.get_mut("nodes").and_then(|v| v.as_array_mut()) {
        for node in nodes {
            if let Some(nobj) = node.as_object_mut() {
                let nid = nobj.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let (x, y) = coords
                    .get(nid)
                    .map(|c| (c[0].round() as i64, c[1].round() as i64))
                    .unwrap_or((0, 0));
                nobj.insert("x".to_string(), json!(x));
                nobj.insert("y".to_string(), json!(y));
            }
        }
    }
    base_skeleton
}

pub fn build_meta_graph(
    folded_projections: &BTreeMap<String, Value>,
    canonical_counts: &HashMap<String, Value>,
    audit_summaries: &HashMap<String, Value>,
    index_data: Option<&Map<String, Value>>,
    archive_count: usize,
    meta_summaries: &HashMap<String, String>,
) -> Value {
    let mut index_by_slug: HashMap<String, &Map<String, Value>> = HashMap::new();
    if let Some(Value::Array(graphs)) = index_data.and_then(|m| m.get("graphs")) {
        for entry in graphs {
            if let Some(obj) = entry.as_object() {
                if let Some(gid) = obj.get("graph_id").and_then(|v| v.as_str()) {
                    index_by_slug.insert(gid.to_string(), obj);
                }
            }
        }
    }

    let slugs: Vec<String> = folded_projections.keys().cloned().collect();
    let mut xref_pair_counts: BTreeMap<(String, String), Vec<Value>> = BTreeMap::new();

    for slug in &slugs {
        if let Some(Value::Array(xrefs)) = folded_projections[slug].get("xrefs") {
            for xr in xrefs {
                if let Some(tg) = xr.get("target_graph").and_then(|v| v.as_str()) {
                    if tg != slug {
                        xref_pair_counts
                            .entry((slug.clone(), tg.to_string()))
                            .or_default()
                            .push(xr.clone());
                    }
                }
            }
        }
    }

    let layout_edges: Vec<(String, String)> = xref_pair_counts
        .keys()
        .filter(|(_, t)| folded_projections.contains_key(t))
        .cloned()
        .collect();
    let hub_coords = compute_meta_graph_layout(&slugs, &layout_edges);

    let mut hubs = Vec::with_capacity(slugs.len());
    let mut drift_items = Vec::new();
    let mut total_nodes = 0u64;
    let mut total_edges = 0u64;
    let mut total_conflicts = 0u64;
    let mut total_open_conflicts = 0u64;
    let mut total_deltas = 0u64;

    for slug in &slugs {
        let proj = &folded_projections[slug];
        let meta = &proj["meta"];
        let n_cnt = meta["node_count"].as_u64().unwrap_or(0);
        let e_cnt = meta["edge_count"].as_u64().unwrap_or(0);
        let c_cnt = meta["conflict_count"].as_u64().unwrap_or(0);
        let oc_cnt = meta["open_conflict_count"].as_u64().unwrap_or(0);
        let d_cnt = meta["delta_count"].as_u64().unwrap_or(0);

        let mut has_drift = false;
        let mut drift_reason = String::new();
        if let Some(ie) = index_by_slug.get(slug) {
            let mut diffs = Vec::new();
            let fmt_opt = |v: Option<u64>| v.map_or_else(|| "?".to_string(), |n| n.to_string());
            let idx_n = ie.get("node_count").and_then(|v| v.as_u64());
            if idx_n != Some(n_cnt) {
                diffs.push(format!("nodes {}→{n_cnt}", fmt_opt(idx_n)));
            }
            let idx_e = ie.get("edge_count").and_then(|v| v.as_u64());
            if idx_e != Some(e_cnt) {
                diffs.push(format!("edges {}→{e_cnt}", fmt_opt(idx_e)));
            }
            let idx_c = ie.get("conflict_count").and_then(|v| v.as_u64());
            if idx_c != Some(c_cnt) {
                diffs.push(format!("conflicts {}→{c_cnt}", fmt_opt(idx_c)));
            }
            if !diffs.is_empty() {
                has_drift = true;
                drift_reason = diffs.join(", ");
            }
        } else {
            has_drift = true;
            drift_reason = "Missing from index.json".to_string();
        }
        if has_drift {
            drift_items.push(json!({ "graph_id": slug, "reason": drift_reason }));
        }

        total_nodes += n_cnt;
        total_edges += e_cnt;
        total_conflicts += c_cnt;
        total_open_conflicts += oc_cnt;
        total_deltas += d_cnt;

        let aud = audit_summaries.get(slug);
        let pos = hub_coords
            .get(slug)
            .map(|p| json!({ "x": p.x, "y": p.y }))
            .unwrap_or_else(|| json!({ "x": 0.0, "y": 0.0 }));
        let summary_txt = meta_summaries
            .get(slug)
            .cloned()
            .unwrap_or_else(|| meta["summary"].as_str().unwrap_or("").to_string());

        hubs.push(json!({
            "id": slug,
            "title": meta["title"],
            "domain": meta["domain"],
            "summary": summary_txt,
            "tags": meta["tags"],
            "updated_at": meta["updated_at"],
            "folded_counts": {
                "nodes": n_cnt,
                "edges": e_cnt,
                "conflicts": c_cnt,
                "open_conflicts": oc_cnt,
                "deltas": d_cnt,
            },
            "canonical_counts": canonical_counts.get(slug).cloned().unwrap_or_else(|| json!({})),
            "audit_status": aud.and_then(|a| a.get("status")).and_then(|v| v.as_str()).unwrap_or("pass"),
            "audit_fail_count": aud.and_then(|a| a.get("fail_count")).and_then(|v| v.as_u64()).unwrap_or(0),
            "audit_warn_count": aud.and_then(|a| a.get("warn_count")).and_then(|v| v.as_u64()).unwrap_or(0),
            "index_drift": has_drift,
            "index_drift_reason": drift_reason,
            "pos": pos,
        }));
    }

    let slug_set: HashSet<&String> = slugs.iter().collect();
    let mut extra_idx: Vec<String> = index_by_slug
        .keys()
        .filter(|k| !slug_set.contains(k))
        .cloned()
        .collect();
    extra_idx.sort();
    for idx_slug in extra_idx {
        drift_items.push(json!({
            "graph_id": idx_slug,
            "reason": "Listed in index.json but missing in graphs/",
        }));
    }

    let mut inter_edges = Vec::new();
    let mut xref_links_total = 0usize;
    for ((src_g, dst_g), items) in xref_pair_counts {
        xref_links_total += items.len();
        inter_edges.push(json!({
            "id": format!("meta_xref:{src_g}->{dst_g}"),
            "src": src_g,
            "dst": dst_g,
            "count": items.len(),
            "resolved": folded_projections.contains_key(&dst_g),
            "samples": items.into_iter().take(5).collect::<Vec<_>>(),
        }));
    }

    json!({
        "kpis": {
            "graph_count": slugs.len(),
            "total_nodes": total_nodes,
            "total_edges": total_edges,
            "total_conflicts": total_conflicts,
            "open_conflicts": total_open_conflicts,
            "uncompacted_deltas": total_deltas,
            "archive_files": archive_count,
            "xref_links": xref_links_total,
        },
        "index_drift": {
            "has_drift": !drift_items.is_empty(),
            "items": drift_items,
        },
        "hubs": hubs,
        "edges": inter_edges,
    })
}

pub fn build_overview_supergraph(folded_projections: &BTreeMap<String, Value>) -> Value {
    let slugs: Vec<String> = folded_projections.keys().cloned().collect();
    let offsets = compute_overview_cluster_offsets(&slugs);

    let mut clusters = Vec::with_capacity(slugs.len());
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut existing_composite: HashSet<String> = HashSet::new();

    for slug in &slugs {
        let proj = &folded_projections[slug];
        let (ox, oy) = offsets.get(slug).copied().unwrap_or((0.0, 0.0));
        let cluster_id = format!("cluster:{slug}");
        clusters.push(json!({
            "id": cluster_id,
            "graph_id": slug,
            "label": proj["meta"]["title"],
            "domain": proj["meta"]["domain"],
            "node_count": proj["meta"]["node_count"],
            "edge_count": proj["meta"]["edge_count"],
        }));

        if let Some(arr) = proj["nodes"].as_array() {
            for n in arr {
                let nid = n["id"].as_str().unwrap_or("");
                let cid = format!("{slug}::{nid}");
                existing_composite.insert(cid.clone());
                let nx = n["x"].as_f64().unwrap_or(0.0);
                let ny = n["y"].as_f64().unwrap_or(0.0);
                let ntype = n
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        nid.split_once(':')
                            .map(|(p, _)| p.to_string())
                            .unwrap_or_else(|| "concept".to_string())
                    });
                nodes.push(json!({
                    "id": cid,
                    "graph_id": slug,
                    "record_id": nid,
                    "parent": cluster_id,
                    "type": ntype,
                    "label": n["label"],
                    "status": n.get("status").and_then(|v| v.as_str()).unwrap_or("active"),
                    "audit_status": n.get("audit_status").cloned().unwrap_or(Value::Null),
                    "conflict_flag": n.get("conflict_flag").and_then(|v| v.as_bool()).unwrap_or(false),
                    "delta_state": n.get("delta_state").and_then(|v| v.as_str()).unwrap_or("base"),
                    "degree": n.get("degree").and_then(|v| v.as_u64()).unwrap_or(0),
                    "x": ((nx + ox) * 10.0).round() / 10.0,
                    "y": ((ny + oy) * 10.0).round() / 10.0,
                }));
            }
        }

        if let Some(arr) = proj["edges"].as_array() {
            for e in arr {
                let eid = e["id"].as_str().unwrap_or("");
                let src = e["src"].as_str().unwrap_or("");
                let dst = e["dst"].as_str().unwrap_or("");
                edges.push(json!({
                    "id": format!("{slug}::{eid}"),
                    "graph_id": slug,
                    "record_id": eid,
                    "src": format!("{slug}::{src}"),
                    "dst": format!("{slug}::{dst}"),
                    "rel": e["rel"],
                    "dir": e.get("dir").and_then(|v| v.as_str()).unwrap_or("directed"),
                    "polarity": e.get("polarity").and_then(|v| v.as_str()).unwrap_or("asserted"),
                    "status": e.get("status").and_then(|v| v.as_str()).unwrap_or("active"),
                    "delta_state": e.get("delta_state").and_then(|v| v.as_str()).unwrap_or("base"),
                    "is_xref": false,
                }));
            }
        }
    }

    let mut xref_idx = 0usize;
    for slug in &slugs {
        if let Some(Value::Array(xrefs)) = folded_projections[slug].get("xrefs") {
            for xr in xrefs {
                let src_node = xr["src_node"].as_str().unwrap_or("");
                let tg = xr["target_graph"].as_str().unwrap_or("");
                let tn = xr["target_node"].as_str().unwrap_or("");
                let src_c = format!("{slug}::{src_node}");
                let dst_c = format!("{tg}::{tn}");
                if existing_composite.contains(&src_c) && existing_composite.contains(&dst_c) {
                    xref_idx += 1;
                    edges.push(json!({
                        "id": format!("xref_bridge:{xref_idx}"),
                        "graph_id": slug,
                        "record_id": format!("xref:{tg}:{tn}"),
                        "src": src_c,
                        "dst": dst_c,
                        "rel": "xref",
                        "dir": "directed",
                        "polarity": "asserted",
                        "status": "active",
                        "delta_state": "base",
                        "is_xref": true,
                    }));
                }
            }
        }
    }

    json!({
        "graph_count": slugs.len(),
        "clusters": clusters,
        "nodes": nodes,
        "edges": edges,
    })
}

/// Project a skeleton or overview JSON to at most `max_nodes` top-ranked hub nodes.
/// Supports `rank = "degree"` (default) and `rank = "pagerank"`.
pub fn project_top_k_skeleton(skeleton: &Value, max_nodes: usize, rank: &str) -> Value {
    let nodes = skeleton
        .get("nodes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let edges = skeleton
        .get("edges")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let total_nodes = nodes.len();
    let total_edges = edges.len();

    if total_nodes <= max_nodes {
        let mut out = skeleton.clone();
        if let Some(obj) = out.as_object_mut() {
            obj.insert("truncated".to_string(), json!(false));
            obj.insert("total_nodes".to_string(), json!(total_nodes));
            obj.insert("total_edges".to_string(), json!(total_edges));
            obj.insert("rank".to_string(), json!(rank));
        }
        return out;
    }

    let mut id_to_idx: HashMap<&str, usize> = HashMap::with_capacity(total_nodes);
    let mut node_ids: Vec<&str> = Vec::with_capacity(total_nodes);
    for (idx, n) in nodes.iter().enumerate() {
        let id = n.get("id").and_then(|v| v.as_str()).unwrap_or("");
        id_to_idx.insert(id, idx);
        node_ids.push(id);
    }

    let mut degree = vec![0usize; total_nodes];
    let mut adj: Vec<Vec<usize>> = if rank == "pagerank" {
        vec![Vec::new(); total_nodes]
    } else {
        Vec::new()
    };

    for e in &edges {
        let src = e.get("src").and_then(|v| v.as_str()).unwrap_or("");
        let dst = e.get("dst").and_then(|v| v.as_str()).unwrap_or("");
        if let (Some(&u), Some(&v)) = (id_to_idx.get(src), id_to_idx.get(dst)) {
            degree[u] += 1;
            degree[v] += 1;
            if rank == "pagerank" {
                adj[u].push(v);
                if u != v {
                    adj[v].push(u);
                }
            }
        }
    }

    let scores: Vec<f64> = if rank == "pagerank" && total_nodes > 0 {
        let d = 0.85_f64;
        let n_f = total_nodes as f64;
        let mut pr = vec![1.0 / n_f; total_nodes];
        let mut next = vec![0.0_f64; total_nodes];
        for _ in 0..20 {
            let base = (1.0 - d) / n_f;
            let mut dangling_sum = 0.0_f64;
            for i in 0..total_nodes {
                next[i] = base;
                if adj[i].is_empty() {
                    dangling_sum += pr[i];
                }
            }
            let dangling_contrib = d * dangling_sum / n_f;
            for i in 0..total_nodes {
                next[i] += dangling_contrib;
                let deg = adj[i].len();
                if deg > 0 {
                    let share = d * pr[i] / (deg as f64);
                    for &nbr in &adj[i] {
                        next[nbr] += share;
                    }
                }
            }
            std::mem::swap(&mut pr, &mut next);
        }
        pr
    } else {
        degree.iter().map(|&c| c as f64).collect()
    };

    let mut order: Vec<usize> = (0..total_nodes).collect();
    order.sort_by(|&a, &b| {
        scores[b]
            .partial_cmp(&scores[a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| node_ids[a].cmp(node_ids[b]))
    });
    order.truncate(max_nodes);

    let kept_set: HashSet<&str> = order.iter().map(|&i| node_ids[i]).collect();
    let kept_nodes: Vec<Value> = order.iter().map(|&i| nodes[i].clone()).collect();
    let kept_edges: Vec<Value> = edges
        .into_iter()
        .filter(|e| {
            let src = e.get("src").and_then(|v| v.as_str()).unwrap_or("");
            let dst = e.get("dst").and_then(|v| v.as_str()).unwrap_or("");
            kept_set.contains(src) && kept_set.contains(dst)
        })
        .collect();

    let mut out = skeleton.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("nodes".to_string(), Value::Array(kept_nodes));
        obj.insert("edges".to_string(), Value::Array(kept_edges));
        obj.insert("truncated".to_string(), json!(true));
        obj.insert("max_nodes".to_string(), json!(max_nodes));
        obj.insert("rank".to_string(), json!(rank));
        obj.insert("total_nodes".to_string(), json!(total_nodes));
        obj.insert("total_edges".to_string(), json!(total_edges));
    }
    out
}

#[cfg(test)]
mod top_k_tests {
    use super::*;

    #[test]
    fn top_k_projection_ranks_by_degree_and_pagerank() {
        let skel = json!({
            "layout": "force",
            "nodes": [
                { "id": "hub" },
                { "id": "a" },
                { "id": "b" },
                { "id": "c" },
                { "id": "iso" },
            ],
            "edges": [
                { "id": "e1", "src": "hub", "dst": "a" },
                { "id": "e2", "src": "hub", "dst": "b" },
                { "id": "e3", "src": "hub", "dst": "c" },
                { "id": "e4", "src": "a", "dst": "b" },
            ]
        });

        let deg = project_top_k_skeleton(&skel, 3, "degree");
        assert_eq!(deg["truncated"], true);
        assert_eq!(deg["total_nodes"], 5);
        assert_eq!(deg["total_edges"], 4);
        assert_eq!(deg["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(deg["nodes"][0]["id"], "hub");
        // Kept nodes are hub, a, b -> edges e1, e2, e4
        assert_eq!(deg["edges"].as_array().unwrap().len(), 3);

        let pr = project_top_k_skeleton(&skel, 2, "pagerank");
        assert_eq!(pr["truncated"], true);
        assert_eq!(pr["rank"], "pagerank");
        assert_eq!(pr["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(pr["nodes"][0]["id"], "hub");

        let full = project_top_k_skeleton(&skel, 10, "degree");
        assert_eq!(full["truncated"], false);
        assert_eq!(full["nodes"].as_array().unwrap().len(), 5);
    }
}

