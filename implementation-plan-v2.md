# `knowgraph-app` — High-Performance Implementation Plan (v2.0)

**Target Repository / Drive Working Directory:** `knowgraph-app/`  
**Target Data Store:** `knowledge-graphs/` (Schema `v1.1.1`, additive-only JSONL Labeled Property Graph)  
**Mode:** Strictly **read-only** exploration, inspection, AOT-compiled caching, delta materialization, history viewing, and hygiene auditing. Zero writes or mutations to `knowledge-graphs/`.

---

## 1. Core Performance Architecture (AOT Pre-Run Engine + Lazy Hydration)

To achieve near-instant startup, loading, and interaction (targeting **~50x–100x faster** open-to-paint and Drive-backed refresh compared to naive runtime parsing + client-side layout), `knowgraph-app` separates **Ahead-of-Time (AOT) compilation** from **runtime serving**:

1. [REVISION COMPLETED] **AOT Pre-Run Compiler & Incremental Cache (`.knowgraph_cache/`):**
   - [COMPLETED] Lives inside `knowgraph-app/.knowgraph_cache/` (gitignored, rebuildable, never touches `knowledge-graphs/`).
   - [COMPLETED] On startup (and on `/api/v1/reload` or background file-watch events), the pre-run engine runs a **stat/metadata fingerprint pass** against `knowledge-graphs/` and compares it to `.knowgraph_cache/manifest.json`.
   - [COMPLETED] **Critical Cache-Invalidation Guard (`RULE_TRUTH`):** Never rely solely on `index.json` timestamps to detect changes. Under `knowledge-graph` v2.0.1, uncompacted deltas and concurrent writes intentionally leave `index.json` stale. The compiler fingerprints `(relpath, size_bytes, mtime_ns | md5Checksum)` across `schema.json`, `index.json`, every `graphs/*.jsonl`, every `deltas/*.jsonl`, and `archive/*` to compute a **per-slug BLAKE3/SHA-256 content hash**.
   - **Incremental Recompilation:**
     - [COMPLETED] **Full Cache Hit (`0` dirty slugs):** Zero JSONL reads, zero delta folding, zero layout math, zero Drive downloads. Server boots straight from pre-compiled cache in `< 20 ms`.
     - [REVISION COMPLETED] **Partial Dirty (`k` dirty slugs):** Re-reads, re-folds, re-layouts, and re-audits **only the dirty `<slug>`(s)**, updates their rows in SQLite + slim projection files, and patches `meta_graph.json`.
     - [REVISION COMPLETED] **Atomic Swap:** Compiles into `.knowgraph_cache/.tmp_<run_id>/` and promotes via `os.replace` so mid-build crashes never corrupt the cache.
2. [REVISION COMPLETED] **Server-Side Pre-Computed Layouts (`preset` Coordinates):**
   - Running `fCoSE` / `dagre` in single-threaded browser JS on every graph open is the #1 rendering bottleneck (`500–1,500 ms` on 350-node graphs).
   - [REVISION COMPLETED] The AOT compiler pre-computes deterministic `(x, y)` coordinates in C/NumPy (`igraph` Fruchterman-Reingold / Sugiyama hierarchical + concentric ring coordinates) and bakes them into the compiled projection.
   - [COMPLETED] Cytoscape.js renders immediately with `layout: { name: 'preset' }` (`< 15 ms` first paint). Dynamic JS `fCoSE` / `dagre` remains available on demand via a **"Re-run Dynamic Layout"** button.
3. [REVISION COMPLETED] **Slim Topology Projection + Lazy Hydration (Detail-on-Demand):**
   - [REVISION COMPLETED] Initial graph load transfers **only the slim skeleton** needed to draw the canvas (`id`, `type`, `label`, `status`, `audit_status`, `conflict_flag`, `delta_state`, `degree`, preset `x`/`y`, plus slim edges `id`, `src`, `dst`, `rel`, `dir`, `polarity`, `status`, `delta_state`). Heavy fields (`summary`, `properties`, `metrics`, `quantifiers`, `evidence_excerpt`, `source`, `_lineage`, raw JSONL) are stripped—cutting wire payload by **~80–90%**.
   - [COMPLETED] Full record metadata is stored in an indexed local **SQLite (`WAL` + `mmap`)** cache (`store.sqlite`) and fetched on demand via `GET /api/v1/graphs/{slug}/records/{id}` (`< 1 ms`) when the user clicks a node/edge or clicks **"Load Details"**.
   - [COMPLETED] **Perceived `0 ms` UX:** A `150 ms` hover-intent prefetch loads a hovered node's detail payload (or a hovered Level 0 graph's slim skeleton) into a client-side LRU `Map` before the click completes.
4. [REVISION COMPLETED] **Zero-Re-Serialization & HTTP 304 Caching:**
   - [REVISION COMPLETED] Pre-compiled slim projections and meta-graph JSON are stored as ready-to-serve UTF-8 bytes (plus pre-compressed `.gz`/`.br` variants) and streamed directly via FastAPI `Response` / `ORJSONResponse` without Pydantic re-validation on every request.
   - [REVISION COMPLETED] `ETag` headers bind directly to `manifest.json` `slug_hash`; unchanged views return `304 Not Modified` (`0` bytes transferred).
5. [COMPLETED] **100% Data & Metadata Coverage (Read-Only CQRS over WAL):**
   - [COMPLETED] `graphs/<slug>.jsonl` + sorted `deltas/<slug>__*.jsonl` are folded strictly **in memory** during AOT compile to materialize both **Folded Live** and **Canonical Base** views. Every file, `_meta` field, conflict, delta op, schema rule, and `archive/` snapshot remains 100% explorable.

---

## 2. Bottleneck Audit & Expected Speedup Matrix

