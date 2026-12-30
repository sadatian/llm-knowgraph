# `llm-knowgraph` — Implementation Plan `v4.0.0` (Post-v3 Hardening, Single-Runtime Consolidation, WASM & Scale)

- **Document Version:** `4.0.0` (Post-`v3.0.0` GA Roadmap — Executed)
- **Date:** 2026-12-30
- **Status:** `[IN PROGRESS — WS-4.1–4.8, WS-4.4 & WS-4.5.0–4.5.2 SHIPPED (v4.0.0–v4.5.2); WS-4.5.3 PLANNED FOR v4.5.3]`
- **Versioning Governance:** Follows **Semantic Versioning 2.0.0 + Conventional Commits 1.0.0** established at `v3.0.0` GA. **Starting with `v4.4.0`, Workstream IDs are tied 1:1 to their target SemVer release version** (e.g., `WS-4.4` → `v4.4.0`, `WS-4.5.0`–`WS-4.5.2` shipped together in `v4.5.2`, `WS-4.5.3` → `v4.5.3`, `WS-5.0` → `v5.0.0`).
- **Inputs:**
  - Master Combined Ledger: [`docs/red-team-remediations-combined.md`](./red-team-remediations-combined.md)
  - Pre-Release Gate: [`docs/implementation-plan-v3-prerelease.md`](./implementation-plan-v3-prerelease.md)
  - Historical Specs: [`docs/implementation-plan-v2.md`](./implementation-plan-v2.md), [`docs/implementation-plan-v3.md`](./implementation-plan-v3.md)

---

## 0. Scope & Strategic Theme

`v4.0.0` prioritizes the **complete removal of the legacy Python stack** as **P0 (`WS-4.1`, expedited immediately after `v3.0.0` GA)** to eliminate dual-runtime maintenance drag and Python supply-chain overhead (including the temporary `orjson` `PYSEC-2026-4403..4406` `pip-audit` waiver in `.github/workflows/ci.yml`), followed by every **Low-priority** hardening item (`REM-030` – `REM-037`), the **non-critical heavy lifts** intentionally deferred from the `v3.0.0` release gate (`REM-012b`, `REM-014b`, `REM-016`, `REM-018`, `REM-028`, `REM-029`), **single-page, fully size-adaptive UI/UX (`WS-4.6`)**, **client-side state & source session persistence (`WS-4.7` → `v4.2.1`)**, **multi-source graph loading (`WS-4.8` → `v4.3.0`)**, **visual alignment polish + adaptive Light/Dark/System theming (`WS-4.4` → `v4.4.0`)**, **navigation consolidation into 3 unified workspaces (`WS-4.5.0` – `WS-4.5.2` → shipped together in `v4.5.2`)**, and **segmented tab visual polish & dynamic rolling selection indicators (`WS-4.5.3` → `v4.5.3`)**.

### Release-Train & Priority Order (Python Removal First)
Complete Python removal (`WS-4.1`) is promoted to **P0** so all subsequent `v4.x` workstreams operate on a clean, single-runtime Rust + static `web/` repository with zero Python dependencies, zero `uv`/`pip-audit`/`pytest` CI jobs, and zero cross-runtime parity drag:

| Priority | Workstream | Theme | Canonical IDs | SemVer Impact | Target Release |
| :---: | :--- | :--- | :--- | :---: | :---: |
| **P0 (Expedited)** | **WS-4.1** *(Done)* | **Complete Python Removal, Static Asset Move (`web/`) & Rust-Only Consolidation** | `REM-034`, `REM-035`, `REM-036`, *(resolves `REM-018`, `REM-028` & removes `orjson` `pip-audit` waiver)* | **`BREAKING CHANGE`** | **`v4.0.0`** |
| **P1** | **WS-4.2** *(Done)* | Automated Conventional Releases, Supply-Chain & Operational Polish (Rust-Only) | `REM-030`, `REM-031`, `REM-032`, `REM-037` | `feat` / `chore` | `v4.0.0` / `v4.1.0` |
| **P2** | **WS-4.3** *(Done)* | Scale Engine v4 (`SearchIndex` Partitioning, Cold-Store FTS5 & CSR Analytics) | `REM-012b`, `REM-016` | `perf` / `feat` | `v4.1.0` |
| **P2** | **WS-4.4 (Legacy)** *(Done)* | True Browser WASM Local Mode (`knowgraph-core` → `wasm32`) | `REM-014b`, `REM-037` | `feat` | `v4.1.0` |
| **P3** | **WS-4.5 (Legacy)** *(Done)* | Next-Gen Frontend UX (WebGL Visual Parity, Virtualized Table) & Headless Browser E2E | `REM-029`, `REM-033`, `REM-037` | `feat` / `test` | `v4.1.0` / `v4.2.0` |
| **P3** | **WS-4.6** *(Done)* | Single-Page, Fully Size-Adaptive & Orientation-Aware UI/UX (Phone, Tablet, Foldable, Desktop) | `UX-4.6` | `feat` | `v4.2.0` |
| **P3** | **WS-4.7** *(Done)* | Client-Side State, Local Handle & Source Session Persistence (`localStorage` + `IndexedDB`) | `UX-4.7` | `fix` / `chore` | `v4.2.1` |
| **P3** | **WS-4.8** *(Done)* | Multi-Source Graph Loader (GitHub Repo, Local Directory, ZIP Archive, File Upload & Google Drive) | `UX-4.8` | `feat` | `v4.3.0` |
| **P3** | **WS-4.4 (`v4.4.0`)** *(Done)* | Visual Alignment & Sizing Audit + Adaptive Light/Dark/System Theming | `UX-4.4.0` | `feat` / `fix` | `v4.4.0` |
| **P3** | **WS-4.5.0** *(Done)* | **Unified Graph View (Meta-Graph + Big Image + Subgraph) with In-Canvas Mode Switcher** | `UX-4.5.0` | `feat` | **`v4.5.2`** |
| **P3** | **WS-4.5.1** *(Done)* | **Unified Data Workspace (Table + Audit + Schema) with Sub-Tab Bar** | `UX-4.5.1` | `feat` | **`v4.5.2`** |
| **P3** | **WS-4.5.2** *(Done)* | **Archive Consolidation into Delta Studio** | `UX-4.5.2` | `feat` (`Release-As: 4.5.2`) | **`v4.5.2`** |
| **P3 (Next)** | **WS-4.5.3 (`v4.5.3`)** | **Segmented Tab Visual Polish & Dynamic Rolling Selection Indicator** | `UX-4.5.3` | `fix` (`Release-As: 4.5.3`) | **`v4.5.3`** |

```mermaid
flowchart LR
    V3["v3.0.0 GA<br/>(SemVer + Conventional Commits)"] --> WS41["WS-4.1 (P0 EXPEDITED — BREAKING):<br/>Complete Python Removal,<br/>Top-Level web/ & Rust-Only CI → v4.0.0"]
    WS41 --> WS42["WS-4.2: release-please,<br/>Docker Digests & Polish"]
    WS41 --> WS43["WS-4.3: Per-Slug SearchIndex,<br/>Cold-Store FTS5 & CSR"]
    WS41 --> WS44["WS-4.4 (Legacy): True wasm-bindgen<br/>Browser Local Mode"]
    WS41 --> WS45["WS-4.5 (Legacy): Full WebGL UX,<br/>Virtualized Table & Playwright"]
    WS45 --> WS46["WS-4.6: Size-Adaptive Single-Page UI<br/>& Delta Studio Consolidation → v4.2.0"]
    WS46 --> WS47["WS-4.7: Client State & Source<br/>Session Persistence → v4.2.1"]
    WS47 --> WS48["WS-4.8: Multi-Source Graph Loader<br/>(GitHub, Local, ZIP, Files, GDrive) → v4.3.0"]
    WS48 --> WS440["WS-4.4 (v4.4.0): Visual Alignment Polish<br/>& Light/Dark/System Theming → v4.4.0"]
    WS440 --> WS450["WS-4.5.0–4.5.2 (v4.5.2): 3 Unified Workspaces<br/>(Graph, Data, Delta Studio + Archive) → v4.5.2"]
    WS450 --> WS453["WS-4.5.3 (v4.5.3): Tab Styling Polish &<br/>Dynamic Rolling Selection Indicator → v4.5.3"]
```

