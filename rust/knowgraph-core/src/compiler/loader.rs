//! Streaming JSONL parser with 1-indexed line tracking and structured parse errors.

use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct ParsedRecord {
    pub line_no: usize,
    pub data: Map<String, Value>,
}

#[derive(Debug, Clone)]
pub struct ParseErrorItem {
    pub file: String,
    pub line_no: usize,
    pub error: String,
    pub raw_preview: String,
}

#[derive(Debug, Clone)]
pub struct ParsedGraphFile {
    pub slug: String,
    pub relpath: String,
    pub size_bytes: usize,
    pub meta: Option<ParsedRecord>,
    pub nodes: Vec<ParsedRecord>,
    pub edges: Vec<ParsedRecord>,
    pub conflicts: Vec<ParsedRecord>,
    pub other_records: Vec<ParsedRecord>,
    pub parse_errors: Vec<ParseErrorItem>,
}

#[derive(Debug, Clone)]
pub struct ParsedDeltaFile {
    pub slug: String,
    pub filename: String,
    pub relpath: String,
    pub size_bytes: usize,
    pub meta: Option<ParsedRecord>,
    pub ops: Vec<ParsedRecord>,
    pub parse_errors: Vec<ParseErrorItem>,
}

impl ParsedDeltaFile {
    pub fn sort_key(&self) -> (String, String) {
        let created_at = self
            .meta
            .as_ref()
            .and_then(|m| m.data.get("created_at"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        (created_at, self.filename.clone())
    }
}

fn preview_bytes(raw: &[u8], max_bytes: usize) -> String {
    let slice = if raw.len() > max_bytes {
        &raw[..max_bytes]
    } else {
        raw
    };
    String::from_utf8_lossy(slice).to_string()
}

fn strip_utf8_bom(raw: &[u8]) -> &[u8] {
    raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw)
}

pub fn parse_json_bytes(
    raw: &[u8],
    relpath: &str,
) -> (Option<Map<String, Value>>, Option<ParseErrorItem>) {
    let raw = strip_utf8_bom(raw);
    match serde_json::from_slice::<Value>(raw) {
        Ok(Value::Object(map)) => (Some(map), None),
        Ok(_) => (
            None,
            Some(ParseErrorItem {
                file: relpath.to_string(),
                line_no: 1,
                error: "Expected JSON object".to_string(),
                raw_preview: preview_bytes(raw, 120),
            }),
        ),
        Err(e) => (
            None,
            Some(ParseErrorItem {
                file: relpath.to_string(),
                line_no: 1,
                error: e.to_string(),
                raw_preview: preview_bytes(raw, 120),
            }),
        ),
    }
}

pub fn parse_graph_jsonl(slug: &str, relpath: &str, raw: &[u8]) -> ParsedGraphFile {
    let mut result = ParsedGraphFile {
        slug: slug.to_string(),
        relpath: relpath.to_string(),
        size_bytes: raw.len(),
        meta: None,
        nodes: Vec::new(),
        edges: Vec::new(),
        conflicts: Vec::new(),
        other_records: Vec::new(),
        parse_errors: Vec::new(),
    };

    for (idx, line) in strip_utf8_bom(raw).split(|&b| b == b'\n').enumerate() {
        let line_no = idx + 1;
        let trimmed = trim_ascii_whitespace(line);
        if trimmed.is_empty() {
            continue;
        }
        let obj = match serde_json::from_slice::<Value>(trimmed) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                result.parse_errors.push(ParseErrorItem {
                    file: relpath.to_string(),
                    line_no,
                    error: "Expected JSON object".to_string(),
                    raw_preview: preview_bytes(trimmed, 140),
                });
                continue;
            }
            Err(e) => {
                result.parse_errors.push(ParseErrorItem {
                    file: relpath.to_string(),
                    line_no,
                    error: e.to_string(),
                    raw_preview: preview_bytes(trimmed, 140),
                });
                continue;
            }
        };

        let rtype = obj
            .get("record_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let rec = ParsedRecord { line_no, data: obj };
        match rtype.as_str() {
            "_meta" if result.meta.is_none() => result.meta = Some(rec),
            "node" => result.nodes.push(rec),
            "edge" => result.edges.push(rec),
            "conflict" => result.conflicts.push(rec),
            _ => result.other_records.push(rec),
        }
    }
    result
}

pub fn parse_delta_jsonl(slug: &str, relpath: &str, raw: &[u8]) -> ParsedDeltaFile {
    let filename = relpath
        .rsplit('/')
        .next()
        .unwrap_or(relpath)
        .to_string();
    let mut result = ParsedDeltaFile {
        slug: slug.to_string(),
        filename,
        relpath: relpath.to_string(),
        size_bytes: raw.len(),
        meta: None,
        ops: Vec::new(),
        parse_errors: Vec::new(),
    };

    for (idx, line) in strip_utf8_bom(raw).split(|&b| b == b'\n').enumerate() {
        let line_no = idx + 1;
        let trimmed = trim_ascii_whitespace(line);
        if trimmed.is_empty() {
            continue;
        }
        let obj = match serde_json::from_slice::<Value>(trimmed) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                result.parse_errors.push(ParseErrorItem {
                    file: relpath.to_string(),
                    line_no,
                    error: "Expected JSON object".to_string(),
                    raw_preview: preview_bytes(trimmed, 140),
                });
                continue;
            }
            Err(e) => {
                result.parse_errors.push(ParseErrorItem {
                    file: relpath.to_string(),
                    line_no,
                    error: e.to_string(),
                    raw_preview: preview_bytes(trimmed, 140),
                });
                continue;
            }
        };

        let rtype = obj
            .get("record_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let rec = ParsedRecord { line_no, data: obj };
        match rtype.as_str() {
            "_delta_meta" if result.meta.is_none() => result.meta = Some(rec),
            "delta" => result.ops.push(rec),
            _ => result.parse_errors.push(ParseErrorItem {
                file: relpath.to_string(),
                line_no,
                error: format!("Unexpected record_type '{rtype}' in delta file"),
                raw_preview: preview_bytes(trimmed, 140),
            }),
        }
    }
    result
}

fn trim_ascii_whitespace(mut bytes: &[u8]) -> &[u8] {
    while let Some(&first) = bytes.first() {
        if first.is_ascii_whitespace() {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = bytes.last() {
        if last.is_ascii_whitespace() {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}
