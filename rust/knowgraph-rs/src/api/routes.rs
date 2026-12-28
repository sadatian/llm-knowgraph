//! Versioned read-only REST API (/api/v1) with lock-free ArcSwap reads, precompressed Bytes, and ETag/304.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use subtle::ConstantTimeEq;

use crate::api::{
    accept_encoding_str, enforce_csrf_if_authenticated, error_response, etag_matches,
    extract_cookie, json_bytes_response, json_obj_response, resolve_context, AppState,
};
use crate::auth::session::SESSION_COOKIE;
use crate::engine::analytics::{
    compute_archive_diff, extract_ego, find_shortest_path, replay_graph_up_to,
};
use crate::engine::delta_studio::validate_and_preview_delta;
use crate::metrics::{self, PROMETHEUS_CONTENT_TYPE};
use crate::models::{slug_re, DeltaDraftRequest};
use crate::store::compiled::{compiler_version, CompiledStore, ListRecordsParams};
use crate::store::search::SearchQuery;
use crate::VERSION;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/metrics", get(get_metrics))
        .route("/api/v1/health", get(get_health))
        .route("/api/v1/schema", get(get_schema))
        .route("/api/v1/meta", get(get_meta))
        .route("/api/v1/overview", get(get_overview))
        .route("/api/v1/graphs/{slug}/skeleton", get(get_graph_skeleton))
        .route("/api/v1/graphs/{slug}/records", get(list_graph_records))
        .route(
            "/api/v1/graphs/{slug}/records/{*record_id}",
            get(get_graph_record),
        )
        .route("/api/v1/graphs/{slug}/replay", get(replay_graph))
        .route("/api/v1/graphs/{slug}/ego/{*node_id}", get(get_graph_ego))
        .route("/api/v1/graphs/{slug}/path", get(get_shortest_path))
        .route("/api/v1/graphs/{slug}/deltas", get(get_graph_deltas))
        .route("/api/v1/graphs/{slug}/raw", get(get_graph_raw))
        .route("/api/v1/audit", get(get_audit))
        .route("/api/v1/search", get(search_records))
        .route("/api/v1/archive", get(list_archive))
        .route("/api/v1/archive/{filename}", get(get_archive_file))
        .route("/api/v1/reload", post(post_reload))
        .route("/api/v1/delta-studio/validate", post(post_delta_studio_validate))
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

fn validate_slug(slug: &str) -> Result<(), Response> {
    if !slug_re().is_match(slug) {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            format!("Invalid graph slug '{slug}'"),
        ));
    }
    Ok(())
}

