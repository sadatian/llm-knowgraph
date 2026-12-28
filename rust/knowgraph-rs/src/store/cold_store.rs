//! Compact `u32`-interned CSR graph topology and cold record storage.
//!
//! This module separates hot graph topology ([`CsrTopology`]) from cold
//! serialized node/edge payloads ([`ColdRecordStore`]). The default
//! [`InMemoryColdStore`] is zero-dependency and stores UTF-8 bytes in a
//! `RwLock<HashMap<String, Vec<u8>>>`.
//!
//! When compiled with the optional `sqlite-cold-store` Cargo feature,
//! [`SqliteColdStore`] provides an embedded `rusqlite` backend configured with
//! WAL journal mode, 256 MB memory-mapped I/O, and an FTS5 virtual table
//! (`records_fts`) for full-text search over cold record payloads, titles, and
//! labels.

use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "sqlite-cold-store")]
use parking_lot::Mutex;
#[cfg(feature = "sqlite-cold-store")]
use std::path::{Path, PathBuf};
#[cfg(feature = "sqlite-cold-store")]
use std::sync::atomic::{AtomicU64, Ordering};

/// Compact `u32`-interned Compressed Sparse Row (CSR) directed graph topology.
///
/// For any node index `i < node_ids.len()`, its outgoing neighbor indices are
/// stored contiguously in `neighbors[offsets[i] as usize .. offsets[i + 1] as usize]`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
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

/// Trait for storing, retrieving, and searching cold serialized payloads by record identifier.
pub trait ColdRecordStore: Send + Sync + std::fmt::Debug {
    /// Returns the decoded payload string for `id`, if present.
    fn get_payload(&self, id: &str) -> Option<String>;

    /// Convenience alias for [`ColdRecordStore::get_payload`].
    fn get(&self, id: &str) -> Option<String> {
        self.get_payload(id)
    }

    /// Inserts or replaces the payload string for `id`.
    fn put(&self, id: &str, payload: &str) -> Result<(), String>;

    /// Inserts or replaces a batch of `(id, payload)` pairs.
    fn put_batch(&self, items: &[(&str, &str)]) -> Result<(), String> {
        for &(id, payload) in items {
            self.put(id, payload)?;
        }
        Ok(())
    }

    /// Returns the number of stored records.
    fn len(&self) -> usize;

    /// Returns `true` if the store contains no records.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Searches stored records for `query` and returns up to `limit` matching record IDs.
    fn search(&self, query: &str, limit: usize) -> Vec<String>;

    /// Returns the short backend identifier (e.g. `"in-memory"` or `"sqlite"`).
    fn backend_name(&self) -> &'static str;
}

/// Zero-dependency in-memory implementation of [`ColdRecordStore`].
///
/// Stores raw UTF-8 bytes in a `RwLock<HashMap<String, Vec<u8>>>`.
#[derive(Debug, Default)]
pub struct InMemoryColdStore {
    records: RwLock<HashMap<String, Vec<u8>>>,
}

impl Clone for InMemoryColdStore {
    fn clone(&self) -> Self {
        Self {
            records: RwLock::new(self.records.read().clone()),
        }
    }
}

impl InMemoryColdStore {
    /// Creates an empty [`InMemoryColdStore`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces the payload for `id`.
    pub fn insert(&mut self, id: impl Into<String>, payload: impl AsRef<str>) {
        self.records
            .get_mut()
            .insert(id.into(), payload.as_ref().as_bytes().to_vec());
    }
}

impl ColdRecordStore for InMemoryColdStore {
    fn get_payload(&self, id: &str) -> Option<String> {
        self.records
            .read()
            .get(id)
            .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
    }

    fn put(&self, id: &str, payload: &str) -> Result<(), String> {
        self.records
            .write()
            .insert(id.to_string(), payload.as_bytes().to_vec());
        Ok(())
    }

    fn put_batch(&self, items: &[(&str, &str)]) -> Result<(), String> {
        let mut guard = self.records.write();
        guard.reserve(items.len());
        for &(id, payload) in items {
            guard.insert(id.to_string(), payload.as_bytes().to_vec());
        }
        Ok(())
    }

