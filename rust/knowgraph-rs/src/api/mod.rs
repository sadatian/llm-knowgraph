//! Axum HTTP application factory, shared AppState, security headers, CORS, compression, and helpers.

pub mod auth_routes;
pub mod routes;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::header::{
    self, HeaderName, HeaderValue, ACCEPT_ENCODING, AUTHORIZATION, CACHE_CONTROL, CONTENT_ENCODING,
    CONTENT_TYPE, COOKIE, ETAG, IF_NONE_MATCH, PRAGMA, RETRY_AFTER, VARY, WWW_AUTHENTICATE,
};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine as _;
use bytes::Bytes;
use parking_lot::{Mutex, RwLock};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tower::ServiceBuilder;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::auth::oauth::{GDriveOAuthClient, GDriveOAuthConfig};
use crate::auth::session::{SessionManager, UpstashRedisSessionStore, SESSION_COOKIE};
use crate::auth::tenant::{TenantContext, TenantManager};
use crate::config::{AppConfig, BackendType};
use crate::storage::create_storage_backend;
use crate::store::workspace_store::StoreHandle;
use crate::VERSION;

pub const MAX_REQUEST_BODY_BYTES: usize = 2 * 1024 * 1024;
const RATE_LIMIT_MAX_BUCKETS: usize = 4096;
const RATE_LIMIT_STALE_DURATION: Duration = Duration::from_secs(600);
pub const CSP_HEADER_VALUE: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self' https://api.github.com https://raw.githubusercontent.com; frame-ancestors 'none'; base-uri 'self'; form-action 'self'";

/// Thread-safe bounded in-memory token-bucket rate limiter.
pub struct TokenBucketLimiter {
    buckets: Mutex<HashMap<(String, String), (f64, Instant)>>,
    max_buckets: usize,
    stale_after: Duration,
}

impl Default for TokenBucketLimiter {
    fn default() -> Self {
        Self::new(RATE_LIMIT_MAX_BUCKETS, RATE_LIMIT_STALE_DURATION)
    }
}

impl TokenBucketLimiter {
    pub fn new(max_buckets: usize, stale_after: Duration) -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
            max_buckets,
            stale_after,
        }
    }

    /// Consume 1 token for `(rule, key)`. Returns `Ok(())` if allowed, or `Err(retry_after_secs)`.
    pub fn allow(
        &self,
        rule: &str,
        key: &str,
        capacity: f64,
        refill_per_sec: f64,
        now: Instant,
    ) -> Result<(), u64> {
        let mut map = self.buckets.lock();
        if map.len() >= self.max_buckets {
            map.retain(|_, (_, last_ts)| now.saturating_duration_since(*last_ts) <= self.stale_after);
            if map.len() >= self.max_buckets {
                if let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, (_, last_ts))| *last_ts)
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&oldest_key);
                }
            }
        }

        let bucket_key = (rule.to_string(), key.to_string());
        let (tokens, last_ts) = map.get(&bucket_key).copied().unwrap_or((capacity, now));
        let elapsed = now.saturating_duration_since(last_ts).as_secs_f64();
        let refilled = (tokens + elapsed * refill_per_sec).min(capacity);
        if refilled >= 1.0 {
            map.insert(bucket_key, (refilled - 1.0, now));
            Ok(())
        } else {
            map.insert(bucket_key, (refilled, now));
            let wait_secs = ((1.0 - refilled) / refill_per_sec).ceil().max(1.0) as u64;
            Err(wait_secs)
        }
    }

    /// Check whether `(rule, key)` is currently exhausted without consuming a token.
    pub fn check_blocked(
        &self,
        rule: &str,
        key: &str,
        capacity: f64,
        refill_per_sec: f64,
        now: Instant,
    ) -> Result<(), u64> {
        let map = self.buckets.lock();
        let bucket_key = (rule.to_string(), key.to_string());
        let Some(&(tokens, last_ts)) = map.get(&bucket_key) else {
            return Ok(());
        };
        let elapsed = now.saturating_duration_since(last_ts).as_secs_f64();
        let refilled = (tokens + elapsed * refill_per_sec).min(capacity);
        if refilled >= 1.0 {
            Ok(())
        } else {
            let wait_secs = ((1.0 - refilled) / refill_per_sec).ceil().max(1.0) as u64;
            Err(wait_secs)
        }
    }
}

