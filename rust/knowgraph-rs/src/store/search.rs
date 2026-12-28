//! Compact in-memory inverted full-text search index with prefix matching, BM25 ranking, and facets.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::compiler::fold::GraphState;
use crate::store::cold_store::ColdRecordStore;

#[derive(Debug, Clone)]
pub struct SearchDoc {
    pub graph_id: String,
    pub record_id: String,
    pub record_type: String,
    pub node_type: Option<String>,
    pub edge_rel: Option<String>,
    pub label: String,
    pub status: Option<String>,
    pub polarity: Option<String>,
    pub evidence_tier: Option<String>,
    pub confidence: Option<f64>,
    pub delta_state: String,
    pub summary: String,
    pub doc_len: usize,
}

#[derive(Debug, Clone, Default)]
struct SlugSearchIndex {
    docs: Vec<SearchDoc>,
    /// Sorted term -> list of (doc_idx, term_freq)
    postings: BTreeMap<String, Vec<(usize, u32)>>,
    total_doc_len: usize,
}

#[derive(Debug, Clone, Default)]
pub struct SearchIndex {
    per_slug: BTreeMap<String, Arc<SlugSearchIndex>>,
    cold_slugs: BTreeMap<String, Arc<dyn ColdRecordStore>>,
    total_docs: usize,
    total_doc_len: usize,
}

fn s8_abbrev_expansion(token: &str) -> Option<&'static str> {
    match token {
        "bc" => Some("because"),
        "eg" => Some("example"),
        "cfg" => Some("config"),
        "env" => Some("environment"),
        "db" => Some("database"),
        "fn" => Some("function"),
        "param" => Some("parameter"),
        "repo" => Some("repository"),
        "msg" => Some("message"),
        "doc" => Some("document"),
        "dir" => Some("directory"),
        "max" => Some("maximum"),
        "min" => Some("minimum"),
        "avg" => Some("average"),
        "vs" => Some("versus"),
        "btw" => Some("between"),
        "conc" => Some("concentration"),
        "regex" => Some("regular"),
        "async" => Some("asynchronous"),
        _ => None,
    }
}

fn push_pascal_parts(raw: &str, out: &mut Vec<String>) {
    let chars: Vec<char> = raw.chars().collect();
    if chars.is_empty() {
        return;
    }
    let mut start = 0usize;
    for i in 1..chars.len() {
        let prev = chars[i - 1];
        let cur = chars[i];
        let next = chars.get(i + 1).copied();
        let lower_to_upper = (prev.is_lowercase() || prev.is_ascii_digit()) && cur.is_uppercase();
        let acronym_end =
            prev.is_uppercase() && cur.is_uppercase() && next.is_some_and(|n| n.is_lowercase());
        if lower_to_upper || acronym_end {
            let seg: String = chars[start..i].iter().collect();
            let lc = seg.to_lowercase();
            if !lc.is_empty() {
                out.push(lc);
            }
            start = i;
        }
    }
    let seg: String = chars[start..].iter().collect();
    let lc = seg.to_lowercase();
    if !lc.is_empty() {
        out.push(lc);
    }
}

fn flush_raw_token(raw: &str, tokens: &mut Vec<String>) {
    if raw.is_empty() {
        return;
    }
    let lowered = raw.to_lowercase();
    if lowered == "w/o" {
        tokens.push("w/o".to_string());
        tokens.push("without".to_string());
        return;
    }
    if lowered == "w/" {
        tokens.push("w/".to_string());
        tokens.push("with".to_string());
        return;
    }
    let mut emitted: Vec<String> = Vec::new();
    emitted.push(lowered.clone());
    // Split snake_case segments and PascalCase/camelCase boundaries inside each segment.
    if raw.contains('_') {
        for part in raw.split('_').filter(|p| !p.is_empty()) {
            let part_lc = part.to_lowercase();
            if part_lc != lowered {
                emitted.push(part_lc);
            }
            let mut sub = Vec::new();
            push_pascal_parts(part, &mut sub);
            if sub.len() > 1 {
                emitted.extend(sub);
            }
        }
    } else {
        let mut sub = Vec::new();
        push_pascal_parts(raw, &mut sub);
        if sub.len() > 1 {
            emitted.extend(sub);
        }
    }
    for tok in emitted {
        if let Some(exp) = s8_abbrev_expansion(&tok) {
            if !tokens.contains(&exp.to_string()) {
                tokens.push(exp.to_string());
            }
        }
        tokens.push(tok);
    }
}

fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut cur = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        // Handle Section 8 slash abbreviations: "w/o" and "w/"
        if (ch == 'w' || ch == 'W') && cur.is_empty() && chars.get(i + 1) == Some(&'/') {
            if chars.get(i + 2).is_some_and(|c| *c == 'o' || *c == 'O')
                && chars.get(i + 3).is_none_or(|c| !c.is_alphanumeric())
            {
                flush_raw_token("w/o", &mut tokens);
                i += 3;
                continue;
            }
            if chars.get(i + 2).is_none_or(|c| !c.is_alphanumeric()) {
                flush_raw_token("w/", &mut tokens);
                i += 2;
                continue;
            }
        }
        if ch.is_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else if !cur.is_empty() {
            flush_raw_token(&cur, &mut tokens);
            cur.clear();
        }
        i += 1;
    }
    if !cur.is_empty() {
        flush_raw_token(&cur, &mut tokens);
    }
    tokens
}

fn flatten_value_text(val: &Value, parts: &mut Vec<String>) {
    match val {
        Value::Null | Value::Bool(_) => {}
        Value::Number(n) => parts.push(n.to_string()),
        Value::String(s) => parts.push(s.clone()),
        Value::Array(arr) => {
            for item in arr {
                flatten_value_text(item, parts);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                parts.push(k.clone());
                flatten_value_text(v, parts);
            }
        }
    }
}