    fn len(&self) -> usize {
        self.records.read().len()
    }

    fn search(&self, query: &str, limit: usize) -> Vec<String> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Vec::new();
        }
        let needle = trimmed.to_lowercase();
        let guard = self.records.read();
        let mut matches: Vec<String> = guard
            .iter()
            .filter_map(|(id, bytes)| {
                if id.to_lowercase().contains(&needle) {
                    return Some(id.clone());
                }
                let text = std::str::from_utf8(bytes).ok()?;
                if text.to_lowercase().contains(&needle) {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect();
        matches.sort();
        matches.truncate(limit);
        matches
    }

    fn backend_name(&self) -> &'static str {
        "in-memory"
    }
}

/// Embedded SQLite implementation of [`ColdRecordStore`] with WAL journal mode,
/// 256 MB memory-mapped I/O, and FTS5 full-text search (`records_fts`).
#[cfg(feature = "sqlite-cold-store")]
pub struct SqliteColdStore {
    conn: Mutex<rusqlite::Connection>,
    temp_path: Option<PathBuf>,
}

#[cfg(feature = "sqlite-cold-store")]
impl std::fmt::Debug for SqliteColdStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteColdStore")
            .field("temp_path", &self.temp_path)
            .finish()
    }
}

#[cfg(feature = "sqlite-cold-store")]
impl Drop for SqliteColdStore {
    fn drop(&mut self) {
        if let Some(ref path) = self.temp_path {
            let _ = std::fs::remove_file(path);
            let mut wal = path.as_os_str().to_os_string();
            wal.push("-wal");
            let _ = std::fs::remove_file(PathBuf::from(wal));
            let mut shm = path.as_os_str().to_os_string();
            shm.push("-shm");
            let _ = std::fs::remove_file(PathBuf::from(shm));
        }
    }
}

#[cfg(feature = "sqlite-cold-store")]
impl SqliteColdStore {
    /// Target SQLite `mmap_size` (256 MiB).
    pub const MMAP_SIZE_BYTES: i64 = 268_435_456;

    /// Opens or creates a file-backed [`SqliteColdStore`] at `path`.
    ///
    /// Note: callers must NEVER place cold store files inside `knowledge-graphs/`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path_ref = path.as_ref();
        if let Some(parent) = path_ref.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create cold store dir: {e}"))?;
            }
        }
        let conn = rusqlite::Connection::open(path_ref)
            .map_err(|e| format!("failed to open sqlite cold store: {e}"))?;
        Self::init_connection(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            temp_path: None,
        })
    }

    /// Opens an ephemeral in-memory (`:memory:`) [`SqliteColdStore`].
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = rusqlite::Connection::open_in_memory()
            .map_err(|e| format!("failed to open in-memory sqlite cold store: {e}"))?;
        Self::init_connection(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            temp_path: None,
        })
    }

    /// Opens a file-backed [`SqliteColdStore`] inside the OS temp directory
    /// (`std::env::temp_dir()`) that is automatically removed on drop.
    pub fn open_temp(prefix: &str) -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let safe_prefix: String = prefix
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let pid = std::process::id();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join("knowgraph-cold-store");
        let path = dir.join(format!("{safe_prefix}-{pid}-{seq}.sqlite"));
        let mut store = Self::open(&path)?;
        store.temp_path = Some(path);
        Ok(store)
    }

    fn init_connection(conn: &rusqlite::Connection) -> Result<(), String> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA mmap_size = 268435456;
             CREATE TABLE IF NOT EXISTS records (
                 id TEXT PRIMARY KEY NOT NULL,
                 payload TEXT NOT NULL
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS records_fts USING fts5(
                 id,
                 title,
                 label,
                 payload
             );",
        )
        .map_err(|e| format!("failed to initialize sqlite cold store schema: {e}"))
    }

    /// Returns the active SQLite `journal_mode` pragma value (e.g. `"wal"` or `"memory"`).
    pub fn journal_mode(&self) -> Result<String, String> {
        let conn = self.conn.lock();
        conn.query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())
    }

    /// Returns the active SQLite `mmap_size` pragma value in bytes.
    pub fn mmap_size(&self) -> Result<i64, String> {
        let conn = self.conn.lock();
        conn.query_row("PRAGMA mmap_size;", [], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())
    }

    fn extract_fts_fields(payload: &str) -> (String, String) {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(payload) {
            let title = map
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let label = map
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            return (title, label);
        }
        (String::new(), String::new())
    }

    fn format_fts5_query(raw: &str) -> Option<String> {
        let terms: Vec<String> = raw
            .split_whitespace()
            .filter(|t| !t.is_empty())
            .map(|token| {
                let escaped = token.replace('"', "\"\"");
                format!("\"{escaped}\"*")
            })
            .collect();
        if terms.is_empty() {
            None
        } else {
            Some(terms.join(" "))
        }
    }
}