const DEV_PASS_MAX_HEADER_BYTES: usize = 4096;
const DEV_PASS_MAX_FAILS: f64 = 10.0;
const DEV_PASS_REFILL_PER_SEC: f64 = 10.0 / 60.0;

pub fn rate_limit_rule(method: &Method, path: &str) -> Option<(&'static str, f64, f64)> {
    if *method == Method::POST && path == "/api/v1/reload" {
        Some(("reload", 6.0, 6.0 / 60.0))
    } else if *method == Method::GET && path == "/api/v1/search" {
        Some(("search", 120.0, 2.0))
    } else if *method == Method::GET
        && path.starts_with("/api/v1/graphs/")
        && path.ends_with("/path")
    {
        Some(("path", 60.0, 1.0))
    } else if *method == Method::GET
        && path.starts_with("/api/v1/graphs/")
        && path.ends_with("/raw")
    {
        Some(("raw", 60.0, 1.0))
    } else if *method == Method::GET && path.starts_with("/api/v1/archive/") {
        Some(("archive", 60.0, 1.0))
    } else if *method == Method::GET && path == "/api/v1/auth/gdrive/login" {
        Some(("oauth_login", 20.0, 20.0 / 60.0))
    } else {
        None
    }
}

pub fn is_auth_exempt_path(path: &str) -> bool {
    if !path.starts_with("/api/v1/") {
        return true;
    }
    if path == "/api/v1/health" {
        return true;
    }
    if path == "/api/v1/auth/gdrive" || path.starts_with("/api/v1/auth/gdrive/") {
        return true;
    }
    false
}

pub struct AppState {
    pub config: AppConfig,
    pub http_client: reqwest::Client,
    pub oauth_client: GDriveOAuthClient,
    pub session_manager: Arc<SessionManager>,
    pub tenant_manager: Arc<TenantManager>,
    pub rate_limiter: TokenBucketLimiter,
    pub ready: AtomicBool,
    pub build_error: RwLock<Option<String>>,
    pub adc_only: bool,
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
        BackendType::GitHub => {
            config
                .github_owner
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                && config
                    .github_repo
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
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
                    let tenant_key = match storage.backend_name() {
                        "local" => "default_local".to_string(),
                        "github" => "default_github".to_string(),
                        _ => "default_gdrive".to_string(),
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
    if let Some(redis_store) = UpstashRedisSessionStore::from_config(
        http_client.clone(),
        config.upstash_redis_rest_url.as_deref(),
        config.upstash_redis_rest_token.as_deref(),
        session_manager.secret_bytes(),
    ) {
        session_manager.set_external_store(Arc::new(redis_store));
        tracing::info!("External AEAD-encrypted Upstash Redis session store active");
    }
    let tenant_manager = Arc::new(TenantManager::new(
        &config,
        default_ctx,
        http_client.clone(),
    ));
    let tm_for_expiry = Arc::clone(&tenant_manager);
    session_manager.set_on_user_expired(Arc::new(move |user_sub| {
        tm_for_expiry.purge_user_caches(user_sub);
    }));

    Arc::new(AppState {
        config,
        http_client,
        oauth_client,
        session_manager,
        tenant_manager,
        rate_limiter: TokenBucketLimiter::default(),
        ready: AtomicBool::new(initial_ready),
        build_error: RwLock::new(initial_error),
        adc_only,
    })
}

/// Run the deferred initial AOT build when `KNOWGRAPH_LAZY_BUILD=true`.
/// If `adc_only` (headless GDrive without explicit token) fails because Cloud ADC
/// credentials are unavailable, clears `default_context` and transitions `/readyz`
/// cleanly to `200` (`status: "auth_required"`).
pub async fn run_lazy_initial_build(state: Arc<AppState>) {
    if let Some(def_ctx) = state.tenant_manager.default_context() {
        match def_ctx.store_handle.build(false).await {
            Ok(rep) => {
                tracing::info!(
                    "Background AOT build ready: {} partition(s) in {:.2} ms",
                    rep.total_partitions,
                    rep.elapsed_ms
                );
                state.ready.store(true, Ordering::Relaxed);
            }
            Err(e) => {
                if state.adc_only {
                    tracing::warn!(
                        "Background Cloud ADC Google Drive backend failed ({e}); falling back to auth_required."
                    );
                    state.tenant_manager.clear_default_context();
                    *state.build_error.write() = None;
                    state.ready.store(true, Ordering::Relaxed);
                } else {
                    tracing::error!("Background initial AOT build failed: {e}");
                    *state.build_error.write() = Some(e.0);
                }
            }
        }
    }
}

pub fn create_router(state: Arc<AppState>) -> Router {
    let mut app = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .merge(auth_routes::router())
        .merge(routes::router());

    if let Some(static_dir) = state.config.resolved_static_dir() {
        let index_path = static_dir.join("index.html");
        let index_svc = ServiceBuilder::new()
            .layer(SetResponseHeaderLayer::overriding(
                CACHE_CONTROL,
                HeaderValue::from_static("no-cache"),
            ))
            .service(ServeFile::new(index_path));
        let static_svc = ServiceBuilder::new()
            .layer(SetResponseHeaderLayer::overriding(
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=3600"),
            ))
            .service(ServeDir::new(static_dir));
        app = app
            .route_service("/", index_svc)
            .nest_service("/static", static_svc);
    }

    // Dynamic compression for non-precompressed responses (skips already-encoded responses)
    app = app
        .layer(CompressionLayer::new().br(true).gzip(true))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            rate_limit_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            require_auth_middleware,
        ))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES));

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

    // Place dev_password_gate_middleware outside CORS and all handlers so no preflight,
    // static asset, HTML shell, WASM bundle, or API payload is ever served unauthenticated.
    app.layer(middleware::from_fn_with_state(
        Arc::clone(&state),
        dev_password_gate_middleware,
    ))
    .layer(middleware::from_fn_with_state(
        Arc::clone(&state),
        security_headers_middleware,
    ))
    .layer(middleware::from_fn(request_id_and_log_middleware))
    .with_state(state)
}