fn make_snippet(summary: &str, query_tokens: &[String]) -> String {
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
        .map(|(idx, w)| {
            let lw = w.to_lowercase();
            let matched = query_tokens.iter().any(|qt| lw.starts_with(qt.as_str()));
            if matched {
                if first_hit.is_none() {
                    first_hit = Some(idx);
                }
                format!("[{w}]")
            } else {
                (*w).to_string()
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

#[derive(Debug, Default)]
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

enum DocRef<'a> {
    Borrowed(&'a SearchDoc),
    Owned(Box<SearchDoc>),
}

impl<'a> DocRef<'a> {
    fn as_doc(&self) -> &SearchDoc {
        match self {
            DocRef::Borrowed(d) => d,
            DocRef::Owned(d) => d.as_ref(),
        }
    }
}

fn build_slug_index(slug: &str, state: &GraphState) -> SlugSearchIndex {
    let mut docs = Vec::with_capacity(state.nodes.len() + state.edges.len() + state.conflicts.len());
    let mut postings: BTreeMap<String, Vec<(usize, u32)>> = BTreeMap::new();
    let mut total_doc_len = 0usize;

    // Nodes
    for (nid, nrec) in &state.nodes {
        let d = &nrec.data;
        let label = d
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or(nid)
            .to_string();
        let summary = d
            .get("summary")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let aliases = d
            .get("aliases")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let mut prop_parts = Vec::new();
        if let Some(p) = d.get("properties") {
            flatten_value_text(p, &mut prop_parts);
        }
        let combined = format!("{label} {aliases} {summary} {}", prop_parts.join(" "));
        let tokens = tokenize(&combined);
        let doc_idx = docs.len();
        total_doc_len += tokens.len();
        add_doc_postings(doc_idx, &tokens, &mut postings);

        docs.push(SearchDoc {
            graph_id: slug.to_string(),
            record_id: nid.clone(),
            record_type: "node".to_string(),
            node_type: d.get("type").and_then(|v| v.as_str()).map(|s| s.to_string()),
            edge_rel: None,
            label,
            status: d.get("status").and_then(|v| v.as_str()).map(|s| s.to_string()),
            polarity: None,
            evidence_tier: d
                .get("evidence_tier")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            confidence: d.get("confidence").and_then(|v| v.as_f64()),
            delta_state: nrec.delta_state.clone(),
            summary,
            doc_len: tokens.len(),
        });
    }

    // Edges
    for (eid, erec) in &state.edges {
        let d = &erec.data;
        let src = d.get("src").and_then(|v| v.as_str()).unwrap_or("");
        let rel = d.get("rel").and_then(|v| v.as_str()).unwrap_or("");
        let dst = d.get("dst").and_then(|v| v.as_str()).unwrap_or("");
        let label = format!("{src} {rel} {dst}");
        let summary = d
            .get("properties")
            .and_then(|p| p.get("evidence_excerpt"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut prop_parts = Vec::new();
        if let Some(p) = d.get("properties") {
            flatten_value_text(p, &mut prop_parts);
        }
        let combined = format!("{label} {summary} {}", prop_parts.join(" "));
        let tokens = tokenize(&combined);
        let doc_idx = docs.len();
        total_doc_len += tokens.len();
        add_doc_postings(doc_idx, &tokens, &mut postings);

        docs.push(SearchDoc {
            graph_id: slug.to_string(),
            record_id: eid.clone(),
            record_type: "edge".to_string(),
            node_type: None,
            edge_rel: Some(rel.to_string()),
            label,
            status: d.get("status").and_then(|v| v.as_str()).map(|s| s.to_string()),
            polarity: d.get("polarity").and_then(|v| v.as_str()).map(|s| s.to_string()),
            evidence_tier: d
                .get("evidence_tier")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            confidence: d.get("confidence").and_then(|v| v.as_f64()),
            delta_state: erec.delta_state.clone(),
            summary,
            doc_len: tokens.len(),
        });
    }

    // Conflicts
    for (cid, crec) in &state.conflicts {
        let d = &crec.data;
        let refs = d
            .get("refs")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let summary = d
            .get("note")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let rnote = d
            .get("resolution_note")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let combined = format!("{cid} {refs} {summary} {rnote}");
        let tokens = tokenize(&combined);
        let doc_idx = docs.len();
        total_doc_len += tokens.len();
        add_doc_postings(doc_idx, &tokens, &mut postings);

        docs.push(SearchDoc {
            graph_id: slug.to_string(),
            record_id: cid.clone(),
            record_type: "conflict".to_string(),
            node_type: d.get("kind").and_then(|v| v.as_str()).map(|s| s.to_string()),
            edge_rel: None,
            label: cid.clone(),
            status: d.get("status").and_then(|v| v.as_str()).map(|s| s.to_string()),
            polarity: None,
            evidence_tier: None,
            confidence: None,
            delta_state: crec.delta_state.clone(),
            summary,
            doc_len: tokens.len(),
        });
    }

    SlugSearchIndex {
        docs,
        postings,
        total_doc_len,
    }
}

fn search_doc_from_record_json(
    slug: &str,
    record_id: &str,
    delta_state: &str,
    d: &Map<String, Value>,
) -> Option<SearchDoc> {
    let rtype = d
        .get("record_type")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| {
            if record_id == "_meta" {
                "_meta"
            } else if d.contains_key("src") && d.contains_key("dst") {
                "edge"
            } else if d.contains_key("kind") && d.contains_key("refs") {
                "conflict"
            } else {
                "node"
            }
        });

    match rtype {
        "node" => {
            let label = d
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or(record_id)
                .to_string();
            let summary = d
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some(SearchDoc {
                graph_id: slug.to_string(),
                record_id: record_id.to_string(),
                record_type: "node".to_string(),
                node_type: d.get("type").and_then(|v| v.as_str()).map(|s| s.to_string()),
                edge_rel: None,
                label,
                status: d.get("status").and_then(|v| v.as_str()).map(|s| s.to_string()),
                polarity: None,
                evidence_tier: d
                    .get("evidence_tier")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                confidence: d.get("confidence").and_then(|v| v.as_f64()),
                delta_state: delta_state.to_string(),
                summary,
                doc_len: 0,
            })
        }
        "edge" => {
            let src = d.get("src").and_then(|v| v.as_str()).unwrap_or("");
            let rel = d.get("rel").and_then(|v| v.as_str()).unwrap_or("");
            let dst = d.get("dst").and_then(|v| v.as_str()).unwrap_or("");
            let label = format!("{src} {rel} {dst}");
            let summary = d
                .get("properties")
                .and_then(|p| p.get("evidence_excerpt"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some(SearchDoc {
                graph_id: slug.to_string(),
                record_id: record_id.to_string(),
                record_type: "edge".to_string(),
                node_type: None,
                edge_rel: Some(rel.to_string()),
                label,
                status: d.get("status").and_then(|v| v.as_str()).map(|s| s.to_string()),
                polarity: d.get("polarity").and_then(|v| v.as_str()).map(|s| s.to_string()),
                evidence_tier: d
                    .get("evidence_tier")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                confidence: d.get("confidence").and_then(|v| v.as_f64()),
                delta_state: delta_state.to_string(),
                summary,
                doc_len: 0,
            })
        }
        "conflict" => {
            let summary = d
                .get("note")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some(SearchDoc {
                graph_id: slug.to_string(),
                record_id: record_id.to_string(),
                record_type: "conflict".to_string(),
                node_type: d.get("kind").and_then(|v| v.as_str()).map(|s| s.to_string()),
                edge_rel: None,
                label: record_id.to_string(),
                status: d.get("status").and_then(|v| v.as_str()).map(|s| s.to_string()),
                polarity: None,
                evidence_tier: None,
                confidence: None,
                delta_state: delta_state.to_string(),
                summary,
                doc_len: 0,
            })
        }
        _ => None,
    }
}

impl SearchIndex {
    pub fn build<'a>(folded_states: impl Iterator<Item = &'a GraphState>) -> Self {
        let mut idx = Self::default();
        for state in folded_states {
            idx.replace_slug(&state.slug, state);
        }
        idx
    }

    pub fn replace_slug(&mut self, slug: &str, state: &GraphState) {
        self.remove_slug(slug);
        let slug_idx = build_slug_index(slug, state);
        self.total_docs += slug_idx.docs.len();
        self.total_doc_len += slug_idx.total_doc_len;
        self.per_slug.insert(slug.to_string(), Arc::new(slug_idx));
    }

    pub fn register_cold_slug(&mut self, slug: &str, cold: Arc<dyn ColdRecordStore>) {
        self.remove_slug(slug);
        self.cold_slugs.insert(slug.to_string(), cold);
    }

    pub fn remove_slug(&mut self, slug: &str) {
        if let Some(old) = self.per_slug.remove(slug) {
            self.total_docs = self.total_docs.saturating_sub(old.docs.len());
            self.total_doc_len = self.total_doc_len.saturating_sub(old.total_doc_len);
        }
        self.cold_slugs.remove(slug);
    }

    pub fn is_slug_in_ram(&self, slug: &str) -> bool {
        self.per_slug.contains_key(slug)
    }

    pub fn is_slug_cold(&self, slug: &str) -> bool {
        self.cold_slugs.contains_key(slug)
    }

    pub fn slug_ptr_eq(&self, other: &Self, slug: &str) -> bool {
        match (self.per_slug.get(slug), other.per_slug.get(slug)) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn matches_facets(doc: &SearchDoc, q: &SearchQuery<'_>) -> bool {
        if let Some(g) = q.graph {
            if doc.graph_id != g {
                return false;
            }
        }
        if let Some(rt) = q.record_type {
            if doc.record_type != rt {
                return false;
            }
        }
        if let Some(nt) = q.node_type {
            if doc.node_type.as_deref() != Some(nt) {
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
                Some(c) if c >= mc => {}
                _ => return false,
            }
        }
        true
    }

    pub fn search(&self, query: &SearchQuery<'_>) -> Vec<Value> {
        let safe_limit = query.limit.clamp(1, 200);
        let q_tokens: Vec<String> = tokenize(query.q).into_iter().take(12).collect();

        let ram_slugs: Vec<(&str, &Arc<SlugSearchIndex>)> = match query.graph {
            Some(slug) => self
                .per_slug
                .get_key_value(slug)
                .map(|(k, v)| vec![(k.as_str(), v)])
                .unwrap_or_default(),
            None => self
                .per_slug
                .iter()
                .map(|(k, v)| (k.as_str(), v))
                .collect(),
        };

        let cold_slugs: Vec<(&str, &Arc<dyn ColdRecordStore>)> = match query.graph {
            Some(slug) => self
                .cold_slugs
                .get_key_value(slug)
                .map(|(k, v)| vec![(k.as_str(), v)])
                .unwrap_or_default(),
            None => self
                .cold_slugs
                .iter()
                .map(|(k, v)| (k.as_str(), v))
                .collect(),
        };

        if q_tokens.is_empty() {
            let mut matched: Vec<DocRef<'_>> = Vec::new();
            for &(_, sidx) in &ram_slugs {
                for d in &sidx.docs {
                    if Self::matches_facets(d, query) {
                        matched.push(DocRef::Borrowed(d));
                    }
                }
            }

            let fetch_limit = (safe_limit * 4).clamp(64, 500);
            for &(slug, cold) in &cold_slugs {
                for rec_id in cold.list_ids(fetch_limit) {
                    let Some(payload) = cold.get_payload(&rec_id) else {
                        continue;
                    };
                    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&payload) else {
                        continue;
                    };
                    let delta_state = cold
                        .get_delta_state(&rec_id)
                        .unwrap_or_else(|| "base".to_string());
                    let Some(doc) =
                        search_doc_from_record_json(slug, &rec_id, &delta_state, &map)
                    else {
                        continue;
                    };
                    if Self::matches_facets(&doc, query) {
                        matched.push(DocRef::Owned(Box::new(doc)));
                    }
                }
            }

            matched.sort_by(|a, b| {
                let da = a.as_doc();
                let db = b.as_doc();
                match (da.confidence, db.confidence) {
                    (Some(ca), Some(cb)) => cb
                        .partial_cmp(&ca)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| da.record_id.cmp(&db.record_id)),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => da.record_id.cmp(&db.record_id),
                }
            });

            return matched
                .into_iter()
                .take(safe_limit)
                .map(|dr| {
                    let d = dr.as_doc();
                    json!({
                        "graph_id": d.graph_id,
                        "record_id": d.record_id,
                        "record_type": d.record_type,
                        "node_type": d.node_type,
                        "edge_rel": d.edge_rel,
                        "label": d.label,
                        "status": d.status,
                        "polarity": d.polarity,
                        "evidence_tier": d.evidence_tier,
                        "confidence": d.confidence,
                        "delta_state": d.delta_state,
                    })
                })
                .collect();
        }

        let mut merged_hits: Vec<(f64, DocRef<'_>)> = Vec::new();

        if !ram_slugs.is_empty() {
            let n_docs = self.total_docs.max(1) as f64;
            let avg_doc_len = (self.total_doc_len as f64 / n_docs).max(1.0);
            let k1 = 1.2_f64;
            let b = 0.75_f64;

            let mut candidate_set: Option<HashSet<(usize, usize)>> = None;
            let mut token_scores: Vec<HashMap<(usize, usize), f64>> =
                Vec::with_capacity(q_tokens.len());

            for qt in &q_tokens {
                let mut per_slug_tf: Vec<(usize, HashMap<usize, u32>)> = Vec::new();
                let mut df_count = 0usize;

                for (s_pos, &(_, sidx)) in ram_slugs.iter().enumerate() {
                    let mut doc_tf: HashMap<usize, u32> = HashMap::new();
                    for (term, plist) in sidx.postings.range(qt.clone()..) {
                        if !term.starts_with(qt.as_str()) {
                            break;
                        }
                        for &(doc_idx, tf) in plist {
                            *doc_tf.entry(doc_idx).or_insert(0) += tf;
                        }
                    }
                    if !doc_tf.is_empty() {
                        df_count += doc_tf.len();
                        per_slug_tf.push((s_pos, doc_tf));
                    }
                }

                if df_count == 0 {
                    candidate_set = Some(HashSet::new());
                    break;
                }

                let df = df_count as f64;
                let idf = ((n_docs - df + 0.5) / (df + 0.5) + 1.0).ln();
                let mut scores = HashMap::with_capacity(df_count);
                let mut doc_ids = HashSet::with_capacity(df_count);

                for (s_pos, doc_tf) in per_slug_tf {
                    let docs = &ram_slugs[s_pos].1.docs;
                    for (doc_idx, tf) in doc_tf {
                        let key = (s_pos, doc_idx);
                        doc_ids.insert(key);
                        let dl = docs[doc_idx].doc_len as f64;
                        let tf_f = tf as f64;
                        let bm25 = idf
                            * ((tf_f * (k1 + 1.0))
                                / (tf_f + k1 * (1.0 - b + b * dl / avg_doc_len)));
                        scores.insert(key, bm25);
                    }
                }

                candidate_set = match candidate_set {
                    None => Some(doc_ids),
                    Some(prev) => Some(prev.intersection(&doc_ids).copied().collect()),
                };
                if candidate_set.as_ref().is_some_and(HashSet::is_empty) {
                    break;
                }
                token_scores.push(scores);
            }

            for (s_pos, doc_idx) in candidate_set.unwrap_or_default() {
                let d = &ram_slugs[s_pos].1.docs[doc_idx];
                if !Self::matches_facets(d, query) {
                    continue;
                }
                let total: f64 = token_scores
                    .iter()
                    .map(|m| m.get(&(s_pos, doc_idx)).copied().unwrap_or(0.0))
                    .sum();
                // Negate to match SQLite FTS5 bm25() convention (lower = better)
                merged_hits.push((-total, DocRef::Borrowed(d)));
            }
        }

        if !cold_slugs.is_empty() {
            let fetch_limit = (safe_limit * 4).clamp(64, 500);
            for &(slug, cold) in &cold_slugs {
                for (rec_id, bm25_rank) in cold.search_scored(query.q, fetch_limit) {
                    let Some(payload) = cold.get_payload(&rec_id) else {
                        continue;
                    };
                    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&payload) else {
                        continue;
                    };
                    let delta_state = cold
                        .get_delta_state(&rec_id)
                        .unwrap_or_else(|| "base".to_string());
                    let Some(doc) =
                        search_doc_from_record_json(slug, &rec_id, &delta_state, &map)
                    else {
                        continue;
                    };
                    if !Self::matches_facets(&doc, query) {
                        continue;
                    }
                    let rank = if bm25_rank > 0.0 {
                        -bm25_rank
                    } else {
                        bm25_rank
                    };
                    merged_hits.push((rank, DocRef::Owned(Box::new(doc))));
                }
            }
        }

        merged_hits.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.as_doc().record_id.cmp(&b.1.as_doc().record_id))
        });

        merged_hits
            .into_iter()
            .take(safe_limit)
            .map(|(rank, dr)| {
                let d = dr.as_doc();
                json!({
                    "graph_id": d.graph_id,
                    "record_id": d.record_id,
                    "record_type": d.record_type,
                    "node_type": d.node_type,
                    "edge_rel": d.edge_rel,
                    "label": d.label,
                    "status": d.status,
                    "polarity": d.polarity,
                    "evidence_tier": d.evidence_tier,
                    "confidence": d.confidence,
                    "delta_state": d.delta_state,
                    "summary_snippet": make_snippet(&d.summary, &q_tokens),
                    "rank": rank,
                })
            })
            .collect()
    }
}

fn add_doc_postings(
    doc_idx: usize,
    tokens: &[String],
    postings: &mut BTreeMap<String, Vec<(usize, u32)>>,
) {
    let mut tf_map: HashMap<&str, u32> = HashMap::new();
    for t in tokens {
        *tf_map.entry(t.as_str()).or_insert(0) += 1;
    }
    for (term, tf) in tf_map {
        postings
            .entry(term.to_string())
            .or_default()
            .push((doc_idx, tf));
    }
}

#[cfg(test)]
mod s8_tokenizer_tests {
    use super::tokenize;

    #[test]
    fn test_s8_pascal_snake_and_abbreviations() {
        let pascal = tokenize("HighContextContractionApproach");
        assert!(pascal.contains(&"high".to_string()));
        assert!(pascal.contains(&"context".to_string()));
        assert!(pascal.contains(&"contraction".to_string()));
        assert!(pascal.contains(&"approach".to_string()));

        let snake = tokenize("compound:ahk_cu");
        assert!(snake.contains(&"ahk".to_string()));
        assert!(snake.contains(&"cu".to_string()));

        let abbrev = tokenize("w/o EDTA bc pH cfg conc");
        assert!(abbrev.contains(&"without".to_string()));
        assert!(abbrev.contains(&"because".to_string()));
        assert!(abbrev.contains(&"config".to_string()));
        assert!(abbrev.contains(&"concentration".to_string()));
    }
}
