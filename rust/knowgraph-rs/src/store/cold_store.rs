//! Compact `u32`-interned CSR graph topology and cold record storage.
//!
//! This module separates hot graph topology ([`CsrTopology`]) from cold
//! serialized node/edge payloads ([`ColdRecordStore`]). The default
//! [`InMemoryColdStore`] is zero-dependency and stores UTF-8 bytes in a
//! `HashMap<String, Vec<u8>>`.
//!
//! Future backends gated behind an optional feature (e.g. `rusqlite` with
//! WAL + mmap) may compress stored payload bytes with zlib/gzip before
//! persisting them and transparently decompress them in
//! [`ColdRecordStore::get_payload`].

use std::collections::HashMap;

/// Compact `u32`-interned Compressed Sparse Row (CSR) directed graph topology.
///
/// For any node index `i < node_ids.len()`, its outgoing neighbor indices are
/// stored contiguously in `neighbors[offsets[i] as usize .. offsets[i + 1] as usize]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsrTopology {
    /// Interned external node identifiers indexed by dense `u32` node ID.
    pub node_ids: Vec<String>,
    /// CSR row offsets of length `node_ids.len() + 1`.
    pub offsets: Vec<u32>,
    /// Packed outgoing neighbor node indices.
    pub neighbors: Vec<u32>,
}

impl CsrTopology {
    /// Builds a [`CsrTopology`] from a dense list of node IDs and directed `(src, dst)` edges.
    ///
    /// Edges referencing an index `>= node_ids.len()` are ignored.
    pub fn from_edges(node_ids: Vec<String>, edges: &[(u32, u32)]) -> Self {
        let num_nodes = node_ids.len();
        let mut counts = vec![0u32; num_nodes];

        for &(src, dst) in edges {
            if (src as usize) < num_nodes && (dst as usize) < num_nodes {
                counts[src as usize] += 1;
            }
        }

        let mut offsets = Vec::with_capacity(num_nodes + 1);
        let mut running = 0u32;
        offsets.push(0);
        for count in &counts {
            running += *count;
            offsets.push(running);
        }

        let mut neighbors = vec![0u32; running as usize];
        let mut cursor = offsets[..num_nodes].to_vec();
        for &(src, dst) in edges {
            if (src as usize) < num_nodes && (dst as usize) < num_nodes {
                let pos = cursor[src as usize] as usize;
                neighbors[pos] = dst;
                cursor[src as usize] += 1;
            }
        }

        Self {
            node_ids,
            offsets,
            neighbors,
        }
    }

    /// Returns the out-degree of `node_idx`, or `0` if `node_idx` is out of range.
    pub fn degree(&self, node_idx: u32) -> usize {
        self.neighbors_of(node_idx).len()
    }

    /// Returns the outgoing neighbor slice for `node_idx`, or an empty slice if out of range.
    pub fn neighbors_of(&self, node_idx: u32) -> &[u32] {
        let idx = node_idx as usize;
        if idx + 1 >= self.offsets.len() {
            return &[];
        }
        let start = self.offsets[idx] as usize;
        let end = self.offsets[idx + 1] as usize;
        &self.neighbors[start..end]
    }
}

/// Trait for retrieving cold serialized payloads by record identifier.
pub trait ColdRecordStore {
    /// Returns the decoded payload string for `id`, if present.
    fn get_payload(&self, id: &str) -> Option<String>;

    /// Returns the number of stored records.
    fn len(&self) -> usize;

    /// Returns `true` if the store contains no records.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Zero-dependency in-memory implementation of [`ColdRecordStore`].
///
/// Stores raw UTF-8 bytes in a `HashMap<String, Vec<u8>>`.
/// A future `rusqlite` WAL+mmap backend feature can implement
/// [`ColdRecordStore`] with optional zlib/gzip payload compression.
#[derive(Debug, Clone, Default)]
pub struct InMemoryColdStore {
    records: HashMap<String, Vec<u8>>,
}

impl InMemoryColdStore {
    /// Creates an empty [`InMemoryColdStore`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces the payload for `id`.
    pub fn insert(&mut self, id: impl Into<String>, payload: impl AsRef<str>) {
        self.records
            .insert(id.into(), payload.as_ref().as_bytes().to_vec());
    }
}

impl ColdRecordStore for InMemoryColdStore {
    fn get_payload(&self, id: &str) -> Option<String> {
        self.records
            .get(id)
            .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
    }

    fn len(&self) -> usize {
        self.records.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csr_topology_builds_and_queries_degree_and_neighbors() {
        let nodes = vec![
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
            "d".to_string(),
        ];
        // Include an out-of-bounds edge (99 -> 0) which must be ignored.
        let edges = vec![(0, 1), (0, 2), (1, 2), (99, 0)];
        let topo = CsrTopology::from_edges(nodes, &edges);

        assert_eq!(topo.offsets, vec![0, 2, 3, 3, 3]);
        assert_eq!(topo.neighbors, vec![1, 2, 2]);
        assert_eq!(topo.degree(0), 2);
        assert_eq!(topo.neighbors_of(0), &[1, 2]);
        assert_eq!(topo.degree(1), 1);
        assert_eq!(topo.neighbors_of(1), &[2]);
        assert_eq!(topo.degree(2), 0);
        assert_eq!(topo.neighbors_of(2), &[] as &[u32]);
        assert_eq!(topo.degree(3), 0);
        assert_eq!(topo.neighbors_of(99), &[] as &[u32]);
    }

    #[test]
    fn in_memory_cold_store_get_and_len() {
        let mut store = InMemoryColdStore::new();
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
        assert_eq!(store.get_payload("missing"), None);

        store.insert("node:1", r#"{"title":"Alpha"}"#);
        store.insert("node:2", r#"{"title":"Beta"}"#);

        assert!(!store.is_empty());
        assert_eq!(store.len(), 2);
        assert_eq!(
            store.get_payload("node:1"),
            Some(r#"{"title":"Alpha"}"#.to_string())
        );
        assert_eq!(
            store.get_payload("node:2"),
            Some(r#"{"title":"Beta"}"#.to_string())
        );
        assert_eq!(store.get_payload("node:3"), None);
    }
}
