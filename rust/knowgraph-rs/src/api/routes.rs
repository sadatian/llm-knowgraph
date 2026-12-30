//! Versioned read-only REST API (/api/v1) for KnowGraph v5 with lock-free ArcSwap reads,
//! precompressed JSON & KGB1 binary payloads, and ETag/304 negotiation.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use knowgraph_core::layout::normalize_layout_name;
use knowgraph_core::schema::{is_valid_graph_id, parse_date_yyyymmdd, SCHEMA_VERSION};
use knowgraph_core::science::{
    extract_ego, find_shortest_path, EgoOptions, PathOptions, TraversalDirection,
};
use knowgraph_core::search::SearchQuery;
use knowgraph_core::COMPILER_VERSION;

use crate::api::{
    accept_encoding_str, binary_bytes_response, enforce_csrf_if_authenticated, error_response,
    etag_matches, extract_cookie, json_bytes_response, json_obj_response, resolve_context,
    AppState,
};
use crate::auth::session::SESSION_COOKIE;
use crate::auth::token::verify_token_str;
use crate::engine::analytics::compute_archive_diff;
use crate::metrics::{self, PROMETHEUS_CONTENT_TYPE};
use crate::storage::StorageError;
use crate::store::workspace_store::{ListRecordsParams, ServedWorkspace};
use crate::VERSION;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/metrics", get(get_metrics))
        .route("/api/v1/health", get(get_health))
        .route("/api/v1/schema", get(get_schema))
        .route("/api/v1/catalog", get(get_catalog))
        .route("/api/v1/meta", get(get_catalog))
        .route("/api/v1/overview", get(get_overview))
        .route("/api/v1/graphs/{graph_id}/topology", get(get_graph_topology))
        .route("/api/v1/graphs/{graph_id}/skeleton", get(get_graph_topology))
        .route("/api/v1/graphs/{graph_id}/insights", get(get_graph_insights))
        .route("/api/v1/graphs/{graph_id}/records", get(list_graph_records))
        .route(
            "/api/v1/graphs/{graph_id}/records/batch",
            get(get_graph_records_batch),
        )
        .route(
            "/api/v1/graphs/{graph_id}/records/{*record_id}",
            get(get_graph_record),
        )
        .route("/api/v1/graphs/{graph_id}/ego/{*node_id}", get(get_graph_ego))
        .route("/api/v1/graphs/{graph_id}/path", get(get_shortest_path))
        .route("/api/v1/graphs/{graph_id}/raw", get(get_graph_raw))
        .route("/api/v1/diagnostics", get(get_diagnostics))
        .route("/api/v1/audit", get(get_diagnostics))
        .route("/api/v1/search", get(search_records))
        .route("/api/v1/archive", get(list_archive))
        .route("/api/v1/archive/{filename}", get(get_archive_file))
        .route("/api/v1/reload", post(post_reload))
        .layer(middleware::from_fn(http_metrics_middleware))
}

async fn http_metrics_middleware(req: Request<Body>, next: Next) -> Response {
    metrics::global().inc_http_request();
    next.run(req).await
}

async fn get_metrics(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let expected = state
        .config
        .metrics_token
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    match expected {
        Some(tok) => {
            if !metrics::verify_metrics_bearer(&headers, tok) {
                return error_response(
                    StatusCode::UNAUTHORIZED,
                    "Invalid or missing metrics bearer token",
                );
            }
        }
        None => {
            if state.config.require_auth || state.config.headless {
                return error_response(
                    StatusCode::UNAUTHORIZED,
                    "Metrics endpoint disabled: metrics bearer token must be configured when auth or headless mode is enabled",
                );
            }
        }
    }
    let body = metrics::global().render_prometheus(state.tenant_manager.active_count());
    (
        StatusCode::OK,
        [
            (CONTENT_TYPE, HeaderValue::from_static(PROMETHEUS_CONTENT_TYPE)),
            (CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        body,
    )
        .into_response()
}

fn validate_graph_id(graph_id: &str) -> Result<(), Response> {
    if !is_valid_graph_id(graph_id) {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            format!("Invalid graph_id '{graph_id}'"),
        ));
    }
    Ok(())
}

