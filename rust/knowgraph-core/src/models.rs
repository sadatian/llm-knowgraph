//! Schema v1.1.1 constants, regex validators, and compile-time record validation.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::OnceLock;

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
    "isomorphic_to",
    "related_to",
    "interacts_with",
    "alternative_to",
    "same_as_candidate",
];

pub const DEFAULT_ALLOWED_STATUSES: &[&str] = &["active", "superseded", "retracted", "disputed"];
pub const DEFAULT_ALLOWED_CONFLICT_STATUSES: &[&str] = &["open", "resolved", "dismissed"];
pub const DEFAULT_ALLOWED_CONFLICT_KINDS: &[&str] =
    &["contradiction", "entity_ambiguity", "delta_collision"];
pub const DEFAULT_ALLOWED_POLARITY: &[&str] = &["asserted", "refuted"];
pub const DEFAULT_ALLOWED_DELTA_OPS: &[&str] = &[
    "add_node",
    "update_node",
    "add_edge",
    "update_edge",
    "supersede_edge",
    "retract_edge",
    "flag_conflict",
    "resolve_conflict",
];
pub const DEFAULT_ALLOWED_AUDIT_STATUSES: &[&str] = &["alive", "dead", "uncertain"];
pub const DEFAULT_ALLOWED_DEATH_TYPES: &[&str] = &["fundamental", "circumstantial"];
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
pub const DEFAULT_CHAR_CAP_DELTA_REASON: usize = 180;

pub const DEFAULT_SOFT_MAX_RECORDS: usize = 350;
pub const DEFAULT_SOFT_MAX_BYTES: usize = 153_600;
pub const DEFAULT_COMPACTION_DELTA_THRESHOLD: usize = 5;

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

pub fn slug_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_\-]*$").unwrap())
}

pub fn node_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z][a-z0-9_]*:[a-z0-9][a-z0-9_]*$").unwrap())
}

pub fn edge_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^edge:.+__.+__.+__\d{4}-\d{2}-\d{2}(_\d+)?$").unwrap())
}

pub fn conflict_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^conflict:[a-z0-9][a-z0-9_]*$").unwrap())
}

pub fn xref_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^xref:[a-z0-9][a-z0-9_\-]*:[a-z][a-z0-9_]*:[a-z0-9][a-z0-9_]*$").unwrap()
    })
}

pub fn delta_filename_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?P<slug>[a-z0-9][a-z0-9_\-]*)__(?P<ts>\d{8}T\d{6}Z)__(?P<actor>[a-z0-9_\-]+)\.jsonl$").unwrap()
    })
}

pub fn archive_filename_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?P<stem>.+?)__archived_(?P<ts>\d{8}T\d{6}Z)(?:\.(?P<ext>[^.]+))?$").unwrap()
    })
}

pub fn date_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap())
}

pub fn iso_utc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$").unwrap()
    })
}

/// Match standalone LLM-STE cross-record aliases (`::alias` or `alias::` followed by
/// whitespace/punct/EOL) without false-positiving on C++/Rust namespaces (`std::vector`)
/// or SQL casts (`x::int`).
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

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn check_required_str(data: &Map<String, Value>, field: &str, errs: &mut Vec<String>) {
    match data.get(field) {
        Some(Value::String(_)) => {}
        Some(_) => errs.push(format!("{field}: Input should be a valid string")),
        None => errs.push(format!("{field}: Field required")),
    }
}

fn check_confidence(data: &Map<String, Value>, errs: &mut Vec<String>) {
    match data.get("confidence") {
        Some(Value::Number(n)) => {
            if let Some(f) = n.as_f64() {
                if !(0.0..=1.0).contains(&f) {
                    errs.push("confidence: Input should be between 0.0 and 1.0".to_string());
                }
            } else {
                errs.push("confidence: Input should be a valid number".to_string());
            }
        }
        Some(_) => errs.push("confidence: Input should be a valid number".to_string()),
        None => errs.push("confidence: Field required".to_string()),
    }
}

