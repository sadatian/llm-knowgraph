//! Unified BM25F full-text search index shared between `knowgraph-rs` and WASM.
//!
//! Fixes v4 search defects:
//! - Query-time disjunctive synonym groups (`bc` -> `bc OR because`, `w/o` -> `w/o OR without`)
//!   instead of injecting expansions into the document stream and intersecting both!
//! - Field-weighted BM25F (`id`: 5.0, `label`: 3.5, `aliases`: 2.5, `summary`: 1.5, `properties`: 1.0)
//! - Sorted lexicon with `partition_point` binary search for fast prefix matching
//! - Corpus-scoped IDF over the exact set of searched partitions
//! - Positive relevance scores (`score > 0`, higher = better)

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::graph::GraphPartition;

const W_ID: f32 = 5.0;
const W_LABEL: f32 = 3.5;
const W_ALIASES: f32 = 2.5;
const W_SUMMARY: f32 = 1.5;
const W_PROPS: f32 = 1.0;

const BM25_K1: f32 = 1.2;
const BM25_B: f32 = 0.75;

fn abbrev_synonym(tok: &str) -> Option<&'static str> {
    match tok {
        "bc" => Some("because"),
        "because" => Some("bc"),
        "eg" => Some("example"),
        "example" => Some("eg"),
        "cfg" => Some("config"),
        "config" => Some("cfg"),
        "env" => Some("environment"),
        "environment" => Some("env"),
        "db" => Some("database"),
        "database" => Some("db"),
        "fn" => Some("function"),
        "function" => Some("fn"),
        "param" => Some("parameter"),
        "parameter" => Some("param"),
        "repo" => Some("repository"),
        "repository" => Some("repo"),
        "msg" => Some("message"),
        "message" => Some("msg"),
        "doc" => Some("document"),
        "document" => Some("doc"),
        "dir" => Some("directory"),
        "directory" => Some("dir"),
        "max" => Some("maximum"),
        "maximum" => Some("max"),
        "min" => Some("minimum"),
        "minimum" => Some("min"),
        "avg" => Some("average"),
        "average" => Some("avg"),
        "vs" => Some("versus"),
        "versus" => Some("vs"),
        "btw" => Some("between"),
        "between" => Some("btw"),
        "conc" => Some("concentration"),
        "concentration" => Some("conc"),
        "regex" => Some("regular"),
        "async" => Some("asynchronous"),
        "asynchronous" => Some("async"),
        "w/o" => Some("without"),
        "without" => Some("w/o"),
        "w/" => Some("with"),
        "with" => Some("w/"),
        _ => None,
    }
}

/// Split camelCase / PascalCase / acronym boundaries directly over `&str` slices.
fn split_pascal_parts(raw: &str, mut emit: impl FnMut(String)) {
    let mut chars = raw.char_indices().peekable();
    let mut start = 0usize;
    let mut prev: Option<char> = None;

    while let Some((byte_idx, cur)) = chars.next() {
        let next = chars.peek().map(|&(_, c)| c);
        if let Some(p) = prev {
            let lower_to_upper = (p.is_lowercase() || p.is_ascii_digit()) && cur.is_uppercase();
            let acronym_end =
                p.is_uppercase() && cur.is_uppercase() && next.is_some_and(char::is_lowercase);
            if lower_to_upper || acronym_end {
                emit(raw[start..byte_idx].to_ascii_lowercase());
                start = byte_idx;
            }
        }
        prev = Some(cur);
    }
    if start < raw.len() {
        emit(raw[start..].to_ascii_lowercase());
    }
}

