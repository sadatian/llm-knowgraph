//! Read-only MCP tool definitions and JSON-RPC 2.0 dispatcher for KnowGraph v5.
//!
//! Exposes 7 in-memory read-only tools backed directly by `knowgraph-core`:
//! `list_graphs`, `search_kg`, `get_ego`, `find_path`, `get_insights`, `get_conflicts`, `get_audit`.
//! Zero write-back to `knowledge-graphs/` is ever performed.

use serde_json::{json, Value};

use knowgraph_core::schema::parse_date_yyyymmdd;
use knowgraph_core::science::{
    extract_ego, find_shortest_path, EgoOptions, PathOptions, TraversalDirection,
};
use knowgraph_core::search::SearchQuery;

use crate::store::workspace_store::ServedWorkspace;
use crate::VERSION;

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Return the JSON schema descriptors for all 7 read-only MCP tools.
pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_graphs",
            "description": "List all compiled knowledge graph partitions with metadata, counts, modularity, and diagnostic summary counts.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "search_kg",
            "description": "Run BM25F full-text search across nodes, edges, and conflicts (with query-time synonym expansion).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query string." },
                    "graph_id": { "type": "string", "description": "Optional graph partition ID to scope search." },
                    "slug": { "type": "string", "description": "Legacy alias for graph_id." },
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
            "description": "Extract a sparse k-hop ego neighborhood around a node with optional direction and as_of date filtering.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph_id": { "type": "string", "description": "Graph partition ID." },
                    "slug": { "type": "string", "description": "Legacy alias for graph_id." },
                    "node_id": { "type": "string", "description": "Canonical node ID (e.g. concept:example)." },
                    "hops": { "type": "integer", "minimum": 1, "maximum": 4, "default": 1 },
                    "direction": { "type": "string", "enum": ["both", "out", "in"], "default": "both" },
                    "include_inactive": { "type": "boolean", "default": false },
                    "as_of": { "type": "string", "description": "Optional YYYY-MM-DD temporal slice." }
                },
                "required": ["node_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "find_path",
            "description": "Find shortest path between two nodes using Bidirectional BFS (unweighted) or Dijkstra minimizing -ln(confidence).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph_id": { "type": "string", "description": "Graph partition ID." },
                    "slug": { "type": "string", "description": "Legacy alias for graph_id." },
                    "src": { "type": "string", "description": "Source node ID." },
                    "dst": { "type": "string", "description": "Destination node ID." },
                    "weight": { "type": "string", "enum": ["unweighted", "confidence"], "default": "unweighted" },
                    "directed": { "type": "boolean", "default": false },
                    "include_inactive": { "type": "boolean", "default": false },
                    "as_of": { "type": "string", "description": "Optional YYYY-MM-DD temporal slice." }
                },
                "required": ["src", "dst"],
                "additionalProperties": false
            }
        },
        {
            "name": "get_insights",
            "description": "Return structural and epistemic insights for a graph partition (PageRank, Betweenness, Louvain modularity/communities, bridges, articulations, contradictions).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph_id": { "type": "string", "description": "Graph partition ID." },
                    "slug": { "type": "string", "description": "Legacy alias for graph_id." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "get_conflicts",
            "description": "Return open epistemic conflicts, automated contradiction detections, and index drift findings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph_id": { "type": "string", "description": "Optional graph partition ID filter." },
                    "slug": { "type": "string", "description": "Legacy alias for graph_id." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "get_audit",
            "description": "Return the unified diagnostics report for one graph partition or the entire workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph_id": { "type": "string", "description": "Optional graph partition ID." },
                    "slug": { "type": "string", "description": "Legacy alias for graph_id." }
                },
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

fn arg_graph_id(args: Option<&serde_json::Map<String, Value>>) -> Option<&str> {
    let a = args?;
    a.get("graph_id")
        .or_else(|| a.get("slug"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_as_of_arg(args: Option<&serde_json::Map<String, Value>>) -> Result<Option<i32>, String> {
    let Some(raw) = args
        .and_then(|a| a.get("as_of"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    parse_date_yyyymmdd(raw)
        .map(Some)
        .ok_or_else(|| format!("Invalid as_of date '{raw}' (expected YYYY-MM-DD)"))
}

/// Dispatch a single raw JSON-RPC 2.0 message against an immutable `ServedWorkspace`.
pub fn handle_jsonrpc_message(workspace: &ServedWorkspace, raw_line: &str) -> Option<Value> {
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
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "knowgraph-rs",
                    "version": VERSION,
                }
            }),
        )),
        "notifications/initialized" | "ping" => Some(jsonrpc_result(id, json!({}))),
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

            let outcome = call_tool(workspace, name, args);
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
    workspace: &ServedWorkspace,
    name: &str,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    match name {
        "list_graphs" => Ok(tool_list_graphs(workspace)),
        "search_kg" => tool_search_kg(workspace, args),
        "get_ego" => tool_get_ego(workspace, args),
        "find_path" => tool_find_path(workspace, args),
        "get_insights" => tool_get_insights(workspace, args),
        "get_conflicts" => tool_get_conflicts(workspace, args),
        "get_audit" => tool_get_audit(workspace, args),
        other => Err(format!("Unknown tool: {other}")),
    }
}

fn tool_list_graphs(workspace: &ServedWorkspace) -> Value {
    let idx = &workspace.index;
    let mut graphs = Vec::with_capacity(idx.partitions.len());
    for (gid, cp) in &idx.partitions {
        let p = &cp.partition;
        let ds = &cp.diagnostics_summary;
        graphs.push(json!({
            "graph_id": gid,
            "slug": gid,
            "title": p.meta.title,
            "domain": p.meta.domain,
            "updated_at": p.meta.updated_at,
            "summary": p.meta.summary,
            "node_count": p.nodes.len(),
            "edge_count": p.edges.len(),
            "conflict_count": p.conflicts.len(),
            "open_conflict_count": p.open_conflict_count,
            "community_count": cp.analytics.community_count,
            "modularity": (cp.analytics.modularity * 10_000.0).round() / 10_000.0,
            "legacy_deltas_merged": p.meta.legacy_deltas_merged,
            "diagnostics": {
                "status": ds["status"].as_str().unwrap_or("unknown"),
                "fail_count": ds["fail_count"].as_u64().unwrap_or(0),
                "warn_count": ds["warn_count"].as_u64().unwrap_or(0),
                "info_count": ds["info_count"].as_u64().unwrap_or(0),
            }
        }));
    }
    json!({
        "read_only": true,
        "schema_version": idx.schema_version,
        "count": graphs.len(),
        "graphs": graphs,
    })
}

fn tool_search_kg(
    workspace: &ServedWorkspace,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let query = args
        .and_then(|a| a.get("query"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing or empty required argument: query".to_string())?;

    let gid = arg_graph_id(args);
    if let Some(g) = gid {
        if !workspace.index.partitions.contains_key(g) {
            return Err(format!("Unknown graph_id: {g}"));
        }
    }

    let limit = args
        .and_then(|a| a.get("limit"))
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, 100))
        .unwrap_or(20);

    let results = workspace.index.search(&SearchQuery {
        q: query,
        graph: gid,
        limit,
        ..Default::default()
    });

    Ok(json!({
        "query": query,
        "graph_id": gid,
        "limit": limit,
        "count": results.len(),
        "results": results,
    }))
}

fn tool_get_ego(
    workspace: &ServedWorkspace,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let gid = arg_graph_id(args).ok_or_else(|| "Missing or empty required argument: graph_id".to_string())?;
    let node_id = args
        .and_then(|a| a.get("node_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing or empty required argument: node_id".to_string())?;
    let hops = args
        .and_then(|a| a.get("hops"))
        .and_then(|v| v.as_u64())
        .map(|n| (n as u8).clamp(1, 4))
        .unwrap_or(1);
    let dir_str = args.and_then(|a| a.get("direction")).and_then(|v| v.as_str());
    let direction = TraversalDirection::parse(dir_str);
    let include_inactive = args
        .and_then(|a| a.get("include_inactive"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let as_of = parse_as_of_arg(args)?;

    let cp = workspace
        .index
        .partitions
        .get(gid)
        .ok_or_else(|| format!("Unknown graph_id: {gid}"))?;
    if cp.partition.node_idx(node_id).is_none() {
        return Err(format!("Unknown node_id '{node_id}' in graph '{gid}'"));
    }

    let ego = extract_ego(
        &cp.partition,
        node_id,
        EgoOptions {
            hops,
            direction,
            include_inactive,
            as_of,
        },
    );
    serde_json::to_value(ego).map_err(|e| e.to_string())
}

fn tool_find_path(
    workspace: &ServedWorkspace,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let gid = arg_graph_id(args).ok_or_else(|| "Missing or empty required argument: graph_id".to_string())?;
    let src = args
        .and_then(|a| a.get("src"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing or empty required argument: src".to_string())?;
    let dst = args
        .and_then(|a| a.get("dst"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing or empty required argument: dst".to_string())?;
    let weighted = args
        .and_then(|a| a.get("weight"))
        .and_then(|v| v.as_str())
        .is_some_and(|w| w.eq_ignore_ascii_case("confidence"));
    let directed = args
        .and_then(|a| a.get("directed"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let include_inactive = args
        .and_then(|a| a.get("include_inactive"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let as_of = parse_as_of_arg(args)?;

    let cp = workspace
        .index
        .partitions
        .get(gid)
        .ok_or_else(|| format!("Unknown graph_id: {gid}"))?;
    let res = find_shortest_path(
        &cp.partition,
        src,
        dst,
        PathOptions {
            weighted,
            directed,
            include_inactive,
            as_of,
        },
    );
    serde_json::to_value(res).map_err(|e| e.to_string())
}

fn tool_get_insights(
    workspace: &ServedWorkspace,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let gid = arg_graph_id(args).ok_or_else(|| "Missing or empty required argument: graph_id".to_string())?;
    let cp = workspace
        .index
        .partitions
        .get(gid)
        .ok_or_else(|| format!("Unknown graph_id: {gid}"))?;
    Ok(cp.insights_json.clone())
}

fn tool_get_conflicts(
    workspace: &ServedWorkspace,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let gid = arg_graph_id(args);
    let target_ids: Vec<&str> = match gid {
        Some(g) => {
            if !workspace.index.partitions.contains_key(g) {
                return Err(format!("Unknown graph_id: {g}"));
            }
            vec![g]
        }
        None => workspace
            .index
            .partitions
            .keys()
            .map(String::as_str)
            .collect(),
    };

    let mut conflicts = Vec::new();
    let mut automated_issues = Vec::new();
    let mut drift_findings = Vec::new();

    for g in target_ids {
        let Some(cp) = workspace.index.partitions.get(g) else {
            continue;
        };
        let part = &cp.partition;
        for ci in 0..part.conflicts.len() {
            let status = part.conflicts.status[ci].as_str();
            if status == "open" {
                let cid = part.conflict_id(ci as u32);
                let map = part.slab.get_json_map(part.conflicts.payload[ci]);
                conflicts.push(json!({
                    "graph_id": g,
                    "record_id": cid,
                    "status": status,
                    "kind": part.conflicts.kind[ci].as_str(),
                    "origin_file": part.interner.resolve(part.conflicts.origin_file[ci]),
                    "origin_line": part.conflicts.origin_line[ci],
                    "record": Value::Object(map),
                }));
            }
        }
        let ep = &cp.analytics.epistemic;
        for issue in ep
            .opposing_polarity_pairs
            .iter()
            .chain(ep.unflagged_contradicts.iter())
            .chain(ep.supersession_issues.iter())
            .chain(ep.calibration_anomalies.iter())
        {
            automated_issues.push(json!({
                "graph_id": g,
                "kind": issue.kind,
                "severity": issue.severity,
                "message": issue.message,
                "target_ids": issue.target_ids,
            }));
        }
        for cycle in &ep.causal_cycles {
            automated_issues.push(json!({
                "graph_id": g,
                "kind": "causal_cycle",
                "severity": "warn",
                "message": format!("Causal cycle detected: {}", cycle.join(" -> ")),
                "target_ids": cycle,
            }));
        }
        for f in &cp.diagnostics_findings {
            let code = f["code"].as_str().unwrap_or("");
            if code == "index_drift" || code.contains("contradiction") {
                drift_findings.push(f.clone());
            }
        }
    }

    if gid.is_none() {
        for f in &workspace.index.workspace_diagnostics_findings {
            let code = f["code"].as_str().unwrap_or("");
            if code == "index_drift" {
                drift_findings.push(f.clone());
            }
        }
    }

    Ok(json!({
        "graph_id": gid,
        "conflict_count": conflicts.len(),
        "conflicts": conflicts,
        "automated_issue_count": automated_issues.len(),
        "automated_issues": automated_issues,
        "drift_finding_count": drift_findings.len(),
        "drift_findings": drift_findings,
    }))
}

fn tool_get_audit(
    workspace: &ServedWorkspace,
    args: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let gid = arg_graph_id(args);
    workspace
        .index
        .diagnostics_for(gid)
        .ok_or_else(|| format!("Unknown graph_id: {}", gid.unwrap_or("")))
}
