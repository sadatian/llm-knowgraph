//! `KGB1` packed little-endian binary topology codec for zero-copy GPU rendering.
//!
//! Layout (all typed numeric arrays are 4-byte aligned):
//! - Header (32 bytes):
//!   - `[0..4]`   magic `b"KGB1"`
//!   - `[4..8]`   version `u32 = 1`
//!   - `[8..12]`  `node_count: u32`
//!   - `[12..16]` `edge_count: u32`
//!   - `[16..20]` `type_count: u32`
//!   - `[20..24]` `rel_count: u32`
//!   - `[24..28]` `community_count: u32`
//!   - `[28..32]` `flags: u32` (bit 0 = has cluster boxes)
//! - Node SoA (padded to 4-byte boundary between sections):
//!   - `x: [f32; N]`
//!   - `y: [f32; N]`
//!   - `pagerank: [f32; N]`
//!   - `betweenness: [f32; N]`
//!   - `confidence: [f32; N]`
//!   - `degree: [u32; N]`
//!   - `type_idx: [u16; N]`
//!   - `community_idx: [u16; N]`
//!   - `node_flags: [u16; N]` (bits 0-1: status, 2: conflict, 3: articulation, 4-5: audit_flag, 6: has_xref)
//! - Edge SoA:
//!   - `src_idx: [u32; E]`
//!   - `dst_idx: [u32; E]`
//!   - `rel_idx: [u16; E]`
//!   - `edge_flags: [u16; E]` (bit 0: directed, 1: refuted, 2-3: status, 4: conflict, 5: bridge, 6: xref_bridge)
//!   - `confidence: [f32; E]`
//! - String tables (`u32 byte_len` + UTF-8 bytes per entry):
//!   - `type_names[type_count]`
//!   - `rel_names[rel_count]`
//!   - `node_ids[node_count]`
//!   - `node_labels[node_count]`
//!   - `edge_ids[edge_count]`
//! - Optional cluster boxes (if `flags & 1 != 0`):
//!   - `cluster_count: u32`
//!   - per cluster: `min_x: f32, min_y: f32, max_x: f32, max_y: f32, id_len: u32, id_bytes, label_len: u32, label_bytes`

use rustc_hash::{FxHashMap, FxHashSet};

use crate::graph::{GraphPartition, INVALID_NODE_IDX};
use crate::science::GraphAnalytics;

pub const KGB1_MAGIC: &[u8; 4] = b"KGB1";
pub const KGB1_VERSION: u32 = 1;
pub const FLAG_HAS_CLUSTERS: u32 = 1;

// Node flag bits
pub const NF_STATUS_MASK: u16 = 0b11;
pub const NF_CONFLICT: u16 = 1 << 2;
pub const NF_ARTICULATION: u16 = 1 << 3;
pub const NF_AUDIT_SHIFT: u16 = 4;
pub const NF_HAS_XREF: u16 = 1 << 6;

// Edge flag bits
pub const EF_DIRECTED: u16 = 1 << 0;
pub const EF_REFUTED: u16 = 1 << 1;
pub const EF_STATUS_SHIFT: u16 = 2;
pub const EF_CONFLICT: u16 = 1 << 4;
pub const EF_BRIDGE: u16 = 1 << 5;
pub const EF_XREF_BRIDGE: u16 = 1 << 6;

