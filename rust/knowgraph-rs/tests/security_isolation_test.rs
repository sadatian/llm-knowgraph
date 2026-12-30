//! Security & multi-tenant isolation integration tests for knowgraph-rs.
//!
//! Covers:
//! - RFC 7636 PKCE S256 generation/verification & OAuth host allowlist enforcement
//! - Single-use OAuth state nonce replay rejection & login-CSRF transaction cookie binding
//! - HMAC-SHA256 session cookie tampering, wrong-secret, malformed, and expiry rejection
//! - Constant-time CSRF token verification & `Sec-Fetch-Site: cross-site` enforcement
//! - Google Drive folder ID regex validation & query literal escaping (injection defense)
//! - Zero cross-user leakage across TenantManager, ETags, 304, /reload, /raw, /archive, /search
//! - Re-authentication token rebinding & logout cache purge isolation

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;
use tower::ServiceExt;
use url::Url;

use knowgraph_rs::api::{create_router, init_app_state};
use knowgraph_rs::auth::oauth::{
    generate_pkce_pair, GDriveOAuthClient, GDriveOAuthConfig, GOOGLE_AUTH_URI, GOOGLE_TOKEN_URI,
    OAUTH_SCOPES,
};
use knowgraph_rs::auth::session::{SessionManager, SESSION_COOKIE};
use knowgraph_rs::auth::tenant::{hash_tenant_component, TenantContext};
use knowgraph_rs::config::{AppConfig, BackendType};
use knowgraph_rs::storage::gdrive::{escape_drive_query_literal, validate_drive_id};
use knowgraph_rs::storage::local_fs::LocalFSBackend;
use knowgraph_rs::storage::StorageBackend;
use knowgraph_rs::store::workspace_store::StoreHandle;

fn make_test_session_manager(secret: &str) -> SessionManager {
    let oauth = GDriveOAuthClient::new(None, reqwest::Client::new());
    SessionManager::new(Some(secret), 3600, oauth)
}

fn write_private_kg(
    dir: &Path,
    slug: &str,
    node_id: &str,
    secret_label: &str,
    archive_name: &str,
) {
    let graphs_dir = dir.join("graphs");
    let archive_dir = dir.join("archive");
    fs::create_dir_all(&graphs_dir).unwrap();
    fs::create_dir_all(&archive_dir).unwrap();

    let schema = serde_json::json!({
        "schema_version": "1.1.1",
        "node_types": { "concept": { "description": "Concept node" } },
        "edge_types": { "related_to": { "description": "Related" } }
    });
    fs::write(dir.join("schema.json"), serde_json::to_vec(&schema).unwrap()).unwrap();

    let meta_line = serde_json::json!({
        "record_type": "_meta",
        "schema_version": "1.1.1",
        "graph_id": slug,
        "title": format!("{slug} title"),
        "summary": format!("Private graph for {slug}"),
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
    });
    let node_line = serde_json::json!({
        "record_type": "node",
        "id": node_id,
        "type": "concept",
        "label": secret_label,
        "summary": format!("Confidential payload {secret_label}"),
        "aliases": [],
        "properties": { "secret_tag": secret_label },
        "source": "private-drive",
        "confidence": 0.95,
        "evidence_tier": "user_assertion",
        "valid_from": "2026-01-01",
        "valid_to": Value::Null,
        "recorded_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
        "status": "active",
    });
    let jsonl = format!(
        "{}\n{}\n",
        serde_json::to_string(&meta_line).unwrap(),
        serde_json::to_string(&node_line).unwrap()
    );
    fs::write(graphs_dir.join(format!("{slug}.jsonl")), &jsonl).unwrap();
    fs::write(archive_dir.join(archive_name), &jsonl).unwrap();
}