/// Compile-time structural validation matching Python's `validate_record_model`.
pub fn validate_record_model(record_type: &str, data: &Map<String, Value>) -> Vec<String> {
    let mut errs = Vec::new();
    match record_type {
        "_meta" => {
            check_required_str(data, "graph_id", &mut errs);
            check_required_str(data, "title", &mut errs);
        }
        "node" => {
            for f in [
                "id",
                "type",
                "label",
                "summary",
                "source",
                "evidence_tier",
                "valid_from",
                "recorded_at",
            ] {
                check_required_str(data, f, &mut errs);
            }
            check_confidence(data, &mut errs);
        }
        "edge" => {
            for f in [
                "id",
                "src",
                "rel",
                "dst",
                "source",
                "evidence_tier",
                "valid_from",
                "recorded_at",
            ] {
                check_required_str(data, f, &mut errs);
            }
            check_confidence(data, &mut errs);
        }
        "conflict" => {
            for f in ["id", "kind", "note", "source", "created_at"] {
                check_required_str(data, f, &mut errs);
            }
            if let Some(refs) = data.get("refs") {
                if !refs.is_array() {
                    errs.push("refs: Input should be a valid list".to_string());
                }
            }
        }
        "_delta_meta" => {
            check_required_str(data, "target_graph", &mut errs);
            check_required_str(data, "created_at", &mut errs);
        }
        "delta" => {
            for f in ["op", "target_id", "reason", "source", "ts"] {
                check_required_str(data, f, &mut errs);
            }
            if let Some(Value::String(op)) = data.get("op") {
                if !DEFAULT_ALLOWED_DELTA_OPS.contains(&op.as_str()) {
                    errs.push(format!("op: Unsupported delta op: {op}"));
                }
            }
        }
        _ => {}
    }
    errs
}

/// Allowed actor values for Delta Draft Studio submissions (matching Python Literal["user", "gemini", "script"]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeltaActor {
    #[default]
    User,
    Gemini,
    Script,
}

impl DeltaActor {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Gemini => "gemini",
            Self::Script => "script",
        }
    }
}

impl std::fmt::Display for DeltaActor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

fn default_source_chat() -> String {
    "knowgraph-app:delta-studio".to_string()
}

fn default_true() -> bool {
    true
}

/// Input payload for Read-Only Delta Draft Studio validation & preview.
#[derive(Debug, Clone, Deserialize)]
pub struct DeltaDraftRequest {
    pub target_graph: String,
    #[serde(default)]
    pub actor: DeltaActor,
    #[serde(default = "default_source_chat")]
    pub source_chat: String,
    pub summary: String,
    #[serde(default)]
    pub ops: Vec<Value>,
    #[serde(default = "default_true")]
    pub auto_canonicalize_symmetric: bool,
}

/// Metadata for a single file in `knowledge-graphs/`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cross_record_alias_detection() {
        assert!(has_cross_record_alias("See ::other_node for details"));
        assert!(has_cross_record_alias("::leading_alias"));
        assert!(has_cross_record_alias("trailing_alias::"));
        assert!(has_cross_record_alias("inline (alias::) check"));
        assert!(!has_cross_record_alias("Uses std::vector<int> and x::int"));
        assert!(!has_cross_record_alias("Normal text without colons"));
    }

    #[test]
    fn test_regex_patterns() {
        assert!(slug_re().is_match("alpha_pipeline"));
        assert!(!slug_re().is_match("bad..slug!"));
        assert!(node_id_re().is_match("tool:xgboost"));
        assert!(edge_id_re().is_match("edge:a__uses__b__2026-01-01"));
        assert!(conflict_id_re().is_match("conflict:c_1"));
        assert!(xref_re().is_match("xref:beta_domain:concept:drift"));
        assert!(delta_filename_re().is_match("alpha_pipeline__20260102T000000Z__user.jsonl"));
        assert!(archive_filename_re().is_match("alpha_pipeline__archived_20260101T000000Z.jsonl"));
    }

    #[test]
    fn test_delta_actor_deserialization() {
        let default_req: DeltaDraftRequest = serde_json::from_str(
            r#"{"target_graph":"alpha_pipeline","summary":"test"}"#,
        )
        .unwrap();
        assert_eq!(default_req.actor, DeltaActor::User);
        assert_eq!(default_req.actor.to_string(), "user");

        let gemini_req: DeltaDraftRequest = serde_json::from_str(
            r#"{"target_graph":"alpha_pipeline","actor":"gemini","summary":"test"}"#,
        )
        .unwrap();
        assert_eq!(gemini_req.actor, DeltaActor::Gemini);
        assert_eq!(gemini_req.actor.to_string(), "gemini");

        let script_req: DeltaDraftRequest = serde_json::from_str(
            r#"{"target_graph":"alpha_pipeline","actor":"script","summary":"test"}"#,
        )
        .unwrap();
        assert_eq!(script_req.actor, DeltaActor::Script);
        assert_eq!(script_req.actor.to_string(), "script");

        let bad_req: Result<DeltaDraftRequest, _> = serde_json::from_str(
            r#"{"target_graph":"alpha_pipeline","actor":"../../evil","summary":"test"}"#,
        );
        assert!(bad_req.is_err());

        let upper_req: Result<DeltaDraftRequest, _> = serde_json::from_str(
            r#"{"target_graph":"alpha_pipeline","actor":"User","summary":"test"}"#,
        );
        assert!(upper_req.is_err());
    }
}