---

## Workstream 4.1 (P0 — EXPEDITED) — Complete Python Removal, Static Asset Move & Rust-Only Consolidation (`BREAKING → v4.0.0`)

> **Expedited Priority:** Execute this workstream **first** before any other `v4` feature work. Removing Python completely eliminates the unpatched `orjson 3.13.0` (`PYSEC-2026-4403..4406`) temporary waiver in `.github/workflows/ci.yml`, removes dual-runtime parity maintenance, and simplifies every downstream workstream (`release-please`, Docker pinning, CI, and E2E testing).

### Task `4.1.1` — Relocate Static Assets (`web/`) & Completely Remove Python Runtime, Package & CI (`REM-035`, resolves `REM-018` & `REM-028`)
- **Targets:**
  - **Move:** `src/knowgraph_app/static/` → top-level `web/`
  - **Delete (Complete Python Removal):**
    - `src/` (entire `src/knowgraph_app/` Python package, API, auth, engine, CLI)
    - `pyproject.toml`, `uv.lock`, `.python-version` (if present), legacy Python `Dockerfile`
    - Python test suite (`tests/*.py`, retaining `tests/fixtures/` for Rust & E2E tests) after migrating essential non-Python assertions (version alignment, frontend checks) to Rust tests / Node checks
  - **Consolidate & Update:**
    - Rename `Dockerfile.render` → canonical `Dockerfile` (single multi-stage Rust distroless image)
    - `rust/knowgraph-rs/src/config.rs` & static asset lookup paths (`web/` instead of `src/knowgraph_app/static/`)
    - `render.yaml`, `deploy/cloudbuild.yaml`, `docker-compose.yml`
    - `scripts/run-wsl.sh`, `scripts/run-windows.ps1`, `scripts/run-windows.bat`
    - `.github/workflows/ci.yml` (remove `lint` ruff, `test-and-benchmark`, `cross-runtime-parity`, and `pip-audit` jobs including the temporary `orjson` waiver; keep Rust `clippy`/`test`, `cargo-audit`, `node --check web/js/*.js`, and unified Rust `docker-build`)
- **Action:**
  1. Move `src/knowgraph_app/static/` to top-level `web/` and update `knowgraph-rs` static file resolution and `Dockerfile.render` → `Dockerfile` so Rust builds and local binaries have zero Python directory coupling.
  2. Migrate any remaining repo-level invariants currently verified in Python (e.g., `tests/test_version_alignment.py` across `rust/Cargo.toml`, `docker-compose.yml`, `deploy/cloud-run.yaml`, and frontend static/security smoke checks) into Rust integration tests (`rust/knowgraph-rs/tests/`) or Node scripts.
  3. Delete `src/knowgraph_app/`, `pyproject.toml`, `uv.lock`, Python `tests/*.py`, and the legacy Python `Dockerfile`.
  4. Update `render.yaml`, `deploy/cloudbuild.yaml`, `docker-compose.yml`, and `scripts/run-*` launchers to build/run `knowgraph-rs` exclusively.
  5. Strip all Python/`uv`/`pip-audit` jobs from `.github/workflows/ci.yml`, permanently removing the `orjson` `PYSEC-2026-4403..4406` waiver and closing dual-runtime parity drags `REM-018` (`?max_nodes`/`?rank` on Python) and `REM-028` (`repr(tuple)` vs pipe-delimited `global_hash`/`ETag`).
- **DoD:** Zero `.py` files, zero `pyproject.toml`/`uv.lock`, zero Python CI jobs (`pip-audit`/`pytest`/`ruff`), single canonical Rust `Dockerfile`, single top-level `web/` directory, and green Rust + frontend CI.

---

### Task `4.1.2` — Full `README.md` Accuracy & Hygiene Pass (`REM-034`)
- **Targets:** `README.md` (lines 403–405, 436, 455–457, 502, 569, 600, 615)
- **Action:**
  1. Remove all Python installation, `uv`, and dual-runtime instructions; document Rust (`knowgraph-rs`) and Docker as the sole canonical runtimes.
  2. Remove stale claims about CDN Cytoscape bundles (`L436`, `L615`) and document vendored zero-CDN `/static/vendor/` assets.
  3. Remove stale claim that `Dockerfile` defines a `HEALTHCHECK` (`L455`).
  4. Update the repository tree (`L457`) to reflect `docs/`, `rust/`, `deploy/`, `web/`, `render.yaml`, and unified `Dockerfile`.
  5. Move **Google Cloud Run** under the canonical Rust deployment section (`L569`).
  6. Replace contradictory `<20 MB` / *"not measured"* statements (`L502`, `L600`) with measured container image size (`45.8 MiB`) and binary size metrics.
  7. Update REST API table (`L403-405`) with `?max_nodes=&rank=` and `include_record=false`.
- **DoD:** Zero Python references or contradictory/outdated v2 claims remain in `README.md`.

---

### Task `4.1.3` — Search Modal Placeholder & Historical v2 Spec Cleanup (`REM-036`)
- **Targets:** `web/index.html` (formerly `src/knowgraph_app/static/index.html:164`), `docs/implementation-plan-v2.md`
- **Action:**
  1. Change search modal placeholder from `(SQLite FTS5)` to `(BM25 full-text search)`.
  2. Add a brief header note in `docs/implementation-plan-v2.md` marking Phase 4.5 `[COMPLETED]` and noting that Sections 5/6/9.2 were implemented as a Paginated Table Explorer (upgraded to virtualized scrolling in `Task 4.5.2`).
- **DoD:** Copy accurately reflects the canonical Rust BM25 search engine and historical v2 records match reality.

---

## Workstream 4.2 — Automated Conventional Release Pipeline, Supply-Chain & Operational Polish (Rust-Only)

### Task `4.2.1` — Automate Post-`4.0.0` Conventional Releases (`release-please` + `commitlint`) (`REM-037`)
- **Targets:** `.github/workflows/release-please.yml` `[NEW]`, `.github/workflows/commitlint.yml` `[NEW]`, `release-please-config.json` `[NEW]`, `.release-please-manifest.json` `[NEW]`, `CHANGELOG.md` `[NEW]`
- **Action:**
  1. Configure `release-please` with `extra-files` synchronized across Rust & deployment manifests only (no Python files):
     - `rust/Cargo.toml` (`[workspace.package] version`)
     - `docker-compose.yml` & `deploy/cloud-run.yaml` (`knowgraph-app:<version>`)
  2. Add a lightweight `commitlint` (or regex PR title check) workflow enforcing Conventional Commits (`feat:`, `fix:`, `perf:`, `docs:`, `chore:`, `refactor:`, `test:`, `ci:`, `feat!:`) on PRs targeting `main`.
  3. Generate and maintain `CHANGELOG.md` automatically from commit history.
- **DoD:** Opening a PR with `feat:` auto-opens/updates a Release PR bumping versions across all Rust/deploy manifests and passes the Rust version-alignment test.

---

### Task `4.2.2` — Pin Docker Base Image Digests (`@sha256:...`) (`REM-030`)
- **Targets:** `Dockerfile` (canonical Rust distroless Dockerfile from `Task 4.1.1`), `.github/dependabot.yml` `[NEW]`
- **Action:**
  1. Pin `rust:1-slim-bookworm` and `gcr.io/distroless/cc-debian12:nonroot` by immutable `@sha256:...` digest.
  2. Enable Dependabot (or Renovate) for `docker`, `cargo`, and `github-actions` ecosystems so pinned SHAs stay fresh automatically.
- **DoD:** Zero mutable floating Docker base tags remain; container builds are reproducible bit-for-bit.

---

### Task `4.2.3` — Move `KNOWGRAPH_METRICS_TOKEN` Into `AppConfig` (`REM-031`)
- **Targets:** `rust/knowgraph-rs/src/config.rs`, `rust/knowgraph-rs/src/api/routes.rs` (line 66)
- **Action:** Add `pub metrics_token: Option<String>` to `AppConfig` (parsed once in `AppConfig::from_env()`), eliminating the per-request `std::env::var("KNOWGRAPH_METRICS_TOKEN")` syscall inside `get_metrics()`.
- **DoD:** `rg "KNOWGRAPH_METRICS_TOKEN" rust/` appears only in `config.rs` and tests; `tests/metrics.rs` passes.

