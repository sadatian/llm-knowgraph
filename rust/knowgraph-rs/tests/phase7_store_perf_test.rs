//! Phase 7 store, layout, projection, and analytics verification tests.

use knowgraph_rs::compiler::layout::{
    compute_force_layout_pinned, compute_graph_layouts_filtered, compute_single_layout,
};
use knowgraph_rs::engine::analytics::{extract_ego, find_shortest_path, replay_graph_up_to};
use knowgraph_rs::storage::local_fs::LocalFSBackend;
use knowgraph_rs::store::compiled::{ListRecordsParams, StoreHandle};
use knowgraph_rs::store::precompressed::PrecompressedBytes;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::sync::Arc;
use tempfile::TempDir;

fn write_test_repo(tmp: &TempDir) {
    let root = tmp.path();
    fs::create_dir_all(root.join("graphs")).unwrap();
    fs::create_dir_all(root.join("deltas")).unwrap();
    fs::create_dir_all(root.join("archive")).unwrap();

    fs::write(
        root.join("schema.json"),
        r#"{"schema_version":"1.1.1","node_types":{"concept":{},"method":{}},"edge_types":{"uses":{},"supports":{}}}"#,
    )
    .unwrap();
    fs::write(
        root.join("index.json"),
        r#"{"graphs":[{"graph_id":"base_only","node_count":2,"edge_count":1,"conflict_count":0},{"graph_id":"with_delta","node_count":2,"edge_count":1,"conflict_count":0}]}"#,
    )
    .unwrap();

    fs::write(
        root.join("graphs/base_only.jsonl"),
        concat!(
            r#"{"record_type":"_meta","id":"_meta","title":"Base Only","domain":"test","summary":"Clean graph"}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:a","type":"concept","label":"Alpha","summary":"First alpha node","status":"active"}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:b","type":"concept","label":"Beta","summary":"Second beta node","status":"active"}"#,
            "\n",
            r#"{"record_type":"edge","id":"edge:ab","src":"concept:a","dst":"concept:b","rel":"supports","polarity":"asserted","status":"active"}"#,
            "\n",
        ),
    )
    .unwrap();

    fs::write(
        root.join("graphs/with_delta.jsonl"),
        concat!(
            r#"{"record_type":"_meta","id":"_meta","title":"With Delta","domain":"test","summary":"Delta graph"}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:x","type":"concept","label":"Xray","summary":"Base xray node","status":"active"}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:y","type":"concept","label":"Yankee","summary":"Base yankee node","status":"active"}"#,
            "\n",
            r#"{"record_type":"edge","id":"edge:xy","src":"concept:x","dst":"concept:y","rel":"uses","polarity":"asserted","status":"active"}"#,
            "\n",
        ),
    )
    .unwrap();

    fs::write(
        root.join("deltas/with_delta__2026-01-01__d1.jsonl"),
        concat!(
            r#"{"record_type":"_delta_meta","id":"_delta_meta","target_graph":"with_delta","author":"test","ts":"2026-01-01T00:00:00Z"}"#,
            "\n",
            r#"{"op":"add_node","record":{"record_type":"node","id":"concept:z","type":"concept","label":"Zulu","summary":"Added zulu node","status":"active"}}"#,
            "\n",
            r#"{"op":"add_edge","record":{"record_type":"edge","id":"edge:yz","src":"concept:y","dst":"concept:z","rel":"supports","polarity":"asserted","status":"active"}}"#,
            "\n",
        ),
    )
    .unwrap();
}

#[test]
fn precompressed_uses_gzip_and_raw_only() {
    let payload = br#"{"hello":"world","repeat":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}"#.to_vec();
    let art = PrecompressedBytes::from_vec(payload.clone(), true);
    assert!(art.gz.is_some());

    let (b_br, enc_br) = art.select("br");
    assert_eq!(enc_br, None);
    assert_eq!(b_br.as_ref(), payload.as_slice());

    let (b_gz, enc_gz) = art.select("br, gzip");
    assert_eq!(enc_gz, Some("gzip"));
    assert_eq!(b_gz.as_ref(), art.gz.as_ref().unwrap().as_ref());
}

