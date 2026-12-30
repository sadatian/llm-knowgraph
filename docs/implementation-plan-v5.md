# KnowGraph `v5.0.0` (`WS-5.0`) — Architecture & Implementation Plan

- **Document Version:** `5.0.0`
- **Date:** 2026-12-30
- **Status:** `[COMPLETE]`
- **Versioning Governance:** Semantic Versioning 2.0.0 + Conventional Commits 1.0.0 (`WS-5.0` → `v5.0.0`)

---

## 1. Strategic Goals

`v5.0.0` is a ground-up architectural, scientific, terminology, performance, and UX rebuild of `llm-knowgraph` (branded **KnowGraph**):

1. **Remove Runtime Delta Complexity & Delta Studio:** Eliminate dual `canonical`/`folded` `ModeData`, `/replay`, `/deltas`, `/delta-studio/validate`, `validate-delta` CLI, `delta_studio.js`, `delta_state`, and `lineage`. Existing `v1.1.1`/`v1.2.0` stores that still contain `deltas/*.jsonl` remain 100% readable via a compact read-only **load-time legacy delta compactor** (`knowgraph-core::ingest::legacy_delta`).
2. **Fix Graph Science & Algorithmic Defects:**
   - Directed, confidence-weighted **PageRank** over active asserted edges with dangling-node mass redistribution, parallel-edge deduplication, and L1 convergence check (`sum == 1.0 ± 1e-5`).
   - Deterministic multi-level **Louvain** community detection with exact Newman-Girvan modularity $Q$.
   - Exact **WCC** and iterative **Tarjan SCC**, **bridges**, and **articulation points**.
   - **Brandes betweenness centrality** (exact for $N \le 1500$, deterministic 128-pivot sampling for $N > 1500$, `rayon`-parallelized on native).
   - **Watts-Strogatz local clustering**, global average clustering, and exact triangle count via sorted CSR two-pointer merge.
   - **Epistemic analysis**: opposing `asserted`/`refuted` edge contradictions, unflagged `contradicts` edges, supersession cycles & dangling `superseded_by`, causal/containment cycles (`causes`, `part_of`, `supersedes`), confidence vs. evidence-tier calibration checks, and temporal bounds.
   - **Sparse Ego Subgraph** (`hops = 1..=4`, `direction = both|out|in`, `as_of` slicing, proper `found: false` for missing IDs).
   - **Shortest Path**: Bidirectional BFS (unweighted) and Dijkstra minimizing $-\ln(\max(c_e, 10^{-6}))$ (confidence-weighted, returning `joint_confidence = \prod c_e`), checking both endpoints first.
   - **True Sugiyama hierarchical layout** (directed edges only, feedback-arc cycle reversal, dummy nodes, 6 barycenter crossing-minimization sweeps), **WCC-packed fixed Barnes-Hut force layout** (`sum_x/sum_y/mass`, golden-angle jitter for coincident points, hoisted reusable stacks/pools, `f32`, `rayon`-parallel), **centrality-ranked radial layout**, and **community-clustered macro layout**.
   - **Unified BM25F Search** in `knowgraph-core` (shared by server & WASM): field weights (`id` 5.0, `label` 3.5, `aliases` 2.5, `summary` 1.5, `properties` 1.0), query-time disjunctive synonym groups fixing the v4 abbreviation AND-intersection bug, corpus-scoped IDF, and positive relevance scores.
   - **Real Gregorian calendar validation** (leap-year and month-day checks, `valid_from <= valid_to`), timezone-correct ISO-8601 UTC parsing.
3. **Standardize Terminology:**
   - Brand: `knowgraph-app` → **KnowGraph**
   - Top-level workspaces: **Graph · Data · Insights**
   - Graph view modes: **Catalog · Universe · Partition** (replacing `Meta-Graph` calling partitions "hubs", `Big Image`, and contradictory Level 0/1/2 numbering)
   - Predicate: `analogous_to` (replacing mathematically inaccurate `isomorphic_to`, still accepted as legacy alias on read)
   - Diagnostics: **Diagnostics** (replacing `Section 7 Hygiene Audit`, `RoT`, `LLM-STE`, `AOT Cache / 0 dirty`, `Hydrating from SQLite`, `skeleton`, `slug`, `FSAPI`, `Canvas2D`)
   - Data schema: **v2.0.0** (direct JSONL partitions; legacy `v1.1.1`/`v1.2.0` + `deltas/` auto-folded read-only on load)