fn validate_sort_dir(sort_dir: &str) -> Result<(), Response> {
    if sort_dir != "asc" && sort_dir != "desc" {
        return Err(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid sort_dir (expected 'asc' or 'desc')",
        ));
    }
    Ok(())
}

fn validate_min_confidence(min_confidence: Option<f64>) -> Result<(), Response> {
    if let Some(c) = min_confidence {
        if !c.is_finite() || !(0.0..=1.0).contains(&c) {
            return Err(error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "min_confidence must be a finite number between 0.0 and 1.0",
            ));
        }
    }
    Ok(())
}

fn validate_non_empty(field: &str, value: &str) -> Result<(), Response> {
    if value.is_empty() {
        return Err(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("{field} must not be empty"),
        ));
    }
    Ok(())
}

fn validate_rank(rank: &str) -> Result<(), Response> {
    if !matches!(rank, "pagerank" | "betweenness" | "degree") {
        return Err(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid rank (expected 'pagerank', 'betweenness', or 'degree')",
        ));
    }
    Ok(())
}

fn validate_max_nodes(max_nodes: Option<usize>) -> Result<(), Response> {
    if let Some(m) = max_nodes {
        if m == 0 {
            return Err(error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "max_nodes must be >= 1",
            ));
        }
    }
    Ok(())
}

fn validate_format(fmt: &str) -> Result<bool, Response> {
    match fmt {
        "json" => Ok(false),
        "bin" => Ok(true),
        _ => Err(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid format (expected 'json' or 'bin')",
        )),
    }
}

fn parse_as_of_query(as_of: Option<&str>) -> Result<Option<i32>, Response> {
    let Some(raw) = as_of.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    parse_date_yyyymmdd(raw).map(Some).ok_or_else(|| {
        error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid as_of date (expected YYYY-MM-DD)",
        )
    })
}

fn validate_line_bounds(
    line_start: i64,
    line_end: Option<i64>,
) -> Result<(usize, Option<usize>), Response> {
    if line_start < 1 {
        return Err(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "line_start must be >= 1",
        ));
    }
    let end_usize = match line_end {
        Some(end) => {
            if end < 1 {
                return Err(error_response(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "line_end must be >= 1",
                ));
            }
            if end < line_start {
                return Err(error_response(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "line_end must be >= line_start",
                ));
            }
            Some(end as usize)
        }
        None => None,
    };
    Ok((line_start as usize, end_usize))
}

fn map_storage_error(err: StorageError) -> Response {
    if err.is_not_found() {
        error_response(StatusCode::NOT_FOUND, err.0)
    } else if err.is_forbidden() {
        error_response(StatusCode::FORBIDDEN, err.0)
    } else {
        error_response(StatusCode::BAD_GATEWAY, err.0)
    }
}

fn require_workspace(
    ctx: &crate::auth::tenant::TenantContext,
) -> Result<Arc<ServedWorkspace>, Response> {
    ctx.store_handle
        .load()
        .ok_or_else(|| error_response(StatusCode::SERVICE_UNAVAILABLE, "Cache is still warming"))
}

fn redacted_build_error(state: &AppState) -> Option<String> {
    state.build_error.read().clone().map(|e| {
        if state.config.hide_paths {
            "build_failed".to_string()
        } else {
            e
        }
    })
}