async fn build_tenant_context(
    dir: &Path,
    owner_sub: &str,
    folder_id: &str,
    folder_name: &str,
) -> Arc<TenantContext> {
    let storage: Arc<dyn StorageBackend> = Arc::new(LocalFSBackend::new(dir).unwrap());
    let store_handle = Arc::new(StoreHandle::new(Arc::clone(&storage), true));
    store_handle
        .build(true)
        .await
        .expect("tenant store build should succeed");
    let user_hash = hash_tenant_component("user", owner_sub);
    let folder_hash = hash_tenant_component("folder", folder_id);
    Arc::new(TenantContext {
        tenant_key: format!("u_{user_hash}__f_{folder_hash}"),
        storage,
        store_handle,
        is_private: true,
        owner_sub: Some(owner_sub.to_string()),
        folder_id: Some(folder_id.to_string()),
        folder_name: Some(folder_name.to_string()),
    })
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("valid JSON response")
}

async fn make_gdrive_only_app() -> (Arc<knowgraph_rs::api::AppState>, axum::Router) {
    let tmp = TempDir::new().unwrap();
    let cfg = AppConfig {
        root: tmp.path().join("nonexistent"),
        backend: BackendType::GDrive,
        gdrive_token: tmp.path().join("missing_token.json"),
        session_secret: Some("unit-test-hmac-secret-0123456789".to_string()),
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, false).await;
    let app = create_router(Arc::clone(&state));
    (state, app)
}

// ---------------------------------------------------------------------------
// 1. PKCE S256 & OAuth endpoint allowlist
// ---------------------------------------------------------------------------

#[test]
fn pkce_s256_pair_matches_sha256_base64url() {
    let (verifier, challenge) = generate_pkce_pair();
    assert!(verifier.len() >= 43, "RFC 7636 verifier must be >= 43 chars");
    let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    assert_eq!(challenge, expected);
    assert!(!verifier.contains('=') && !challenge.contains('='));

    let (v2, c2) = generate_pkce_pair();
    assert_ne!(verifier, v2);
    assert_ne!(challenge, c2);
}

#[test]
fn oauth_authorization_url_enforces_pkce_s256_and_readonly_scope() {
    let cfg = GDriveOAuthConfig {
        client_id: "test-cid.apps.googleusercontent.com".to_string(),
        client_secret: "test-sec".to_string(),
        redirect_uri: Some("https://app.example.com/api/v1/auth/gdrive/callback".to_string()),
        auth_uri: GOOGLE_AUTH_URI.to_string(),
        token_uri: GOOGLE_TOKEN_URI.to_string(),
    };
    let client = GDriveOAuthClient::new(Some(cfg), reqwest::Client::new());
    let (_, challenge) = generate_pkce_pair();
    let auth_url = client
        .build_authorization_url(
            "https://app.example.com/api/v1/auth/gdrive/callback",
            "nonce_state_123",
            &challenge,
        )
        .expect("should build URL");

    let parsed = Url::parse(&auth_url).unwrap();
    assert_eq!(parsed.scheme(), "https");
    assert_eq!(parsed.host_str(), Some("accounts.google.com"));
    let qp: std::collections::HashMap<_, _> = parsed.query_pairs().collect();
    assert_eq!(qp.get("code_challenge_method").map(|s| s.as_ref()), Some("S256"));
    assert_eq!(qp.get("code_challenge").map(|s| s.as_ref()), Some(challenge.as_str()));
    assert_eq!(qp.get("state").map(|s| s.as_ref()), Some("nonce_state_123"));
    assert_eq!(qp.get("scope").map(|s| s.as_ref()), Some(OAUTH_SCOPES));
    assert!(OAUTH_SCOPES.contains("drive.readonly"));
}

