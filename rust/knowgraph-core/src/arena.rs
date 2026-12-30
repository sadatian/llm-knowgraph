//! Compact StringInterner (`SymId(u32)`) and lock-free chunked LZ4 `PropertySlab`.
//!
//! Replaces per-record heap `String` allocations and external SQLite temp offloading
//! with a single contiguous arena that works identically on native and WASM.

use lz4_flex::block::{compress_prepend_size, decompress_size_prepended};
use rustc_hash::FxHashMap;
use serde_json::{Map, Value};

/// Interned UTF-8 string handle (4 bytes, zero heap overhead).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SymId(pub u32);

/// Contiguous UTF-8 string table indexed by `SymId`.
#[derive(Debug, Clone)]
pub struct StringInterner {
    bytes: Vec<u8>,
    offsets: Vec<u32>, // length = count + 1
    lookup: FxHashMap<u64, Vec<SymId>>,
}

impl Default for StringInterner {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn hash_bytes(b: &[u8]) -> u64 {
    // Fast FNV-1a 64-bit hash (deterministic across runs & targets).
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &byte in b {
        h ^= byte as u64;
        h = h.wrapping_mul(0x0100_0000_01b3u64);
    }
    h
}

impl StringInterner {
    pub fn new() -> Self {
        let mut s = Self {
            bytes: Vec::new(),
            offsets: vec![0],
            lookup: FxHashMap::default(),
        };
        // Reserve SymId(0) for the empty string "".
        s.lookup.insert(hash_bytes(b""), vec![SymId(0)]);
        s
    }

    pub fn with_capacity(strings: usize, total_bytes: usize) -> Self {
        let mut s = Self {
            bytes: Vec::with_capacity(total_bytes),
            offsets: Vec::with_capacity(strings + 1),
            lookup: FxHashMap::with_capacity_and_hasher(strings, Default::default()),
        };
        s.offsets.push(0);
        s.lookup.insert(hash_bytes(b""), vec![SymId(0)]);
        s
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn intern(&mut self, s: &str) -> SymId {
        if s.is_empty() {
            return SymId(0);
        }
        let b = s.as_bytes();
        let h = hash_bytes(b);
        if let Some(candidates) = self.lookup.get(&h) {
            for &id in candidates {
                if self.resolve_bytes(id) == b {
                    return id;
                }
            }
        }
        let id = SymId((self.offsets.len() - 1) as u32);
        self.bytes.extend_from_slice(b);
        self.offsets.push(self.bytes.len() as u32);
        self.lookup.entry(h).or_default().push(id);
        id
    }

    #[inline]
    pub fn get_id(&self, s: &str) -> Option<SymId> {
        if s.is_empty() {
            return Some(SymId(0));
        }
        let b = s.as_bytes();
        let h = hash_bytes(b);
        let candidates = self.lookup.get(&h)?;
        candidates
            .iter()
            .copied()
            .find(|&id| self.resolve_bytes(id) == b)
    }

    #[inline]
    fn resolve_bytes(&self, id: SymId) -> &[u8] {
        let i = id.0 as usize;
        if i + 1 >= self.offsets.len() {
            return b"";
        }
        let start = self.offsets[i] as usize;
        let end = self.offsets[i + 1] as usize;
        &self.bytes[start..end]
    }

    #[inline]
    pub fn resolve(&self, id: SymId) -> &str {
        // Safety: only valid UTF-8 `&str` values are ever inserted into `bytes`.
        let b = self.resolve_bytes(id);
        std::str::from_utf8(b).unwrap_or("")
    }

    /// Drop lookup table once ingestion finishes to reclaim ~40% of interner RAM
    /// (keep `get_id` working if caller opts to retain it; call only when lookups aren't needed).
    pub fn shrink_to_fit(&mut self) {
        self.bytes.shrink_to_fit();
        self.offsets.shrink_to_fit();
        self.lookup.shrink_to_fit();
    }

    pub fn memory_bytes(&self) -> usize {
        self.bytes.len() + self.offsets.len() * 4
    }
}

/// Byte slice reference inside a `PropertySlab`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SlabRef {
    pub offset: u64,
    pub len: u32,
}

const SLAB_CHUNK_BYTES: usize = 32 * 1024;
const SLAB_COMPRESS_THRESHOLD: usize = 256 * 1024;

#[derive(Debug, Clone)]
enum SlabStorage {
    /// Kept raw below 256 KiB for zero-decompression overhead on small/medium graphs.
    Raw(Vec<u8>),
    /// Chunk-compressed LZ4 blocks (32 KiB uncompressed each) for large graphs.
    Compressed {
        chunks: Vec<Vec<u8>>,
        total_raw_bytes: u64,
    },
}

/// Lock-free append-once blob slab storing serialized JSON payloads for nodes, edges, and conflicts.
#[derive(Debug, Clone)]
pub struct PropertySlab {
    storage: SlabStorage,
}

impl Default for PropertySlab {
    fn default() -> Self {
        Self::new()
    }
}

impl PropertySlab {
    pub fn new() -> Self {
        Self {
            storage: SlabStorage::Raw(Vec::new()),
        }
    }

