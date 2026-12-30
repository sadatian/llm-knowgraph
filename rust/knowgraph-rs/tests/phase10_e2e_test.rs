//! Phase 10 / 11 End-to-End Integration & Mock-HTTP Test Suite for knowgraph-rs.
//!
//! Covers:
//! 1. Top-K graph truncation (`max_nodes` + `rank=degree|pagerank`), distinct ETags,
//!    `If-None-Match` -> `304 Not Modified`, and `422 Unprocessable Entity` validation
//!    on `/api/v1/overview` and `/api/v1/graphs/{slug}/skeleton`.
//! 2. `GitHubStorageBackend` against a local mock HTTP server (`axum::Router` on `127.0.0.1:0`),
//!    verifying commit-SHA tree caching, recursive tree listing, base64 blob decoding with
//!    embedded newlines, and request counts via `AtomicUsize`.
//! 3. `UpstashRedisSessionStore` against a local mock HTTP server (`axum::Router` on `127.0.0.1:0`),
//!    verifying encrypted-at-rest `SET`/`GET`/`DEL`, tamper rejection, and cross-replica
//!    `SessionManager` handoff + deletion.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tower::ServiceExt;

use knowgraph_rs::api::{create_router, init_app_state};
use knowgraph_rs::auth::oauth::GDriveOAuthClient;
use knowgraph_rs::auth::session::{
    SessionManager, SessionRecord, SessionStore, UpstashRedisSessionStore,
};
use knowgraph_rs::config::AppConfig;
use knowgraph_rs::storage::github::GitHubStorageBackend;
use knowgraph_rs::storage::StorageBackend;

fn sample_kg_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/sample_kg")
        .canonicalize()
        .expect("sample_kg fixture must exist")
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("valid JSON response")
}