4. **100x Performance & Zero-Dependency GPU Rendering:**
   - Native `[profile.release]` uses `opt-level = 3` (`wasm-release` keeps `opt-level = "z"`).
   - Zero `regex` crate in `knowgraph-core` (hand-written ASCII validators shrink WASM dramatically).
   - Typed Structure-of-Arrays (SoA) + `StringInterner` (`SymId(u32)`) + `DualCsr` + lock-free chunked LZ4 `PropertySlab` (**completely replacing `rusqlite` / `SqliteColdStore`** with identical behavior on native and WASM).
   - Packed binary topology format **`KGB1`** (`Float32Array` + `Uint32Array`) served directly over HTTP (`?format=bin`) and transferred zero-copy from a dedicated ES Module Web Worker (`web/js/graph_worker.js`) hosting stateful `KnowGraphEngine`.
   - Zero-dependency **WebGL2 Instanced SDF Renderer** (`web/js/renderer_webgl2.js`) with **HiDPI Canvas2D fallback** (`web/js/renderer_2d.js`) — dropping all 993 KB of vendored Cytoscape/fCoSE/Dagre bundles, adding smooth 320 ms GPU layout morphing, `requestAnimationFrame` dirty rendering, and cached container sizing.

---

## 2. Architecture Overview

```text
knowledge-graphs/ (Read-Only: LocalFS · Google Drive · GitHub · ZIP · Browser Files)
        │
        ▼
knowgraph-core (Pure Rust, zero regex, zero SQLite, WASM-ready)
  ├── schema.rs        (Typed enums, zero-alloc ASCII & Gregorian validators, palette)
  ├── fingerprint.rs   (Hierarchical manifest fingerprinting)
  ├── arena.rs         (StringInterner + LZ4 chunked PropertySlab)
  ├── graph.rs         (SoA NodeTable/EdgeTable/ConflictTable + DualCsr)
  ├── ingest/          (Single-pass JSONL parser + read-only legacy_delta compactor)
  ├── science.rs       (PageRank, Louvain, WCC/SCC, Brandes, Tarjan, Clustering, Epistemic, Ego, Dijkstra)
  ├── layout.rs        (WCC-packed Barnes-Hut Force, Sugiyama, Radial, Clustered, Catalog, Universe)
  ├── diagnostics.rs   (Zero-alloc structural + epistemic diagnostics)
  ├── search.rs        (Unified BM25F inverted index w/ disjunctive synonym groups)
  ├── binary.rs        (KGB1 aligned SoA binary encoder)
  ├── projection.rs    (Direct JSON projections & top-K / as_of slicing)
  ├── workspace.rs     (Parallel WorkspaceIndex + incremental partition replacement)
  └── wasm.rs          (Stateful KnowGraphEngine w/ zero-copy KGB1 bytes)
        │
        ├──► knowgraph-rs (Axum HTTP · CLI · MCP · ChaCha20Poly1305 Sessions · Concurrent GitHub/GDrive)
        │       └── Precompressed artifacts + bounded LRU cache + /records/batch + ?format=bin
        └──► web/js/graph_worker.js (Same-origin ES Module Worker, zero-CDN CSP)
                └── web/js/renderer.js → WebGL2 Instanced SDF + Canvas2D fallback
                      └── 3-workspace Modern UI: Graph · Data · Insights
```

---

## 3. Hard Invariants

1. **Strictly read-only** against `knowledge-graphs/` across HTTP server, CLI, MCP, and Browser Local Mode (`mode: "read"`, never `"readwrite"`).
2. **Zero-CDN CSP:** `script-src 'self' 'wasm-unsafe-eval'; worker-src 'self';` (no JS `'unsafe-eval'`, no external `<script>`/`<link>` tags). `connect-src 'self' https://api.github.com https://raw.githubusercontent.com` permits the read-only GitHub loader.
3. **Zero HTML XSS sinks:** Zero executable `innerHTML`, `outerHTML`, or `insertAdjacentHTML` in `web/js/` — always use `el()` and `replaceChildrenSafe()` from `web/js/safe_dom.js`. Protocol-relative `//` URLs rejected.
4. **Pure Rust + static web:** Zero `.py` files anywhere in the repository.
5. **Lockstep versioning (`5.0.0`)** across `rust/Cargo.toml`, `.release-please-manifest.json`, `docker-compose.yml`, and `deploy/cloud-run.yaml`.
6. **Env-var doc parity** between Rust source, `.env.example`, and `README.md`.

---

## 4. API & CLI Summary (`v5.0.0`)