---

### Task `4.2.4` — Sync `state.build_error` in `post_reload` on `default_ctx` (`REM-032`)
- **Targets:** `rust/knowgraph-rs/src/api/routes.rs` (lines 1264–1287)
- **Action:** When `POST /api/v1/reload` targets `default_ctx`:
  - On success: set `*state.build_error.write() = None`.
  - On failure: set `*state.build_error.write() = Some(err.0.clone())`.
- **DoD:** Integration test verifies `/api/v1/health` clears a prior `build_error` immediately after a successful `POST /api/v1/reload`.

---

## Workstream 4.3 — Scale Engine v4 (`SearchIndex` Partitioning, Cold-Store FTS5 & CSR Analytics)

### Task `4.3.1` — Partition Rust `SearchIndex` by Slug for True Incremental Updates (`REM-016`)
- **Targets:** `rust/knowgraph-rs/src/store/search.rs`, `rust/knowgraph-rs/src/store/compiled.rs` (lines 988–1009)
- **Action:**
  1. Refactor `SearchIndex` into a partitioned structure holding `per_slug: HashMap<String, SlugSearchIndex>` plus lightweight global IDF/doc-count counters.
  2. Expose `SearchIndex::replace_slug(&mut self, slug: &str, state: &GraphState)` and `remove_slug(&mut self, slug: &str)` so incremental dirty-slug reloads in `compiled.rs` update only modified slugs in $O(\text{dirty slug records})$ without reconstructing `GraphState` for clean slugs.
- **DoD:** Benchmark test on a 20-slug repo modifying 1 slug shows ≥ 5× faster incremental reload and zero `graph_state_from_mode_data` calls for clean slugs.

---

### Task `4.3.2` — Complete `SqliteColdStore` Offload (`canonical_state` + FTS5 Search) & Wire `CsrTopology` (`REM-012b`)
- **Targets:**
  - `rust/knowgraph-rs/src/store/cold_store.rs`
  - `rust/knowgraph-rs/src/store/compiled.rs` (lines 126, 154–156, 194, 935–943)
  - `rust/knowgraph-rs/src/engine/analytics.rs` (lines 24, 39, 79)
- **Action:**
  1. Route `CompiledStore::search()` and `list_records(q=...)` to `ModeData::search_cold_store()` whenever `mdata.cold_store.is_some()`, allowing the in-RAM `SearchIndex` postings for offloaded slugs to be dropped.
  2. Offload `CompiledSlug.canonical_state` record payloads into `SqliteColdStore` (or rebuild on demand from `cold_store` for `/replay` and `/delta-studio/validate`) so a 50k+ node graph truly sheds canonical JSON heap memory.
  3. Build `CsrTopology` when `cold_store.is_some()` (or unconditionally if memory-neutral once replacing `incident_edges`) and wire `analytics.rs` (`/ego` BFS and `/path` shortest-path) to traverse `CsrTopology` directly, dropping redundant `HashMap<String, Vec<IncidentEdge>>` allocations.
- **DoD:** Peak RSS benchmark at 50,000 nodes with `--features sqlite-cold-store` measures ≥ 50% RAM reduction vs. in-memory mode; `GET /api/v1/search`, `/ego`, `/path`, and `/replay` all pass end-to-end against offloaded slugs.

---

## Workstream 4.4 — True Browser WASM Local Mode (`knowgraph-core` → `wasm32`)

### Task `4.4.1` — Export `knowgraph-core` via `wasm-bindgen` & Wire Browser Local Mode (`REM-014b`, `REM-037`)
- **Targets:**
  - `rust/knowgraph-core/Cargo.toml`, `rust/knowgraph-core/src/wasm.rs` `[NEW]`, `rust/knowgraph-core/src/lib.rs`
  - `web/vendor/knowgraph_core_bg.wasm` `[NEW]` & `web/vendor/knowgraph_core.js` `[NEW]`
  - `web/js/local_fs_adapter.js`, `web/js/api.js`
  - `.github/workflows/ci.yml`
- **Action:**
  1. Add optional `wasm` Cargo feature to `rust/knowgraph-core` pulling in `wasm-bindgen` + `serde-wasm-bindgen` (and `getrandom/js` if needed), exporting:
     - `wasm_compile_workspace(files_json)` → deterministic Schema v1.2.0 fold (all 8 ops incl. `update_edge`, deep-merge, set-union, null-delete, symmetric `src < dst` + `edge.id` rewrite, `ts`-ordered `delta_collision`, `_lineage`) + `force`/`hierarchical`/`concentric` layouts + cross-graph `meta.edges` + `index_drift`
     - `wasm_audit_workspace(files_json)` → full Section 7 hygiene audit
     - `wasm_replay_graph(graph_json, deltas_json, up_to)` → Delta Scrubber replay
     - `wasm_validate_delta(graph_json, deltas_json, draft_json)` → full Delta Studio dry-run + visual diff `preview`
     - `wasm_diff_archive(current_json, archive_json)` → Archive structural diff
  2. Update `local_fs_adapter.js` to load the vendored `.wasm` bundle (preserving zero-CDN `script-src 'self'` + adding `'wasm-unsafe-eval'` only if required by CSP, or pre-instantiated fetch/compile streaming) and remove the 300-line simplified JS reimplementation.
  3. Re-enable all 5 previously guarded `api.js` methods (`replay`, `raw`, `archiveFile`, `validateDeltaDraft`, `reload`) in Local Mode via WASM and promote Local Mode out of `Preview / Beta`.
  4. Add `cargo check -p knowgraph-core --features wasm --target wasm32-unknown-unknown` (and `wasm-pack` / `wasm-bindgen-cli` artifact freshness check) to `.github/workflows/ci.yml`.
- **DoD:** Browser Local Mode produces byte-for-byte identical folded state, audit findings, and Delta Studio validation results to `knowgraph-rs` on `tests/fixtures/sample_kg`, with zero HTTP server required.

---

## Workstream 4.5 — Next-Gen Frontend UX & Headless Browser Testing

### Task `4.5.1` — Full WebGL Renderer Visual & Interactive Parity (`REM-029`)
- **Targets:** `web/js/canvas_webgl.js`, `web/js/canvas.js`
- **Action:**
  1. Add a synchronized 2D `<canvas>` label overlay atop the WebGL canvas rendering crisp text labels for top-degree hub nodes, selected nodes, and hovered nodes (with collision culling so labels never overlap into soup).
  2. Render directed arrowheads and dashed/dotted edge styles (for `superseded`, `retracted`, and `conflict` edges) in WebGL shaders or instanced geometry.
  3. Wire 150 ms hover-intent prefetching (`scheduleHoverPrefetch`) and edge click picking into the WebGL spatial index.
  4. Render Delta Studio preview diff highlights (`.delta-preview-added`, `.delta-preview-updated`, `.delta-preview-conflict` tints/halos) directly in WebGL mode without requiring a switch back to Canvas2D.
- **DoD:** Graphs with ≥ 2,000 elements maintain ≥ 55 FPS pan/zoom in WebGL mode while preserving labels, arrowheads, hover prefetch, edge selection, and Delta Studio diff previews.

---

### Task `4.5.2` — Optional Virtualized Scrolling for Table Explorer (`REM-037`)
- **Targets:** `web/js/views.js`, `web/css/styles.css`
- **Action:** Upgrade Table Explorer (`views.js`) with a lightweight, zero-dependency virtualized viewport row window (rendering only visible rows + overscan buffer while retaining server pagination / keyboard accessibility) so users viewing large filtered tables get instant smooth scrolling without DOM bloat.
- **DoD:** Rendering 1,000+ rows keeps live DOM `<tr>` count ≤ 60 with smooth scroll and intact ARIA table semantics.

---

