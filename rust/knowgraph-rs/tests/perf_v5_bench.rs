//! Release-mode KnowGraph v5 performance benchmark (10K / 30K and 50K / 150K synthetic graphs).
//! Run with: `cargo test --manifest-path rust/Cargo.toml -p knowgraph-rs --release --test perf_v5_bench -- --nocapture`

#![cfg(not(debug_assertions))]

use knowgraph_core::ingest::ingest_partition;
use knowgraph_core::layout::compute_layout;
use knowgraph_core::projection::build_topology_binary;
use knowgraph_core::science::{
    compute_graph_analytics, extract_ego, find_shortest_path, EgoOptions, PathOptions,
    TraversalDirection,
};
use knowgraph_core::search::{SearchIndex, SearchQuery};
use std::time::Instant;

fn generate_synthetic_jsonl(node_count: usize, edge_count: usize) -> Vec<u8> {
    let types = ["concept", "claim", "evidence", "method", "tool", "dataset"];
    let rels = [
        "supports",
        "uses",
        "causes",
        "derived_from",
        "analogous_to",
        "contradicts",
    ];
    let tiers = [
        "primary_empirical",
        "secondary_consensus",
        "theoretical",
        "anecdotal",
    ];
    let mut out = String::with_capacity(node_count * 160 + edge_count * 140);
    out.push_str(
        r#"{"record_type":"_meta","id":"_meta","title":"Synthetic Bench","domain":"science","summary":"Deterministic benchmark graph"}"#,
    );
    out.push('\n');

    let mut rng: u64 = 0x5EED_CAFE_BABE_1234;
    let mut next_u64 = || {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        rng >> 16
    };

    for i in 0..node_count {
        let t = types[i % types.len()];
        let tier = tiers[i % tiers.len()];
        let conf = 0.50 + ((i % 49) as f32) * 0.01;
        let cluster = i / 100;
        out.push_str(&format!(
            r#"{{"record_type":"node","id":"{t}:n{i}","type":"{t}","label":"Entity {i}","summary":"Cluster {cluster} node {i} measuring gradient descent convergence and graph modularity.","confidence":{conf:.2},"evidence_tier":"{tier}","status":"active"}}"#
        ));
        out.push('\n');
    }

    for e in 0..edge_count {
        let src = (next_u64() as usize) % node_count;
        let dst = if e % 4 != 0 {
            let base = (src / 100) * 100;
            let span = (node_count - base).min(100);
            let mut d = base + ((next_u64() as usize) % span);
            if d == src {
                d = (d + 1) % node_count;
            }
            d
        } else {
            let mut d = (next_u64() as usize) % node_count;
            if d == src {
                d = (d + 1) % node_count;
            }
            d
        };
        let st = types[src % types.len()];
        let dt = types[dst % types.len()];
        let rel = rels[e % rels.len()];
        let pol = if rel == "contradicts" {
            "refuted"
        } else {
            "asserted"
        };
        let conf = 0.55 + ((e % 44) as f32) * 0.01;
        out.push_str(&format!(
            r#"{{"record_type":"edge","id":"edge:{e}","src":"{st}:n{src}","dst":"{dt}:n{dst}","rel":"{rel}","polarity":"{pol}","confidence":{conf:.2},"status":"active"}}"#
        ));
        out.push('\n');
    }

    out.into_bytes()
}

