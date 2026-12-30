//! v5 store, incremental fingerprint rebuild, Barnes-Hut layout determinism, LZ4 slab, and KGB1 codec tests.

use knowgraph_core::arena::PropertySlab;
use knowgraph_core::binary::KGB1_MAGIC;
use knowgraph_core::ingest::ingest_partition;
use knowgraph_core::layout::compute_layout;
use knowgraph_core::science::compute_graph_analytics;
use knowgraph_core::search::SearchQuery;
use knowgraph_rs::storage::local_fs::LocalFSBackend;
use knowgraph_rs::store::precompressed::PrecompressedBytes;
use knowgraph_rs::store::workspace_store::{ListRecordsParams, StoreHandle};
use serde_json::{Map, Value};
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
        r#"{"schema_version":"2.0.0","node_types":{"concept":{},"method":{}},"edge_types":{"uses":{},"supports":{}}}"#,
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
            r#"{"record_type":"_meta","id":"_meta","title":"With Delta","domain":"test","summary":"Legacy delta graph"}"#,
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
        root.join("deltas/with_delta__20260101T000000Z__tester.jsonl"),
        concat!(
            r#"{"record_type":"_delta_meta","id":"_delta_meta","target_graph":"with_delta","actor":"tester","ts":"2026-01-01T00:00:00Z"}"#,
            "\n",
            r#"{"record_type":"delta","op":"add_node","target_id":"concept:z","data":{"record_type":"node","id":"concept:z","type":"concept","label":"Zulu","summary":"Added zulu node","status":"active"}}"#,
            "\n",
            r#"{"record_type":"delta","op":"add_edge","target_id":"edge:yz","data":{"record_type":"edge","id":"edge:yz","src":"concept:y","dst":"concept:z","rel":"supports","polarity":"asserted","status":"active"}}"#,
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
fn barnes_hut_force_layout_is_deterministic() {
    let n = 300;
    let mut jsonl = String::from("{\"record_type\":\"_meta\",\"graph_id\":\"det\",\"title\":\"Det\"}\n");
    for i in 0..n {
        jsonl.push_str(&format!(
            "{{\"record_type\":\"node\",\"id\":\"concept:n{i:03}\",\"type\":\"concept\",\"label\":\"N{i}\",\"summary\":\"s\",\"status\":\"active\"}}\n"
        ));
    }
    for i in 0..(n - 1) {
        jsonl.push_str(&format!(
            "{{\"record_type\":\"edge\",\"id\":\"edge:e{i:03}\",\"src\":\"concept:n{i:03}\",\"dst\":\"concept:n{:03}\",\"rel\":\"supports\",\"polarity\":\"asserted\",\"status\":\"active\"}}\n",
            i + 1
        ));
    }
    let part = ingest_partition("det", "graphs/det.jsonl", jsonl.as_bytes(), &[], None);
    let analytics = compute_graph_analytics(&part);
    let l1 = compute_layout(&part, &analytics, "force");
    let l2 = compute_layout(&part, &analytics, "force");
    assert_eq!(l1.len(), n);
    for i in 0..n {
        assert!(l1[i][0].is_finite() && l1[i][1].is_finite());
        assert_eq!(l1[i], l2[i]);
    }
}

#[test]
fn lz4_property_slab_roundtrips_and_compresses() {
    let mut slab = PropertySlab::new();
    let mut refs = Vec::new();
    for i in 0..1000 {
        let mut m = Map::new();
        m.insert("id".into(), Value::String(format!("concept:n{i}")));
        m.insert(
            "summary".into(),
            Value::String(
                "Repeated scientific methodology summary for LZ4 block compression verification. "
                    .repeat(4),
            ),
        );
        refs.push(slab.push_json_map(&m));
    }
    slab.finalize();
    for (i, r) in refs.iter().enumerate() {
        let got = slab.get_json_map(*r);
        assert_eq!(got["id"], format!("concept:n{i}"));
    }
    assert!(
        (slab.resident_bytes() as u64) < slab.raw_bytes(),
        "expected LZ4 slab compression: {} < {}",
        slab.resident_bytes(),
        slab.raw_bytes()
    );
}

#[tokio::test]
async fn incremental_store_rebuild_and_kgb1_projection() {
    let tmp = TempDir::new().unwrap();
    write_test_repo(&tmp);
    let storage = Arc::new(LocalFSBackend::new(tmp.path()).unwrap());
    let handle = StoreHandle::new(storage, true);

    // 1. Full build
    let rep1 = handle.build(false).await.unwrap();
    assert!(rep1.full_rebuild);
    assert_eq!(rep1.total_partitions, 2);
    let ws1 = handle.load().unwrap();
    assert_eq!(ws1.index.partitions["with_delta"].partition.nodes.len(), 3);
    assert_eq!(ws1.index.partitions["base_only"].partition.nodes.len(), 2);

    // KGB1 binary projection sanity
    let (bin, enc) = ws1.combined_bin.select("identity");
    assert_eq!(enc, None);
    assert_eq!(&bin[..4], KGB1_MAGIC);

    // list_records returns None for unknown graph (mapped to 404 by router)
    assert!(ws1
        .list_records("missing", &ListRecordsParams::default())
        .is_none());
    let listed = ws1
        .list_records("with_delta", &ListRecordsParams::default())
        .unwrap();
    assert_eq!(listed["total"], 5);

    // BM25F search sees legacy-delta node
    let hits = ws1.index.search(&SearchQuery {
        q: "Zulu",
        graph: Some("with_delta"),
        record_type: None,
        node_type: None,
        status: None,
        polarity: None,
        evidence_tier: None,
        min_confidence: None,
        limit: 10,
    });
    assert!(!hits.is_empty());

    // 2. Clean cache hit
    let rep2 = handle.build(false).await.unwrap();
    assert!(rep2.cache_hit);
    assert!(rep2.dirty_partitions.is_empty());

    // 3. Touch only base_only -> incremental rebuild reuses with_delta Arc
    let prev_with_delta = Arc::clone(&ws1.index.partitions["with_delta"]);
    fs::write(
        tmp.path().join("graphs/base_only.jsonl"),
        concat!(
            r#"{"record_type":"_meta","id":"_meta","title":"Base Only Updated","domain":"test","summary":"Clean graph"}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:a","type":"concept","label":"Alpha","summary":"Updated alpha node","status":"active"}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:b","type":"concept","label":"Beta","summary":"Second beta node","status":"active"}"#,
            "\n",
            r#"{"record_type":"node","id":"concept:c","type":"concept","label":"Gamma","summary":"Third gamma node","status":"active"}"#,
            "\n",
            r#"{"record_type":"edge","id":"edge:ab","src":"concept:a","dst":"concept:b","rel":"supports","polarity":"asserted","status":"active"}"#,
            "\n",
        ),
    )
    .unwrap();

    let rep3 = handle.build(false).await.unwrap();
    assert!(!rep3.full_rebuild);
    assert_eq!(rep3.dirty_partitions, vec!["base_only".to_string()]);
    let ws3 = handle.load().unwrap();
    assert!(Arc::ptr_eq(
        &prev_with_delta,
        &ws3.index.partitions["with_delta"]
    ));
    assert_eq!(ws3.index.partitions["base_only"].partition.nodes.len(), 3);
}