### Task `4.5.3` — Headless Browser DOM & XSS E2E Test Suite (`REM-033`)
- **Targets:** `tests/e2e/` `[NEW]` (Playwright or lightweight Node + headless Chromium harness), `.github/workflows/ci.yml`
- **Action:** Replace/supplement regex-only static assertions in `tests/test_phase10_frontend.py` with real browser execution tests verifying:
  1. `safe_dom.js` XSS vectors (`<img onerror>`, string `onclick`, `javascript:` URLs, `srcdoc`, `formaction`) produce zero script execution.
  2. Native `<dialog id="search-modal">` open/close (`Cmd+K` / `Esc`), ARIA `tablist` arrow-key navigation, and focus restoration.
  3. Delta Studio visual canvas diff preview round-trip (`POST /delta-studio/validate` → canvas highlights).
  4. WebGL renderer toggle & fallback on large graphs.
  5. WASM Local Mode fold + audit parity in-browser.
- **DoD:** Headless browser E2E suite runs in CI on every PR in < 60 seconds with zero flakes.

---

## Workstream 4.6 — Single-Page, Fully Size-Adaptive & Orientation-Aware UI/UX (`UX-4.6`)

> **Core Architectural Requirement:** **Single, fully size-adaptive page — NO separate mobile/tablet load.** Do not build a separate mobile/tablet site, separate route, separate HTML/JS bundle, or User-Agent/device-sniffed mode. The single web app (`web/index.html`, `web/css/styles.css`, `web/js/main.js`, and view/canvas modules) must dynamically and seamlessly adapt in real time to **any** form factor, orientation, aspect ratio, window resize, and DPI/resolution — including phones (`360×800`, `390×844`, `844×390`), tablets (`768×1024`, `820×1180`, `1024×768`, `1180×820`), foldables, split-screen windows, laptops, and ultra-wide/HiDPI desktops (`1280×800`, `1440×900`, `2560×1440`) — with zero page reloads on rotation or resize.

### Baseline Shipped (`dafeba8`)
- `rust/knowgraph-core/src/compiler/projection.rs`: Clean `index_drift` count formatting (`nodes 22→28`).
- `web/index.html`, `web/css/styles.css`, `web/js/main.js`: Calm sky-blue `Live Deltas` info banner with **Refresh Deltas** + **View Audit**; initial size-adaptive layout (`<= 1180px`, `<= 960px`, `<= 640px`) with `100dvh` workspace, full-width center canvas, and slide-over **Controls** (`#left-sidebar`) / **Inspector** (`#right-inspector`) drawers with backdrop, close buttons, `Escape` handling, `role="dialog"`/`aria-expanded`, and live `matchMedia` resize sync.

### Task `4.6.1` — Orientation-Aware Layout for Phones, Tablets & Short-Height Landscape Viewports
- **Targets:** `web/index.html`, `web/css/styles.css`, `web/js/main.js`, `web/js/canvas.js`, `web/js/canvas_webgl.js`
- **Action:**
  1. **Short-height landscape viewports** (`@media (max-height: 500px)` / phone landscape `844×390`): keep `.topbar` and `#drift-banner` ultra-compact (single-row, collapsible Live Deltas summary) so the graph canvas retains generous vertical height.
  2. **Tablet portrait vs. landscape** (`768×1024` / `820×1180` vs. `1024×768` / `1180×820`): transition smoothly between 1-column + slide-over drawers (portrait tablet & phone) and collapsible side panels / drawer toggles on landscape tablet (`961px–1280px`) so users can reclaim canvas width on demand while keeping side-by-side desktop ergonomics at wider viewports.
  3. **Live reflow on rotation & split-screen resize:** attach `ResizeObserver` on `.canvas-stage` / `.workspace` alongside `matchMedia` listeners (width, height, orientation) to call `cy.resize()` and WebGL HiDPI resize seamlessly with zero page reloads, keeping drawers and modals strictly within `dvh`/`dvw` bounds.
- **DoD:** Rotating between portrait and landscape or resizing across all target viewports never clips controls, never requires a reload, and keeps the canvas sharp and properly proportioned.

### Task `4.6.2` — Seamless Graph & Inspector Interaction Across Touch & Pointer Devices
- **Targets:** `web/index.html`, `web/css/styles.css`, `web/js/main.js`, `web/js/inspector.js`, `web/js/canvas.js`, `web/js/canvas_webgl.js`
- **Action:**
  1. Surface a subtle selection indicator badge on `#btn-toggle-inspector` and/or a compact non-blocking quick-open chip on the canvas stage when selecting a node, edge, or hub while the Inspector is in drawer/collapsed mode, without disrupting side-by-side desktop/tablet-landscape workflow.
  2. Verify Cytoscape.js and WebGL touch/pointer gestures (pinch-zoom, pan, tap), floating HUD (`#canvas-hud`, `#canvas-truncation-hud`) responsive placement (no overlap on narrow or short viewports), and HiDPI rendering across all orientations.
- **DoD:** Tapping any node/edge/hub on phone or tablet portrait provides immediate visual feedback and one-tap access to the Inspector drawer without blocking canvas exploration.

### Task `4.6.3` — Fluid Adaptation for All Views, Tables, Forms & Modals
- **Targets:** `web/index.html`, `web/css/styles.css`, `web/js/views.js`, `web/js/delta_studio.js`, `web/js/gdrive_modal.js`
- **Action:**
  1. Add `viewport-fit=cover` and pad edge-anchored UI (topbar, drawers, floating HUDs, modals) with `env(safe-area-inset-*)` and `scroll-padding-*` so notched phones/tablets stay clear of system bars in both portrait and landscape.
  2. Apply comfortable touch targets (`>= 44px` via `@media (pointer: coarse)`), fluid sizing (`clamp()`), and `@container` queries across all views: Meta-Graph, Big Image, Subgraph, Table (accessible `role="region"` + `tabindex="0"` container-aware scrolling/columns), Deltas, Audit, Schema, Archive, Delta Studio (form grids & buttons), Search modal (`#search-modal`), and Google Drive folder picker modal (`#gdrive-dialog`).
  3. Enforce zero unintended horizontal overflow down to `320px` width and preserve zero-CDN CSP and zero `innerHTML` sinks (`safe_dom.js` `el()`/`replaceChildrenSafe()` only).
- **DoD:** Every view and modal renders cleanly with zero horizontal page overflow across `360×800`, `390×844`, `844×390`, `768×1024`, `820×1180`, `1024×768`, `1180×820`, `1280×800`, `1440×900`, and `2560×1440`.

### Task `4.6.4` — Optional WASM Rebuild & Multi-Viewport Verification
- **Targets:** `web/vendor/` (if `wasm-bindgen` is installed), `scripts/frontend-smoke.mjs`, `tests/e2e/`
- **Action:**
  1. If `wasm-bindgen` is available, run `just wasm` so Browser Local Folder (WASM) mode picks up the `projection.rs` `22→28` drift formatting.
  2. Run `cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings`, `node --check web/js/*.js`, `node scripts/frontend-smoke.mjs`, and automated headless browser viewport/orientation matrix verification across phone, tablet, and desktop sizes (including live orientation flip without reload).
- **DoD:** All static, Rust, smoke, and multi-viewport browser checks pass cleanly; Render dev service (`knowgraph-app-dev`) remains suspended during local iteration unless explicitly asked to deploy.

### Task `4.6.5` — Delta UI Consolidation into Delta Studio & Collapsed `ⓘ` Tab Info Guides
- **Targets:** `web/js/tab_info.js` `[NEW]`, `web/index.html`, `web/css/styles.css`, `web/js/delta_studio.js`, `web/js/main.js`, `web/js/views.js`, `tests/e2e/run.mjs`
- **Action:**
  1. Consolidate all low-priority delta UI into the unified **Delta Studio** tab (`data-view="delta-studio"`): remove the standalone `Deltas` topbar tab (redirecting legacy `#deltas` deep-links to `delta-studio`), remove the global `#drift-banner` and sidebar `#mode-controls`, remove the `Delta` column / `#tbl-delta` filter from Table Explorer, and replace the sidebar `Deltas` KPI with distinct node `Types`.
  2. Fold **Live Deltas & Index Drift** (with **Refresh Deltas** + **View Audit**), **Materialization Mode & Delta Highlight** toggles, and the **Delta Timeline & Time-Travel Scrubber** directly into **Delta Studio** above the Schema v1.2.0 Draft Composer.
  3. Add a by-default collapsed native `<details class="tab-info-details">` `ⓘ` guide block (`createTabInfoBlock` in `web/js/tab_info.js`) to all 8 tabs (`meta`, `overview`, `graph`, `table`, `audit`, `schema`, `archive`, `delta-studio`) with comprehensive explanations, instructions, keyboard shortcuts, and touch tips.
