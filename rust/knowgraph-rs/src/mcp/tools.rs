//! Read-only MCP tool definitions and JSON-RPC 2.0 dispatcher for knowgraph-rs.
//!
//! All 6 exposed tools operate strictly in-memory against an immutable `CompiledStore`.
//! Zero write-back to `knowledge-graphs/` is ever performed.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};

use crate::engine::delta_studio::validate_and_preview_delta;
use crate::models::{DeltaActor, DeltaDraftRequest};
use crate::store::compiled::CompiledStore;
use crate::store::search::SearchQuery;
use crate::VERSION;

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Return the JSON schema descriptors for all 6 read-only MCP tools.
pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_graphs",
            "description": "List all compiled knowledge graphs with slug, title, domain, node/edge/conflict/delta counts, and audit summary counts.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "search_kg",
            "description": "Run BM25 full-text search across folded nodes, edges, and conflicts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query string."
                    },
                    "slug": {
                        "type": "string",
                        "description": "Optional graph slug to restrict search scope."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 20,
                        "description": "Maximum number of results to return (clamped to 1..=100)."
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        },
        {
            "name": "get_ego",
            "description": "Extract a k-hop ego neighborhood around a node using BFS over incident edges.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slug": {
                        "type": "string",
                        "description": "Graph slug containing the center node."
                    },
                    "node_id": {
                        "type": "string",
                        "description": "Canonical node ID (e.g. concept:example)."
                    },
                    "hops": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 4,
                        "default": 1,
                        "description": "Neighborhood radius in hops (clamped to 1..=4)."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["folded", "canonical"],
                        "default": "folded",
                        "description": "Graph view mode: folded (default) or canonical."
                    }
                },
                "required": ["slug", "node_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "get_conflicts",
            "description": "Return unresolved (open) epistemic conflicts plus RULE_TRUTH / index_drift audit findings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slug": {
                        "type": "string",
                        "description": "Optional graph slug to filter conflicts and drift findings."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "get_audit",
            "description": "Return the schema v1.1.1 hygiene audit report (folded mode) for one graph or the whole repository.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slug": {
                        "type": "string",
                        "description": "Optional graph slug. Omit for repository-wide audit."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "validate_delta",
            "description": "Dry-run Delta Studio validation against a graph. Returns schema errors, warnings, and preview diff with zero write-back.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slug": {
                        "type": "string",
                        "description": "Target graph slug."
                    },
                    "operations": {
                        "type": "array",
                        "items": { "type": "object" },
                        "description": "List of delta operation objects to validate."
                    },
                    "actor": {
                        "type": "string",
                        "enum": ["user", "gemini", "script"],
                        "default": "user",
                        "description": "Optional actor name (default: user)."
                    },
                    "source_chat": {
                        "type": "string",
                        "description": "Optional provenance identifier for _delta_meta.source_chat."
                    },
                    "summary": {
                        "type": "string",
                        "description": "Optional human summary for _delta_meta.summary."
                    },
                    "auto_canonicalize_symmetric": {
                        "type": "boolean",
                        "default": true,
                        "description": "Canonicalize symmetric edge endpoints automatically (default: true)."
                    }
                },
                "required": ["slug", "operations"],
                "additionalProperties": false
            }
        }
    ])
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

