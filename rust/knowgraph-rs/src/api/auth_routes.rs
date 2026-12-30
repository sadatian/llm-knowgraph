//! Google Drive OAuth2 PKCE authentication and directory picker REST routes (/api/v1/auth/gdrive/* & /api/v1/gdrive/*).

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_TYPE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

use crate::api::{
    append_private_no_store, cookie_secure_flag, delete_cookie_header, error_response,
    extract_cookie, set_cookie_header, AppState,
};
use crate::auth::session::{UserSession, OAUTH_TX_COOKIE, SESSION_COOKIE};
use crate::storage::gdrive::{inspect_drive_folder, list_drive_folders, validate_drive_id};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/auth/gdrive/status", get(get_gdrive_auth_status))
        .route("/api/v1/auth/gdrive/login", get(gdrive_oauth_login))
        .route("/api/v1/auth/gdrive/callback", get(gdrive_oauth_callback))
        .route("/api/v1/auth/gdrive/logout", post(gdrive_oauth_logout))
        .route("/api/v1/gdrive/folders", get(get_gdrive_folders))
        .route(
            "/api/v1/gdrive/folders/{folder_id}/inspect",
            get(get_gdrive_folder_inspect),
        )
        .route("/api/v1/gdrive/select", post(post_gdrive_select_folder))
        .route("/api/v1/gdrive/use-local", post(post_gdrive_use_local))
}

fn private_json(obj: Value, status: StatusCode) -> Response {
    let body = serde_json::to_vec(&obj).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    append_private_no_store(resp.headers_mut());
    resp
}

fn redirect_response(location: &str) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::FOUND;
    if let Ok(hv) = HeaderValue::from_str(location) {
        resp.headers_mut().insert(LOCATION, hv);
    }
    append_private_no_store(resp.headers_mut());
    resp
}

async fn require_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Arc<UserSession>, Response> {
    let cookie = extract_cookie(headers, SESSION_COOKIE);
    state
        .session_manager
        .get_session(cookie.as_deref())
        .await
        .ok_or_else(|| {
            error_response(
                StatusCode::UNAUTHORIZED,
                "Not authenticated with Google Drive",
            )
        })
}

fn reject_cross_site(headers: &HeaderMap) -> Result<(), Response> {
    let fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if fetch_site == "cross-site" {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "Cross-site POST request blocked",
        ));
    }
    Ok(())
}

fn require_csrf(state: &AppState, headers: &HeaderMap, sess: &UserSession) -> Result<(), Response> {
    reject_cross_site(headers)?;
    let provided = headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
    if !state.session_manager.verify_csrf(sess, provided) {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "Invalid or missing CSRF token",
        ));
    }
    Ok(())
}

async fn get_gdrive_auth_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let cookie = extract_cookie(&headers, SESSION_COOKIE);
    let sess = state.session_manager.get_session(cookie.as_deref()).await;
    let local_available = state.tenant_manager.has_default_context();

    let Some(s) = sess else {
        return private_json(
            json!({
                "oauth_configured": state.oauth_client.is_configured(),
                "authenticated": false,
                "active_mode": if local_available { "local" } else { "unauthenticated" },
                "local_available": local_available,
                "user": Value::Null,
                "selected_folder": Value::Null,
                "csrf_token": Value::Null,
            }),
            StatusCode::OK,
        );
    };

    let (active_mode, selected_folder) = {
        let inner = s.inner.lock().await;
        let sf = inner.selected_folder_id.as_ref().map(|id| {
            json!({
                "id": id,
                "name": inner.selected_folder_name.as_deref().unwrap_or(id),
            })
        });
        (inner.active_mode.clone(), sf)
    };

    private_json(
        json!({
            "oauth_configured": state.oauth_client.is_configured(),
            "authenticated": true,
            "active_mode": active_mode,
            "local_available": local_available,
            "user": {
                "email": s.email,
                "name": s.name,
                "picture": s.picture,
            },
            "selected_folder": selected_folder,
            "csrf_token": s.csrf_token,
        }),
        StatusCode::OK,
    )
}