fn validate_mode(mode: &str) -> Result<(), Response> {
    if mode != "folded" && mode != "canonical" {
        return Err(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid mode (expected 'folded' or 'canonical')",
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

fn validate_line_bounds(line_start: i64, line_end: Option<i64>) -> Result<(usize, Option<usize>), Response> {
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

fn require_store(ctx: &crate::auth::tenant::TenantContext) -> Result<Arc<CompiledStore>, Response> {
    ctx.store_handle
        .load()
        .ok_or_else(|| error_response(StatusCode::SERVICE_UNAVAILABLE, "Cache is still warming"))
}

async fn get_health(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let ctx_opt = match resolve_context(&state, &headers, false).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let cookie = extract_cookie(&headers, SESSION_COOKIE);
    let sess = state.session_manager.get_session(cookie.as_deref()).await;
    let has_reload_token = state.config.reload_token.is_some();
    let global_build_error = state.build_error.read().clone();

    let Some(ctx) = ctx_opt else {
        let payload = json!({
            "status": "auth_required",
            "version": VERSION,
            "read_only": true,
            "ready": state.ready.load(Ordering::Relaxed),
            "build_error": global_build_error,
            "reload_requires_token": has_reload_token,
            "backend": { "backend": "gdrive", "read_only": true, "selected": false },
            "schema_version": "1.1.1",
            "compiler_version": compiler_version(),
            "slug_count": 0,
            "slugs": [],
            "built_at": "",
            "last_build_ms": 0.0,
            "cache_hit": false,
            "dirty_slugs": [],
            "global_hash": "",
            "metrics": metrics::global().summary_json(state.tenant_manager.active_count()),
        });
        return json_obj_response(&headers, &payload, None, true);
    };

    let is_default = state
        .tenant_manager
        .default_context()
        .as_ref()
        .map(|def| Arc::ptr_eq(&ctx, def))
        .unwrap_or(false);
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

    let store_opt = ctx.store_handle.load();
    let (schema_ver, slugs, built_at, last_ms, cache_hit, dirty, ghash) = match store_opt {
        Some(ref s) => (
            s.schema_version.clone(),
            s.fingerprint.slug_hashes.keys().cloned().collect::<Vec<_>>(),
            s.built_at.clone(),
            s.last_report.elapsed_ms,
            s.last_report.cache_hit,
            s.last_report.dirty_slugs.clone(),
            s.fingerprint.global_hash.clone(),
        ),
        None => (
            "1.1.1".to_string(),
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
        "ready": state.ready.load(Ordering::Relaxed) || store_opt.is_some(),
        "build_error": if is_default { global_build_error } else { None },
        "reload_requires_token": has_reload_token && !is_own_tenant,
        "backend": backend_info,
        "schema_version": schema_ver,
        "compiler_version": compiler_version(),
        "slug_count": slugs.len(),
        "slugs": slugs,
        "built_at": built_at,
        "last_build_ms": last_ms,
        "cache_hit": cache_hit,
        "dirty_slugs": dirty,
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
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (bytes, enc) = store.schema_compiled.select(accept_encoding_str(&headers));
    let etag = store.get_etag(
        None,
        Some(&format!("schema:{}", enc.unwrap_or("raw"))),
        Some(&ctx.tenant_key),
    );
    json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
}

async fn get_meta(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (bytes, enc) = store.meta_graph.select(accept_encoding_str(&headers));
    let etag = store.get_etag(
        None,
        Some(&format!("meta:{}", enc.unwrap_or("raw"))),
        Some(&ctx.tenant_key),
    );
    json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
}

#[derive(Deserialize)]
struct OverviewQuery {
    max_nodes: Option<usize>,
    #[serde(default = "default_rank")]
    rank: String,
}

fn default_rank() -> String {
    "degree".to_string()
}

fn validate_rank(rank: &str) -> Result<(), Response> {
    if rank != "degree" && rank != "pagerank" {
        return Err(error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid rank (expected 'degree' or 'pagerank')",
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
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if let Some(max_nodes) = q.max_nodes {
        let cache_key = format!("overview:k={max_nodes}:r={}", q.rank);
        let etag = store.get_etag(None, Some(&cache_key), Some(&ctx.tenant_key));
        if etag_matches(
            headers.get("if-none-match").and_then(|v| v.to_str().ok()),
            Some(&etag),
        ) {
            return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
        }
        let projected = if let Some(cached) = store.get_cached_top_k(&cache_key) {
            cached
        } else {
            let raw_bytes = store.overview_supergraph.raw.clone();
            let rank = q.rank.clone();
            let computed = tokio::task::spawn_blocking(move || {
                let raw_val = serde_json::from_slice::<Value>(&raw_bytes).ok()?;
                Some(crate::compiler::projection::project_top_k_skeleton(
                    &raw_val, max_nodes, &rank,
                ))
            })
            .await;
            match computed {
                Ok(Some(val)) => {
                    store.insert_cached_top_k(cache_key, val.clone());
                    val
                }
                _ => {
                    return error_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Invalid overview artifact",
                    );
                }
            }
        };
        return json_obj_response(&headers, &projected, Some(&etag), ctx.is_private);
    }
    let (bytes, enc) = store.overview_supergraph.select(accept_encoding_str(&headers));
    let etag = store.get_etag(
        None,
        Some(&format!("overview:{}", enc.unwrap_or("raw"))),
        Some(&ctx.tenant_key),
    );
    json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
}

#[derive(Deserialize)]
struct SkeletonQuery {
    #[serde(default = "default_folded")]
    mode: String,
    #[serde(default = "default_force")]
    layout: String,
    max_nodes: Option<usize>,
    #[serde(default = "default_rank")]
    rank: String,
}

fn default_folded() -> String {
    "folded".to_string()
}
fn default_force() -> String {
    "force".to_string()
}

async fn get_graph_skeleton(
    State(state): State<Arc<AppState>>,
    Path(slug): Path<String>,
    Query(q): Query<SkeletonQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_slug(&slug) {
        return r;
    }
    if q.mode != "folded" && q.mode != "canonical" {
        return error_response(StatusCode::UNPROCESSABLE_ENTITY, "Invalid mode");
    }
    if !matches!(q.layout.as_str(), "force" | "hierarchical" | "concentric") {
        return error_response(StatusCode::UNPROCESSABLE_ENTITY, "Invalid layout");
    }
    if let Err(r) = validate_rank(&q.rank) {
        return r;
    }
    if let Err(r) = validate_max_nodes(q.max_nodes) {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let Some(sdata) = store.slugs.get(&slug) else {
        return error_response(StatusCode::NOT_FOUND, format!("Graph '{slug}' not found"));
    };
    let mdata = if q.mode == "canonical" {
        Arc::clone(&sdata.canonical)
    } else {
        Arc::clone(&sdata.folded)
    };
    let art = if let Some(cached) = mdata.try_get_cached_skeleton(&q.layout) {
        cached
    } else {
        let mdata_bg = Arc::clone(&mdata);
        let layout_bg = q.layout.clone();
        let precompress = state.config.precompress_gzip;
        match tokio::task::spawn_blocking(move || mdata_bg.get_skeleton(&layout_bg, precompress))
            .await
        {
            Ok(Some(a)) => a,
            _ => {
                return error_response(StatusCode::NOT_FOUND, format!("Graph '{slug}' not found"));
            }
        }
    };
    if let Some(max_nodes) = q.max_nodes {
        let cache_key = format!("skel:{slug}:{}:{}:k={max_nodes}:r={}", q.mode, q.layout, q.rank);
        let etag = store.get_etag(
            Some(&slug),
            Some(&format!("skel:{}:{}:k={max_nodes}:r={}", q.mode, q.layout, q.rank)),
            Some(&ctx.tenant_key),
        );
        if etag_matches(
            headers.get("if-none-match").and_then(|v| v.to_str().ok()),
            Some(&etag),
        ) {
            return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
        }
        let projected = if let Some(cached) = store.get_cached_top_k(&cache_key) {
            cached
        } else {
            let raw_bytes = art.raw.clone();
            let rank = q.rank.clone();
            let computed = tokio::task::spawn_blocking(move || {
                let raw_val = serde_json::from_slice::<Value>(&raw_bytes).ok()?;
                Some(crate::compiler::projection::project_top_k_skeleton(
                    &raw_val, max_nodes, &rank,
                ))
            })
            .await;
            match computed {
                Ok(Some(val)) => {
                    store.insert_cached_top_k(cache_key, val.clone());
                    val
                }
                _ => {
                    return error_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Invalid skeleton artifact",
                    );
                }
            }
        };
        return json_obj_response(&headers, &projected, Some(&etag), ctx.is_private);
    }
    let (bytes, enc) = art.select(accept_encoding_str(&headers));
    let etag = store.get_etag(
        Some(&slug),
        Some(&format!("skel:{}:{}:{}", q.mode, q.layout, enc.unwrap_or("raw"))),
        Some(&ctx.tenant_key),
    );
    json_bytes_response(&headers, bytes, Some(&etag), enc, ctx.is_private)
}

#[derive(Deserialize)]
struct ListRecordsQuery {
    #[serde(default = "default_folded")]
    mode: String,
    record_type: Option<String>,
    node_type: Option<String>,
    edge_rel: Option<String>,
    status: Option<String>,
    polarity: Option<String>,
    evidence_tier: Option<String>,
    delta_state: Option<String>,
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
    Path(slug): Path<String>,
    Query(q): Query<ListRecordsQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_slug(&slug) {
        return r;
    }
    if let Err(r) = validate_mode(&q.mode) {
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
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let include_record = q.include_record.unwrap_or(true);
    let etag = store.get_etag(
        Some(&slug),
        Some(&format!(
            "recs:{}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{}:{}:{}:{}:{}",
            q.mode,
            q.record_type,
            q.node_type,
            q.edge_rel,
            q.status,
            q.polarity,
            q.evidence_tier,
            q.delta_state,
            q.min_confidence,
            q.q,
            q.sort_by,
            q.sort_dir,
            q.offset,
            q.limit,
            include_record
        )),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let res = store.list_records(
        &slug,
        &ListRecordsParams {
            mode: &q.mode,
            record_type: q.record_type.as_deref(),
            node_type: q.node_type.as_deref(),
            edge_rel: q.edge_rel.as_deref(),
            status: q.status.as_deref(),
            polarity: q.polarity.as_deref(),
            evidence_tier: q.evidence_tier.as_deref(),
            delta_state: q.delta_state.as_deref(),
            min_confidence: q.min_confidence,
            q: q.q.as_deref(),
            sort_by: &q.sort_by,
            sort_dir: &q.sort_dir,
            offset: q.offset as usize,
            limit: q.limit as usize,
            include_record,
        },
    );
    json_obj_response(&headers, &res, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct ModeQuery {
    #[serde(default = "default_folded")]
    mode: String,
}

async fn get_graph_record(
    State(state): State<Arc<AppState>>,
    Path((slug, record_id)): Path<(String, String)>,
    Query(q): Query<ModeQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_slug(&slug) {
        return r;
    }
    if let Err(r) = validate_mode(&q.mode) {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(
        Some(&slug),
        Some(&format!("rec:{}:{record_id}", q.mode)),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let Some(rec) = store.get_record(&slug, &record_id, &q.mode) else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("Record '{record_id}' not found in '{slug}'"),
        );
    };
    json_obj_response(&headers, &rec, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct ReplayQuery {
    #[serde(default)]
    up_to_delta: i64,
}

async fn replay_graph(
    State(state): State<Arc<AppState>>,
    Path(slug): Path<String>,
    Query(q): Query<ReplayQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_slug(&slug) {
        return r;
    }
    if q.up_to_delta < 0 {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "up_to_delta must be >= 0",
        );
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(
        Some(&slug),
        Some(&format!("replay:{}", q.up_to_delta)),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let Some(sdata) = store.slugs.get(&slug).cloned() else {
        return error_response(StatusCode::NOT_FOUND, format!("Graph '{slug}' not found"));
    };
    let store_bg = Arc::clone(&store);
    let up_to = q.up_to_delta as usize;
    let proj = match tokio::task::spawn_blocking(move || {
        replay_graph_up_to(&store_bg, &sdata, up_to)
    })
    .await
    {
        Ok(p) => p,
        Err(_) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Replay worker task failed",
            );
        }
    };
    json_obj_response(&headers, &proj, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct EgoQuery {
    #[serde(default = "default_hops")]
    hops: i64,
    #[serde(default = "default_folded")]
    mode: String,
}

fn default_hops() -> i64 {
    1
}

async fn get_graph_ego(
    State(state): State<Arc<AppState>>,
    Path((slug, node_id)): Path<(String, String)>,
    Query(q): Query<EgoQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_slug(&slug) {
        return r;
    }
    if let Err(r) = validate_mode(&q.mode) {
        return r;
    }
    if !(1..=2).contains(&q.hops) {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "hops must be 1 or 2",
        );
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(
        Some(&slug),
        Some(&format!("ego:{}:{}:{node_id}", q.mode, q.hops)),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let Some(sdata) = store.slugs.get(&slug) else {
        return error_response(StatusCode::NOT_FOUND, format!("Graph '{slug}' not found"));
    };
    let mdata = if q.mode == "canonical" {
        &sdata.canonical
    } else {
        &sdata.folded
    };
    let res = extract_ego(mdata, &node_id, q.hops as usize);
    json_obj_response(&headers, &res, Some(&etag), ctx.is_private)
}

#[derive(Deserialize)]
struct PathQuery {
    src: String,
    dst: String,
    #[serde(default = "default_folded")]
    mode: String,
}

async fn get_shortest_path(
    State(state): State<Arc<AppState>>,
    Path(slug): Path<String>,
    Query(q): Query<PathQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_slug(&slug) {
        return r;
    }
    if let Err(r) = validate_non_empty("src", &q.src) {
        return r;
    }
    if let Err(r) = validate_non_empty("dst", &q.dst) {
        return r;
    }
    if let Err(r) = validate_mode(&q.mode) {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(
        Some(&slug),
        Some(&format!("path:{}:{}:{}", q.mode, q.src, q.dst)),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let Some(sdata) = store.slugs.get(&slug) else {
        return error_response(StatusCode::NOT_FOUND, format!("Graph '{slug}' not found"));
    };
    let mdata = if q.mode == "canonical" {
        &sdata.canonical
    } else {
        &sdata.folded
    };
    let res = find_shortest_path(mdata, &q.src, &q.dst);
    json_obj_response(&headers, &res, Some(&etag), ctx.is_private)
}

async fn get_graph_deltas(
    State(state): State<Arc<AppState>>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_slug(&slug) {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(Some(&slug), Some("deltas"), Some(&ctx.tenant_key));
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let deltas: Vec<Value> = if let Some(sdata) = store.slugs.get(&slug).cloned() {
        let store_bg = Arc::clone(&store);
        match tokio::task::spawn_blocking(move || {
            sdata
                .processed_deltas(store_bg.raw_schema.as_ref())
                .iter()
                .map(|d| d.to_json())
                .collect::<Vec<Value>>()
        })
        .await
        {
            Ok(v) => v,
            Err(_) => {
                return error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Delta log worker task failed",
                );
            }
        }
    } else {
        Vec::new()
    };
    json_obj_response(
        &headers,
        &json!({ "graph_id": slug, "deltas": deltas }),
        Some(&etag),
        ctx.is_private,
    )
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
    Path(slug): Path<String>,
    Query(q): Query<RawQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = validate_slug(&slug) {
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
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };

    let raw_file = q.file.trim();
    if raw_file.contains("..") || raw_file.contains('\\') || raw_file.starts_with('/') {
        return error_response(StatusCode::BAD_REQUEST, "Invalid raw file path");
    }

    let relpath = if raw_file == "graph" || raw_file == format!("graphs/{slug}.jsonl") {
        format!("graphs/{slug}.jsonl")
    } else if raw_file == "schema.json" || raw_file == "index.json" {
        raw_file.to_string()
    } else if let Some(dname) = raw_file.strip_prefix("deltas/") {
        if dname.contains('/') || !dname.starts_with(&format!("{slug}__")) || !dname.ends_with(".jsonl") {
            return error_response(
                StatusCode::BAD_REQUEST,
                "Invalid delta file for requested graph slug",
            );
        }
        raw_file.to_string()
    } else if !raw_file.contains('/')
        && raw_file.starts_with(&format!("{slug}__"))
        && raw_file.ends_with(".jsonl")
    {
        format!("deltas/{raw_file}")
    } else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "Requested raw file is not associated with this graph slug",
        );
    };

    let etag = store.get_etag(
        Some(&slug),
        Some(&format!("raw:{relpath}:{line_start}:{line_end:?}")),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let (sliced, total) = match ctx
        .storage
        .read_lines(&relpath, line_start, line_end)
        .await
    {
        Ok(v) => v,
        Err(e) => return error_response(StatusCode::NOT_FOUND, e.0),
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
struct AuditQuery {
    slug: Option<String>,
    #[serde(default = "default_folded")]
    mode: String,
}

async fn get_audit(
    State(state): State<Arc<AppState>>,
    Query(q): Query<AuditQuery>,
    headers: HeaderMap,
) -> Response {
    if let Some(ref s) = q.slug {
        if let Err(r) = validate_slug(s) {
            return r;
        }
    }
    if let Err(r) = validate_mode(&q.mode) {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(
        q.slug.as_deref(),
        Some(&format!("audit:{}", q.mode)),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let data = store.get_audit(q.slug.as_deref(), &q.mode);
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
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(
        p.graph.as_deref(),
        Some(&format!(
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
        )),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let hits = store.search_index.search(&SearchQuery {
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
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(None, Some("archive"), Some(&ctx.tenant_key));
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for item in &store.archive_index {
        let stem = item["stem"].as_str().unwrap_or("").to_string();
        grouped.entry(stem).or_default().push(item.clone());
    }
    let grouped_map: Map<String, Value> = grouped
        .into_iter()
        .map(|(k, v)| (k, Value::Array(v)))
        .collect();
    json_obj_response(
        &headers,
        &json!({
            "total": store.archive_index.len(),
            "items": store.archive_index,
            "grouped": Value::Object(grouped_map),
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
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let etag = store.get_etag(
        None,
        Some(&format!("archive:{filename}:{}", q.diff_with_live)),
        Some(&ctx.tenant_key),
    );
    if etag_matches(
        headers.get("if-none-match").and_then(|v| v.to_str().ok()),
        Some(&etag),
    ) {
        return json_obj_response(&headers, &Value::Null, Some(&etag), ctx.is_private);
    }
    match compute_archive_diff(ctx.storage.as_ref(), &store, &filename, q.diff_with_live).await {
        Ok(res) => json_obj_response(&headers, &res, Some(&etag), ctx.is_private),
        Err(e) => error_response(StatusCode::NOT_FOUND, e.0),
    }
}

#[derive(Deserialize)]
struct ReloadQuery {
    #[serde(default)]
    force: bool,
}

fn verify_reload_token(headers: &HeaderMap, expected: &str) -> Result<(), Response> {
    let auth_hdr = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let bearer = {
        let mut parts = auth_hdr.split_whitespace();
        match (parts.next(), parts.next(), parts.next()) {
            (Some(scheme), Some(tok), None) if scheme.eq_ignore_ascii_case("bearer") => tok,
            _ => "",
        }
    };
    let provided = if !bearer.is_empty() {
        bearer
    } else {
        headers
            .get("x-knowgraph-reload-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    if provided.is_empty() || !bool::from(provided.as_bytes().ct_eq(expected.as_bytes())) {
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
    let is_own_gdrive_session = match sess.as_ref() {
        Some(s) => {
            let inner = s.inner.lock().await;
            inner.active_mode == "gdrive"
                && inner
                    .selected_folder_id
                    .as_deref()
                    .map(|id| !id.is_empty())
                    .unwrap_or(false)
        }
        None => false,
    };
    if let Some(ref expected) = state.config.reload_token {
        if !is_own_gdrive_session {
            if let Err(r) = verify_reload_token(&headers, expected) {
                return r;
            }
        }
    }

    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };

    let is_default = state
        .tenant_manager
        .default_context()
        .as_ref()
        .map(|def| Arc::ptr_eq(&ctx, def))
        .unwrap_or(false);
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
                    "dirty_slugs": rep.dirty_slugs,
                    "deleted_slugs": rep.deleted_slugs,
                    "total_slugs": rep.total_slugs,
                    "elapsed_ms": rep.elapsed_ms,
                    "global_hash": rep.global_hash,
                    "built_at": rep.built_at,
                }),
                None,
                ctx.is_private,
            )
        }
        Err(e) => {
            if is_default || !state.tenant_manager.has_default_context() {
                *state.build_error.write() = Some(e.0.clone());
            }
            error_response(StatusCode::INTERNAL_SERVER_ERROR, e.0)
        }
    }
}

async fn post_delta_studio_validate(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(draft): Json<DeltaDraftRequest>,
) -> Response {
    if let Err(r) = enforce_csrf_if_authenticated(&state, &headers).await {
        return r;
    }
    let ctx = match resolve_context(&state, &headers, true).await {
        Ok(Some(c)) => c,
        Ok(None) => return error_response(StatusCode::UNAUTHORIZED, "Authentication required"),
        Err(r) => return r,
    };
    let store = match require_store(&ctx) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let res = validate_and_preview_delta(&draft, &store);
    json_obj_response(&headers, &res, None, ctx.is_private)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_mode_and_sort_dir() {
        assert!(validate_mode("folded").is_ok());
        assert!(validate_mode("canonical").is_ok());
        assert_eq!(
            validate_mode("invalid").unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        assert!(validate_sort_dir("asc").is_ok());
        assert!(validate_sort_dir("desc").is_ok());
        assert_eq!(
            validate_sort_dir("sideways").unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[test]
    fn test_validate_min_confidence() {
        assert!(validate_min_confidence(None).is_ok());
        assert!(validate_min_confidence(Some(0.0)).is_ok());
        assert!(validate_min_confidence(Some(0.75)).is_ok());
        assert!(validate_min_confidence(Some(1.0)).is_ok());
        assert_eq!(
            validate_min_confidence(Some(-0.1)).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            validate_min_confidence(Some(1.1)).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            validate_min_confidence(Some(f64::NAN)).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            validate_min_confidence(Some(f64::INFINITY))
                .unwrap_err()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[test]
    fn test_validate_non_empty() {
        assert!(validate_non_empty("src", "node:a").is_ok());
        assert_eq!(
            validate_non_empty("src", "").unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[test]
    fn test_validate_line_bounds() {
        assert_eq!(validate_line_bounds(1, None).unwrap(), (1, None));
        assert_eq!(validate_line_bounds(2, Some(5)).unwrap(), (2, Some(5)));
        assert_eq!(validate_line_bounds(3, Some(3)).unwrap(), (3, Some(3)));
        assert_eq!(
            validate_line_bounds(0, None).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            validate_line_bounds(-1, None).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            validate_line_bounds(1, Some(0)).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            validate_line_bounds(10, Some(5)).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}

