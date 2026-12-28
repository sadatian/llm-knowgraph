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
    assert!(health_json["slug_count"].is_u64());
    assert!(health_json["slugs"].is_array());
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

    // 3. Scrape /metrics without KNOWGRAPH_METRICS_TOKEN set
    std::env::remove_var("KNOWGRAPH_METRICS_TOKEN");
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

    // 4. Enforce KNOWGRAPH_METRICS_TOKEN Bearer auth when set
    std::env::set_var("KNOWGRAPH_METRICS_TOKEN", "test-metrics-secret");

    let r_no_tok = app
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

    let r_bad_tok = app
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

    let r_good_tok = app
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

    std::env::remove_var("KNOWGRAPH_METRICS_TOKEN");

    // 5. Fail closed (401) when require_auth=true and KNOWGRAPH_METRICS_TOKEN is unset
    let auth_cfg = AppConfig {
        root: sample_kg_path(),
        require_auth: true,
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

    // 6. Fail closed (401) when headless=true and KNOWGRAPH_METRICS_TOKEN is unset
    let headless_cfg = AppConfig {
        root: sample_kg_path(),
        headless: true,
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

    // 7. When KNOWGRAPH_METRICS_TOKEN is set, auth_app returns 200 with valid Bearer token
    std::env::set_var("KNOWGRAPH_METRICS_TOKEN", "prod-metrics-secret");
    let r_auth_ok = auth_app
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

    std::env::remove_var("KNOWGRAPH_METRICS_TOKEN");
}