fn is_dev_password_gate_exempt(path: &str, config: &AppConfig) -> bool {
    if matches!(path, "/healthz" | "/readyz") {
        return true;
    }
    path == "/metrics"
        && config
            .metrics_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
}

fn client_ip_key(
    state: &AppState,
    headers: &HeaderMap,
    extensions: &axum::http::Extensions,
) -> String {
    if state.config.trust_proxy {
        // Use the rightmost non-empty X-Forwarded-For entry appended by the trusted
        // reverse proxy (e.g. Render / Cloudflare / Cloud Run) so clients cannot spoof
        // the leftmost value to bypass IP-based rate limits.
        if let Some(xff) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').rev().map(str::trim).find(|p| !p.is_empty()))
        {
            return format!("ip:{xff}");
        }
    }
    if let Some(addr) = extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>() {
        format!("ip:{}", addr.0.ip())
    } else {
        "ip:unknown".to_string()
    }
}

fn is_cleartext_forwarded_http(config: &AppConfig, headers: &HeaderMap) -> bool {
    if !config.trust_proxy && config.cookie_secure != Some(true) {
        return false;
    }
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').rev().map(str::trim).find(|p| !p.is_empty()))
        .map(|proto| !proto.eq_ignore_ascii_case("https"))
        .unwrap_or(false)
}

fn apply_dev_gate_no_store(headers: &mut HeaderMap) {
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, no-store, max-age=0"),
    );
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    let existing_vary = headers
        .get(VARY)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let new_vary = match existing_vary {
        Some(existing) if !existing.trim().is_empty() => {
            if existing
                .split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("authorization"))
            {
                existing
            } else {
                format!("{existing}, Authorization")
            }
        }
        _ => "Authorization".to_string(),
    };
    if let Ok(hv) = HeaderValue::from_str(&new_vary) {
        headers.insert(VARY, hv);
    }
}

fn verify_basic_password(headers: &HeaderMap, expected_password: &str) -> bool {
    let Some(raw) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if raw.len() > DEV_PASS_MAX_HEADER_BYTES {
        return false;
    }
    let Some(encoded) = raw
        .strip_prefix("Basic ")
        .or_else(|| raw.strip_prefix("basic "))
    else {
        return false;
    };
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
        return false;
    };
    let Ok(credentials) = std::str::from_utf8(&decoded) else {
        return false;
    };
    let Some((_, password)) = credentials.split_once(':') else {
        return false;
    };
    // Compare fixed-length SHA-256 digests in constant time so neither content nor length leaks.
    let provided_digest = Sha256::digest(password.as_bytes());
    let expected_digest = Sha256::digest(expected_password.as_bytes());
    bool::from(provided_digest.ct_eq(&expected_digest))
}