- **DoD:** Zero delta clutter in topbar/sidebar/Table Explorer; all delta workflows unified in Delta Studio; every tab renders a collapsed-by-default `ⓘ` guide verified in headless Chrome E2E (`tests/e2e/run.mjs`).

---

## Workstream 4.7 — Client-Side State, Local Handle & Source Session Persistence (`v4.2.1`)

### Task `4.7.1` — Persistent Client State (`localStorage`) & Local Directory Handle Cache (`IndexedDB`)
- **Targets:** `web/js/persistence.js` `[NEW]`, `web/js/state.js`, `web/js/main.js`, `web/js/gdrive_modal.js`, `web/js/local_fs_adapter.js`, `web/index.html`, `web/css/styles.css`, `tests/e2e/run.mjs`
- **Action:**
  1. Create `web/js/persistence.js` providing safe, quota-tolerant `localStorage` persistence for non-sensitive user UI state (`view`, `activeSlug`, `layout`, `renderer`, `mode`, `highlightDelta`, `onlyConflicts`, `hideInactive`, `lastSource`, `lastGdriveFolderId`, `lastGdriveFolderName`, `lastLocalFolderName`) — never storing secrets or OAuth tokens in `localStorage`.
  2. Persist the File System Access API `FileSystemDirectoryHandle` in `IndexedDB` (`knowgraph_client_store`) so returning users in Browser Local Mode can silently re-open if read permission is still granted, or click a 1-tap **"Reconnect `<folder>`"** banner without re-picking the folder.
  3. Auto-restore the user's last selected Google Drive folder ID (`lastGdriveFolderId`) on page reload when the HttpOnly OAuth session cookie is still active (if the server session does not yet have a folder selected), so users never have to re-login or re-pick their Drive folder on every refresh.
  4. Add a **"Clear saved state"** action in the source switcher / controls so users can reset saved preferences and cached handles at any time.
- **DoD:** Reloading the page preserves active view, active graph, layout, renderer, filters, Google Drive folder selection (when signed in), and offers instant 1-click reconnect for saved Local Folders — verified in headless Chrome E2E.

---

## Workstream 4.8 — Multi-Source Graph Loader (`v4.3.0`)

### Task `4.8.1` — Unified Multi-Source Graph Modal & Client-Side WASM Loaders (GitHub Repo, Local Directory, ZIP Archive, File Upload & Google Drive)
- **Targets:** `web/js/sources_modal.js` `[NEW]`, `web/js/zip_reader.js` `[NEW]`, `web/js/local_fs_adapter.js`, `web/index.html`, `web/css/styles.css`, `web/js/main.js`, `tests/e2e/run.mjs`
- **Action:**
  1. Add a unified **Graph Sources** `<dialog id="sources-dialog">` accessible from a clean topbar **Sources** button (with active-source badge), consolidating all read-only graph sources in one place:
     - **Server Workspace:** Connect to the running `knowgraph-rs` backend.
     - **Google Drive:** Launch the existing OAuth2 PKCE + Drive folder picker (`#gdrive-dialog`) with remembered folder state.
     - **Local Directory (WASM):** File System Access API (`showDirectoryPicker({ mode: "read" })`) with IndexedDB reconnect + `<input type="file" webkitdirectory>` fallback for browsers without `showDirectoryPicker` (Firefox/Safari).
     - **Upload ZIP Archive (WASM):** Zero-dependency client-side ZIP extractor (`web/js/zip_reader.js`, using browser-native `DecompressionStream("deflate-raw")` for DEFLATE + stored entries, zero CDN, zero server upload) that extracts `knowledge-graphs/` JSONL/JSON files in memory and compiles them via `knowgraph-core` WASM.
     - **GitHub Repository (Read-Only, WASM):** Fetch any public `owner/repo` (with optional `branch` and `subpath`, e.g. `tests/fixtures/sample_kg` or `knowledge-graphs`) via GitHub Trees + Raw/Contents API directly in the browser, compiling strictly read-only via `knowgraph-core` WASM (with optional in-memory PAT input for private repos, never persisted to `localStorage`).
     - **Upload Files / Drag-and-Drop (WASM):** Multi-file `.jsonl` / `index.json` picker & drag-and-drop zone that compiles uploaded graph files in-browser via `knowgraph-core` WASM.
  2. Extend `web/js/local_fs_adapter.js` with `createLocalModeProviderFromFileMap(fileMap, sourceLabel)` so Local Directory, ZIP Archive, GitHub Repository, and Uploaded Files all share the exact same Schema v1.2.0 `knowgraph-core` WASM compiler with zero HTTP leaks.
  3. Remember the last-used GitHub repo (`owner/repo`, `branch`, `path`) in `localStorage` (non-sensitive metadata only) for 1-click reconnect.
- **DoD:** Users can load read-only knowledge graphs from Server, Google Drive, Local Directory (or `webkitdirectory`), ZIP archive, GitHub repository, or direct `.jsonl` file upload — all zero-CDN, zero `innerHTML`, and verified in `frontend-smoke.mjs` + headless Chrome E2E.

---

## Workstream 4.4 (Release `v4.4.0`) — Visual Alignment Polish & Adaptive Light/Dark/System Theming (`UX-4.4.0`)

> **Version-Tied Workstream:** Starting with `v4.4.0`, Workstream IDs map 1:1 to their target SemVer release version (`WS-4.4` → `v4.4.0`). *(Note: Sub-Workstreams `4.4.1` and `4.4.2` shipped together in `v4.4.0` (`d9dffff`); going forward, each numbered WS/Sub-WS release is cut as its own version-matched release.)*

### Sub-Workstream `4.4.1` — Visual Polish, Alignment & Sizing Audit Across All UI Elements
- **Targets:** `web/index.html`, `web/css/styles.css`, `web/js/inspector.js`, `web/js/views.js`, `web/js/sources_modal.js`, `web/js/gdrive_modal.js`, `web/js/delta_studio.js`, `tests/e2e/run.mjs`
- **Action:**
  1. **Inspector panel header alignment & button sizing:** Fix the Inspector header (`#right-inspector` header) so title, `Clear`, and `Close` buttons share identical vertical alignment, line-height, height, and compact padding — eliminating the mismatched/chunky button appearance caused by inconsistent padding/min-height rules.
  2. **Global element alignment & sizing audit:** Conduct a thorough pass across every UI surface — topbar controls & tabs, sidebar headers/filters/KPIs, inspector sections/actions, canvas floating HUDs, table headers/cells, badges/pills, form inputs, and all `<dialog>` modals (Search, Sources, Google Drive) — normalizing button heights, icon/text baselines, padding scales, border radii, and gaps across desktop, tablet, and phone viewports (while preserving comfortable `@media (pointer: coarse)` touch targets).
  3. **Visual regression & layout checks:** Verify alignment and zero overflow/clipping across target viewports in headless Chromium E2E (`tests/e2e/run.mjs`).
- **DoD:** Inspector header controls (`Clear`, `Close`, title) and all sibling UI controls across the app share crisp, consistent baselines, heights, and padding with no chunky or misaligned buttons.

### Sub-Workstream `4.4.2` — Adaptive Light/Dark/System Theming & Top-Right Dynamic Theme Switcher
- **Targets:** `web/index.html`, `web/css/styles.css`, `web/js/persistence.js`, `web/js/main.js`, `web/js/canvas.js`, `web/js/canvas_webgl.js`, `tests/e2e/run.mjs`
- **Action:**
  1. **Light & Dark theme token system:** Define a complete, high-contrast Light theme alongside the existing Dark theme using CSS custom properties (`:root` / `[data-theme="light"]` / `[data-theme="dark"]` + `@media (prefers-color-scheme: light)` when in `system` mode) and set `color-scheme: light dark` so native scrollbars, form controls, and `<dialog>` backdrops match seamlessly.
  2. **Tiny dynamic top-right theme toggle:** Add a compact icon-only button in the top-right of `.topbar` that cycles through the three states — **System** (follows OS/device `prefers-color-scheme` live via `matchMedia` listener), **Light**, and **Dark** — updating its icon dynamically (e.g., monitor/auto, sun, moon) with an accessible `aria-label` and `title` tooltip.
  3. **State persistence & zero-flash init:** Persist the selected theme preference (`"system"` default, `"light"`, or `"dark"`) in `localStorage` via `web/js/persistence.js` and apply it immediately on startup to avoid theme flicker.
  4. **Canvas & renderer theme parity:** Update Cytoscape.js (`canvas.js`) and WebGL (`canvas_webgl.js`, including 2D label overlay, node/edge colors, selection halos, and Delta Studio preview highlights) to react live when the active theme or OS color scheme changes, maintaining legible contrast in both Light and Dark modes.
