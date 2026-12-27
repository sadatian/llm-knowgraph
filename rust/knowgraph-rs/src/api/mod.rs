//! Axum HTTP application factory, shared AppState, security headers, CORS, compression, and helpers.

pub mod auth_routes;
pub mod routes;

use axum::body::Body;
use axum::extract::State;
use axum::http::header::{
    self, HeaderName, HeaderValue, ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE,
    COOKIE, ETAG, IF_NONE_MATCH, PRAGMA, VARY,
};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use bytes::Bytes;
use parking_lot::RwLock;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::auth::oauth::{GDriveOAuthClient, GDriveOAuthConfig};
use crate::auth::session::{SessionManager, SESSION_COOKIE};
use crate::auth::tenant::{TenantContext, TenantManager};
use crate::config::{AppConfig, BackendType};
use crate::storage::create_storage_backend;
use crate::store::compiled::StoreHandle;
use crate::VERSION;

pub struct AppState {
    pub config: AppConfig,
    pub http_client: reqwest::Client,
    pub oauth_client: GDriveOAuthClient,
    pub session_manager: Arc<SessionManager>,
    pub tenant_manager: Arc<TenantManager>,
    pub ready: AtomicBool,
    pub build_error: RwLock<Option<String>>,
}

pub fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("Failed building reqwest HTTP client")
}

pub async fn init_app_state(config: AppConfig, auto_build: bool) -> Arc<AppState> {
    let http_client = build_http_client();
    let mut default_ctx: Option<Arc<TenantContext>> = None;
    let mut initial_ready = true;
    let mut initial_error: Option<String> = None;

    let mut adc_only = false;
    let should_init_default = match config.backend {
        BackendType::Local => config.resolved_root().is_dir(),
        BackendType::GDrive => {
            let has_explicit_auth = config.gdrive_token_json.is_some()
                || config.gdrive_service_account.is_some()
                || crate::config::expand_tilde(&config.gdrive_token).is_file();
            let allow_adc = config.headless && config.gdrive_folder_id.is_some();
            if !has_explicit_auth && allow_adc {
                adc_only = true;
            }
            has_explicit_auth || allow_adc
        }
    };

    if should_init_default {
        match create_storage_backend(&config, http_client.clone()) {
            Ok(storage) => {
                let store_handle = Arc::new(StoreHandle::new(
                    Arc::clone(&storage),
                    config.precompress_gzip,
                ));
                let mut adc_failed = false;
                if auto_build && !config.lazy_build {
                    if let Err(e) = store_handle.build(false).await {
                        if adc_only {
                            tracing::warn!(
                                "Cloud ADC Google Drive backend failed during startup ({e}); falling back to auth_required."
                            );
                            adc_failed = true;
                        } else {
                            initial_error = Some(e.0);
                            initial_ready = false;
                        }
                    }
                } else if auto_build && config.lazy_build {
                    initial_ready = false;
                }
                if !adc_failed {
                    let is_private = storage.backend_name() != "local";
                    let tenant_key = if is_private {
                        "default_gdrive".to_string()
                    } else {
                        "default_local".to_string()
                    };
                    default_ctx = Some(Arc::new(TenantContext {
                        tenant_key,
                        storage,
                        store_handle,
                        is_private,
                        owner_sub: None,
                        folder_id: config.gdrive_folder_id.clone(),
                        folder_name: Some(config.gdrive_folder_name.clone()),
                    }));
                }
            }
            Err(e) => {
                tracing::warn!("Default storage backend not initialized: {e}");
            }
        }
    }

    let oauth_cfg = GDriveOAuthConfig::resolve(&config);
    let oauth_client = GDriveOAuthClient::new(oauth_cfg, http_client.clone());
    let session_manager = Arc::new(SessionManager::new(
        config.session_secret.as_deref(),
        config.session_ttl_seconds,
        oauth_client.clone(),
    ));
    let tenant_manager = Arc::new(TenantManager::new(
        &config,
        default_ctx,
        http_client.clone(),
    ));

    Arc::new(AppState {
        config,
        http_client,
        oauth_client,
        session_manager,
        tenant_manager,
        ready: AtomicBool::new(initial_ready),
        build_error: RwLock::new(initial_error),
    })
}