async fn dev_password_gate_middleware(
    State(state): State<Arc<AppState>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if state.config.dev_password_gate
        && !is_dev_password_gate_exempt(req.uri().path(), &state.config)
    {
        if is_cleartext_forwarded_http(&state.config, req.headers()) {
            let mut resp = error_response(
                StatusCode::UPGRADE_REQUIRED,
                "HTTPS is required for password-gated access",
            );
            apply_dev_gate_no_store(resp.headers_mut());
            return resp;
        }
        let Some(expected) = state.config.dev_password.as_deref() else {
            let mut resp = error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "Dev password gate is enabled but KNOWGRAPH_PASS is not configured",
            );
            apply_dev_gate_no_store(resp.headers_mut());
            return resp;
        };
        if req.headers().contains_key(AUTHORIZATION) {
            let ip_key = client_ip_key(&state, req.headers(), req.extensions());
            let now = Instant::now();
            if let Err(retry_after) = state.rate_limiter.check_blocked(
                "dev_password_gate",
                &ip_key,
                DEV_PASS_MAX_FAILS,
                DEV_PASS_REFILL_PER_SEC,
                now,
            ) {
                let mut resp = error_response(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many authentication attempts",
                );
                if let Ok(hv) = HeaderValue::from_str(&retry_after.to_string()) {
                    resp.headers_mut().insert(RETRY_AFTER, hv);
                }
                apply_dev_gate_no_store(resp.headers_mut());
                return resp;
            }
            if !verify_basic_password(req.headers(), expected) {
                if let Err(retry_after) = state.rate_limiter.allow(
                    "dev_password_gate",
                    &ip_key,
                    DEV_PASS_MAX_FAILS,
                    DEV_PASS_REFILL_PER_SEC,
                    now,
                ) {
                    let mut resp = error_response(
                        StatusCode::TOO_MANY_REQUESTS,
                        "Too many authentication attempts",
                    );
                    if let Ok(hv) = HeaderValue::from_str(&retry_after.to_string()) {
                        resp.headers_mut().insert(RETRY_AFTER, hv);
                    }
                    apply_dev_gate_no_store(resp.headers_mut());
                    return resp;
                }
                let mut resp = error_response(StatusCode::UNAUTHORIZED, "Password required");
                resp.headers_mut().insert(
                    WWW_AUTHENTICATE,
                    HeaderValue::from_static("Basic realm=\"KnowGraph Dev\", charset=\"UTF-8\""),
                );
                apply_dev_gate_no_store(resp.headers_mut());
                return resp;
            }
        } else {
            let mut resp = error_response(StatusCode::UNAUTHORIZED, "Password required");
            resp.headers_mut().insert(
                WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"KnowGraph Dev\", charset=\"UTF-8\""),
            );
            apply_dev_gate_no_store(resp.headers_mut());
            return resp;
        }
        let mut resp = next.run(req).await;
        apply_dev_gate_no_store(resp.headers_mut());
        return resp;
    }
    next.run(req).await
}

async fn require_auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if state.config.require_auth && !is_auth_exempt_path(req.uri().path()) {
        let cookie = extract_cookie(req.headers(), SESSION_COOKIE);
        if state
            .session_manager
            .get_session(cookie.as_deref())
            .await
            .is_none()
        {
            return error_response(StatusCode::UNAUTHORIZED, "Authentication required");
        }
    }
    next.run(req).await
}

async fn rate_limit_middleware(
    State(state): State<Arc<AppState>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if let Some((rule, capacity, refill_per_sec)) = rate_limit_rule(req.method(), req.uri().path())
    {
        let raw_cookie = extract_cookie(req.headers(), SESSION_COOKIE);
        let key = if let Some(verified_sid) = state.session_manager.unsign(raw_cookie.as_deref()) {
            format!("sid:{verified_sid}")
        } else {
            client_ip_key(&state, req.headers(), req.extensions())
        };
        if let Err(retry_after) =
            state
                .rate_limiter
                .allow(rule, &key, capacity, refill_per_sec, Instant::now())
        {
            let mut resp = error_response(StatusCode::TOO_MANY_REQUESTS, "Too many requests");
            if let Ok(hv) = HeaderValue::from_str(&retry_after.to_string()) {
                resp.headers_mut().insert(RETRY_AFTER, hv);
            }
            return resp;
        }
    }
    next.run(req).await
}

