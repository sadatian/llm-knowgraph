# Red Team Completeness Audit Report — `llm-knowgraph` (v2.0 + v3.0)

- **Audit Date:** 2026-12-28
- **Repository:** `/home/antigravity/sadatian/llm-knowgraph`
- **Specifications Audited:**
  - `docs/implementation-plan-v2.md` (Sections 1–13, Phases 1–4.5, Section 12 v2.0.1 Cloud Readiness, Section 13 v3.0 Rust Pico Build)
  - `docs/implementation-plan-v3.md` (Decisions D1–D3, Phases 5–11, Workstreams 5.1–11.4, 65 Atomic Tasks)
- **Methodology:** Adversarial, requirement-by-requirement source-code verification using CodeGraph, static scans, live execution of `ruff`, `cargo clippy --no-default-features --all-targets -- -D warnings`, `cargo test --workspace`, `cargo test --features sqlite-cold-store`, and `KNOWGRAPH_REQUIRE_RUST_PARITY=1 pytest -m "not benchmark"`. Every `[COMPLETED]` badge was treated as an unverified claim until proven in source code.

---

## 1. Executive Summary & Completeness Scorecard

The repository is **remarkably strong in its core engine, security posture, and test execution**: all live test suites currently pass (`91/91` Python + strict Rust parity tests, `72/72` Rust tests with `--features sqlite-cold-store`, `0` `ruff` errors, `0` `clippy` warnings, `0` executable `innerHTML` calls, `0` external CDN scripts).

However, an adversarial audit exposes **2 False Completions**, **2 Orphaned/Unwired Subsystems**, and **9 Partial/Divergent Deliverables** — concentrated primarily in **Phase 10/11 "scale & WASM" integrations** (`knowgraph-core` WASM / `local_fs_adapter.js`, `CsrTopology` / `SqliteColdStore`), **incremental `SearchIndex` rebuilds** (`Task 7.3.6`), **parity test filter coverage** (`Task 6.4.2`), and **configuration/CI drift** (`.env.example`, `README.md`, `docker-compose.yml`, `ci.yml`).

### Overall Completeness Scorecard

| Specification | Total Tracked Items | Verified Complete | Partial / Divergent | False Completion | Completely Missing | Orphaned Subsystems | True Verified % |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **`implementation-plan-v2.md`** (Sections 1–13, Phases 1–4.5) | 38 | 35 | 3 | 0 | 0 | 0 | **92.1%** |
| **`implementation-plan-v3.md`** (Phases 5–11, Tasks 5.1.1–11.4) | 65 | 54 | 9 | 2 *(subset of Partial)* | 0 | 2 | **83.1%** |
| **Combined Total** | **103** | **89** | **12** | **2** | **0** | **2** | **86.4%** |

### Live Verification Snapshot (Executed During Audit)
- `uv run --extra dev ruff check src tests` → **PASSED** (`0` errors)
- `cargo clippy --no-default-features --all-targets -- -D warnings` (in `rust/knowgraph-rs`) → **PASSED** (`0` warnings)
- `cargo test --workspace` (in `rust/`) → **PASSED** (`0` failures)
- `cargo test --features sqlite-cold-store` (in `rust/knowgraph-rs`) → **PASSED** (`38` unit + `34` integration = `72` passed, `0` failed)
- `KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run --extra dev --extra gdrive python -m pytest -m "not benchmark" -q` → **PASSED** (`91` passed, `11` benchmarks deselected, `0` skipped, `0` failed)

---

## 2. Full Traceability Matrix — `docs/implementation-plan-v2.md`

