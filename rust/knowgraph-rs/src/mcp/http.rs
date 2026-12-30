//! Streamable HTTP transport for the read-only knowgraph-rs MCP server.
//!
//! Exposes:
//! - `POST /mcp` accepting a JSON-RPC 2.0 request or notification body (capped at 1 MiB)
//! - `GET /healthz` returning `{"status":"ok","transport":"http","read_only":true}`

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ORIGIN};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use std::sync::Arc;
use tokio::net::TcpListener;
use tower_http::cors::{Any, CorsLayer};

use crate::auth::token::verify_bearer_header;
use crate::config::AppConfig;
use crate::mcp::tools::handle_jsonrpc_message;
use crate::store::workspace_store::ServedWorkspace;

pub const MCP_MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
struct McpHttpState {
    workspace: Arc<ServedWorkspace>,
    mcp_token: Option<String>,
    cors_origins: Vec<String>,
}

/// Validate MCP Streamable HTTP `Origin` header to defeat browser DNS rebinding.
pub fn is_allowed_mcp_origin(origin: &str, allowed_origins: &[String]) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() {
        return false;
    }
    if allowed_origins
        .iter()
        .any(|o| o.trim().eq_ignore_ascii_case(trimmed))
    {
        return true;
    }
    let Some(rest) = trimmed.strip_prefix("http://") else {
        return false;
    };
    if rest.contains('/') || rest.contains('@') || rest.contains('?') || rest.contains('#') {
        return false;
    }
    if let Some(after_v6) = rest.strip_prefix("[::1]") {
        return after_v6.is_empty()
            || after_v6
                .strip_prefix(':')
                .map(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or(false);
    }
    let (host, port_opt) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let host_ok = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1";
    let port_ok = match port_opt {
        None => true,
        Some(p) => !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()),
    };
    host_ok && port_ok
}

async fn mcp_security_headers_middleware(req: Request<Body>, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers
        .entry(HeaderName::from_static("x-content-type-options"))
        .or_insert_with(|| HeaderValue::from_static("nosniff"));
    headers
        .entry(HeaderName::from_static("x-frame-options"))
        .or_insert_with(|| HeaderValue::from_static("DENY"));
    headers
        .entry(CACHE_CONTROL)
        .or_insert_with(|| HeaderValue::from_static("no-store"));
    resp
}

/// Build the Axum router for Streamable HTTP MCP serving with default config.
pub fn build_router(workspace: Arc<ServedWorkspace>) -> Router {
    build_router_with_config(workspace, None, Vec::new())
}

/// Build the Axum router for Streamable HTTP MCP serving with explicit token and CORS allowlist.
pub fn build_router_with_config(
    workspace: Arc<ServedWorkspace>,
    mcp_token: Option<String>,
    cors_origins: Vec<String>,
) -> Router {
    let normalized_token = mcp_token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    let state = McpHttpState {
        workspace,
        mcp_token: normalized_token,
        cors_origins: cors_origins.clone(),
    };
    let mut router = Router::new()
        .route("/mcp", post(post_mcp))
        .route("/healthz", get(get_healthz))
        .with_state(state)
        .layer(DefaultBodyLimit::max(MCP_MAX_BODY_BYTES))
        .layer(middleware::from_fn(mcp_security_headers_middleware));

    if !cors_origins.is_empty() {
        let origins: Vec<HeaderValue> = cors_origins
            .iter()
            .filter_map(|o| HeaderValue::from_str(o.trim()).ok())
            .collect();
        if !origins.is_empty() {
            let cors = CorsLayer::new()
                .allow_origin(origins)
                .allow_methods([Method::POST, Method::GET, Method::OPTIONS])
                .allow_headers(Any);
            router = router.layer(cors);
        }
    }

    router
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

async fn post_mcp(
    State(state): State<McpHttpState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(origin_hdr) = headers.get(ORIGIN) {
        let origin_str = origin_hdr.to_str().unwrap_or("");
        if !is_allowed_mcp_origin(origin_str, &state.cors_origins) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "detail": "Disallowed Origin header for MCP endpoint" })),
            )
                .into_response();
        }
    }

    if let Some(ref expected) = state.mcp_token {
        if !verify_bearer_header(&headers, expected) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "detail": "Invalid or missing MCP bearer token" })),
            )
                .into_response();
        }
    }

    let workspace = Arc::clone(&state.workspace);
    let raw = String::from_utf8_lossy(&body).into_owned();
    let result = tokio::task::spawn_blocking(move || handle_jsonrpc_message(&workspace, &raw)).await;
    match result {
        Ok(Some(resp)) => {
            let payload = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec());
            (
                StatusCode::OK,
                [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
                payload,
            )
                .into_response()
        }
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "MCP worker task failed" })),
        )
            .into_response(),
    }
}

/// Bind and serve the MCP Streamable HTTP transport until terminated.
pub async fn serve_http(
    workspace: Arc<ServedWorkspace>,
    host: &str,
    port: u16,
    cfg: &AppConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let addr = format!("{host}:{port}");
    let listener = TcpListener::bind(&addr).await?;
    tracing::info!(addr = %addr, "Starting knowgraph-rs MCP server on Streamable HTTP transport (read-only)");
    axum::serve(
        listener,
        build_router_with_config(workspace, cfg.mcp_token.clone(), cfg.cors_origins.clone()),
    )
    .await?;
    Ok(())
}
