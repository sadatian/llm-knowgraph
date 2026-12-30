//! Compact Structure-of-Arrays (SoA) knowledge graph partition with `DualCsr` topology.

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::arena::{PropertySlab, SlabRef, StringInterner, SymId};
use crate::schema::{ConflictKind, ConflictStatus, EvidenceTier, Polarity, RecordStatus};

/// Packed 1-byte edge metadata flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EdgeFlags(pub u8);

impl EdgeFlags {
    pub const DIRECTED: u8 = 1 << 0;
    pub const REFUTED: u8 = 1 << 1;
    pub const STATUS_SHIFT: u8 = 2;
    pub const STATUS_MASK: u8 = 0b11 << Self::STATUS_SHIFT;
    pub const HAS_CONFLICT: u8 = 1 << 4;

    pub fn new(directed: bool, polarity: Polarity, status: RecordStatus, has_conflict: bool) -> Self {
        let mut b = 0u8;
        if directed {
            b |= Self::DIRECTED;
        }
        if polarity == Polarity::Refuted {
            b |= Self::REFUTED;
        }
        b |= (status as u8) << Self::STATUS_SHIFT;
        if has_conflict {
            b |= Self::HAS_CONFLICT;
        }
        Self(b)
    }

    #[inline]
    pub fn is_directed(self) -> bool {
        (self.0 & Self::DIRECTED) != 0
    }

    #[inline]
    pub fn is_refuted(self) -> bool {
        (self.0 & Self::REFUTED) != 0
    }

    #[inline]
    pub fn status(self) -> RecordStatus {
        RecordStatus::from_u8((self.0 & Self::STATUS_MASK) >> Self::STATUS_SHIFT)
    }

    #[inline]
    pub fn is_active(self) -> bool {
        matches!(self.status(), RecordStatus::Active | RecordStatus::Disputed)
    }

    /// True if edge represents a live, non-refuted asserted link for PageRank / centrality / community science.
    #[inline]
    pub fn is_active_epistemic(self) -> bool {
        self.is_active() && !self.is_refuted()
    }

    #[inline]
    pub fn has_conflict(self) -> bool {
        (self.0 & Self::HAS_CONFLICT) != 0
    }

    #[inline]
    pub fn set_conflict(&mut self, flag: bool) {
        if flag {
            self.0 |= Self::HAS_CONFLICT;
        } else {
            self.0 &= !Self::HAS_CONFLICT;
        }
    }

    #[inline]
    pub fn polarity(self) -> Polarity {
        if self.is_refuted() {
            Polarity::Refuted
        } else {
            Polarity::Asserted
        }
    }
}

/// Dual forward + reverse Compressed Sparse Row adjacency structure.
///
/// For directed edges `(u -> v)`: stored in `out[u]` and `in[v]`.
/// For symmetric edges `(u <-> v)`: stored in BOTH `out[u]/out[v]` and `in[u]/in[v]`.
/// Each vertex's neighbor slice is sorted by neighbor index for O(deg_u + deg_v) intersections.
#[derive(Debug, Clone, Default)]
pub struct DualCsr {
    pub node_count: usize,
    pub out_offsets: Vec<u32>,
    pub out_nbrs: Vec<u32>,
    pub out_edges: Vec<u32>,
    pub in_offsets: Vec<u32>,
    pub in_nbrs: Vec<u32>,
    pub in_edges: Vec<u32>,
}