async fn get_health(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let cookie = extract_cookie(&headers, SESSION_COOKIE);
    let sess = state.session_manager.get_session(cookie.as_deref()).await;
    let ctx_opt = match resolve_context(&state, &headers, false).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let has_reload_token = state.config.reload_token.is_some();
    let global_build_error = redacted_build_error(&state);

    let Some(ctx) = ctx_opt else {
        let payload = json!({
            "status": "auth_required",
            "version": VERSION,
            "read_only": true,
            "ready": state.ready.load(Ordering::Relaxed),
            "build_error": global_build_error,
            "reload_requires_token": has_reload_token,
            "backend": { "backend": "gdrive", "read_only": true, "selected": false },
            "schema_version": SCHEMA_VERSION,
            "compiler_version": COMPILER_VERSION,
            "graph_count": 0,
            "graphs": [],
            "built_at": "",
            "last_build_ms": 0.0,
            "cache_hit": false,
            "dirty_partitions": [],
            "global_hash": "",
            "metrics": metrics::global().summary_json(state.tenant_manager.active_count()),
        });
        return json_obj_response(&headers, &payload, None, true);
    };

    let is_default = state
        .tenant_manager
        .default_context()
        .as_ref()
        .is_some_and(|def| Arc::ptr_eq(&ctx, def));
    let is_own_tenant = match sess.as_ref() {
        Some(s) => ctx.owner_sub.as_deref() == Some(s.user_sub.as_str()) && !is_default,
        None => false,
    };

    let mut backend_info = ctx.storage.describe();
    if state.config.hide_paths {
        if let Some(obj) = backend_info.as_object_mut() {
            obj.remove("root");
            if obj.get("folder_id").and_then(|v| v.as_str()).is_some() {
                obj.insert("folder_id".to_string(), json!("<redacted>"));
            }
        }
    }

    let ws_opt = ctx.store_handle.load();
    let (schema_ver, graphs, built_at, last_ms, cache_hit, dirty, ghash) = match ws_opt {
        Some(ref ws) => (
            ws.index.schema_version.clone(),
            ws.index
                .partitions
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            ws.built_at.clone(),
            ws.last_report.elapsed_ms,
            ws.last_report.cache_hit,
            ws.last_report.dirty_partitions.clone(),
            ws.index.fingerprint.global_hash.clone(),
        ),
        None => (
            SCHEMA_VERSION.to_string(),
            Vec::new(),
            String::new(),
            0.0,
            false,
            Vec::new(),
            String::new(),
        ),
    };

    let payload = json!({
        "status": "ok",
        "version": VERSION,
        "read_only": true,
        "ready": state.ready.load(Ordering::Relaxed) || ws_opt.is_some(),
        "build_error": if is_default { global_build_error } else { None },
        "reload_requires_token": has_reload_token && !is_own_tenant,
        "backend": backend_info,
        "schema_version": schema_ver,
        "compiler_version": COMPILER_VERSION,
        "graph_count": graphs.len(),
        "graphs": graphs,
        "built_at": built_at,
        "last_build_ms": last_ms,
        "cache_hit": cache_hit,
        "dirty_partitions": dirty,
        "global_hash": ghash,
        "metrics": metrics::global().summary_json(state.tenant_manager.active_count()),
    });
    json_obj_response(&headers, &payload, None, ctx.is_private)
}

async fn get_schema(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (bytes, enc) = ws.schema.select(accept_encoding_str(&headers));
    let etag = ws.etag(None, &format!("schema:{}", enc.unwrap_or("raw")), &ctx.tenant_key);
    json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
}

async fn get_catalog(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (bytes, enc) = ws.catalog.select(accept_encoding_str(&headers));
    let etag = ws.etag(None, &format!("catalog:{}", enc.unwrap_or("raw")), &ctx.tenant_key);
    json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
}

#[derive(Deserialize)]
struct OverviewQuery {
    max_nodes: Option<usize>,
    #[serde(default = "default_pagerank")]
    rank: String,
    #[serde(default = "default_json")]
    format: String,
}

fn default_pagerank() -> String {
    "pagerank".to_string()
}
fn default_json() -> String {
    "json".to_string()
}
fn default_force() -> String {
    "force".to_string()
}

async fn get_overview(
    State(state): State<Arc<AppState>>,
    Query(q): Query<OverviewQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_rank(&q.rank) {
        return r;
    }
    if let Err(r) = validate_max_nodes(q.max_nodes) {
        return r;
    }
    let is_bin = match validate_format(&q.format) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };

    let variant = format!(
        "ov:k={}:r={}:f={}",
        q.max_nodes.unwrap_or(0),
        q.rank,
        q.format
    );
    let etag = ws.etag(None, &variant, &ctx.tenant_key);
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return if is_bin {
            binary_bytes_response(&headers, axum::body::Bytes::new(), Some(&etag), None, ctx.is_private)
        } else {
            json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private)
        };
    }

    let ws_bg = Arc::clone(&ws);
    let max_nodes = q.max_nodes;
    let rank = q.rank.clone();
    let art = match tokio::task::spawn_blocking(move || ws_bg.get_overview(max_nodes, &rank, is_bin)).await {
        Ok(a) => a,
        Err(_) => {
            return error_response(StatusCode::INTERNAL_SERVER_ERROR, "Overview projection failed");
        }
    };
    let (bytes, enc) = art.select(accept_encoding_str(&headers));
    if is_bin {
        binary_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
    } else {
        json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
    }
}