async fn gdrive_oauth_login(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !state.oauth_client.is_configured() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Drive OAuth is not configured on this server. Set KNOWGRAPH_GDRIVE_CLIENT_ID / KNOWGRAPH_GDRIVE_CLIENT_SECRET or provide credentials.json.",
        );
    }

    let (oauth_state, code_challenge, signed_tx) =
        state.session_manager.create_oauth_transaction().await;
    let redirect_uri = state.oauth_client.resolve_redirect_uri(&state.config);
    let auth_url = match state
        .oauth_client
        .build_authorization_url(&redirect_uri, &oauth_state, &code_challenge)
    {
        Ok(u) => u,
        Err(e) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, e.0),
    };

    let mut resp = redirect_response(&auth_url);
    resp.headers_mut().append(
        SET_COOKIE,
        set_cookie_header(
            OAUTH_TX_COOKIE,
            &signed_tx,
            600,
            "/api/v1/auth/gdrive",
            cookie_secure_flag(&state.config, &headers),
        ),
    );
    resp
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn gdrive_oauth_callback(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CallbackQuery>,
    headers: HeaderMap,
) -> Response {
    let secure = cookie_secure_flag(&state.config, &headers);
    let err_redirect = |reason: &str| {
        let mut r = redirect_response(&format!("/#gdrive-error={reason}"));
        r.headers_mut().append(
            SET_COOKIE,
            delete_cookie_header(OAUTH_TX_COOKIE, "/api/v1/auth/gdrive", secure),
        );
        r
    };

    if q.error.is_some() {
        return err_redirect("access_denied");
    }
    let (Some(code), Some(oauth_state)) = (q.code, q.state) else {
        return err_redirect("missing_params");
    };

    let tx_cookie = extract_cookie(&headers, OAUTH_TX_COOKIE);
    let tx = match state
        .session_manager
        .consume_oauth_transaction(&oauth_state, tx_cookie.as_deref())
        .await
    {
        Ok(t) => t,
        Err(_) => return err_redirect("oauth_failed"),
    };

    let redirect_uri = state.oauth_client.resolve_redirect_uri(&state.config);
    let token_data = match state
        .oauth_client
        .exchange_code(&code, &tx.code_verifier, &redirect_uri)
        .await
    {
        Ok(d) => d,
        Err(_) => return err_redirect("oauth_failed"),
    };

    let access_token = match token_data.get("access_token").and_then(|v| v.as_str()) {
        Some(t) => t.to_string(),
        None => return err_redirect("oauth_failed"),
    };
    let refresh_token = token_data
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let expires_in = token_data
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);

    let profile = match state.oauth_client.fetch_user_profile(&access_token).await {
        Ok(p) => p,
        Err(_) => return err_redirect("oauth_failed"),
    };

    if let Some(old_cookie) = extract_cookie(&headers, SESSION_COOKIE) {
        state.session_manager.delete_session(Some(&old_cookie)).await;
    }

    let (_, signed_sid) = state
        .session_manager
        .create_session_async(
            profile.sub,
            profile.email,
            profile.name,
            profile.picture,
            access_token,
            refresh_token,
            expires_in,
        )
        .await;

    let mut resp = redirect_response("/#gdrive-picker");
    resp.headers_mut().append(
        SET_COOKIE,
        delete_cookie_header(OAUTH_TX_COOKIE, "/api/v1/auth/gdrive", secure),
    );
    resp.headers_mut().append(
        SET_COOKIE,
        set_cookie_header(
            SESSION_COOKIE,
            &signed_sid,
            state.session_manager.ttl_seconds,
            "/",
            secure,
        ),
    );
    resp
}

#[derive(Deserialize)]
struct LogoutQuery {
    #[serde(default = "default_true")]
    clear_cache: bool,
}

fn default_true() -> bool {
    true
}