- **DoD:** App defaults to matching the device's system light/dark setting, updates live on OS theme change, lets users cycle `System → Light → Dark` via the compact top-right icon button with persistence across reloads, and renders both DOM UI and graph canvases cleanly in both themes — verified in headless Chrome E2E.

---

## Workstream 4.5 (Shipped Together in `v4.5.2`) — Navigation Consolidation & Unified Workspaces (`UX-4.5`)

> **Consolidated Single Release (`v4.5.2`):** All three sub-workstreams (`WS-4.5.0`, `WS-4.5.1`, `WS-4.5.2`) were implemented, verified with full Rust + headless Chromium E2E gates (15/15 passing), and shipped together in a single release **`v4.5.2`** via `Release-As: 4.5.2`.
>
> **Strategic UX Goal:** Collapse the topbar `.nav-tabs` (`#main-nav`) from **8 fragmented tabs** (`Meta-Graph`, `Big Image`, `Subgraph`, `Table`, `Audit`, `Schema`, `Archive`, `Delta Studio`) down to **3 cohesive, high-signal workspaces**:
> 1. **Graph** (Meta-Graph + Big Image + Subgraph) — `WS-4.5.0` *(Shipped in `v4.5.2`)*
> 2. **Data** (Table + Audit + Schema) — `WS-4.5.1` *(Shipped in `v4.5.2`)*
> 3. **Delta Studio** (Draft & Deltas + Archive) — `WS-4.5.2` *(Shipped in `v4.5.2`)*

### Sub-Workstream `4.5.0` (Release `v4.5.0`) — Unified Graph View & In-Canvas Mode Switcher (`UX-4.5.0`)
- **Targets:** `web/index.html`, `web/css/styles.css`, `web/js/state.js`, `web/js/main.js`, `web/js/canvas.js`, `web/js/inspector.js`, `web/js/persistence.js`, `tests/e2e/run.mjs`
- **UX Architecture & Design:**
  - Replace the three separate topbar tabs (`Meta-Graph`, `Big Image`, `Subgraph`) in `#main-nav` with a single **`Graph`** topbar tab (`data-view="graph-workspace"` or primary `data-view="meta"` alias).
  - Add a sleek, translucent **floating segmented pill switcher** (`#canvas-mode-switcher`, `role="tablist"`, `aria-label="Graph visualization level"`) anchored in the **top-right corner of `#canvas-stage`** (positioned cleanly above/beside `#canvas-hud` and `#canvas-truncation-hud` with zero overlap across desktop, tablet, and phone viewports):
    - **Segment 1 — `Meta-Graph`** (`data-graph-mode="meta"`): Level 0 cross-graph hub overview.
    - **Segment 2 — `Big Image`** (`data-graph-mode="overview"`): Level 1 full-graph cluster/overview canvas.
    - **Segment 3 — `Subgraph`** (`data-graph-mode="graph"`, `id="graph-mode-subgraph-btn"`): Level 2 focused subgraph canvas. Remains `disabled` with an explanatory `title` tooltip (`"Select a cluster or node subgraph first"`) until a subgraph is active; when active, displays a compact indicator dot or truncated subgraph label in its tooltip so users immediately know they can toggle back to their active subgraph.
  - **Smart Context Preservation:**
    - Switching away from `Graph` (e.g., to `Data` or `Delta Studio`) and returning to `Graph` automatically restores the user's last active `graphMode` (`meta` | `overview` | `graph`) rather than resetting to `meta`.
    - Clicking `#brand-home` still jumps directly to `Graph` → `Meta-Graph` (Level 0).
    - Double-clicking a meta-hub node or clicking `Open Subgraph` in `#right-inspector` automatically switches to the `Graph` tab and activates the corresponding `overview` or `graph` segment in `#canvas-mode-switcher`.
- **Granular Implementation Checklist:**
  1. **HTML (`web/index.html`):**
     - Collapse the 3 graph `<button class="nav-btn">` elements in `#main-nav` into a single `<button class="nav-btn active" role="tab" aria-selected="true" data-view="graph-view" id="nav-graph-workspace-btn">Graph</button>`.
     - Inside `#canvas-stage`, add `<div class="canvas-mode-switcher" id="canvas-mode-switcher" role="tablist" aria-label="Graph view mode">` containing the 3 segmented buttons (`Meta-Graph`, `Big Image`, `Subgraph`).
  2. **CSS (`web/css/styles.css`):**
     - Style `.canvas-mode-switcher` as a compact floating glass/surface pill (`position: absolute; top: 10px; right: 10px; z-index: 12;`) using existing theme tokens (`--hud-bg`, `--border-subtle`, `--shadow-sm`, `--accent-tint`) so it adapts seamlessly to Light and Dark themes.
     - Ensure `#canvas-truncation-hud` (top-center or top-left) and `#canvas-hud` (bottom-left) never collide with `.canvas-mode-switcher` at `1440×900`, `768×1024`, or `390×844` (on narrow phone widths `< 480px`, use compact labels or tighter horizontal padding while preserving `@media (pointer: coarse)` touch targets).
  3. **State, Routing & Persistence (`web/js/state.js`, `web/js/main.js`, `web/js/persistence.js`):**
     - Track `state.graphMode` (`"meta"` | `"overview"` | `"graph"`) alongside `state.view` so internal canvas rendering (`meta`, `overview`, `graph`) stays clean and decoupled.
     - Preserve **100% backward compatibility** for URL hashes (`#view=meta`, `#view=overview`, `#view=graph`) and previously saved `localStorage` views by mapping them onto the `Graph` workspace + corresponding `graphMode`.
     - Add keyboard navigation (`ArrowLeft`/`ArrowRight` inside `role="tablist"` on `#canvas-mode-switcher`) and update `aria-selected` on both the topbar `Graph` tab and the active mode segment.
  4. **E2E Verification (`tests/e2e/run.mjs`):**
     - Update existing tab navigation selectors to use the unified `Graph` tab + `#canvas-mode-switcher`.
     - Add dedicated E2E assertions verifying: (a) topbar has 1 `Graph` tab instead of 3, (b) `#canvas-mode-switcher` switches between `Meta-Graph`, `Big Image`, and `Subgraph` with zero HUD overlap across desktop/tablet/phone, (c) `Subgraph` segment enables when a subgraph is opened, and (d) returning to `Graph` restores the last active `graphMode` and persists across reload.
- **DoD (`v4.5.0`):** Topbar graph navigation is unified into a single `Graph` tab with an in-canvas top-right mode switcher (`Meta-Graph` | `Big Image` | `Subgraph`), Light/Dark theme parity, zero HUD overlap on all viewports, full hash/persistence backward compatibility, and passing `just check`, `just test`, and `just e2e`.

---

### Sub-Workstream `4.5.1` (Release `v4.5.1`) — Unified Data Workspace (Table + Audit + Schema) (`UX-4.5.1`)
- **Targets:** `web/index.html`, `web/css/styles.css`, `web/js/state.js`, `web/js/main.js`, `web/js/views.js`, `web/js/persistence.js`, `tests/e2e/run.mjs`
- **UX Architecture & Design:**
  - Replace the three separate topbar tabs (`Table`, `Audit`, `Schema`) in `#main-nav` with a single **`Data`** topbar tab (`data-view="data"`).
  - Render a sticky, compact **workspace sub-tab header** (`#data-subtab-bar`, `role="tablist"`, `aria-label="Data views"`) at the top of the Data workspace panel with 3 segments:
    - **`Table`** (`data-data-subtab="table"`): Virtualized entities/edges table with row count badge (e.g., `Table (142)`).
    - **`Audit`** (`data-data-subtab="audit"`): Hygiene audit & conflict diagnostics with a dynamic severity/issue count pill (highlighted when open conflicts/warnings > 0).
    - **`Schema`** (`data-data-subtab="schema"`): Schema `v1.2.0` types, predicates, and constraints reference.
  - **Smart Context Preservation:**
    - Switching away from `Data` and back restores `state.dataSubtab` (`"table"` | `"audit"` | `"schema"`).
    - Clicking an audit alert or KPI shortcut that targets `Audit` or `Table` automatically activates the `Data` workspace and selects the matching sub-tab.
