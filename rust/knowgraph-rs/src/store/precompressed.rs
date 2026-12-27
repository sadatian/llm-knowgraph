//! Pre-compressed immutable Bytes artifacts (raw + gzip + brotli) with RFC 9110 Accept-Encoding matching.

use bytes::Bytes;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;

#[derive(Debug, Clone)]
pub struct PrecompressedBytes {
    pub raw: Bytes,
    pub gz: Option<Bytes>,
    pub br: Option<Bytes>,
}

impl PrecompressedBytes {
    pub fn from_vec(raw: Vec<u8>, precompress: bool) -> Self {
        let (gz, br) = if precompress {
            (compress_gzip(&raw), compress_brotli(&raw))
        } else {
            (None, None)
        };
        Self {
            raw: Bytes::from(raw),
            gz,
            br,
        }
    }

    pub fn from_json(val: &serde_json::Value, precompress: bool) -> Self {
        let raw = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
        Self::from_vec(raw, precompress)
    }

    /// Select best pre-compressed representation with zero-copy Bytes::clone().
    pub fn select(&self, accept_encoding: &str) -> (Bytes, Option<&'static str>) {
        if accepts_encoding(accept_encoding, "br") {
            if let Some(ref b) = self.br {
                return (b.clone(), Some("br"));
            }
        }
        if accepts_encoding(accept_encoding, "gzip") {
            if let Some(ref g) = self.gz {
                return (g.clone(), Some("gzip"));
            }
        }
        (self.raw.clone(), None)
    }
}

fn compress_gzip(raw: &[u8]) -> Option<Bytes> {
    let mut enc = GzEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::new(6));
    enc.write_all(raw).ok()?;
    enc.finish().ok().map(Bytes::from)
}

fn compress_brotli(raw: &[u8]) -> Option<Bytes> {
    let mut out = Vec::with_capacity(raw.len() / 2);
    let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 5, 22);
    writer.write_all(raw).ok()?;
    drop(writer);
    Some(Bytes::from(out))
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