pub fn create_router(state: Arc<AppState>) -> Router {
    let mut app = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .merge(auth_routes::router())
        .merge(routes::router());

    if let Some(static_dir) = state.config.resolved_static_dir() {
        let index_path = static_dir.join("index.html");
        app = app
            .route_service("/", ServeFile::new(index_path))
            .nest_service("/static", ServeDir::new(static_dir));
    }

    // Dynamic compression for non-precompressed responses (skips already-encoded responses)
    app = app.layer(CompressionLayer::new().br(true).gzip(true));

    if !state.config.cors_origins.is_empty() {
        let origins: Vec<HeaderValue> = state
            .config
            .cors_origins
            .iter()
            .filter_map(|o| HeaderValue::from_str(o).ok())
            .collect();
        let cors = CorsLayer::new()
            .allow_origin(origins)
            .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
            .allow_headers(tower_http::cors::Any);
        app = app.layer(cors);
    }

    app.layer(middleware::from_fn(security_headers_middleware))
        .with_state(state)
}

async fn security_headers_middleware(req: Request<Body>, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers
        .entry(HeaderName::from_static("x-content-type-options"))
        .or_insert_with(|| HeaderValue::from_static("nosniff"));
    headers
        .entry(HeaderName::from_static("x-frame-options"))
        .or_insert_with(|| HeaderValue::from_static("DENY"));
    headers
        .entry(HeaderName::from_static("referrer-policy"))
        .or_insert_with(|| HeaderValue::from_static("no-referrer"));
    headers
        .entry(HeaderName::from_static("permissions-policy"))
        .or_insert_with(|| HeaderValue::from_static("camera=(), microphone=(), geolocation=()"));
    headers
        .entry(HeaderName::from_static("content-security-policy"))
        .or_insert_with(|| {
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self' https://unpkg.com; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
            )
        });
    resp
}

async fn healthz() -> Response {
    let body = serde_json::to_vec(&json!({ "status": "ok", "version": VERSION })).unwrap();
    (
        StatusCode::OK,
        [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
        body,
    )
        .into_response()
}

async fn readyz(State(state): State<Arc<AppState>>) -> Response {
    let is_ready = state.ready.load(Ordering::Relaxed)
        || state
            .tenant_manager
            .default_context
            .as_ref()
            .and_then(|c| c.store_handle.load())
            .is_some();
    if is_ready {
        let body = serde_json::to_vec(&json!({ "status": "ready", "version": VERSION })).unwrap();
        (
            StatusCode::OK,
            [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
            body,
        )
            .into_response()
    } else {
        let err = state.build_error.read().clone();
        let body = serde_json::to_vec(&json!({ "status": "warming", "error": err })).unwrap();
        (
            StatusCode::SERVICE_UNAVAILABLE,
            [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
            body,
        )
            .into_response()
    }
}

/// Extract a named cookie value from the HTTP `Cookie` header.
pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// RFC 9110 weak-comparison ETag match supporting comma-separated lists, `W/` prefix, and `*`.
pub fn etag_matches(if_none_match: Option<&str>, etag: Option<&str>) -> bool {
    let (Some(inm), Some(target)) = (if_none_match, etag) else {
        return false;
    };
    let norm_target = target.strip_prefix("W/").unwrap_or(target);
    for raw_tag in inm.split(',') {
        let tag = raw_tag.trim();
        if tag == "*" {
            return true;
        }
        let tag = tag.strip_prefix("W/").unwrap_or(tag);
        if tag == norm_target {
            return true;
        }
    }
    false
}

pub fn apply_cache_headers(
    headers: &mut HeaderMap,
    is_private: bool,
    vary_encoding: bool,
    etag: Option<&str>,
    content_encoding: Option<&str>,
) {
    if is_private {
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static("private, no-store, max-age=0"),
        );
        headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
        headers.insert(
            VARY,
            HeaderValue::from_static(if vary_encoding {
                "Cookie, Accept-Encoding"
            } else {
                "Cookie"
            }),
        );
    } else {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        if vary_encoding {
            headers.insert(VARY, HeaderValue::from_static("Accept-Encoding"));
        }
    }
    if let Some(et) = etag {
        if let Ok(hv) = HeaderValue::from_str(et) {
            headers.insert(ETAG, hv);
        }
    }
    if let Some(enc) = content_encoding {
        if let Ok(hv) = HeaderValue::from_str(enc) {
            headers.insert(CONTENT_ENCODING, hv);
        }
    }
}

pub fn json_bytes_response(
    req_headers: &HeaderMap,
    payload: Bytes,
    etag: Option<&str>,
    content_encoding: Option<&str>,
    is_private: bool,
) -> Response {
    let inm = req_headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok());
    if etag_matches(inm, etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        apply_cache_headers(resp.headers_mut(), is_private, true, etag, None);
        return resp;
    }
    let mut resp = Response::new(Body::from(payload));
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    apply_cache_headers(resp.headers_mut(), is_private, true, etag, content_encoding);
    resp
}

pub fn json_obj_response(
    req_headers: &HeaderMap,
    obj: &Value,
    etag: Option<&str>,
    is_private: bool,
) -> Response {
    let inm = req_headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok());
    if etag_matches(inm, etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        apply_cache_headers(resp.headers_mut(), is_private, false, etag, None);
        return resp;
    }
    let body = serde_json::to_vec(obj).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::new(Body::from(body));
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    apply_cache_headers(resp.headers_mut(), is_private, false, etag, None);
    resp
}