async fn gdrive_oauth_logout(
    State(state): State<Arc<AppState>>,
    Query(q): Query<LogoutQuery>,
    headers: HeaderMap,
) -> Response {
    let raw_cookie = extract_cookie(&headers, SESSION_COOKIE);
    if let Some(sess) = state.session_manager.get_session(raw_cookie.as_deref()).await {
        if let Err(r) = require_csrf(&state, &headers, &sess) {
            return r;
        }
        if let Some(deleted) = state.session_manager.delete_session(raw_cookie.as_deref()).await {
            if q.clear_cache
                && !state
                    .session_manager
                    .has_active_sessions_for_user(&deleted.user_sub)
            {
                state.tenant_manager.purge_user_caches(&deleted.user_sub);
            }
        }
    } else if let Err(r) = reject_cross_site(&headers) {
        return r;
    }

    let secure = cookie_secure_flag(&state.config, &headers);
    let mut resp = private_json(json!({ "status": "ok", "authenticated": false }), StatusCode::OK);
    resp.headers_mut()
        .append(SET_COOKIE, delete_cookie_header(SESSION_COOKIE, "/", secure));
    resp.headers_mut().append(
        SET_COOKIE,
        delete_cookie_header(OAUTH_TX_COOKIE, "/api/v1/auth/gdrive", secure),
    );
    resp
}

#[derive(Deserialize)]
struct FoldersQuery {
    #[serde(default = "default_root")]
    parent_id: String,
    q: Option<String>,
    #[serde(default)]
    shared: bool,
    page_token: Option<String>,
}

fn default_root() -> String {
    "root".to_string()
}

async fn get_gdrive_folders(
    State(state): State<Arc<AppState>>,
    Query(q): Query<FoldersQuery>,
    headers: HeaderMap,
) -> Response {
    if let Some(ref query_str) = q.q {
        if query_str.chars().count() > 120 {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Query parameter 'q' exceeds maximum length of 120 characters",
            );
        }
    }
    if let Some(ref pt) = q.page_token {
        if pt.chars().count() > 512 {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Query parameter 'page_token' exceeds maximum length of 512 characters",
            );
        }
    }
    let sess = match require_session(&state, &headers).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let tok = match state.session_manager.get_valid_access_token(&sess).await {
        Ok(t) => t,
        Err(e) => return error_response(StatusCode::BAD_REQUEST, e.0),
    };
    match list_drive_folders(
        &state.http_client,
        &tok,
        &q.parent_id,
        q.q.as_deref(),
        q.shared,
        q.page_token.as_deref(),
        50,
    )
    .await
    {
        Ok(data) => private_json(data, StatusCode::OK),
        Err(e) => error_response(StatusCode::BAD_REQUEST, e.0),
    }
}

