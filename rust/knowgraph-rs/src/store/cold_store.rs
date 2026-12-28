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
    /// Packed neighbor node indices.
    pub neighbors: Vec<u32>,
    /// Interned external edge identifiers indexed by dense `u32` edge ID.
    pub edge_ids: Vec<String>,
    /// Parallel edge indices aligned with `neighbors` (empty when built via `from_edges`).
    pub neighbor_edges: Vec<u32>,
    /// True when `node_ids` is sorted and deduplicated, enabling `binary_search`.
    sorted_nodes: bool,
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
            edge_ids: Vec::new(),
            neighbor_edges: Vec::new(),
            sorted_nodes: false,
        }
    }

    /// Builds a dense undirected [`CsrTopology`] from node IDs and `(edge_id, src, dst)` tuples.
    ///
    /// Collects all `node_ids` plus any non-empty edge endpoints, sorts & deduplicates `node_ids`,
    /// and populates parallel `neighbor_edges` indices pointing into `edge_ids`. Self-loops are
    /// stored once on their incident node.
    pub fn from_undirected_edges(
        mut node_ids: Vec<String>,
        edges: &[(String, String, String)],
    ) -> Self {
        for (_, src, dst) in edges {
            if !src.is_empty() {
                node_ids.push(src.clone());
            }
            if !dst.is_empty() {
                node_ids.push(dst.clone());
            }
        }
        node_ids.sort();
        node_ids.dedup();

        let num_nodes = node_ids.len();
        let mut counts = vec![0u32; num_nodes];
        let mut edge_ids = Vec::with_capacity(edges.len());
        let mut resolved_edges: Vec<(u32, u32, u32)> = Vec::with_capacity(edges.len());

        for (eid, src, dst) in edges {
            if src.is_empty() || dst.is_empty() {
                continue;
            }
            let Ok(src_idx) = node_ids.binary_search(src) else {
                continue;
            };
            let Ok(dst_idx) = node_ids.binary_search(dst) else {
                continue;
            };
            let e_idx = edge_ids.len() as u32;
            edge_ids.push(eid.clone());
            counts[src_idx] += 1;
            if dst_idx != src_idx {
                counts[dst_idx] += 1;
            }
            resolved_edges.push((src_idx as u32, dst_idx as u32, e_idx));
        }

        let mut offsets = Vec::with_capacity(num_nodes + 1);
        let mut running = 0u32;
        offsets.push(0);
        for count in &counts {
            running += *count;
            offsets.push(running);
        }

        let mut neighbors = vec![0u32; running as usize];
        let mut neighbor_edges = vec![0u32; running as usize];
        let mut cursor = offsets[..num_nodes].to_vec();

        for (src_idx, dst_idx, e_idx) in resolved_edges {
            let s_pos = cursor[src_idx as usize] as usize;
            neighbors[s_pos] = dst_idx;
            neighbor_edges[s_pos] = e_idx;
            cursor[src_idx as usize] += 1;

            if dst_idx != src_idx {
                let d_pos = cursor[dst_idx as usize] as usize;
                neighbors[d_pos] = src_idx;
                neighbor_edges[d_pos] = e_idx;
                cursor[dst_idx as usize] += 1;
            }
        }

        Self {
            node_ids,
            offsets,
            neighbors,
            edge_ids,
            neighbor_edges,
            sorted_nodes: true,
        }
    }

    /// Returns the dense node index for `id`, using binary search when `node_ids` is sorted.
    pub fn node_index(&self, id: &str) -> Option<u32> {
        if self.sorted_nodes {
            self.node_ids
                .binary_search_by(|s| s.as_str().cmp(id))
                .ok()
                .map(|i| i as u32)
        } else {
            self.node_ids
                .iter()
                .position(|s| s == id)
                .map(|i| i as u32)
        }
    }

    /// Returns the external node ID for a dense `idx`.
    pub fn node_id(&self, idx: u32) -> Option<&str> {
        self.node_ids.get(idx as usize).map(String::as_str)
    }

    /// Returns the external edge ID for a dense `idx`.
    pub fn edge_id(&self, idx: u32) -> Option<&str> {
        self.edge_ids.get(idx as usize).map(String::as_str)
    }

    /// Iterates `(neighbor_node_idx, edge_idx)` pairs incident to `node_idx`.
    pub fn incident_entries(&self, node_idx: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        let idx = node_idx as usize;
        let (start, end) = if idx + 1 < self.offsets.len() {
            (self.offsets[idx] as usize, self.offsets[idx + 1] as usize)
        } else {
            (0, 0)
        };
        let nbrs = &self.neighbors[start..end];
        let eidxs = if self.neighbor_edges.len() == self.neighbors.len() {
            &self.neighbor_edges[start..end]
        } else {
            &[]
        };
        nbrs.iter()
            .copied()
            .enumerate()
            .map(move |(i, nbr)| (nbr, eidxs.get(i).copied().unwrap_or(u32::MAX)))
    }

    /// Returns the out-degree (or undirected degree) of `node_idx`, or `0` if out of range.
    pub fn degree(&self, node_idx: u32) -> usize {
        self.neighbors_of(node_idx).len()
    }

    /// Returns the neighbor slice for `node_idx`, or an empty slice if out of range.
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

    /// Searches stored records for `query` and returns up to `limit` `(record_id, rank)` pairs,
    /// where lower (more negative) rank indicates a better match (matching SQLite FTS5 `bm25()`).
    fn search_scored(&self, query: &str, limit: usize) -> Vec<(String, f64)> {
        self.search(query, limit)
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, -(1.0 / (i + 1) as f64)))
            .collect()
    }

    /// Returns up to `limit` stored record IDs in deterministic order.
    fn list_ids(&self, _limit: usize) -> Vec<String> {
        Vec::new()
    }

    /// Stores a batch of `(record_id, delta_state)` metadata entries alongside payloads.
    fn put_delta_states(&self, _items: &[(&str, &str)]) -> Result<(), String> {
        Ok(())
    }

    /// Retrieves the stored `delta_state` for `id`, if recorded.
    fn get_delta_state(&self, _id: &str) -> Option<String> {
        None
    }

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

    fn list_ids(&self, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let guard = self.records.read();
        let mut ids: Vec<String> = guard.keys().cloned().collect();
        ids.sort();
        ids.truncate(limit);
        ids
    }

    fn backend_name(&self) -> &'static str {
        "in-memory"
    }
}