/// Dispatch a single raw JSON-RPC 2.0 message against an immutable `CompiledStore`.
///
/// Returns `None` for notifications (messages without an `id` field).
pub fn handle_jsonrpc_message(store: &CompiledStore, raw_line: &str) -> Option<Value> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let req: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(err) => {
            return Some(jsonrpc_error(
                Value::Null,
                -32700,
                &format!("Parse error: {err}"),
            ));
        }
    };

    let Some(obj) = req.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };

    // Notifications omit `id` and expect no response.
    let id = match obj.get("id") {
        Some(v) => v.clone(),
        None => {
            if let Some(method) = obj.get("method").and_then(|v| v.as_str()) {
                tracing::debug!(method, "Received MCP notification");
            }
            return None;
        }
    };

    let Some(method) = obj.get("method").and_then(|v| v.as_str()) else {
        return Some(jsonrpc_error(id, -32600, "Invalid Request: missing method"));
    };

    match method {
        "initialize" => Some(jsonrpc_result(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "knowgraph-rs",
                    "version": VERSION,
                }
            }),
        )),
        "notifications/initialized" => Some(jsonrpc_result(id, json!({}))),
        "ping" => Some(jsonrpc_result(id, json!({}))),
        "tools/list" => Some(jsonrpc_result(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => {
            let params = obj.get("params").and_then(|v| v.as_object());
            let Some(name) = params
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                return Some(jsonrpc_error(
                    id,
                    -32602,
                    "Invalid params: missing tool name",
                ));
            };

            let args = params
                .and_then(|p| p.get("arguments"))
                .and_then(|v| v.as_object());

            let outcome = call_tool(store, name, args);
            let result = match outcome {
                Ok(payload) => {
                    let text = serde_json::to_string_pretty(&payload)
                        .unwrap_or_else(|_| payload.to_string());
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false,
                    })
                }
                Err(err_msg) => json!({
                    "content": [{ "type": "text", "text": err_msg }],
                    "isError": true,
                }),
            };
            Some(jsonrpc_result(id, result))
        }
        other => Some(jsonrpc_error(
            id,
            -32601,
            &format!("Method not found: {other}"),
        )),
    }
}

fn call_tool(
    store: &CompiledStore,
    name: &str,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    match name {
        "list_graphs" => Ok(tool_list_graphs(store)),
        "search_kg" => tool_search_kg(store, args),
        "get_ego" => tool_get_ego(store, args),
        "get_conflicts" => tool_get_conflicts(store, args),
        "get_audit" => tool_get_audit(store, args),
        "validate_delta" => tool_validate_delta(store, args),
        other => Err(format!("Unknown tool: {other}")),
    }
}

fn tool_list_graphs(store: &CompiledStore) -> Value {
    let mut graphs = Vec::with_capacity(store.slugs.len());
    for (slug, sdata) in &store.slugs {
        let m = &sdata.meta_summary;
        let a = &sdata.folded.audit_summary;
        graphs.push(json!({
            "slug": slug,
            "graph_id": m.graph_id,
            "title": m.title,
            "domain": m.domain,
            "updated_at": m.updated_at,
            "summary": m.summary,
            "node_count": m.node_count,
            "edge_count": m.edge_count,
            "conflict_count": m.conflict_count,
            "open_conflict_count": m.open_conflict_count,
            "delta_count": m.delta_count,
            "audit": {
                "status": a.get("status").cloned().unwrap_or(json!("unknown")),
                "fail_count": a.get("fail_count").and_then(|v| v.as_u64()).unwrap_or(0),
                "warn_count": a.get("warn_count").and_then(|v| v.as_u64()).unwrap_or(0),
                "info_count": a.get("info_count").and_then(|v| v.as_u64()).unwrap_or(0),
            }
        }));
    }
    json!({
        "read_only": true,
        "schema_version": store.schema_version,
        "count": graphs.len(),
        "graphs": graphs,
    })
}

