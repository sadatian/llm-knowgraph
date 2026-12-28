# `llm-knowgraph` — Implementation Plan `v4.0.0` (Post-v3 Hardening, Single-Runtime Consolidation, WASM & Scale)

- **Document Version:** `4.0.0-draft` (Post-`v3.0.0` GA Roadmap)
- **Date:** 2026-12-28
- **Status:** `[PLANNED — POST v3.0.0 GA]`
- **Versioning Governance:** Follows **Semantic Versioning 2.0.0 + Conventional Commits 1.0.0** established at `v3.0.0` GA (non-breaking workstreams may ship early as `3.1.0` / `3.2.0`; breaking removals such as retiring the Python HTTP server and relocating static assets trigger `4.0.0`).
- **Inputs:**
  - Master Combined Ledger: [`docs/red-team-remediations-combined.md`](./red-team-remediations-combined.md)
  - Pre-Release Gate: [`docs/implementation-plan-v3-prerelease.md`](./implementation-plan-v3-prerelease.md)
  - Historical Specs: [`docs/implementation-plan-v2.md`](./implementation-plan-v2.md), [`docs/implementation-plan-v3.md`](./implementation-plan-v3.md)

---

## 0. Scope & Strategic Theme

`v4.0.0` collects every **Low-priority** hardening item (`REM-030` – `REM-037`) alongside the **non-critical heavy lifts** intentionally deferred from the `v3.0.0` release gate (`REM-012b`, `REM-014b`, `REM-016`, `REM-018`, `REM-028`, `REM-029`).

### Release-Train Split (Conventional Versioning Friendly)
Because `v3.0.0` adopts SemVer + Conventional Commits, non-breaking workstreams can ship incrementally as `v3.x.0` minor releases before cutting the breaking `v4.0.0` major release:

| Workstream | Theme | Canonical IDs | SemVer Impact | Suggested Release |
| :--- | :--- | :--- | :---: | :---: |
| **WS-4.1** | Automated Conventional Releases, Supply-Chain & Operational Polish | `REM-030`, `REM-031`, `REM-032`, `REM-037` | `feat` / `chore` | `v3.1.0` or `v4.0.0` |
| **WS-4.2** | Single-Runtime Consolidation, Static Asset Move & Python HTTP Retirement | `REM-034`, `REM-035`, `REM-036`, *(resolves `REM-018`, `REM-028`)* | **`BREAKING CHANGE`** | **`v4.0.0`** |
| **WS-4.3** | Scale Engine v4 (`SearchIndex` Partitioning, Cold-Store FTS5 & CSR Analytics) | `REM-012b`, `REM-016` | `perf` / `feat` | `v3.2.0` or `v4.0.0` |
| **WS-4.4** | True Browser WASM Local Mode (`knowgraph-core` → `wasm32`) | `REM-014b`, `REM-037` | `feat` | `v3.2.0` or `v4.0.0` |
| **WS-4.5** | Next-Gen Frontend UX (WebGL Visual Parity, Virtualized Table) & Headless Browser E2E | `REM-029`, `REM-033`, `REM-037` | `feat` / `test` | `v3.2.0` or `v4.0.0` |

```mermaid
flowchart LR
    V3["v3.0.0 GA<br/>(SemVer + Conventional Commits)"] --> WS41["WS-4.1: release-please,<br/>Docker Digests & Polish"]
    WS41 --> WS43["WS-4.3: Per-Slug SearchIndex,<br/>Cold-Store FTS5 & CSR"]
    WS41 --> WS44["WS-4.4: True wasm-bindgen<br/>Browser Local Mode"]
    WS41 --> WS45["WS-4.5: Full WebGL UX,<br/>Virtualized Table & Playwright"]
    WS43 & WS44 & WS45 --> WS42["WS-4.2 (BREAKING):<br/>Top-Level web/ & Retire<br/>Python HTTP Server → v4.0.0"]
```

---

## Workstream 4.1 — Automated Conventional Release Pipeline, Supply-Chain & Operational Polish