fn run_scale(node_count: usize, edge_count: usize) {
    let raw = generate_synthetic_jsonl(node_count, edge_count);
    let raw_mb = raw.len() as f64 / (1024.0 * 1024.0);

    let t_ingest = Instant::now();
    let part = ingest_partition("bench", "graphs/bench.jsonl", &raw, &[], None);
    let ingest_ms = t_ingest.elapsed().as_secs_f64() * 1000.0;

    let t_analytics = Instant::now();
    let analytics = compute_graph_analytics(&part);
    let analytics_ms = t_analytics.elapsed().as_secs_f64() * 1000.0;

    let t_layout = Instant::now();
    let coords = compute_layout(&part, &analytics, "force");
    let layout_ms = t_layout.elapsed().as_secs_f64() * 1000.0;

    let t_search_idx = Instant::now();
    let mut idx = SearchIndex::default();
    idx.replace_partition("bench", &part);
    let search_idx_ms = t_search_idx.elapsed().as_secs_f64() * 1000.0;

    let t_search_sel = Instant::now();
    let sel_hits = idx.search(&SearchQuery {
        q: "Cluster 42 convergence",
        graph: Some("bench"),
        record_type: None,
        node_type: None,
        status: None,
        polarity: None,
        evidence_tier: None,
        min_confidence: None,
        limit: 20,
    });
    let search_sel_ms = t_search_sel.elapsed().as_secs_f64() * 1000.0;

    let t_search_q = Instant::now();
    let hits = idx.search(&SearchQuery {
        q: "modularity convergence",
        graph: Some("bench"),
        record_type: None,
        node_type: None,
        status: None,
        polarity: None,
        evidence_tier: None,
        min_confidence: None,
        limit: 20,
    });
    let search_q_ms = t_search_q.elapsed().as_secs_f64() * 1000.0;

    let src_id = part.node_id(0).to_string();
    let dst_id = part.node_id((node_count / 2) as u32).to_string();

    let t_ego = Instant::now();
    let ego = extract_ego(
        &part,
        &src_id,
        EgoOptions {
            hops: 2,
            direction: TraversalDirection::Both,
            include_inactive: false,
            as_of: None,
        },
    );
    let ego_ms = t_ego.elapsed().as_secs_f64() * 1000.0;

    let t_path = Instant::now();
    let path = find_shortest_path(
        &part,
        &src_id,
        &dst_id,
        PathOptions {
            weighted: true,
            directed: false,
            include_inactive: false,
            as_of: None,
        },
    );
    let path_ms = t_path.elapsed().as_secs_f64() * 1000.0;

    let t_kgb = Instant::now();
    let kgb = build_topology_binary(&part, &analytics, &coords, None, "pagerank", None);
    let kgb_ms = t_kgb.elapsed().as_secs_f64() * 1000.0;

    let ram_mb = part.estimated_ram_bytes() as f64 / (1024.0 * 1024.0);
    let kgb_mb = kgb.len() as f64 / (1024.0 * 1024.0);

    let topo_json =
        knowgraph_core::projection::build_topology_json(&part, &analytics, &coords, "force", None, "pagerank", None);
    let json_mb = serde_json::to_vec(&topo_json).unwrap().len() as f64 / (1024.0 * 1024.0);

    println!(
        "=== BENCH {node_count} nodes / {edge_count} edges ===\n\
         raw_jsonl_mb={raw_mb:.2} ram_est_mb={ram_mb:.2} kgb1_mb={kgb_mb:.2} json_topo_mb={json_mb:.2} ratio={:.2}x\n\
         ingest_ms={ingest_ms:.1} analytics_ms={analytics_ms:.1} (comm={}, Q={:.4})\n\
         force_layout_ms={layout_ms:.1} search_index_ms={search_idx_ms:.1}\n\
         search_selective_ms={search_sel_ms:.3} (hits={}) search_broad_ms={search_q_ms:.3} (hits={})\n\
         ego_2hop_ms={ego_ms:.3} (nodes={}) dijkstra_ms={path_ms:.3} (found={}) kgb1_encode_ms={kgb_ms:.1}",
        json_mb / kgb_mb.max(0.001),
        analytics.community_count,
        analytics.modularity,
        sel_hits.len(),
        hits.len(),
        ego.node_ids.len(),
        path.found,
    );

    assert_eq!(part.nodes.len(), node_count);
    assert_eq!(coords.len(), node_count);
    assert_eq!(&kgb[..4], b"KGB1");
}

#[test]
#[cfg(not(debug_assertions))]
fn bench_10k_and_50k() {
    run_scale(10_000, 30_000);
    run_scale(50_000, 150_000);
}