async fn spawn_mock_server(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind 127.0.0.1:0");
    let addr = listener.local_addr().expect("local_addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), handle)
}

// ===========================================================================
// Test 1: Top-K Truncation, Distinct ETags, 304 Not Modified, and 422 Validation
// ===========================================================================

#[tokio::test]
async fn test_top_k_truncation_etags_304_and_422_validation() {
    let cfg = AppConfig {
        root: sample_kg_path(),
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    let app = create_router(state);

    // --- 1a. /api/v1/overview untruncated vs max_nodes=2&rank=degree vs max_nodes=2&rank=pagerank ---
    let resp_ov_full = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/overview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ov_full.status(), StatusCode::OK);
    let etag_ov_full = resp_ov_full
        .headers()
        .get("etag")
        .expect("overview ETag present")
        .to_str()
        .unwrap()
        .to_string();
    let ov_full = body_json(resp_ov_full).await;
    let ov_full_count = ov_full["nodes"].as_array().unwrap().len();
    assert!(
        ov_full_count > 2,
        "sample_kg overview should have > 2 nodes to exercise truncation (got {ov_full_count})"
    );

    let resp_ov_deg = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/overview?max_nodes=2&rank=degree")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ov_deg.status(), StatusCode::OK);
    let etag_ov_deg = resp_ov_deg
        .headers()
        .get("etag")
        .expect("overview degree ETag present")
        .to_str()
        .unwrap()
        .to_string();
    let ov_deg = body_json(resp_ov_deg).await;
    assert_eq!(ov_deg["truncated"], true);
    assert_eq!(ov_deg["rank"], "degree");
    assert_eq!(ov_deg["shown_nodes"], 2);
    assert_eq!(ov_deg["total_nodes"], ov_full_count);
    assert!(ov_deg["nodes"].as_array().unwrap().len() <= 2);
    assert_eq!(ov_deg["nodes"].as_array().unwrap().len(), 2);

    let resp_ov_pr = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/overview?max_nodes=2&rank=pagerank")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ov_pr.status(), StatusCode::OK);
    let etag_ov_pr = resp_ov_pr
        .headers()
        .get("etag")
        .expect("overview pagerank ETag present")
        .to_str()
        .unwrap()
        .to_string();
    let ov_pr = body_json(resp_ov_pr).await;
    assert_eq!(ov_pr["truncated"], true);
    assert_eq!(ov_pr["rank"], "pagerank");
    assert_eq!(ov_pr["shown_nodes"], 2);
    assert!(ov_pr["nodes"].as_array().unwrap().len() <= 2);
    assert_eq!(ov_pr["nodes"].as_array().unwrap().len(), 2);

    // Distinct ETags across degree, pagerank, and untruncated
    assert_ne!(etag_ov_deg, etag_ov_pr);
    assert_ne!(etag_ov_deg, etag_ov_full);
    assert_ne!(etag_ov_pr, etag_ov_full);

    // If-None-Match -> 304 Not Modified
    let resp_ov_deg_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/overview?max_nodes=2&rank=degree")
                .header("If-None-Match", &etag_ov_deg)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ov_deg_304.status(), StatusCode::NOT_MODIFIED);

    let resp_ov_pr_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/overview?max_nodes=2&rank=pagerank")
                .header("If-None-Match", &etag_ov_pr)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ov_pr_304.status(), StatusCode::NOT_MODIFIED);

    // --- 1b. /api/v1/graphs/alpha_pipeline/skeleton truncation, distinct ETags, 304 ---
    let resp_sk_full = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/skeleton")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_sk_full.status(), StatusCode::OK);
    let etag_sk_full = resp_sk_full
        .headers()
        .get("etag")
        .expect("skeleton full ETag present")
        .to_str()
        .unwrap()
        .to_string();
    let sk_full = body_json(resp_sk_full).await;
    let sk_full_count = sk_full["nodes"].as_array().unwrap().len();
    assert!(sk_full_count > 2);

    let resp_sk_deg = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/skeleton?max_nodes=2&rank=degree")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_sk_deg.status(), StatusCode::OK);
    let etag_sk_deg = resp_sk_deg
        .headers()
        .get("etag")
        .expect("skeleton degree ETag present")
        .to_str()
        .unwrap()
        .to_string();
    let sk_deg = body_json(resp_sk_deg).await;
    assert_eq!(sk_deg["truncated"], true);
    assert_eq!(sk_deg["rank"], "degree");
    assert!(sk_deg["nodes"].as_array().unwrap().len() <= 2);

    let resp_sk_pr = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/skeleton?max_nodes=2&rank=pagerank")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_sk_pr.status(), StatusCode::OK);
    let etag_sk_pr = resp_sk_pr
        .headers()
        .get("etag")
        .expect("skeleton pagerank ETag present")
        .to_str()
        .unwrap()
        .to_string();
    let sk_pr = body_json(resp_sk_pr).await;
    assert_eq!(sk_pr["truncated"], true);
    assert_eq!(sk_pr["rank"], "pagerank");
    assert_eq!(sk_pr["total_nodes"], sk_full_count);
    assert!(sk_pr["nodes"].as_array().unwrap().len() <= 2);
    assert_eq!(sk_pr["nodes"].as_array().unwrap().len(), 2);

    assert_ne!(etag_sk_deg, etag_sk_pr);
    assert_ne!(etag_sk_deg, etag_sk_full);
    assert_ne!(etag_sk_pr, etag_sk_full);

    let resp_sk_pr_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/skeleton?max_nodes=2&rank=pagerank")
                .header("If-None-Match", &etag_sk_pr)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_sk_pr_304.status(), StatusCode::NOT_MODIFIED);

    // --- 1c. 422 Unprocessable Entity validation on max_nodes=0 and invalid rank ---
    for invalid_uri in [
        "/api/v1/overview?max_nodes=0",
        "/api/v1/overview?max_nodes=2&rank=bogus",
        "/api/v1/graphs/alpha_pipeline/skeleton?max_nodes=0",
        "/api/v1/graphs/alpha_pipeline/skeleton?max_nodes=2&rank=bogus",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(invalid_uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "expected 422 for {invalid_uri}"
        );
    }
}

// ===========================================================================
// Test 2: GitHubStorageBackend against a local mock HTTP server
// ===========================================================================

struct MockGitHubState {
    commit_sha: Mutex<String>,
    commits_hits: AtomicUsize,
    trees_hits: AtomicUsize,
    blobs_hits: AtomicUsize,
    expected_token: String,
    blobs: HashMap<String, String>,
}