#[derive(Deserialize)]
struct TopologyQuery {
    #[serde(default = "default_force")]
    layout: String,
    max_nodes: Option<usize>,
    #[serde(default = "default_pagerank")]
    rank: String,
    as_of: Option<String>,
    #[serde(default = "default_json")]
    format: String,
}

async fn get_graph_topology(
    State(state): State<Arc<AppState>>,
    Path(graph_id): Path<String>,
    Query(q): Query<TopologyQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_graph_id(&graph_id) {
        return r;
    }
    if !matches!(
        q.layout.as_str(),
        "force" | "hierarchical" | "radial" | "clustered" | "concentric"
    ) {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid layout (expected 'force', 'hierarchical', 'radial', or 'clustered')",
        );
    }
    let norm_layout = normalize_layout_name(Some(&q.layout));
    if let Err(r) = validate_rank(&q.rank) {
        return r;
    }
    if let Err(r) = validate_max_nodes(q.max_nodes) {
        return r;
    }
    let as_of = match parse_as_of_query(q.as_of.as_deref()) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let is_bin = match validate_format(&q.format) {
        Ok(b) => b,
        Err(r) => return r,
    };

    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    if !ws.index.partitions.contains_key(&graph_id) {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    }

    let variant = format!(
        "topo:{norm_layout}:k={}:r={}:t={}:f={}",
        q.max_nodes.unwrap_or(0),
        q.rank,
        as_of.unwrap_or(0),
        q.format
    );
    let etag = ws.etag(Some(&graph_id), &variant, &ctx.tenant_key);
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return if is_bin {
            binary_bytes_response(&headers, axum::body::Bytes::new(), Some(&etag), None, ctx.is_private)
        } else {
            json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private)
        };
    }

    let ws_bg = Arc::clone(&ws);
    let gid_bg = graph_id.clone();
    let rank_bg = q.rank.clone();
    let max_nodes = q.max_nodes;
    let art_opt = match tokio::task::spawn_blocking(move || {
        ws_bg.get_topology(&gid_bg, norm_layout, max_nodes, &rank_bg, as_of, is_bin)
    })
    .await
    {
        Ok(v) => v,
        Err(_) => {
            return error_response(StatusCode::INTERNAL_SERVER_ERROR, "Topology worker failed");
        }
    };
    let Some(art) = art_opt else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    };
    let (bytes, enc) = art.select(accept_encoding_str(&headers));
    if is_bin {
        binary_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
    } else {
        json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
    }
}