impl DualCsr {
    pub fn build(node_count: usize, src: &[u32], dst: &[u32], flags: &[EdgeFlags]) -> Self {
        let mut out_deg = vec![0u32; node_count];
        let mut in_deg = vec![0u32; node_count];
        let edge_count = src.len();

        for i in 0..edge_count {
            let u = src[i] as usize;
            let v = dst[i] as usize;
            if u >= node_count || v >= node_count {
                continue;
            }
            if flags[i].is_directed() {
                out_deg[u] += 1;
                in_deg[v] += 1;
            } else {
                out_deg[u] += 1;
                in_deg[v] += 1;
                if u != v {
                    out_deg[v] += 1;
                    in_deg[u] += 1;
                }
            }
        }

        let mut out_offsets = Vec::with_capacity(node_count + 1);
        let mut in_offsets = Vec::with_capacity(node_count + 1);
        let mut acc_out = 0u32;
        let mut acc_in = 0u32;
        out_offsets.push(0);
        in_offsets.push(0);
        for i in 0..node_count {
            acc_out += out_deg[i];
            acc_in += in_deg[i];
            out_offsets.push(acc_out);
            in_offsets.push(acc_in);
        }

        let total_out = acc_out as usize;
        let total_in = acc_in as usize;
        let mut out_nbrs = vec![0u32; total_out];
        let mut out_edges = vec![0u32; total_out];
        let mut in_nbrs = vec![0u32; total_in];
        let mut in_edges = vec![0u32; total_in];
        let mut out_cursor = out_offsets[..node_count].to_vec();
        let mut in_cursor = in_offsets[..node_count].to_vec();

        for i in 0..edge_count {
            let u = src[i];
            let v = dst[i];
            let ui = u as usize;
            let vi = v as usize;
            if ui >= node_count || vi >= node_count {
                continue;
            }
            let ei = i as u32;
            let p_out = out_cursor[ui] as usize;
            out_nbrs[p_out] = v;
            out_edges[p_out] = ei;
            out_cursor[ui] += 1;

            let p_in = in_cursor[vi] as usize;
            in_nbrs[p_in] = u;
            in_edges[p_in] = ei;
            in_cursor[vi] += 1;

            if !flags[i].is_directed() && ui != vi {
                let p_out2 = out_cursor[vi] as usize;
                out_nbrs[p_out2] = u;
                out_edges[p_out2] = ei;
                out_cursor[vi] += 1;

                let p_in2 = in_cursor[ui] as usize;
                in_nbrs[p_in2] = v;
                in_edges[p_in2] = ei;
                in_cursor[ui] += 1;
            }
        }

        // Sort neighbor lists deterministically by (neighbor_idx, edge_idx)
        let mut scratch: Vec<(u32, u32)> = Vec::new();
        for u in 0..node_count {
            sort_csr_slice(&mut out_offsets, &mut out_nbrs, &mut out_edges, u, &mut scratch);
            sort_csr_slice(&mut in_offsets, &mut in_nbrs, &mut in_edges, u, &mut scratch);
        }

        Self {
            node_count,
            out_offsets,
            out_nbrs,
            out_edges,
            in_offsets,
            in_nbrs,
            in_edges,
        }
    }

    #[inline]
    pub fn out_neighbors(&self, u: u32) -> (&[u32], &[u32]) {
        let ui = u as usize;
        let start = self.out_offsets[ui] as usize;
        let end = self.out_offsets[ui + 1] as usize;
        (&self.out_nbrs[start..end], &self.out_edges[start..end])
    }

    #[inline]
    pub fn in_neighbors(&self, u: u32) -> (&[u32], &[u32]) {
        let ui = u as usize;
        let start = self.in_offsets[ui] as usize;
        let end = self.in_offsets[ui + 1] as usize;
        (&self.in_nbrs[start..end], &self.in_edges[start..end])
    }

    #[inline]
    pub fn out_degree(&self, u: u32) -> usize {
        let ui = u as usize;
        (self.out_offsets[ui + 1] - self.out_offsets[ui]) as usize
    }

    #[inline]
    pub fn in_degree(&self, u: u32) -> usize {
        let ui = u as usize;
        (self.in_offsets[ui + 1] - self.in_offsets[ui]) as usize
    }

    #[inline]
    pub fn total_degree(&self, u: u32) -> usize {
        self.out_degree(u) + self.in_degree(u)
    }
}

