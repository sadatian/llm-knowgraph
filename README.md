# KnowGraph (`v5.0.0`)

[![Release v5.0.0](https://img.shields.io/badge/release-v5.0.0-38bdf8.svg)](https://github.com/sadatian/llm-knowgraph/releases/tag/v5.0.0)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-dea584.svg)](https://www.rust-lang.org/)
[![Schema v2.0.0](https://img.shields.io/badge/schema-v2.0.0-0ea5e9.svg)](#expected-data-store-layout)
[![Mode: Read-Only](https://img.shields.io/badge/mode-read--only-22c55e.svg)](#hard-invariants)
[![License: MIT](https://img.shields.io/badge/license-MIT-yellow.svg)](#license)

A strictly **read-only**, high-performance **scientific knowledge graph observatory**, diagnostics auditor, and MCP server built with pure Rust (`knowgraph-core` + `knowgraph-rs`), WebAssembly (Web Worker), and a zero-dependency **WebGL2 Instanced SDF** renderer with HiDPI Canvas2D fallback.

> **Zero-Mutation Guarantee:** KnowGraph never writes to or modifies your `knowledge-graphs/` directory across the HTTP server, CLI, MCP server, or Browser Local Mode (`mode: "read"` only). Legacy Schema `v1.1.1`/`v1.2.0` stores containing `deltas/*.jsonl` are automatically compacted read-only during ingest.

---

## What Changed in v5.0.0

- **SoA + `DualCsr` + LZ4 `PropertySlab` Engine (`knowgraph-core`):** Completely replaced `rusqlite` / `SqliteColdStore` and runtime dual-mode (`canonical`/`folded`) delta replay with compact typed arrays, string interning (`SymId(u32)`), 32 KiB LZ4 chunk compression with sequential `SlabCursor`, and zero `regex` dependencies.
- **Zero-Copy `KGB1` Binary Wire Format:** Compact little-endian `Float32Array`/`Uint32Array` topology payloads (**6.2× smaller than JSON**) served over HTTP (`?format=bin`) and transferred zero-copy from a dedicated same-origin Web Worker (`web/js/graph_worker.js`).
- **GPU-First Rendering (Zero Cytoscape):** Dropped all 993 KB of vendored Cytoscape/fCoSE/Dagre bundles in favor of built-in **WebGL2 Instanced SDF** shaders (single draw call for all nodes and edges, 320 ms GPU morphing, `bufferSubData` partial state updates) + **Canvas2D** fallback.
- **Rigorous Graph Science:** Directed confidence-weighted PageRank with dangling mass redistribution, deterministic multi-level Louvain communities + Newman-Girvan modularity *Q*, iterative Tarjan SCC/bridges/articulation points, exact/sampled Brandes betweenness, Watts-Strogatz clustering & exact triangle count, epistemic contradiction/cycle/calibration checks, sparse k-hop Ego BFS, and confidence-weighted Dijkstra shortest paths.
- **Unified BM25F Search:** Shared between server & WASM with field weights (`id` 5.0, `label` 3.5, `aliases` 2.5, `summary` 1.5, `properties` 1.0) and disjunctive synonym groups (`bc`/`because`, `w/o`/`without`).
- **Modern 3-Workspace UI & Clean Terminology:** **Graph · Data · Insights** workspaces; **Catalog · Universe · Partition** graph modes; **Diagnostics**; `analogous_to` predicate (accepting legacy `isomorphic_to` on read); native `<dialog>` modals, CSS `@layer` + `light-dark()`, recycled-row virtual table, and rolling tab indicator.
- **Hardened Auth & Sessions:** `ChaCha20-Poly1305` AEAD encrypted session envelopes (optional Upstash Redis multi-replica persistence), constant-time bearer checks, fail-closed `/metrics` (exempted from dev Basic Auth gate when bearer token is set), and zero-CDN CSP.

---

## Measured Release Performance

Measured via `cargo test --manifest-path rust/Cargo.toml -p knowgraph-rs --release --test perf_v5_bench -- --nocapture` (`opt-level = 3`, fat LTO, 4 vCPU Linux VM):

| Metric | 10K nodes / 30K edges | 50K nodes / 150K edges |
| :--- | ---: | ---: |
| Raw JSONL size | `6.86 MiB` | `34.80 MiB` |
| Estimated in-RAM footprint | `4.43 MiB` | `22.62 MiB` |
| `KGB1` binary vs JSON topology | `1.43 MiB` vs `8.98 MiB` (**6.28× smaller**) | `7.32 MiB` vs `45.29 MiB` (**6.19× smaller**) |
| Single-pass ingest (SoA + LZ4) | `328.7 ms` | `1,694.3 ms` |
| Full graph science analytics | `221.9 ms` (`117` comm, `Q=0.6493`) | `1,602.2 ms` (`443` comm, `Q=0.6605`) |
| Barnes-Hut force layout | `458.9 ms` | `2,841.3 ms` |
| BM25F search index build (`SlabCursor`) | `320.3 ms` | `1,776.5 ms` |
| BM25F selective query (`"Cluster 42 convergence"`) | `1.827 ms` | `8.403 ms` |
| BM25F 100%-hit worst-case query | `6.282 ms` | `59.655 ms` |
| 2-hop Ego BFS | `0.117 ms` | `0.131 ms` |
| Confidence-weighted Dijkstra | `5.649 ms` | `25.166 ms` |
| `KGB1` binary encode | `15.4 ms` | `95.2 ms` |
| WASM bundle (`knowgraph_core_bg.wasm`) | `287,615 B` gzipped (`~281 KiB`) | `1,480,172 B` raw |

---

## Architecture

```mermaid
flowchart LR
    Src["knowledge-graphs/ (Read-Only)<br/>LocalFS · Google Drive · GitHub · ZIP · Browser Files"] --> Core["knowgraph-core (Pure Rust / WASM)<br/>SoA · DualCSR · LZ4 SlabCursor · Science · Layouts · BM25F · KGB1"]
    Core --> Server["knowgraph-rs (Axum HTTP · CLI · MCP)<br/>ArcSwapOption&lt;ServedWorkspace&gt; · ChaCha20Poly1305 · ETag/304"]
    Core --> Worker["web/js/graph_worker.js (WASM Worker)<br/>Zero-Copy KGB1 Transfer · Zero Server Uploads"]
    Server --> UI["Zero-CDN Static Web UI<br/>WebGL2 Instanced SDF + Canvas2D · Graph · Data · Insights"]
    Worker --> UI
```

---

## Expected Data Store Layout

Point `--root` (or `--gdrive-folder-id` / `KNOWGRAPH_GITHUB_OWNER` + `KNOWGRAPH_GITHUB_REPO`) at a Schema `v2.0.0` (or legacy `v1.1.1`/`v1.2.0`) directory:

```text
knowledge-graphs/
├── schema.json                           # Ontology, directionality matrix, palette & char caps
├── index.json                            # Catalog summary (cross-checked for drift)
├── graphs/
│   └── <graph_id>.jsonl                  # Partition records (_meta, node, edge, conflict)
├── deltas/                               # Optional legacy v1.1/v1.2 logs (read-only merged on load)
└── archive/
    └── <stem>__archived_<ts>.jsonl       # Historical snapshots for read-only live diff
```

A sample dataset is included at [`tests/fixtures/sample_kg/`](tests/fixtures/sample_kg/). See [`docs/SKILL.md`](docs/SKILL.md) for the Schema `v2.0.0` author specification and [`docs/implementation-plan-v5.md`](docs/implementation-plan-v5.md) for the complete architecture design.

---

## Quickstart

### Build & Run Locally

```bash
cargo build --manifest-path rust/Cargo.toml -p knowgraph-rs --release --bin knowgraph-rs
./rust/target/release/knowgraph-rs serve --root tests/fixtures/sample_kg --port 8420
```

Open `http://127.0.0.1:8420` (or click **Sources** to open a local folder, ZIP archive, JSONL/JSON upload, GitHub repository, or Google Drive folder).

### Docker & Docker Compose

```bash
docker build -t knowgraph-app:5.0.0 .
docker compose up
```

### CLI Commands

```bash
knowgraph-rs serve --root <path> [--host 127.0.0.1] [--port 8420]
knowgraph-rs audit --root <path> [--slug <graph_id>] [--format json|sarif|text] [--fail-on error|warn] [--ci]
knowgraph-rs mcp --root <path> [--transport stdio|http]
```

---

## REST API (`/api/v1`)

| Method & Path | Description |
| :--- | :--- |
| `GET /healthz`, `GET /readyz`, `GET /metrics` | Liveness, readiness, and Prometheus metrics (fail-closed `KNOWGRAPH_METRICS_TOKEN`) |
| `GET /api/v1/health` | Runtime status, `read_only`, `graph_count`, metrics summary |
| `GET /api/v1/schema` | Schema `v2.0.0` with live observed node/edge counts & palette |
| `GET /api/v1/catalog` *(alias `/meta`)* | Partition catalog, KPIs, modularity, diagnostics summary, drift flags |
| `GET /api/v1/overview?max_nodes=&rank=&format=json\|bin` | Combined Universe topology across all partitions (JSON or `KGB1`) |
| `GET /api/v1/graphs/{graph_id}/topology` *(alias `/skeleton`)* | Single partition layout (`force`, `hierarchical`, `radial`, `clustered`), `max_nodes`, `rank`, `as_of`, `format=json\|bin` |
| `GET /api/v1/graphs/{graph_id}/insights` | Centrality leaderboards, Louvain communities, Tarjan resilience, epistemic calibration |
| `GET /api/v1/graphs/{graph_id}/records` | Paginated/filtered/sorted record list (404 on unknown `graph_id`) |
| `GET /api/v1/graphs/{graph_id}/records/batch?ids=` | Batched record hydration (up to 100 IDs) |
| `GET /api/v1/graphs/{graph_id}/records/{*record_id}` | Full record JSON from LZ4 slab + analytics + incident edges |
| `GET /api/v1/graphs/{graph_id}/ego/{*node_id}` | Sparse k-hop Ego BFS (`hops=1..4`, `direction=both\|out\|in`, `include_inactive`, `as_of`) |
| `GET /api/v1/graphs/{graph_id}/path` | Bidirectional BFS (`unweighted`) or Dijkstra (`confidence`) shortest path |
| `GET /api/v1/graphs/{graph_id}/raw` | Bounded raw JSONL line reader (strict path-traversal guard) |
| `GET /api/v1/diagnostics` *(alias `/audit`)* | Unified structural & epistemic validation findings |
| `GET /api/v1/search` | BM25F full-text search with disjunctive synonym groups |
| `GET /api/v1/archive`, `GET /api/v1/archive/{filename}` | Snapshot browser + structural live diff (`diff_with_live=true`) |
| `POST /api/v1/reload?force=false` | Incremental fingerprint reload (optional `KNOWGRAPH_RELOAD_TOKEN`) |

---

## MCP Server (7 Strictly Read-Only Tools)

| Tool | Purpose |
| :--- | :--- |
| `list_graphs` | List compiled partitions, node/edge counts, modularity, and diagnostics status |
| `search_kg` | Unified BM25F search across partitions with type/status/confidence filters |
| `get_ego` | Sparse k-hop Ego neighborhood extraction |
| `find_path` | Unweighted BFS or confidence-weighted Dijkstra shortest path |
| `get_insights` | Full graph science & epistemic calibration summary for a partition |
| `get_conflicts` | Open/resolved conflicts, opposing polarities, and causal/supersession anomalies |
| `get_audit` | Unified Diagnostics report for a partition or the entire workspace |

---

## Configuration (Environment Variables)

All environment variables mirror [`.env.example`](.env.example):

### Runtime & Server
- `KNOWGRAPH_ENV` — `production` enables headless mode and path redaction
- `KNOWGRAPH_HEADLESS` — `true` | `false` (auto-enabled in production / `K_SERVICE` / `PORT`)
- `KNOWGRAPH_HOST` — bind address (default `0.0.0.0` in Docker, `127.0.0.1` locally)
- `PORT` / `KNOWGRAPH_PORT` — HTTP port (`KNOWGRAPH_PORT` overrides `PORT`)
- `KNOWGRAPH_LOG_LEVEL` — tracing filter level (e.g. `info`, `debug`, `warn`, `off`)
- `KNOWGRAPH_LOG_FORMAT` — `json` | `pretty` (defaults to `json` when headless, `pretty` locally)
- `KNOWGRAPH_STATIC_DIR` — override static `web/` asset directory
- `KNOWGRAPH_LAZY_BUILD` — bind port immediately and compile workspace in background
- `KNOWGRAPH_PRECOMPRESS_GZIP` — precompress static/dynamic JSON and `KGB1` artifacts in RAM

### Read-Only Storage Backends
- `KNOWGRAPH_BACKEND` — `local` | `gdrive` | `github`
- `KNOWGRAPH_ROOT` — local `knowledge-graphs/` directory path
- `KNOWGRAPH_WATCH` — enable local filesystem live-reload watcher
- `KNOWGRAPH_WATCH_INTERVAL_MS` — watcher debounce interval in milliseconds
- `KNOWGRAPH_GITHUB_OWNER` — GitHub organization or user login
- `KNOWGRAPH_GITHUB_REPO` — GitHub repository name
- `KNOWGRAPH_GITHUB_REF` — branch, tag, or commit SHA (default `main`)
- `KNOWGRAPH_GITHUB_PREFIX` — directory prefix inside the repository (default `knowledge-graphs`)
- `KNOWGRAPH_GITHUB_TOKEN` — optional read-only PAT for private repos / higher rate limit
- `KNOWGRAPH_GITHUB_API_BASE` — optional GitHub Enterprise API base URL

### Google Drive & Sessions
- `KNOWGRAPH_GDRIVE_FOLDER_ID` — target Google Drive folder ID
- `KNOWGRAPH_GDRIVE_FOLDER_NAME` — fallback folder name (default `knowledge-graphs`)
- `KNOWGRAPH_GDRIVE_TOKEN_JSON` — single-tenant OAuth token JSON payload
- `KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT` — service account JSON payload or file path
- `KNOWGRAPH_GDRIVE_CREDENTIALS` — mounted OAuth credentials file path
- `KNOWGRAPH_GDRIVE_TOKEN` — mounted OAuth token file path
- `KNOWGRAPH_GDRIVE_CLIENT_ID` — OAuth2 Web Client ID
- `KNOWGRAPH_GDRIVE_CLIENT_SECRET` — OAuth2 Web Client Secret
- `KNOWGRAPH_GDRIVE_REDIRECT_URI` — `<public-url>/api/v1/auth/gdrive/callback`
- `KNOWGRAPH_SESSION_SECRET` — secret key deriving `ChaCha20-Poly1305` session AEAD + HMAC keys
- `KNOWGRAPH_SESSION_TTL_SECONDS` — session lifetime in seconds (default `28800`)
- `KNOWGRAPH_COOKIE_SECURE` — `true` | `false` (auto-detected from scheme / trusted proxy when unset)
- `UPSTASH_REDIS_REST_URL` — optional Upstash Redis REST endpoint for multi-replica sessions
- `UPSTASH_REDIS_REST_TOKEN` — Upstash Redis REST bearer token

### Security, Auth, CORS & Limits
- `KNOWGRAPH_RELOAD_TOKEN` — protects `POST /api/v1/reload`
- `KNOWGRAPH_METRICS_TOKEN` — protects `GET /metrics` (fail-closed in headless/auth modes; exempted from dev Basic gate)
- `KNOWGRAPH_TRUST_PROXY` — trust rightmost `X-Forwarded-Proto` / `X-Forwarded-For` behind Render/Cloud Run
- `KNOWGRAPH_MCP_TOKEN` — protects HTTP MCP `POST /mcp`
- `KNOWGRAPH_CORS_ORIGINS` — comma-separated allowed browser origins (empty = same-origin only)
- `KNOWGRAPH_HIDE_PATHS` — redact filesystem paths in `/api/v1/health`
- `KNOWGRAPH_REQUIRE_AUTH` — require authenticated session on `/api/v1/*` data routes
- `KNOWGRAPH_DEV_PASSWORD_GATE` — enable dev-only HTTP Basic Auth gate
- `KNOWGRAPH_PASS` — password for dev HTTP Basic Auth gate
- `KNOWGRAPH_MAX_TENANTS` — maximum cached multi-tenant workspaces (LRU eviction)
- `KNOWGRAPH_TENANT_IDLE_TTL_SECONDS` — idle eviction TTL for multi-tenant caches

---

## Hard Invariants

1. **Strictly read-only** across server, CLI, MCP, and Browser Local Mode (`mode: "read"`, never `"readwrite"`).
2. **Zero-CDN CSP:** `script-src 'self' 'wasm-unsafe-eval'; worker-src 'self';` with vendored WASM integrity hashes in [`web/vendor/VENDOR_VERSIONS.md`](web/vendor/VENDOR_VERSIONS.md).
3. **Zero executable HTML sinks:** All dynamic DOM construction uses `el()` / `replaceChildrenSafe()` from [`web/js/safe_dom.js`](web/js/safe_dom.js).
4. **Pure Rust + static web:** Zero `.py` files anywhere in the repository.
5. **Lockstep versioning (`5.0.0`)** across `rust/Cargo.toml`, `.release-please-manifest.json`, `docker-compose.yml`, and `deploy/cloud-run.yaml`.

---

## Development & Verification

```bash
# Clippy + frontend syntax + smoke tests
cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo clippy --manifest-path rust/Cargo.toml -p knowgraph-rs --no-default-features --lib --bins -- -D warnings
node --check web/js/*.js && node scripts/frontend-smoke.mjs

# Unit & integration tests (default, no-default-features, wasm)
cargo test --manifest-path rust/Cargo.toml --workspace
cargo test --manifest-path rust/Cargo.toml -p knowgraph-rs --no-default-features --lib --bins
cargo test --manifest-path rust/Cargo.toml -p knowgraph-core --no-default-features --features wasm --lib

# Release 10K/30K and 50K/150K benchmarks
cargo test --manifest-path rust/Cargo.toml -p knowgraph-rs --release --test perf_v5_bench -- --nocapture

# Rebuild WASM bundle + headless Chromium E2E
just wasm
just e2e
```

---

## License

MIT
