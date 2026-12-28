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