async fn security_headers_middleware(
    State(state): State<Arc<AppState>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let is_https = cookie_secure_flag(&state.config, req.headers());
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
        .or_insert_with(|| HeaderValue::from_static(CSP_HEADER_VALUE));
    if is_https {
        headers
            .entry(HeaderName::from_static("strict-transport-security"))
            .or_insert_with(|| {
                HeaderValue::from_static("max-age=31536000; includeSubDomains")
            });
    }
    resp
}

static REQUEST_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

fn is_valid_request_id(val: &str) -> bool {
    !val.is_empty()
        && val.len() <= 128
        && val
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn generate_request_id() -> String {
    let mut buf = [0u8; 16];
    if getrandom::fill(&mut buf).is_ok() {
        hex::encode(buf)
    } else {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = REQUEST_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("{ts:016x}{seq:016x}")
    }
}

pub fn resolve_request_id(headers: &HeaderMap) -> String {
    if let Some(raw) = headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        if is_valid_request_id(raw) {
            return raw.to_string();
        }
    }
    generate_request_id()
}

pub fn tenant_key_hash(headers: &HeaderMap) -> String {
    if let Some(sid) = extract_cookie(headers, SESSION_COOKIE).filter(|s| !s.is_empty()) {
        let mut hasher = Sha256::new();
        hasher.update(b"sid:");
        hasher.update(sid.as_bytes());
        let digest = hasher.finalize();
        hex::encode(&digest[..6])
    } else {
        "anonymous".to_string()
    }
}

async fn request_id_and_log_middleware(req: Request<Body>, next: Next) -> Response {
    let request_id = resolve_request_id(req.headers());
    let method = req.method().as_str().to_string();
    // Log path only — never query strings which may contain sensitive params
    let path = req.uri().path().to_string();
    let tenant_hash = tenant_key_hash(req.headers());
    let started = Instant::now();

    let mut resp = next.run(req).await;
    let status = resp.status().as_u16();
    let latency_ms = started.elapsed().as_secs_f64() * 1000.0;

    if let Ok(hv) = HeaderValue::from_str(&request_id) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-request-id"), hv);
    }

    tracing::info!(
        request_id = %request_id,
        method = %method,
        path = %path,
        status = status,
        latency_ms = latency_ms,
        tenant_key_hash = %tenant_hash,
        "http_request"
    );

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
            .default_context()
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
        let err = state.build_error.read().clone().map(|e| {
            if state.config.hide_paths {
                "build_failed".to_string()
            } else {
                e
            }
        });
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