fn tool_search_kg(
    store: &CompiledStore,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let query = args
        .and_then(|a| a.get("query"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing or empty required argument: query".to_string())?;

    let slug = args
        .and_then(|a| a.get("slug"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(s) = slug {
        if !store.slugs.contains_key(s) {
            return Err(format!("Unknown graph slug: {s}"));
        }
    }

    let limit = args
        .and_then(|a| a.get("limit"))
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, 100))
        .unwrap_or(20);

    let results = store.search_index.search(&SearchQuery {
        q: query,
        graph: slug,
        limit,
        ..Default::default()
    });

    Ok(json!({
        "query": query,
        "slug": slug,
        "limit": limit,
        "count": results.len(),
        "results": results,
    }))
}

fn tool_get_ego(
    store: &CompiledStore,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let slug = args
        .and_then(|a| a.get("slug"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing or empty required argument: slug".to_string())?;

    let node_id = args
        .and_then(|a| a.get("node_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing or empty required argument: node_id".to_string())?;

    let hops = args
        .and_then(|a| a.get("hops"))
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, 4))
        .unwrap_or(1);

    let mode = args
        .and_then(|a| a.get("mode"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("folded");

    if mode != "folded" && mode != "canonical" {
        return Err(format!(
            "Invalid mode '{mode}': expected 'folded' or 'canonical'"
        ));
    }

    let sdata = store
        .slugs
        .get(slug)
        .ok_or_else(|| format!("Unknown graph slug: {slug}"))?;

    let mdata = if mode == "canonical" {
        &sdata.canonical
    } else {
        &sdata.folded
    };

    let center_rec = mdata
        .records
        .get(node_id)
        .ok_or_else(|| format!("Unknown node_id '{node_id}' in graph '{slug}' ({mode})"))?;

    if center_rec.record_type != "node" {
        return Err(format!(
            "Record '{node_id}' in graph '{slug}' is a '{}', not a node",
            center_rec.record_type
        ));
    }

    let mut visited: HashMap<String, usize> = HashMap::new();
    let mut edge_id_set: HashSet<String> = HashSet::new();

    if let Some(ref csr) = mdata.csr_topology {
        if let Some(start_idx) = csr.node_index(node_id) {
            let num_nodes = csr.node_ids.len();
            let mut dists = vec![usize::MAX; num_nodes];
            dists[start_idx as usize] = 0;
            let mut queue = VecDeque::new();
            queue.push_back(start_idx);
            let mut seen_nodes = vec![start_idx];

            while let Some(cur) = queue.pop_front() {
                let d = dists[cur as usize];
                if d >= hops {
                    continue;
                }
                for (nxt, _eidx) in csr.incident_entries(cur) {
                    if dists[nxt as usize] == usize::MAX {
                        dists[nxt as usize] = d + 1;
                        seen_nodes.push(nxt);
                        queue.push_back(nxt);
                    }
                }
            }

            for &u in &seen_nodes {
                if let Some(nid) = csr.node_id(u) {
                    visited.insert(nid.to_string(), dists[u as usize]);
                }
                for (v, eidx) in csr.incident_entries(u) {
                    if dists[v as usize] != usize::MAX {
                        if let Some(eid) = csr.edge_id(eidx) {
                            edge_id_set.insert(eid.to_string());
                        }
                    }
                }
            }
        } else {
            visited.insert(node_id.to_string(), 0);
        }
    } else {
        visited.insert(node_id.to_string(), 0);
        let mut queue = VecDeque::new();
        queue.push_back((node_id.to_string(), 0usize));

        while let Some((cur, dist)) = queue.pop_front() {
            if dist >= hops {
                continue;
            }
            if let Some(edges) = mdata.incident_edges.get(cur.as_str()) {
                for edge in edges {
                    let nxt = edge.other_id.as_str();
                    if !visited.contains_key(nxt) {
                        visited.insert(nxt.to_string(), dist + 1);
                        queue.push_back((nxt.to_string(), dist + 1));
                    }
                }
            }
        }

        for nid in visited.keys() {
            if let Some(edges) = mdata.incident_edges.get(nid.as_str()) {
                for edge in edges {
                    if visited.contains_key(edge.src.as_str())
                        && visited.contains_key(edge.dst.as_str())
                    {
                        edge_id_set.insert(edge.id.clone());
                    }
                }
            }
        }
    }

    let mut node_ids: Vec<String> = visited.keys().cloned().collect();
    node_ids.sort();

    let mut nodes = Vec::with_capacity(node_ids.len());
    for nid in &node_ids {
        let dist = visited.get(nid).copied().unwrap_or(0);
        if let Some(rec) = mdata.records.get(nid.as_str()) {
            let record_map = mdata.resolve_record_map(rec);
            let summary = record_map
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            nodes.push(json!({
                "id": rec.record_id,
                "node_type": rec.node_type,
                "label": rec.label,
                "summary": summary,
                "status": rec.status,
                "polarity": rec.polarity,
                "confidence": rec.confidence,
                "evidence_tier": rec.evidence_tier,
                "delta_state": rec.delta_state,
                "distance": dist,
            }));
        }
    }

    let mut edge_ids: Vec<String> = edge_id_set.into_iter().collect();
    edge_ids.sort();

    let mut edges = Vec::with_capacity(edge_ids.len());
    for eid in &edge_ids {
        if let Some(rec) = mdata.records.get(eid.as_str()) {
            edges.push(json!({
                "id": rec.record_id,
                "src": rec.edge_src,
                "dst": rec.edge_dst,
                "rel": rec.edge_rel,
                "status": rec.status,
                "polarity": rec.polarity,
                "confidence": rec.confidence,
                "evidence_tier": rec.evidence_tier,
                "delta_state": rec.delta_state,
            }));
        }
    }

    Ok(json!({
        "slug": slug,
        "mode": mode,
        "center": node_id,
        "hops": hops,
        "node_count": nodes.len(),
        "edge_count": edges.len(),
        "nodes": nodes,
        "edges": edges,
    }))
}

fn tool_get_conflicts(
    store: &CompiledStore,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let slug = args
        .and_then(|a| a.get("slug"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let slugs: Vec<&str> = match slug {
        Some(s) => {
            if !store.slugs.contains_key(s) {
                return Err(format!("Unknown graph slug: {s}"));
            }
            vec![s]
        }
        None => store.slugs.keys().map(String::as_str).collect(),
    };

    let mut conflicts = Vec::new();
    let mut rule_truth_findings = Vec::new();

    for s in slugs {
        let Some(sdata) = store.slugs.get(s) else {
            continue;
        };
        let mut recs: Vec<_> = sdata
            .folded
            .records
            .values()
            .filter(|r| r.record_type == "conflict")
            .filter(|r| r.status.as_deref().unwrap_or("open") == "open")
            .collect();
        recs.sort_by(|a, b| a.record_id.cmp(&b.record_id));

        for rec in recs {
            conflicts.push(json!({
                "graph_id": s,
                "record_id": rec.record_id,
                "status": rec.status.as_deref().unwrap_or("open"),
                "delta_state": rec.delta_state,
                "origin_file": rec.origin_file,
                "origin_line": rec.origin_line,
                "record": *rec.record,
            }));
        }

        for finding in &sdata.folded.audit_findings {
            let code = finding
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if code == "index_drift" || code.contains("RULE_TRUTH") {
                rule_truth_findings.push(finding.clone());
            }
        }
    }

    if slug.is_none() {
        for finding in &store.repo_audit.1 {
            let code = finding
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if code == "index_drift" || code.contains("RULE_TRUTH") {
                rule_truth_findings.push(finding.clone());
            }
        }
    }

    Ok(json!({
        "slug": slug,
        "conflict_count": conflicts.len(),
        "conflicts": conflicts,
        "rule_truth_finding_count": rule_truth_findings.len(),
        "rule_truth_findings": rule_truth_findings,
    }))
}

fn tool_get_audit(
    store: &CompiledStore,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let slug = args
        .and_then(|a| a.get("slug"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(s) = slug {
        if !store.slugs.contains_key(s) {
            return Err(format!("Unknown graph slug: {s}"));
        }
    }

    Ok(store.get_audit(slug, "folded"))
}

fn tool_validate_delta(
    store: &CompiledStore,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let slug = args
        .and_then(|a| a.get("slug"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing or empty required argument: slug".to_string())?;

    if !store.slugs.contains_key(slug) {
        return Err(format!("Unknown graph slug: {slug}"));
    }

    let ops = args
        .and_then(|a| a.get("operations"))
        .and_then(|v| v.as_array())
        .cloned()
        .ok_or_else(|| "Missing required argument: operations (must be an array)".to_string())?;

    let actor = match args
        .and_then(|a| a.get("actor"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None | Some("user") => DeltaActor::User,
        Some("gemini") => DeltaActor::Gemini,
        Some("script") => DeltaActor::Script,
        Some(other) => {
            return Err(format!(
                "Invalid actor '{other}': expected 'user', 'gemini', or 'script'"
            ));
        }
    };

    let source_chat = args
        .and_then(|a| a.get("source_chat"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("knowgraph-mcp:validate_delta")
        .to_string();

    let summary = args
        .and_then(|a| a.get("summary"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("MCP dry-run delta validation")
        .to_string();

    let auto_canonicalize_symmetric = args
        .and_then(|a| a.get("auto_canonicalize_symmetric"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let draft = DeltaDraftRequest {
        target_graph: slug.to_string(),
        actor,
        source_chat,
        summary,
        ops,
        auto_canonicalize_symmetric,
    };

    let mut preview = validate_and_preview_delta(&draft, store);
    if let Some(obj) = preview.as_object_mut() {
        obj.insert("dry_run".to_string(), json!(true));
        obj.insert("read_only".to_string(), json!(true));
    }
    Ok(preview)
}