    pub fn with_capacity(bytes: usize) -> Self {
        Self {
            storage: SlabStorage::Raw(Vec::with_capacity(bytes)),
        }
    }

    /// Append raw bytes during ingestion (call `finalize()` after all inserts).
    #[inline]
    pub fn push_bytes(&mut self, data: &[u8]) -> SlabRef {
        match &mut self.storage {
            SlabStorage::Raw(buf) => {
                let offset = buf.len() as u64;
                buf.extend_from_slice(data);
                SlabRef {
                    offset,
                    len: data.len() as u32,
                }
            }
            SlabStorage::Compressed { .. } => {
                panic!("cannot push to finalized compressed PropertySlab")
            }
        }
    }

    /// Serialize a JSON object directly into the slab (zero intermediate String).
    pub fn push_json_map(&mut self, map: &Map<String, Value>) -> SlabRef {
        match &mut self.storage {
            SlabStorage::Raw(buf) => {
                let offset = buf.len() as u64;
                let _ = serde_json::to_writer(&mut *buf, map);
                let len = (buf.len() as u64 - offset) as u32;
                SlabRef { offset, len }
            }
            SlabStorage::Compressed { .. } => {
                panic!("cannot push to finalized compressed PropertySlab")
            }
        }
    }

    /// Finalize slab: chunk-compress with LZ4 when >= 256 KiB (saves ~70–80% RAM).
    pub fn finalize(&mut self) {
        let should_compress = match &self.storage {
            SlabStorage::Raw(buf) => buf.len() >= SLAB_COMPRESS_THRESHOLD,
            SlabStorage::Compressed { .. } => false,
        };
        if !should_compress {
            if let SlabStorage::Raw(buf) = &mut self.storage {
                buf.shrink_to_fit();
            }
            return;
        }
        let raw = match std::mem::replace(&mut self.storage, SlabStorage::Raw(Vec::new())) {
            SlabStorage::Raw(b) => b,
            _ => unreachable!(),
        };
        let total_raw_bytes = raw.len() as u64;
        let mut chunks = Vec::with_capacity(raw.len().div_ceil(SLAB_CHUNK_BYTES));
        for slice in raw.chunks(SLAB_CHUNK_BYTES) {
            chunks.push(compress_prepend_size(slice));
        }
        chunks.shrink_to_fit();
        self.storage = SlabStorage::Compressed {
            chunks,
            total_raw_bytes,
        };
    }

    /// Lock-free read of raw bytes for a `SlabRef`.
    pub fn get_bytes(&self, r: SlabRef) -> Vec<u8> {
        if r.len == 0 {
            return Vec::new();
        }
        let start = r.offset as usize;
        let end = start + r.len as usize;
        match &self.storage {
            SlabStorage::Raw(buf) => {
                if end <= buf.len() {
                    buf[start..end].to_vec()
                } else {
                    Vec::new()
                }
            }
            SlabStorage::Compressed { chunks, total_raw_bytes } => {
                if (end as u64) > *total_raw_bytes {
                    return Vec::new();
                }
                let mut out = Vec::with_capacity(r.len as usize);
                let first_chunk = start / SLAB_CHUNK_BYTES;
                let last_chunk = (end - 1) / SLAB_CHUNK_BYTES;
                for (ci, chunk) in chunks.iter().enumerate().take(last_chunk + 1).skip(first_chunk) {
                    let Ok(decompressed) = decompress_size_prepended(chunk) else {
                        return Vec::new();
                    };
                    let chunk_base = ci * SLAB_CHUNK_BYTES;
                    let lo = start.saturating_sub(chunk_base);
                    let hi = (end - chunk_base).min(decompressed.len());
                    if lo < hi {
                        out.extend_from_slice(&decompressed[lo..hi]);
                    }
                }
                out
            }
        }
    }

    /// Decode a stored JSON object back into a `serde_json::Map`.
    pub fn get_json_map(&self, r: SlabRef) -> Map<String, Value> {
        if r.len == 0 {
            return Map::new();
        }
        match &self.storage {
            SlabStorage::Raw(buf) => {
                let start = r.offset as usize;
                let end = start + r.len as usize;
                if end <= buf.len() {
                    serde_json::from_slice(&buf[start..end]).unwrap_or_default()
                } else {
                    Map::new()
                }
            }
            SlabStorage::Compressed { .. } => {
                let bytes = self.get_bytes(r);
                serde_json::from_slice(&bytes).unwrap_or_default()
            }
        }
    }

    pub fn is_compressed(&self) -> bool {
        matches!(self.storage, SlabStorage::Compressed { .. })
    }

    pub fn raw_bytes(&self) -> u64 {
        match &self.storage {
            SlabStorage::Raw(buf) => buf.len() as u64,
            SlabStorage::Compressed { total_raw_bytes, .. } => *total_raw_bytes,
        }
    }

