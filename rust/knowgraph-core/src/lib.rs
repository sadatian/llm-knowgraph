//! `knowgraph-core` v5 — pure-Rust, WASM-ready knowledge graph engine.
//!
//! Zero network, filesystem, async, regex, or SQLite dependencies.

pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMPILER_VERSION: &str = "5.0.0";

pub mod arena;
pub mod binary;
pub mod diagnostics;
pub mod fingerprint;
pub mod graph;
pub mod ingest;
pub mod layout;
pub mod projection;
pub mod schema;
pub mod science;
pub mod search;
pub mod wasm;
pub mod workspace;

pub use arena::{PropertySlab, SlabRef, StringInterner, SymId};
pub use diagnostics::{diagnose_partition, diagnose_repository};
pub use fingerprint::{compute_fingerprint, diff_manifest, scan_inventory, CacheDiff, RepoFingerprint, RepoInventory};
pub use graph::{DualCsr, EdgeFlags, GraphMeta, GraphPartition, INVALID_NODE_IDX};
pub use ingest::{ingest_partition, parse_json_bytes};
pub use layout::{compute_catalog_layout, compute_combined_offsets, compute_layout, normalize_layout_name};
pub use schema::{
    compile_schema_artifact, ConflictKind, ConflictStatus, Directionality, EvidenceTier, FileStat,
    Polarity, RecordStatus, SCHEMA_VERSION,
};
pub use science::{
    analyze_epistemic, compute_betweenness, compute_bridges_and_articulations, compute_clustering,
    compute_components, compute_graph_analytics, compute_louvain, compute_pagerank, extract_ego,
    find_shortest_path, EgoOptions, EgoResult, EpistemicReport, GraphAnalytics, PathOptions,
    PathResult, TraversalDirection,
};
pub use search::{PartitionSearchIndex, SearchIndex, SearchQuery};
pub use workspace::{ArchiveEntry, CompiledPartition, RawPartitionInput, WorkspaceIndex};

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_node(id: &str, label: &str, ntype: &str) -> String {
        format!(
            r#"{{"record_type":"node","id":"{id}","type":"{ntype}","label":"{label}","summary":"node {label}","source":"src:t","confidence":0.9,"evidence_tier":"primary_empirical","valid_from":"2026-01-01","recorded_at":"2026-01-01T00:00:00Z","status":"active"}}"#
        )
    }

    fn fixture_edge(id: &str, src: &str, rel: &str, dst: &str, pol: &str, conf: f64) -> String {
        format!(
            r#"{{"record_type":"edge","id":"{id}","src":"{src}","rel":"{rel}","dst":"{dst}","polarity":"{pol}","source":"src:t","confidence":{conf},"evidence_tier":"primary_empirical","valid_from":"2026-01-01","recorded_at":"2026-01-01T00:00:00Z","status":"active"}}"#
        )
    }

    #[test]
    fn pagerank_louvain_betweenness_bridges_and_clustering_invariants() {
        // Two K4 cliques joined by a single directed bridge edge: concept:c3 -> concept:c4
        let mut lines = vec![r#"{"record_type":"_meta","graph_id":"sci","title":"Sci"}"#.to_string()];
        for i in 0..8 {
            lines.push(fixture_node(&format!("concept:c{i}"), &format!("C{i}"), "concept"));
        }
        let mut eid = 0;
        for base in [0, 4] {
            for a in 0..4 {
                for b in (a + 1)..4 {
                    eid += 1;
                    lines.push(fixture_edge(
                        &format!("edge:concept:c{}__related_to__concept:c{}__2026-01-01_{eid}", base + a, base + b),
                        &format!("concept:c{}", base + a),
                        "related_to",
                        &format!("concept:c{}", base + b),
                        "asserted",
                        0.9,
                    ));
                }
            }
        }
        // Single bridge edge
        lines.push(fixture_edge(
            "edge:concept:c3__uses__concept:c4__2026-01-01",
            "concept:c3",
            "uses",
            "concept:c4",
            "asserted",
            0.95,
        ));
        let raw = lines.join("\n");
        let part = ingest_partition("sci", "graphs/sci.jsonl", raw.as_bytes(), &[], None);
        let a = compute_graph_analytics(&part);

        // PageRank sums to 1.0 and downstream sink cluster ranks higher on directed bridge!
        let pr_sum: f32 = a.pagerank.iter().sum();
        assert!((pr_sum - 1.0).abs() < 1e-4, "pr_sum={pr_sum}");
        let c0 = part.node_idx("concept:c0").unwrap() as usize;
        let c4 = part.node_idx("concept:c4").unwrap() as usize;
        assert!(a.pagerank[c4] > a.pagerank[c0], "directed flow should boost c4 over c0");

        // Louvain finds exact 2 communities with strong modularity Q > 0.35
        assert_eq!(a.community_count, 2, "comms={:?} Q={} pr={:?}", a.community_ids, a.modularity, a.pagerank);
        assert!(a.modularity > 0.35, "Q={}", a.modularity);

        // Tarjan finds exact 1 bridge and 2 articulation points (c3, c4)
        assert_eq!(a.bridge_edges.len(), 1);
        assert_eq!(a.articulation_nodes.len(), 2);

        // c3 & c4 carry highest betweenness centrality
        let c3 = part.node_idx("concept:c3").unwrap() as usize;
        assert!(a.betweenness[c3] > a.betweenness[c0]);

        // Two K4 cliques contain 2 * C(4,3) = 8 triangles
        assert_eq!(a.triangle_count, 8);
    }

    #[test]
    fn dijkstra_ego_and_epistemic_contradiction_detection() {
        let mut lines = vec![r#"{"record_type":"_meta","graph_id":"ep","title":"Ep"}"#.to_string()];
        lines.push(fixture_node("method:a", "A", "method"));
        lines.push(fixture_node("method:b", "B", "method"));
        lines.push(fixture_node("method:c", "C", "method"));
        // High-confidence 2-hop path a->b->c (0.95*0.95=0.9025) vs weak direct edge a->c (0.2)
        lines.push(fixture_edge("edge:method:a__causes__method:b__2026-01-01", "method:a", "causes", "method:b", "asserted", 0.95));
        lines.push(fixture_edge("edge:method:b__causes__method:c__2026-01-01", "method:b", "causes", "method:c", "asserted", 0.95));
        lines.push(fixture_edge("edge:method:a__causes__method:c__2026-01-01", "method:a", "causes", "method:c", "asserted", 0.2));
        // Refuted duplicate creates opposing polarity contradiction!
        lines.push(fixture_edge("edge:method:a__causes__method:c__2026-01-02", "method:a", "causes", "method:c", "refuted", 0.8));
        // Causal cycle: c -> a
        lines.push(fixture_edge("edge:method:c__causes__method:a__2026-01-03", "method:c", "causes", "method:a", "asserted", 0.6));

        let raw = lines.join("\n");
        let part = ingest_partition("ep", "graphs/ep.jsonl", raw.as_bytes(), &[], None);
        let ep = analyze_epistemic(&part);
        assert_eq!(ep.opposing_polarity_pairs.len(), 1);
        assert_eq!(ep.causal_cycles.len(), 1);

        // Missing node ego returns found: false
        let missing = extract_ego(&part, "method:nope", EgoOptions::default());
        assert!(!missing.found);
        assert!(missing.node_ids.is_empty());

        // Missing self path returns found: false
        let missing_p = find_shortest_path(&part, "method:nope", "method:nope", PathOptions::default());
        assert!(!missing_p.found);

        // Unweighted shortest path uses 1-hop edge a->c; weighted uses higher-confidence 2-hop a->b->c!
        let unweighted = find_shortest_path(&part, "method:a", "method:c", PathOptions { weighted: false, directed: true, ..Default::default() });
        assert!(unweighted.found);
        assert_eq!(unweighted.length, 1);

        let weighted = find_shortest_path(&part, "method:a", "method:c", PathOptions { weighted: true, directed: true, ..Default::default() });
        assert!(weighted.found);
        assert_eq!(weighted.length, 2);
        assert_eq!(weighted.node_ids, vec!["method:a", "method:b", "method:c"]);
    }

    #[test]
    fn legacy_delta_compactor_preserves_sample_fixture() {
        let g_bytes = include_bytes!("../../../tests/fixtures/sample_kg/graphs/alpha_pipeline.jsonl");
        let d1 = include_bytes!("../../../tests/fixtures/sample_kg/deltas/alpha_pipeline__20261227T010000Z__gemini.jsonl");
        let d2 = include_bytes!("../../../tests/fixtures/sample_kg/deltas/alpha_pipeline__20261227T020000Z__user.jsonl");
        let schema_bytes = include_bytes!("../../../tests/fixtures/sample_kg/schema.json");
        let schema = parse_json_bytes(schema_bytes).unwrap();
        let deltas = vec![
            ("deltas/alpha_pipeline__20261227T010000Z__gemini.jsonl".to_string(), d1.as_slice()),
            ("deltas/alpha_pipeline__20261227T020000Z__user.jsonl".to_string(), d2.as_slice()),
        ];
        let part = ingest_partition("alpha_pipeline", "graphs/alpha_pipeline.jsonl", g_bytes, &deltas, Some(&schema));
        assert_eq!(part.meta.legacy_deltas_merged, 2);
        assert_eq!(part.nodes.len(), 4); // 3 base + isotonic_calibration (deduped)
        assert!(part.node_idx("method:isotonic_calibration").is_some());
        // temp_flag deleted by explicit null, role updated to prod_gpu_primary
        let (_, _, hurdle) = part.resolve_record_map("method:hurdle_model").unwrap();
        assert!(hurdle["properties"].get("temp_flag").is_none());
        let (_, _, xgb) = part.resolve_record_map("tool:xgboost").unwrap();
        assert_eq!(xgb["properties"]["role"], "prod_gpu_primary");
        // Symmetric edge canonicalized: tool:lightgbm < tool:xgboost
        assert!(part.edge_idx("edge:tool:lightgbm__alternative_to__tool:xgboost__2026-12-27").is_some());
        // Collision conflict created, gpu_vs_cpu_runtime resolved
        assert_eq!(part.open_conflict_count, 1);
        let (_, _, resolved) = part.resolve_record_map("conflict:gpu_vs_cpu_runtime").unwrap();
        assert_eq!(resolved["status"], "resolved");
    }
}