async fn mock_gh_commit(
    State(st): State<Arc<MockGitHubState>>,
    headers: HeaderMap,
    Path((owner, repo, git_ref)): Path<(String, String, String)>,
) -> impl IntoResponse {
    assert_eq!(owner, "acme");
    assert_eq!(repo, "knowgraph");
    assert_eq!(git_ref, "main");
    assert_eq!(
        headers.get("authorization").and_then(|v| v.to_str().ok()),
        Some(format!("Bearer {}", st.expected_token).as_str())
    );
    st.commits_hits.fetch_add(1, Ordering::SeqCst);
    let sha = st.commit_sha.lock().unwrap().clone();
    Json(json!({ "sha": sha }))
}

async fn mock_gh_tree(
    State(st): State<Arc<MockGitHubState>>,
    Path((owner, repo, sha)): Path<(String, String, String)>,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    assert_eq!(owner, "acme");
    assert_eq!(repo, "knowgraph");
    assert_eq!(params.get("recursive").map(String::as_str), Some("1"));
    st.trees_hits.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "sha": sha,
        "tree": [
            { "path": "README.md", "type": "blob", "sha": "blob_readme", "size": 42 },
            { "path": "knowledge-graphs", "type": "tree", "sha": "tree_kg" },
            { "path": "knowledge-graphs/graphs", "type": "tree", "sha": "tree_graphs" },
            { "path": "knowledge-graphs/graphs/demo.jsonl", "type": "blob", "sha": "blob_demo", "size": 128 },
            { "path": "knowledge-graphs/schema.json", "type": "blob", "sha": "blob_schema", "size": 64 }
        ]
    }))
}