async fn get_gdrive_folder_inspect(
    State(state): State<Arc<AppState>>,
    Path(folder_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_session(&state, &headers).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let tok = match state.session_manager.get_valid_access_token(&sess).await {
        Ok(t) => t,
        Err(e) => return error_response(StatusCode::BAD_REQUEST, e.0),
    };
    match inspect_drive_folder(&state.http_client, &tok, &folder_id).await {
        Ok(info) => private_json(info, StatusCode::OK),
        Err(e) => error_response(StatusCode::BAD_REQUEST, e.0),
    }
}

#[derive(Deserialize)]
struct SelectFolderRequest {
    folder_id: String,
    folder_name: Option<String>,
    #[serde(default)]
    force_rebuild: bool,
}

async fn post_gdrive_select_folder(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<SelectFolderRequest>,
) -> Response {
    let sess = match require_session(&state, &headers).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if let Err(r) = require_csrf(&state, &headers, &sess) {
        return r;
    }
    if body.folder_id.trim().is_empty() {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "folder_id must not be empty",
        );
    }
    if let Some(ref name) = body.folder_name {
        if name.chars().count() > 256 {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "folder_name exceeds maximum length of 256 characters",
            );
        }
    }
    let safe_folder_id = match validate_drive_id(&body.folder_id, false) {
        Ok(id) => id,
        Err(e) => return error_response(StatusCode::BAD_REQUEST, e.0),
    };

    let tok = match state.session_manager.get_valid_access_token(&sess).await {
        Ok(t) => t,
        Err(e) => return error_response(StatusCode::FORBIDDEN, e.0),
    };
    let info = match inspect_drive_folder(&state.http_client, &tok, &safe_folder_id).await {
        Ok(i) => i,
        Err(e) => return error_response(StatusCode::FORBIDDEN, e.0),
    };
    let folder_name = info
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or(body.folder_name)
        .unwrap_or_else(|| safe_folder_id.clone());

    let (_, rep) = match state
        .tenant_manager
        .get_or_build_gdrive_context(
            Arc::clone(&sess),
            Arc::clone(&state.session_manager),
            &safe_folder_id,
            &folder_name,
            body.force_rebuild,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return error_response(StatusCode::BAD_REQUEST, e.0),
    };

    state
        .session_manager
        .set_selected_folder(
            &sess,
            Some(safe_folder_id.clone()),
            Some(folder_name.clone()),
        )
        .await;

    private_json(
        json!({
            "status": "ok",
            "active_mode": "gdrive",
            "selected_folder": { "id": safe_folder_id, "name": folder_name },
            "cache_hit": rep.cache_hit,
            "total_partitions": rep.total_partitions,
            "elapsed_ms": rep.elapsed_ms,
        }),
        StatusCode::OK,
    )
}

async fn post_gdrive_use_local(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_session(&state, &headers).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if let Err(r) = require_csrf(&state, &headers, &sess) {
        return r;
    }
    if !state.tenant_manager.has_default_context() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "No local knowledge-graphs backend is configured",
        );
    }
    state
        .session_manager
        .set_active_mode(&sess, "local")
        .await;
    private_json(json!({ "status": "ok", "active_mode": "local" }), StatusCode::OK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    #[test]
    fn test_reject_cross_site_header() {
        let mut h = HeaderMap::new();
        assert!(reject_cross_site(&h).is_ok());

        h.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(reject_cross_site(&h).is_ok());

        h.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert_eq!(reject_cross_site(&h).unwrap_err().status(), StatusCode::FORBIDDEN);

        h.insert("sec-fetch-site", HeaderValue::from_static(" Cross-Site "));
        assert_eq!(reject_cross_site(&h).unwrap_err().status(), StatusCode::FORBIDDEN);
    }

    #[test]
    fn test_delete_cookie_header_includes_secure_on_https() {
        let plain = delete_cookie_header(SESSION_COOKIE, "/", false);
        assert!(!plain.to_str().unwrap().contains("; Secure"));

        let cfg_secure = AppConfig {
            cookie_secure: Some(true),
            ..AppConfig::default()
        };
        let empty_headers = HeaderMap::new();
        let secure_from_cfg = delete_cookie_header(
            SESSION_COOKIE,
            "/",
            cookie_secure_flag(&cfg_secure, &empty_headers),
        );
        assert!(secure_from_cfg.to_str().unwrap().contains("; Secure"));

        // Untrusted proxy header must NOT set Secure when trust_proxy == false
        let cfg_untrusted = AppConfig::default();
        let mut https_headers = HeaderMap::new();
        https_headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert!(!cookie_secure_flag(&cfg_untrusted, &https_headers));

        // Trusted proxy uses rightmost X-Forwarded-Proto token
        let cfg_trusted = AppConfig {
            trust_proxy: true,
            ..AppConfig::default()
        };
        let secure_from_proto = delete_cookie_header(
            SESSION_COOKIE,
            "/",
            cookie_secure_flag(&cfg_trusted, &https_headers),
        );
        assert!(secure_from_proto.to_str().unwrap().contains("; Secure"));

        let mut spoofed_headers = HeaderMap::new();
        spoofed_headers.insert("x-forwarded-proto", HeaderValue::from_static("https, http"));
        assert!(!cookie_secure_flag(&cfg_trusted, &spoofed_headers));
    }
}