fn sort_csr_slice(
    offsets: &mut [u32],
    nbrs: &mut [u32],
    edges: &mut [u32],
    u: usize,
    scratch: &mut Vec<(u32, u32)>,
) {
    let start = offsets[u] as usize;
    let end = offsets[u + 1] as usize;
    if end - start <= 1 {
        return;
    }
    scratch.clear();
    scratch.reserve(end - start);
    for i in start..end {
        scratch.push((nbrs[i], edges[i]));
    }
    scratch.sort_unstable();
    for (k, &(n, e)) in scratch.iter().enumerate() {
        nbrs[start + k] = n;
        edges[start + k] = e;
    }
}

#[derive(Debug, Clone, Default)]
pub struct NodeTable {
    pub id: Vec<SymId>,
    pub node_type: Vec<SymId>,
    pub label: Vec<SymId>,
    pub status: Vec<RecordStatus>,
    pub evidence_tier: Vec<EvidenceTier>,
    pub confidence: Vec<f32>,
    /// `YYYYMMDD` integer or `0` if absent/invalid.
    pub valid_from: Vec<i32>,
    /// `YYYYMMDD` integer or `i32::MAX` if open-ended.
    pub valid_to: Vec<i32>,
    pub has_conflict: Vec<bool>,
    pub xref_count: Vec<u16>,
    /// 0=none, 1=alive, 2=dead, 3=uncertain
    pub audit_flag: Vec<u8>,
    pub origin_line: Vec<u32>,
    pub origin_file: Vec<SymId>,
    pub payload: Vec<SlabRef>,
}

impl NodeTable {
    pub fn len(&self) -> usize {
        self.id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }
}

pub const INVALID_NODE_IDX: u32 = u32::MAX;

#[derive(Debug, Clone, Default)]
pub struct EdgeTable {
    pub id: Vec<SymId>,
    pub src_sym: Vec<SymId>,
    pub dst_sym: Vec<SymId>,
    pub src: Vec<u32>, // INVALID_NODE_IDX if dangling
    pub dst: Vec<u32>, // INVALID_NODE_IDX if dangling
    pub rel: Vec<SymId>,
    pub flags: Vec<EdgeFlags>,
    pub evidence_tier: Vec<EvidenceTier>,
    pub confidence: Vec<f32>,
    pub valid_from: Vec<i32>,
    pub valid_to: Vec<i32>,
    pub superseded_by: Vec<SymId>,
    pub has_relation_detail: Vec<bool>,
    pub origin_line: Vec<u32>,
    pub origin_file: Vec<SymId>,
    pub payload: Vec<SlabRef>,
}