| Operation | Naive Runtime Approach | v2.0 AOT + Lazy Hydration Approach | Expected Speedup |
|---|---|---|---|
| **GDrive Startup (20 graphs + 30 deltas)** | `50+` sequential Drive downloads (`~8–15 s`) | `1` Drive metadata list call -> cache hit (`~150–300 ms`) | **~30x–80x** |
| **LocalFS Cold Start / Reload (unchanged)** | Re-read & re-fold all JSONL (`~50–250 ms`) | `os.scandir` stat check -> manifest hit (`< 5 ms`) | **~20x–50x** |
| **JSONL Parse & Fold (dirty slug)** | Stdlib `json` + naive dict copies | `orjson` (Rust SIMD) + single-pass fold + parallel pool (`>=4` slugs) | **~6x–12x** |
| **Graph Open -> Interactive Paint (350 nodes)** | Full JSON payload + JS `fCoSE` (`~600–1,500 ms`) | `~4 KB` brotli slim skeleton + `preset` coords + hover prefetch (`~10–25 ms`) | **~50x–100x** |
| **Cross-Graph Full-Text Search** | Linear scan over Python dicts (`~80–250 ms`) | Pre-indexed **SQLite FTS5** inverted index (`< 1 ms`) | **~80x–250x** |
| **Node/Edge Metadata Inspection** | Bloated upfront DOM/RAM payload | O(1) SQLite primary-key lookup (`< 1 ms`) + `150 ms` hover prefetch | **~85% less initial RAM/wire** |

---

## 3. Technology Stack

| Layer | Choice | Rationale |
|---|---|---|
| **Runtime & Packaging** | Python `>=3.12`, `uv`, `hatchling` | Reproducible env; CLI entry points `knowgraph build`, `knowgraph serve`, `knowgraph audit`. |
| **Fast Serialization** | `orjson` | Rust SIMD JSON parser/serializer (5x–10x faster than stdlib `json`; direct UTF-8 bytes). |
| **Embedded Cache & FTS** | `sqlite3` (stdlib, `WAL` + `mmap` + `FTS5`) | Zero-dependency O(1) lazy record hydration + `< 1 ms` cross-graph full-text search. |
| **Pre-Computed Layout** | `igraph` (C core) + `numpy` fallback | Computes force-directed (`fr`/`kk`) & Sugiyama hierarchical `(x, y)` coordinates 20x–50x faster than JS/pure-Python NetworkX (unused `scipy`/`networkx` removed to slim cloud images). |
| **File Watcher (Optional)** | `watchfiles` (Rust `notify`) | Sub-millisecond local directory change detection triggering background incremental recompiles. |
| **Backend API** | `FastAPI` + `uvicorn` (`--http httptools`) | High-throughput ASGI server, `ETag`/`304`, custom ASGI `BrotliMiddleware` + `GZipMiddleware`, `/healthz` & `/readyz` cloud probes, OpenAPI `/docs`. |
| **Data Validation** | `Pydantic v2` (compile-time only) | Enforces `schema.json` v1.1.1 during AOT compilation; bypassed on hot read paths. |
| **Graph Analytics** | `igraph` / zero-dependency BFS | Pre-computed degree, connected components, top hubs, plus on-demand 1–2 hop ego & shortest-path queries. |
| **Frontend Graph Canvas** | Pinned CDN `Cytoscape.js` (+ `fcose`, `dagre`) | Crisp LPG shapes/badges/arrows; uses `preset` coords by default with `textureOnViewport`, `hideEdgesOnViewport`, and LOD label culling. *(Renderer-agnostic slim JSON allows swapping to WebGL `Sigma.js` if global super-graph ever exceeds `2,000` nodes.)* |
| **Testing** | `pytest` + `pytest-benchmark` + `httpx` | Correctness tests (fold, audit, invalidation, archive diff, API, cloud hardening) + per-call latency regression benchmarks. |
| **Optional Drive Extra** | `google-api-python-client`, `google-auth-oauthlib` | Optional `[gdrive]` extra using `drive.readonly` + single-call folder metadata fingerprinting + headless cloud auth (`KNOWGRAPH_GDRIVE_TOKEN_JSON`, service account, ADC). |

---

## 4. Compiled Cache Layout (`knowgraph-app/.knowgraph_cache/`)

```text
knowgraph-app/.knowgraph_cache/
├── manifest.json                         # Compiler version, schema hash, per-slug input fingerprints, build stats
├── meta_graph.json                       # Pre-compiled Level 0 Meta-Graph (hubs, badges, xrefs, drift, preset x/y)
├── overview_supergraph.slim.json         # Optional merged "big image" skeleton across all graphs w/ clustered preset x/y
├── schema_compiled.json                  # Parsed schema.json + pre-computed Cytoscape style/legend lookup table
├── projections/
│   ├── <slug>__folded.slim.json          # Slim topology + preset coords (force/hier/concentric) for live folded state
│   └── <slug>__canonical.slim.json       # Slim topology + preset coords for canonical base state
└── store.sqlite                          # WAL-mode mmap SQLite DB (O(1) hydration + FTS5 + deltas + audits + archive index)
```