#[derive(Debug, Clone)]
pub struct ClusterBox {
    pub id: String,
    pub label: String,
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

#[derive(Debug, Clone)]
pub struct BinaryNodeInput {
    pub id: String,
    pub label: String,
    pub type_name: String,
    pub x: f32,
    pub y: f32,
    pub pagerank: f32,
    pub betweenness: f32,
    pub confidence: f32,
    pub degree: u32,
    pub community: u16,
    pub flags: u16,
}

#[derive(Debug, Clone)]
pub struct BinaryEdgeInput {
    pub id: String,
    pub src: u32,
    pub dst: u32,
    pub rel_name: String,
    pub confidence: f32,
    pub flags: u16,
}

#[inline]
fn pad4(buf: &mut Vec<u8>) {
    let rem = buf.len() & 3;
    if rem != 0 {
        buf.resize(buf.len() + (4 - rem), 0);
    }
}

#[inline]
fn write_str(buf: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
    buf.extend_from_slice(b);
}

/// Encode arbitrary node/edge lists (used by Combined Universe and filtered slices) into `KGB1`.
pub fn encode_kgb1(
    nodes: &[BinaryNodeInput],
    edges: &[BinaryEdgeInput],
    community_count: u32,
    clusters: &[ClusterBox],
) -> Vec<u8> {
    let mut type_map: FxHashMap<&str, u16> = FxHashMap::default();
    let mut type_names: Vec<&str> = Vec::new();
    let mut node_type_idx: Vec<u16> = Vec::with_capacity(nodes.len());
    for nd in nodes {
        let tid = if let Some(&id) = type_map.get(nd.type_name.as_str()) {
            id
        } else {
            let id = type_names.len().min(u16::MAX as usize) as u16;
            type_names.push(nd.type_name.as_str());
            type_map.insert(nd.type_name.as_str(), id);
            id
        };
        node_type_idx.push(tid);
    }

    let mut rel_map: FxHashMap<&str, u16> = FxHashMap::default();
    let mut rel_names: Vec<&str> = Vec::new();
    let mut edge_rel_idx: Vec<u16> = Vec::with_capacity(edges.len());
    for ed in edges {
        let rid = if let Some(&id) = rel_map.get(ed.rel_name.as_str()) {
            id
        } else {
            let id = rel_names.len().min(u16::MAX as usize) as u16;
            rel_names.push(ed.rel_name.as_str());
            rel_map.insert(ed.rel_name.as_str(), id);
            id
        };
        edge_rel_idx.push(rid);
    }

    let header_flags = if clusters.is_empty() { 0 } else { FLAG_HAS_CLUSTERS };
    let est = 32 + nodes.len() * 52 + edges.len() * 34;
    let mut buf = Vec::with_capacity(est);

    // Header (32 bytes)
    buf.extend_from_slice(KGB1_MAGIC);
    buf.extend_from_slice(&KGB1_VERSION.to_le_bytes());
    buf.extend_from_slice(&(nodes.len() as u32).to_le_bytes());
    buf.extend_from_slice(&(edges.len() as u32).to_le_bytes());
    buf.extend_from_slice(&(type_names.len() as u32).to_le_bytes());
    buf.extend_from_slice(&(rel_names.len() as u32).to_le_bytes());
    buf.extend_from_slice(&community_count.to_le_bytes());
    buf.extend_from_slice(&header_flags.to_le_bytes());

    // Node SoA arrays
    for nd in nodes {
        buf.extend_from_slice(&nd.x.to_le_bytes());
    }
    for nd in nodes {
        buf.extend_from_slice(&nd.y.to_le_bytes());
    }
    for nd in nodes {
        buf.extend_from_slice(&nd.pagerank.to_le_bytes());
    }
    for nd in nodes {
        buf.extend_from_slice(&nd.betweenness.to_le_bytes());
    }
    for nd in nodes {
        buf.extend_from_slice(&nd.confidence.to_le_bytes());
    }
    for nd in nodes {
        buf.extend_from_slice(&nd.degree.to_le_bytes());
    }
    for &tid in &node_type_idx {
        buf.extend_from_slice(&tid.to_le_bytes());
    }
    pad4(&mut buf);
    for nd in nodes {
        buf.extend_from_slice(&nd.community.to_le_bytes());
    }
    pad4(&mut buf);
    for nd in nodes {
        buf.extend_from_slice(&nd.flags.to_le_bytes());
    }
    pad4(&mut buf);

    // Edge SoA arrays
    for ed in edges {
        buf.extend_from_slice(&ed.src.to_le_bytes());
    }
    for ed in edges {
        buf.extend_from_slice(&ed.dst.to_le_bytes());
    }
    for &rid in &edge_rel_idx {
        buf.extend_from_slice(&rid.to_le_bytes());
    }
    pad4(&mut buf);
    for ed in edges {
        buf.extend_from_slice(&ed.flags.to_le_bytes());
    }
    pad4(&mut buf);
    for ed in edges {
        buf.extend_from_slice(&ed.confidence.to_le_bytes());
    }

    // String tables
    for s in type_names {
        write_str(&mut buf, s);
    }
    for s in rel_names {
        write_str(&mut buf, s);
    }
    for nd in nodes {
        write_str(&mut buf, &nd.id);
    }
    for nd in nodes {
        write_str(&mut buf, &nd.label);
    }
    for ed in edges {
        write_str(&mut buf, &ed.id);
    }

    // Optional cluster boxes
    if !clusters.is_empty() {
        pad4(&mut buf);
        buf.extend_from_slice(&(clusters.len() as u32).to_le_bytes());
        for c in clusters {
            buf.extend_from_slice(&c.min_x.to_le_bytes());
            buf.extend_from_slice(&c.min_y.to_le_bytes());
            buf.extend_from_slice(&c.max_x.to_le_bytes());
            buf.extend_from_slice(&c.max_y.to_le_bytes());
            write_str(&mut buf, &c.id);
            write_str(&mut buf, &c.label);
        }
    }

    buf
}

/// Fast direct encoder from `GraphPartition` + `GraphAnalytics` + layout coords into `KGB1`.
pub fn encode_partition_kgb1(
    part: &GraphPartition,
    analytics: &GraphAnalytics,
    coords: &[[f32; 2]],
    selected_nodes: Option<&[u32]>,
    as_of: Option<i32>,
) -> Vec<u8> {
    let art_set: FxHashSet<u32> = analytics.articulation_nodes.iter().copied().collect();
    let bridge_set: FxHashSet<u32> = analytics.bridge_edges.iter().copied().collect();

    let mut nodes = Vec::new();
    let mut remap: FxHashMap<u32, u32> = FxHashMap::default();
    let indices: Vec<u32> = match selected_nodes {
        Some(list) => list.to_vec(),
        None => (0..part.nodes.len() as u32).collect(),
    };
    for ni in indices {
        if !part.node_visible_at(ni, as_of) {
            continue;
        }
        let nu = ni as usize;
        let out_i = nodes.len() as u32;
        remap.insert(ni, out_i);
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
        let [x, y] = coords.get(nu).copied().unwrap_or([0.0, 0.0]);
        nodes.push(BinaryNodeInput {
            id: part.node_id(ni).to_string(),
            label: part.node_label(ni).to_string(),
            type_name: part.node_type(ni).to_string(),
            x,
            y,
            pagerank: analytics.pagerank.get(nu).copied().unwrap_or(0.0),
            betweenness: analytics.betweenness.get(nu).copied().unwrap_or(0.0),
            confidence: part.nodes.confidence[nu],
            degree: analytics.degree.get(nu).copied().unwrap_or(0),
            community: analytics.community_ids.get(nu).copied().unwrap_or(0).min(u16::MAX as u32) as u16,
            flags: nf,
        });
    }

    let mut edges = Vec::new();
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
        let (Some(&ns), Some(&nd)) = (remap.get(&s), remap.get(&d)) else {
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
        if bridge_set.contains(&eu) {
            ef |= EF_BRIDGE;
        }
        edges.push(BinaryEdgeInput {
            id: part.edge_id(eu).to_string(),
            src: ns,
            dst: nd,
            rel_name: part.edge_rel(eu).to_string(),
            confidence: part.edges.confidence[ei],
            flags: ef,
        });
    }

    encode_kgb1(&nodes, &edges, analytics.community_count as u32, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::ingest_partition;
    use crate::layout::compute_layout;
    use crate::science::compute_graph_analytics;

    #[test]
    fn kgb1_header_and_alignment() {
        let jsonl = br#"{"record_type":"_meta","graph_id":"g","title":"G"}
{"record_type":"node","id":"method:a","type":"method","label":"A","summary":"s","source":"x","confidence":0.9,"evidence_tier":"tool_output","valid_from":"2026-01-01","recorded_at":"2026-01-01T00:00:00Z","status":"active"}
{"record_type":"node","id":"tool:b","type":"tool","label":"B","summary":"s","source":"x","confidence":0.8,"evidence_tier":"tool_output","valid_from":"2026-01-01","recorded_at":"2026-01-01T00:00:00Z","status":"active"}
{"record_type":"edge","id":"edge:method:a__uses__tool:b__2026-01-01","src":"method:a","rel":"uses","dst":"tool:b","polarity":"asserted","source":"x","confidence":0.85,"evidence_tier":"tool_output","valid_from":"2026-01-01","recorded_at":"2026-01-01T00:00:00Z","status":"active"}"#;
        let part = ingest_partition("g", "graphs/g.jsonl", jsonl, &[], None);
        let analytics = compute_graph_analytics(&part);
        let coords = compute_layout(&part, &analytics, "force");
        let bin = encode_partition_kgb1(&part, &analytics, &coords, None, None);
        assert_eq!(&bin[0..4], b"KGB1");
        assert_eq!(u32::from_le_bytes(bin[4..8].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(bin[8..12].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(bin[12..16].try_into().unwrap()), 1);
    }
}