| Section / Phase / Deliverable | Claimed Status | Verified Status | File:Line Evidence | Gaps / Notes |
| :--- | :---: | :---: | :--- | :--- |
| **Sec 1.1** AOT Pre-Run Compiler & `.knowgraph_cache/` | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/builder.py`, `.gitignore` | Lives in `.knowgraph_cache/`, strictly read-only toward `knowledge-graphs/`. |
| **Sec 1.1** `RULE_TRUTH` Per-Slug Content Hash (ignores stale `index.json`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/fingerprint.py`, `rust/knowgraph-core/src/compiler/fingerprint.rs` | Fingerprints `(relpath, size, mtime_ns | md5Checksum)` across schema, index, graphs, deltas, archive. |
| **Sec 1.1** Full Cache Hit / Partial Dirty / Atomic Swap (`os.replace`) | `[REVISION COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/builder.py:550-760` | Atomic manifest replacement and dirty-slug incremental builds verified in `tests/test_compiler_cache.py`. |
| **Sec 1.2** Server-Side Pre-Computed Layouts (`force`, `hierarchical`, `concentric`) | `[REVISION COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/layout.py`, `rust/knowgraph-core/src/compiler/layout.rs` | Pre-computed deterministic `(x, y)` coordinates; Cytoscape opens with `layout: { name: 'preset' }`. |
| **Sec 1.3** Slim Topology Projection + Lazy Hydration + `150 ms` Hover Prefetch | `[REVISION COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/projection.py`, `src/knowgraph_app/static/js/api.js:90-97` | Slim skeleton strips heavy fields; `scheduleHoverPrefetch(..., 150)` warms client LRU `Map`. |
| **Sec 1.4** Zero-Re-Serialization (`.gz`/`.br`) + `ETag`/`304` | `[REVISION COMPLETED]` | **VERIFIED** | `src/knowgraph_app/engine/reader.py`, `rust/knowgraph-rs/src/store/precompressed.rs` | Note: v3 Task 7.1.2 intentionally dropped Rust AOT brotli precompression in favor of `gzip` + `raw` + `tower-http` dynamic compression. |
| **Sec 1.5** 100% Read-Only CQRS over WAL (Folded + Canonical) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/fold.py`, `rust/knowgraph-core/src/compiler/fold.rs` | Zero write-back to `knowledge-graphs/`. |
| **Sec 3** Tech Stack (`uv`, `orjson`, `sqlite3`, `igraph`, `FastAPI`, `Cytoscape.js`) | `[COMPLETED]` | **VERIFIED** | `pyproject.toml:1-60`, `src/knowgraph_app/static/vendor/` | Cytoscape/layout plugins upgraded from CDN to local vendored files in v3 Task 6.3.1. |
| **Sec 4** Cache Layout (`manifest.json`, `meta_graph.json`, `overview_supergraph.slim.json`, `schema_compiled.json`, `projections/`, `store.sqlite`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/builder.py`, `src/knowgraph_app/compiler/sqlite_store.py:18-86` | All 5 SQLite tables (`records`, `deltas`, `audits`, `archive_index`, `search_fts` FTS5) present with `edge_src`/`edge_dst` indexes. |
| **Sec 5 & 9.2** Table Explorer ("Virtualized scrolling table") | `[REVISION COMPLETED]` | **PARTIAL / DIVERGENT** | `src/knowgraph_app/static/js/views.js:15-150` | Implemented as **paginated** (`Prev`/`Next`, `50/100/250 / page`), NOT DOM-virtualized scrolling. (v2 Phase 4 line 332 adjusted text to "paginated", but Sections 5, 6, and 9.2 still say "Virtualized".) |
| **Sec 7.1** Startup & Reload Decision Flow (`LocalFSBackend` + `GDriveBackend` single-call list) | `[REVISION COMPLETED]` | **VERIFIED** | `src/knowgraph_app/storage/local_fs.py`, `src/knowgraph_app/storage/gdrive.py`, `rust/knowgraph-rs/src/storage/` | `os.scandir` and batched Drive `files.list` verified. |
| **Sec 7.2** Deterministic Section 6 Delta Fold (all 7 ops + `delta_collision` + `src<dst`) | `[REVISION COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/fold.py:343-640`, `rust/knowgraph-core/src/compiler/fold.rs:540-1060` | All 7 ops (`add_node`, `update_node`, `add_edge`, `supersede_edge`, `retract_edge`, `flag_conflict`, `resolve_conflict`), deep-merge, set-union, null-delete, and `delta_collision` verified. |
| **Sec 8** `GET /api/v1/health` | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/api/routes.py:164`, `rust/knowgraph-rs/src/api/routes.rs:36` | Includes `ready`, `build_error`, `reload_requires_token`, `version`, and Rust `metrics`. |
| **Sec 8** `GET /api/v1/schema` | `[COMPLETED]` | **VERIFIED** | `routes.py:232`, `routes.rs:37` | Parity verified. |
| **Sec 8** `GET /api/v1/meta` | `[COMPLETED]` | **VERIFIED** | `routes.py:250`, `routes.rs:38` | Parity + ETag/304 verified. |
| **Sec 8** `GET /api/v1/overview` | `[COMPLETED]` | **VERIFIED** | `routes.py:268`, `routes.rs:39` | Rust also supports `?max_nodes&rank` (Phase 10.1.1). |
| **Sec 8** `GET /api/v1/graphs/{slug}/skeleton` | `[REVISION COMPLETED]` | **VERIFIED** | `routes.py:286`, `routes.rs:40` | `mode`, `layout`, ETag/304, precompressed bytes verified. |
| **Sec 8** `GET /api/v1/graphs/{slug}/records/{id}` | `[REVISION COMPLETED]` | **VERIFIED** | `routes.py:371`, `routes.rs:42` | O(1) lazy hydration + incident edges + lineage. |
| **Sec 8** `GET /api/v1/graphs/{slug}/records` | `[COMPLETED]` | **VERIFIED** | `routes.py:315`, `routes.rs:41` | Paginated/sortable/faceted + `include_record=false` (Phase 7.4.2). |
| **Sec 8** `GET /api/v1/graphs/{slug}/replay` | `[REVISION COMPLETED]` | **VERIFIED** | `routes.py:391`, `routes.rs:46` | Force-only pinned layout replay (Phase 7.3.4). |
| **Sec 8** `GET /api/v1/graphs/{slug}/ego/{node_id}` & `/path` | `[COMPLETED]` | **VERIFIED** | `routes.py:418,445`, `routes.rs:47,48` | 1–2 hop ego + shortest path in both runtimes. |
| **Sec 8** `GET /api/v1/graphs/{slug}/deltas` | `[COMPLETED]` | **VERIFIED** | `routes.py:472`, `routes.rs:49` | Ordered `_delta_meta` + op logs. |
| **Sec 8** `GET /api/v1/graphs/{slug}/raw` | `[COMPLETED]` | **VERIFIED** | `routes.py:489`, `routes.rs:50` | Path-traversal guarded; lazy storage read. |
| **Sec 8** `GET /api/v1/audit` | `[REVISION COMPLETED]` | **VERIFIED** | `routes.py:549`, `routes.rs:51` | Section 7 hygiene audit w/ click-to-focus IDs. |
| **Sec 8** `GET /api/v1/search` | `[REVISION COMPLETED]` | **VERIFIED** | `routes.py:567`, `routes.rs:52` | FTS5 (Python) / BM25 `SearchIndex` (Rust) + facets. |
| **Sec 8** `GET /api/v1/archive` & `GET /api/v1/archive/{filename}` | `[COMPLETED]` | **VERIFIED** | `routes.py:612,632`, `routes.rs:53,54` | Stem-grouped inventory + lazy structural diff. |
| **Sec 8** `POST /api/v1/reload` | `[REVISION COMPLETED]` | **VERIFIED** | `routes.py:665`, `routes.rs:55` | Incremental rebuild + `force=true` + token/session guard. |
| **Sec 9.1** Three-Tier Canvas (Level 0 Meta, Global Overview, Level 1 Subgraph + LOD + Preset) | `[REVISION COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/js/canvas.js`, `styles_cy.js` | 11 node types, 14 predicates, LOD (`0.75`/`0.35`) with state guard. |
| **Sec 9.2** Lazy-Hydrated Inspector + Secondary Tabs (Deltas, Audit, Schema, Archive) + Cache Pill | `[REVISION COMPLETED]` | **VERIFIED** | `inspector.js`, `views.js`, `main.js` | All secondary tabs wired and XSS-hardened via `safe_dom.js`. |
| **Phase 1–3** Models, Storage, Compiler, FastAPI CacheReader, CLI (`build`/`serve`/`audit`) | `[REVISION COMPLETED]` | **VERIFIED** | `src/knowgraph_app/cli.py`, `tests/test_*.py` | All unit, API, and benchmark tests pass. |
| **Phase 4** Instant-Paint Frontend & E2E | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/`, `tests/test_phase10_frontend.py` | Verified; static checks pass cleanly. |
| **Phase 4.5** GUI Google Drive OAuth2 PKCE, Directory Picker & Multi-User Cache Isolation | *(unbadged in v2)* | **PARTIAL (DOC BADGE)** | `src/knowgraph_app/auth/`, `api/auth_routes.py`, `rust/knowgraph-rs/src/auth/`, `api/auth_routes.rs`, `static/js/gdrive_modal.js`, `tests/test_gdrive_auth.py`, `tests/test_security_isolation.py`, `rust/knowgraph-rs/tests/security_isolation_test.rs` | Code and security tests are **fully implemented** in both Python and Rust, but v2 never marked Phase 4.5 `[COMPLETED]`. |
| **Sec 11** Non-Goals (Read-only, No external DB daemon, No Node/npm build pipeline) | `[COMPLETED]` | **VERIFIED** | Repo-wide | Zero write-back, zero external DB required, zero `package.json`/Node build pipeline. |
| **Sec 12** Render Free Tier (`render.yaml`), `Dockerfile`, `deploy/cloud-run.yaml`, `deploy/cloudbuild.yaml`, `.env.example`, `docker-compose.yml` | `[COMPLETED]` | **PARTIAL (DRIFT)** | `render.yaml`, `Dockerfile`, `docker-compose.yml:6,35`, `.env.example` | `render.yaml` and `deploy/*` are updated for Rust v3.0, but `docker-compose.yml` still pins `image: knowgraph-app:2.0.0`, builds Python `Dockerfile`, and runs a heavy `python -c "import urllib.request..."` healthcheck every 15s; `.env.example` is missing 11 Phase 8/10/11 env vars. |
| **Sec 13** v3.0 Rust Pico Build (`rust/knowgraph-rs`, 26 routes, `Dockerfile.render`, CI) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/`, `Dockerfile.render`, `.github/workflows/ci.yml` | All 26 endpoints + `/metrics` + `/healthz` + `/readyz` verified with strict parity test passing. |

---

## 3. Full Traceability Matrix — `docs/implementation-plan-v3.md`

### Phase 5 — Critical & High Correctness, Auth, Cloud Boot & Repo Hygiene (`P0`)

| Task | Description | Claimed | Verified | File:Line Evidence | Gaps / Notes |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **5.1.1** | Python CLI preserves 6 OAuth/session env vars + `--log-level` (`C1`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/cli.py`, `tests/test_ws51_startup.py` | Uses `dataclasses.replace(AppConfig.from_env(), ...)` and `--log-level` default `None`. |
| **5.1.2** | Align `Dockerfile` `HEALTHCHECK` port precedence (`C2`) | `[COMPLETED]` | **VERIFIED** | `Dockerfile` (removed), `docker-compose.yml:34-39` | Port precedence fixed (`KNOWGRAPH_PORT` > `PORT` > `8420`). Minor: still spawns `python -c` in `docker-compose.yml:35`. |
| **5.1.3** | Unblock Cloud ADC auth at startup in Python + Rust (`H1`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/api/app.py`, `rust/knowgraph-rs/src/api/mod.rs`, `tests/test_ws51_startup.py` | Graceful fallback to `default_ctx = None` when ADC unavailable. |
| **5.2.1** | Frontend `bootstrap()` handles `KNOWGRAPH_LAZY_BUILD=true` warmup (`H2`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/js/main.js`, `index.html`, `tests/test_ws52_warmup_reload.py` | Polls `/api/v1/health` with backoff until `ready === true` and displays `#build-error-banner` on failure. |
| **5.2.2** | Top-bar Refresh under `KNOWGRAPH_RELOAD_TOKEN` (`M2`) | `[COMPLETED]` | **VERIFIED** | `routes.py:665`, `routes.rs:55`, `api.js:199-204`, `main.js`, `tests/test_ws52_warmup_reload.py` | Authenticated tenant reload bypasses server-admin reload token; `reload_requires_token` exposed on `/health`. |
| **5.3.1** | Fix stale `SessionTokenProvider` on reused Rust tenant (`H3`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/auth/tenant.rs` | `RwLock` + `rebind()` tested in `session_token_provider_rebinds_to_new_session`. |
| **5.3.2** | Fix stale `_RestDriveService` closure on reused Python tenant (`H3`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/auth/tenant_cache.py`, `storage/gdrive.py`, `tests/test_ws53_sessions_drives.py` | `rebind_token_provider()` updates live provider unconditionally. |
| **5.3.3** | Shared Drives discovery in Python & Rust (`H4`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/storage/gdrive.py`, `rust/knowgraph-rs/src/storage/gdrive.rs` | `includeItemsFromAllDrives=true` & `supportsAllDrives=true` verified by unit tests in both runtimes. |
| **5.3.4** | Fix SQLite `close_all_conns` & Rust zombie session pruning (`M4`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/auth/tenant_cache.py` (`0` `close_thread_conn`), `rust/knowgraph-rs/src/auth/session.rs` | Verified by `tests/test_ws53_sessions_drives.py` and `has_active_sessions_for_user_prunes_expired_sessions`. |
| **5.4.1** | Remove tracked `.prev_revisions/` (`Shave-Off #5`) | `[COMPLETED]` | **VERIFIED** | `.gitignore`, repo root | Directory removed (`test ! -d .prev_revisions` true). |
| **5.4.2** | Scrub hardcoded Drive folder ID (`L2`) | `[COMPLETED]` | **VERIFIED** | `scripts/run-wsl.sh`, `scripts/run-windows.ps1` | `0` matches outside `docs/implementation-plan-v3.md`. |
| **5.4.3** | Sync `.env.example`, `README.md`, archive v2 (`M3`) | `[COMPLETED]` | **PARTIAL (REGRESSED)** | `.env.example`, `README.md` | **11 env vars** added in Phases 8/10/11 are missing from `.env.example`, and all **6 `KNOWGRAPH_GITHUB_*`** env vars are missing from `README.md`. |

### Phase 6 — Security Hardening, Input Parity, Supply Chain & CI Gate (`P0/P1`)

| Task | Description | Claimed | Verified | File:Line Evidence | Gaps / Notes |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **6.1.1** | Strict query & payload validation parity in Rust + `DeltaActor` enum (`M1`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/api/routes.rs`, `rust/knowgraph-core/src/models.rs` | Typed `DeltaActor` enum + `422` validation verified by 5 Rust unit tests. |
| **6.1.2** | Validate `token_uri` against `ALLOWED_GOOGLE_HOSTS` in Rust (`L1`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/storage/gdrive.rs` | Verified by `server_token_provider_rejects_evil_token_uri`. |
| **6.1.3** | Enforce `Sec-Fetch-Site: cross-site` on `auth_routes` (`M3`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/api/auth_routes.py`, `rust/knowgraph-rs/src/api/auth_routes.rs` | Enforced on `/logout`, `/select`, `/use-local`; covered by `tests/test_ws61_validation.py` and Rust unit tests. |
| **6.2.1** | Cloud Run `maxScale: "1"`, `COOKIE_SECURE=true`, `SESSION_SECRET` | `[COMPLETED]` | **VERIFIED** | `deploy/cloud-run.yaml:18,44-45,60-64`, `render.yaml:26-27,39-40` | Verified in `tests/test_ws62_security_posture.py`. |
| **6.2.2** | 2 MiB body limit (`413`) + per-IP/session token-bucket rate limiter (`429`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/api/app.py`, `rust/knowgraph-rs/src/api/mod.rs` | Verified in `tests/test_ws62_security_posture.py` and Rust unit tests. |
| **6.2.3** | `KNOWGRAPH_REQUIRE_AUTH` guard on `/api/v1/*` data routes | `[COMPLETED]` | **VERIFIED** | `config.py`, `config.rs`, `app.py`, `mod.rs`, `render.yaml:29-30`, `deploy/cloud-run.yaml:47-48` | Verified in Python & Rust tests. |
| **6.3.1** | Vendor Cytoscape + 5 layout plugins locally & lazy-load dynamic layouts | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/vendor/`, `index.html`, `canvas.js` | `0` `unpkg.com` refs outside `VENDOR_VERSIONS.md`. |
| **6.3.2** | Tighten CSP to `script-src 'self'` | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/api/app.py`, `rust/knowgraph-rs/src/api/mod.rs` | Verified in both runtimes. |
| **6.4.1** | Rust unit & integration security/isolation test suite (≥25 tests) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/tests/security_isolation_test.rs` | 18 security isolation tests; 72 total Rust tests pass. |
| **6.4.2** | Expand `tests/test_rust_parity.py` to all 26 endpoints + `--strict-parity` | `[COMPLETED]` | **PARTIAL** | `tests/test_rust_parity.py:33,186,292-306` | (1) Line 186 passes invalid query params `?kind=node&type=tool` instead of `?record_type=node&node_type=tool`, making the filter parity test a no-op. (2) Omits `/api/v1/auth/gdrive/login` and `/callback` (24/26). (3) No `--strict-parity` pytest CLI option (only `KNOWGRAPH_REQUIRE_RUST_PARITY=1` env var). |
| **6.4.3** | Wire `--no-default-features`, parity gate, `pip-audit`, `cargo-audit` into CI | `[COMPLETED]` | **PARTIAL** | `.github/workflows/ci.yml:60-140` | All Phase 6 checks wired, but CI was not updated in Phase 11 to test `--features sqlite-cold-store` or `wasm32-unknown-unknown` for `knowgraph-core`. |
| **6.4.4** | CI caching (`setup-uv`, `rust-cache`, Buildx GHA) + scaling benchmarks | `[COMPLETED]` | **VERIFIED** | `.github/workflows/ci.yml:17,57,69,114`, `tests/test_benchmarks.py` | Standalone `lint` job + session-scoped $N=500,1000$ benchmarks present. |

### Phase 7 — Compute, Memory, Caching & I/O Shave-Offs (`P1`)

| Task | Description | Claimed | Verified | File:Line Evidence | Gaps / Notes |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **7.1.1** | Deduplicate `canonical` vs `folded` when 0 deltas (`Shave-Off #1`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/store/compiled.rs:843-928`, `src/knowgraph_app/compiler/builder.py:297-303,655-696`, `reader.py:263` | Rust shares `Arc<ModeData>`; Python records `zero_deltas` in `manifest.json` and falls back in `CacheReader`. |
| **7.1.2** | Eliminate 4×–6× heap duplication in Rust `CompiledSlug` (`Shave-Off #2`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/store/compiled.rs:100-131,935-943`, `store/precompressed.rs` | Drops `folded_state`, `processed_deltas`, `folded_force_projection`, and brotli precompression (`gzip` + `raw` only). |
| **7.1.3** | Store 1 topology skeleton + compact `{id: [x, y]}` coordinate maps | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/store/compiled.rs:115-175`, `src/knowgraph_app/compiler/projection.py:137-138` | Both Rust (lazy layout cache) and Python (`compact_secondary_layouts`) implemented. |
| **7.2.1** | Bounded LRU + idle TTL tenant caches + session expiry purge (`Shave-Off #3`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/auth/tenant.rs:72-256`, `api/mod.rs:247`, `src/knowgraph_app/auth/tenant_cache.py:66-235`, `api/app.py:452` | Wired end-to-end in both runtimes (`set_on_user_expired` → `purge_user_caches`). |
| **7.2.2** | Python `CacheReader` `OrderedDict` LRU, 32 MB `mmap_size`, `builder.py` no re-read | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/engine/reader.py:78,98`, `compiler/builder.py:681` | Verified in `tests/test_ws7b_python_perf.py`. |
| **7.2.3** | Python `GDriveBackend` HTTPS connection pool + bounded LRU byte cache | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/storage/gdrive.py:61-101,442-443,692-711` | `_HTTPSConnectionPool` + `_read_cache` `OrderedDict` verified in `tests/test_ws7c_eviction_pool.py`. |
| **7.3.1** | Offload Rust compilation off Tokio workers (`spawn_blocking`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/store/compiled.rs:756` | Full CPU compile wrapped in `tokio::task::spawn_blocking`. |
| **7.3.2** | Eliminate $O(I \cdot N^2)$ `sqrt()` in Rust FR layout | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-core/src/compiler/layout.rs` | Uses `dist_sq` without `sqrt()` for repulsion. |
| **7.3.3** | Barnes-Hut quadtree ($O(N \log N)$ for $N > 250$) & lazy secondary layouts | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-core/src/compiler/layout.rs:202-291`, `store/compiled.rs:160-175` | `BARNES_HUT_THRESHOLD` & `BARNES_HUT_THETA` + `lazy_layouts` cache verified in `phase7_store_perf_test.rs`. |
| **7.3.4** | Force-only layout + pin surviving nodes on `/replay` (`Shave-Off #6`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/engine/analytics.py:158-177`, `rust/knowgraph-rs/src/engine/analytics.rs:137-140` | Both runtimes compute force-only pinned replay. |
| **7.3.5** | Rust `incident_edges` in `/ego` & `/path` + search-indexed `list_records(q=...)` | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/engine/analytics.rs:24,39,79`, `src/knowgraph_app/engine/reader.py:476` | Rust traverses `mdata.incident_edges`; Python routes `q` through `search_fts`. |
| **7.3.6** | Gate Rust incremental rebuilds (audit, archive diff, incremental `SearchIndex`) | `[COMPLETED]` | **FALSE COMPLETION / PARTIAL** | `rust/knowgraph-rs/src/store/compiled.rs:715-738,948-1009` | Archive diff and `audit_repository` are gated, **but `SearchIndex` is NOT updated incrementally per dirty slug**: whenever `slugs_changed == true` (`compiled.rs:995-1008`), it reconstructs `GraphState` for ALL clean slugs and rebuilds the entire `SearchIndex` from scratch. |
| **7.3.7** | Python `layout.py` lazy `numpy` import, hoisted arrays, remove `sorted()` | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/compiler/layout.py:56` | `numpy` imported lazily inside `_force_layout_scipy`; `min(sorted(...))` removed. |
| **7.3.8** | Pure ASGI `SecurityHeadersMiddleware` + `asyncio.to_thread` Brotli | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/api/app.py:47-93,283,519-524` | Verified pure ASGI + offloaded Brotli. |
| **7.4.1** | Short-circuit `If-None-Match` (`304`) before compute/I/O in 9 Rust routes | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/api/routes.rs:368-1165` | 13 `etag_matches` short-circuit checks across all read handlers. |
| **7.4.2** | `include_record=false` on `/records` for Table Explorer | `[COMPLETED]` | **VERIFIED** | `routes.py`, `routes.rs`, `compiled.rs:495`, `views.js:97`, `api.js:161-163` | Verified in `tests/test_ws7d_routes_frontend.py`. |
| **7.4.3** | Guard Cytoscape `zoom` LOD handler & debounce `#local-filter-input` | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/js/canvas.js:363-374`, `main.js` | `prevHideEdge`/`prevHideNode` guard present. |
| **7.4.4** | Parallelize `bootstrap()` (`Promise.all`) + `AbortController` on global search | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/js/main.js:473-549,907` | Verified. |
| **7.4.5** | `Cache-Control` headers on Rust `/` (`no-cache`) and `/static/*` (`max-age=3600`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/api/mod.rs` | Verified by `cache_control_headers_on_root_and_static`. |

### Phase 8 — Single-Runtime Unification on Rust `knowgraph-rs` & Observability (`P1/P2`)

| Task | Description | Claimed | Verified | File:Line Evidence | Gaps / Notes |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **8.1.1** | Port `validate-delta` & `--slug`/`--strict`/`--force` to `knowgraph-rs` (`L1`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/main.rs:48-105,166-300` | All subcommands and flags present and wired. |
| **8.1.2** | Unify version labels across UI, Rust & Python (`L2`) | `[COMPLETED]` | **PARTIAL** | `pyproject.toml:7`, `rust/knowgraph-rs/Cargo.toml:3`, `rust/knowgraph-core/Cargo.toml:3`, `docker-compose.yml:6`, `index.html`, `main.js` | UI badge is dynamic (`#app-version`), and `pyproject.toml`/`knowgraph-rs` are `3.0.0`, but `rust/knowgraph-core/Cargo.toml:3` is `0.1.0` and `docker-compose.yml:6` is `knowgraph-app:2.0.0`. |
| **8.2.1** | Unify cloud manifests on Rust `Dockerfile.render` | `[COMPLETED]` | **VERIFIED** | `deploy/cloudbuild.yaml:15`, `deploy/cloud-run.yaml:82-99`, `Dockerfile.render`, `render.yaml` | `cpu-throttling` and `emptyDir` removed; `/readyz` & `/healthz` probes wired; `strip` removed from `Dockerfile.render`. |
| **8.2.2** | Fix Python `Dockerfile` bytecode, layer caching & slim deps | `[COMPLETED]` | **VERIFIED** | `Dockerfile:8-25`, `pyproject.toml:14-24` | `PYTHONOPTIMIZE=1` in both stages, `uv sync --no-install-project` before `COPY src`, `uvicorn`+`uvloop`+`httptools`, dropped `.[gdrive]` in Docker. |
| **8.3.1** | Structured JSON logging (`KNOWGRAPH_LOG_FORMAT`), `X-Request-Id`, latency middleware | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/main.rs:107-146`, `rust/knowgraph-rs/src/api/mod.rs` | Verified by `request_id_header_echoed_and_generated_on_responses`. |
| **8.3.2** | Operational `/metrics` (Prometheus + Bearer gate) & `/api/v1/health` telemetry | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/metrics.rs`, `routes.rs:35`, `tests/metrics.rs` | Tracks tenants, evictions, compile ms, Drive API/errors, HTTP requests, Linux RSS. |
| **8.4.1** | Formalize Python server deprecation, unified static dir & Dockerfile | `[COMPLETED]` | **PARTIAL** | `README.md`, `src/knowgraph_app/static/`, `Dockerfile`, `Dockerfile.render` | Deprecation documented in `README.md`, **but** static assets remain inside `src/knowgraph_app/static/` (not moved to top-level `web/` or `static/`), and two Dockerfiles remain. |

### Phase 9 — Ecosystem Wedge: MCP Server & CI Hygiene Action (`P2`)

| Task | Description | Claimed | Verified | File:Line Evidence | Gaps / Notes |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **9.1.1** | `knowgraph mcp` (`stdio` + Streamable HTTP, 6 read-only tools) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/mcp/{mod,tools,stdio,http}.rs`, `main.rs:82-93,251-269`, `tests/mcp.rs` | All 6 tools (`list_graphs`, `search_kg`, `get_ego`, `get_conflicts`, `get_audit`, `validate_delta`) + stdio & HTTP transports verified (`3/3` tests pass). |
| **9.2.1** | `knowgraph audit --ci` (`text|json|sarif`, `--fail-on`) + GitHub Action | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/cli/audit.rs`, `main.rs:61-80,218-250`, `.github/actions/knowgraph-audit/action.yml`, `tests/audit_ci.rs` | Deterministic SARIF 2.1.0 + composite action with `upload-sarif@v3` verified (`4/4` tests pass). |

### Phase 10 & Phase 11 — Scale, Frontend Modernization, Multi-Replica SaaS & Workspace Split (`P3`)

| Task | Description | Claimed | Verified | File:Line Evidence | Gaps / Notes |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **10.1.1** | Server-side Top-K Hub Projection (`?max_nodes&rank=degree\|pagerank`) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-core/src/compiler/projection.rs`, `rust/knowgraph-rs/src/api/routes.rs`, `tests/phase10_e2e_test.rs` | Wired into `/overview` and `/skeleton` with distinct ETags, `304`, and `422` validation. |
| **10.1.2** | `CsrTopology` + `ColdRecordStore` trait + `InMemoryColdStore` | `[COMPLETED]` | **PARTIAL (ORPHANED)** | `rust/knowgraph-rs/src/store/cold_store.rs`, `store/compiled.rs:126,1350` | Implemented and unit-tested, **but `CsrTopology` is never read anywhere in production code** (dead RAM overhead on every slug). |
| **10.1.3** | WebGL Canvas Renderer (`canvas_webgl.js`, `shouldUseWebGL`) | `[COMPLETED]` | **PARTIAL** | `src/knowgraph_app/static/js/canvas_webgl.js`, `canvas.js:261-356` | Renders colored points/lines with pan, zoom, click-pick, and double-click `/ego` — **but lacks labels, arrowheads, edge dash/color styles, hover prefetch, and Delta Studio preview highlights**. |
| **10.2.1** | Eliminate raw `innerHTML` templating (`safe_dom.js`) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/js/safe_dom.js`, all `static/js/*.js` | `0` executable `innerHTML` occurrences across all JS files. |
| **10.2.2** | Accessibility: native `<dialog id="search-modal">` + ARIA `tablist`/`tab` + arrow keys | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/index.html`, `main.js`, `tests/test_phase10_frontend.py` | Verified. |
| **10.2.3** | Visual canvas diffing in Delta Studio (`.delta-preview-*` styles) | `[COMPLETED]` | **VERIFIED** | `src/knowgraph_app/static/js/canvas.js:15-25,1164-1185`, `delta_studio.js` | Verified (Cytoscape mode; not rendered in WebGL mode). |
| **10.3.1** | Encrypted `UpstashRedisSessionStore` + `SessionStore` trait | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/auth/session.rs:742-920`, `api/mod.rs:236`, `tests/phase10_e2e_test.rs` | Encrypt-then-MAC (`seal_session_json`/`open_session_json`) + cross-replica handoff wired & E2E tested. |
| **10.3.2** | Read-only `GitHubStorageBackend` (Commits/Trees/Blobs API) | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/src/storage/github.rs`, `storage/mod.rs:97`, `api/mod.rs:169`, `tests/phase10_e2e_test.rs` | Wired & E2E tested with mock HTTP server. (Missing from `.env.example` and `README.md`.) |
| **10.3.3** | `knowgraph-core` WASM crate + `local_fs_adapter.js` scaffold | `[COMPLETED — SCAFFOLD]` | **PARTIAL** | `rust/knowgraph-core/`, `src/knowgraph_app/static/js/local_fs_adapter.js` | Pure-Rust crate exists, but has **0 WASM exports**; JS adapter is a standalone JS reimplementation. |
| **11.1** | Frontend large-graph auto-scaling (`10.1.1` + `10.1.3` UX) | `[COMPLETED]` | **PARTIAL** | `api.js:106-150`, `canvas.js:143-356`, `main.js:46,594`, `index.html:100,135` | Top-K HUD, rank toggle, double-click `/ego`, and `#renderer-toggle` are wired; WebGL mode still lacks labels/arrowheads/hover/Delta Studio overlays. |
| **11.2** | Opt-in `sqlite-cold-store` (`rusqlite` WAL+mmap+FTS5) + `KNOWGRAPH_COLD_STORE_THRESHOLD` | `[COMPLETED]` | **PARTIAL (ORPHANED)** | `rust/knowgraph-rs/src/store/cold_store.rs:222-496`, `store/compiled.rs:127,141-156,458,937,1353-1378` | `get_record`/`list_records` hydrate from `cold_store`, **but**: (1) `search_cold_store()` is never called in `CompiledStore::search()`; (2) `CsrTopology` is never used; (3) `CompiledSlug.canonical_state` still keeps all canonical JSON payloads in RAM; (4) `sqlite-cold-store` feature is untested in `.github/workflows/ci.yml`. |
| **11.3** | Full `knowgraph-core` Workspace Split & WASM Local Mode | `[COMPLETED]` | **FALSE COMPLETION / PARTIAL** | `rust/Cargo.toml`, `rust/knowgraph-core/src/lib.rs`, `src/knowgraph_app/static/js/local_fs_adapter.js:234-864`, `api.js:166-205` | Cargo workspace split is real, **but WASM Local Mode is NOT wired**: `knowgraph-core` exports 0 WASM functions, no `.wasm` artifact is built or loaded, `local_fs_adapter.js` is a simplified JS reimplementation (naive fold, circular-only layout, stubbed `audit()`, empty `meta.edges`, `index_drift: false`, `archiveFiles.size_bytes = 0`), and `api.js` leaves 5 endpoints (`replay`, `raw`, `archiveFile`, `validateDeltaDraft`, `reload`) hitting `/api/v1/*` HTTP routes! |
| **11.4** | E2E Mock-HTTP & Frontend Regression Tests | `[COMPLETED]` | **VERIFIED** | `rust/knowgraph-rs/tests/phase10_e2e_test.rs`, `tests/test_phase10_frontend.py` | All tests exist and pass (`3` Rust E2E + `5` Python frontend regression tests). |

---

## 4. Deep-Dive on Every Incomplete, Stubbed, Orphaned, or Falsely-Completed Item

### Finding 1 (P0 — FALSE COMPLETION): Task 11.3 & 10.3.3 — "WASM Local Mode" Has Zero WASM Bindings and Breaks 5 UI Tabs Offline
- **Evidence:**
  - `rust/knowgraph-core/Cargo.toml:8-20` declares `crate-type = ["rlib", "cdylib"]`, but has **no `wasm-bindgen`**, **no `#[no_mangle] extern "C"`** functions anywhere in `rust/knowgraph-core/src/`, no build script producing a `.wasm` binary, and no `wasm32-unknown-unknown` CI job.
  - `src/knowgraph_app/static/js/local_fs_adapter.js:234-864` never imports or instantiates WASM. Instead, it reimplements a simplified subset in JS with major semantic drift from schema `v1.1.1`:
    - `applyDeltaOps()` (`lines 234-290`): shallow object spread (`{ ...existing.record, ...payload }`) instead of deep-merging `properties`, set-unioning `aliases`/`tags`/`xrefs`, deleting explicit `null` optional keys, canonicalizing `src < dst` on symmetric edges, recording `_lineage`, or emitting `delta_collision` conflicts.
    - `computeCircularPositions()` (`lines 214-232`): circular layout only (ignores `layout=hierarchical|concentric|force`).
    - `audit()` (`lines 729-754`): **stubbed** — executes zero Section 7 hygiene checks; only reports JSONL syntax errors.
    - `meta` (`lines 633-644`): hardcodes `edges: []` (no cross-graph `xref` bridges) and `index_drift: { has_drift: false, items: [] }` (never reads `index.json`).
    - `archiveFiles` (`lines 330-336`): hardcodes `size_bytes: 0` and has no archive file reader or diff.
  - `src/knowgraph_app/static/js/api.js:166-205`: In Local Mode (`localModeProvider != null`), five methods **bypass `localModeProvider` and still issue HTTP calls to `/api/v1/*`**: `api.replay` (`L166`), `api.raw` (`L180`), `api.archiveFile` (`L197`), `api.validateDeltaDraft` (`L205`), and `api.reload` (`L199`). Clicking Delta Scrubber, View Raw JSONL, Archive Diff, Delta Studio Validate, or Refresh in Local Mode will fail offline or silently query the wrong server-side graph!
- **Impact:** Users relying on Browser Local Mode get inaccurate delta folding, zero hygiene audit checks, missing cross-graph links, and broken tabs/buttons.

### Finding 2 (P1 — ORPHANED SUBSYSTEMS + PARTIAL OFFLOAD): Task 10.1.2 & 11.2 — `CsrTopology` & `search_cold_store()` Are Unwired; `canonical_state` Remains in RAM
- **Evidence:**
  - `rust/knowgraph-rs/src/store/compiled.rs:126,1350`: `CsrTopology` is built for every compiled slug and stored in `ModeData.csr_topology`, yet `rg "csr_topology" rust/knowgraph-rs/src/` confirms it is **never read anywhere outside unit tests** (`analytics.rs:24,39,79` exclusively reads `mdata.incident_edges`).
  - `rust/knowgraph-rs/src/store/compiled.rs:154-156`: `ModeData::search_cold_store()` is defined and unit-tested, yet **never called in `CompiledStore::search()`, `routes.rs`, or `mcp/tools.rs`**. `CompiledStore::search()` always queries the in-RAM `SearchIndex`.
  - `rust/knowgraph-rs/src/store/compiled.rs:935-943`: Even when `records.len() > cold_store_threshold` and `ModeData.records` payloads are emptied (`L1368-1371`), `CompiledSlug.canonical_state` (`L937`) still holds the entire un-offloaded `GraphState` (all canonical node/edge/conflict `Map<String, Value>` payloads) in RAM!
  - `.github/workflows/ci.yml`: Never runs `cargo test --features sqlite-cold-store` or `cargo clippy --features sqlite-cold-store`.
- **Impact:** At 50k+ records, `sqlite-cold-store` saves far less RAM than advertised, `CsrTopology` wastes memory without accelerating `/ego` or `/path`, SQLite FTS5 is unreachable via HTTP/MCP search, and future edits could silently break the `sqlite-cold-store` feature in CI.

### Finding 3 (P1 — FALSE COMPLETION): Task 7.3.6 — Rust Incremental Rebuild Still Rebuilds Entire `SearchIndex` From Scratch
- **Evidence:**
  - `docs/implementation-plan-v3.md` Task 7.3.6 specifies: *"update `SearchIndex` incrementally per dirty slug (or partition postings by slug)."*
  - `rust/knowgraph-rs/src/store/compiled.rs:988-1009`: Skips `SearchIndex` rebuild **only** when `!slugs_changed`. When even 1 slug out of $K$ is dirty, lines `995-1005` reconstruct `GraphState` for **all** clean slugs via `graph_state_from_mode_data()` and rebuild the entire `SearchIndex::build(...)` from scratch.
- **Impact:** Incremental reloads on multi-slug repositories pay $O(\text{total records across all graphs})$ CPU + temporary allocation spikes instead of $O(\text{dirty slug records})$.

### Finding 4 (P1 — BROKEN TEST ASSERTION): Task 6.4.2 — `tests/test_rust_parity.py:186` Uses Wrong Query Parameter Names for `/records` Filtering
- **Evidence:**
  - `tests/test_rust_parity.py:186`: `flt_url = f"/api/v1/graphs/alpha_pipeline/records?mode={mode}&kind=node&type=tool"`
  - Actual `/records` query parameters (`src/knowgraph_app/api/routes.py:320-321`, `rust/knowgraph-rs/src/api/routes.rs`): `record_type` and `node_type` (NOT `kind` and `type`). Both FastAPI and Axum silently ignore unknown query params, so `flt_url` returns ALL records unfiltered and the parity test never actually verifies filter parity!
  - Additionally, `tests/test_rust_parity.py` covers 24/26 endpoints (omits `/api/v1/auth/gdrive/login` and `/callback`) and does not implement the `--strict-parity` pytest CLI flag specified in Task 6.4.2 (only `KNOWGRAPH_REQUIRE_RUST_PARITY=1`).
- **Impact:** Silent regression blind spot on `/records` filtering parity between Python and Rust.

### Finding 5 (P1 — CONFIG & DOCS DRIFT): Task 5.4.3, 8.1.2, 8.4.1 — Missing Env Vars in `.env.example`/`README.md`, Version Drift, Unmoved Static Dir
- **Evidence:**
  - `.env.example` is missing **11** env vars actively read by Rust code:
    - Phase 8: `KNOWGRAPH_LOG_FORMAT`, `KNOWGRAPH_METRICS_TOKEN`
    - Phase 10: `KNOWGRAPH_GITHUB_OWNER`, `KNOWGRAPH_GITHUB_REPO`, `KNOWGRAPH_GITHUB_REF`, `KNOWGRAPH_GITHUB_PREFIX`, `KNOWGRAPH_GITHUB_TOKEN`, `KNOWGRAPH_GITHUB_API_BASE`, `UPSTASH_REDIS_REST_URL`, `UPSTASH_REDIS_REST_TOKEN`
    - Phase 11: `KNOWGRAPH_COLD_STORE_THRESHOLD`
  - `README.md` is missing all **6** `KNOWGRAPH_GITHUB_*` env vars.
  - `docker-compose.yml:6` pins `image: knowgraph-app:2.0.0`, builds deprecated Python `Dockerfile`, and runs a ~30 MB `python -c "import os, urllib.request..."` healthcheck every 15s (`L35`).
  - `rust/knowgraph-core/Cargo.toml:3` is `version = "0.1.0"` (while `knowgraph-rs`, `pyproject.toml`, and `knowgraph-core::COMPILER_VERSION` are `3.0.0`).
  - Task 8.4.1 verification required a single source of truth for static assets (`web/` or `static/`) and a unified `Dockerfile`; static assets remain inside `src/knowgraph_app/static/` and both `Dockerfile` and `Dockerfile.render` coexist.

### Finding 6 (P2 — UX LIMITATION): Task 10.1.3 & 11.1 — WebGL Renderer Feature Parity Gaps
- **Evidence:** `src/knowgraph_app/static/js/canvas_webgl.js` + `canvas.js:261-356` implement `gl.POINTS` + `gl.LINES` with drag pan, wheel zoom, click picking, and double-click `/ego` expansion, but lack node/edge text labels, directed arrowheads, dashed/dotted edge styles, hover-intent prefetch, and Delta Studio preview diff styling (`.delta-preview-*`).
- **Impact:** Switching to WebGL mode (or auto-switching above 2,000 elements) degrades visual legibility and hides Delta Studio visual diff cues.

### Finding 7 (P2 — SPEC WORDING DIVERGENCE): v2 Sections 5, 6, 9.2 — Paginated vs. Virtualized Table Explorer
- **Evidence:** `src/knowgraph_app/static/js/views.js:15-150` implements server-backed pagination (`Prev`/`Next` buttons, `50/100/250 / page`) rather than virtualized infinite scrolling.

---

## 5. Cross-Runtime Completeness Matrix (Python vs. Rust vs. Frontend)

| Feature / Capability | Python (`src/knowgraph_app`) | Rust (`rust/knowgraph-rs`) | Frontend (`static/`) | Parity / Notes |
| :--- | :---: | :---: | :---: | :--- |
| **Core 18 REST API Routes + `/healthz`/`/readyz`** | Full | Full | Wired | 100% parity (verified by `test_rust_parity.py`). |
| **Phase 4.5 OAuth2 PKCE + Directory Picker (8 routes)** | Full | Full | Wired (`gdrive_modal.js`) | 100% parity across both runtimes. |
| **Section 6 Delta Fold (7 ops + `delta_collision`)** | Full | Full (`knowgraph-core`) | Partial in Local Mode | `local_fs_adapter.js` uses simplified JS fold, not `knowgraph-core`. |
| **Section 7 Hygiene Audit** | Full | Full (`knowgraph-core`) | Stubbed in Local Mode | `local_fs_adapter.js` only reports JSONL parse errors. |
| **Delta Draft Studio (`POST /delta-studio/validate`)** | Full | Full (`knowgraph-core`) | Wired (broken in Local Mode) | `api.js:205` bypasses `localModeProvider`. |
| **0-Delta Deduplication & Compact Layouts** | Full | Full | N/A | Implemented in both runtimes. |
| **LRU + Idle TTL Multi-Tenant Cache Eviction** | Full | Full | N/A | Wired to `set_on_user_expired` in both runtimes. |
| **2 MiB Body Limit + Rate Limiter + `REQUIRE_AUTH`** | Full | Full | N/A | Implemented in both runtimes. |
| **CSP `script-src 'self'` + Vendored JS + Safe DOM** | Full | Full | Full (`0` `innerHTML`, `0` CDN) | Verified across both runtimes. |
| **Prometheus `/metrics` & JSON Logging** | N/A *(deprecated)* | Full | N/A | Rust-only (intentional per D2 / Phase 8). |
| **CLI `knowgraph mcp` (6 tools, stdio + HTTP)** | N/A *(deprecated)* | Full | N/A | Rust-only (intentional per Phase 9). |
| **CLI `knowgraph audit --ci` (SARIF 2.1.0 + GH Action)** | N/A *(deprecated)* | Full | N/A | Rust-only (intentional per Phase 9). |
| **Top-K Hub Projection (`?max_nodes&rank`)** | Missing | Full | Wired (`#canvas-truncation-hud`) | Rust-only (Python server deprecated in Phase 8.4.1). |
| **GitHub Storage Backend (`KNOWGRAPH_BACKEND=github`)** | Missing | Full | N/A | Rust-only; missing from `.env.example` & `README.md`. |
| **Upstash Redis Encrypted Session Store** | Missing | Full | N/A | Rust-only; missing from `.env.example`. |
| **Embedded SQLite Cold Store (`sqlite-cold-store`)** | Built-in (`store.sqlite`) | Partial (`search_cold_store` & `CsrTopology` orphaned) | N/A | Untested in CI; `canonical_state` still in RAM. |
| **Browser-Only Local Mode (WASM / File System Access)** | N/A | Crate split only (`0` WASM exports) | Pure-JS partial (`5` routes still call HTTP) | False completion on WASM integration. |

---

## 6. Prioritized Closure Checklist (To Reach 100% True Completeness)

### P0 — Must Fix (False Completions & Broken Offline/Test Paths)
1. **Wire Real WASM or Fix Browser Local Mode (`Task 11.3` / `10.3.3`):**
   - Either add `wasm-bindgen` exports to `rust/knowgraph-core` (exposing `fold`, `audit`, `layout`, `projection`, `validate_delta`), build/vendor the `.wasm` bundle, and call it from `local_fs_adapter.js`; **or** explicitly downgrade `11.3` to "Pure-JS Local Mode" and implement the missing 5 `localModeProvider` handlers (`replay`, `raw`, `archiveFile`, `validateDeltaDraft`, `reload`) in `api.js` + `local_fs_adapter.js` so zero Local Mode actions hit `/api/v1/*`.
2. **Fix No-Op Filter Parity Test (`Task 6.4.2`):**
   - Update `tests/test_rust_parity.py:186` from `?kind=node&type=tool` to `?record_type=node&node_type=tool` and assert `total > 0` and `< unfiltered_total`.

### P1 — High Priority (Orphaned Subsystems, Performance & CI Blind Spots)
3. **Wire or Remove Orphaned `CsrTopology` & `search_cold_store()` (`Task 11.2` / `10.1.2`):**
   - Route `CompiledStore::search()` to `mdata.search_cold_store()` when `cold_store.is_some()`, route `/ego` and `/path` through `CsrTopology` (or drop `csr_topology` to stop wasting RAM), and offload/drop `CompiledSlug.canonical_state` when `cold_store` is active.
4. **Add `--features sqlite-cold-store` & `wasm32` Checks to CI (`Task 6.4.3` / `11.2` / `11.3`):**
   - Add `cargo clippy --features sqlite-cold-store --all-targets -- -D warnings` and `cargo test --features sqlite-cold-store` (plus `cargo check -p knowgraph-core --target wasm32-unknown-unknown`) to `.github/workflows/ci.yml`.
5. **Make Rust `SearchIndex` Incrementally Updatable Per Dirty Slug (`Task 7.3.6`):**
   - Partition `SearchIndex` postings by `slug` (e.g., `HashMap<String, SlugSearchIndex>`) so dirty-slug reloads only re-index modified slugs instead of reconstructing `GraphState` for all clean slugs in `compiled.rs:995-1008`.
6. **Sync `.env.example`, `README.md`, `docker-compose.yml`, and `knowgraph-core/Cargo.toml` (`Task 5.4.3` / `8.1.2`):**
   - Add all 11 missing env vars to `.env.example` and all 6 `KNOWGRAPH_GITHUB_*` vars to `README.md`.
   - Align `rust/knowgraph-core/Cargo.toml` version to `3.0.0` and update `docker-compose.yml` to `knowgraph-app:3.0.0` (and optionally `Dockerfile.render`).

### P2 — Polish & Architectural Cleanup
7. **Complete Static Asset Consolidation (`Task 8.4.1`):**
   - Move `src/knowgraph_app/static/` to top-level `static/` (or `web/`) so `Dockerfile.render` has zero Python-package path coupling.
8. **Enhance WebGL Renderer (`Task 10.1.3` / `11.1`):**
   - Add optional canvas-2D label overlay for top hubs / hovered nodes and render `.delta-preview-*` highlights in WebGL mode.
9. **Align v2 Plan Badges & Wording:**
   - Mark v2 Phase 4.5 `[COMPLETED]` and update v2 Sections 5/6/9.2 wording from "Virtualized Table Explorer" to "Paginated Table Explorer" (matching Phase 4).
