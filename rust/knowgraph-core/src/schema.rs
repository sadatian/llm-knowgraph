//! Schema v2.0.0 types, enums, zero-allocation ASCII/Gregorian/ISO validators, and visual palette.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub const SCHEMA_VERSION: &str = "2.0.0";

pub const DEFAULT_NODE_TYPES: &[&str] = &[
    "person",
    "org",
    "concept",
    "method",
    "tool",
    "dataset",
    "compound",
    "source",
    "event",
    "location",
    "claim",
];

pub const DEFAULT_DIRECTED_EDGE_TYPES: &[&str] = &[
    "uses",
    "supports",
    "failed_because",
    "supersedes",
    "part_of",
    "produced_by",
    "causes",
    "applies_to",
];

pub const DEFAULT_SYMMETRIC_EDGE_TYPES: &[&str] = &[
    "contradicts",
    "analogous_to",
    "isomorphic_to", // legacy alias accepted on read
    "related_to",
    "interacts_with",
    "alternative_to",
    "same_as_candidate",
];

pub const DEFAULT_ALLOWED_STATUSES: &[&str] = &["active", "superseded", "retracted", "disputed"];
pub const DEFAULT_ALLOWED_CONFLICT_STATUSES: &[&str] = &["open", "resolved", "dismissed"];
pub const DEFAULT_ALLOWED_CONFLICT_KINDS: &[&str] = &[
    "contradiction",
    "entity_ambiguity",
    "legacy_delta_collision",
    "delta_collision",
];
pub const DEFAULT_ALLOWED_POLARITY: &[&str] = &["asserted", "refuted"];
pub const DEFAULT_EVIDENCE_TIERS: &[&str] = &[
    "primary_empirical",
    "tool_output",
    "secondary_consensus",
    "inference",
    "user_assertion",
];
pub const DEFAULT_ALLOWED_MIMES: &[&str] = &[
    "application/json",
    "application/x-ndjson",
    "application/jsonl",
];

pub const DEFAULT_CHAR_CAP_META_SUMMARY: usize = 280;
pub const DEFAULT_CHAR_CAP_NODE_SUMMARY: usize = 180;
pub const DEFAULT_CHAR_CAP_PROPERTY_STRING: usize = 240;
pub const DEFAULT_CHAR_CAP_CONFLICT_NOTE: usize = 240;

pub const DEFAULT_SOFT_MAX_RECORDS: usize = 350;
pub const DEFAULT_SOFT_MAX_BYTES: usize = 153_600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum RecordStatus {
    Active = 0,
    Disputed = 1,
    Superseded = 2,
    Retracted = 3,
}

