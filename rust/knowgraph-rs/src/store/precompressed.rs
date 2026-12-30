//! Pre-compressed immutable Bytes artifacts (raw + gzip) with RFC 9110 Accept-Encoding matching.

use bytes::Bytes;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;

#[derive(Debug, Clone)]
pub struct PrecompressedBytes {
    pub raw: Bytes,
    pub gz: Option<Bytes>,
}

impl PrecompressedBytes {
    pub fn from_vec(raw: Vec<u8>, precompress: bool) -> Self {
        let gz = if precompress {
            compress_gzip(&raw)
        } else {
            None
        };
        Self {
            raw: Bytes::from(raw),
            gz,
        }
    }

    pub fn from_json(val: &serde_json::Value, precompress: bool) -> Self {
        let raw = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
        Self::from_vec(raw, precompress)
    }

    /// Select best pre-compressed representation with zero-copy Bytes::clone().
    pub fn select(&self, accept_encoding: &str) -> (Bytes, Option<&'static str>) {
        if accepts_encoding(accept_encoding, "gzip") {
            if let Some(ref g) = self.gz {
                return (g.clone(), Some("gzip"));
            }
        }
        (self.raw.clone(), None)
    }

    pub fn raw_len(&self) -> usize {
        self.raw.len()
    }
}

fn compress_gzip(raw: &[u8]) -> Option<Bytes> {
    let mut enc = GzEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::new(6));
    enc.write_all(raw).ok()?;
    enc.finish().ok().map(Bytes::from)
}

/// Parse HTTP Accept-Encoding header respecting q=0 exclusions.
pub fn accepts_encoding(accept_encoding: &str, encoding: &str) -> bool {
    if accept_encoding.is_empty() {
        return false;
    }
    let target = encoding.to_ascii_lowercase();
    for part in accept_encoding.split(',') {
        let mut pieces = part.split(';').map(str::trim).filter(|s| !s.is_empty());
        let Some(name) = pieces.next() else { continue };
        if !name.eq_ignore_ascii_case(&target) {
            continue;
        }
        let mut q = 1.0_f32;
        for param in pieces {
            if let Some(val) = param.strip_prefix("q=").or_else(|| param.strip_prefix("Q=")) {
                q = val.parse::<f32>().unwrap_or(0.0);
            }
        }
        return q > 0.0;
    }
    false
}
