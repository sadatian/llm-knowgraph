//! Integration tests for operational metrics (/metrics and /api/v1/health telemetry).

use axum::body::Body;
use axum::http::header::CONTENT_TYPE;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use std::path::PathBuf;
use tower::ServiceExt;

use knowgraph_rs::api::{create_router, init_app_state};
use knowgraph_rs::config::AppConfig;
use knowgraph_rs::metrics::PROMETHEUS_CONTENT_TYPE;

fn sample_kg_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/sample_kg")
        .canonicalize()
        .expect("sample_kg fixture must exist")
}

async fn body_string(resp: axum::response::Response) -> String {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).expect("valid UTF-8 body")
}

fn parse_metric_value(text: &str, name: &str) -> Option<f64> {
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        if parts.next() == Some(name) {
            return parts.next().and_then(|v| v.parse::<f64>().ok());
        }
    }
    None
}

#[tokio::test]
async fn test_metrics_endpoint_and_health_summary_and_bearer_auth() {
    let cfg = AppConfig {
        root: sample_kg_path(),
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    let app = create_router(state);

    // 1. Hit /api/v1/health and verify backward-compatible fields + metrics summary
    let r_health = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_health.status(), StatusCode::OK);
    let health_json: Value = serde_json::from_str(&body_string(r_health).await).unwrap();
    assert_eq!(health_json["status"], "ok");
    assert_eq!(health_json["read_only"], true);
    assert!(health_json["graph_count"].is_u64());
    assert!(health_json["graphs"].is_array());
    assert!(health_json["metrics"].is_object());
    assert!(health_json["metrics"]["http_requests_total"].as_u64().unwrap() >= 1);
    assert!(health_json["metrics"]["compile_count"].as_u64().unwrap() >= 1);

    // 2. Hit /api/v1/meta to advance http_requests_total
    let r_meta = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_meta.status(), StatusCode::OK);

    // 3. Scrape /metrics with metrics_token unset in non-auth, non-headless mode
    let r_metrics = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_metrics.status(), StatusCode::OK);
    assert_eq!(
        r_metrics.headers().get(CONTENT_TYPE).unwrap(),
        PROMETHEUS_CONTENT_TYPE
    );
    let body = body_string(r_metrics).await;
    for expected in [
        "active_tenants",
        "tenant_evictions_total",
        "compile_duration_ms",
        "compile_duration_ms_sum",
        "compile_count",
        "gdrive_api_requests_total",
        "gdrive_api_errors_total",
        "gdrive_api_rate_limits_total",
        "http_requests_total",
        "process_resident_memory_bytes",
    ] {
        assert!(
            parse_metric_value(&body, expected).is_some(),
            "missing metric {expected} in:\n{body}"
        );
    }
    assert!(parse_metric_value(&body, "http_requests_total").unwrap() >= 3.0);
    assert!(parse_metric_value(&body, "compile_count").unwrap() >= 1.0);
    #[cfg(target_os = "linux")]
    assert!(parse_metric_value(&body, "process_resident_memory_bytes").unwrap() > 0.0);

    // 4. Enforce metrics_token Bearer auth via AppConfig
    let token_cfg = AppConfig {
        root: sample_kg_path(),
        metrics_token: Some("test-metrics-secret".to_string()),
        ..AppConfig::default()
    };
    let token_state = init_app_state(token_cfg, true).await;
    let token_app = create_router(token_state);

    let r_no_tok = token_app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_no_tok.status(), StatusCode::UNAUTHORIZED);

    let r_bad_tok = token_app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", "Bearer wrong-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad_tok.status(), StatusCode::UNAUTHORIZED);

    let r_good_tok = token_app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", "Bearer test-metrics-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_good_tok.status(), StatusCode::OK);

    // 5. Fail closed (401) when require_auth=true and metrics_token is unset
    let auth_cfg = AppConfig {
        root: sample_kg_path(),
        require_auth: true,
        metrics_token: None,
        ..AppConfig::default()
    };
    let auth_state = init_app_state(auth_cfg, true).await;
    let auth_app = create_router(auth_state);

    let r_fail_closed = auth_app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_fail_closed.status(), StatusCode::UNAUTHORIZED);
    let fail_closed_body = body_string(r_fail_closed).await;
    assert!(
        fail_closed_body.contains("metrics bearer token must be configured"),
        "unexpected fail-closed message: {fail_closed_body}"
    );

    // 6. Fail closed (401) when headless=true and metrics_token is unset
    let headless_cfg = AppConfig {
        root: sample_kg_path(),
        headless: true,
        metrics_token: None,
        ..AppConfig::default()
    };
    let headless_state = init_app_state(headless_cfg, true).await;
    let headless_app = create_router(headless_state);

    let r_headless_closed = headless_app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_headless_closed.status(), StatusCode::UNAUTHORIZED);

    // 7. When metrics_token is configured on auth app, valid Bearer token returns 200
    let auth_tok_cfg = AppConfig {
        root: sample_kg_path(),
        require_auth: true,
        metrics_token: Some("prod-metrics-secret".to_string()),
        ..AppConfig::default()
    };
    let auth_tok_state = init_app_state(auth_tok_cfg, true).await;
    let auth_tok_app = create_router(auth_tok_state);

    let r_auth_ok = auth_tok_app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", "Bearer prod-metrics-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_auth_ok.status(), StatusCode::OK);
}