impl RecordStatus {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "active" => Some(Self::Active),
            "disputed" => Some(Self::Disputed),
            "superseded" => Some(Self::Superseded),
            "retracted" => Some(Self::Retracted),
            _ => None,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Disputed,
            2 => Self::Superseded,
            3 => Self::Retracted,
            _ => Self::Active,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disputed => "disputed",
            Self::Superseded => "superseded",
            Self::Retracted => "retracted",
        }
    }

    pub fn is_inactive(self) -> bool {
        matches!(self, Self::Superseded | Self::Retracted)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Polarity {
    Asserted = 0,
    Refuted = 1,
}

impl Polarity {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "asserted" => Some(Self::Asserted),
            "refuted" => Some(Self::Refuted),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asserted => "asserted",
            Self::Refuted => "refuted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EvidenceTier {
    PrimaryEmpirical = 0,
    ToolOutput = 1,
    SecondaryConsensus = 2,
    Inference = 3,
    UserAssertion = 4,
    Unknown = 5,
}

impl EvidenceTier {
    pub fn parse(s: &str) -> Self {
        match s {
            "primary_empirical" => Self::PrimaryEmpirical,
            "tool_output" => Self::ToolOutput,
            "secondary_consensus" => Self::SecondaryConsensus,
            "inference" => Self::Inference,
            "user_assertion" => Self::UserAssertion,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrimaryEmpirical => "primary_empirical",
            Self::ToolOutput => "tool_output",
            Self::SecondaryConsensus => "secondary_consensus",
            Self::Inference => "inference",
            Self::UserAssertion => "user_assertion",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ConflictStatus {
    Open = 0,
    Resolved = 1,
    Dismissed = 2,
}

impl ConflictStatus {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "open" => Some(Self::Open),
            "resolved" => Some(Self::Resolved),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
            Self::Dismissed => "dismissed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ConflictKind {
    Contradiction = 0,
    EntityAmbiguity = 1,
    LegacyDeltaCollision = 2,
    Other = 3,
}

impl ConflictKind {
    pub fn parse(s: &str) -> Self {
        match s {
            "contradiction" => Self::Contradiction,
            "entity_ambiguity" => Self::EntityAmbiguity,
            "legacy_delta_collision" | "delta_collision" => Self::LegacyDeltaCollision,
            _ => Self::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Contradiction => "contradiction",
            Self::EntityAmbiguity => "entity_ambiguity",
            Self::LegacyDeltaCollision => "legacy_delta_collision",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Directionality {
    Directed = 0,
    Symmetric = 1,
}

/// Normalize legacy predicate aliases to canonical v5 names.
#[inline]
pub fn normalize_predicate(rel: &str) -> &str {
    if rel == "isomorphic_to" {
        "analogous_to"
    } else {
        rel
    }
}

pub fn default_edge_types() -> HashSet<String> {
    DEFAULT_DIRECTED_EDGE_TYPES
        .iter()
        .chain(DEFAULT_SYMMETRIC_EDGE_TYPES.iter())
        .map(|s| (*s).to_string())
        .collect()
}

pub fn default_symmetric_edge_types() -> HashSet<String> {
    DEFAULT_SYMMETRIC_EDGE_TYPES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

pub fn symmetric_rels_from_schema(schema: Option<&Map<String, Value>>) -> HashSet<String> {
    let Some(s) = schema else {
        return default_symmetric_edge_types();
    };
    let Some(Value::Object(edge_dir)) = s.get("edge_directionality") else {
        return default_symmetric_edge_types();
    };
    let mut set: HashSet<String> = edge_dir
        .iter()
        .filter_map(|(rel, spec)| {
            if spec.get("dir").and_then(Value::as_str) == Some("symmetric") {
                Some(rel.clone())
            } else {
                None
            }
        })
        .collect();
    // Always treat analogous_to and legacy isomorphic_to as symmetric.
    if set.contains("isomorphic_to") {
        set.insert("analogous_to".to_string());
    }
    if set.contains("analogous_to") {
        set.insert("isomorphic_to".to_string());
    }
    set
}

/// File metadata for hierarchical fingerprinting.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileStat {
    pub relpath: String,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub checksum: Option<String>,
    pub mime_type: String,
    pub file_id: Option<String>,
    pub duplicate_count: usize,
}

impl FileStat {
    pub fn fingerprint_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            self.relpath,
            self.size_bytes,
            self.mtime_ns,
            self.checksum.as_deref().unwrap_or(""),
            self.mime_type,
            self.duplicate_count
        )
    }
}

// --- Zero-allocation ASCII / Calendar / ISO-8601 validators ---

#[inline]
fn is_lower_alnum(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

#[inline]
fn is_lower_alnum_underscore(b: u8) -> bool {
    is_lower_alnum(b) || b == b'_'
}

#[inline]
fn is_lower_alpha(b: u8) -> bool {
    b.is_ascii_lowercase()
}

#[inline]
fn is_digit(b: u8) -> bool {
    b.is_ascii_digit()
}

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Valid graph partition ID: `^[A-Za-z0-9][A-Za-z0-9_-]*$`
pub fn is_valid_graph_id(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !b[0].is_ascii_alphanumeric() {
        return false;
    }
    b[1..]
        .iter()
        .all(|&c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

/// Valid node ID: `^[a-z][a-z0-9_]*:[a-z0-9][a-z0-9_]*$`
pub fn is_valid_node_id(s: &str) -> bool {
    let Some((prefix, rest)) = s.split_once(':') else {
        return false;
    };
    if rest.contains(':') {
        return false;
    }
    let pb = prefix.as_bytes();
    let rb = rest.as_bytes();
    if pb.is_empty() || !is_lower_alpha(pb[0]) || !pb[1..].iter().all(|&c| is_lower_alnum_underscore(c))
    {
        return false;
    }
    if rb.is_empty() || !is_lower_alnum(rb[0]) || !rb[1..].iter().all(|&c| is_lower_alnum_underscore(c))
    {
        return false;
    }
    true
}

/// Valid conflict ID: `^conflict:[a-z0-9][a-z0-9_]*$`
pub fn is_valid_conflict_id(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("conflict:") else {
        return false;
    };
    let rb = rest.as_bytes();
    !rb.is_empty() && is_lower_alnum(rb[0]) && rb[1..].iter().all(|&c| is_lower_alnum_underscore(c))
}

/// Valid edge ID: `^edge:<src>__<rel>__<dst>__<YYYY-MM-DD>(_<digits>)?$`
pub fn is_valid_edge_id(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("edge:") else {
        return false;
    };
    // Strip optional parallel suffix `_<digits>` only at the very end after the date.
    let mut parts: Vec<&str> = rest.split("__").collect();
    if parts.len() < 4 {
        return false;
    }
    let last = parts.pop().unwrap();
    let date_part = if last.len() >= 10 && last.as_bytes().get(10) == Some(&b'_') {
        let suffix = &last[11..];
        if suffix.is_empty() || !suffix.bytes().all(is_digit) {
            return false;
        }
        &last[..10]
    } else {
        last
    };
    if !is_valid_gregorian_date(date_part) {
        return false;
    }
    parts.iter().all(|p| !p.is_empty())
}

/// Valid cross-graph reference: `^xref:<graph_id>:<node_type>:<node_slug>$`
pub fn is_valid_xref(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("xref:") else {
        return false;
    };
    let Some((graph_id, node_id)) = rest.split_once(':') else {
        return false;
    };
    let gb = graph_id.as_bytes();
    if gb.is_empty()
        || !is_lower_alnum(gb[0])
        || !gb[1..]
            .iter()
            .all(|&c| is_lower_alnum_underscore(c) || c == b'-')
    {
        return false;
    }
    is_valid_node_id(node_id)
}

/// Parses a legacy delta filename `<graph_id>__<YYYYMMDDTHHMMSSZ>__<actor>.jsonl`.
pub fn parse_delta_filename(fname: &str) -> Option<(&str, &str, &str)> {
    let stem = fname.strip_suffix(".jsonl")?;
    let (graph_id, rest) = stem.split_once("__")?;
    let (ts, actor) = rest.split_once("__")?;
    let gb = graph_id.as_bytes();
    if gb.is_empty()
        || !is_lower_alnum(gb[0])
        || !gb[1..]
            .iter()
            .all(|&c| is_lower_alnum_underscore(c) || c == b'-')
    {
        return None;
    }
    if ts.len() != 16
        || ts.as_bytes()[8] != b'T'
        || ts.as_bytes()[15] != b'Z'
        || !ts[..8].bytes().all(is_digit)
        || !ts[9..15].bytes().all(is_digit)
    {
        return None;
    }
    let ab = actor.as_bytes();
    if ab.is_empty()
        || !ab
            .iter()
            .all(|&c| is_lower_alnum_underscore(c) || c == b'-')
    {
        return None;
    }
    Some((graph_id, ts, actor))
}

/// Parses an archive filename `<stem>__archived_<YYYYMMDDTHHMMSSZ>[.<ext>]`.
pub fn parse_archive_filename(fname: &str) -> Option<(&str, &str, Option<&str>)> {
    let (stem, after) = fname.split_once("__archived_")?;
    if stem.is_empty() || after.len() < 16 {
        return None;
    }
    let ts = &after[..16];
    if ts.as_bytes()[8] != b'T'
        || ts.as_bytes()[15] != b'Z'
        || !ts[..8].bytes().all(is_digit)
        || !ts[9..15].bytes().all(is_digit)
    {
        return None;
    }
    let tail = &after[16..];
    if tail.is_empty() {
        Some((stem, ts, None))
    } else if let Some(ext) = tail.strip_prefix('.') {
        if ext.is_empty() || ext.contains('.') {
            return None;
        }
        Some((stem, ts, Some(ext)))
    } else {
        None
    }
}

#[inline]
fn parse_u32_ascii(bytes: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + (b - b'0') as u32;
    }
    Some(val)
}

#[inline]
fn is_leap_year(y: u32) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
}

#[inline]
fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Validates a real Gregorian calendar date `YYYY-MM-DD` (rejects `2026-99-99` and `2026-02-29`).
pub fn is_valid_gregorian_date(s: &str) -> bool {
    parse_date_yyyymmdd(s).is_some()
}

/// Parses `YYYY-MM-DD` into compact comparable integer `YYYYMMDD` (e.g., `20261230`).
pub fn parse_date_yyyymmdd(s: &str) -> Option<i32> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y = parse_u32_ascii(&b[0..4])?;
    let m = parse_u32_ascii(&b[5..7])?;
    let d = parse_u32_ascii(&b[8..10])?;
    if y < 1 || !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    Some((y * 10_000 + m * 100 + d) as i32)
}

/// Converts Gregorian date `(y, m, d)` to days since Unix epoch (1970-01-01) using Hinnant's algorithm.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Parses an ISO-8601 timestamp with `Z` or `[+-]HH:MM` offset into UTC epoch milliseconds.
pub fn parse_iso_epoch_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y = parse_u32_ascii(&b[0..4])? as i64;
    let mo = parse_u32_ascii(&b[5..7])?;
    let d = parse_u32_ascii(&b[8..10])?;
    if b[4] != b'-' || b[7] != b'-' || y < 1 || !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y as u32, mo) {
        return None;
    }
    let hh = parse_u32_ascii(&b[11..13])?;
    let mm = parse_u32_ascii(&b[14..16])?;
    let ss = parse_u32_ascii(&b[17..19])?;
    if hh > 23 || mm > 59 || ss > 59 {
        return None;
    }

    let mut idx = 19;
    let mut frac_ms = 0i64;
    if idx < b.len() && b[idx] == b'.' {
        idx += 1;
        let start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == start {
            return None;
        }
        let frac_bytes = &b[start..idx];
        let mut scale = 100i64;
        for &fb in frac_bytes.iter().take(3) {
            frac_ms += ((fb - b'0') as i64) * scale;
            scale /= 10;
        }
    }

    let tz_offset_secs: i64 = if idx == b.len() - 1 && b[idx] == b'Z' {
        0
    } else if idx + 6 == b.len() && (b[idx] == b'+' || b[idx] == b'-') && b[idx + 3] == b':' {
        let sign = if b[idx] == b'+' { 1i64 } else { -1i64 };
        let th = parse_u32_ascii(&b[idx + 1..idx + 3])? as i64;
        let tm = parse_u32_ascii(&b[idx + 4..idx + 6])? as i64;
        if th > 23 || tm > 59 {
            return None;
        }
        sign * (th * 3600 + tm * 60)
    } else {
        return None;
    };

    let days = days_from_civil(y, mo, d);
    let secs = days * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 + (ss as i64) - tz_offset_secs;
    Some(secs * 1000 + frac_ms)
}

pub fn is_valid_iso8601_utc(s: &str) -> bool {
    parse_iso_epoch_ms(s).is_some()
}

/// Detects forbidden standalone cross-record aliases (`::alias` or `alias::`)
/// while ignoring namespace qualifiers (`std::vector`) and casts (`x::int`).
pub fn has_cross_record_alias(text: &str) -> bool {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i + 1 < len {
        if bytes[i] == b':' && bytes[i + 1] == b':' {
            let prev_is_boundary = i == 0
                || bytes[i - 1].is_ascii_whitespace()
                || matches!(bytes[i - 1], b'(' | b'[' | b'{' | b'"' | b'\'' | b',' | b';' | b'/');
            let next_is_ident = i + 2 < len && is_ident_byte(bytes[i + 2]);
            if prev_is_boundary && next_is_ident {
                return true;
            }
            let prev_is_ident = i > 0 && is_ident_byte(bytes[i - 1]);
            let next_is_boundary = i + 2 == len
                || bytes[i + 2].is_ascii_whitespace()
                || matches!(
                    bytes[i + 2],
                    b'.' | b',' | b';' | b')' | b']' | b'}' | b'"' | b'\'' | b'!' | b'?'
                );
            if prev_is_ident && next_is_boundary {
                return true;
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    false
}

/// Extracts `YYYY-MM-DD` prefix from an ISO-8601 timestamp safely.
pub fn date_prefix(ts: &str) -> &str {
    if ts.len() >= 10
        && ts.is_char_boundary(10)
        && ts.as_bytes()[4] == b'-'
        && ts.as_bytes()[7] == b'-'
    {
        &ts[..10]
    } else {
        ts
    }
}

/// Minimal structural validation for JSONL records during diagnostics.
pub fn validate_record_fields(record_type: &str, data: &Map<String, Value>) -> Vec<String> {
    let mut errs = Vec::new();
    let req_str = |field: &str, errs: &mut Vec<String>| match data.get(field) {
        Some(Value::String(_)) => {}
        Some(_) => errs.push(format!("{field}: expected string")),
        None => errs.push(format!("{field}: required")),
    };
    let req_conf = |errs: &mut Vec<String>| match data.get("confidence") {
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if (0.0..=1.0).contains(&f) => {}
            Some(_) => errs.push("confidence: must be in [0.0, 1.0]".to_string()),
            None => errs.push("confidence: invalid number".to_string()),
        },
        Some(_) => errs.push("confidence: expected number".to_string()),
        None => errs.push("confidence: required".to_string()),
    };

    match record_type {
        "_meta" => {
            req_str("graph_id", &mut errs);
            req_str("title", &mut errs);
        }
        "node" => {
            for f in ["id", "type", "label", "summary", "source", "evidence_tier", "valid_from", "recorded_at"] {
                req_str(f, &mut errs);
            }
            req_conf(&mut errs);
        }
        "edge" => {
            for f in ["id", "src", "rel", "dst", "source", "evidence_tier", "valid_from", "recorded_at"] {
                req_str(f, &mut errs);
            }
            req_conf(&mut errs);
        }
        "conflict" => {
            for f in ["id", "kind", "note", "source", "created_at"] {
                req_str(f, &mut errs);
            }
            if let Some(refs) = data.get("refs") {
                if !refs.is_array() {
                    errs.push("refs: expected array".to_string());
                }
            }
        }
        _ => {}
    }
    errs
}

// --- Visual Palette & Schema Artifact ---

pub const NODE_PALETTE: &[(&str, &str, &str, &str, &str)] = &[
    ("method", "round-rectangle", "#38bdf8", "#0284c7", "M"),
    ("tool", "hexagon", "#a78bfa", "#7c3aed", "T"),
    ("concept", "ellipse", "#34d399", "#059669", "C"),
    ("dataset", "barrel", "#fbbf24", "#d97706", "D"),
    ("compound", "diamond", "#f472b6", "#db2777", "X"),
    ("claim", "tag", "#fb923c", "#ea580c", "!"),
    ("source", "rectangle", "#94a3b8", "#475569", "S"),
    ("event", "star", "#facc15", "#ca8a04", "E"),
    ("person", "ellipse", "#60a5fa", "#2563eb", "P"),
    ("org", "octagon", "#2dd4bf", "#0d9488", "O"),
    ("location", "triangle", "#c084fc", "#9333ea", "L"),
];

pub const EDGE_PALETTE: &[(&str, &str, &str)] = &[
    ("uses", "#60a5fa", "solid"),
    ("supports", "#34d399", "solid"),
    ("contradicts", "#f87171", "dashed"),
    ("failed_because", "#ef4444", "dashed"),
    ("supersedes", "#fbbf24", "solid"),
    ("analogous_to", "#c084fc", "dotted"),
    ("isomorphic_to", "#c084fc", "dotted"),
    ("related_to", "#94a3b8", "dotted"),
    ("part_of", "#38bdf8", "solid"),
    ("produced_by", "#a78bfa", "solid"),
    ("interacts_with", "#f472b6", "solid"),
    ("alternative_to", "#fb923c", "dashed"),
    ("same_as_candidate", "#facc15", "dotted"),
    ("causes", "#f97316", "solid"),
    ("applies_to", "#2dd4bf", "solid"),
];

pub fn node_color_hex(node_type: &str) -> &'static str {
    for &(nt, _, color, _, _) in NODE_PALETTE {
        if nt == node_type {
            return color;
        }
    }
    "#22d3ee"
}

pub fn edge_color_hex(rel: &str) -> &'static str {
    for &(r, color, _) in EDGE_PALETTE {
        if r == rel {
            return color;
        }
    }
    "#94a3b8"
}

pub fn compile_schema_artifact(
    schema: Option<&Map<String, Value>>,
    observed_node_counts: &BTreeMap<String, usize>,
    observed_edge_counts: &BTreeMap<String, usize>,
) -> Value {
    let raw = schema.cloned().unwrap_or_default();
    let sym_defaults = default_symmetric_edge_types();

    let mut all_node_types: BTreeSet<String> =
        NODE_PALETTE.iter().map(|&(k, ..)| k.to_string()).collect();
    if let Some(Value::Object(nt)) = raw.get("node_types") {
        all_node_types.extend(nt.keys().cloned());
    }
    all_node_types.extend(observed_node_counts.keys().cloned());

    let fallback_colors = ["#22d3ee", "#818cf8", "#4ade80", "#fb7185", "#fcd34d"];
    let mut node_styles = Map::new();
    for (idx, ntype) in all_node_types.into_iter().enumerate() {
        let count = observed_node_counts.get(&ntype).copied().unwrap_or(0);
        let style = if let Some(&(_, shape, color, border, badge)) =
            NODE_PALETTE.iter().find(|&&(k, ..)| k == ntype)
        {
            json!({ "shape": shape, "color": color, "border": border, "badge": badge, "observed_count": count })
        } else {
            let c = fallback_colors[idx % fallback_colors.len()];
            let badge: String = ntype.chars().take(1).collect::<String>().to_uppercase();
            json!({ "shape": "round-rectangle", "color": c, "border": c, "badge": badge, "observed_count": count })
        };
        node_styles.insert(ntype, style);
    }

    let edge_dir = raw.get("edge_directionality").and_then(Value::as_object);
    let mut all_edge_types: BTreeSet<String> =
        EDGE_PALETTE.iter().map(|&(k, ..)| k.to_string()).collect();
    if let Some(Value::Object(et)) = raw.get("edge_types") {
        all_edge_types.extend(et.keys().cloned());
    }
    all_edge_types.extend(observed_edge_counts.keys().cloned());

    let mut edge_styles = Map::new();
    for rel in all_edge_types {
        let count = observed_edge_counts.get(&rel).copied().unwrap_or(0);
        let (color, style) = EDGE_PALETTE
            .iter()
            .find(|&&(k, ..)| k == rel)
            .map(|&(_, c, st)| (c, st))
            .unwrap_or(("#94a3b8", "solid"));
        let dir_spec = edge_dir.and_then(|ed| ed.get(&rel));
        let dir = dir_spec
            .and_then(|v| v.get("dir"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                if sym_defaults.contains(&rel) {
                    "symmetric"
                } else {
                    "directed"
                }
            });
        let pattern = dir_spec
            .and_then(|v| v.get("pattern"))
            .and_then(Value::as_str)
            .unwrap_or("");
        edge_styles.insert(
            rel,
            json!({
                "color": color,
                "style": style,
                "dir": dir,
                "pattern": pattern,
                "observed_count": count,
            }),
        );
    }

    let schema_version = raw
        .get("schema_version")
        .and_then(Value::as_str)
        .unwrap_or(SCHEMA_VERSION)
        .to_string();

    json!({
        "schema_version": schema_version,
        "raw": Value::Object(raw),
        "observed": {
            "node_types": observed_node_counts,
            "edge_types": observed_edge_counts,
        },
        "visual": {
            "node_styles": Value::Object(node_styles),
            "edge_styles": Value::Object(edge_styles),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids_dates_and_timestamps() {
        assert!(is_valid_graph_id("alpha_pipeline"));
        assert!(!is_valid_graph_id("bad..slug!"));
        assert!(is_valid_node_id("tool:xgboost"));
        assert!(!is_valid_node_id("Tool:xgboost"));
        assert!(!is_valid_node_id("a:b:c"));
        assert!(is_valid_edge_id("edge:method:a__uses__tool:b__2026-12-01"));
        assert!(is_valid_edge_id("edge:method:a__uses__tool:b__2026-12-01_2"));
        assert!(!is_valid_edge_id("edge:a__uses__b__2026-99-99"));
        assert!(is_valid_conflict_id("conflict:c_1"));
        assert!(is_valid_xref("xref:beta-domain:concept:drift"));
        assert!(parse_delta_filename("alpha_pipeline__20261227T010000Z__user.jsonl").is_some());
        assert!(parse_archive_filename("alpha_pipeline__archived_20261226T120000Z.jsonl").is_some());

        // Real Gregorian calendar validation
        assert!(is_valid_gregorian_date("2024-02-29")); // leap year
        assert!(!is_valid_gregorian_date("2026-02-29")); // non-leap
        assert!(!is_valid_gregorian_date("2026-99-99"));
        assert!(!is_valid_gregorian_date("2026-04-31"));

        // Timezone-aware UTC epoch parsing
        let t_utc = parse_iso_epoch_ms("2026-12-27T02:00:00Z").unwrap();
        let t_plus = parse_iso_epoch_ms("2026-12-27T04:00:00+02:00").unwrap();
        let t_minus = parse_iso_epoch_ms("2026-12-26T21:00:00-05:00").unwrap();
        assert_eq!(t_utc, t_plus);
        assert_eq!(t_utc, t_minus);
        assert!(parse_iso_epoch_ms("2026-12-27T01:00:00Z").unwrap() < t_plus);

        // Cross-record aliases
        assert!(has_cross_record_alias("See ::other_node for details"));
        assert!(has_cross_record_alias("trailing_alias::"));
        assert!(!has_cross_record_alias("Uses std::vector<int> and x::int"));
    }
}
