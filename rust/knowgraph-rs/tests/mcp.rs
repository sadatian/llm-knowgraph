//! Integration tests for the strictly read-only `knowgraph-rs` v5 MCP server (7 tools).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tower::ServiceExt;

use knowgraph_rs::mcp::http::build_router;
use knowgraph_rs::mcp::stdio::serve_reader_writer;
use knowgraph_rs::mcp::{handle_jsonrpc_message, MCP_PROTOCOL_VERSION};
use knowgraph_rs::storage::local_fs::LocalFSBackend;
use knowgraph_rs::store::workspace_store::{ServedWorkspace, StoreHandle};
use knowgraph_rs::VERSION;

fn sample_kg_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/sample_kg")
        .canonicalize()
        .expect("sample_kg fixture must exist")
}

async fn compile_sample_store() -> Arc<ServedWorkspace> {
    let backend = Arc::new(LocalFSBackend::new(sample_kg_path()).expect("local backend"));
    let handle = StoreHandle::new(backend, false);
    handle.build(true).await.expect("compile sample_kg");
    handle.load().expect("served workspace snapshot")
}

fn call_tool_parsed(store: &ServedWorkspace, id: i64, name: &str, args: Value) -> (bool, Value, f64) {
    let msg = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": args,
        }
    })
    .to_string();

    let t0 = Instant::now();
    let resp = handle_jsonrpc_message(store, &msg).expect("response expected");
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    assert_eq!(resp["jsonrpc"], "2.0");
    assert_eq!(resp["id"], id);
    let result = &resp["result"];
    let is_error = result["isError"].as_bool().expect("isError bool");
    let text = result["content"][0]["text"].as_str().expect("text content");
    let payload = if is_error {
        Value::String(text.to_string())
    } else {
        serde_json::from_str(text).expect("tool output must be valid JSON")
    };
    (is_error, payload, elapsed_ms)
}