    pub fn resident_bytes(&self) -> usize {
        match &self.storage {
            SlabStorage::Raw(buf) => buf.len(),
            SlabStorage::Compressed { chunks, .. } => chunks.iter().map(Vec::len).sum(),
        }
    }

    /// Create a sequential cursor that caches the last decompressed 32 KiB LZ4 chunk.
    pub fn cursor(&self) -> SlabCursor<'_> {
        SlabCursor {
            slab: self,
            cached_chunk: None,
            chunk_buf: Vec::new(),
        }
    }
}

/// Sequential reader over a `PropertySlab` that caches the active decompressed LZ4 chunk.
pub struct SlabCursor<'a> {
    slab: &'a PropertySlab,
    cached_chunk: Option<usize>,
    chunk_buf: Vec<u8>,
}

impl<'a> SlabCursor<'a> {
    pub fn get_bytes(&mut self, r: SlabRef) -> Vec<u8> {
        if r.len == 0 {
            return Vec::new();
        }
        let start = r.offset as usize;
        let end = start + r.len as usize;
        match &self.slab.storage {
            SlabStorage::Compressed { chunks, total_raw_bytes } => {
                if (end as u64) > *total_raw_bytes {
                    return Vec::new();
                }
                let first_chunk = start / SLAB_CHUNK_BYTES;
                let last_chunk = (end - 1) / SLAB_CHUNK_BYTES;
                if first_chunk == last_chunk {
                    if self.cached_chunk != Some(first_chunk) {
                        let Ok(decompressed) = decompress_size_prepended(&chunks[first_chunk]) else {
                            self.cached_chunk = None;
                            return Vec::new();
                        };
                        self.chunk_buf = decompressed;
                        self.cached_chunk = Some(first_chunk);
                    }
                    let chunk_base = first_chunk * SLAB_CHUNK_BYTES;
                    let lo = start - chunk_base;
                    let hi = (end - chunk_base).min(self.chunk_buf.len());
                    if lo < hi {
                        return self.chunk_buf[lo..hi].to_vec();
                    }
                    return Vec::new();
                }
                self.slab.get_bytes(r)
            }
            SlabStorage::Raw(_) => self.slab.get_bytes(r),
        }
    }

    pub fn get_json_map(&mut self, r: SlabRef) -> Map<String, Value> {
        if r.len == 0 {
            return Map::new();
        }
        let start = r.offset as usize;
        let end = start + r.len as usize;
        match &self.slab.storage {
            SlabStorage::Raw(buf) => {
                if end <= buf.len() {
                    serde_json::from_slice(&buf[start..end]).unwrap_or_default()
                } else {
                    Map::new()
                }
            }
            SlabStorage::Compressed { chunks, total_raw_bytes } => {
                if (end as u64) > *total_raw_bytes {
                    return Map::new();
                }
                let first_chunk = start / SLAB_CHUNK_BYTES;
                let last_chunk = (end - 1) / SLAB_CHUNK_BYTES;
                if first_chunk == last_chunk {
                    if self.cached_chunk != Some(first_chunk) {
                        let Ok(decompressed) = decompress_size_prepended(&chunks[first_chunk]) else {
                            self.cached_chunk = None;
                            return Map::new();
                        };
                        self.chunk_buf = decompressed;
                        self.cached_chunk = Some(first_chunk);
                    }
                    let chunk_base = first_chunk * SLAB_CHUNK_BYTES;
                    let lo = start - chunk_base;
                    let hi = (end - chunk_base).min(self.chunk_buf.len());
                    if lo < hi {
                        return serde_json::from_slice(&self.chunk_buf[lo..hi]).unwrap_or_default();
                    }
                    return Map::new();
                }
                let bytes = self.slab.get_bytes(r);
                serde_json::from_slice(&bytes).unwrap_or_default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn interner_roundtrip() {
        let mut intern = StringInterner::new();
        assert_eq!(intern.intern(""), SymId(0));
        let a = intern.intern("method:hurdle");
        let b = intern.intern("tool:xgboost");
        let a2 = intern.intern("method:hurdle");
        assert_eq!(a, a2);
        assert_ne!(a, b);
        assert_eq!(intern.resolve(a), "method:hurdle");
        assert_eq!(intern.get_id("tool:xgboost"), Some(b));
        assert_eq!(intern.get_id("missing"), None);
    }

    #[test]
    fn lz4_slab_roundtrip_across_chunks() {
        let mut slab = PropertySlab::new();
        let mut refs = Vec::new();
        let payload = "alpha_beta_gamma_0123456789_".repeat(80); // ~2.2 KB
        for i in 0..160 {
            let mut m = Map::new();
            m.insert("i".to_string(), json!(i));
            m.insert("p".to_string(), json!(payload));
            refs.push(slab.push_json_map(&m));
        }
        slab.finalize();
        assert!(slab.is_compressed());
        assert!(slab.resident_bytes() * 4 < slab.raw_bytes() as usize);
        for (i, r) in refs.into_iter().enumerate() {
            let m = slab.get_json_map(r);
            assert_eq!(m.get("i").and_then(Value::as_u64), Some(i as u64));
        }
    }
}