#[test]
fn oauth_config_blocks_tampered_non_google_endpoints() {
    let tmp = TempDir::new().unwrap();
    let cred_path = tmp.path().join("credentials.json");
    let creds = serde_json::json!({
        "web": {
            "client_id": "cid-abc",
            "client_secret": "sec-xyz",
            "auth_uri": "https://evil.example.com/o/oauth2/auth",
            "token_uri": "http://accounts.google.com/token"
        }
    });
    fs::write(&cred_path, serde_json::to_vec(&creds).unwrap()).unwrap();

    let cfg = AppConfig {
        gdrive_credentials: cred_path,
        ..AppConfig::default()
    };
    let resolved = GDriveOAuthConfig::resolve(&cfg).expect("should resolve");
    assert_eq!(resolved.auth_uri, GOOGLE_AUTH_URI);
    assert_eq!(resolved.token_uri, GOOGLE_TOKEN_URI);
}

// ---------------------------------------------------------------------------
// 2. Single-use OAuth state nonce replay & login-CSRF binding
// ---------------------------------------------------------------------------

#[tokio::test]
async fn oauth_state_single_use_replay_rejected() {
    let sm = make_test_session_manager("replay-secret");
    let (state, _challenge, tx_cookie) = sm.create_oauth_transaction().await;

    // First consumption succeeds
    let tx = sm
        .consume_oauth_transaction(&state, Some(&tx_cookie))
        .await
        .expect("first consume must succeed");
    assert_eq!(tx.state, state);

    // Replay of the exact same state & cookie MUST fail
    assert!(sm
        .consume_oauth_transaction(&state, Some(&tx_cookie))
        .await
        .is_err());
}

#[tokio::test]
async fn oauth_state_wrong_tx_cookie_rejected() {
    let sm = make_test_session_manager("csrf-tx-secret");
    let (state_alice, _, _tx_alice) = sm.create_oauth_transaction().await;
    let (_state_bob, _, tx_bob) = sm.create_oauth_transaction().await;

    // Attacker tries to pair Alice's state with Bob's browser cookie
    let err = sm
        .consume_oauth_transaction(&state_alice, Some(&tx_bob))
        .await;
    assert!(err.is_err());
}

#[tokio::test]
async fn oauth_state_missing_cookie_or_empty_state_rejected() {
    let sm = make_test_session_manager("missing-tx-secret");
    let (state, _, tx_cookie) = sm.create_oauth_transaction().await;

    assert!(sm.consume_oauth_transaction(&state, None).await.is_err());
    assert!(sm
        .consume_oauth_transaction("", Some(&tx_cookie))
        .await
        .is_err());
    assert!(sm
        .consume_oauth_transaction(&state, Some("forged.deadbeef"))
        .await
        .is_err());
}

// ---------------------------------------------------------------------------
// 3. HMAC-SHA256 session cookie tampering & expiry rejection
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_cookie_tampered_signature_rejected() {
    let sm = make_test_session_manager("hmac-secret-a");
    let (sess, cookie) = sm.create_session(
        "sub_1".to_string(),
        "a@example.com".to_string(),
        "Alice".to_string(),
        None,
        "tok_a".to_string(),
        None,
        3600,
    );
    assert!(sm.get_session(Some(&cookie)).await.is_some());

    // Flip last hex char of signature
    let mut tampered = cookie.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == '0' { '1' } else { '0' });
    assert!(sm.get_session(Some(&tampered)).await.is_none());

    // Mutate session ID part while keeping signature
    let (_, sig) = cookie.rsplit_once('.').unwrap();
    let swapped = format!("{}_tampered.{sig}", sess.session_id);
    assert!(sm.get_session(Some(&swapped)).await.is_none());
}

#[tokio::test]
async fn session_cookie_wrong_secret_rejected() {
    let sm_a = make_test_session_manager("secret-one");
    let sm_b = make_test_session_manager("secret-two");
    let (_sess, cookie) = sm_a.create_session(
        "sub_1".to_string(),
        "a@example.com".to_string(),
        "Alice".to_string(),
        None,
        "tok_a".to_string(),
        None,
        3600,
    );
    assert!(sm_a.get_session(Some(&cookie)).await.is_some());
    assert!(sm_b.get_session(Some(&cookie)).await.is_none());
}