### Task `4.1.1` — Automate Post-`3.0.0` Conventional Releases (`release-please` + `commitlint`) (`REM-037`)
- **Targets:** `.github/workflows/release-please.yml` `[NEW]`, `.github/workflows/commitlint.yml` `[NEW]`, `release-please-config.json` `[NEW]`, `.release-please-manifest.json` `[NEW]`, `CHANGELOG.md` `[NEW]`
- **Action:**
  1. Configure `release-please` with `extra-files` synchronized across:
     - `rust/Cargo.toml` (`[workspace.package] version`)
     - `pyproject.toml` (`version`)
     - `src/knowgraph_app/__init__.py` (`__version__`, `COMPILER_VERSION`)
     - `docker-compose.yml` & `deploy/cloud-run.yaml` (`knowgraph-app:<version>`)
  2. Add a lightweight `commitlint` (or regex PR title check) workflow enforcing Conventional Commits (`feat:`, `fix:`, `perf:`, `docs:`, `chore:`, `refactor:`, `test:`, `ci:`, `feat!:`) on PRs targeting `main`.
  3. Generate and maintain `CHANGELOG.md` automatically from commit history starting at `v3.0.0`.
- **DoD:** Opening a PR with `feat:` auto-opens/updates a Release PR bumping `3.0.0` → `3.1.0` across all lockstep manifests and passes `tests/test_version_alignment.py`.

---

### Task `4.1.2` — Pin Docker Base Image Digests (`@sha256:...`) & `uv` Version (`REM-030`)
- **Targets:** `Dockerfile.render` (lines 4–26), `Dockerfile` (lines 4–28, until retired in `WS-4.2`), `.github/dependabot.yml` `[NEW]`
- **Action:**
  1. Pin `rust:1-slim-bookworm` and `gcr.io/distroless/cc-debian12:nonroot` by immutable `@sha256:...` digest.
  2. While `Dockerfile` still exists, pin `python:3.12-slim@sha256:...` and `pip install --no-cache-dir uv==<pinned-version>`.
  3. Enable Dependabot (or Renovate) for `docker`, `cargo`, `uv`, and `github-actions` ecosystems so pinned SHAs stay fresh automatically.
- **DoD:** Zero mutable floating Docker base tags remain; container builds are reproducible bit-for-bit.

---

### Task `4.1.3` — Move `KNOWGRAPH_METRICS_TOKEN` Into `AppConfig` (`REM-031`)
- **Targets:** `rust/knowgraph-rs/src/config.rs`, `rust/knowgraph-rs/src/api/routes.rs` (line 66)
- **Action:** Add `pub metrics_token: Option<String>` to `AppConfig` (parsed once in `AppConfig::from_env()`), eliminating the per-request `std::env::var("KNOWGRAPH_METRICS_TOKEN")` syscall inside `get_metrics()`.
- **DoD:** `rg "KNOWGRAPH_METRICS_TOKEN" rust/` appears only in `config.rs` and tests; `tests/metrics.rs` passes.

---

### Task `4.1.4` — Sync `state.build_error` in `post_reload` on `default_ctx` (`REM-032`)
- **Targets:** `rust/knowgraph-rs/src/api/routes.rs` (lines 1264–1287)
- **Action:** When `POST /api/v1/reload` targets `default_ctx`:
  - On success: set `*state.build_error.write() = None`.
  - On failure: set `*state.build_error.write() = Some(err.0.clone())`.
- **DoD:** Integration test verifies `/api/v1/health` clears a prior `build_error` immediately after a successful `POST /api/v1/reload`.

---

## Workstream 4.2 — Single-Runtime Consolidation, Static Asset Move & Python HTTP Retirement (`BREAKING → v4.0.0`)

### Task `4.2.1` — Consolidate Static Assets & Retire Python HTTP Server (`REM-035`, resolves `REM-018` & `REM-028`)
- **Targets:**
  - `src/knowgraph_app/static/` → `web/` (or top-level `static/`)
  - `Dockerfile.render` → unified `Dockerfile` (retiring the deprecated Python `Dockerfile`)
  - `render.yaml`, `deploy/cloudbuild.yaml`, `docker-compose.yml`, `.github/workflows/ci.yml`
  - `scripts/run-wsl.sh`, `scripts/run-windows.ps1`, `scripts/run-windows.bat`
  - `src/knowgraph_app/api/`, `src/knowgraph_app/auth/` (deprecate/remove HTTP server, keeping Python strictly as an optional library/test harness if desired, or fully Rust-only runtime)