#[cfg(feature = "sqlite-cold-store")]
impl ColdRecordStore for SqliteColdStore {
    fn get_payload(&self, id: &str) -> Option<String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT payload FROM records WHERE id = ?1",
            rusqlite::params![id],
            |row| row.get::<_, String>(0),
        )
        .ok()
    }

    fn put(&self, id: &str, payload: &str) -> Result<(), String> {
        let (title, label) = Self::extract_fts_fields(payload);
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO records (id, payload) VALUES (?1, ?2)",
            rusqlite::params![id, payload],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM records_fts WHERE id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO records_fts (id, title, label, payload) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, title, label, payload],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    fn put_batch(&self, items: &[(&str, &str)]) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt_rec = tx
                .prepare_cached("INSERT OR REPLACE INTO records (id, payload) VALUES (?1, ?2)")
                .map_err(|e| e.to_string())?;
            let mut stmt_del_fts = tx
                .prepare_cached("DELETE FROM records_fts WHERE id = ?1")
                .map_err(|e| e.to_string())?;
            let mut stmt_ins_fts = tx
                .prepare_cached(
                    "INSERT INTO records_fts (id, title, label, payload) VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(|e| e.to_string())?;

            for &(id, payload) in items {
                let (title, label) = Self::extract_fts_fields(payload);
                stmt_rec
                    .execute(rusqlite::params![id, payload])
                    .map_err(|e| e.to_string())?;
                stmt_del_fts
                    .execute(rusqlite::params![id])
                    .map_err(|e| e.to_string())?;
                stmt_ins_fts
                    .execute(rusqlite::params![id, title, label, payload])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    fn len(&self) -> usize {
        let conn = self.conn.lock();
        conn.query_row("SELECT COUNT(*) FROM records", [], |row| row.get::<_, i64>(0))
            .map(|n| n.max(0) as usize)
            .unwrap_or(0)
    }

    fn search(&self, query: &str, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let Some(fts_query) = Self::format_fts5_query(query) else {
            return Vec::new();
        };
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare_cached(
            "SELECT id FROM records_fts WHERE records_fts MATCH ?1 ORDER BY bm25(records_fts) LIMIT ?2",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map(rusqlite::params![fts_query, limit as i64], |row| {
            row.get::<_, String>(0)
        });
        match rows {
            Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn backend_name(&self) -> &'static str {
        "sqlite"
    }
}

/// Creates the default [`ColdRecordStore`] backend for an offloaded slug.
///
/// - When `sqlite-cold-store` is enabled, creates a temp-file-backed WAL+mmap+FTS5
///   [`SqliteColdStore`] in `std::env::temp_dir()` (never inside `knowledge-graphs/`),
///   falling back to `:memory:` if temp file creation fails.
/// - Otherwise, creates a zero-dependency [`InMemoryColdStore`].
pub fn create_default_cold_store(slug: &str) -> Arc<dyn ColdRecordStore> {
    #[cfg(feature = "sqlite-cold-store")]
    {
        if let Ok(store) = SqliteColdStore::open_temp(slug) {
            return Arc::new(store);
        }
        if let Ok(store) = SqliteColdStore::open_in_memory() {
            return Arc::new(store);
        }
        Arc::new(InMemoryColdStore::new())
    }
    #[cfg(not(feature = "sqlite-cold-store"))]
    {
        let _ = slug;
        Arc::new(InMemoryColdStore::new())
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
    fn in_memory_cold_store_get_put_len_and_search() {
        let mut store = InMemoryColdStore::new();
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
        assert_eq!(store.get_payload("missing"), None);
        assert_eq!(store.backend_name(), "in-memory");

        store.insert("node:1", r#"{"title":"Alpha","label":"Quantum Engine"}"#);
        store
            .put("node:2", r#"{"title":"Beta","label":"Graph Compiler"}"#)
            .unwrap();

        assert!(!store.is_empty());
        assert_eq!(store.len(), 2);
        assert_eq!(
            store.get("node:1"),
            Some(r#"{"title":"Alpha","label":"Quantum Engine"}"#.to_string())
        );
        assert_eq!(
            store.get_payload("node:2"),
            Some(r#"{"title":"Beta","label":"Graph Compiler"}"#.to_string())
        );
        assert_eq!(store.get_payload("node:3"), None);

        let hits = store.search("quantum", 10);
        assert_eq!(hits, vec!["node:1".to_string()]);
        assert!(store.search("nonexistent", 10).is_empty());
    }

    #[cfg(feature = "sqlite-cold-store")]
    #[test]
    fn sqlite_cold_store_file_backed_wal_mmap_fts5_and_crud() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("cold.sqlite");
        let store = SqliteColdStore::open(&db_path).expect("open file-backed sqlite cold store");

        assert_eq!(store.backend_name(), "sqlite");
        assert_eq!(
            store.journal_mode().unwrap().to_ascii_lowercase(),
            "wal"
        );
        assert_eq!(store.mmap_size().unwrap(), SqliteColdStore::MMAP_SIZE_BYTES);
        assert!(store.is_empty());

        store
            .put(
                "concept:alpha",
                r#"{"id":"concept:alpha","title":"Alpha System","label":"Distributed Graph","summary":"Zero-copy CSR traversal"}"#,
            )
            .unwrap();
        store
            .put(
                "concept:beta",
                r#"{"id":"concept:beta","title":"Beta Storage","label":"Cold Payload","summary":"SQLite FTS5 indexing"}"#,
            )
            .unwrap();

        assert_eq!(store.len(), 2);
        assert!(!store.is_empty());
        assert!(store
            .get("concept:alpha")
            .unwrap()
            .contains("Zero-copy CSR traversal"));
        assert_eq!(store.get_payload("missing"), None);

        // Overwrite existing record and ensure FTS5 & len stay consistent.
        store
            .put(
                "concept:alpha",
                r#"{"id":"concept:alpha","title":"Alpha System","label":"Updated Graph","summary":"Updated CSR traversal"}"#,
            )
            .unwrap();
        assert_eq!(store.len(), 2);
        assert!(store
            .get_payload("concept:alpha")
            .unwrap()
            .contains("Updated CSR traversal"));

        // FTS5 full-text search over title, label, and payload.
        let fts_hits = store.search("SQLite FTS5", 10);
        assert_eq!(fts_hits, vec!["concept:beta".to_string()]);

        let label_hits = store.search("Updated Graph", 10);
        assert_eq!(label_hits, vec!["concept:alpha".to_string()]);

        assert!(store.search("no_such_term_xyz", 10).is_empty());
    }

    #[cfg(feature = "sqlite-cold-store")]
    #[test]
    fn sqlite_cold_store_in_memory_and_batch_put() {
        let store = SqliteColdStore::open_in_memory().expect("open in-memory sqlite cold store");
        let items = vec![
            ("n:1", r#"{"label":"First Node","summary":"alpha"}"#),
            ("n:2", r#"{"label":"Second Node","summary":"beta"}"#),
            ("n:3", r#"{"label":"Third Node","summary":"gamma"}"#),
        ];
        store.put_batch(&items).unwrap();
        assert_eq!(store.len(), 3);
        assert!(store.get("n:2").unwrap().contains("Second Node"));
        assert_eq!(store.search("gamma", 5), vec!["n:3".to_string()]);
    }
}