async fn get_graph_insights(
    State(state): State<Arc<AppState>>,
    Path(graph_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_graph_id(&graph_id) {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let Some(part_art) = ws.partitions.get(&graph_id) else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    };
    let (bytes, enc) = part_art.insights_json.select(accept_encoding_str(&headers));
    let etag = ws.etag(
        Some(&graph_id),
        &format!("insights:{}", enc.unwrap_or("raw")),
        &ctx.tenant_key,
    );
    json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
}

#[derive(Deserialize)]
struct ListRecordsQuery {
    record_type: Option<String>,
    node_type: Option<String>,
    edge_rel: Option<String>,
    status: Option<String>,
    polarity: Option<String>,
    evidence_tier: Option<String>,
    min_confidence: Option<f64>,
    q: Option<String>,
    #[serde(default = "default_sort_by")]
    sort_by: String,
    #[serde(default = "default_sort_dir")]
    sort_dir: String,
    #[serde(default)]
    offset: i64,
    #[serde(default = "default_limit_100")]
    limit: i64,
    include_record: Option<bool>,
}

fn default_sort_by() -> String {
    "record_id".to_string()
}
fn default_sort_dir() -> String {
    "asc".to_string()
}
fn default_limit_100() -> i64 {
    100
}

async fn list_graph_records(
    State(state): State<Arc<AppState>>,
    Path(graph_id): Path<String>,
    Query(q): Query<ListRecordsQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_graph_id(&graph_id) {
        return r;
    }
    if let Err(r) = validate_sort_dir(&q.sort_dir) {
        return r;
    }
    if let Err(r) = validate_min_confidence(q.min_confidence) {
        return r;
    }
    if q.offset < 0 {
        return error_response(StatusCode::UNPROCESSABLE_ENTITY, "offset must be >= 0");
    }
    if !(1..=500).contains(&q.limit) {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "limit must be between 1 and 500",
        );
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    if !ws.index.partitions.contains_key(&graph_id) {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    }
    let include_record = q.include_record.unwrap_or(true);
    let variant = format!(
        "recs:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{}:{}:{}:{}:{}",
        q.record_type,
        q.node_type,
        q.edge_rel,
        q.status,
        q.polarity,
        q.evidence_tier,
        q.min_confidence,
        q.q,
        q.sort_by,
        q.sort_dir,
        q.offset,
        q.limit,
        include_record
    );
    let etag = ws.etag(Some(&graph_id), &variant, &ctx.tenant_key);
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let Some(res) = ws.list_records(
        &graph_id,
        &ListRecordsParams {
            record_type: q.record_type.as_deref(),
            node_type: q.node_type.as_deref(),
            edge_rel: q.edge_rel.as_deref(),
            status: q.status.as_deref(),
            polarity: q.polarity.as_deref(),
            evidence_tier: q.evidence_tier.as_deref(),
            min_confidence: q.min_confidence,
            q: q.q.as_deref(),
            sort_by: &q.sort_by,
            sort_dir: &q.sort_dir,
            offset: q.offset as usize,
            limit: q.limit as usize,
            include_record,
        },
    ) else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    };
    json_obj_response(&headers, &res, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct BatchRecordsQuery {
    ids: String,
}

async fn get_graph_records_batch(
    State(state): State<Arc<AppState>>,
    Path(graph_id): Path<String>,
    Query(q): Query<BatchRecordsQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_graph_id(&graph_id) {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let ids: Vec<String> = q
        .ids
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(100)
        .collect();
    if ids.is_empty() {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ids must contain at least one record ID",
        );
    }
    let Some(res) = ws.get_records_batch(&graph_id, &ids) else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    };
    json_obj_response(&headers, &res, None, ctx.is_private)
}

async fn get_graph_record(
    State(state): State<Arc<AppState>>,
    Path((graph_id, record_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_graph_id(&graph_id) {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    if !ws.index.partitions.contains_key(&graph_id) {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    }
    let etag = ws.etag(Some(&graph_id), &format!("rec:{record_id}"), &ctx.tenant_key);
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let Some(rec) = ws.get_record(&graph_id, &record_id) else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Record '{record_id}' not found in '{graph_id}'"),
        );
    };
    json_obj_response(&headers, &rec, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct EgoQuery {
    #[serde(default = "default_hops")]
    hops: i64,
    #[serde(default = "default_both")]
    direction: String,
    #[serde(default)]
    include_inactive: bool,
    as_of: Option<String>,
}

fn default_hops() -> i64 {
    1
}
fn default_both() -> String {
    "both".to_string()
}

async fn get_graph_ego(
    State(state): State<Arc<AppState>>,
    Path((graph_id, node_id)): Path<(String, String)>,
    Query(q): Query<EgoQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_graph_id(&graph_id) {
        return r;
    }
    if !(1..=4).contains(&q.hops) {
        return error_response(StatusCode::UNPROCESSABLE_ENTITY, "hops must be between 1 and 4");
    }
    if !matches!(q.direction.as_str(), "both" | "out" | "in") {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid direction (expected 'both', 'out', or 'in')",
        );
    }
    let as_of = match parse_as_of_query(q.as_of.as_deref()) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let Some(cp) = ws.index.partitions.get(&graph_id) else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    };
    let variant = format!(
        "ego:{}:{}:{}:{}:{node_id}",
        q.hops,
        q.direction,
        q.include_inactive,
        as_of.unwrap_or(0)
    );
    let etag = ws.etag(Some(&graph_id), &variant, &ctx.tenant_key);
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let ego = extract_ego(
        &cp.partition,
        &node_id,
        EgoOptions {
            hops: q.hops as u8,
            direction: TraversalDirection::parse(Some(&q.direction)),
            include_inactive: q.include_inactive,
            as_of,
        },
    );
    let val = serde_json::to_value(ego).unwrap_or(Value::Null);
    json_obj_response(&headers, &val, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct PathQuery {
    src: String,
    dst: String,
    #[serde(default = "default_unweighted")]
    weight: String,
    #[serde(default)]
    directed: bool,
    #[serde(default)]
    include_inactive: bool,
    as_of: Option<String>,
}

fn default_unweighted() -> String {
    "unweighted".to_string()
}

async fn get_shortest_path(
    State(state): State<Arc<AppState>>,
    Path(graph_id): Path<String>,
    Query(q): Query<PathQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_graph_id(&graph_id) {
        return r;
    }
    if let Err(r) = validate_non_empty("src", &q.src) {
        return r;
    }
    if let Err(r) = validate_non_empty("dst", &q.dst) {
        return r;
    }
    if !matches!(q.weight.as_str(), "unweighted" | "confidence") {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid weight (expected 'unweighted' or 'confidence')",
        );
    }
    let as_of = match parse_as_of_query(q.as_of.as_deref()) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let Some(cp) = ws.index.partitions.get(&graph_id) else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Graph '{graph_id}' not found"),
        );
    };
    let variant = format!(
        "path:{}:{}:{}:{}:{}:{}",
        q.weight,
        q.directed,
        q.include_inactive,
        as_of.unwrap_or(0),
        q.src,
        q.dst
    );
    let etag = ws.etag(Some(&graph_id), &variant, &ctx.tenant_key);
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let res = find_shortest_path(
        &cp.partition,
        &q.src,
        &q.dst,
        PathOptions {
            weighted: q.weight == "confidence",
            directed: q.directed,
            include_inactive: q.include_inactive,
            as_of,
        },
    );
    let val = serde_json::to_value(res).unwrap_or(Value::Null);
    json_obj_response(&headers, &val, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct RawQuery {
    #[serde(default = "default_graph_file")]
    file: String,
    #[serde(default = "default_line_start")]
    line_start: i64,
    line_end: Option<i64>,
}

fn default_graph_file() -> String {
    "graph".to_string()
}
fn default_line_start() -> i64 {
    1
}

async fn get_graph_raw(
    State(state): State<Arc<AppState>>,
    Path(graph_id): Path<String>,
    Query(q): Query<RawQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_graph_id(&graph_id) {
        return r;
    }
    let (line_start, line_end) = match validate_line_bounds(q.line_start, q.line_end) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };

    let raw_file = q.file.trim();
    if raw_file.contains("..") || raw_file.contains('\\') || raw_file.starts_with('/') {
        return error_response(StatusCode::BAD_REQUEST, "Invalid raw file path");
    }

    let relpath = if raw_file == "graph" || raw_file == format!("graphs/{graph_id}.jsonl") {
        format!("graphs/{graph_id}.jsonl")
    } else if raw_file == "schema.json" || raw_file == "index.json" {
        raw_file.to_string()
    } else if let Some(dname) = raw_file.strip_prefix("deltas/") {
        if dname.contains('/') || !dname.starts_with(&format!("{graph_id}__")) || !dname.ends_with(".jsonl") {
            return error_response(
                StatusCode::BAD_REQUEST,
                "Invalid legacy delta file for requested graph_id",
            );
        }
        raw_file.to_string()
    } else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "Requested raw file is not associated with this graph_id",
        );
    };

    let etag = ws.etag(
        Some(&graph_id),
        &format!("raw:{relpath}:{line_start}:{line_end:?}"),
        &ctx.tenant_key,
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let (sliced, total) = match ctx.storage.read_lines(&relpath, line_start, line_end).await {
        Ok(v) => v,
        Err(e) => return map_storage_error(e),
    };
    let clamped_end = match line_end {
        Some(e) => total.min(line_start.max(e)),
        None => total,
    };
    let lines: Vec<Value> = sliced
        .into_iter()
        .map(|(ln, txt)| json!({ "line": ln, "text": txt }))
        .collect();
    json_obj_response(
        &headers,
        &json!({
            "relpath": relpath,
            "total_lines": total,
            "line_start": line_start,
            "line_end": clamped_end,
            "lines": lines,
        }),
        Some(&etag),
        ctx.is_private,
    )
}

#[derive(Deserialize)]
struct DiagnosticsQuery {
    graph_id: Option<String>,
    slug: Option<String>,
}

async fn get_diagnostics(
    State(state): State<Arc<AppState>>,
    Query(q): Query<DiagnosticsQuery>,
    headers: HeaderMap,
) -> Response {
    let target = q.graph_id.as_deref().or(q.slug.as_deref());
    if let Some(gid) = target {
        if let Err(r) = validate_graph_id(gid) {
            return r;
        }
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    if target.is_none() {
        let (bytes, enc) = ws.diagnostics.select(accept_encoding_str(&headers));
        let etag = ws.etag(None, &format!("diag:{}", enc.unwrap_or("raw")), &ctx.tenant_key);
        return json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private);
    }
    let gid = target.unwrap();
    let etag = ws.etag(Some(gid), "diag", &ctx.tenant_key);
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let Some(data) = ws.index.diagnostics_for(Some(gid)) else {
        return error_response(StatusCode::NOT_FOUND, format!("Graph '{gid}' not found"));
    };
    json_obj_response(&headers, &data, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct SearchParams {
    #[serde(default)]
    q: String,
    graph: Option<String>,
    record_type: Option<String>,
    node_type: Option<String>,
    status: Option<String>,
    polarity: Option<String>,
    evidence_tier: Option<String>,
    min_confidence: Option<f64>,
    #[serde(default = "default_limit_40")]
    limit: i64,
}

fn default_limit_40() -> i64 {
    40
}

async fn search_records(
    State(state): State<Arc<AppState>>,
    Query(p): Query<SearchParams>,
    headers: HeaderMap,
) -> Response {
    if let Some(ref g) = p.graph {
        if let Err(r) = validate_graph_id(g) {
            return r;
        }
    }
    if let Err(r) = validate_min_confidence(p.min_confidence) {
        return r;
    }
    if !(1..=200).contains(&p.limit) {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "limit must be between 1 and 200",
        );
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let etag = ws.etag(
        p.graph.as_deref(),
        &format!(
            "search:{}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{}",
            p.q,
            p.graph,
            p.record_type,
            p.node_type,
            p.status,
            p.polarity,
            p.evidence_tier,
            p.min_confidence,
            p.limit
        ),
        &ctx.tenant_key,
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let hits = ws.index.search(&SearchQuery {
        q: &p.q,
        graph: p.graph.as_deref(),
        record_type: p.record_type.as_deref(),
        node_type: p.node_type.as_deref(),
        status: p.status.as_deref(),
        polarity: p.polarity.as_deref(),
        evidence_tier: p.evidence_tier.as_deref(),
        min_confidence: p.min_confidence,
        limit: p.limit as usize,
    });
    json_obj_response(
        &headers,
        &json!({ "q": p.q, "count": hits.len(), "hits": hits }),
        Some(&etag),
        ctx.is_private,
    )
}

async fn list_archive(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let etag = ws.etag(None, "archive", &ctx.tenant_key);
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    json_obj_response(
        &headers,
        &json!({
            "total": ws.index.archive_entries.len(),
            "items": ws.index.archive_entries,
        }),
        Some(&etag),
        ctx.is_private,
    )
}

#[derive(Deserialize)]
struct ArchiveFileQuery {
    #[serde(default = "default_true")]
    diff_with_live: bool,
}

fn default_true() -> bool {
    true
}

async fn get_archive_file(
    State(state): State<Arc<AppState>>,
    Path(filename): Path<String>,
    Query(q): Query<ArchiveFileQuery>,
    headers: HeaderMap,
) -> Response {
    if filename.is_empty()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
    {
        return error_response(StatusCode::BAD_REQUEST, "Invalid archive filename");
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let ws = match require_workspace(&ctx) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let etag = ws.etag(
        None,
        &format!("archive:{filename}:{}", q.diff_with_live),
        &ctx.tenant_key,
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    match compute_archive_diff(ctx.storage.as_ref(), ws, &filename, q.diff_with_live).await {
        Ok(res) => json_obj_response(&headers, &res, Some(&etag), ctx.is_private),
        Err(e) => map_storage_error(e),
    }
}

#[derive(Deserialize)]
struct ReloadQuery {
    #[serde(default)]
    force: bool,
}

fn verify_reload_token(headers: &HeaderMap, expected: &str) -> Result<(), Response> {
    let ok = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            let mut parts = raw.split_whitespace();
            match (parts.next(), parts.next(), parts.next()) {
                (Some(scheme), Some(tok), None) if scheme.eq_ignore_ascii_case("bearer") => {
                    Some(tok)
                }
                _ => None,
            }
        })
        .or_else(|| {
            headers
                .get("x-knowgraph-reload-token")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
        })
        .is_some_and(|tok| verify_token_str(tok, expected));

    if !ok {
        return Err(error_response(
            StatusCode::UNAUTHORIZED,
            "Invalid or missing reload token",
        ));
    }
    Ok(())
}

async fn post_reload(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ReloadQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = enforce_csrf_if_authenticated(&state, &headers).await {
        return r;
    }
    let cookie = extract_cookie(&headers, SESSION_COOKIE);
    let sess = state.session_manager.get_session(cookie.as_deref()).await;

    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };

    let is_default = state
        .tenant_manager
        .default_context()
        .as_ref()
        .is_some_and(|def| Arc::ptr_eq(&ctx, def));
    let is_own_tenant = match sess.as_ref() {
        Some(s) => ctx.owner_sub.as_deref() == Some(s.user_sub.as_str()) && !is_default,
        None => false,
    };
    if let Some(ref expected) = state.config.reload_token {
        if !is_own_tenant {
            if let Err(r) = verify_reload_token(&headers, expected) {
                return r;
            }
        }
    }

    match ctx.store_handle.build(q.force).await {
        Ok(rep) => {
            if is_default || !state.tenant_manager.has_default_context() {
                state.ready.store(true, Ordering::Relaxed);
                *state.build_error.write() = None;
            }
            json_obj_response(
                &headers,
                &json!({
                    "status": "ok",
                    "cache_hit": rep.cache_hit,
                    "full_rebuild": rep.full_rebuild,
                    "dirty_partitions": rep.dirty_partitions,
                    "deleted_partitions": rep.deleted_partitions,
                    "total_partitions": rep.total_partitions,
                    "elapsed_ms": rep.elapsed_ms,
                    "global_hash": rep.global_hash,
                    "built_at": rep.built_at,
                }),
                None,
                ctx.is_private,
            )
        }
        Err(e) => {
            let msg = if state.config.hide_paths {
                "build_failed".to_string()
            } else {
                e.0.clone()
            };
            if is_default || !state.tenant_manager.has_default_context() {
                *state.build_error.write() = Some(e.0);
            }
            error_response(StatusCode::INTERNAL_SERVER_ERROR, msg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validators() {
        assert!(validate_sort_dir("asc").is_ok());
        assert!(validate_sort_dir("desc").is_ok());
        assert_eq!(
            validate_sort_dir("sideways").unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert!(validate_min_confidence(Some(0.5)).is_ok());
        assert_eq!(
            validate_min_confidence(Some(1.2)).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert!(validate_rank("pagerank").is_ok());
        assert!(validate_rank("betweenness").is_ok());
        assert!(validate_rank("degree").is_ok());
        assert_eq!(
            validate_rank("magic").unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert!(validate_format("bin").unwrap());
        assert!(!validate_format("json").unwrap());
        assert_eq!(
            validate_format("xml").unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(parse_as_of_query(Some("2025-03-14")).unwrap(), Some(20250314));
        assert_eq!(
            parse_as_of_query(Some("2025-02-30")).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(validate_line_bounds(2, Some(5)).unwrap(), (2, Some(5)));
        assert_eq!(
            validate_line_bounds(10, Some(5)).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}