/// Embedded SQLite implementation of [`ColdRecordStore`] with WAL journal mode,
/// 32 MB memory-mapped I/O, and FTS5 full-text search (`records_fts`).
#[cfg(feature = "sqlite-cold-store")]
pub struct SqliteColdStore {
    conn: Mutex<Option<rusqlite::Connection>>,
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
        // Explicitly close the SQLite Connection BEFORE unlinking .sqlite / -wal / -shm files.
        let conn_to_drop = self.conn.lock().take();
        drop(conn_to_drop);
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
    /// Target SQLite `mmap_size` (32 MiB, safe for 512 MiB containers).
    pub const MMAP_SIZE_BYTES: i64 = 33_554_432;

    #[cfg(unix)]
    fn enforce_unix_permissions(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }

    #[cfg(not(unix))]
    fn enforce_unix_permissions(_path: &Path, _mode: u32) {}

    fn cleanup_stale_pid_files(dir: &Path) {
        let current_pid = std::process::id();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // Expected pattern: <prefix>-<pid>-<seq>.sqlite[-(wal|shm)]
            let base = name
                .strip_suffix("-wal")
                .or_else(|| name.strip_suffix("-shm"))
                .unwrap_or(name);
            let Some(stem) = base.strip_suffix(".sqlite") else {
                continue;
            };
            let mut rev = stem.rsplit('-');
            let Some(_seq) = rev.next() else { continue };
            let Some(pid_str) = rev.next() else { continue };
            let Ok(pid) = pid_str.parse::<u32>() else {
                continue;
            };
            if pid == current_pid {
                continue;
            }
            #[cfg(target_os = "linux")]
            if Path::new(&format!("/proc/{pid}")).exists() {
                continue;
            }
            let _ = std::fs::remove_file(&path);
        }
    }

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
        Self::enforce_unix_permissions(path_ref, 0o600);
        Self::init_connection(&conn)?;
        Ok(Self {
            conn: Mutex::new(Some(conn)),
            temp_path: None,
        })
    }

    /// Opens an ephemeral in-memory (`:memory:`) [`SqliteColdStore`].
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = rusqlite::Connection::open_in_memory()
            .map_err(|e| format!("failed to open in-memory sqlite cold store: {e}"))?;
        Self::init_connection(&conn)?;
        Ok(Self {
            conn: Mutex::new(Some(conn)),
            temp_path: None,
        })
    }

    /// Opens a file-backed [`SqliteColdStore`] inside the OS temp directory
    /// (`std::env::temp_dir()`) with `0700`/`0600` Unix permissions that is
    /// automatically removed on drop.
    pub fn open_temp(prefix: &str) -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        static CLEANUP_ONCE: std::sync::Once = std::sync::Once::new();
        let safe_prefix: String = prefix
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let pid = std::process::id();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join("knowgraph-cold-store");
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create cold store temp dir: {e}"))?;
        Self::enforce_unix_permissions(&dir, 0o700);
        CLEANUP_ONCE.call_once(|| {
            Self::cleanup_stale_pid_files(&dir);
        });
        let path = dir.join(format!("{safe_prefix}-{pid}-{seq}.sqlite"));
        let mut store = Self::open(&path)?;
        store.temp_path = Some(path);
        Ok(store)
    }

    fn init_connection(conn: &rusqlite::Connection) -> Result<(), String> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA mmap_size = 33554432;
             CREATE TABLE IF NOT EXISTS records (
                 id TEXT PRIMARY KEY NOT NULL,
                 payload TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS record_meta (
                 id TEXT PRIMARY KEY NOT NULL,
                 delta_state TEXT NOT NULL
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
        let guard = self.conn.lock();
        let conn = guard.as_ref().ok_or_else(|| "cold store closed".to_string())?;
        conn.query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())
    }

    /// Returns the active SQLite `mmap_size` pragma value in bytes.
    pub fn mmap_size(&self) -> Result<i64, String> {
        let guard = self.conn.lock();
        let conn = guard.as_ref().ok_or_else(|| "cold store closed".to_string())?;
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
            .split(|c: char| !c.is_alphanumeric() && c != '_')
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
        let guard = self.conn.lock();
        let conn = guard.as_ref()?;
        conn.query_row(
            "SELECT payload FROM records WHERE id = ?1",
            rusqlite::params![id],
            |row| row.get::<_, String>(0),
        )
        .ok()
    }

    fn put(&self, id: &str, payload: &str) -> Result<(), String> {
        let (title, label) = Self::extract_fts_fields(payload);
        let mut guard = self.conn.lock();
        let conn = guard.as_mut().ok_or_else(|| "cold store closed".to_string())?;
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
        let mut guard = self.conn.lock();
        let conn = guard.as_mut().ok_or_else(|| "cold store closed".to_string())?;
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
        let guard = self.conn.lock();
        let Some(conn) = guard.as_ref() else {
            return 0;
        };
        conn.query_row("SELECT COUNT(*) FROM records", [], |row| row.get::<_, i64>(0))
            .map(|n| n.max(0) as usize)
            .unwrap_or(0)
    }

    fn search(&self, query: &str, limit: usize) -> Vec<String> {
        self.search_scored(query, limit)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    fn search_scored(&self, query: &str, limit: usize) -> Vec<(String, f64)> {
        if limit == 0 {
            return Vec::new();
        }
        let Some(fts_query) = Self::format_fts5_query(query) else {
            return Vec::new();
        };
        let guard = self.conn.lock();
        let Some(conn) = guard.as_ref() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare_cached(
            "SELECT id, bm25(records_fts) FROM records_fts WHERE records_fts MATCH ?1 ORDER BY bm25(records_fts) LIMIT ?2",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map(rusqlite::params![fts_query, limit as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
        });
        match rows {
            Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn list_ids(&self, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let guard = self.conn.lock();
        let Some(conn) = guard.as_ref() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare_cached("SELECT id FROM records ORDER BY id LIMIT ?1")
        else {
            return Vec::new();
        };
        let rows = stmt.query_map(rusqlite::params![limit as i64], |row| {
            row.get::<_, String>(0)
        });
        match rows {
            Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn put_delta_states(&self, items: &[(&str, &str)]) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        let mut guard = self.conn.lock();
        let conn = guard.as_mut().ok_or_else(|| "cold store closed".to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO record_meta (id, delta_state) VALUES (?1, ?2)",
                )
                .map_err(|e| e.to_string())?;
            for &(id, delta_state) in items {
                stmt.execute(rusqlite::params![id, delta_state])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    fn get_delta_state(&self, id: &str) -> Option<String> {
        let guard = self.conn.lock();
        let conn = guard.as_ref()?;
        conn.query_row(
            "SELECT delta_state FROM record_meta WHERE id = ?1",
            rusqlite::params![id],
            |row| row.get::<_, String>(0),
        )
        .ok()
    }

    fn backend_name(&self) -> &'static str {
        "sqlite"
    }
}

/// Creates the default [`ColdRecordStore`] backend for an offloaded slug when
/// `sqlite-cold-store` is compiled in.
///
/// - When `sqlite-cold-store` is enabled, creates a temp-file-backed WAL+mmap+FTS5
///   [`SqliteColdStore`] in `std::env::temp_dir()` (never inside `knowledge-graphs/`),
///   falling back to `:memory:` if temp file creation fails.
/// - When `sqlite-cold-store` is disabled (`--no-default-features`), returns `None`
///   to avoid `InMemoryColdStore` heap duplication and per-read JSON reparsing.
pub fn create_default_cold_store(slug: &str) -> Option<Arc<dyn ColdRecordStore>> {
    #[cfg(feature = "sqlite-cold-store")]
    {
        if let Ok(store) = SqliteColdStore::open_temp(slug) {
            return Some(Arc::new(store));
        }
        if let Ok(store) = SqliteColdStore::open_in_memory() {
            return Some(Arc::new(store));
        }
        None
    }
    #[cfg(not(feature = "sqlite-cold-store"))]
    {
        let _ = slug;
        None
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

    #[cfg(all(feature = "sqlite-cold-store", unix))]
    #[test]
    fn sqlite_cold_store_temp_enforces_unix_permissions_and_32mib_mmap() {
        use std::os::unix::fs::PermissionsExt;

        assert_eq!(SqliteColdStore::MMAP_SIZE_BYTES, 33_554_432);
        let store = SqliteColdStore::open_temp("perm-check").expect("open_temp succeeds");
        assert_eq!(store.mmap_size().unwrap(), 33_554_432);

        let db_path = store.temp_path.as_ref().expect("temp_path set").clone();
        let dir_path = db_path.parent().unwrap();
        let dir_mode = std::fs::metadata(dir_path).unwrap().permissions().mode() & 0o777;
        let file_mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "cold store temp dir must be 0700");
        assert_eq!(file_mode, 0o600, "cold store sqlite file must be 0600");

        drop(store);
        assert!(
            !db_path.exists(),
            "temp sqlite file must be unlinked cleanly after Connection drop"
        );
    }

    #[test]
    fn csr_topology_from_undirected_edges_handles_lookup_and_self_loops() {
        let node_ids = vec!["node:c".to_string(), "node:a".to_string()];
        let edges = vec![
            (
                "edge:ab".to_string(),
                "node:a".to_string(),
                "node:b".to_string(),
            ),
            (
                "edge:aa".to_string(),
                "node:a".to_string(),
                "node:a".to_string(),
            ),
            ("edge:skip".to_string(), String::new(), "node:c".to_string()),
        ];
        let topo = CsrTopology::from_undirected_edges(node_ids, &edges);
        assert_eq!(topo.node_ids, vec!["node:a", "node:b", "node:c"]);

        let ia = topo.node_index("node:a").unwrap();
        let ib = topo.node_index("node:b").unwrap();
        let ic = topo.node_index("node:c").unwrap();
        assert_eq!(topo.node_index("missing"), None);
        assert_eq!(topo.node_id(ib), Some("node:b"));
        assert_eq!(topo.edge_id(0), Some("edge:ab"));
        assert_eq!(topo.edge_id(1), Some("edge:aa"));
        assert_eq!(topo.degree(ia), 2); // ab + single self-loop aa
        assert_eq!(topo.degree(ib), 1);
        assert_eq!(topo.degree(ic), 0);

        let inc_a: Vec<(&str, &str)> = topo
            .incident_entries(ia)
            .map(|(n, e)| (topo.node_id(n).unwrap(), topo.edge_id(e).unwrap()))
            .collect();
        assert_eq!(inc_a, vec![("node:b", "edge:ab"), ("node:a", "edge:aa")]);
    }

    #[cfg(feature = "sqlite-cold-store")]
    #[test]
    fn sqlite_cold_store_search_scored_list_ids_delta_states_and_punctuation() {
        let store = SqliteColdStore::open_in_memory().expect("open in-memory sqlite");
        let items = vec![
            (
                "concept:a",
                r#"{"record_type":"node","id":"concept:a","label":"Alpha-One","summary":"foo-bar quantum"}"#,
            ),
            (
                "concept:b",
                r#"{"record_type":"node","id":"concept:b","label":"Beta Two","summary":"delta payload"}"#,
            ),
        ];
        store.put_batch(&items).unwrap();
        store
            .put_delta_states(&[("concept:a", "base"), ("concept:b", "added")])
            .unwrap();

        assert_eq!(store.list_ids(10), vec!["concept:a", "concept:b"]);
        assert_eq!(store.list_ids(1), vec!["concept:a"]);
        assert_eq!(store.list_ids(0), Vec::<String>::new());

        assert_eq!(store.get_delta_state("concept:a").as_deref(), Some("base"));
        assert_eq!(store.get_delta_state("concept:b").as_deref(), Some("added"));
        assert_eq!(store.get_delta_state("missing"), None);

        let scored = store.search_scored("quantum", 10);
        assert_eq!(scored.len(), 1);
        assert_eq!(scored[0].0, "concept:a");
        assert!(scored[0].1 <= 0.0, "FTS5 bm25() score must be <= 0.0");

        // Queries with colons, quotes, and hyphens must never produce FTS5 syntax errors.
        assert_eq!(store.search("concept:a", 10), vec!["concept:a".to_string()]);
        assert_eq!(store.search("\"foo-bar\"", 10), vec!["concept:a".to_string()]);
        assert!(store.search(":::---\"\"*", 10).is_empty());
    }
}