impl EdgeTable {
    pub fn len(&self) -> usize {
        self.id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ConflictTable {
    pub id: Vec<SymId>,
    pub kind: Vec<ConflictKind>,
    pub status: Vec<ConflictStatus>,
    pub refs: Vec<Vec<SymId>>,
    pub origin_line: Vec<u32>,
    pub origin_file: Vec<SymId>,
    pub payload: Vec<SlabRef>,
}

impl ConflictTable {
    pub fn len(&self) -> usize {
        self.id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParseErrorItem {
    pub file: String,
    pub line_no: usize,
    pub error: String,
    pub raw_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossGraphLink {
    pub src_node_idx: u32,
    pub src_node: String,
    pub target_graph: String,
    pub target_node: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphMeta {
    pub graph_id: String,
    pub title: String,
    pub domain: String,
    pub summary: String,
    pub tags: Vec<String>,
    pub open_questions: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub schema_version: String,
    pub origin_file: String,
    pub origin_line: usize,
    pub declared_node_count: Option<u64>,
    pub declared_edge_count: Option<u64>,
    pub declared_conflict_count: Option<u64>,
    pub legacy_deltas_merged: usize,
    pub raw_meta: Map<String, Value>,
}

impl GraphMeta {
    pub fn empty(graph_id: &str, origin_file: &str) -> Self {
        Self {
            graph_id: graph_id.to_string(),
            title: graph_id.to_string(),
            domain: String::new(),
            summary: String::new(),
            tags: Vec::new(),
            open_questions: Vec::new(),
            created_at: String::new(),
            updated_at: String::new(),
            schema_version: crate::schema::SCHEMA_VERSION.to_string(),
            origin_file: origin_file.to_string(),
            origin_line: 1,
            declared_node_count: None,
            declared_edge_count: None,
            declared_conflict_count: None,
            legacy_deltas_merged: 0,
            raw_meta: Map::new(),
        }
    }
}

/// Unified, single-truth compiled graph partition (works identically on native & WASM).
#[derive(Debug, Clone)]
pub struct GraphPartition {
    pub graph_id: String,
    pub interner: StringInterner,
    pub slab: PropertySlab,
    pub meta: GraphMeta,
    pub nodes: NodeTable,
    pub edges: EdgeTable,
    pub conflicts: ConflictTable,
    pub csr: DualCsr,
    pub node_index: FxHashMap<SymId, u32>,
    pub edge_index: FxHashMap<SymId, u32>,
    pub conflict_index: FxHashMap<SymId, u32>,
    pub xrefs: Vec<CrossGraphLink>,
    pub parse_errors: Vec<ParseErrorItem>,
    /// `(record_type, id, line_no, origin_file)`
    pub duplicate_ids: Vec<(String, String, usize, String)>,
    /// `(record_type, line_no, origin_file)`
    pub other_records: Vec<(String, usize, String)>,
    pub raw_jsonl_bytes: usize,
    /// Compressed count of open conflicts.
    pub open_conflict_count: usize,
    /// Legacy delta filenames merged read-only at ingest time (empty for v2.0 stores).
    pub legacy_delta_files: Vec<String>,
}

impl GraphPartition {
    pub fn node_idx(&self, id: &str) -> Option<u32> {
        let sym = self.interner.get_id(id)?;
        self.node_index.get(&sym).copied()
    }

    pub fn edge_idx(&self, id: &str) -> Option<u32> {
        let sym = self.interner.get_id(id)?;
        self.edge_index.get(&sym).copied()
    }

    pub fn conflict_idx(&self, id: &str) -> Option<u32> {
        let sym = self.interner.get_id(id)?;
        self.conflict_index.get(&sym).copied()
    }

    #[inline]
    pub fn node_id(&self, idx: u32) -> &str {
        self.interner.resolve(self.nodes.id[idx as usize])
    }

    #[inline]
    pub fn node_label(&self, idx: u32) -> &str {
        self.interner.resolve(self.nodes.label[idx as usize])
    }

    #[inline]
    pub fn node_type(&self, idx: u32) -> &str {
        self.interner.resolve(self.nodes.node_type[idx as usize])
    }

    #[inline]
    pub fn edge_id(&self, idx: u32) -> &str {
        self.interner.resolve(self.edges.id[idx as usize])
    }

    #[inline]
    pub fn edge_rel(&self, idx: u32) -> &str {
        self.interner.resolve(self.edges.rel[idx as usize])
    }

    #[inline]
    pub fn conflict_id(&self, idx: u32) -> &str {
        self.interner.resolve(self.conflicts.id[idx as usize])
    }

    /// True if node or edge falls within optional `as_of` (`YYYYMMDD`) temporal slice.
    #[inline]
    pub fn edge_visible_at(&self, eidx: u32, as_of: Option<i32>) -> bool {
        let Some(t) = as_of else {
            return true;
        };
        let i = eidx as usize;
        let vf = self.edges.valid_from[i];
        let vt = self.edges.valid_to[i];
        (vf == 0 || vf <= t) && t <= vt
    }

    #[inline]
    pub fn node_visible_at(&self, nidx: u32, as_of: Option<i32>) -> bool {
        let Some(t) = as_of else {
            return true;
        };
        let i = nidx as usize;
        let vf = self.nodes.valid_from[i];
        let vt = self.nodes.valid_to[i];
        (vf == 0 || vf <= t) && t <= vt
    }

    /// Returns full JSON record map for a node, edge, or conflict from the lock-free slab.
    pub fn resolve_record_map(&self, record_id: &str) -> Option<(&'static str, usize, Value)> {
        if record_id == "_meta" {
            return Some((
                "_meta",
                self.meta.origin_line,
                Value::Object(self.meta.raw_meta.clone()),
            ));
        }
        if let Some(nidx) = self.node_idx(record_id) {
            let i = nidx as usize;
            let map = self.slab.get_json_map(self.nodes.payload[i]);
            return Some(("node", self.nodes.origin_line[i] as usize, Value::Object(map)));
        }
        if let Some(eidx) = self.edge_idx(record_id) {
            let i = eidx as usize;
            let map = self.slab.get_json_map(self.edges.payload[i]);
            return Some(("edge", self.edges.origin_line[i] as usize, Value::Object(map)));
        }
        if let Some(cidx) = self.conflict_idx(record_id) {
            let i = cidx as usize;
            let map = self.slab.get_json_map(self.conflicts.payload[i]);
            return Some(("conflict", self.conflicts.origin_line[i] as usize, Value::Object(map)));
        }
        None
    }

    /// Computes incident edge summaries on demand directly from `DualCsr` (zero retained HashMap!).
    pub fn incident_edges_json(&self, nidx: u32, limit: usize) -> (Vec<Value>, usize) {
        let mut seen = rustc_hash::FxHashSet::default();
        let mut items = Vec::new();
        let (out_nbrs, out_edges) = self.csr.out_neighbors(nidx);
        let (in_nbrs, in_edges) = self.csr.in_neighbors(nidx);
        let mut total = 0usize;

        for (&nbr, &ei) in out_nbrs.iter().zip(out_edges.iter()) {
            if !seen.insert(ei) {
                continue;
            }
            total += 1;
            if items.len() < limit {
                let i = ei as usize;
                let dir = if self.edges.flags[i].is_directed() {
                    "out"
                } else {
                    "symmetric"
                };
                items.push(json!({
                    "id": self.edge_id(ei),
                    "src": self.interner.resolve(self.edges.src_sym[i]),
                    "dst": self.interner.resolve(self.edges.dst_sym[i]),
                    "rel": self.edge_rel(ei),
                    "direction": dir,
                    "other_id": self.node_id(nbr),
                    "other_label": self.node_label(nbr),
                    "status": self.edges.flags[i].status().as_str(),
                    "polarity": self.edges.flags[i].polarity().as_str(),
                    "confidence": self.edges.confidence[i],
                }));
            }
        }
        for (&nbr, &ei) in in_nbrs.iter().zip(in_edges.iter()) {
            if !seen.insert(ei) {
                continue;
            }
            total += 1;
            if items.len() < limit {
                let i = ei as usize;
                items.push(json!({
                    "id": self.edge_id(ei),
                    "src": self.interner.resolve(self.edges.src_sym[i]),
                    "dst": self.interner.resolve(self.edges.dst_sym[i]),
                    "rel": self.edge_rel(ei),
                    "direction": "in",
                    "other_id": self.node_id(nbr),
                    "other_label": self.node_label(nbr),
                    "status": self.edges.flags[i].status().as_str(),
                    "polarity": self.edges.flags[i].polarity().as_str(),
                    "confidence": self.edges.confidence[i],
                }));
            }
        }
        (items, total)
    }

    pub fn estimated_ram_bytes(&self) -> usize {
        self.interner.memory_bytes()
            + self.slab.resident_bytes()
            + self.nodes.len() * 48
            + self.edges.len() * 52
            + self.csr.out_nbrs.len() * 8
            + self.csr.in_nbrs.len() * 8
    }
}
