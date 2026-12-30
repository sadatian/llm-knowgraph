//! Integration tests for knowgraph-rs v5 verifying REST + KGB1 binary contracts,
//! ETag/304, precompressed serving, legacy aliases, security headers, reload token auth, and GDrive OAuth status.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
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

async fn body_bytes(resp: axum::response::Response) -> bytes::Bytes {
    resp.into_body().collect().await.unwrap().to_bytes()
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = body_bytes(resp).await;
    serde_json::from_slice(&bytes).expect("valid JSON response")
}

#[tokio::test]
async fn test_full_v5_rest_and_binary_contracts_and_etag_304() {
    let cfg = AppConfig {
        root: sample_kg_path(),
        ..AppConfig::default()
    };
    let state = init_app_state(cfg, true).await;
    let app = create_router(state);

    // 1. /healthz and /readyz + security headers + v5 CSP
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
    assert_eq!(h["graph_count"], 2);

    // 3. /api/v1/catalog (+ legacy /api/v1/meta alias) + ETag / 304
    let r_cat = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/catalog")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_cat.status(), StatusCode::OK);
    let etag = r_cat
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let cat = body_json(r_cat).await;
    assert_eq!(cat["kpis"]["graph_count"], 2);
    assert_eq!(cat["graphs"].as_array().unwrap().len(), 2);

    let r_cat_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/catalog")
                .header("If-None-Match", &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_cat_304.status(), StatusCode::NOT_MODIFIED);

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

    // 4. /api/v1/overview JSON and binary KGB1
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
    assert_eq!(body_json(r_ov).await["clusters"].as_array().unwrap().len(), 2);

    let r_ov_bin = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/overview?format=bin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ov_bin.status(), StatusCode::OK);
    let ov_bytes = body_bytes(r_ov_bin).await;
    assert_eq!(&ov_bytes[..4], b"KGB1", "expected KGB1 magic header");

    // 5. /api/v1/graphs/alpha_pipeline/topology (JSON, binary KGB1, hierarchical, gzip) + /skeleton alias
    let r_topo = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/topology?layout=force")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_topo.status(), StatusCode::OK);
    let sk_etag = r_topo
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let sk = body_json(r_topo).await;
    assert_eq!(sk["layout"], "force");
    assert_eq!(sk["meta"]["node_count"], 4);

    let r_topo_bin = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/topology?format=bin&layout=force")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_topo_bin.status(), StatusCode::OK);
    let topo_bytes = body_bytes(r_topo_bin).await;
    assert_eq!(&topo_bytes[..4], b"KGB1");

    let r_sk_h = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/skeleton?layout=hierarchical")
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
                .uri("/api/v1/graphs/alpha_pipeline/topology?layout=force")
                .header("Accept-Encoding", "gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_gz.status(), StatusCode::OK);
    assert_eq!(r_gz.headers().get("content-encoding").unwrap(), "gzip");

    // 6. Insights + Diagnostics (+ /audit alias)
    let r_ins = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/insights")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ins.status(), StatusCode::OK);
    let ins = body_json(r_ins).await;
    assert_eq!(ins["summary"]["node_count"], 4);
    assert!(ins["centrality"]["pagerank"].is_array());
    assert!(ins["communities"].is_array());

    let r_diag = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/diagnostics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_diag.status(), StatusCode::OK);
    let diag = body_json(r_diag).await;
    assert_eq!(diag["overall_status"], "fail");

    let r_audit_alias = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/audit?graph_id=alpha_pipeline")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_audit_alias.status(), StatusCode::OK);
    assert_eq!(body_json(r_audit_alias).await["fail_count"], 0);

    // 7. Lazy record hydration + batch + missing graph returns 404
    let r_rec = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/records/tool:xgboost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rec.status(), StatusCode::OK);
    let rec = body_json(r_rec).await;
    assert_eq!(rec["record"]["id"], "tool:xgboost");
    assert!(!rec["incident_edges"].as_array().unwrap().is_empty());
    assert!(rec["analytics"]["pagerank"].is_number());

    let r_batch = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/alpha_pipeline/records/batch?ids=tool:xgboost,tool:lightgbm,missing:x")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_batch.status(), StatusCode::OK);
    let batch = body_json(r_batch).await;
    assert_eq!(batch["count"], 2);
    assert_eq!(batch["missing"][0], "missing:x");

    let r_missing_g = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/nonexistent_graph/records")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_missing_g.status(), StatusCode::NOT_FOUND);

    // 8. BM25F Full-text search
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

    // 9. Ego + shortest path + raw + archive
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

    // 10. Removed v4 delta endpoints return 404/405
    let r_ds = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/delta-studio/validate")
                .header("Content-Type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ds.status(), StatusCode::NOT_FOUND);

    // 11. Reload (cache hit)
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

    // 12. Invalid slug -> 400
    let r_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/graphs/bad..slug!/topology")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);

    // 13. GDrive OAuth status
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