/// Tokenize text into lowercase tokens, splitting snake_case and PascalCase boundaries.
/// Does NOT inject abbreviation expansions into the document stream.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        // Fast slash abbreviations: w/o and w/
        if (b == b'w' || b == b'W') && i + 1 < len && bytes[i + 1] == b'/' {
            if i + 2 < len
                && (bytes[i + 2] == b'o' || bytes[i + 2] == b'O')
                && (i + 3 == len || !bytes[i + 3].is_ascii_alphanumeric())
            {
                tokens.push("w/o".to_string());
                i += 3;
                continue;
            }
            if i + 2 == len || !bytes[i + 2].is_ascii_alphanumeric() {
                tokens.push("w/".to_string());
                i += 2;
                continue;
            }
        }

        let ch = text[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if ch.is_alphanumeric() || ch == '_' {
            let start = i;
            i += ch_len;
            while i < len {
                let c2 = text[i..].chars().next().unwrap();
                if c2.is_alphanumeric() || c2 == '_' {
                    i += c2.len_utf8();
                } else {
                    break;
                }
            }
            let word = &text[start..i];
            let lower = word.to_lowercase();
            tokens.push(lower.clone());
            if word.contains('_') {
                for seg in word.split('_').filter(|s| !s.is_empty()) {
                    let seg_l = seg.to_lowercase();
                    if seg_l != lower {
                        tokens.push(seg_l);
                    }
                    let mut sub = Vec::new();
                    split_pascal_parts(seg, |p| sub.push(p));
                    if sub.len() > 1 {
                        for p in sub {
                            if p != lower {
                                tokens.push(p);
                            }
                        }
                    }
                }
            } else {
                let mut sub = Vec::new();
                split_pascal_parts(word, |p| sub.push(p));
                if sub.len() > 1 {
                    for p in sub {
                        if p != lower {
                            tokens.push(p);
                        }
                    }
                }
            }
        } else {
            i += ch_len;
        }
    }
    tokens
}