- **Granular Implementation Checklist:**
  1. **HTML (`web/index.html`):**
     - Collapse `Table`, `Audit`, and `Schema` `<button class="nav-btn">` elements in `#main-nav` into a single `<button class="nav-btn" role="tab" aria-selected="false" data-view="data" id="nav-data-btn">Data</button>`.
     - Add a wrapper/sticky sub-tab bar `#data-subtab-bar` above the `#view-stage` content area (visible only when `state.view === "data"`) with `Table`, `Audit`, and `Schema` buttons and optional count badges (built via `safe_dom.js`, zero `innerHTML`).
  2. **CSS (`web/css/styles.css`):**
     - Style `.workspace-subtab-bar` with sticky positioning (`position: sticky; top: 0; z-index: 5;`), subtle bottom border (`var(--border-subtle)`), `var(--panel)` background, and consistent 28px/24px pill height aligned with WS-4.4 sizing tokens.
     - Ensure virtualized table scroll container height recalculates cleanly below the sticky sub-tab bar with zero double scrollbars or clipped table headers.
  3. **State, Routing & Persistence (`web/js/state.js`, `web/js/main.js`, `web/js/views.js`, `web/js/persistence.js`):**
     - Add `state.dataSubtab` (`"table"` | `"audit"` | `"schema"`, default `"table"`) and persist it in `localStorage`.
     - Map legacy URL hashes (`#view=table`, `#view=audit`, `#view=schema`) and saved views seamlessly to `view: "data"` + the corresponding `dataSubtab`.
     - Update `Audit` sub-tab badge count whenever a graph loads or switches.
  4. **E2E Verification (`tests/e2e/run.mjs`):**
     - Update E2E tests for `Table`, `Audit`, and `Schema` to navigate via the `Data` tab and `#data-subtab-bar`.
     - Verify sub-tab switching, virtualized table rendering without clipping, `Audit` badge count accuracy, `localStorage` sub-tab persistence across reload, and legacy `#view=audit` / `#view=schema` hash compatibility.
- **DoD (`v4.5.1`):** `Table`, `Audit`, and `Schema` are consolidated under a single `Data` topbar tab with a sticky sub-tab bar, live count badges, intact virtualized table scrolling, hash/state backward compatibility, and passing `just check`, `just test`, and `just e2e` (released via `Release-As: 4.5.1`).

---

### Sub-Workstream `4.5.2` (Release `v4.5.2`) — Archive Consolidation into Delta Studio (`UX-4.5.2`)
- **Targets:** `web/index.html`, `web/css/styles.css`, `web/js/state.js`, `web/js/main.js`, `web/js/delta_studio.js`, `web/js/views.js`, `web/js/persistence.js`, `tests/e2e/run.mjs`
- **UX Architecture & Design:**
  - Remove the standalone `Archive` tab (`data-view="archive"`) from `#main-nav`, completing the reduction of the topbar to **3 primary tabs**: `Graph`, `Data`, `Delta Studio`.
  - Integrate **Archive** directly into **Delta Studio** (`web/js/delta_studio.js`) as a dedicated sub-tab / section (`#ds-tab-archive`) alongside the existing Delta Studio tabs (e.g., `Draft & Preview` | `History / Deltas` | `Archive`), uniting active delta authoring with read-only historical archive inspection in one workflow.
  - **Smart Context Preservation:**
    - Preserve read-only archive browsing (including path-traversal-guarded `/archive` endpoint in Server Mode and local archive files in Browser Local Mode) with identical filtering, preview, and metadata inspection.
    - Map legacy `#view=archive` URL hashes and persisted `archive` state directly to `Delta Studio` → `Archive` sub-tab.
- **Granular Implementation Checklist:**
  1. **HTML (`web/index.html`):**
     - Remove `<button class="nav-btn" role="tab" aria-selected="false" data-view="archive">Archive</button>` from `#main-nav`.
     - Verify `#main-nav` now contains exactly 3 primary tabs: `Graph`, `Data`, `Delta Studio`.
  2. **Delta Studio Integration (`web/js/delta_studio.js`, `web/js/views.js`):**
     - Add an `Archive` sub-tab inside Delta Studio's internal tab bar (using `el()` / `replaceChildrenSafe()` from `web/js/safe_dom.js` — zero `innerHTML`).
     - Move or invoke the existing `renderArchiveView()` renderer inside the Delta Studio `Archive` sub-tab container so archive data loads lazily on sub-tab activation (avoiding unnecessary fetches when only authoring drafts).
     - Ensure switching between Delta Studio's `Draft` and `Archive` sub-tabs preserves unsaved draft operations in memory/state without data loss.
  3. **State, Routing & Persistence (`web/js/state.js`, `web/js/main.js`, `web/js/persistence.js`):**
     - Add `state.deltaStudioTab` (default `"draft"`, supporting `"archive"`) and persist it in `localStorage`.
     - Remove `"archive"` from top-level `VALID_TOP_VIEWS` while aliasing `#view=archive` → `{ view: "delta-studio", deltaStudioTab: "archive" }`.
  4. **E2E Verification (`tests/e2e/run.mjs`):**
     - Verify `#main-nav` has exactly 3 tabs (`Graph`, `Data`, `Delta Studio`) with zero overflow on phone (`390×844`), tablet (`768×1024`), and desktop (`1440×900`).
     - Verify opening `Delta Studio` → `Archive` sub-tab loads and displays archive entries cleanly, switching back to `Draft` preserves in-progress draft ops, and `#view=archive` deep-link routes to `Delta Studio` → `Archive`.
- **DoD (`v4.5.2`):** Topbar is streamlined to 3 primary tabs (`Graph`, `Data`, `Delta Studio`), `Archive` lives cleanly inside Delta Studio with lazy loading and draft preservation, legacy `#view=archive` links work, and `just check`, `just test`, and `just e2e` all pass (released via `Release-As: 4.5.2`).

---

### Sub-Workstream `4.5.3` (Release `v4.5.3`) — Segmented Tab Visual Polish & Dynamic Rolling Selection Indicator (`UX-4.5.3`)
- **Targets:** `web/css/styles.css`, `web/js/tab_indicator.js` `[NEW]`, `web/js/main.js`, `web/js/delta_studio.js`, `web/index.html`, `tests/e2e/run.mjs`
- **Problem Statement (Post-`v4.5.2` Visual & Interaction Audit):**
  1. **Unwanted bottom underlines on active sub-tabs & mode buttons:** `.canvas-mode-btn[aria-selected="true"]::after` (`styles.css:775–785`) and `.workspace-subtab-btn[aria-selected="true"]::after` (`styles.css:956–966`, plus responsive overrides at `1817–1834`) render a `border-bottom: 2px solid var(--accent)` underline inside the button box, clashing with the clean bordered-surface aesthetic of `.nav-btn` and sibling controls.
  2. **Overly rounded pill geometry (`border-radius: 999px`):** `.canvas-mode-switcher` (`730`), `.canvas-mode-btn` (`746`), and `.workspace-subtab-btn` (`926`) use full-capsule `999px` rounding, whereas the rest of the site consistently uses crisp `6px` radii on buttons/tabs (`.nav-btn`, `.btn`, inputs) and `8px` radii on containers/HUDs (`.canvas-hud`, `.canvas-truncation-hud`, cards).
  3. **Transient full-button highlight flash on click:** Clicking a tab or sub-tab momentarily flashes the full button background/outline before the target view renders (caused by `:hover` / browser tap-highlight / per-button background transitions combined with async view switching before active state settles, and `font-weight: 500 → 600` shift on `.workspace-subtab-btn[aria-selected="true"]` causing subtle width jitter).
  4. **Static selection transitions:** Active selection jumps instantaneously between sibling tabs instead of dynamically rolling/gliding from the previously active tab to the newly selected tab.