- **Core REST:**
  - `GET /api/v1/health`, `GET /api/v1/schema` (with live observed counts)
  - `GET /api/v1/catalog` (alias `/api/v1/meta`), `GET /api/v1/overview?max_nodes=&rank=&format=json|bin`
  - `GET /api/v1/graphs/{graph_id}/topology` (alias `/skeleton`) `?layout=force|hierarchical|radial|clustered&max_nodes=&rank=pagerank|betweenness|degree&as_of=&format=json|bin`
  - `GET /api/v1/graphs/{graph_id}/insights`
  - `GET /api/v1/graphs/{graph_id}/records`, `/records/batch?ids=`, `/records/{*record_id}`
  - `GET /api/v1/graphs/{graph_id}/ego/{*node_id}?hops=1..4&direction=both|out|in&include_inactive=false&as_of=`
  - `GET /api/v1/graphs/{graph_id}/path?src=&dst=&weight=unweighted|confidence&directed=false&include_inactive=false&as_of=`
  - `GET /api/v1/graphs/{graph_id}/raw?line_start=&line_end=`
  - `GET /api/v1/diagnostics` (alias `/api/v1/audit`), `GET /api/v1/search`, `GET /api/v1/archive`, `GET /api/v1/archive/{filename}?diff_with_live=true`
  - `POST /api/v1/reload`
- **Removed:** `/replay`, `/deltas`, `/delta-studio/validate`, `validate-delta` CLI, `--mode` flag.
- **MCP Read-Only Tools (7):** `list_graphs`, `search_kg`, `get_ego`, `find_path`, `get_insights`, `get_conflicts`, `get_audit`.

---

## 5. Measured Release Benchmarks (`v5.0.0`)

Measured on Linux VM (4 vCPU, 15 GiB RAM) via `cargo test --manifest-path rust/Cargo.toml -p knowgraph-rs --release --test perf_v5_bench -- --nocapture` (`opt-level = 3`, fat LTO, `SlabCursor` 32 KiB LZ4 caching):

| Metric | 10K nodes / 30K edges | 50K nodes / 150K edges | Notes |
| :--- | ---: | ---: | :--- |
| Raw JSONL size | `6.86 MiB` | `34.80 MiB` | Synthetic scientific KG |
| Estimated in-RAM footprint | `4.43 MiB` | `22.62 MiB` | **35% smaller than raw JSONL** |
| `KGB1` binary vs JSON topology | `1.43 MiB` vs `8.98 MiB` (**6.28×**) | `7.32 MiB` vs `45.29 MiB` (**6.19×**) | Zero-copy `Float32Array`/`Uint32Array` |
| Single-pass JSONL ingest | `328.7 ms` | `1,694.3 ms` | SoA + `StringInterner` + `DualCsr` + LZ4 |
| Full graph science analytics | `221.9 ms` (`117` comm, `Q=0.6493`) | `1,602.2 ms` (`443` comm, `Q=0.6605`) | PageRank, Louvain, WCC/SCC, Brandes, Tarjan, clustering, epistemic |
| Barnes-Hut force layout | `458.9 ms` | `2,841.3 ms` | Deterministic WCC-packed, `rayon`-parallel |
| BM25F search index build | `320.3 ms` | `1,776.5 ms` | With `SlabCursor` + `FxHashMap` (3.1× faster than naive reads) |
| BM25F selective query | `1.827 ms` | `8.403 ms` | `"Cluster 42 convergence"` (top 20) |
| BM25F 100%-posting worst case | `6.282 ms` | `59.655 ms` | Query terms present in every synthetic node |
| 2-hop Ego BFS | `0.117 ms` | `0.131 ms` | Sparse traversal, zero O(V) scratch alloc |
| Confidence-weighted Dijkstra | `5.649 ms` | `25.166 ms` | Minimizes $-\ln(\max(c_e, 10^{-6}))$ |
| `KGB1` binary encode | `15.4 ms` | `95.2 ms` | Direct from SoA arrays |
| WASM bundle (`knowgraph_core_bg.wasm`) | `287,615 B` gzipped (`~281 KiB`) | `1,480,172 B` raw | Zero `regex`, zero SQLite, `wasm-release` (`opt-level = "z"`) |

---

## 6. Definition of Done

- [x] `knowgraph-core` rebuilt with SoA + `StringInterner` + `DualCsr` + LZ4 `PropertySlab` (`SlabCursor`) + `science.rs` + `layout.rs` + `diagnostics.rs` + BM25F `search.rs` + `KGB1` binary + stateful WASM `KnowGraphEngine`
- [x] `knowgraph-rs` rebuilt without `rusqlite`/deltas, with `ChaCha20Poly1305` sessions, concurrent GitHub/GDrive batching, `/insights`, `/records/batch`, `?format=bin`, hardened `/metrics` + dev gate
- [x] WASM compiled & vendored (zero Cytoscape/fCoSE/Dagre vendor bundles) with SHA-384 hashes in `VENDOR_VERSIONS.md`
- [x] `web/js/graph_worker.js`, `renderer_webgl2.js`, `renderer_2d.js`, and 3-workspace UI (**Graph · Data · Insights**) complete & verified via headless Chrome screenshots
- [x] Full Rust clippy/test, smoke test, 10K/50K release benchmarks, Chrome E2E, and Docker image build passing with zero `.py` files