pub fn error_response(status: StatusCode, detail: impl Into<String>) -> Response {
    let body = serde_json::to_vec(&json!({ "detail": detail.into() })).unwrap();
    (
        status,
        [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
        body,
    )
        .into_response()
}

pub fn accept_encoding_str(headers: &HeaderMap) -> &str {
    headers
        .get(ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

pub async fn resolve_context(
    state: &AppState,
    headers: &HeaderMap,
    require_ready: bool,
) -> Result<Option<Arc<TenantContext>>, Response> {
    let cookie = extract_cookie(headers, SESSION_COOKIE);
    if let Some(sess) = state.session_manager.get_session(cookie.as_deref()).await {
        let (active_mode, selected_fid, selected_fname) = {
            let inner = sess.inner.lock().await;
            (
                inner.active_mode.clone(),
                inner.selected_folder_id.clone(),
                inner.selected_folder_name.clone(),
            )
        };
        if active_mode == "gdrive" {
            let Some(fid) = selected_fid else {
                if require_ready {
                    return Err(error_response(
                        StatusCode::CONFLICT,
                        "Authenticated with Google Drive, but no directory is selected yet",
                    ));
                }
                return Ok(None);
            };
            let ctx = match state
                .tenant_manager
                .get_existing_gdrive_context(&sess.user_sub, &fid)
            {
                Some(c) => c,
                None => {
                    let fname = selected_fname.as_deref().unwrap_or(&fid);
                    match state
                        .tenant_manager
                        .get_or_build_gdrive_context(
                            Arc::clone(&sess),
                            Arc::clone(&state.session_manager),
                            &fid,
                            fname,
                            false,
                        )
                        .await
                    {
                        Ok((c, _)) => c,
                        Err(e) => return Err(error_response(StatusCode::UNAUTHORIZED, e.0)),
                    }
                }
            };
            if ctx.owner_sub.as_deref() != Some(sess.user_sub.as_str()) {
                return Err(error_response(
                    StatusCode::FORBIDDEN,
                    "Tenant isolation check failed",
                ));
            }
            return Ok(Some(ctx));
        }
    }

    if let Some(ref def) = state.tenant_manager.default_context {
        return Ok(Some(Arc::clone(def)));
    }

    if require_ready {
        return Err(error_response(
            StatusCode::UNAUTHORIZED,
            "Google Drive sign-in and directory selection required",
        ));
    }
    Ok(None)
}

pub async fn enforce_csrf_if_authenticated(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(), Response> {
    if let Some(fetch_site) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        if fetch_site.trim().eq_ignore_ascii_case("cross-site") {
            return Err(error_response(
                StatusCode::FORBIDDEN,
                "Cross-site POST request blocked",
            ));
        }
    }
    let cookie = extract_cookie(headers, SESSION_COOKIE);
    if let Some(sess) = state.session_manager.get_session(cookie.as_deref()).await {
        let provided = headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
        if !state.session_manager.verify_csrf(&sess, provided) {
            return Err(error_response(
                StatusCode::FORBIDDEN,
                "Invalid or missing CSRF token",
            ));
        }
    }
    Ok(())
}

pub fn set_cookie_header(
    name: &str,
    value: &str,
    max_age: u64,
    path: &str,
    secure: bool,
) -> HeaderValue {
    let mut s = format!("{name}={value}; Max-Age={max_age}; Path={path}; HttpOnly; SameSite=Lax");
    if secure {
        s.push_str("; Secure");
    }
    HeaderValue::from_str(&s).unwrap_or_else(|_| HeaderValue::from_static(""))
}

pub fn delete_cookie_header(name: &str, path: &str) -> HeaderValue {
    let s = format!("{name}=; Max-Age=0; Path={path}; HttpOnly; SameSite=Lax");
    HeaderValue::from_str(&s).unwrap_or_else(|_| HeaderValue::from_static(""))
}

pub fn cookie_secure_flag(config: &AppConfig, headers: &HeaderMap) -> bool {
    if let Some(sec) = config.cookie_secure {
        return sec;
    }
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.eq_ignore_ascii_case("https"))
        .unwrap_or(false)
}

pub fn append_private_no_store(headers: &mut HeaderMap) {
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store, max-age=0"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(header::VARY, HeaderValue::from_static("Cookie"));
}