#[tokio::test]
async fn session_cookie_forged_and_malformed_rejected() {
    let sm = make_test_session_manager("malformed-secret");
    for bad in [
        "",
        "no_dot_at_all",
        ".onlysig",
        "onlyval.",
        "forged_sid.deadbeef",
        "a.b.c",
    ] {
        assert!(
            sm.get_session(Some(bad)).await.is_none(),
            "malformed cookie '{bad}' must be rejected"
        );
    }
}

#[tokio::test]
async fn session_expiry_invalidates_cookie_and_prunes_user() {
    let sm = make_test_session_manager("expiry-secret");
    let (sess, cookie) = sm.create_session(
        "expiring_user".to_string(),
        "exp@example.com".to_string(),
        "Expiring".to_string(),
        None,
        "tok_exp".to_string(),
        None,
        3600,
    );
    assert!(sm.get_session(Some(&cookie)).await.is_some());
    assert!(sm.has_active_sessions_for_user("expiring_user"));

    {
        let mut inner = sess.inner.lock().await;
        inner.last_seen_at = 0;
    }

    assert!(sm.get_session(Some(&cookie)).await.is_none());
    assert!(!sm.has_active_sessions_for_user("expiring_user"));
}

// ---------------------------------------------------------------------------
// 4. CSRF token & Sec-Fetch-Site: cross-site enforcement
// ---------------------------------------------------------------------------

#[test]
fn csrf_verification_constant_time_and_rejects_missing_or_wrong() {
    let sm = make_test_session_manager("csrf-secret");
    let (sess, _) = sm.create_session(
        "sub_csrf".to_string(),
        "c@example.com".to_string(),
        "CSRF".to_string(),
        None,
        "tok".to_string(),
        None,
        3600,
    );
    assert!(sm.verify_csrf(&sess, Some(&sess.csrf_token)));
    assert!(!sm.verify_csrf(&sess, None));
    assert!(!sm.verify_csrf(&sess, Some("")));
    assert!(!sm.verify_csrf(&sess, Some("wrong-token")));
    assert!(!sm.verify_csrf(&sess, Some(&format!("{}x", sess.csrf_token))));
}

#[tokio::test]
async fn http_csrf_and_sec_fetch_site_cross_site_blocked_on_mutations() {
    let alice_dir = TempDir::new().unwrap();
    write_private_kg(
        alice_dir.path(),
        "alice_csrf",
        "concept:a",
        "ALICE_CSRF",
        "alice_csrf_20260101.jsonl",
    );
    let (state, app) = make_gdrive_only_app().await;
    let (alice_sess, alice_cookie) = state.session_manager.create_session(
        "sub_alice_csrf".to_string(),
        "alice@corp.test".to_string(),
        "Alice".to_string(),
        None,
        "tok_a".to_string(),
        None,
        3600,
    );
    let alice_ctx = build_tenant_context(alice_dir.path(), "sub_alice_csrf", "folder_alice_01", "Alice").await;
    state
        .tenant_manager
        .insert_context("sub_alice_csrf", "folder_alice_01", alice_ctx);
    {
        let mut inner = alice_sess.inner.lock().await;
        inner.selected_folder_id = Some("folder_alice_01".to_string());
        inner.active_mode = "gdrive".to_string();
    }
    let cookie_hdr = format!("{SESSION_COOKIE}={alice_cookie}");

    // Missing CSRF on POST /api/v1/reload -> 403
    let r_no_csrf = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reload")
                .header(header::COOKIE, &cookie_hdr)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_no_csrf.status(), StatusCode::FORBIDDEN);

    // Wrong CSRF on POST /api/v1/gdrive/select -> 403
    let r_bad_csrf = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/gdrive/select")
                .header(header::COOKIE, &cookie_hdr)
                .header("x-csrf-token", "wrong-token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"folder_id":"folder_alice_01"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad_csrf.status(), StatusCode::FORBIDDEN);

    // Valid CSRF BUT Sec-Fetch-Site: cross-site on POST /api/v1/reload -> 403
    let r_cross_site = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reload")
                .header(header::COOKIE, &cookie_hdr)
                .header("x-csrf-token", &alice_sess.csrf_token)
                .header("sec-fetch-site", "cross-site")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_cross_site.status(), StatusCode::FORBIDDEN);

    // Valid CSRF + same-origin POST /api/v1/reload -> 200
    let r_ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reload")
                .header(header::COOKIE, &cookie_hdr)
                .header("x-csrf-token", &alice_sess.csrf_token)
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
}

