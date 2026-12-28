//! Optional Streamable HTTP transport for the read-only knowgraph-rs MCP server.
//!
//! Exposes:
//! - `POST /mcp` accepting a JSON-RPC 2.0 request or notification body
//! - `GET /healthz` returning `{"status":"ok","transport":"http","read_only":true}`

use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use std::sync::Arc;
use tokio::net::TcpListener;

use crate::mcp::tools::handle_jsonrpc_message;
use crate::store::compiled::CompiledStore;

#[derive(Clone)]
struct McpHttpState {
    store: Arc<CompiledStore>,
}

/// Build the Axum router for Streamable HTTP MCP serving.
pub fn build_router(store: Arc<CompiledStore>) -> Router {
    let state = McpHttpState { store };
    Router::new()
        .route("/mcp", post(post_mcp))
        .route("/healthz", get(get_healthz))
        .with_state(state)
}

async fn get_healthz() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "status": "ok",
            "transport": "http",
            "read_only": true,
        })),
    )
}

async fn post_mcp(State(state): State<McpHttpState>, body: Bytes) -> Response {
    let raw = String::from_utf8_lossy(&body);
    match handle_jsonrpc_message(&state.store, &raw) {
        Some(resp) => {
            let payload = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec());
            (
                StatusCode::OK,
                [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
                payload,
            )
                .into_response()
        }
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// Bind and serve the MCP Streamable HTTP transport until terminated.
pub async fn serve_http(
    store: Arc<CompiledStore>,
    host: &str,
    port: u16,
) -> Result<(), Box<dyn std::error::Error>> {
    let addr = format!("{host}:{port}");
    let listener = TcpListener::bind(&addr).await?;
    tracing::info!(addr = %addr, "Starting knowgraph-rs MCP server on Streamable HTTP transport (read-only)");
    axum::serve(listener, build_router(store)).await?;
    Ok(())
}