pub fn binary_bytes_response(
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
        HeaderValue::from_static("application/octet-stream"),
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

    if let Some(def) = state.tenant_manager.default_context() {
        return Ok(Some(def));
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

pub fn delete_cookie_header(name: &str, path: &str, secure: bool) -> HeaderValue {
    let mut s = format!("{name}=; Max-Age=0; Path={path}; HttpOnly; SameSite=Lax");
    if secure {
        s.push_str("; Secure");
    }
    HeaderValue::from_str(&s).unwrap_or_else(|_| HeaderValue::from_static(""))
}

pub fn cookie_secure_flag(config: &AppConfig, headers: &HeaderMap) -> bool {
    if let Some(sec) = config.cookie_secure {
        return sec;
    }
    if !config.trust_proxy {
        return false;
    }
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').rev().map(str::trim).find(|p| !p.is_empty()))
        .map(|proto| proto.eq_ignore_ascii_case("https"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    #[test]
    fn csp_enforces_script_src_self_without_unpkg() {
        assert!(CSP_HEADER_VALUE.contains("script-src 'self' 'wasm-unsafe-eval';"));
        assert!(CSP_HEADER_VALUE.contains("worker-src 'self';"));
        assert!(CSP_HEADER_VALUE.contains("https://api.github.com"));
        assert!(CSP_HEADER_VALUE.contains("https://raw.githubusercontent.com"));
        assert!(!CSP_HEADER_VALUE.contains("'unsafe-eval'"));
        assert!(!CSP_HEADER_VALUE.contains("unpkg.com"));
    }

    #[test]
    fn auth_exempt_paths_match_spec() {
        assert!(is_auth_exempt_path("/healthz"));
        assert!(is_auth_exempt_path("/readyz"));
        assert!(is_auth_exempt_path("/"));
        assert!(is_auth_exempt_path("/static/app.js"));
        assert!(is_auth_exempt_path("/api/v1/health"));
        assert!(is_auth_exempt_path("/api/v1/auth/gdrive/status"));
        assert!(is_auth_exempt_path("/api/v1/auth/gdrive/login"));
        assert!(!is_auth_exempt_path("/api/v1/catalog"));
        assert!(!is_auth_exempt_path("/api/v1/graphs"));
        assert!(!is_auth_exempt_path("/api/v1/reload"));
    }

    #[test]
    fn rate_limit_rules_match_spec() {
        assert_eq!(
            rate_limit_rule(&Method::POST, "/api/v1/reload"),
            Some(("reload", 6.0, 6.0 / 60.0))
        );
        assert_eq!(
            rate_limit_rule(&Method::GET, "/api/v1/search"),
            Some(("search", 120.0, 2.0))
        );
        assert_eq!(
            rate_limit_rule(&Method::GET, "/api/v1/graphs/demo/path"),
            Some(("path", 60.0, 1.0))
        );
        assert_eq!(
            rate_limit_rule(&Method::GET, "/api/v1/graphs/demo/raw"),
            Some(("raw", 60.0, 1.0))
        );
        assert_eq!(
            rate_limit_rule(&Method::GET, "/api/v1/archive/snap.jsonl"),
            Some(("archive", 60.0, 1.0))
        );
        assert_eq!(
            rate_limit_rule(&Method::GET, "/api/v1/auth/gdrive/login"),
            Some(("oauth_login", 20.0, 20.0 / 60.0))
        );
        assert_eq!(rate_limit_rule(&Method::GET, "/api/v1/catalog"), None);
    }

    #[tokio::test]
    async fn dev_password_gate_exempts_metrics_with_metrics_token() {
        let cfg = AppConfig {
            root: std::path::PathBuf::from("/nonexistent-passgate-metrics-root"),
            dev_password_gate: true,
            dev_password: Some("s3cr3t!".to_string()),
            metrics_token: Some("scrape-tok".to_string()),
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        // /metrics bypasses Basic dev gate and enforces Bearer metrics_token
        let no_tok = app
            .clone()
            .oneshot(Request::builder().uri("/metrics").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(no_tok.status(), StatusCode::UNAUTHORIZED);
        assert!(!no_tok.headers().contains_key(WWW_AUTHENTICATE));

        let with_tok = app
            .oneshot(
                Request::builder()
                    .uri("/metrics")
                    .header(AUTHORIZATION, "Bearer scrape-tok")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(with_tok.status(), StatusCode::OK);
    }

    #[test]
    fn token_bucket_limits_refills_and_bounds() {
        let limiter = TokenBucketLimiter::new(2, Duration::from_secs(600));
        let t0 = Instant::now();
        for _ in 0..6 {
            assert_eq!(limiter.allow("reload", "ip:1.2.3.4", 6.0, 6.0 / 60.0, t0), Ok(()));
        }
        let err = limiter.allow("reload", "ip:1.2.3.4", 6.0, 6.0 / 60.0, t0);
        assert!(matches!(err, Err(s) if s >= 1));

        // After 10 seconds, 1 token should have refilled (6/min = 0.1/sec)
        let t1 = t0 + Duration::from_secs(10);
        assert_eq!(limiter.allow("reload", "ip:1.2.3.4", 6.0, 6.0 / 60.0, t1), Ok(()));
        assert!(limiter.allow("reload", "ip:1.2.3.4", 6.0, 6.0 / 60.0, t1).is_err());

        // Adding distinct keys stays bounded at max_buckets = 2
        assert_eq!(limiter.allow("reload", "ip:2", 6.0, 0.1, t1), Ok(()));
        assert_eq!(limiter.allow("reload", "ip:3", 6.0, 0.1, t1), Ok(()));
        assert!(limiter.buckets.lock().len() <= 2);
    }

    #[tokio::test]
    async fn require_auth_guards_data_routes_and_exempts_health_and_oauth() {
        let cfg = AppConfig {
            require_auth: true,
            root: std::path::PathBuf::from("/nonexistent-ws62-test-root"),
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        // /api/v1/meta -> 401 with tightened CSP
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/meta")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let csp = resp
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(csp.contains("script-src 'self' 'wasm-unsafe-eval';"));
        assert!(!csp.contains("'unsafe-eval'"));
        assert!(!csp.contains("unpkg.com"));

        // Exempt routes are not blocked with 401
        for uri in ["/healthz", "/api/v1/health", "/api/v1/auth/gdrive/status"] {
            let r = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_ne!(r.status(), StatusCode::UNAUTHORIZED, "uri={uri}");
        }
    }

    #[tokio::test]
    async fn cache_control_headers_on_root_and_static() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<html>ok</html>").unwrap();
        std::fs::write(dir.path().join("app.js"), "console.log('ok');").unwrap();

        let cfg = AppConfig {
            static_dir: Some(dir.path().to_path_buf()),
            root: std::path::PathBuf::from("/nonexistent-ws7c-test-root"),
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        let root_resp = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(root_resp.status(), StatusCode::OK);
        assert_eq!(
            root_resp.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-cache")
        );

        let static_resp = app
            .oneshot(
                Request::builder()
                    .uri("/static/app.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(static_resp.status(), StatusCode::OK);
        assert_eq!(
            static_resp.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("public, max-age=3600")
        );
    }

    #[test]
    fn request_id_validation_and_tenant_hash() {
        let mut h = HeaderMap::new();
        let gen = resolve_request_id(&h);
        assert_eq!(gen.len(), 32);
        assert!(gen.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(tenant_key_hash(&h), "anonymous");

        h.insert("x-request-id", HeaderValue::from_static("req_abc-123"));
        assert_eq!(resolve_request_id(&h), "req_abc-123");

        h.insert("x-request-id", HeaderValue::from_static("bad id with spaces"));
        let replaced = resolve_request_id(&h);
        assert_ne!(replaced, "bad id with spaces");
        assert_eq!(replaced.len(), 32);

        let too_long = "a".repeat(129);
        h.insert("x-request-id", HeaderValue::from_str(&too_long).unwrap());
        let replaced2 = resolve_request_id(&h);
        assert_ne!(replaced2, too_long);
        assert_eq!(replaced2.len(), 32);

        h.insert(
            COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE}=super-secret-cookie-val")).unwrap(),
        );
        let th = tenant_key_hash(&h);
        assert_eq!(th.len(), 12);
        assert!(!th.contains("super-secret"));
        assert!(th.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[tokio::test]
    async fn request_id_header_echoed_and_generated_on_responses() {
        let cfg = AppConfig {
            root: std::path::PathBuf::from("/nonexistent-reqid-test-root"),
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        let resp_gen = app
            .clone()
            .oneshot(Request::builder().uri("/healthz").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let gen_id = resp_gen
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert_eq!(gen_id.len(), 32);

        let resp_echo = app
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .header("x-request-id", "trace-42_ok")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp_echo.headers().get("x-request-id").and_then(|v| v.to_str().ok()),
            Some("trace-42_ok")
        );
    }

    #[tokio::test]
    async fn dev_password_gate_disabled_by_default() {
        let cfg = AppConfig {
            root: std::path::PathBuf::from("/nonexistent-passgate-off-root"),
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn dev_password_gate_enforces_password_and_exempts_probes() {
        let cfg = AppConfig {
            root: std::path::PathBuf::from("/nonexistent-passgate-on-root"),
            dev_password_gate: true,
            dev_password: Some("s3cr3t!".to_string()),
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        // /healthz and /readyz remain exempt for Render probes
        let hz = app
            .clone()
            .oneshot(Request::builder().uri("/healthz").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(hz.status(), StatusCode::OK);

        // Missing auth -> 401 + WWW-Authenticate
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
        assert!(unauth.headers().contains_key(WWW_AUTHENTICATE));

        // Wrong password -> 401
        let bad_creds = base64::engine::general_purpose::STANDARD.encode("dev:wrong");
        let wrong = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .header(AUTHORIZATION, format!("Basic {bad_creds}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

        // Correct password (any username) -> 200
        let good_creds = base64::engine::general_purpose::STANDARD.encode("dev:s3cr3t!");
        let ok = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .header(AUTHORIZATION, format!("Basic {good_creds}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn dev_password_gate_fails_closed_when_password_missing() {
        let cfg = AppConfig {
            root: std::path::PathBuf::from("/nonexistent-passgate-misconfig-root"),
            dev_password_gate: true,
            dev_password: None,
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            resp.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("private, no-store, max-age=0")
        );
    }

    #[tokio::test]
    async fn dev_password_gate_blocks_html_and_static_preloading_and_disables_public_cache() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("index.html"), "<html>SECRET_APP_SHELL</html>").unwrap();
        std::fs::create_dir_all(tmp.path().join("js")).unwrap();
        std::fs::write(tmp.path().join("js/main.js"), "console.log('SECRET_JS');").unwrap();

        let cfg = AppConfig {
            root: std::path::PathBuf::from("/nonexistent-passgate-static-root"),
            static_dir: Some(tmp.path().to_path_buf()),
            dev_password_gate: true,
            dev_password: Some("s3cr3t!".to_string()),
            cookie_secure: Some(true),
            trust_proxy: true,
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        // 1. Unauthenticated GET / and GET /static/js/main.js must return 401 with zero app bytes
        for path in ["/", "/static/js/main.js"] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .header("x-forwarded-proto", "https")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "path={path}");
            assert!(resp.headers().contains_key(WWW_AUTHENTICATE));
            assert_eq!(
                resp.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
                Some("private, no-store, max-age=0")
            );
            assert!(resp
                .headers()
                .get(VARY)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .contains("Authorization"));
            assert!(resp.headers().contains_key("strict-transport-security"));
            let body = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
            let text = String::from_utf8_lossy(&body);
            assert!(!text.contains("SECRET_APP_SHELL"));
            assert!(!text.contains("SECRET_JS"));
        }

        // 2. Cleartext X-Forwarded-Proto: http must be rejected (426) with NO WWW-Authenticate
        let http_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("x-forwarded-proto", "http")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(http_resp.status(), StatusCode::UPGRADE_REQUIRED);
        assert!(!http_resp.headers().contains_key(WWW_AUTHENTICATE));

        // 3. Authenticated GET /static/js/main.js must NEVER be publicly cached
        let good_creds = base64::engine::general_purpose::STANDARD.encode("dev:s3cr3t!");
        let authed = app
            .oneshot(
                Request::builder()
                    .uri("/static/js/main.js")
                    .header("x-forwarded-proto", "https")
                    .header(AUTHORIZATION, format!("Basic {good_creds}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authed.status(), StatusCode::OK);
        assert_eq!(
            authed.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("private, no-store, max-age=0")
        );
        assert!(authed
            .headers()
            .get(VARY)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("Authorization"));
    }

    #[tokio::test]
    async fn dev_password_gate_rate_limits_brute_force_and_resists_xff_spoofing() {
        let cfg = AppConfig {
            root: std::path::PathBuf::from("/nonexistent-passgate-rl-root"),
            dev_password_gate: true,
            dev_password: Some("s3cr3t!".to_string()),
            trust_proxy: true,
            ..AppConfig::default()
        };
        let state = init_app_state(cfg, false).await;
        let app = create_router(state);

        let bad_creds = base64::engine::general_purpose::STANDARD.encode("dev:wrong");
        for i in 0..10 {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/")
                        .header("x-forwarded-proto", "https")
                        // Attacker spoofs leftmost IP; trusted proxy appends real IP 198.51.100.7
                        .header("x-forwarded-for", format!("203.0.113.{i}, 198.51.100.7"))
                        .header(AUTHORIZATION, format!("Basic {bad_creds}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }

        // 11th attempt from same real IP (even with a different spoofed leftmost IP) MUST 429
        let blocked = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("x-forwarded-proto", "https")
                    .header("x-forwarded-for", "203.0.113.250, 198.51.100.7")
                    .header(AUTHORIZATION, format!("Basic {bad_creds}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(blocked.headers().contains_key(RETRY_AFTER));

        // Verify AppConfig Debug output never leaks dev_password
        let dbg_cfg = AppConfig {
            dev_password: Some("super-secret-value".to_string()),
            ..AppConfig::default()
        };
        let dbg_str = format!("{dbg_cfg:?}");
        assert!(!dbg_str.contains("super-secret-value"));
        assert!(dbg_str.contains("[REDACTED]"));
    }
}