// ---------------------------------------------------------------------------
// 5. Drive folder ID regex validation & query injection defense
// ---------------------------------------------------------------------------

#[test]
fn drive_folder_id_validation_blocks_injection_and_traversal() {
    assert_eq!(validate_drive_id("root", true).unwrap(), "root");
    assert_eq!(
        validate_drive_id("1AbCdEfGhIjKlMnOpQrStUvWxYz_0123456789-a", false).unwrap(),
        "1AbCdEfGhIjKlMnOpQrStUvWxYz_0123456789-a"
    );

    for malicious in [
        "",
        "' or '1'='1",
        "../etc/passwd",
        "folder/sub",
        "bad id with spaces",
        "abc;drop table",
        "abc\nnewline",
        &"a".repeat(200), // too long
    ] {
        assert!(
            validate_drive_id(malicious, false).is_err(),
            "malicious folder id '{malicious}' must be rejected"
        );
    }
}

#[test]
fn drive_query_literal_escaping_neutralizes_quotes_and_backslashes() {
    assert_eq!(
        escape_drive_query_literal("team's \\drive\\ 'shared'"),
        "team\\'s \\\\drive\\\\ \\'shared\\'"
    );
}

// ---------------------------------------------------------------------------
// 6. Zero cross-user leakage across TenantManager, ETags, 304, /reload, /raw, /archive, /search
// ---------------------------------------------------------------------------

