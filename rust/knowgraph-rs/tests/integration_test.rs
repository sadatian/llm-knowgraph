//! Integration tests for knowgraph-rs verifying REST contracts, ETag/304, precompressed serving,
//! Delta Studio, security headers, reload token auth, and GDrive OAuth status.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::path::PathBuf;
use tower::ServiceExt;

use knowgraph_rs::api::{create_router, init_app_state};
use knowgraph_rs::config::AppConfig;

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

#[tokio::test]
async fn test_full_rest_api_contracts_and_etag_304() {
    let cfg = AppConfig {
        root: sample_kg_path(),
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    let app = create_router(state);

    // 1. /healthz and /readyz + security headers
    let r = app
        .clone()
        .oneshot(Request::builder().uri("/healthz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers().get("x-frame-options").unwrap(), "DENY");
    assert_eq!(
        r.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );

    let r_ready = app
        .clone()
        .oneshot(Request::builder().uri("/readyz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(r_ready.status(), StatusCode::OK);

    // 2. /api/v1/health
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
    let h = body_json(r_health).await;
    assert_eq!(h["read_only"], true);
    assert_eq!(h["slug_count"], 2);

    // 3. /api/v1/meta + ETag / 304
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
    let etag = r_meta
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let meta = body_json(r_meta).await;
    assert_eq!(meta["kpis"]["graph_count"], 2);
    assert!(!meta["edges"].as_array().unwrap().is_empty());

    let r_meta_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/meta")
                .header("If-None-Match", &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_meta_304.status(), StatusCode::NOT_MODIFIED);

    // 4. /api/v1/overview
    let r_ov = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/overview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ov.status(), StatusCode::OK);
    assert_eq!(body_json(r_ov).await["graph_count"], 2);

    // 5. /api/v1/graphs/alpha_pipeline/skeleton (force + hierarchical + gzip)
    let r_sk = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=force")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_sk.status(), StatusCode::OK);
    let sk_etag = r_sk
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let sk = body_json(r_sk).await;
    assert_eq!(sk["layout"], "force");
    assert_eq!(sk["meta"]["node_count"], 4);

    let r_sk_h = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=hierarchical")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_sk_h.status(), StatusCode::OK);
    assert_ne!(
        r_sk_h.headers().get("etag").unwrap().to_str().unwrap(),
        sk_etag
    );
    assert_eq!(body_json(r_sk_h).await["layout"], "hierarchical");

    let r_gz = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=force")
                .header("Accept-Encoding", "gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_gz.status(), StatusCode::OK);
    assert_eq!(r_gz.headers().get("content-encoding").unwrap(), "gzip");

    // 6. Lazy record hydration + incident_edges
    let r_rec = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/records/tool:xgboost?mode=folded")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rec.status(), StatusCode::OK);
    let rec = body_json(r_rec).await;
    assert_eq!(rec["record"]["id"], "tool:xgboost");
    assert!(!rec["lineage"].as_array().unwrap().is_empty());
    assert!(!rec["incident_edges"].as_array().unwrap().is_empty());

    // 7. Full-text search
    let r_search = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/search?q=XGBoost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_search.status(), StatusCode::OK);
    assert!(body_json(r_search).await["count"].as_u64().unwrap() >= 1);

    // 8. Ego + shortest path + replay + raw + archive
    let r_ego = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/ego/tool:lightgbm?hops=1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ego.status(), StatusCode::OK);
    let ego = body_json(r_ego).await;
    assert!(ego["node_ids"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "tool:xgboost"));

    let r_path = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/path?src=tool:xgboost&dst=tool:lightgbm")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_path.status(), StatusCode::OK);
    assert_eq!(body_json(r_path).await["found"], true);

    let r_rep0 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/replay?up_to_delta=0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rep0.status(), StatusCode::OK);
    assert_eq!(body_json(r_rep0).await["meta"]["node_count"], 3);

    let r_raw = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/raw?file=graph&line_start=1&line_end=2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_raw.status(), StatusCode::OK);
    assert_eq!(body_json(r_raw).await["lines"].as_array().unwrap().len(), 2);

    let r_arch = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/archive")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_arch.status(), StatusCode::OK);
    let arch = body_json(r_arch).await;
    assert!(arch["total"].as_u64().unwrap() >= 1);
    let fname = arch["items"][0]["filename"].as_str().unwrap().to_string();

    let r_af = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/archive/{fname}?diff_with_live=true"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_af.status(), StatusCode::OK);
    assert!(!body_json(r_af).await["diff"].is_null());

    // 9. Delta Draft Studio validate
    let draft = json!({
        "target_graph": "alpha_pipeline",
        "summary": "Add test node",
        "ops": [{
            "op": "add_node",
            "target_id": "concept:test_rust",
            "reason": "Testing Rust Delta Studio",
            "data": {
                "type": "concept",
                "label": "Test Rust",
                "summary": "Dry-run test node"
            }
        }]
    });
    let r_ds = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/delta-studio/validate")
                .header("Content-Type", "application/json")
                .body(Body::from(serde_json::to_vec(&draft).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ds.status(), StatusCode::OK);
    let ds = body_json(r_ds).await;
    assert_eq!(ds["valid"], true);
    assert_eq!(ds["dry_run"]["before"]["nodes"], 4);
    assert_eq!(ds["dry_run"]["after"]["nodes"], 5);

    // 10. Reload (cache hit)
    let r_rel = app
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
    assert_eq!(r_rel.status(), StatusCode::OK);
    assert_eq!(body_json(r_rel).await["cache_hit"], true);

    // 11. Invalid slug -> 400
    let r_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/bad..slug!/skeleton")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);

    // 12. GDrive OAuth status
    let r_auth = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/gdrive/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_auth.status(), StatusCode::OK);
    let auth_st = body_json(r_auth).await;
    assert_eq!(auth_st["authenticated"], false);
    assert_eq!(auth_st["local_available"], true);
}

#[tokio::test]
async fn test_reload_token_protection_and_hide_paths() {
    let cfg = AppConfig {
        root: sample_kg_path(),
        reload_token: Some("super-secret-token".to_string()),
        hide_paths: true,
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    let app = create_router(state);

    let r_unauth = app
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
    assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

    let r_auth = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reload")
                .header("Authorization", "Bearer super-secret-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_auth.status(), StatusCode::OK);

    let r_health = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let h = body_json(r_health).await;
    assert!(h["backend"].get("root").is_none());
}