struct EnvGuard {
    key: &'static str,
    prev: Option<String>,
}

impl EnvGuard {
    fn set(key: &'static str, val: &str) -> Self {
        let prev = std::env::var(key).ok();
        std::env::set_var(key, val);
        Self { key, prev }
    }

    fn remove(key: &'static str) -> Self {
        let prev = std::env::var(key).ok();
        std::env::remove_var(key);
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var(self.key, v),
            None => std::env::remove_var(self.key),
        }
    }
}

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn test_config_from_env_parses_metrics_token() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    {
        let _guard = EnvGuard::remove("KNOWGRAPH_METRICS_TOKEN");
        assert_eq!(AppConfig::from_env().metrics_token, None);
    }
    {
        let _guard = EnvGuard::set("KNOWGRAPH_METRICS_TOKEN", "   ");
        assert_eq!(AppConfig::from_env().metrics_token, None);
    }
    {
        let _guard = EnvGuard::set("KNOWGRAPH_METRICS_TOKEN", "  env-metrics-secret  ");
        assert_eq!(
            AppConfig::from_env().metrics_token.as_deref(),
            Some("env-metrics-secret")
        );
    }
}

#[tokio::test]
async fn test_metrics_exempt_from_dev_basic_gate_when_bearer_token_set() {
    let cfg = AppConfig {
        root: sample_kg_path(),
        dev_password_gate: true,
        dev_password: Some("dev-pass".to_string()),
        metrics_token: Some("scrape-bearer".to_string()),
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    let app = create_router(state);

    // Without bearer token -> fails closed (401)
    let r_unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

    // Valid bearer token bypasses dev Basic Auth gate -> 200 OK
    let r_ok = app
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", "Bearer scrape-bearer")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) {
    std::fs::create_dir_all(dst).expect("create dst dir");
    for entry in std::fs::read_dir(src).expect("read src dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target);
        } else {
            std::fs::copy(&path, &target).expect("copy fixture file");
        }
    }
}

#[tokio::test]
async fn test_reload_clears_and_populates_build_error() {
    let tmp = tempfile::TempDir::new().expect("create tempdir");
    let root = tmp.path().join("kg");
    copy_dir_recursive(&sample_kg_path(), &root);

    let cfg = AppConfig {
        root: root.clone(),
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    let app = create_router(state.clone());

    // Seed a simulated startup failure and verify /api/v1/health exposes it
    *state.build_error.write() = Some("simulated startup failure".into());
    let r_seeded = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_seeded.status(), StatusCode::OK);
    let seeded_json: Value = serde_json::from_str(&body_string(r_seeded).await).unwrap();
    assert_eq!(seeded_json["build_error"], "simulated startup failure");

    // Successful POST /api/v1/reload clears build_error to null
    let r_reload_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reload")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_reload_ok.status(), StatusCode::OK);

    let r_cleared = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_cleared.status(), StatusCode::OK);
    let cleared_json: Value = serde_json::from_str(&body_string(r_cleared).await).unwrap();
    assert!(
        cleared_json["build_error"].is_null(),
        "expected build_error to be cleared, got: {}",
        cleared_json["build_error"]
    );

    // Deleting the root causes POST /api/v1/reload to fail and populate build_error
    std::fs::remove_dir_all(&root).expect("remove temp kg root");
    let r_reload_err = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reload?force=true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_reload_err.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let r_errored = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_errored.status(), StatusCode::OK);
    let errored_json: Value = serde_json::from_str(&body_string(r_errored).await).unwrap();
    let err_msg = errored_json["build_error"]
        .as_str()
        .expect("expected build_error string after failed reload");
    assert!(
        !err_msg.is_empty(),
        "expected non-empty build_error message after failed reload"
    );
}