### SQLite Schema (`store.sqlite`)
```sql
CREATE TABLE records (
    graph_id TEXT NOT NULL,
    mode TEXT NOT NULL,            -- 'folded' | 'canonical'
    record_id TEXT NOT NULL,
    record_type TEXT NOT NULL,     -- '_meta' | 'node' | 'edge' | 'conflict'
    node_type TEXT,                -- NULL for edges/conflicts/_meta
    edge_rel TEXT,                 -- NULL for nodes/conflicts/_meta
    edge_src TEXT,                 -- Indexed source node ID for O(degree) incident-edge hydration
    edge_dst TEXT,                 -- Indexed target node ID for O(degree) incident-edge hydration
    label TEXT,
    status TEXT,
    polarity TEXT,
    evidence_tier TEXT,
    confidence REAL,
    delta_state TEXT,              -- 'base' | 'added' | 'updated' | 'status_changed'
    origin_file TEXT NOT NULL,
    origin_line INTEGER NOT NULL,
    payload_json BLOB NOT NULL,    -- Pre-serialized UTF-8 orjson bytes
    lineage_json BLOB NOT NULL,    -- Pre-serialized UTF-8 delta history bytes
    PRIMARY KEY (graph_id, mode, record_id)
);

CREATE TABLE deltas (
    graph_id TEXT NOT NULL,
    delta_seq INTEGER NOT NULL,    -- 1..N sorted by (_delta_meta.created_at, filename)
    filename TEXT NOT NULL,
    meta_json BLOB NOT NULL,
    ops_json BLOB NOT NULL,        -- Array of {line, op, target_id, outcome, reason, source, ts, data}
    PRIMARY KEY (graph_id, delta_seq)
);

CREATE TABLE audits (
    graph_id TEXT NOT NULL,        -- '__repo__' for repository-wide checks
    mode TEXT NOT NULL,
    summary_json BLOB NOT NULL,
    findings_json BLOB NOT NULL,
    PRIMARY KEY (graph_id, mode)
);

CREATE TABLE archive_index (
    filename TEXT PRIMARY KEY,
    stem TEXT NOT NULL,
    archived_at TEXT,
    artifact_kind TEXT NOT NULL,   -- 'graph' | 'delta' | 'schema' | 'index' | 'other'
    size_bytes INTEGER NOT NULL,
    mime_type TEXT NOT NULL,
    diff_summary_json BLOB         -- Pre-computed +/- counts vs live graph (for archived graphs)
);

CREATE VIRTUAL TABLE search_fts USING fts5(
    graph_id UNINDEXED,
    record_id UNINDEXED,
    record_type UNINDEXED,
    node_type UNINDEXED,
    label,
    aliases,
    summary,
    properties_text,
    tokenize='porter unicode61'
);
```

---

## 5. Complete `knowledge-graphs/` Exploration Coverage Matrix

| Store Artifact | Compiled Representation | Lazy-Loaded Detail | App Exploration Surface |
|---|---|---|---|
| **`index.json`** | `meta_graph.json` + drift flags | Raw JSON on demand | **Level 0 Meta-Graph** + **Index Drift Banner** + Raw Viewer |
| **`schema.json`** | `schema_compiled.json` | Full rules & enums | **Schema Explorer Tab** + drives dynamic Cytoscape styles & audit rules |
| **`graphs/<slug>.jsonl`** | `projections/<slug>__*.slim.json` + `records` table + `search_fts` | Full `properties`, `metrics`, `quantifiers`, `source`, `_lineage`, raw JSONL lines | **Level 1 Canvas** (preset layout), **Right Inspector** (lazy hydrated), **Virtualized Table Explorer**, **Raw JSONL Viewer** |
| **`deltas/<slug>__*.jsonl`** | Folded into live projection + stored in `deltas` table | Per-op `data` payload & field-level before/after diff | **Folded vs. Canonical Toggle**, **Delta Diff Highlighter**, **Delta Timeline & Scrubber (`0..N`)** |
| **`archive/*`** | Indexed in `archive_index` (no upfront download/parse of non-graph blobs) | Raw content + full structural diff (`+nodes/-nodes/+edges/-edges`) on click | **Archive Browser Tab** grouped by stem + **Snapshot Diff Viewer** |
| **Cross-Graph `xrefs`** | Pre-resolved into `meta_graph.json` inter-graph edges + `overview_supergraph.slim.json` | Exact source/target node metadata on click | **Level 0 inter-graph edges** + **Overview Supergraph ("Big Image")** + clickable **xref jump chips** |

---

## 6. Repository & Package Layout (`knowgraph-app/`)

```text
knowgraph-app/
├── implementation-plan.md          # This v2.0 specification
├── pyproject.toml                  # uv/hatchling config; CLI `knowgraph`
├── README.md                       # Quickstart (`knowgraph serve`), cache flags, GDrive OAuth guide
├── .gitignore                      # Ignores .knowgraph_cache/, __pycache__/, .venv/
├── src/
│   └── knowgraph_app/
│       ├── __init__.py
│       ├── cli.py                  # `knowgraph build|serve|audit --root <path> [--cache-dir .knowgraph_cache] [--watch]`
│       ├── config.py               # AppConfig (root, cache_dir, backend, watch, layout_engine, parallel_workers)
│       ├── models.py               # Pydantic v2 models for schema v1.1.1 (compile-time validation)
│       ├── storage/
│       │   ├── __init__.py
│       │   ├── base.py             # StorageBackend protocol + FileStat (relpath, size, mtime_ns, checksum, mime)
│       │   ├── local_fs.py         # Fast os.scandir LocalFSBackend w/ path-traversal guard
│       │   └── gdrive.py           # Optional read-only Drive API v3 backend w/ single-call folder stat fingerprinting
│       ├── compiler/
│       │   ├── __init__.py
│       │   ├── fingerprint.py      # Fast metadata scan -> per-slug & global content hashes + dirty-set diff
│       │   ├── loader.py           # orjson streaming JSONL parser w/ 1-indexed line tracking
│       │   ├── fold.py             # Deterministic Section 6 delta fold (all 7 ops + lineage + delta_collision)
│       │   ├── layout.py           # Server-side AOT coordinate computation (force, hierarchical, concentric, overview)
│       │   ├── audit.py            # Section 7 hygiene audit (canonical, folded, repo-wide, MIME, ceilings, drift)
│       │   ├── projection.py       # Generates slim topology skeletons + overview_supergraph.slim.json
│       │   ├── sqlite_store.py     # Builds/updates WAL SQLite DB + FTS5 index atomically
│       │   └── builder.py          # Pre-run orchestrator: check manifest -> incremental rebuild -> atomic swap
│       ├── engine/
│       │   ├── __init__.py
│       │   ├── reader.py           # Ultra-fast read-only CacheReader (mmap SQLite + pre-serialized slim JSON bytes)
│       │   ├── analytics.py        # On-demand 1-2 hop ego extraction, shortest paths, live delta scrubber (0..k)
│       │   └── watcher.py          # Optional watchfiles background incremental recompiler
│       ├── api/
│       │   ├── __init__.py
│       │   ├── app.py              # FastAPI factory (ORJSONResponse, GZip/Brotli, ETag/304, static mount)
│       │   └── routes.py           # Versioned read-only REST endpoints (/api/v1/*)
│       └── static/
│           ├── index.html          # Single-page shell + pinned Cytoscape.js / fcose / dagre CDN scripts
│           ├── css/
│           │   └── styles.css      # High-contrast dark engineering theme
│           └── js/
│               ├── api.js          # Fetch wrapper w/ client LRU cache + 150ms hover-intent prefetcher
│               ├── state.js        # Central reactive state + URL hash deep-linking (#/graph/<slug>?node=...)
│               ├── styles_cy.js    # Dynamic Cytoscape stylesheet + LOD semantic zoom thresholds
│               ├── canvas.js       # Level 0 Meta-Graph, Overview Supergraph, & Level 1 Subgraph (preset layout first)
│               ├── inspector.js    # Lazy-hydrated Node/Edge/Conflict/_meta inspector + "Load Raw JSONL" button
│               ├── views.js        # Virtualized Table Explorer, Deltas Scrubber, Audit, Schema, Archive Diff
│               └── main.js         # Bootstrap, keyboard shortcuts (Ctrl+K, 1/2 ego, Esc), cache status indicator
└── tests/
    ├── fixtures/
    │   └── sample_kg/              # Self-contained v1.1.1 fixture (graphs, deltas, archive, intentional audit faults)
    ├── test_compiler_cache.py      # Verifies manifest hit (0 reads), incremental dirty-slug rebuild, atomic swap, RULE_TRUTH drift
    ├── test_fold.py                # All 7 delta ops, idempotency, deep-merge, set-union, null-delete, delta_collision, src<dst
    ├── test_layout_projection.py   # Verifies preset x/y finite bounds, slim projection byte reduction, overview supergraph
    ├── test_audit.py               # All Section 7 checks + click-to-focus line accuracy
    ├── test_api.py                 # REST contracts, ETag/304, lazy record hydration, FTS5 search, archive diff
    └── test_benchmarks.py          # pytest-benchmark guards (cache hit < 10ms, FTS5 < 2ms, slim skeleton < 10ms)
```