#[test]
fn barnes_hut_force_layout_and_pinned_replay_are_deterministic() {
    let n = 300;
    let node_ids: Vec<String> = (0..n).map(|i| format!("concept:n{i:03}")).collect();
    let edges: Vec<(String, String)> = (0..(n - 1))
        .map(|i| (node_ids[i].clone(), node_ids[i + 1].clone()))
        .collect();

    let l1 = compute_single_layout("force", &node_ids, &edges);
    let l2 = compute_single_layout("force", &node_ids, &edges);
    assert_eq!(l1.len(), n);
    for id in &node_ids {
        let p1 = l1[id];
        let p2 = l2[id];
        assert!(p1.x.is_finite() && p1.y.is_finite());
        assert_eq!(p1.x, p2.x);
        assert_eq!(p1.y, p2.y);
    }

    let filtered = compute_graph_layouts_filtered(&node_ids, &edges, Some(&["force"]));
    assert_eq!(filtered.len(), 1);
    assert!(filtered.contains_key("force"));

    let mut pinned = HashMap::new();
    pinned.insert("concept:a".to_string(), [10.0, 20.0]);
    pinned.insert("concept:b".to_string(), [50.0, 60.0]);
    let all_ids = vec![
        "concept:a".to_string(),
        "concept:b".to_string(),
        "concept:c".to_string(),
    ];
    let p_edges = vec![("concept:b".to_string(), "concept:c".to_string())];
    let res = compute_force_layout_pinned(&all_ids, &p_edges, &pinned);
    assert_eq!(res["concept:a"].x, 10.0);
    assert_eq!(res["concept:a"].y, 20.0);
    assert_eq!(res["concept:b"].x, 50.0);
    assert_eq!(res["concept:b"].y, 60.0);
    assert!(res["concept:c"].x.is_finite() && res["concept:c"].y.is_finite());
}

#[tokio::test]
async fn store_deduplicates_zero_delta_and_supports_lazy_layouts_and_include_record() {
    let tmp = TempDir::new().unwrap();
    write_test_repo(&tmp);
    let storage = Arc::new(LocalFSBackend::new(tmp.path()).unwrap());
    let handle = StoreHandle::new(storage, true);

    let rep = handle.build(false).await.unwrap();
    assert!(!rep.cache_hit);
    assert!(rep.full_rebuild);

    let store = handle.load().unwrap();

    // 7.1.1: 0-delta slug shares exact same Arc<ModeData>
    let base_slug = store.slugs.get("base_only").unwrap();
    assert!(Arc::ptr_eq(&base_slug.canonical, &base_slug.folded));

    // 7.1.2: Delta slug shares Arc<Map> for unchanged base records
    let delta_slug = store.slugs.get("with_delta").unwrap();
    assert!(!Arc::ptr_eq(&delta_slug.canonical, &delta_slug.folded));
    assert!(Arc::ptr_eq(
        &delta_slug.canonical.records["concept:x"].record,
        &delta_slug.folded.records["concept:x"].record,
    ));

    // 7.3.3: Lazy secondary layout hydration preserves API shape
    for layout in ["force", "hierarchical", "concentric"] {
        let art = delta_slug.folded.get_skeleton(layout, true).unwrap();
        let val: Value = serde_json::from_slice(&art.raw).unwrap();
        assert_eq!(val["layout"], layout);
        assert_eq!(val["graph_id"], "with_delta");
        assert!(val["nodes"].as_array().unwrap().len() >= 2);
    }

    // 7.4.2: include_record flag
    let with_rec = store.list_records(
        "base_only",
        &ListRecordsParams {
            include_record: true,
            ..Default::default()
        },
    );
    assert!(with_rec["items"][0].get("record").is_some());

    let without_rec = store.list_records(
        "base_only",
        &ListRecordsParams {
            include_record: false,
            ..Default::default()
        },
    );
    assert!(without_rec["items"][0].get("record").is_none());

    // 7.3.5: list_records(q=...) via SearchIndex
    let searched = store.list_records(
        "base_only",
        &ListRecordsParams {
            q: Some("alpha"),
            ..Default::default()
        },
    );
    assert_eq!(searched["total"], 1);
    assert_eq!(searched["items"][0]["record_id"], "concept:a");

    // 7.3.5: incident_edges traversal in ego & shortest_path
    let ego = extract_ego(&base_slug.folded, "concept:a", 1);
    assert_eq!(ego["node_ids"], serde_json::json!(["concept:a", "concept:b"]));
    assert_eq!(ego["edge_ids"], serde_json::json!(["edge:ab"]));

    let path = find_shortest_path(&base_slug.folded, "concept:a", "concept:b");
    assert_eq!(path["found"], true);
    assert_eq!(path["length"], 1);
    assert_eq!(path["edge_ids"], serde_json::json!(["edge:ab"]));

    // 7.3.4: Replay returns force layout and pins surviving nodes
    let replay = replay_graph_up_to(&store, delta_slug, 1);
    assert_eq!(replay["layout"], "force");
    assert_eq!(replay["up_to_delta"], 1);
    assert_eq!(replay["total_deltas"], 1);
    for node in replay["nodes"].as_array().unwrap() {
        let nid = node["id"].as_str().unwrap();
        if let Some(&[px, py]) = delta_slug.folded.force_coords.get(nid) {
            assert_eq!(node["x"].as_i64().unwrap(), px.round() as i64);
            assert_eq!(node["y"].as_i64().unwrap(), py.round() as i64);
        }
    }

    // 7.3.6: Clean cache hit on second build with no changes
    let rep2 = handle.build(false).await.unwrap();
    assert!(rep2.cache_hit);
}