#[tokio::test]
async fn multi_user_complete_api_and_etag_isolation() {
    let alice_dir = TempDir::new().unwrap();
    let bob_dir = TempDir::new().unwrap();
    write_private_kg(
        alice_dir.path(),
        "alice_secret_graph",
        "concept:alice_secret_key",
        "ALICE_TOP_SECRET_ALPHA",
        "alice_archive_20260101.jsonl",
    );
    write_private_kg(
        bob_dir.path(),
        "bob_private_graph",
        "concept:bob_private_key",
        "BOB_TOP_SECRET_OMEGA",
        "bob_archive_20260102.jsonl",
    );

    let (state, app) = make_gdrive_only_app().await;

    let (alice_sess, alice_cookie) = state.session_manager.create_session(
        "sub_alice_111".to_string(),
        "alice@corp.test".to_string(),
        "Alice".to_string(),
        None,
        "tok_alice".to_string(),
        None,
        3600,
    );
    let (bob_sess, bob_cookie) = state.session_manager.create_session(
        "sub_bob_222".to_string(),
        "bob@corp.test".to_string(),
        "Bob".to_string(),
        None,
        "tok_bob".to_string(),
        None,
        3600,
    );

    state.tenant_manager.insert_context(
        "sub_alice_111",
        "folder_alice_01",
        build_tenant_context(alice_dir.path(), "sub_alice_111", "folder_alice_01", "Alice Drive").await,
    );
    state.tenant_manager.insert_context(
        "sub_bob_222",
        "folder_bob_02",
        build_tenant_context(bob_dir.path(), "sub_bob_222", "folder_bob_02", "Bob Drive").await,
    );

    {
        let mut a = alice_sess.inner.lock().await;
        a.selected_folder_id = Some("folder_alice_01".to_string());
        a.active_mode = "gdrive".to_string();
    }
    {
        let mut b = bob_sess.inner.lock().await;
        b.selected_folder_id = Some("folder_bob_02".to_string());
        b.active_mode = "gdrive".to_string();
    }

    let a_ck = format!("{SESSION_COOKIE}={alice_cookie}");
    let b_ck = format!("{SESSION_COOKIE}={bob_cookie}");

    // 1. Anonymous gets 401 on protected data endpoints
    for uri in [
        "/api/v1/meta",
        "/api/v1/search?q=ALICE",
        "/api/v1/graphs/alice_secret_graph/skeleton",
        "/api/v1/archive",
    ] {
        let r = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{uri} must require auth");
    }

    // 2. Alice sees ONLY Alice's data; Bob sees ONLY Bob's data
    let r_a_meta = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header(header::COOKIE, &a_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let r_b_meta = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header(header::COOKIE, &b_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_a_meta.status(), StatusCode::OK);
    assert_eq!(r_b_meta.status(), StatusCode::OK);

    // 3. Private Cache-Control, Vary: Cookie, and security headers prevent CDN/proxy leakage
    assert_eq!(
        r_a_meta.headers().get(header::CACHE_CONTROL).unwrap(),
        "private, no-store, max-age=0"
    );
    assert!(r_a_meta
        .headers()
        .get(header::VARY)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("Cookie"));
    assert_eq!(r_a_meta.headers().get("x-frame-options").unwrap(), "DENY");
    assert_eq!(r_a_meta.headers().get("x-content-type-options").unwrap(), "nosniff");

    let a_etag = r_a_meta.headers().get(header::ETAG).unwrap().to_str().unwrap().to_string();
    let b_etag = r_b_meta.headers().get(header::ETAG).unwrap().to_str().unwrap().to_string();
    assert_ne!(a_etag, b_etag);

    let a_meta = body_json(r_a_meta).await;
    let b_meta = body_json(r_b_meta).await;
    assert_eq!(a_meta["graphs"][0]["graph_id"], "alice_secret_graph");
    assert_eq!(b_meta["graphs"][0]["graph_id"], "bob_private_graph");

    // 4. ETag / 304 isolation: Bob sending Alice's ETag NEVER gets 304
    let r_b_probe = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header(header::COOKIE, &b_ck)
                .header(header::IF_NONE_MATCH, &a_etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_b_probe.status(), StatusCode::OK);
    assert_eq!(body_json(r_b_probe).await["graphs"][0]["graph_id"], "bob_private_graph");

    // Alice sending her own ETag DOES get 304
    let r_a_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header(header::COOKIE, &a_ck)
                .header(header::IF_NONE_MATCH, &a_etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_a_304.status(), StatusCode::NOT_MODIFIED);

    // 5. Cross-user slug, record, raw, archive, and search isolation
    for uri in [
        "/api/v1/graphs/alice_secret_graph/skeleton",
        "/api/v1/graphs/alice_secret_graph/records/concept:alice_secret_key",
        "/api/v1/graphs/alice_secret_graph/raw?file=graph",
        "/api/v1/archive/alice_archive_20260101.jsonl",
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::COOKIE, &b_ck)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "Bob must not access {uri}");
    }

    let r_b_search_a = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/search?q=ALICE_TOP_SECRET_ALPHA")
                .header(header::COOKIE, &b_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(r_b_search_a).await["count"], 0);

    let r_a_search_b = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/search?q=BOB_TOP_SECRET_OMEGA")
                .header(header::COOKIE, &a_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(r_a_search_b).await["count"], 0);

    let r_a_search_a = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/search?q=ALICE_TOP_SECRET_ALPHA")
                .header(header::COOKIE, &a_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(r_a_search_a).await["count"], 1);

    // Bob's archive listing contains ONLY Bob's archive
    let r_b_arch = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/archive")
                .header(header::COOKIE, &b_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let b_arch = body_json(r_b_arch).await;
    assert_eq!(b_arch["total"], 1);
    assert_eq!(b_arch["items"][0]["filename"], "bob_archive_20260102.jsonl");
}