async fn mock_gh_blob(
    State(st): State<Arc<MockGitHubState>>,
    Path((owner, repo, blob_sha)): Path<(String, String, String)>,
) -> impl IntoResponse {
    assert_eq!(owner, "acme");
    assert_eq!(repo, "knowgraph");
    st.blobs_hits.fetch_add(1, Ordering::SeqCst);
    if let Some(encoded) = st.blobs.get(&blob_sha) {
        (
            StatusCode::OK,
            Json(json!({
                "sha": blob_sha,
                "encoding": "base64",
                "content": encoded
            })),
        )
            .into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

#[tokio::test]
async fn test_github_storage_backend_mock_http_caching_and_blob_decoding() {
    let demo_jsonl = concat!(
        r#"{"record_type":"_meta","schema_version":"1.1.1","graph_id":"demo"}"#,
        "\n",
        r#"{"record_type":"node","id":"concept:graph","type":"concept","label":"Knowledge Graph"}"#,
        "\n"
    );
    let schema_json = r#"{"schema_version":"1.1.1","node_types":{},"edge_types":{}}"#;

    // Encode with embedded newlines every 24 chars, mimicking real GitHub Git Blobs API responses
    let encode_multiline = |raw: &str| -> String {
        let b64 = STANDARD.encode(raw.as_bytes());
        b64.as_bytes()
            .chunks(24)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };

    let mut blobs = HashMap::new();
    blobs.insert("blob_demo".to_string(), encode_multiline(demo_jsonl));
    blobs.insert("blob_schema".to_string(), encode_multiline(schema_json));

    let mock_state = Arc::new(MockGitHubState {
        commit_sha: Mutex::new("commit-sha-v1".to_string()),
        commits_hits: AtomicUsize::new(0),
        trees_hits: AtomicUsize::new(0),
        blobs_hits: AtomicUsize::new(0),
        expected_token: "ghp_mock_test_token".to_string(),
        blobs,
    });

    let router = Router::new()
        .route("/repos/{owner}/{repo}/commits/{git_ref}", get(mock_gh_commit))
        .route("/repos/{owner}/{repo}/git/trees/{sha}", get(mock_gh_tree))
        .route(
            "/repos/{owner}/{repo}/git/blobs/{blob_sha}",
            get(mock_gh_blob),
        )
        .with_state(Arc::clone(&mock_state));

    let (base_url, server_handle) = spawn_mock_server(router).await;

    let backend = GitHubStorageBackend::new(
        reqwest::Client::new(),
        "acme",
        "knowgraph",
        "main",
        "knowledge-graphs",
        Some("ghp_mock_test_token".to_string()),
    )
    .with_api_base(&base_url);

    // 1. First list_files fetches commit SHA and recursive tree, filtering prefix & non-blobs
    let files1 = backend.list_files().await.expect("first list_files");
    assert_eq!(mock_state.commits_hits.load(Ordering::SeqCst), 1);
    assert_eq!(mock_state.trees_hits.load(Ordering::SeqCst), 1);
    assert_eq!(files1.len(), 2);
    assert_eq!(files1[0].relpath, "graphs/demo.jsonl");
    assert_eq!(files1[0].checksum.as_deref(), Some("blob_demo"));
    assert_eq!(files1[0].mime_type, "application/x-ndjson");
    assert_eq!(files1[1].relpath, "schema.json");
    assert_eq!(files1[1].checksum.as_deref(), Some("blob_schema"));
    assert_eq!(files1[1].mime_type, "application/json");

    // 2. Multi-file cold read_bytes MUST reuse cached tree without extra /commits/{ref} calls (exactly 1 total)
    let decoded = backend
        .read_bytes("graphs/demo.jsonl")
        .await
        .expect("read_bytes demo.jsonl");
    assert_eq!(String::from_utf8(decoded).unwrap(), demo_jsonl);
    let decoded_schema = backend
        .read_bytes("schema.json")
        .await
        .expect("read_bytes schema.json");
    assert_eq!(String::from_utf8(decoded_schema).unwrap(), schema_json);
    assert_eq!(
        mock_state.commits_hits.load(Ordering::SeqCst),
        1,
        "multi-file cold build must issue exactly 1 /commits call (no N+1)"
    );
    assert_eq!(mock_state.trees_hits.load(Ordering::SeqCst), 1);
    assert_eq!(mock_state.blobs_hits.load(Ordering::SeqCst), 2);

    // 3. Second list_files with unchanged commit SHA hits commit endpoint but reuses cached tree
    let files2 = backend.list_files().await.expect("second list_files");
    assert_eq!(files2.len(), 2);
    assert_eq!(mock_state.commits_hits.load(Ordering::SeqCst), 2);
    assert_eq!(
        mock_state.trees_hits.load(Ordering::SeqCst),
        1,
        "unchanged commit SHA must reuse cached tree without refetching"
    );

    // 4. Missing file returns StorageError without hitting blob endpoint
    let err = backend.read_bytes("graphs/missing.jsonl").await;
    assert!(err.is_err());
    assert_eq!(mock_state.blobs_hits.load(Ordering::SeqCst), 2);

    // 5. Advancing commit SHA invalidates tree cache and triggers fresh tree fetch
    *mock_state.commit_sha.lock().unwrap() = "commit-sha-v2".to_string();
    let files3 = backend.list_files().await.expect("list_files after commit advance");
    assert_eq!(files3.len(), 2);
    assert_eq!(mock_state.trees_hits.load(Ordering::SeqCst), 2);

    server_handle.abort();

    // 6. Truncated tree payload (truncated: true) MUST return an explicit StorageError
    let trunc_router = Router::new()
        .route(
            "/repos/{owner}/{repo}/commits/{git_ref}",
            get(|| async { Json(json!({ "sha": "trunc-sha" })) }),
        )
        .route(
            "/repos/{owner}/{repo}/git/trees/{sha}",
            get(|| async {
                Json(json!({
                    "sha": "trunc-sha",
                    "truncated": true,
                    "tree": []
                }))
            }),
        );
    let (trunc_base, trunc_handle) = spawn_mock_server(trunc_router).await;
    let trunc_backend = GitHubStorageBackend::new(
        reqwest::Client::new(),
        "acme",
        "huge-repo",
        "main",
        "knowledge-graphs",
        None,
    )
    .with_api_base(&trunc_base);
    let trunc_err = trunc_backend
        .list_files()
        .await
        .expect_err("truncated tree must return StorageError");
    assert!(
        trunc_err.0.contains("truncated"),
        "expected truncated error message, got: {}",
        trunc_err.0
    );
    trunc_handle.abort();
}

#[tokio::test]
async fn test_lazy_build_cloud_adc_fallback_transitions_to_ready_auth_required() {
    use knowgraph_rs::api::run_lazy_initial_build;
    use knowgraph_rs::config::BackendType;

    // Headless GDrive with folder_id + lazy_build=true and NO explicit token/credentials -> adc_only
    let cfg = AppConfig {
        backend: BackendType::GDrive,
        headless: true,
        lazy_build: true,
        gdrive_folder_id: Some("mock-folder-id-123".to_string()),
        gdrive_token: PathBuf::from("/nonexistent/token.json"),
        gdrive_token_json: None,
        gdrive_service_account: None,
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    assert!(state.adc_only);
    assert!(state.tenant_manager.has_default_context());

    // Simulate background lazy build failing because Cloud ADC metadata server is absent
    run_lazy_initial_build(Arc::clone(&state)).await;

    assert!(
        !state.tenant_manager.has_default_context(),
        "default_context must be cleared on adc_only failure"
    );
    assert!(state.build_error.read().is_none());

    let app = create_router(state);
    let r_ready = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/readyz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ready.status(), StatusCode::OK);

    let r_health = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_health.status(), StatusCode::OK);
    let health = body_json(r_health).await;
    assert_eq!(health["status"], "auth_required");
}

// ===========================================================================
// Test 3: UpstashRedisSessionStore against a local mock HTTP server
// ===========================================================================

struct MockUpstashState {
    expected_token: String,
    kv: Mutex<HashMap<String, String>>,
    set_hits: AtomicUsize,
    get_hits: AtomicUsize,
    del_hits: AtomicUsize,
}

fn check_upstash_auth(headers: &HeaderMap, expected: &str) -> Result<(), StatusCode> {
    let expected_hdr = format!("Bearer {expected}");
    if headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(expected_hdr.as_str()) {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

async fn mock_upstash_set(
    State(st): State<Arc<MockUpstashState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    body: String,
) -> impl IntoResponse {
    if let Err(code) = check_upstash_auth(&headers, &st.expected_token) {
        return code.into_response();
    }
    assert!(
        params.get("EX").and_then(|v| v.parse::<u64>().ok()).is_some(),
        "Upstash SET must include EX TTL parameter"
    );
    st.set_hits.fetch_add(1, Ordering::SeqCst);
    st.kv.lock().unwrap().insert(key, body);
    (StatusCode::OK, Json(json!({ "result": "OK" }))).into_response()
}

async fn mock_upstash_get(
    State(st): State<Arc<MockUpstashState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> impl IntoResponse {
    if let Err(code) = check_upstash_auth(&headers, &st.expected_token) {
        return code.into_response();
    }
    st.get_hits.fetch_add(1, Ordering::SeqCst);
    let val = st.kv.lock().unwrap().get(&key).cloned();
    (StatusCode::OK, Json(json!({ "result": val }))).into_response()
}

async fn mock_upstash_del(
    State(st): State<Arc<MockUpstashState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> impl IntoResponse {
    if let Err(code) = check_upstash_auth(&headers, &st.expected_token) {
        return code.into_response();
    }
    st.del_hits.fetch_add(1, Ordering::SeqCst);
    let removed = st.kv.lock().unwrap().remove(&key).is_some();
    (
        StatusCode::OK,
        Json(json!({ "result": if removed { 1 } else { 0 } })),
    )
        .into_response()
}

#[tokio::test]
async fn test_upstash_redis_session_store_encryption_tamper_and_cross_replica_handoff() {
    let mock_state = Arc::new(MockUpstashState {
        expected_token: "upstash_mock_rest_token".to_string(),
        kv: Mutex::new(HashMap::new()),
        set_hits: AtomicUsize::new(0),
        get_hits: AtomicUsize::new(0),
        del_hits: AtomicUsize::new(0),
    });

    let router = Router::new()
        .route("/set/{key}", post(mock_upstash_set))
        .route("/get/{key}", get(mock_upstash_get))
        .route("/del/{key}", post(mock_upstash_del))
        .with_state(Arc::clone(&mock_state));

    let (base_url, server_handle) = spawn_mock_server(router).await;

    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let short_oauth_client = reqwest::Client::builder()
        .timeout(Duration::from_millis(150))
        .build()
        .unwrap();

    // --- 3a. Direct encrypted-at-rest SET / GET / tamper rejection / DEL ---
    let secret = [0x5Au8; 32];
    let direct_store = UpstashRedisSessionStore::new(
        http_client.clone(),
        base_url.clone(),
        "upstash_mock_rest_token".to_string(),
        &secret,
    );

    let sample_rec = SessionRecord {
        session_id: "sid-direct-12345".to_string(),
        csrf_token: "csrf-direct-abc".to_string(),
        user_sub: "sub-alice-999".to_string(),
        email: "alice@example.org".to_string(),
        name: "Alice Example".to_string(),
        picture: None,
        created_at: 1_700_000_000,
        access_token: "ya29.super_secret_access_token".to_string(),
        refresh_token: Some("1//0g_super_secret_refresh_token".to_string()),
        expires_at: 1_700_003_600,
        selected_folder_id: Some("folder-xyz".to_string()),
        selected_folder_name: Some("Research KG".to_string()),
        active_mode: "gdrive".to_string(),
        last_seen_at: 1_700_000_100,
    };

    direct_store
        .put(&sample_rec.session_id, &sample_rec, 600)
        .await
        .expect("Upstash SET succeeds");

    // Inspect raw stored key & ciphertext in mock Redis
    let stored_key = {
        let map = mock_state.kv.lock().unwrap();
        assert_eq!(map.len(), 1);
        let (k, v) = map.iter().next().unwrap();
        assert!(k.starts_with("kg:sid:"));
        assert!(
            !k.contains(&sample_rec.session_id),
            "Redis key must hash session_id"
        );
        for sensitive in [
            "ya29.super_secret_access_token",
            "1//0g_super_secret_refresh_token",
            "alice@example.org",
            "sub-alice-999",
        ] {
            assert!(
                !v.contains(sensitive),
                "stored ciphertext must not leak plaintext '{sensitive}'"
            );
        }
        k.clone()
    };

    // Valid GET decrypts and matches original record
    let fetched = direct_store
        .get(&sample_rec.session_id)
        .await
        .expect("Upstash GET succeeds")
        .expect("session record present");
    assert_eq!(fetched.access_token, sample_rec.access_token);
    assert_eq!(fetched.refresh_token, sample_rec.refresh_token);
    assert_eq!(fetched.email, sample_rec.email);
    assert_eq!(fetched.user_sub, sample_rec.user_sub);

    // Tamper with a character in the stored sealed envelope -> GET must reject
    {
        let mut map = mock_state.kv.lock().unwrap();
        let entry = map.get_mut(&stored_key).unwrap();
        let replacement = if entry.ends_with('A') { 'B' } else { 'A' };
        entry.pop();
        entry.push(replacement);
    }
    let tampered_res = direct_store.get(&sample_rec.session_id).await;
    assert!(
        tampered_res.is_err(),
        "tampered sealed envelope must be rejected by HMAC verification"
    );

    // DEL removes entry
    direct_store
        .delete(&sample_rec.session_id)
        .await
        .expect("Upstash DEL succeeds");
    assert!(mock_state.kv.lock().unwrap().is_empty());
    assert!(direct_store
        .get(&sample_rec.session_id)
        .await
        .expect("GET after DEL succeeds")
        .is_none());

    // --- 3b. Cross-replica SessionManager handoff via mock Upstash ---
    let cluster_secret = "shared-cluster-hmac-secret-phase10";

    let replica_a = SessionManager::new(
        Some(cluster_secret),
        600,
        GDriveOAuthClient::new(None, short_oauth_client.clone()),
    )
    .with_local_cache_ttl(Duration::ZERO);
    let store_a = Arc::new(UpstashRedisSessionStore::new(
        http_client.clone(),
        base_url.clone(),
        "upstash_mock_rest_token".to_string(),
        replica_a.secret_bytes(),
    ));
    replica_a.set_external_store(store_a);

    let replica_b = SessionManager::new(
        Some(cluster_secret),
        600,
        GDriveOAuthClient::new(None, short_oauth_client),
    )
    .with_local_cache_ttl(Duration::ZERO);
    let store_b = Arc::new(UpstashRedisSessionStore::new(
        http_client,
        base_url,
        "upstash_mock_rest_token".to_string(),
        replica_b.secret_bytes(),
    ));
    replica_b.set_external_store(store_b);

    // Cross-replica OAuth PKCE: /login on Replica A -> /callback on Replica B
    let (oauth_state, _challenge, tx_cookie) = replica_a.create_oauth_transaction().await;
    let consumed_b = replica_b
        .consume_oauth_transaction(&oauth_state, Some(&tx_cookie))
        .await
        .expect("Replica B must consume PKCE transaction created on Replica A");
    assert_eq!(consumed_b.state, oauth_state);
    // Replay on Replica A must fail
    assert!(replica_a
        .consume_oauth_transaction(&oauth_state, Some(&tx_cookie))
        .await
        .is_err());

    let (sess_a, signed_cookie) = replica_a.create_session(
        "sub-replica-user".to_string(),
        "replica@example.com".to_string(),
        "Replica Tester".to_string(),
        Some("https://example.com/avatar.png".to_string()),
        "ya29.replica_access_secret".to_string(),
        Some("1//0g_replica_refresh_secret".to_string()),
        3600,
    );
    // Explicitly await write-through persistence via set_selected_folder (sets active_mode="gdrive")
    replica_a
        .set_selected_folder(
            &sess_a,
            Some("drive-folder-77".to_string()),
            Some("Shared Team KG".to_string()),
        )
        .await;

    // Verify encrypted-at-rest in mock Upstash
    {
        let map = mock_state.kv.lock().unwrap();
        assert_eq!(map.len(), 1);
        let raw_val = map.values().next().unwrap();
        assert!(!raw_val.contains("ya29.replica_access_secret"));
        assert!(!raw_val.contains("1//0g_replica_refresh_secret"));
        assert!(!raw_val.contains("replica@example.com"));
        assert!(!raw_val.contains("sub-replica-user"));
    }

    // Replica B (fresh local RAM) resolves session from mock Upstash
    let restored_b = replica_b
        .get_session(Some(&signed_cookie))
        .await
        .expect("Replica B must resolve session from Upstash");
    assert_eq!(restored_b.session_id, sess_a.session_id);
    assert_eq!(restored_b.user_sub, "sub-replica-user");
    assert_eq!(restored_b.email, "replica@example.com");
    assert_eq!(restored_b.csrf_token, sess_a.csrf_token);
    {
        let inner = restored_b.inner.lock().await;
        assert_eq!(inner.access_token, "ya29.replica_access_secret");
        assert_eq!(
            inner.refresh_token.as_deref(),
            Some("1//0g_replica_refresh_secret")
        );
        assert_eq!(inner.selected_folder_id.as_deref(), Some("drive-folder-77"));
        assert_eq!(inner.selected_folder_name.as_deref(), Some("Shared Team KG"));
        assert_eq!(inner.active_mode, "gdrive");
    }

    // Mutate selected folder on Replica B -> Replica A immediately sees updated folder via revalidation
    replica_b
        .set_selected_folder(
            &restored_b,
            Some("drive-folder-88".to_string()),
            Some("Updated KG".to_string()),
        )
        .await;
    let refreshed_a = replica_a
        .get_session(Some(&signed_cookie))
        .await
        .expect("Replica A should see updated session");
    {
        let inner = refreshed_a.inner.lock().await;
        assert_eq!(inner.selected_folder_id.as_deref(), Some("drive-folder-88"));
        assert_eq!(inner.selected_folder_name.as_deref(), Some("Updated KG"));
    }

    // Deleting on Replica B removes it from Upstash and invalidates Replica A promptly
    let deleted = replica_b.delete_session(Some(&signed_cookie)).await;
    assert!(deleted.is_some());
    assert!(
        mock_state.kv.lock().unwrap().is_empty(),
        "deleting session on Replica B must delete key from Upstash"
    );
    assert!(replica_b.get_session(Some(&signed_cookie)).await.is_none());
    assert!(replica_a.get_session(Some(&signed_cookie)).await.is_none());
    assert!(mock_state.set_hits.load(Ordering::SeqCst) >= 3);
    assert!(mock_state.get_hits.load(Ordering::SeqCst) >= 4);
    assert!(mock_state.del_hits.load(Ordering::SeqCst) >= 3);

    server_handle.abort();
}