- **Action:**
  1. Move `src/knowgraph_app/static/` to top-level `web/` so Rust Docker builds and local binaries have zero Python directory coupling.
  2. Rename `Dockerfile.render` to `Dockerfile` (single canonical multi-stage Rust distroless Dockerfile) and update `render.yaml`, `deploy/cloudbuild.yaml`, `docker-compose.yml`, and `.github/workflows/ci.yml`.
  3. Update `scripts/run-wsl.sh`, `scripts/run-windows.ps1`, and `scripts/run-windows.bat` to launch `knowgraph-rs` (with prebuilt release binary download or `cargo build --release`).
  4. Formally retire the Python HTTP server — permanently closing the dual-runtime parity drags `REM-018` (`?max_nodes`/`?rank` on Python) and `REM-028` (`repr(tuple)` vs pipe-delimited `global_hash`/`ETag`).
- **DoD:** Single `Dockerfile`, single top-level `web/` asset directory, zero Python runtime dependency in production or local launchers.

---

### Task `4.2.2` — Full `README.md` Accuracy & Hygiene Pass (`REM-034`)
- **Targets:** `README.md` (lines 403–405, 436, 455–457, 502, 569, 600, 615)
- **Action:**
  1. Remove stale claims about CDN Cytoscape bundles (`L436`, `L615`) and document vendored zero-CDN `/static/vendor/` assets.
  2. Remove stale claim that `Dockerfile` defines a `HEALTHCHECK` (`L455`).
  3. Update the repository tree (`L457`) to reflect `docs/`, `rust/`, `deploy/`, `web/`, `render.yaml`, and unified `Dockerfile`.
  4. Move **Google Cloud Run** under the canonical Rust deployment section (`L569`).
  5. Replace contradictory `<20 MB` / *"not measured"* statements (`L502`, `L600`) with measured container image size (`45.8 MiB`) and binary size metrics.
  6. Update REST API table (`L403-405`) with `?max_nodes=&rank=` and `include_record=false`.
- **DoD:** Zero contradictory or outdated v2 claims remain in `README.md`.

---

### Task `4.2.3` — Search Modal Placeholder & Historical v2 Spec Cleanup (`REM-036`)
- **Targets:** `web/index.html` (formerly `src/knowgraph_app/static/index.html:164`), `docs/implementation-plan-v2.md`
- **Action:**
  1. Change search modal placeholder from `(SQLite FTS5)` to `(BM25 full-text search)`.
  2. Add a brief header note in `docs/implementation-plan-v2.md` marking Phase 4.5 `[COMPLETED]` and noting that Sections 5/6/9.2 were implemented as a Paginated Table Explorer (upgraded to virtualized scrolling in `Task 4.5.2`).
- **DoD:** Copy accurately reflects the canonical Rust BM25 search engine and historical v2 records match reality.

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
     - `wasm_compile_workspace(files_json)` → deterministic Schema v1.1.1 fold (all 7 ops, deep-merge, set-union, null-delete, symmetric `src < dst`, `delta_collision`, `_lineage`) + `force`/`hierarchical`/`concentric` layouts + cross-graph `meta.edges` + `index_drift`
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

## v4.0.0 Verification Gate

```bash
# 1. Rust workspace (default, no-default-features, sqlite-cold-store, wasm32)
(cd rust && cargo clippy --workspace --all-targets -- -D warnings)
(cd rust && cargo test --workspace)
(cd rust && cargo test -p knowgraph-rs --no-default-features)
(cd rust && cargo test -p knowgraph-rs --features sqlite-cold-store)
(cd rust && cargo check -p knowgraph-core --features wasm --target wasm32-unknown-unknown)

# 2. Frontend syntax, version alignment & headless browser E2E
node --check web/js/*.js
pytest tests/test_version_alignment.py -v
# Playwright / headless E2E suite (WS-4.5.3)

# 3. Unified Docker build & release-please manifest check
docker build -t knowgraph-app:4.0.0 .
```