fn generate_slug_jsonl(slug: &str, node_count: usize, marker: Option<&str>) -> String {
    let mut out = String::with_capacity(node_count * 180);
    out.push_str(&format!(
        r#"{{"record_type":"_meta","id":"_meta","title":"Slug {slug}","domain":"perf","summary":"Synthetic benchmark graph {slug}"}}"#
    ));
    out.push('\n');
    for i in 0..node_count {
        let extra = if i == 0 {
            marker.unwrap_or("")
        } else {
            ""
        };
        let conf = 0.5 + ((i % 50) as f64) * 0.01;
        out.push_str(&format!(
            r#"{{"record_type":"node","id":"concept:n{i:05}","type":"concept","label":"Node {slug} {i}","summary":"Synthetic node {i} in {slug} alpha beta gamma {extra}","status":"active","confidence":{conf:.2}}}"#
        ));
        out.push('\n');
    }
    for i in 0..node_count.saturating_sub(1) {
        out.push_str(&format!(
            r#"{{"record_type":"edge","id":"edge:e{i:05}","src":"concept:n{i:05}","dst":"concept:n{:05}","rel":"supports","polarity":"asserted","status":"active","confidence":0.85}}"#,
            i + 1
        ));
        out.push('\n');
    }
    out
}

#[tokio::test]
async fn incremental_reload_reuses_clean_search_partitions_across_20_slugs() {
    use knowgraph_rs::store::search::SearchQuery;

    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("graphs")).unwrap();
    fs::create_dir_all(root.join("deltas")).unwrap();
    fs::write(
        root.join("schema.json"),
        r#"{"schema_version":"1.2.0","node_types":{"concept":{}},"edge_types":{"supports":{}}}"#,
    )
    .unwrap();

    let slug_count = 20usize;
    let nodes_per_slug = 200usize;
    for i in 0..slug_count {
        let slug = format!("slug_{i:02}");
        let unique_marker = format!("tok_unique_{i:02}");
        let content = generate_slug_jsonl(&slug, nodes_per_slug, Some(&unique_marker));
        fs::write(root.join(format!("graphs/{slug}.jsonl")), content).unwrap();
    }

    let storage = Arc::new(LocalFSBackend::new(root).unwrap());
    let handle = StoreHandle::new(storage, false);

    let rep_full = handle.build(false).await.unwrap();
    assert!(!rep_full.cache_hit);
    assert!(rep_full.full_rebuild);
    assert_eq!(rep_full.total_slugs, slug_count);
    let store1 = handle.load().unwrap();

    // Modify exactly 1 slug with strictly new content & marker token.
    let dirty_slug = "slug_07";
    let updated_content = generate_slug_jsonl(
        dirty_slug,
        nodes_per_slug,
        Some("hyperion_incremental_marker"),
    );
    fs::write(root.join(format!("graphs/{dirty_slug}.jsonl")), updated_content).unwrap();

    let rep_inc = handle.build(false).await.unwrap();
    let store2 = handle.load().unwrap();

    assert!(!rep_inc.cache_hit);
    assert!(!rep_inc.full_rebuild);
    assert_eq!(rep_inc.dirty_slugs, vec![dirty_slug.to_string()]);
    assert_eq!(
        rep_inc.clean_slug_reconstructions, 0,
        "incremental reload must not reconstruct GraphState for clean slugs"
    );

    // Every clean slug reuses the exact same Arc<CompiledSlug> and Arc<SlugSearchIndex> partition.
    for i in 0..slug_count {
        let slug = format!("slug_{i:02}");
        assert!(store2.search_index.is_slug_in_ram(&slug));
        if slug == dirty_slug {
            assert!(!Arc::ptr_eq(&store1.slugs[&slug], &store2.slugs[&slug]));
            assert!(!store2.search_index.slug_ptr_eq(&store1.search_index, &slug));
        } else {
            assert!(
                Arc::ptr_eq(&store1.slugs[&slug], &store2.slugs[&slug]),
                "clean slug {slug} must reuse Arc<CompiledSlug>"
            );
            assert!(
                store2.search_index.slug_ptr_eq(&store1.search_index, &slug),
                "clean slug {slug} must share Arc<SlugSearchIndex>"
            );
        }
    }

    // Updated slug token is searchable; old removed token is gone.
    let new_hits = store2.search(&SearchQuery {
        q: "hyperion_incremental_marker",
        limit: 10,
        ..Default::default()
    });
    assert_eq!(new_hits.len(), 1);
    assert_eq!(new_hits[0]["graph_id"], dirty_slug);
    assert_eq!(new_hits[0]["record_id"], "concept:n00000");

    let old_hits = store2.search(&SearchQuery {
        q: "tok_unique_07",
        limit: 10,
        ..Default::default()
    });
    assert!(old_hits.is_empty());

    // Clean slugs remain searchable both globally and per-slug.
    let clean_global = store2.search(&SearchQuery {
        q: "tok_unique_03",
        limit: 10,
        ..Default::default()
    });
    assert_eq!(clean_global.len(), 1);
    assert_eq!(clean_global[0]["graph_id"], "slug_03");

    let clean_scoped = store2.search(&SearchQuery {
        q: "tok_unique_15",
        graph: Some("slug_15"),
        limit: 10,
        ..Default::default()
    });
    assert_eq!(clean_scoped.len(), 1);
    assert_eq!(clean_scoped[0]["graph_id"], "slug_15");

    eprintln!(
        "20-slug rebuild timings: full={:.2}ms, incremental={:.2}ms (ratio={:.2}x)",
        rep_full.elapsed_ms,
        rep_inc.elapsed_ms,
        rep_full.elapsed_ms / rep_inc.elapsed_ms.max(0.001)
    );
    assert!(
        rep_inc.elapsed_ms < rep_full.elapsed_ms,
        "incremental build ({:.2}ms) should be faster than full build ({:.2}ms)",
        rep_inc.elapsed_ms,
        rep_full.elapsed_ms
    );
}