---

## 7. Pre-Run Engine & Cache Lifecycle (`compiler/builder.py`)

### 7.1 Startup & Reload Decision Flow
1. [REVISION COMPLETED] **Acquire File Manifest (`fingerprint.py`):**
   - [COMPLETED] `LocalFSBackend`: `os.scandir` across `knowledge-graphs/{,graphs,deltas,archive}` collecting `(relpath, size, mtime_ns)`. Cost: `< 0.5 ms`.
   - [REVISION COMPLETED] `GDriveBackend`: Single paginated `files.list` query over the `knowledge-graphs` folder tree (`fields=files(id,name,parents,size,modifiedTime,md5Checksum,mimeType)`). Cost: `1` network RTT instead of `N+M` file downloads.
2. [COMPLETED] **Compute Hierarchical Fingerprints:**
   - [COMPLETED] `schema_hash` = hash(`schema.json` stat)
   - [COMPLETED] `index_hash` = hash(`index.json` stat)
   - [COMPLETED] `slug_hash[slug]` = hash(`schema_hash` + `graphs/<slug>.jsonl` stat + sorted `deltas/<slug>__*.jsonl` stats)
   - [COMPLETED] `archive_hash` = hash(sorted `archive/*` stats)
3. [COMPLETED] **Diff Against `.knowgraph_cache/manifest.json`:**
   - [COMPLETED] If `compiler_version` or `schema_hash` changed -> **full rebuild**.
   - [COMPLETED] Else identify `dirty_slugs = {s for s if slug_hash[s] != cached_slug_hash.get(s)}`, `deleted_slugs`, and `archive_dirty`.
   - [COMPLETED] If all sets empty -> **instant cache hit** (skip compiler, open `CacheReader` directly).
4. [REVISION COMPLETED] **Incremental Build Execution:**
   - [COMPLETED] For each `slug` in `dirty_slugs` (parallelized via `ProcessPoolExecutor` if `len(dirty_slugs) >= 4`):
     1. [COMPLETED] Stream-parse canonical `graphs/<slug>.jsonl` via `orjson`.
     2. [COMPLETED] Stream-parse sorted `deltas/<slug>__*.jsonl` via `orjson`.
     3. [COMPLETED] Fold deltas deterministically (Section 6 rules) producing both `canonical` and `folded` states + per-record `_lineage`.
     4. [REVISION COMPLETED] Compute server-side `(x, y)` coordinates for `force`, `hierarchical`, and `concentric` layouts (`layout.py`).
     5. [REVISION COMPLETED] Emit slim projections (`projections/<slug>__folded.slim.json`, `projections/<slug>__canonical.slim.json`).
     6. [REVISION COMPLETED] Run Section 7 hygiene audit (`audit.py`) for canonical & folded states.
   - [COMPLETED] Rebuild `meta_graph.json` (with cross-graph `xref` edges and `index.json` drift checks) and `overview_supergraph.slim.json` (multi-graph "big image" view with disjoint cluster bounding boxes).
   - [COMPLETED] Commit updated rows into `store.sqlite` inside a single SQLite transaction (`BEGIN IMMEDIATE ... COMMIT`) and rebuild affected `search_fts` rows.
   - [COMPLETED] Atomically replace `manifest.json` (`os.replace`).

### 7.2 Deterministic Delta Fold Rules (`compiler/fold.py`)
Implements Section 6 of `schema.json` v1.1.1 verbatim (read-only in memory):
- [COMPLETED] Sort deltas by `(_delta_meta.created_at ASC, filename ASC)`.
- [COMPLETED] `add_node` / `add_edge`: Insert if `id` absent; canonicalize `src < dst` on symmetric edges; exact duplicate -> no-op; differing payload on existing `id` -> keep existing + emit synthetic `delta_collision` conflict.
- [REVISION COMPLETED] `update_node`: Deep-merge `properties` dicts; set-union arrays (`aliases`, `tags`, `xrefs`); overwrite scalars; explicit `null` deletes optional key; set `updated_at = delta.ts`; conflicting non-null edits across uncompacted deltas keep latest by `ts` + emit `delta_collision` conflict.
- [REVISION COMPLETED] `supersede_edge` / `retract_edge` / `flag_conflict` / `resolve_conflict`: Exact state transitions per `schema.json` v1.1.1.