/// Build disjunctive query groups: each user word produces `[raw, synonym?]`.
fn parse_query_groups(q: &str) -> Vec<Vec<String>> {
    let mut groups = Vec::new();
    let bytes = q.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len && groups.len() < 12 {
        let b = bytes[i];
        if (b == b'w' || b == b'W') && i + 1 < len && bytes[i + 1] == b'/' {
            if i + 2 < len
                && (bytes[i + 2] == b'o' || bytes[i + 2] == b'O')
                && (i + 3 == len || !bytes[i + 3].is_ascii_alphanumeric())
            {
                groups.push(vec!["w/o".to_string(), "without".to_string()]);
                i += 3;
                continue;
            }
            if i + 2 == len || !bytes[i + 2].is_ascii_alphanumeric() {
                groups.push(vec!["w/".to_string(), "with".to_string()]);
                i += 2;
                continue;
            }
        }
        let ch = q[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if ch.is_alphanumeric() || ch == '_' {
            let start = i;
            i += ch_len;
            while i < len {
                let c2 = q[i..].chars().next().unwrap();
                if c2.is_alphanumeric() || c2 == '_' {
                    i += c2.len_utf8();
                } else {
                    break;
                }
            }
            let lc = q[start..i].to_lowercase();
            let mut group = vec![lc.clone()];
            if let Some(syn) = abbrev_synonym(&lc) {
                group.push(syn.to_string());
            }
            // If user searched a PascalCase/snake_case word, also allow its exact segments as fallback via tokenization?
            // Keeping the group focused on exact+synonym prefix matches ensures precise AND semantics.
            groups.push(group);
        } else {
            i += ch_len;
        }
    }
    groups
}

fn collect_value_text(val: &Value, buf: &mut String) {
    match val {
        Value::Null | Value::Bool(_) => {}
        Value::Number(n) => {
            buf.push(' ');
            buf.push_str(&n.to_string());
        }
        Value::String(s) => {
            buf.push(' ');
            buf.push_str(s);
        }
        Value::Array(arr) => {
            for item in arr {
                collect_value_text(item, buf);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                buf.push(' ');
                buf.push_str(k);
                collect_value_text(v, buf);
            }
        }
    }
}

fn make_snippet(summary: &str, query_terms: &[String]) -> String {
    if summary.is_empty() {
        return String::new();
    }
    let words: Vec<&str> = summary.split_whitespace().collect();
    if words.is_empty() {
        return String::new();
    }
    let mut first_hit: Option<usize> = None;
    let highlighted: Vec<String> = words
        .iter()
        .enumerate()
        .map(|(idx, &w)| {
            let lw = w.to_lowercase();
            let matched = query_terms.iter().any(|qt| lw.starts_with(qt.as_str()));
            if matched {
                if first_hit.is_none() {
                    first_hit = Some(idx);
                }
                format!("[{w}]")
            } else {
                w.to_string()
            }
        })
        .collect();

    let center = first_hit.unwrap_or(0);
    let start = center.saturating_sub(6);
    let end = (start + 18).min(highlighted.len());
    let mut out = highlighted[start..end].join(" ");
    if start > 0 {
        out = format!("...{out}");
    }
    if end < highlighted.len() {
        out.push_str("...");
    }
    out
}

#[derive(Debug, Clone)]
pub struct SearchDoc {
    pub graph_id: String,
    pub record_id: String,
    pub record_type: &'static str,
    pub entity_type: Option<String>, // node type or conflict kind (no longer hijacks node_type!)
    pub edge_rel: Option<String>,
    pub label: String,
    pub status: Option<String>,
    pub polarity: Option<String>,
    pub evidence_tier: Option<String>,
    pub confidence: Option<f32>,
    pub summary: String,
    pub weighted_len: f32,
}

#[derive(Debug, Clone, Default)]
pub struct PartitionSearchIndex {
    pub docs: Vec<SearchDoc>,
    /// Lexicographically sorted unique terms.
    pub lexicon: Vec<String>,
    /// Parallel to `lexicon`: list of `(doc_idx, weighted_tf)`.
    pub postings: Vec<Vec<(u32, f32)>>,
    pub total_weighted_len: f64,
}

impl PartitionSearchIndex {
    pub fn build(part: &GraphPartition) -> Self {
        let cap = part.nodes.len() + part.edges.len() + part.conflicts.len();
        let mut docs = Vec::with_capacity(cap);
        let mut term_postings: FxHashMap<String, Vec<(u32, f32)>> = FxHashMap::default();
        let mut total_weighted_len = 0.0f64;
        let mut scratch = String::with_capacity(256);
        let mut slab_cursor = part.slab.cursor();

        let add_field = |text: &str, weight: f32, tf_map: &mut FxHashMap<String, f32>, doc_wlen: &mut f32| {
            if text.is_empty() {
                return;
            }
            for tok in tokenize(text) {
                *tf_map.entry(tok).or_insert(0.0) += weight;
                *doc_wlen += weight;
            }
        };

        let mut tf_map: FxHashMap<String, f32> = FxHashMap::default();

        // Nodes
        for ni in 0..part.nodes.len() {
            tf_map.clear();
            let mut doc_wlen = 0.0f32;
            let nid = part.node_id(ni as u32);
            let label = part.node_label(ni as u32);
            let ntype = part.node_type(ni as u32);
            let data = if part.nodes.payload[ni].len > 0 {
                slab_cursor.get_json_map(part.nodes.payload[ni])
            } else {
                serde_json::Map::new()
            };
            let summary = data.get("summary").and_then(Value::as_str).unwrap_or("");

            add_field(nid, W_ID, &mut tf_map, &mut doc_wlen);
            add_field(label, W_LABEL, &mut tf_map, &mut doc_wlen);
            if let Some(Value::Array(aliases)) = data.get("aliases") {
                for a in aliases {
                    if let Some(s) = a.as_str() {
                        add_field(s, W_ALIASES, &mut tf_map, &mut doc_wlen);
                    }
                }
            }
            add_field(summary, W_SUMMARY, &mut tf_map, &mut doc_wlen);
            if let Some(props) = data.get("properties") {
                scratch.clear();
                collect_value_text(props, &mut scratch);
                add_field(&scratch, W_PROPS, &mut tf_map, &mut doc_wlen);
            }

            let doc_idx = docs.len() as u32;
            for (term, wtf) in tf_map.drain() {
                term_postings.entry(term).or_default().push((doc_idx, wtf));
            }
            total_weighted_len += doc_wlen as f64;

            docs.push(SearchDoc {
                graph_id: part.graph_id.clone(),
                record_id: nid.to_string(),
                record_type: "node",
                entity_type: Some(ntype.to_string()),
                edge_rel: None,
                label: label.to_string(),
                status: Some(part.nodes.status[ni].as_str().to_string()),
                polarity: None,
                evidence_tier: Some(part.nodes.evidence_tier[ni].as_str().to_string()),
                confidence: Some(part.nodes.confidence[ni]),
                summary: summary.to_string(),
                weighted_len: doc_wlen.max(1.0),
            });
        }

        // Edges
        for ei in 0..part.edges.len() {
            tf_map.clear();
            let mut doc_wlen = 0.0f32;
            let eid = part.edge_id(ei as u32);
            let src = part.interner.resolve(part.edges.src_sym[ei]);
            let dst = part.interner.resolve(part.edges.dst_sym[ei]);
            let rel = part.edge_rel(ei as u32);
            let label = format!("{src} {rel} {dst}");
            let data = if part.edges.payload[ei].len > 0 {
                slab_cursor.get_json_map(part.edges.payload[ei])
            } else {
                serde_json::Map::new()
            };
            let summary = data
                .get("properties")
                .and_then(|p| p.get("evidence_excerpt"))
                .and_then(Value::as_str)
                .unwrap_or("");

            add_field(eid, W_ID, &mut tf_map, &mut doc_wlen);
            add_field(&label, W_LABEL, &mut tf_map, &mut doc_wlen);
            add_field(summary, W_SUMMARY, &mut tf_map, &mut doc_wlen);
            if let Some(props) = data.get("properties") {
                scratch.clear();
                collect_value_text(props, &mut scratch);
                add_field(&scratch, W_PROPS, &mut tf_map, &mut doc_wlen);
            }

            let doc_idx = docs.len() as u32;
            for (term, wtf) in tf_map.drain() {
                term_postings.entry(term).or_default().push((doc_idx, wtf));
            }
            total_weighted_len += doc_wlen as f64;

            let f = part.edges.flags[ei];
            docs.push(SearchDoc {
                graph_id: part.graph_id.clone(),
                record_id: eid.to_string(),
                record_type: "edge",
                entity_type: None,
                edge_rel: Some(rel.to_string()),
                label,
                status: Some(f.status().as_str().to_string()),
                polarity: Some(f.polarity().as_str().to_string()),
                evidence_tier: Some(part.edges.evidence_tier[ei].as_str().to_string()),
                confidence: Some(part.edges.confidence[ei]),
                summary: summary.to_string(),
                weighted_len: doc_wlen.max(1.0),
            });
        }

        // Conflicts
        for ci in 0..part.conflicts.len() {
            tf_map.clear();
            let mut doc_wlen = 0.0f32;
            let cid = part.conflict_id(ci as u32);
            let data = if part.conflicts.payload[ci].len > 0 {
                slab_cursor.get_json_map(part.conflicts.payload[ci])
            } else {
                serde_json::Map::new()
            };
            let note = data.get("note").and_then(Value::as_str).unwrap_or("");
            let rnote = data.get("resolution_note").and_then(Value::as_str).unwrap_or("");

            add_field(cid, W_ID, &mut tf_map, &mut doc_wlen);
            for &r in &part.conflicts.refs[ci] {
                add_field(part.interner.resolve(r), W_ALIASES, &mut tf_map, &mut doc_wlen);
            }
            add_field(note, W_SUMMARY, &mut tf_map, &mut doc_wlen);
            add_field(rnote, W_PROPS, &mut tf_map, &mut doc_wlen);

            let doc_idx = docs.len() as u32;
            for (term, wtf) in tf_map.drain() {
                term_postings.entry(term).or_default().push((doc_idx, wtf));
            }
            total_weighted_len += doc_wlen as f64;

            docs.push(SearchDoc {
                graph_id: part.graph_id.clone(),
                record_id: cid.to_string(),
                record_type: "conflict",
                entity_type: Some(part.conflicts.kind[ci].as_str().to_string()),
                edge_rel: None,
                label: cid.to_string(),
                status: Some(part.conflicts.status[ci].as_str().to_string()),
                polarity: None,
                evidence_tier: None,
                confidence: None,
                summary: note.to_string(),
                weighted_len: doc_wlen.max(1.0),
            });
        }

        let mut sorted_terms: Vec<(String, Vec<(u32, f32)>)> = term_postings.into_iter().collect();
        sorted_terms.sort_unstable_by(|a, b| a.0.cmp(&b.0));

        let mut lexicon = Vec::with_capacity(sorted_terms.len());
        let mut postings = Vec::with_capacity(sorted_terms.len());
        for (term, list) in sorted_terms {
            lexicon.push(term);
            postings.push(list);
        }

        Self {
            docs,
            lexicon,
            postings,
            total_weighted_len,
        }
    }

    fn collect_prefix_matches(&self, prefix: &str, out: &mut FxHashMap<u32, f32>) {
        let start = self.lexicon.partition_point(|t| t.as_str() < prefix);
        for i in start..self.lexicon.len() {
            if !self.lexicon[i].starts_with(prefix) {
                break;
            }
            for &(doc_idx, wtf) in &self.postings[i] {
                out.entry(doc_idx)
                    .and_modify(|cur| *cur = cur.max(wtf))
                    .or_insert(wtf);
            }
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct SearchQuery<'a> {
    pub q: &'a str,
    pub graph: Option<&'a str>,
    pub record_type: Option<&'a str>,
    pub node_type: Option<&'a str>,
    pub status: Option<&'a str>,
    pub polarity: Option<&'a str>,
    pub evidence_tier: Option<&'a str>,
    pub min_confidence: Option<f64>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub graph_id: String,
    pub record_id: String,
    pub record_type: String,
    pub node_type: Option<String>,
    pub entity_type: Option<String>,
    pub edge_rel: Option<String>,
    pub label: String,
    pub status: Option<String>,
    pub polarity: Option<String>,
    pub evidence_tier: Option<String>,
    pub confidence: Option<f32>,
    pub summary_snippet: String,
    pub score: f64,
}

#[derive(Debug, Clone, Default)]
pub struct SearchIndex {
    per_partition: BTreeMap<String, Arc<PartitionSearchIndex>>,
}

impl SearchIndex {
    pub fn replace_partition(&mut self, graph_id: &str, part: &GraphPartition) {
        self.per_partition.insert(
            graph_id.to_string(),
            Arc::new(PartitionSearchIndex::build(part)),
        );
    }

    pub fn remove_partition(&mut self, graph_id: &str) {
        self.per_partition.remove(graph_id);
    }

    pub fn partition_ptr_eq(&self, other: &Self, graph_id: &str) -> bool {
        match (self.per_partition.get(graph_id), other.per_partition.get(graph_id)) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn matches_facets(doc: &SearchDoc, q: &SearchQuery<'_>) -> bool {
        if let Some(rt) = q.record_type {
            if doc.record_type != rt {
                return false;
            }
        }
        if let Some(nt) = q.node_type {
            if doc.record_type == "node" {
                if doc.entity_type.as_deref() != Some(nt) {
                    return false;
                }
            } else if doc.entity_type.as_deref() != Some(nt) {
                return false;
            }
        }
        if let Some(st) = q.status {
            if doc.status.as_deref() != Some(st) {
                return false;
            }
        }
        if let Some(pol) = q.polarity {
            if doc.polarity.as_deref() != Some(pol) {
                return false;
            }
        }
        if let Some(et) = q.evidence_tier {
            if doc.evidence_tier.as_deref() != Some(et) {
                return false;
            }
        }
        if let Some(mc) = q.min_confidence {
            match doc.confidence {
                Some(c) if (c as f64) >= mc => {}
                _ => return false,
            }
        }
        true
    }

    pub fn search(&self, query: &SearchQuery<'_>) -> Vec<Value> {
        let safe_limit = query.limit.clamp(1, 200);
        let scope: Vec<&Arc<PartitionSearchIndex>> = match query.graph {
            Some(gid) => self.per_partition.get(gid).into_iter().collect(),
            None => self.per_partition.values().collect(),
        };
        if scope.is_empty() {
            return Vec::new();
        }

        let groups = parse_query_groups(query.q);
        if groups.is_empty() {
            // Facet-only browse ranked by confidence descending (bounded heap via sort_by + truncate).
            let mut hits: Vec<&SearchDoc> = Vec::new();
            for pidx in &scope {
                for doc in &pidx.docs {
                    if Self::matches_facets(doc, query) {
                        hits.push(doc);
                    }
                }
            }
            hits.sort_by(|a, b| match (a.confidence, b.confidence) {
                (Some(ca), Some(cb)) => cb.total_cmp(&ca).then_with(|| a.record_id.cmp(&b.record_id)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.record_id.cmp(&b.record_id),
            });
            hits.truncate(safe_limit);
            return hits
                .into_iter()
                .map(|d| {
                    json!({
                        "graph_id": d.graph_id,
                        "record_id": d.record_id,
                        "record_type": d.record_type,
                        "node_type": if d.record_type == "node" { d.entity_type.clone() } else { None },
                        "entity_type": d.entity_type,
                        "edge_rel": d.edge_rel,
                        "label": d.label,
                        "status": d.status,
                        "polarity": d.polarity,
                        "evidence_tier": d.evidence_tier,
                        "confidence": d.confidence,
                        "summary_snippet": d.summary.chars().take(140).collect::<String>(),
                        "score": d.confidence.unwrap_or(0.0),
                    })
                })
                .collect();
        }

        // Exact corpus N & avgdl scoped strictly to the searched partitions.
        let total_docs: usize = scope.iter().map(|p| p.docs.len()).sum();
        let total_wlen: f64 = scope.iter().map(|p| p.total_weighted_len).sum();
        let n_docs = (total_docs.max(1)) as f64;
        let avg_wlen = (total_wlen / n_docs).max(1.0) as f32;

        // Intersect across query groups (AND), union inside each synonym group (OR).
        let mut scores: FxHashMap<(usize, u32), f64> = FxHashMap::default();
        let mut first_group = true;
        let mut highlight_terms: Vec<String> = Vec::new();
        for g in &groups {
            highlight_terms.extend(g.iter().cloned());
        }

        for group in &groups {
            let mut per_scope_tf: Vec<(usize, FxHashMap<u32, f32>)> = Vec::new();
            let mut df = 0usize;

            for (sp, pidx) in scope.iter().enumerate() {
                let mut doc_tf: FxHashMap<u32, f32> = FxHashMap::default();
                for variant in group {
                    pidx.collect_prefix_matches(variant, &mut doc_tf);
                }
                if !doc_tf.is_empty() {
                    df += doc_tf.len();
                    per_scope_tf.push((sp, doc_tf));
                }
            }
            if df == 0 {
                return Vec::new();
            }

            let df_f = df as f64;
            let idf = ((n_docs - df_f + 0.5) / (df_f + 0.5) + 1.0).ln();
            let mut next_scores: FxHashMap<(usize, u32), f64> = FxHashMap::default();

            for (sp, doc_tf) in per_scope_tf {
                let docs = &scope[sp].docs;
                for (doc_idx, wtf) in doc_tf {
                    let key = (sp, doc_idx);
                    if !first_group && !scores.contains_key(&key) {
                        continue;
                    }
                    let dl = docs[doc_idx as usize].weighted_len;
                    let denom = wtf + BM25_K1 * (1.0 - BM25_B + BM25_B * dl / avg_wlen);
                    let term_score = idf * ((wtf * (BM25_K1 + 1.0)) / denom) as f64;
                    let prev = if first_group {
                        0.0
                    } else {
                        scores.get(&key).copied().unwrap_or(0.0)
                    };
                    next_scores.insert(key, prev + term_score);
                }
            }
            if next_scores.is_empty() {
                return Vec::new();
            }
            scores = next_scores;
            first_group = false;
        }

        let mut ranked: Vec<(f64, &SearchDoc)> = scores
            .into_iter()
            .filter_map(|((sp, di), score)| {
                let doc = &scope[sp].docs[di as usize];
                Self::matches_facets(doc, query).then_some((score, doc))
            })
            .collect();

        ranked.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.record_id.cmp(&b.1.record_id))
        });
        ranked.truncate(safe_limit);

        ranked
            .into_iter()
            .map(|(score, d)| {
                json!({
                    "graph_id": d.graph_id,
                    "record_id": d.record_id,
                    "record_type": d.record_type,
                    "node_type": if d.record_type == "node" { d.entity_type.clone() } else { None },
                    "entity_type": d.entity_type,
                    "edge_rel": d.edge_rel,
                    "label": d.label,
                    "status": d.status,
                    "polarity": d.polarity,
                    "evidence_tier": d.evidence_tier,
                    "confidence": d.confidence,
                    "summary_snippet": make_snippet(&d.summary, &highlight_terms),
                    "score": (score * 10_000.0).round() / 10_000.0,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::ingest_partition;

    #[test]
    fn synonym_query_matches_expanded_word_and_vice_versa() {
        let jsonl = br#"{"record_type":"_meta","graph_id":"g","title":"G"}
{"record_type":"node","id":"concept:a","type":"concept","label":"EDTA Test","summary":"Fails because copper strips out without buffer","source":"s","confidence":0.9,"evidence_tier":"primary_empirical","valid_from":"2026-01-01","recorded_at":"2026-01-01T00:00:00Z","status":"active"}
{"record_type":"node","id":"concept:b","type":"concept","label":"PascalNode","summary":"HighContextContractionApproach cfg check","source":"s","confidence":0.8,"evidence_tier":"tool_output","valid_from":"2026-01-01","recorded_at":"2026-01-01T00:00:00Z","status":"active"}"#;
        let part = ingest_partition("g", "graphs/g.jsonl", jsonl, &[], None);
        let mut idx = SearchIndex::default();
        idx.replace_partition("g", &part);

        // Searching "bc" MUST find "because", and "w/o" MUST find "without"!
        let hits_bc = idx.search(&SearchQuery { q: "bc", limit: 10, ..Default::default() });
        assert_eq!(hits_bc.len(), 1);
        assert_eq!(hits_bc[0]["record_id"], "concept:a");
        assert!(hits_bc[0]["score"].as_f64().unwrap() > 0.0);

        let hits_wo = idx.search(&SearchQuery { q: "w/o", limit: 10, ..Default::default() });
        assert_eq!(hits_wo.len(), 1);
        assert_eq!(hits_wo[0]["record_id"], "concept:a");

        // Searching "config" finds "cfg"
        let hits_cfg = idx.search(&SearchQuery { q: "config", limit: 10, ..Default::default() });
        assert_eq!(hits_cfg.len(), 1);
        assert_eq!(hits_cfg[0]["record_id"], "concept:b");

        // PascalCase boundary matching
        let hits_ctx = idx.search(&SearchQuery { q: "contraction", limit: 10, ..Default::default() });
        assert_eq!(hits_ctx.len(), 1);
        assert_eq!(hits_ctx[0]["record_id"], "concept:b");
    }
}