- **UX Architecture & Design:**
  - **Zero Underlines, Site-Matched Rounding:**
    - Remove all `::after` bottom-border underlines from `.canvas-mode-btn` and `.workspace-subtab-btn` (including responsive media-query rules).
    - Harmonize corner radii with the site's design system:
      - Outer segmented containers (`.canvas-mode-switcher`, `.nav-tabs` / `.workspace-subtab-bar` track): `border-radius: 8px` (matching `.canvas-hud` and `.canvas-truncation-hud`).
      - Tab buttons (`.nav-btn`, `.canvas-mode-btn`, `.workspace-subtab-btn`) and the sliding active indicator: `border-radius: 6px` (matching `.nav-btn` and `.btn`), keeping `6px` / `4px` on compact badges (`.subtab-badge`) instead of full `999px` pills where appropriate.
    - Keep `font-weight: 500` constant across inactive and active states (no `500 → 600` weight jump) so tab widths never reflow or jitter during selection transitions.
    - Maintain non-color accessibility (WCAG 1.4.1 & `forced-colors: active`) via crisp `1px solid var(--accent-border-strong)` / `Highlight` border on the active sliding indicator rather than an underline.
  - **Eliminate Click Flash & Instant Visual Feedback:**
    - Set `-webkit-tap-highlight-color: transparent;` on all tab/segmented buttons (`.nav-btn`, `.canvas-mode-btn`, `.workspace-subtab-btn`) and scope focus rings strictly to `:focus-visible` (never `:focus` on pointer click).
    - Replace heavy full-button `:hover` background fills on segmented tabs with a subtle text-color lift (`color: var(--text)`) and ultra-light hover tint (`transparent` or `color-mix`/subtle surface) so clicking never produces a full-button flash before the indicator arrives.
    - Update `aria-selected`, `.active`, and the sliding indicator geometry **synchronously inside the click/keydown handler** (before any `await api.*` fetch resolves) so selection feedback is immediate with zero pre-open lag or flash.
  - **Dynamic Rolling Selection Indicator (`web/js/tab_indicator.js`):**
    - Add a tiny, zero-dependency, zero-`innerHTML` ES module `web/js/tab_indicator.js` (`initRollingTabIndicator(tablistEl, options)`) that attaches a single non-interactive `<span class="tab-roll-indicator" aria-hidden="true">` (created via `el()` from `web/js/safe_dom.js`) behind the buttons inside each `role="tablist"`:
      1. `#main-nav` (`Graph`, `Data`, `Delta Studio`)
      2. `#canvas-mode-switcher` (`Meta-Graph`, `Big Image`, `Subgraph`)
      3. `#data-subtab-bar` (`Table`, `Audit`, `Schema`)
      4. `#ds-subtab-bar` (`Draft & Deltas`, `Archive`)
    - Position and size the indicator using GPU-composited transforms and CSS custom properties (`--tab-ind-x`, `--tab-ind-y`, `--tab-ind-w`, `--tab-ind-h`):
      - `transform: translate3d(var(--tab-ind-x, 0px), var(--tab-ind-y, 0px), 0); width: var(--tab-ind-w, 0px); height: var(--tab-ind-h, 0px);`
      - Smooth, natural rolling transition (`transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1), width 220ms cubic-bezier(0.22, 1, 0.36, 1), opacity 150ms ease;`).
      - Suppress initial-paint animation on first layout (apply `.has-indicator-ready` after the first frame) so the indicator snaps cleanly on initial load/workspace reveal and only glides when rolling between tabs.
      - Observe container/tab resizes and badge count updates via `ResizeObserver` + `MutationObserver` (watching `aria-selected` and badge text changes) so the indicator stays pixel-aligned when `#data-subtab-table-badge` / `#data-subtab-audit-badge` counts update or when the viewport resizes/rotates.
      - Respect `@media (prefers-reduced-motion: reduce)` by disabling indicator transitions (`transition: none`).
      - Ensure the indicator works seamlessly in both **Light** and **Dark** themes (`--card` / `--accent-tint` + `--accent-border-strong` + `--shadow-xs`) and inside horizontally scrollable tab bars on narrow phones (`390×844`).
- **Granular Implementation Checklist:**
  1. **CSS (`web/css/styles.css`):**
     - Remove `.canvas-mode-btn[aria-selected="true"]::after`, `.canvas-mode-btn.active::after`, `.workspace-subtab-btn[aria-selected="true"]::after`, `.workspace-subtab-btn.active::after`, and their `@media (max-width: 480px)` overrides.
     - Update `.canvas-mode-switcher` to `border-radius: 8px`, `.canvas-mode-btn` and `.workspace-subtab-btn` to `border-radius: 6px`, and remove `font-weight: 600` shift on active `.workspace-subtab-btn`.
     - Add `-webkit-tap-highlight-color: transparent`, refine `:hover` / `:active` states so clicking never flashes the whole button, and move active fill/border from individual buttons onto `.tab-roll-indicator` (with graceful static fallback when `.has-rolling-indicator` is absent).
     - Style `.tab-roll-indicator` (`position: absolute; top: 0; left: 0; z-index: 0; pointer-events: none; border-radius: 6px;`) with `z-index: 1` on tab buttons and Light/Dark/High-Contrast (`@media (forced-colors: active)`) parity + `@media (prefers-reduced-motion: reduce)` instant snap.
  2. **Rolling Indicator Controller (`web/js/tab_indicator.js` `[NEW]`, `web/js/main.js`, `web/js/delta_studio.js`):**
     - Implement `initRollingTabIndicator(container)` and `syncRollingTabIndicator(container, { immediate })` using `safe_dom.js` `el()` (zero `innerHTML`).
     - Wire into `#main-nav`, `#canvas-mode-switcher`, `#data-subtab-bar` in `main.js`, and `#ds-subtab-bar` in `delta_studio.js`.
     - Trigger synchronous indicator updates on click / keyboard navigation before async data fetches, and re-sync on `ResizeObserver`, badge updates, and workspace reveal (removing `hidden`).
  3. **E2E Verification (`tests/e2e/run.mjs`):**
     - Verify zero `::after` underline (`content === "none"`) on active `.canvas-mode-btn` and `.workspace-subtab-btn`.
     - Verify computed `border-radius` matches site scale (`6px` on tab buttons, `8px` on `.canvas-mode-switcher` — never `999px`).
     - Verify `.tab-roll-indicator` exists in `#main-nav`, `#canvas-mode-switcher`, `#data-subtab-bar`, and `#ds-subtab-bar`, aligns pixel-accurately with the active tab's bounding box before and after switching tabs, and updates cleanly across desktop (`1440×900`), tablet (`768×1024`), and phone (`390×844`) viewports in both Light and Dark themes.
- **DoD (`v4.5.3`):** Zero underlines on segmented/sub-tab buttons, site-consistent `6px`/`8px` border radii, zero click-flash highlight artifacts, smooth dynamic rolling selection indicator across all 4 tab groups (respecting `prefers-reduced-motion` and Light/Dark themes), zero `innerHTML` sinks, and passing `just check`, `just test`, and `just e2e` (released via `fix(ui): ...` + `Release-As: 4.5.3`).

---

## v4.0.0 Verification Gate

```bash
# 1. Rust workspace (default, no-default-features, sqlite-cold-store, wasm32)
(cd rust && cargo clippy --workspace --all-targets -- -D warnings)
(cd rust && cargo test --workspace)
(cd rust && cargo test -p knowgraph-rs --no-default-features)
(cd rust && cargo test -p knowgraph-rs --features sqlite-cold-store)
(cd rust && cargo check -p knowgraph-core --features wasm --target wasm32-unknown-unknown)

# 2. Zero-Python repository check, frontend syntax, smoke & headless browser E2E
test -z "$(find . -name '*.py' -not -path './.git/*' -not -path './target/*')"
node --check web/js/*.js
node scripts/frontend-smoke.mjs
# Headless browser E2E & multi-viewport responsive matrix (WS-4.5.3 / WS-4.6.4)

# 3. Unified Rust Docker build & release-please manifest check
docker build -t knowgraph-app:4.0.0 .
```