---

## 8. High-Speed REST API Contract (`/api/v1`)

All endpoints are read-only `GET` (plus `POST /api/v1/reload` to trigger an incremental manifest check). Responses emit `ETag` headers and return `304 Not Modified` on match.

| Method & Endpoint | Query Params | Data Source | Purpose |
|---|---|---|---|
| [COMPLETED] `GET /api/v1/health` | — | `manifest.json` | Cache status, build time, backend, schema version, slug count |
| [COMPLETED] `GET /api/v1/schema` | — | `schema_compiled.json` | Full `schema.json` + pre-computed visual style legend |
| [COMPLETED] `GET /api/v1/meta` | — | `meta_graph.json` (raw bytes) | **Level 0 Meta-Graph** (hub nodes, badges, `xref` edges, index drift, KPIs) |
| [COMPLETED] `GET /api/v1/overview` | — | `overview_supergraph.slim.json` | **Pre-compiled "Big Image" Supergraph** (all graphs clustered w/ preset coords + `xref` links) |
| [REVISION COMPLETED] `GET /api/v1/graphs/{slug}/skeleton` | `mode=folded\|canonical`, `layout=force\|hierarchical\|concentric` | `projections/<slug>__*.slim.json` | **Fast Canvas Load:** slim nodes/edges + preset `(x, y)` + `_meta` summary only (~4 KB brotli) |
| [REVISION COMPLETED] `GET /api/v1/graphs/{slug}/records/{record_id}` | `mode=folded\|canonical` | `store.sqlite` PK lookup (`< 1 ms`) | **Lazy Hydration:** full description/summary, `properties`, `metrics`, `quantifiers`, `source`, `_lineage` on click |
| [COMPLETED] `GET /api/v1/graphs/{slug}/records` | `mode`, `record_type`, `offset`, `limit`, `sort_by`, `filters...` | `store.sqlite` indexed query | Paginated/virtualized rows for **Table Explorer** & **Conflicts** tab |
| [REVISION COMPLETED] `GET /api/v1/graphs/{slug}/replay` | `up_to_delta=int` | `store.sqlite` base + deltas `1..k` | On-demand **Delta Scrubber** state for arbitrary historical delta `k` |
| [COMPLETED] `GET /api/v1/graphs/{slug}/ego/{node_id}` | `hops=1\|2`, `mode` | In-memory adjacency from slim skeleton | Fast 1–2 hop ego neighborhood & shortest-path IDs |
| [COMPLETED] `GET /api/v1/graphs/{slug}/deltas` | — | `store.sqlite` `deltas` table | Ordered `_delta_meta` headers + op logs with fold outcomes |
| [COMPLETED] `GET /api/v1/graphs/{slug}/raw` | `file=graph\|<delta_file>`, `line_start`, `line_end` | `StorageBackend` (on click only) | Raw JSONL line viewer for exact provenance audit |
| [REVISION COMPLETED] `GET /api/v1/audit` | `slug=optional`, `mode=folded\|canonical` | `store.sqlite` `audits` table | Pre-computed Section 7 hygiene audit report w/ click-to-focus IDs |
| [REVISION COMPLETED] `GET /api/v1/search` | `q`, `graph`, `record_type`, `node_type`, `status`, `polarity`, `evidence_tier`, `min_confidence`, `limit` | `store.sqlite` `search_fts` (FTS5) | `< 1 ms` cross-graph full-text + faceted search |
| [COMPLETED] `GET /api/v1/archive` | — | `store.sqlite` `archive_index` | Grouped archive inventory (zero raw reads) |
| [COMPLETED] `GET /api/v1/archive/{filename}` | `diff_with_live=bool` | `StorageBackend` (on click only) | Lazy-loaded archive file + structural diff vs. live graph |
| [REVISION COMPLETED] `POST /api/v1/reload` | `force=bool` | `compiler/builder.py` | Re-runs fingerprint check; incrementally recompiles only dirty slugs (`force=true` wipes cache) |

---

## 9. Frontend UX, Visual Encoding & Browser Optimizations (`static/`)

### 9.1 Three-Tier Canvas Navigation
1. [COMPLETED] **Level 0 — Meta-Graph (Default Landing View):**
   - [COMPLETED] Renders one hub node per discovered graph (zero hardcoded slugs) + inter-graph `xref` edges.
   - [COMPLETED] Hovering a graph hub for `150 ms` silently prefetches its `skeleton` (`~4 KB`).
   - [COMPLETED] **Single-click** immediately drills down into Level 1 (`< 15 ms` render using preset coordinates). Right-click or info-icon opens `_meta` in the Inspector without leaving Level 0.
2. [REVISION COMPLETED] **Global "Big Image" Overview (`#/overview`):**
   - [REVISION COMPLETED] Loads `overview_supergraph.slim.json` to explore all graphs simultaneously in spatially separated clusters linked by cross-graph `xref` bridges—rendered with `preset` coords and LOD label culling.
3. [REVISION COMPLETED] **Level 1 — Domain Subgraph View (`#/graph/<slug>`):**
   - [REVISION COMPLETED] **Schema-Driven Visual Encoding:** `11` distinct node shapes/colors (`method`, `tool`, `concept`, `dataset`, `compound`, `claim`, `source`, `event`, `person`, `org`, `location`); `8` directed predicates with arrowheads vs. `6` symmetric undirected predicates; `polarity: "refuted"` as red dashed lines with cross marker; `audit_status: "dead"` muted w/ dashed outline; open-conflict nodes with alert ring; optional cyan/gold delta-diff badges.
   - [COMPLETED] **Browser Canvas Tuning:**
     - [COMPLETED] `layout: { name: 'preset', fit: true }` on open (instant paint; optional toolbar buttons to switch preset to `Hierarchical` / `Concentric` or trigger live JS `fCoSE`).
     - [COMPLETED] `textureOnViewport: true`, `hideEdgesOnViewport: true` (auto-enabled above `300` edges), `motionBlur: false`, `cy.batch(...)` for filter updates.
     - [COMPLETED] **Semantic Zoom (LOD):** Hide edge labels at `zoom < 0.75`; hide node labels at `zoom < 0.35`; restore smoothly on zoom-in.