#[tokio::test]
async fn test_mcp_protocol_and_all_seven_read_only_tools() {
    let store = compile_sample_store().await;

    // 1. initialize
    let init_resp = handle_jsonrpc_message(
        &store,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    )
    .expect("initialize response");
    assert_eq!(init_resp["id"], 1);
    assert_eq!(init_resp["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "knowgraph-rs");
    assert_eq!(init_resp["result"]["serverInfo"]["version"], VERSION);
    assert!(init_resp["result"]["capabilities"]["tools"].is_object());

    // 2. notifications/initialized -> no response
    assert!(handle_jsonrpc_message(
        &store,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .is_none());

    // 3. ping
    let ping_resp =
        handle_jsonrpc_message(&store, r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#)
            .expect("ping response");
    assert_eq!(ping_resp["result"], json!({}));

    // 4. tools/list -> exact 7 read-only v5 tools
    let list_resp =
        handle_jsonrpc_message(&store, r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#)
            .expect("tools/list response");
    let tools = list_resp["result"]["tools"].as_array().expect("tools array");
    let tool_names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tools.len(), 7, "expected 7 v5 MCP tools, got {tool_names:?}");
    for expected in [
        "list_graphs",
        "search_kg",
        "get_ego",
        "find_path",
        "get_insights",
        "get_conflicts",
        "get_audit",
    ] {
        assert!(tool_names.contains(&expected), "missing tool {expected}");
    }
    assert!(!tool_names.contains(&"validate_delta"));

    // 5. Parse error (-32700) and unknown method (-32601)
    let parse_err = handle_jsonrpc_message(&store, "{not valid json").expect("parse error");
    assert_eq!(parse_err["error"]["code"], -32700);
    let method_err = handle_jsonrpc_message(
        &store,
        r#"{"jsonrpc":"2.0","id":9,"method":"nonexistent/method"}"#,
    )
    .expect("method error");
    assert_eq!(method_err["error"]["code"], -32601);

    // 6. Tool: list_graphs
    let (err, lg, ms) = call_tool_parsed(&store, 10, "list_graphs", json!({}));
    assert!(!err);
    assert!(ms < 250.0, "list_graphs took {ms:.3} ms");
    assert_eq!(lg["count"], 2);
    assert_eq!(lg["read_only"], true);

    // 7. Tool: search_kg
    let (err, sk, ms) = call_tool_parsed(
        &store,
        11,
        "search_kg",
        json!({ "query": "xgboost", "graph_id": "alpha_pipeline", "limit": 5 }),
    );
    assert!(!err);
    assert!(ms < 250.0, "search_kg took {ms:.3} ms");
    assert!(sk["count"].as_u64().unwrap() >= 1);

    // 8. Tool: get_ego (method:hurdle_model's legacy edges are superseded/retracted, so include_inactive=true expands them)
    let (err, ego, ms) = call_tool_parsed(
        &store,
        12,
        "get_ego",
        json!({ "graph_id": "alpha_pipeline", "node_id": "method:hurdle_model", "hops": 2, "include_inactive": true }),
    );
    assert!(!err);
    assert!(ms < 250.0, "get_ego took {ms:.3} ms");
    assert_eq!(ego["center"], "method:hurdle_model");
    assert!(ego["node_ids"].as_array().unwrap().len() >= 2);

    // 9. Tool: find_path
    let (err, path, ms) = call_tool_parsed(
        &store,
        13,
        "find_path",
        json!({ "graph_id": "alpha_pipeline", "src": "tool:xgboost", "dst": "tool:lightgbm" }),
    );
    assert!(!err);
    assert!(ms < 250.0, "find_path took {ms:.3} ms");
    assert_eq!(path["found"], true);

    // 10. Tool: get_insights
    let (err, ins, ms) = call_tool_parsed(
        &store,
        14,
        "get_insights",
        json!({ "graph_id": "alpha_pipeline" }),
    );
    assert!(!err);
    assert!(ms < 250.0, "get_insights took {ms:.3} ms");
    assert_eq!(ins["summary"]["node_count"], 4);

    // 11. Tool: get_conflicts
    let (err, conf, ms) = call_tool_parsed(&store, 15, "get_conflicts", json!({}));
    assert!(!err);
    assert!(ms < 250.0, "get_conflicts took {ms:.3} ms");
    assert!(conf.is_object());

    // 12. Tool: get_audit
    let (err, audit, ms) = call_tool_parsed(
        &store,
        16,
        "get_audit",
        json!({ "graph_id": "beta_chemistry" }),
    );
    assert!(!err);
    assert!(ms < 250.0, "get_audit took {ms:.3} ms");
    assert!(!audit["findings"].as_array().unwrap().is_empty());

    // 13. Error handling: unknown tool & missing graph
    let (err, msg, _) = call_tool_parsed(&store, 17, "write_graph", json!({}));
    assert!(err);
    assert!(msg.as_str().unwrap().contains("Unknown tool"));

    let (err, msg, _) = call_tool_parsed(
        &store,
        18,
        "get_ego",
        json!({ "graph_id": "does_not_exist", "node_id": "tool:xgboost" }),
    );
    assert!(err);
    assert!(
        msg.as_str().unwrap().to_lowercase().contains("unknown")
            || msg.as_str().unwrap().to_lowercase().contains("not found")
    );
}

#[tokio::test]
async fn test_stdio_transport_loop_in_memory() {
    let store = compile_sample_store().await;
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_graphs","arguments":{}}}"#,
        "\n",
    );

    let reader = Cursor::new(input.as_bytes());
    let mut output = Vec::new();
    serve_reader_writer(&store, reader, &mut output).expect("stdio loop succeeds");

    let text = String::from_utf8(output).expect("valid UTF-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);

    let r1: Value = serde_json::from_str(lines[0]).unwrap();
    let r2: Value = serde_json::from_str(lines[1]).unwrap();
    let r3: Value = serde_json::from_str(lines[2]).unwrap();
    assert_eq!(r1["id"], 1);
    assert_eq!(r2["id"], 2);
    assert_eq!(r3["id"], 3);
    assert_eq!(r3["result"]["isError"], false);
}

#[tokio::test]
async fn test_http_transport_endpoints() {
    let store = compile_sample_store().await;
    let app = build_router(store);

    let health = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    let body = health.into_body().collect().await.unwrap().to_bytes();
    let val: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(val["status"], "ok");
    assert_eq!(val["transport"], "http");
    assert_eq!(val["read_only"], true);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"jsonrpc":"2.0","id":42,"method":"ping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let val: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(val["id"], 42);
    assert_eq!(val["result"], json!({}));

    let notif = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(notif.status(), StatusCode::ACCEPTED);
}

#[tokio::test]
async fn test_http_transport_origin_and_bearer_auth_hardening() {
    use knowgraph_rs::mcp::http::build_router_with_config;

    let store = compile_sample_store().await;
    let app = build_router_with_config(
        store,
        Some("mcp-secret-token".to_string()),
        vec!["https://trusted.example".to_string()],
    );

    let evil = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("origin", "https://evil.example")
                .header("authorization", "Bearer mcp-secret-token")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil.status(), StatusCode::FORBIDDEN);
    assert_eq!(evil.headers().get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(evil.headers().get("x-frame-options").unwrap(), "DENY");

    let spoofed = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("origin", "http://localhost.evil.example")
                .header("authorization", "Bearer mcp-secret-token")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(spoofed.status(), StatusCode::FORBIDDEN);

    let no_tok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("origin", "http://127.0.0.1:8420")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_tok.status(), StatusCode::UNAUTHORIZED);

    let bad_tok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("origin", "http://localhost:3000")
                .header("authorization", "Bearer wrong-token")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_tok.status(), StatusCode::UNAUTHORIZED);

    let ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("origin", "http://localhost:8420")
                .header("authorization", "Bearer mcp-secret-token")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(ok.headers().get("cache-control").unwrap(), "no-store");

    let cors_ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("origin", "https://trusted.example")
                .header("authorization", "bearer mcp-secret-token")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"jsonrpc":"2.0","id":6,"method":"ping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cors_ok.status(), StatusCode::OK);
}