#[cfg(feature = "sqlite-cold-store")]
#[tokio::test]
async fn sqlite_cold_store_full_offload_regression_with_deltas_search_and_analytics() {
    use knowgraph_rs::store::search::SearchQuery;

    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("graphs")).unwrap();
    fs::create_dir_all(root.join("deltas")).unwrap();
    fs::write(
        root.join("schema.json"),
        r#"{"schema_version":"1.2.0","node_types":{"concept":{},"method":{}},"edge_types":{"uses":{},"supports":{}}}"#,
    )
    .unwrap();

    fs::write(
        root.join("graphs/cold_demo.jsonl"),
        concat!(
            r#"{"record_type":"_meta","id":"_meta","title":"Cold Demo","domain":"test","summary":"Offloaded graph"}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:a","type":"concept","label":"Alpha Anchor","summary":"Primary cold alpha concept","status":"active","confidence":0.92}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:b","type":"method","label":"Beta Bridge","summary":"Intermediate bridge method","status":"active","confidence":0.80}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:c","type":"concept","label":"Gamma Core","summary":"Core gamma payload","status":"active","confidence":0.75}"#,
            "\n",
            r#"{"record_type":"edge","id":"edge:ab","src":"concept:a","dst":"concept:b","rel":"uses","polarity":"asserted","status":"active","confidence":0.88}"#,
            "\n",
            r#"{"record_type":"edge","id":"edge:bc","src":"concept:b","dst":"concept:c","rel":"supports","polarity":"asserted","status":"active","confidence":0.77}"#,
            "\n",
        ),
    )
    .unwrap();

    fs::write(
        root.join("deltas/cold_demo__2026-02-01__d1.jsonl"),
        concat!(
            r#"{"record_type":"_delta_meta","id":"_delta_meta","target_graph":"cold_demo","author":"tester","ts":"2026-02-01T00:00:00Z"}"#,
            "\n",
            r#"{"record_type":"delta","op":"add_node","target_id":"concept:d","data":{"record_type":"node","id":"concept:d","type":"concept","label":"Delta Zenith","summary":"Added delta zenith payload","status":"active","confidence":0.99}}"#,
            "\n",
            r#"{"record_type":"delta","op":"add_edge","target_id":"edge:cd","data":{"record_type":"edge","id":"edge:cd","src":"concept:c","dst":"concept:d","rel":"supports","polarity":"asserted","status":"active","confidence":0.91}}"#,
            "\n",
        ),
    )
    .unwrap();

    let storage: Arc<dyn knowgraph_rs::storage::StorageBackend> =
        Arc::new(LocalFSBackend::new(root).unwrap());
    let handle_hot = StoreHandle::with_cold_store_threshold(Arc::clone(&storage), false, 50_000);
    handle_hot.build(true).await.unwrap();
    let store_hot = handle_hot.load().unwrap();

    let handle_cold = StoreHandle::with_cold_store_threshold(storage, false, 2);
    handle_cold.build(true).await.unwrap();
    let store_cold = handle_cold.load().unwrap();
    let slug = &store_cold.slugs["cold_demo"];

    assert!(slug.canonical_offloaded);
    assert!(slug.canonical_state.nodes.is_empty());
    assert!(slug.canonical_state.edges.is_empty());
    assert!(slug.folded.incident_edges.is_empty());
    assert!(slug.canonical.incident_edges.is_empty());
    assert!(slug.folded.csr_topology.is_some());
    assert!(store_cold.search_index.is_slug_cold("cold_demo"));
    assert!(!store_cold.search_index.is_slug_in_ram("cold_demo"));

    // SearchIndex queries against cold slug (base, delta, punctuation, empty+facet).
    let base_hits = store_cold.search(&SearchQuery {
        q: "anchor",
        limit: 10,
        ..Default::default()
    });
    assert_eq!(base_hits.len(), 1);
    assert_eq!(base_hits[0]["record_id"], "concept:a");
    assert!(base_hits[0]["rank"].as_f64().unwrap() < 0.0);
    assert!(base_hits[0].get("summary_snippet").is_some());

    let delta_hits = store_cold.search(&SearchQuery {
        q: "zenith",
        graph: Some("cold_demo"),
        limit: 10,
        ..Default::default()
    });
    assert_eq!(delta_hits.len(), 1);
    assert_eq!(delta_hits[0]["record_id"], "concept:d");
    assert_eq!(delta_hits[0]["delta_state"], "added");

    let punct_hits = store_cold.search(&SearchQuery {
        q: "concept:a",
        graph: Some("cold_demo"),
        limit: 10,
        ..Default::default()
    });
    assert!(punct_hits.iter().any(|h| h["record_id"] == "concept:a"));

    let facet_hits = store_cold.search(&SearchQuery {
        q: "",
        graph: Some("cold_demo"),
        node_type: Some("concept"),
        min_confidence: Some(0.9),
        limit: 10,
        ..Default::default()
    });
    let facet_ids: Vec<&str> = facet_hits
        .iter()
        .filter_map(|v| v["record_id"].as_str())
        .collect();
    assert_eq!(facet_ids, vec!["concept:d", "concept:a"]);

    // list_records(q=...) routed via cold store FTS5 for both folded and canonical modes.
    let list_folded = store_cold.list_records(
        "cold_demo",
        &ListRecordsParams {
            mode: "folded",
            q: Some("zenith"),
            include_record: true,
            ..Default::default()
        },
    );
    assert_eq!(list_folded["total"], 1);
    assert_eq!(list_folded["items"][0]["record_id"], "concept:d");

    let list_canon = store_cold.list_records(
        "cold_demo",
        &ListRecordsParams {
            mode: "canonical",
            q: Some("zenith"),
            ..Default::default()
        },
    );
    assert_eq!(list_canon["total"], 0);

    let list_canon_base = store_cold.list_records(
        "cold_demo",
        &ListRecordsParams {
            mode: "canonical",
            q: Some("alpha"),
            include_record: true,
            ..Default::default()
        },
    );
    assert_eq!(list_canon_base["total"], 1);
    assert_eq!(list_canon_base["items"][0]["record_id"], "concept:a");

    // get_record reconstructs identical sorted incident_edges from CsrTopology.
    let hot_rec = store_hot.get_record("cold_demo", "concept:b", "folded").unwrap();
    let cold_rec = store_cold.get_record("cold_demo", "concept:b", "folded").unwrap();
    assert_eq!(cold_rec, hot_rec);
    assert_eq!(cold_rec["incident_edges"].as_array().unwrap().len(), 2);

    // CSR-backed extract_ego and find_shortest_path work with cleared incident_edges.
    let ego = extract_ego(&slug.folded, "concept:a", 2);
    assert_eq!(
        ego["node_ids"],
        serde_json::json!(["concept:a", "concept:b", "concept:c"])
    );
    assert_eq!(
        ego["edge_ids"],
        serde_json::json!(["edge:ab", "edge:bc"])
    );

    let path = find_shortest_path(&slug.folded, "concept:a", "concept:d");
    assert_eq!(path["found"], true);
    assert_eq!(path["length"], 3);
    assert_eq!(
        path["node_ids"],
        serde_json::json!(["concept:a", "concept:b", "concept:c", "concept:d"])
    );
    assert_eq!(
        path["edge_ids"],
        serde_json::json!(["edge:ab", "edge:bc", "edge:cd"])
    );

    let canon_path = find_shortest_path(&slug.canonical, "concept:a", "concept:d");
    assert_eq!(canon_path["found"], false);

    // replay_graph_up_to and processed_deltas resolve offloaded canonical state transparently.
    let replay = replay_graph_up_to(&store_cold, slug, 1);
    assert_eq!(replay["up_to_delta"], 1);
    assert!(replay["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["id"] == "concept:d"));

    let processed = slug.processed_deltas(store_cold.raw_schema.as_ref());
    assert_eq!(processed.len(), 1);
}

#[cfg(target_os = "linux")]
fn read_proc_rss_kib() -> (u64, u64) {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let mut rss = 0u64;
    let mut hwm = 0u64;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            hwm = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        }
    }
    (rss, hwm)
}