### 9.2 Lazy-Hydrated Right Inspector & Secondary Tabs
* [REVISION COMPLETED] **Click-to-Hydrate Inspector:** Clicking any node/edge displays its slim fields immediately (`0 ms`), triggers `GET /records/{id}` (usually already warm from `150 ms` hover prefetch), and renders full `summary`, `aliases`, bitemporal dates, `source`, `confidence`, `evidence_tier`, `external_ids`, `metrics`/`quantifiers` tables, arbitrary `properties`, clickable `xrefs` cross-graph jumps, incident edges, and `_lineage`. A **"View Raw JSONL"** button lazily fetches the exact raw line from storage only if clicked.
* **Secondary Tabs:**
  * [REVISION COMPLETED] **Table Explorer:** Virtualized scrolling table backed by paginated `/records` queries.
  * [REVISION COMPLETED] **Deltas & Timeline:** Ordered delta cards + scrubber (`0..N`) calling `/replay?up_to_delta=k` only when moved.
  * [REVISION COMPLETED] **Hygiene Audit:** Instant pre-computed Section 7 dashboard (pass/warn/fail + click-to-focus).
  * [COMPLETED] **Schema Explorer:** Full ontology, directionality matrix, char caps, and fold rules from `schema_compiled.json`.
  * [REVISION COMPLETED] **Archive Browser:** Stem-grouped history table; clicking an archived snapshot lazily loads its content & live diff.
* [COMPLETED] **Cache Telemetry Pill (Top Bar):** Shows `Cache: Warm (1.2 ms) · 1 graph · 0 dirty` + one-click `Refresh / Recompile` button.

---

## 10. Implementation Phases & Verification Plan

### Phase 1 — Models, Storage & Fingerprint Manifest (`models.py`, `storage/`, `compiler/fingerprint.py`)
* [REVISION COMPLETED] Scaffold `knowgraph-app/` with `uv` / `hatchling` (`python>=3.12`, `orjson`, `fastapi`, `uvicorn`, `pydantic`, `igraph`, `networkx`, `watchfiles`).
* [REVISION COMPLETED] Implement fast `os.scandir` `LocalFSBackend` and optional single-call metadata `GDriveBackend`.
* [COMPLETED] Implement hierarchical manifest fingerprinting (`schema_hash`, `index_hash`, per-slug `slug_hash`, `archive_hash`).
* [COMPLETED] **Exit Criteria:** `test_compiler_cache.py` verifies `0` file reads on unchanged repo and detects dirty slugs even when `index.json` is stale.

### Phase 2 — AOT Compiler, Pre-Computed Layouts & SQLite/FTS5 Store (`compiler/`)
* [REVISION COMPLETED] Implement `orjson` loader, deterministic Section 6 delta fold (`fold.py`), server-side multi-layout engine (`layout.py`), slim projection emitter (`projection.py`), Section 7 auditor (`audit.py`), and atomic WAL SQLite + FTS5 builder (`sqlite_store.py`, `builder.py`).
* [REVISION COMPLETED] **Exit Criteria:** `test_fold.py`, `test_layout_projection.py`, and `test_audit.py` pass 100%; slim skeleton is `>= 75%` smaller than raw JSONL; atomic swap survives simulated failure.

### Phase 3 — FastAPI CacheReader Server & CLI (`engine/`, `api/`, `cli.py`)
* [REVISION COMPLETED] Implement `CacheReader` serving pre-serialized JSON bytes, O(1) SQLite record hydration, FTS5 search, `ETag`/`304`, and `GZip`/`Brotli` compression.
* [REVISION COMPLETED] Implement CLI: `knowgraph build --root ...`, `knowgraph serve --root ... --watch`, and `knowgraph audit --root ...`.
* [REVISION COMPLETED] **Exit Criteria:** `test_api.py` & `test_benchmarks.py` pass (warm startup `< 20 ms`, `GET /skeleton` `< 5 ms`, `GET /records/{id}` `< 2 ms`, FTS5 search `< 2 ms`, `304` on matching `ETag`).

### Phase 4 — Instant-Paint Cytoscape Frontend (`static/`)
* [COMPLETED] Build Level 0 Meta-Graph, Global Overview ("Big Image"), and Level 1 Subgraph with `preset` layouts, LOD zoom, `150 ms` hover-intent prefetch, client LRU cache, and lazy-hydrated Inspector.
* [COMPLETED] Build Table Explorer (paginated + faceted + debounced), Deltas Scrubber, Hygiene Audit, Schema Explorer (with structured Delta Fold Rules), and Archive Browser.
* [COMPLETED] **Exit Criteria:** Live end-to-end browser verification completed against `tests/fixtures/sample_kg`: Level 0 -> Level 1 `alpha_pipeline` paints in `13.5 ms` (`< 25 ms` target) with zero JS layout stutter; toggling Canonical (`3N/2E`, `14.4 ms`) vs. Folded (`4N/3E`, `12.6 ms`) switches cleanly; clicking `tool:lightgbm` lazily hydrates full properties, incident edges, and exact raw JSONL line 4; `Big Image`, `Deltas`, `Audit`, `Schema`, and `Archive` tabs all render with `0` JS/page errors.