#[tokio::test]
async fn multi_user_shared_folder_has_distinct_tenant_keys_and_etags() {
    let shared_dir = TempDir::new().unwrap();
    write_private_kg(
        shared_dir.path(),
        "shared_team_graph",
        "concept:shared_item",
        "SHARED_ITEM_LABEL",
        "shared_20260101.jsonl",
    );
    let (state, app) = make_gdrive_only_app().await;

    let (alice_sess, alice_cookie) = state.session_manager.create_session(
        "sub_alice_shared".to_string(),
        "alice@corp.test".to_string(),
        "Alice".to_string(),
        None,
        "tok_a".to_string(),
        None,
        3600,
    );
    let (bob_sess, bob_cookie) = state.session_manager.create_session(
        "sub_bob_shared".to_string(),
        "bob@corp.test".to_string(),
        "Bob".to_string(),
        None,
        "tok_b".to_string(),
        None,
        3600,
    );

    let a_ctx = build_tenant_context(shared_dir.path(), "sub_alice_shared", "shared_folder_999", "Shared").await;
    let b_ctx = build_tenant_context(shared_dir.path(), "sub_bob_shared", "shared_folder_999", "Shared").await;
    assert_ne!(a_ctx.tenant_key, b_ctx.tenant_key);

    state.tenant_manager.insert_context("sub_alice_shared", "shared_folder_999", a_ctx);
    state.tenant_manager.insert_context("sub_bob_shared", "shared_folder_999", b_ctx);

    {
        let mut a = alice_sess.inner.lock().await;
        a.selected_folder_id = Some("shared_folder_999".to_string());
        a.active_mode = "gdrive".to_string();
    }
    {
        let mut b = bob_sess.inner.lock().await;
        b.selected_folder_id = Some("shared_folder_999".to_string());
        b.active_mode = "gdrive".to_string();
    }

    let r_a = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header(header::COOKIE, format!("{SESSION_COOKIE}={alice_cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let a_etag = r_a.headers().get(header::ETAG).unwrap().to_str().unwrap().to_string();

    let r_b = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header(header::COOKIE, format!("{SESSION_COOKIE}={bob_cookie}"))
                .header(header::IF_NONE_MATCH, &a_etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_b.status(), StatusCode::OK);
    let b_etag = r_b.headers().get(header::ETAG).unwrap().to_str().unwrap().to_string();
    assert_ne!(a_etag, b_etag);
}

#[tokio::test]
async fn raw_endpoint_blocks_path_traversal_and_cross_slug_reads() {
    let dir = TempDir::new().unwrap();
    write_private_kg(
        dir.path(),
        "alpha_only",
        "concept:a",
        "ALPHA",
        "alpha_20260101.jsonl",
    );
    let cfg = AppConfig {
        root: dir.path().to_path_buf(),
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    let app = create_router(state);

    for bad_file in [
        "../../etc/passwd",
        "graphs/other_graph.jsonl",
        "deltas/other_graph__1.jsonl",
        "../schema.json",
    ] {
        let uri = format!("/api/v1/graphs/alpha_only/raw?file={bad_file}");
        let r = app
            .clone()
            .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            StatusCode::BAD_REQUEST,
            "raw?file={bad_file} must return 400"
        );
    }

    let r_ok = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_only/raw?file=graph")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
}

#[tokio::test]
async fn logout_cache_purge_and_owner_check_isolate_users() {
    let alice_dir = TempDir::new().unwrap();
    let bob_dir = TempDir::new().unwrap();
    write_private_kg(
        alice_dir.path(),
        "alice_g",
        "concept:a",
        "ALICE_KEY",
        "alice_20260101.jsonl",
    );
    write_private_kg(
        bob_dir.path(),
        "bob_g",
        "concept:b",
        "BOB_KEY",
        "bob_20260101.jsonl",
    );
    let (state, app) = make_gdrive_only_app().await;

    let (alice_sess, alice_cookie) = state.session_manager.create_session(
        "sub_alice_logout".to_string(),
        "alice@corp.test".to_string(),
        "Alice".to_string(),
        None,
        "tok_a".to_string(),
        None,
        3600,
    );
    let (bob_sess, bob_cookie) = state.session_manager.create_session(
        "sub_bob_logout".to_string(),
        "bob@corp.test".to_string(),
        "Bob".to_string(),
        None,
        "tok_b".to_string(),
        None,
        3600,
    );

    state.tenant_manager.insert_context(
        "sub_alice_logout",
        "folder_alice_01",
        build_tenant_context(alice_dir.path(), "sub_alice_logout", "folder_alice_01", "Alice").await,
    );
    state.tenant_manager.insert_context(
        "sub_bob_logout",
        "folder_bob_02",
        build_tenant_context(bob_dir.path(), "sub_bob_logout", "folder_bob_02", "Bob").await,
    );
    {
        let mut a = alice_sess.inner.lock().await;
        a.selected_folder_id = Some("folder_alice_01".to_string());
        a.active_mode = "gdrive".to_string();
    }
    {
        let mut b = bob_sess.inner.lock().await;
        b.selected_folder_id = Some("folder_bob_02".to_string());
        b.active_mode = "gdrive".to_string();
    }

    // Cross-tenant lookup returns None even if caller guesses folder_id
    assert!(state
        .tenant_manager
        .get_existing_gdrive_context("sub_bob_logout", "folder_alice_01")
        .is_none());

    // Alice logs out with clear_cache=true -> purges Alice's context, leaves Bob untouched
    let r_out = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/gdrive/logout?clear_cache=true")
                .header(header::COOKIE, format!("{SESSION_COOKIE}={alice_cookie}"))
                .header("x-csrf-token", &alice_sess.csrf_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_out.status(), StatusCode::OK);

    assert!(state
        .tenant_manager
        .get_existing_gdrive_context("sub_alice_logout", "folder_alice_01")
        .is_none());
    assert!(state
        .tenant_manager
        .get_existing_gdrive_context("sub_bob_logout", "folder_bob_02")
        .is_some());

    // Alice's old cookie now gets 401; Bob's still works with 200
    let r_a = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header(header::COOKIE, format!("{SESSION_COOKIE}={alice_cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_a.status(), StatusCode::UNAUTHORIZED);

    let r_b = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header(header::COOKIE, format!("{SESSION_COOKIE}={bob_cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_b.status(), StatusCode::OK);
}

#[tokio::test]
async fn rate_limiter_ignores_forged_cookie_and_untrusted_xff() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = AppConfig {
        root: tmp.path().to_path_buf(),
        trust_proxy: false,
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, false).await;
    let app = create_router(state);

    // Send 6 POST /api/v1/reload requests, each with a DIFFERENT forged knowgraph_sid
    // and a DIFFERENT spoofed X-Forwarded-For header. Because trust_proxy=false and cookies
    // are unsigned/forged, all 6 MUST land in the exact same IP bucket and the 7th MUST 429.
    for i in 0..6 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/reload")
                    .header(header::COOKIE, format!("{SESSION_COOKIE}=forged-{i}.deadbeef"))
                    .header("x-forwarded-for", format!("203.0.113.{}", i + 1))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    let seventh = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reload")
                .header(header::COOKIE, format!("{SESSION_COOKIE}=forged-99.cafebabe"))
                .header("x-forwarded-for", "198.51.100.99")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(seventh.status(), StatusCode::TOO_MANY_REQUESTS);
}