#[ignore]
#[tokio::test]
async fn bench_50k_nodes_rss_comparison() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("graphs")).unwrap();
    fs::write(
        root.join("schema.json"),
        r#"{"schema_version":"1.2.0","node_types":{"concept":{}},"edge_types":{"supports":{}}}"#,
    )
    .unwrap();
    let node_count: usize = std::env::var("KNOWGRAPH_BENCH_NODES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);
    let payload = generate_slug_jsonl("bench50k", node_count, Some("bench_marker_50k"));
    fs::write(root.join("graphs/bench50k.jsonl"), payload).unwrap();

    let storage: Arc<dyn knowgraph_rs::storage::StorageBackend> =
        Arc::new(LocalFSBackend::new(root).unwrap());
    let mode = std::env::var("KNOWGRAPH_BENCH_MODE").unwrap_or_else(|_| "both".to_string());

    if mode == "cold" || mode == "both" {
        let handle = StoreHandle::with_cold_store_threshold(Arc::clone(&storage), false, 1_000);
        let rep = handle.build(true).await.unwrap();
        let store = handle.load().unwrap();
        let slug = &store.slugs["bench50k"];
        #[cfg(target_os = "linux")]
        let (rss_kib, hwm_kib) = read_proc_rss_kib();
        #[cfg(not(target_os = "linux"))]
        let (rss_kib, hwm_kib) = (0u64, 0u64);
        eprintln!(
            "BENCH {node_count} cold (threshold=1000): elapsed={:.1}ms offloaded={} VmRSS={:.1}MiB VmHWM={:.1}MiB",
            rep.elapsed_ms,
            slug.folded.is_cold_offloaded(),
            rss_kib as f64 / 1024.0,
            hwm_kib as f64 / 1024.0,
        );
        drop(store);
        drop(handle);
    }

    if mode == "hot" || mode == "both" {
        let handle = StoreHandle::with_cold_store_threshold(storage, false, 500_000);
        let rep = handle.build(true).await.unwrap();
        let store = handle.load().unwrap();
        let slug = &store.slugs["bench50k"];
        #[cfg(target_os = "linux")]
        let (rss_kib, hwm_kib) = read_proc_rss_kib();
        #[cfg(not(target_os = "linux"))]
        let (rss_kib, hwm_kib) = (0u64, 0u64);
        eprintln!(
            "BENCH {node_count} hot  (threshold=500000): elapsed={:.1}ms offloaded={} VmRSS={:.1}MiB VmHWM={:.1}MiB",
            rep.elapsed_ms,
            slug.folded.is_cold_offloaded(),
            rss_kib as f64 / 1024.0,
            hwm_kib as f64 / 1024.0,
        );
    }
}