### Phase 4.5 — GUI Google Drive OAuth Login, Directory Picker & Multi-User Cache Isolation (`auth/`, `storage/gdrive.py`, `api/`, `static/`)
* **Browser-Based Google Drive OAuth2 Login (PKCE + Strictly Read-Only):**
  * Add `GET /api/v1/auth/gdrive/status`, `GET /api/v1/auth/gdrive/login`, `GET /api/v1/auth/gdrive/callback`, and `POST /api/v1/auth/gdrive/logout` using OAuth2 Authorization Code + PKCE (`S256`) and cryptographic `state` nonce bound to the user's session cookie (`drive.readonly` + `openid email profile` scopes only; zero write scopes).
  * Support OAuth client configuration via `KNOWGRAPH_GDRIVE_CLIENT_ID` / `KNOWGRAPH_GDRIVE_CLIENT_SECRET` env vars or `credentials.json` (`web` or `installed` client JSON), with validated `redirect_uri` (never trusting unvalidated `Host`/`X-Forwarded-Host` headers).
  * Add a top-bar **Google Drive** button and native `<dialog>` modal (`static/js/gdrive_modal.js`) allowing users to sign in, inspect their active Drive identity, switch back to local mode (when enabled), or sign out.
* **Interactive Google Drive Directory Picker:**
  * Add `GET /api/v1/gdrive/folders` (breadcrumb parent navigation, folder search, and `knowledge-graphs` structure detection) and `POST /api/v1/gdrive/select` (validates Drive folder ID & ownership/readability via user's token, compiles/loads that folder's graphs, and binds it to the caller's session).
  * Allow users to browse **My Drive** and **Shared with me**, inspect whether a folder contains `schema.json` / `graphs/`, and switch target Drive directories on the fly without restarting the server.
* **Multi-User Session & Cache Isolation (Zero Cross-User Leakage):**
  * **Session Cookies:** Opaque high-entropy session ID (`knowgraph_sid`) signed with HMAC-SHA256, `HttpOnly`, `SameSite=Lax`, `Secure` (when HTTPS/configured), with server-side TTL expiry and explicit logout revocation. OAuth access/refresh tokens never leave server memory (never exposed to browser JS, cookies, or logs).
  * **Per-User + Per-Folder Cache Isolation:** Partition AOT compiled caches under `.knowgraph_cache/users/<sha256(user_sub)>/<sha256(folder_id)>/` with `0700` directory permissions and dedicated per-tenant `(CompilerBuilder, CacheReader)` instances. Never mutate shared `app.state.storage`, `app.state.reader`, or `app.state.builder` for an authenticated Drive user.
  * **HTTP & Client Cache Isolation:** Emit `Cache-Control: private, no-store` and `Vary: Cookie, Accept-Encoding` on user-scoped/auth responses; bind `ETag`s to `(tenant_key, folder_hash)` so `If-None-Match` / `304` cannot leak across users or folders; clear the client-side LRU `Map` on login, logout, or directory switch.
  * **CSRF & Input Hardening:** Enforce `Origin`/`Referer` + `X-Requested-With` / CSRF token checks on state-changing `POST` endpoints, validate Drive folder IDs strictly (`^[A-Za-z0-9_-]{1,128}$`) before constructing Drive `q` queries (preventing Drive query injection), and sanitize all rendered Drive metadata against DOM XSS.
* **Exit Criteria:**
  * Users can log into Google Drive from the GUI, browse folders, select a `knowledge-graphs` directory, and explore its graphs in an isolated session.
  * Red-team security audit & automated isolation tests (`tests/test_security_isolation.py`, `tests/test_gdrive_auth.py`) verify zero cross-user data leakage across disk caches, SQLite connections, in-memory readers, ETags, `304` responses, `/reload`, `/raw`, `/archive`, and `/search`.

---

## 11. Explicit Non-Goals (Scope Guardrails for v2.0)
* [COMPLETED] **No write-back to `knowledge-graphs/`:** Cache writes stay strictly inside `knowgraph-app/.knowgraph_cache/` (including per-user isolated subdirectories under `.knowgraph_cache/users/`); the knowledge-graph database itself remains 100% read-only.
* [COMPLETED] **No external database daemon (Neo4j / Postgres):** Embedded WAL SQLite + pre-serialized slim JSON gives sub-millisecond reads with zero server operations.
* [COMPLETED] **No Node/npm build pipeline:** Plain ES modules + pinned CDN Cytoscape bundles keep `uv run knowgraph serve` a single-command Python workflow.

---

## 12. Cloud Deployment Readiness & Render Free Tier Setup (v2.0.1)

All phases and cloud-priming items have been audited, hardened, and optimized for **$0/month Render Free Tier** (`512 MB` RAM, `0.1 CPU`, ephemeral filesystem, 15-minute idle spin-down):

* [COMPLETED] **Render Free Tier Blueprint (`render.yaml`):**
  * Explicitly pins `plan: free` with **zero paid persistent disks** (`KNOWGRAPH_CACHE_DIR=/tmp/knowgraph_cache` uses the fast ephemeral container filesystem).
  * Enables `KNOWGRAPH_LAZY_BUILD=true` + `healthCheckPath: /healthz` so Render's port check passes immediately on spin-up while the AOT compiler populates `/tmp/knowgraph_cache` in the background (`/readyz` flips `503 -> 200` when warm).
  * Pins `KNOWGRAPH_PARALLEL_WORKERS=1`, `KNOWGRAPH_LAYOUT_ENGINE=igraph`, and `MALLOC_ARENA_MAX=2` to prevent multi-process RAM spikes on `512 MB` containers.
* [COMPLETED] **Runtime & Memory Optimizations (`v2.0.1`):**
  * **In-Memory Hot Artifact Cache (`CacheReader`):** Caches `manifest.json` and pre-compressed `.br`/`.gz` projections in bounded RAM keyed by `manifest.json` stat (`mtime_ns`, `size`) — cutting skeleton reads to **`8.7 µs` median (`103 Kops/s`)** with zero disk I/O per request.
  * **Concurrent Google Drive Cold Sync:** Parallelizes dirty Drive file downloads with `ThreadPoolExecutor(max_workers=4)` using per-thread `googleapiclient` instances.
  * **Slim Multi-Stage Non-Root `Dockerfile` + `.dockerignore`:** Runs as `knowgraph` (UID `10001`), strips unused `scipy`/`networkx` wheels, sets `PYTHONOPTIMIZE=1` & `MALLOC_ARENA_MAX=2`, honors `$PORT`, and exposes direct ASGI entrypoint `knowgraph_app.api.asgi:app`.
* [COMPLETED] **Headless Cloud Google Drive Auth & Security:**
  * `GDriveBackend` supports inline `KNOWGRAPH_GDRIVE_TOKEN_JSON`, `KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT` (file or inline JSON), read-only secret-mount safe token refresh, and Cloud ADC (`google.auth.default()`), with thread-local clients and atomic file-index swaps.
  * Optional `KNOWGRAPH_RELOAD_TOKEN` bearer/header auth on `POST /api/v1/reload`, configurable `KNOWGRAPH_CORS_ORIGINS`, and `KNOWGRAPH_HIDE_PATHS` redaction on `/api/v1/health` in production mode.
* [COMPLETED] **Cloud Blueprints Included:**
  * `render.yaml` (**Primary — Render Free Tier `$0/month`**)
  * `deploy/cloud-run.yaml` & `deploy/cloudbuild.yaml` (Google Cloud Run alternative)
  * `.env.example` & updated `docker-compose.yml`
* [COMPLETED] **Verification Snapshot:**
  * **Lint:** `uv run ruff check src tests` — `0` errors.
  * **Unit, API & Cloud Hardening Tests:** `24/24` passed (`uv run pytest -m "not benchmark"`).
  * **Per-Call Latency Benchmarks (`4/4` passed):**
    * Slim skeleton read (RAM hot cache): **`8.7 µs`** median (`103.3 Kops/s`, target `< 5 ms`)
    * SQLite indexed O(1) hydration (`edge_src`/`edge_dst` indexes): **`37.4 µs`** median (`24.0 Kops/s`, target `< 2 ms`)
    * SQLite FTS5 cross-graph search: **`62.0 µs`** median (`14.6 Kops/s`, target `< 2 ms`)
    * Warm cache hit (`os.scandir` + manifest diff): **`254.4 µs`** median (target `< 20 ms`)
  * **Live Browser E2E:** Verified all views (`Meta-Graph`, `Big Image`, `Subgraph`, `Table`, `Deltas`, `Audit`, `Schema`, `Archive`), Canonical/Folded toggle, lazy Inspector hydration, and Raw JSONL with `0` console/JS errors.

---

## 13. Next-Phase Recommendation (v3.0 — Not Yet Implemented): Rust Parallel Runtime (`knowgraph-rs`)

While the Python v2.0.1 engine already serves warm requests in microseconds, Render Free Tier imposes **15-minute idle spin-down**, **`0.1 CPU`**, and **`512 MB` RAM**. On cold spin-up, Python's interpreter + `FastAPI`/`Pydantic`/`numpy`/`igraph`/`google-api-python-client` imports dominate startup time (`~3–6 s`) and baseline RSS (`~140–220 MB`).

As the **next phase (v3.0)**, building an optional **parallel Rust deployment server (`rust/` -> `knowgraph-rs`)** that serves the exact same `/api/v1/*` contract and `src/knowgraph_app/static/` UI would deliver another **~50x–100x** improvement in cold-start, memory, and compute efficiency on Render Free Tier:

| Metric (Render Free Tier: `0.1 CPU`, `512 MB` RAM) | Python v2.0.1 (`FastAPI` + `uvicorn`) | Proposed Rust v3.0 (`axum` + `tokio`) | Expected Gain |
|---|---|---|---|
| **Cold Boot to Listening (`$PORT`)** | `~3,000–6,000 ms` (Python imports) | **`< 10 ms`** (native binary) | **~300x–500x faster** |
| **Baseline Memory (RSS)** | `~140–220 MB` | **`~12–25 MB`** | **~10x lower RAM** |
| **Docker Image Size** | `~260–320 MB` | **`~18–25 MB`** (stripped binary + `static/`) | **~12x smaller** |
| **AOT Cold Compile (Parse + Fold + Layouts + Audit)** | `~55–120 ms` | **`~1–4 ms`** | **~25x–50x faster** |
| **Google Drive Cold Sync** | `httplib2` + `ThreadPoolExecutor` | Native async HTTP/2 (`reqwest` + `rustls` + `JoinSet`) | **~3x–5x faster, zero OpenSSL/SDK bloat** |
| **Hot Serving & Concurrency** | GIL-bound Python + SQLite | Lock-free `ArcSwap<CompiledStore>` + zero-copy `Bytes` | **Zero lock contention, sub-10 µs** |

### Recommended v3.0 Rust Implementation Scope (Future Phase)
1. **Crate & Architecture (`rust/knowgraph-rs`):**
   - `axum` + `tokio` + `tower-http` + `arc-swap` + `serde_json` + `bytes` + `brotli` + `flate2` + `reqwest` (`rustls-tls`, `http2`) + `jsonwebtoken` (RS256 service account auth).
   - Keep `src/knowgraph_app/` (Python) intact for local CLI/dev/pytest while offering `Dockerfile.render` targeting `knowgraph-rs` for zero-cost cloud hosting.
2. **In-Memory Lock-Free `CompiledStore`:**
   - Replace ephemeral SQLite disk I/O with an immutable `Arc<CompiledStore>` swapped atomically via `ArcSwap` on `/api/v1/reload`.
   - Hold pre-compressed `PrecompressedBytes { raw, gz, br }`, O(1) `HashMap` record & incident-edge tables, and a compact in-memory tokenized inverted index directly in RAM (`< 15 MB` total for typical KG repositories).
3. **Full Parity & Contract Tests:**
   - Port deterministic Section 6 delta fold, Section 7 hygiene audit, `force`/`hierarchical`/`concentric`/`overview` layouts, and all 17 `/api/v1/*` endpoints.
   - Run the existing Python `tests/test_api.py` and browser E2E suite against the Rust server to guarantee 100% behavioral parity before switching `render.yaml` to `Dockerfile.render`.


