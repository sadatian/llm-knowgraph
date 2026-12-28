# Red Team Alignment Audit Report — `llm-knowgraph`

- **Audit Date:** 2026-12-28
- **Repository:** `/home/antigravity/sadatian/llm-knowgraph`
- **Canonical Reference Plans:**
  - `docs/implementation-plan-v2.md` (v2.0 / v2.0.1 / Phase 1–4.5 + Section 13 Rust Pico)
  - `docs/implementation-plan-v3.md` (v3.0 Phases 5–11, Decisions `D1–D3`)
- **Audit Mode:** Strictly read-only, adversarial cross-artifact alignment verification (zero source/config/test modifications)

---

## 1. Executive Summary & Alignment Scorecard

While `llm-knowgraph` has strong core fundamentals (strictly read-only `knowledge-graphs/` posture, zero-CDN vendored frontend, zero executable `innerHTML` sinks, solid PKCE/CSRF foundations, and fast Rust/Python AOT pipelines), this red-team alignment audit uncovered **26 verified alignment drifts** across plans, runtimes, frontend/backend contracts, deployment blueprints, CI workflows, and documentation.

Most critically, **4 P0 alignment failures** cause immediate production or platform breakages if deployed or installed as documented:
1. **Multi-replica Cloud Run (`maxScale > 1`) is broken** despite `deploy/cloud-run.yaml` and Phase `10.3.1` claiming it is unlocked: `auth_routes.rs` mutates session state in RAM without persisting to `UpstashRedisSessionStore`, and OAuth PKCE `pending` transactions remain local-only.
2. **All three cloud blueprints (`render.yaml`, `deploy/cloud-run.yaml`, `deploy/cloudbuild.yaml`) lock out 100% of users out of the box** by setting `KNOWGRAPH_REQUIRE_AUTH=true` without configuring `KNOWGRAPH_GDRIVE_CLIENT_ID` / `_SECRET` / `_REDIRECT_URI`.
3. **Python `Dockerfile` dropped `--extra gdrive`** (Task `8.2.2`) on the false premise that `_RestDriveService` handles headless Drive, breaking `KNOWGRAPH_GDRIVE_TOKEN_JSON`, `KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT`, and Cloud ADC in containerized Python deployments.
4. **Windows installation is broken** because `pyproject.toml` replaced `uvicorn[standard]` with unconditional `uvloop>=0.21.0` (which does not support Windows).

### Alignment Scorecard by Dimension

| Alignment Dimension | Status | Critical | High | Medium | Low | Total |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **1. Plan vs. Code (v2 & v3)** | **Drifted** | 1 | 4 | 1 | 1 | **7** |
| **2. v2 vs. v3 Continuity & Regressions** | **Regressed** | 2 | 1 | 0 | 0 | **3** |
| **3. Python vs. Rust Dual-Runtime Parity** | **Diverged** | 0 | 2 | 4 | 1 | **7** |
| **4. Frontend vs. Backend Contracts** | **Broken (2 features)** | 0 | 2 | 0 | 1 | **3** |
| **5. Config, Env, CLI, Deploy, CI & Docs** | **Drifted** | 1 | 0 | 3 | 2 | **6** |
| **Total Verified Alignment Findings** | — | **4** | **9** | **8** | **5** | **26** |

*(Note: Several findings span multiple dimensions; each finding is counted once under its primary dimension above and cross-referenced in the detailed sections below.)*

---

## 2. Plan-vs-Code Architectural & Behavioral Drift Findings

### [ALN-C1] `CRITICAL` — Multi-Replica Session Persistence Bypassed by `auth_routes.rs` & OAuth PKCE `pending` Map Remains Local-Only
- **Plan Reference:** `docs/implementation-plan-v3.md` Task `10.3.1` (lines 286–289), `deploy/cloud-run.yaml:14-18,70-81`
- **Code Evidence:**
  - `rust/knowgraph-rs/src/auth/session.rs:444-466` implements write-through helpers `SessionManager::set_selected_folder()` and `SessionManager::set_active_mode()` that call `self.persist_session(session).await`, and tests them in `multi_replica_session_handoff_and_deletion_via_external_store` (`session.rs:703-709`).
  - **Side-by-Side Mismatch 1 (Folder selection & mode switching never persisted):**
    - `rust/knowgraph-rs/src/api/auth_routes.rs:440-445` (`post_gdrive_select_folder`) mutates `sess.inner.lock().await` directly (`selected_folder_id`, `selected_folder_name`, `active_mode = "gdrive"`) and **never calls** `state.session_manager.set_selected_folder()` / `set_active_mode()` / `persist_session()`.
    - `rust/knowgraph-rs/src/api/auth_routes.rs:480-483` (`post_gdrive_use_local`) mutates `inner.active_mode = "local"` directly and **never calls** `set_active_mode()` or `persist_session()`.
  - **Side-by-Side Mismatch 2 (OAuth PKCE transactions not shared across replicas):**
    - `rust/knowgraph-rs/src/auth/session.rs:67,252-305` stores `pending: RwLock<HashMap<String, PendingOAuthState>>` strictly in local RAM. `create_oauth_transaction()` and `consume_oauth_transaction()` never touch `external_store`.
- **Impact:** Raising `maxScale > 1` on Cloud Run with Upstash Redis (as explicitly documented in `deploy/cloud-run.yaml:15-17`) causes OAuth callbacks landing on another replica to fail with `/#gdrive-error=oauth_failed`, and causes post-login folder selections to vanish on cross-replica requests (re-hydrating stale `active_mode: "local", selected_folder_id: None`).

### [ALN-H1] `HIGH` — Task `10.2.3` Visual Canvas Diffing in Delta Studio Is Dead Code Due to Payload Contract Mismatch
- **Plan Reference:** `docs/implementation-plan-v3.md` Task `10.2.3` (lines 279–282)
- **Code Evidence:**
  - Frontend `src/knowgraph_app/static/js/delta_studio.js:281-292` checks:
    ```js
    const dry = res.dry_run;
    const preview = res.preview || dry;
    const hasPreviewIds = preview && (
      (Array.isArray(preview.added_ids) && preview.added_ids.length > 0) ||
      (Array.isArray(preview.updated_ids) && preview.updated_ids.length > 0) ||
      (Array.isArray(preview.conflict_ids) && preview.conflict_ids.length > 0)
    );
    ```
  - **Backend Python (`src/knowgraph_app/engine/delta_studio.py:436-468`)** returns ONLY `{ valid, suggested_filename, suggested_relpath, errors, warnings, compiled_jsonl, dry_run: { before, after, op_outcomes } }`.
  - **Backend Rust (`rust/knowgraph-core/src/delta_studio.rs:579-604`)** returns the exact same shape — **zero `preview`, `added_ids`, `updated_ids`, or `conflict_ids` fields**.
  - Additionally, while on `delta-studio` view, `#canvas-stage` is hidden (`src/knowgraph_app/static/js/main.js:398`), and switching back to `graph` view calls `renderSubgraph(skel)` (`main.js:423`), which destroys and recreates Cytoscape, erasing any preview classes even if they were applied.
- **Impact:** `applyDeltaPreviewDiff()` is never invoked against either real backend; visual canvas diffing never renders in production.

### [ALN-H2] `HIGH` — Task `10.3.3` / `11.3` "WASM Local Mode" Uses a Divergent Pure-JS Reimplementation (Zero WASM) & Breaks Section 6 Fold Semantics
- **Plan Reference:** `docs/implementation-plan-v3.md` Task `10.3.3` (lines 296–299) & Task `11.3` (lines 325–327); `docs/implementation-plan-v2.md` Section 7.2 (lines 251–256)
- **Code Evidence:**
  - `rust/knowgraph-core/Cargo.toml` has no `wasm-bindgen` dependency, `rust/knowgraph-core/src/lib.rs` exports zero `#[wasm_bindgen]` or `extern "C"` symbols, and no `.wasm` artifact is built or loaded anywhere in `src/knowgraph_app/static/`.
  - Instead, `src/knowgraph_app/static/js/local_fs_adapter.js:234-290,364` reimplements a simplified pure-JS engine that violates v2 Section 7.2 invariants:
    1. **Delta sort order (`local_fs_adapter.js:364`):** Sorts by `filename` only, NOT `(_delta_meta.created_at ASC, filename ASC)`.
    2. **`update_node` (`local_fs_adapter.js:250-253`):** Shallow spread `{ ...existing.record, ...payload }` overwrites nested `properties` dicts (instead of deep-merge), overwrites `aliases`/`tags`/`xrefs` (instead of set-union), ignores explicit `null` key deletion, and never emits `delta_collision` conflicts.
    3. **`add_edge` (`local_fs_adapter.js:254-263`):** Does not canonicalize `src < dst` on symmetric edges and does not distinguish exact duplicates from colliding payloads.
    4. **Layouts (`local_fs_adapter.js:214-232,457`):** Uses a single circular ring for all layouts (`force`, `hierarchical`, `concentric`).
  - **Cross-source leakage (`src/knowgraph_app/static/js/api.js:166-205`):** Five API methods (`api.replay`, `api.raw`, `api.archiveFile`, `api.reload`, `api.validateDeltaDraft`) do **not** check `localModeProvider` and fall through to HTTP `/api/v1/*`.
- **Impact:** In browser-only Local Mode, folded graph state can silently diverge from Python/Rust on deltas, and clicking **View Raw JSONL**, **Delta Scrubber**, **Archive Diff**, or **Delta Studio** hits the backend HTTP server (causing `401`/`404` or mixing remote server data into a local folder session).

### [ALN-H6] `HIGH` — Rust Lazy Secondary Layouts (`hierarchical` / `concentric`) Run Synchronously on Tokio Async Worker Thread
- **Plan Reference:** `docs/implementation-plan-v3.md` Task `7.3.3` (line 41): *"compute and memoize `'hierarchical'` and `'concentric'` lazily on first request (offloaded via `spawn_blocking`)."*
- **Code Evidence:**
  - `rust/knowgraph-rs/src/api/routes.rs:445` (`get_graph_skeleton`) calls `mdata.get_skeleton(&q.layout, state.config.precompress_gzip)` directly inside the async Axum handler without `tokio::task::spawn_blocking`.
  - `rust/knowgraph-rs/src/store/compiled.rs:160-188` (`ModeData::get_skeleton`) runs `compute_layout_coords(...)`, `serde_json::from_slice(...)`, `hydrate_skeleton_layout(...)`, and `PrecompressedBytes::from_json(...)` (gzip compression) synchronously on the Tokio worker thread.
- **Impact:** First-request `hierarchical` or `concentric` layout on a large graph blocks the async runtime, contradicting Task `7.3.1` / `7.3.3` non-blocking guarantees.

### [ALN-H9] `HIGH` — Cold Store `search_cold_store()` & `CsrTopology` Built in RAM but Never Queried by Any API Route
- **Plan Reference:** `docs/implementation-plan-v3.md` Task `10.1.2` & Task `11.2` (lines 257–260, 321–323)
- **Code Evidence:**
  - `rust/knowgraph-rs/src/store/compiled.rs:126,1350` builds `csr_topology: CsrTopology` for every `ModeData` alongside `skeleton_edges` AND `incident_edges` (increasing RAM rather than replacing them). Zero production code reads `csr_topology` (only unit tests at `compiled.rs:1537-1568`).
  - `rust/knowgraph-rs/src/store/compiled.rs:154-156` exposes `ModeData::search_cold_store()`, which is only called in unit tests (`compiled.rs:1598,1648`). `GET /api/v1/search` (`routes.rs:1071`) and `list_records(q=...)` continue querying the full in-memory `SearchIndex`.
- **Impact:** At 50k+ scale, `CsrTopology` adds redundant heap overhead, and `SqliteColdStore`'s FTS5 table is populated during compile without ever serving live search traffic.

### [ALN-M6] `MEDIUM` — Session Envelope Encryption Reuses Raw `secret_bytes` Without Domain Separation
- **Plan Reference:** `docs/implementation-plan-v3.md` Hard Invariant (line 40) & Task `10.3.1` (line 289)
- **Code Evidence:** `rust/knowgraph-rs/src/auth/session.rs:230,786-800` uses the exact same 32-byte `secret_bytes` for: (1) cookie HMAC-SHA256 signing (`sign`/`unsign`), (2) SHA-256-CTR keystream generation (`keystream_xor`), and (3) encrypt-then-MAC authentication (`HmacSha256::new_from_slice(key)`).
- **Impact:** Violates cryptographic key-separation hygiene; independent subkeys (`HKDF` or `SHA-256(master || domain_label)`) should be derived for cookie MAC, encryption, and envelope MAC.

### [ALN-L3] `LOW` — Task `8.4.1` Static Asset Consolidation Marked `[COMPLETED]` While Still Deferred to v3.2
- **Plan Reference:** `docs/implementation-plan-v3.md` Task `8.4.1` (line 203): *"Verification: Single source of truth for static assets (`web/` or `static/`), unified `Dockerfile`"*
- **Code Evidence:** Static assets remain under `src/knowgraph_app/static/`, and both `Dockerfile` and `Dockerfile.render` remain in the repository root (`README.md:508` defers consolidation to `v3.2 / post-Phase 9`).

---

## 3. v2-vs-v3 Continuity & Regression Analysis

### [ALN-C3] `CRITICAL` — Python `Dockerfile` Dropped `--extra gdrive` (Task `8.2.2`), Breaking All Server-Wide Headless Google Drive Auth (v2.0.1 Regression)
- **v2 Invariant:** `docs/implementation-plan-v2.md` Section 12 (lines 373–374) — Python container supports `KNOWGRAPH_GDRIVE_TOKEN_JSON`, `KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT`, and Cloud ADC (`google.auth.default()`).
- **v3 Regression:** `docs/implementation-plan-v3.md` Task `8.2.2` (line 171) & `Dockerfile:24-25`:
  ```dockerfile
  # Install project into isolated venv (no uv/pip needed in runtime image; _RestDriveService handles read-only Drive)
  RUN uv sync --frozen --no-dev
  ```
- **Code Evidence:** `src/knowgraph_app/storage/gdrive.py:449-453,553,742` uses `_RestDriveService` **only** when `access_token_provider` is supplied (browser per-user OAuth2). Every server-wide headless auth method (`_resolve_credentials`, `_get_service`, `read_bytes`) unconditionally imports `google.auth`, `google.oauth2.credentials`, `google.oauth2.service_account`, and `googleapiclient.discovery`.
- **Impact:** Containerized Python deployments (`Dockerfile`, `docker-compose.yml:19-24`, `README.md:571`) fail at runtime with `StorageError` / `ImportError` when configured with `KNOWGRAPH_BACKEND=gdrive` + server-wide tokens/service accounts/ADC.

### [ALN-C4] `CRITICAL` — Unconditional `uvloop>=0.21.0` in `pyproject.toml` Breaks Windows Installation (v2 Regression)
- **v2 Invariant:** `README.md:147-157`, `scripts/run-windows.ps1`, `scripts/run-windows.bat` support turnkey Windows 11 local execution.
- **v3 Regression:** Task `8.2.2` (`docs/implementation-plan-v3.md:170`) replaced `uvicorn[standard]` (which carries platform marker `uvloop; sys_platform != 'win32'`) with an unconditional dependency in `pyproject.toml:16`:
  ```toml
  "uvloop>=0.21.0",
  ```
- **Impact:** `uv sync` / `pip install` fails on Windows because `uvloop` has no Windows wheel and does not support Windows.

### [ALN-H9-REG] `HIGH` *(linked to ALN-H9)* — SQLite `PRAGMA mmap_size = 256 MiB` Missed in Python Compiler & Regressed in Rust `SqliteColdStore`
- **v3 Phase 7 Invariant:** `docs/implementation-plan-v3.md` Task `7.2.2` (line 12): *"Lower SQLite `PRAGMA mmap_size` from `268435456` (256 MB) to `33554432` (32 MB) on constrained containers."*
- **Code Evidence:**
  - `src/knowgraph_app/engine/reader.py:98` was updated to `PRAGMA mmap_size = 33554432`.
  - `src/knowgraph_app/compiler/sqlite_store.py:16` **still sets** `PRAGMA mmap_size = 268435456;` (256 MiB).
  - `rust/knowgraph-rs/src/store/cold_store.rs:254,309` (Phase 11.2) **reintroduced** `PRAGMA mmap_size = 268435456;` (256 MiB per offloaded slug/mode).

### Continuity Checks That Passed (Verified Preserved from v2 → v3)
- **Zero write-back to `knowledge-graphs/`:** Preserved across Python, Rust HTTP, Rust MCP (`mcp/tools.rs`), and browser Local Mode (`mode: "read"` in `local_fs_adapter.js:59`).
- **Zero-CDN / `script-src 'self'` CSP:** Verified `0` `unpkg.com` references in `src/knowgraph_app/static/` (all 6 Cytoscape/layout scripts vendored under `/static/vendor/`), and strict `script-src 'self'` in both `app.py:253` and `api/mod.rs:42`.
- **Zero executable `innerHTML` sinks:** Verified `0` executable `innerHTML` / `outerHTML` / `insertAdjacentHTML` calls across `src/knowgraph_app/static/js/`.
- **Tenant isolation (`owner_sub`, private `Cache-Control`, tenant-salted ETags):** Preserved in both runtimes.

---

## 4. Python-vs-Rust Dual-Runtime Parity Divergence Matrix & Deep-Dives

| Area | Python (`src/knowgraph_app/`) | Rust (`rust/knowgraph-rs/`) | Severity | Finding ID |
| :--- | :--- | :--- | :---: | :---: |
| **`/overview` & `/skeleton` Top-K (`max_nodes`, `rank`)** | Ignores `max_nodes` & `rank` (`routes.py:268-312`); returns full graph | Implements `project_top_k_skeleton` (`routes.rs:310-473`) with `truncated`/`total_nodes`/`rank` | **High** | `ALN-H5` |
| **Cloud ADC + `KNOWGRAPH_LAZY_BUILD=true` fallback** | Eagerly probes `_resolve_credentials()` (`app.py:411-418`); falls back cleanly to `auth_required` (`ready=True`) | Defers ADC build to background task (`api/mod.rs:189-203`, `main.rs:423-443`); failure leaves `default_ctx=Some` and `/readyz` permanently `503` | **High** | `ALN-H4` |
| **Rate limiter client key & cookie trust** | Trusts unverified `knowgraph_sid`; falls back to `scope["client"]` peer IP (`app.py:343-351`) | Trusts unverified `knowgraph_sid`; falls back to single global `"ip:unknown"` bucket (`api/mod.rs:347-362`) | **High** | `ALN-H3` |
| **CLI `validate-delta` interface & behavior** | Positional `delta_file`; no `--root`/`--slug`; skips dry-run fold (`cli.py:151-172,219-221`) | Required `--file`/`--delta`; builds full store & dry-run folds (`main.rs:95-104,270-378`) | **High** | `ALN-H7` |
| **`GET /raw` when `line_end < line_start`** | Clamps `max(line_start, line_end)` and returns `200 OK` (`routes.py:534`) | Returns `422 Unprocessable Entity` (`routes.rs:154-158`) | **Medium** | `ALN-M2` |
| **`GET /gdrive/folders` & `POST /gdrive/select` validation** | Enforces `q <= 120`, `page_token <= 512`, `folder_name <= 256`, `422` on empty `folder_id` (`auth_routes.py:27-28,242-244`) | No length caps on `q`, `page_token`, `folder_name`; returns `400` on empty `folder_id` (`auth_routes.rs:320-327,382-387,404-407`) | **Medium** | `ALN-M2` |
| **`POST /reload` `Authorization: Bearer` scheme case** | Case-insensitive `.lower().startswith("bearer ")` (`routes.py:659`) | Only matches exact `"Bearer "` or `"bearer "` (`routes.rs:1189-1190`) | **Medium** | `ALN-M2` |
| **Precompression & `Accept-Encoding` negotiation** | Precompresses `.br` + `.gz`; prefers `br` (`reader.py`) | Dropped `.br` (`precompressed.rs:9-12`); serves `gzip` for `Accept-Encoding: gzip, deflate, br`; `304` vs `200` `Vary` mismatch on `?max_nodes=` (`routes.rs:372,378,458,464`) | **Medium** | `ALN-M3` |
| **Deterministic hashing & HTTP `ETag` values** | Hashes Python `repr(tuple)` (`fingerprint.py:14-19`) | Hashes pipe-delimited strings (`fingerprint.rs:9-16`); incompatible `global_hash` & `ETag`s | **Medium** | `ALN-M7` |
| **Observability (`/metrics`, `health.metrics`, JSON logs)** | No `/metrics`, no `health.metrics`, no `KNOWGRAPH_LOG_FORMAT` (`routes.py:175-228`) | Has `GET /metrics` (reads env per request at `routes.rs:66`), `health.metrics`, `KNOWGRAPH_LOG_FORMAT` | **Medium** | `ALN-M8` |
| **Storage backends (`github`) & Multi-replica Redis** | Local + GDrive only (`config.py:10`); in-memory sessions only | Local + GDrive + GitHub (`config.rs:7-11`); Upstash Redis session store | **Info** *(by D2 design)* | — |
| **`compiler_version` fallback on `/api/v1/health`** | Uses `__version__` (`routes.py:184,220`) | Uses `knowgraph_core::COMPILER_VERSION` (`routes.rs:193,258`) | **Low** | `ALN-L4` |

### Deep-Dive: [ALN-H3] Rate Limiter Bypass & Bucket Starvation
- **Files:** `src/knowgraph_app/api/app.py:340-362` vs `rust/knowgraph-rs/src/api/mod.rs:340-376`
- **Mismatch & Vulnerability:** Both runtimes extract `knowgraph_sid` from the raw `Cookie` header and immediately form `sid:{sid}` **without checking `session_manager.get_session(...)`**. An unauthenticated attacker can send `Cookie: knowgraph_sid=rand-<n>` on every request to:
  1. Completely bypass the 6/min `/reload`, 60/min `/replay`, and 30/min `/delta-studio/validate` limits.
  2. Exhaust `_RATE_LIMIT_MAX_BUCKETS` (`4096`) and evict legitimate users' buckets.
- Additionally, Rust `api/mod.rs:351-362` omits peer socket address fallback (`ConnectInfo<SocketAddr>`), collapsing all non-proxied anonymous traffic into one `"ip:unknown"` bucket (diverging from Python `app.py:350-351`).

### Deep-Dive: [ALN-H4] Rust `KNOWGRAPH_LAZY_BUILD=true` + Cloud ADC Startup Deadlock
- **Files:** `src/knowgraph_app/api/app.py:402-418` vs `rust/knowgraph-rs/src/api/mod.rs:159-220` & `rust/knowgraph-rs/src/main.rs:423-443`
- **Mechanism:** When `KNOWGRAPH_BACKEND=gdrive`, `KNOWGRAPH_HEADLESS=true`, `KNOWGRAPH_GDRIVE_FOLDER_ID=<id>`, `KNOWGRAPH_LAZY_BUILD=true`, and no explicit token is set (`adc_only = true`), Python eagerly probes `_resolve_credentials()` so failed ADC cleanly sets `backend = None` (`ready = True`, `status = "auth_required"`). Rust skips the build in `init_app_state`, sets `initial_ready = false`, creates `default_ctx = Some(...)`, and spawns a background task in `main.rs:427` that records `build_error` on failure without clearing `default_ctx` or flipping `ready = true` — leaving `/readyz` returning `503` indefinitely.

---

## 5. Frontend-vs-Backend Contract Alignment Findings

| Frontend Surface | File & Lines | Expected Backend Contract | Actual Backend Behavior | Severity | ID |
| :--- | :--- | :--- | :--- | :---: | :---: |
| **Delta Studio Visual Canvas Diff** | `delta_studio.js:281-292` | `res.preview` or `res.dry_run` contains `added_ids`, `updated_ids`, `conflict_ids`; canvas remains visible/preserved | Neither Python (`delta_studio.py:436-468`) nor Rust (`delta_studio.rs:579-604`) emits those fields; canvas is hidden and recreated on tab switch | **High** | `ALN-H1` |
| **Large-Graph Auto-Scaling (`>2,000` nodes)** | `api.js:123-150`, `main.js:411-420`, `canvas.js:142-163` | `/overview` and `/graphs/{slug}/skeleton` honor `?max_nodes=500&rank=degree\|pagerank` | Works on Rust; **silently ignored on Python** (`routes.py:268-312`), sending full graph | **High** | `ALN-H5` |
| **Browser Local Mode API Routing** | `api.js:166-205` | All workspace operations stay 100% client-side in Local Mode | `api.replay`, `api.raw`, `api.archiveFile`, `api.reload`, `api.validateDeltaDraft` bypass `localModeProvider` and hit HTTP `/api/v1/*` | **High** | `ALN-H2` |
| **Search Modal Placeholder Copy** | `index.html:164` | Mentions `(SQLite FTS5)` | Canonical Rust runtime (`--no-default-features`) uses in-memory BM25 `SearchIndex`, not SQLite FTS5 | **Low** | `ALN-L5` |

---

## 6. Config, Environment, Deployment, CI & Documentation Alignment Matrix

### [ALN-C2] `CRITICAL` — Cloud Blueprints Set `KNOWGRAPH_REQUIRE_AUTH=true` Without OAuth Client Configuration
- **Files:** `render.yaml:29-42`, `deploy/cloud-run.yaml:47-69`, `deploy/cloudbuild.yaml:41-42`
- **Discrepancy:** All three production manifests set `KNOWGRAPH_REQUIRE_AUTH=true` (which blocks every `/api/v1/*` data route with `401` unless a browser `knowgraph_sid` session exists), yet none of them declare `KNOWGRAPH_GDRIVE_CLIENT_ID`, `KNOWGRAPH_GDRIVE_CLIENT_SECRET`, or `KNOWGRAPH_GDRIVE_REDIRECT_URI` (instead declaring server-wide `KNOWGRAPH_GDRIVE_TOKEN_JSON`).
- **Impact:** Out-of-the-box deployments return `401 Authentication required` on all data routes and `503 Google Drive OAuth is not configured` on `/api/v1/auth/gdrive/login`, locking out all users.

### [ALN-H7] `HIGH` — CLI `validate-delta` Documentation & Flag Mismatch
- **Files:** `README.md:219,587` vs `rust/knowgraph-rs/src/main.rs:95-104` vs `src/knowgraph_app/cli.py:219-221`
- **Discrepancy:** `README.md` documents `knowgraph-rs validate-delta ./path/to/delta.jsonl [--slug <slug>] [--strict]`, but `main.rs` requires a named `--file` (or `--delta`) option and defines **no `--strict` flag**. Executing the documented command fails immediately with a `clap` CLI error.

### [ALN-H8] `HIGH` — MCP Tool Parameter Schemas in `README.md` Contradict `mcp/tools.rs`
- **Files:** `README.md:234,236` vs `rust/knowgraph-rs/src/mcp/tools.rs:34-52,92-98`
- **Discrepancy:**
  - `README.md:234` lists `search_kg` args as `q, graph, record_type, node_type, status, etc.`, whereas `mcp/tools.rs:34-52` accepts only `query` (required), `slug`, `limit` with `"additionalProperties": false`.
  - `README.md:236` says `get_conflicts` filters by `slug` or `status`, whereas `mcp/tools.rs:92-98` accepts only `slug` with `"additionalProperties": false`.

### [ALN-M1] `MEDIUM` — Environment Variable Drift Across `config.rs`, `config.py`, `.env.example`, and `README.md`

| Environment Variable | `config.rs` | `config.py` | `.env.example` | `README.md` (Main Table L344–380) | `README.md` (Deploy Table L513–524) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| `KNOWGRAPH_LOG_FORMAT` | `main.rs:110` | Missing | **Missing** | Present (wrong default `pretty`; ignores headless→`json`) | Missing |
| `KNOWGRAPH_METRICS_TOKEN` | `routes.rs:66` *(not in `config.rs`)* | Missing | **Missing** | Present | Missing |
| `KNOWGRAPH_GITHUB_OWNER` | `config.rs:270` | Missing | **Missing** | **Missing** | **Missing** |
| `KNOWGRAPH_GITHUB_REPO` | `config.rs:271` | Missing | **Missing** | **Missing** | **Missing** |
| `KNOWGRAPH_GITHUB_REF` | `config.rs:272` | Missing | **Missing** | **Missing** | **Missing** |
| `KNOWGRAPH_GITHUB_PREFIX` | `config.rs:274` | Missing | **Missing** | **Missing** | **Missing** |
| `KNOWGRAPH_GITHUB_TOKEN` / `GITHUB_TOKEN` | `config.rs:276-277` | Missing | **Missing** | **Missing** | **Missing** |
| `KNOWGRAPH_GITHUB_API_BASE` | `config.rs:278` | Missing | **Missing** | **Missing** | **Missing** |
| `UPSTASH_REDIS_REST_URL` | `session.rs` (`from_env`) | Missing | **Missing** | **Missing** | Present |
| `UPSTASH_REDIS_REST_TOKEN` | `session.rs` (`from_env`) | Missing | **Missing** | **Missing** | Present |
| `KNOWGRAPH_COLD_STORE_THRESHOLD` | `config.rs:41` | Missing | **Missing** | **Missing** | Present |
| `KNOWGRAPH_BACKEND` allowed values | `local \| gdrive \| github` | `local \| gdrive` | `local \| gdrive` **(missing `github`)** | `local or gdrive` **(L349)** | `local, gdrive, or github` **(L516 — self-contradictory)** |

### [ALN-M4] `MEDIUM` — CI Workflow Blind Spots (`sqlite-cold-store` & `wasm32`)
- **File:** `.github/workflows/ci.yml:60-99`
- **Discrepancy:** `rust-test-and-pico-docker` runs `cargo test` and `cargo test --no-default-features`, but **never** builds or tests `--features sqlite-cold-store` (Phase `11.2`) and **never** checks `cargo check -p knowgraph-core --target wasm32-unknown-unknown` (Phase `10.3.3` / `11.3`).

### [ALN-M5] `MEDIUM` — MCP Streamable HTTP Transport Lacks CORS, Auth, and Security Headers
- **Files:** `README.md:273` vs `rust/knowgraph-rs/src/mcp/http.rs:27-33`
- **Discrepancy:** `README.md:273` recommends `--transport http` for *"remote or browser-based clients"*, but `mcp/http.rs` mounts no CORS middleware (blocking browser clients), no security headers, and no bearer token guard (exposing the store unauthenticated if bound to `0.0.0.0`).

### [ALN-L1] `LOW` — Stale & Contradictory Claims in `README.md`
- `README.md:436,615`: Still claims frontend uses *"pinned CDN bundles (`Cytoscape.js 3.30.2`, ...)"* — contradicts Task `6.3.1` / `6.3.2` (zero CDN, vendored under `/static/vendor/`).
- `README.md:455`: Still claims `Dockerfile` has a healthcheck (removed in Task `5.1.2`).
- `README.md:457`: Lists `implementation-plan-v2.md` at repo root (located in `docs/`), and omits `rust/`, `deploy/`, `render.yaml`, `Dockerfile.render`, and `docs/` from the project tree.
- `README.md:569`: Lists **Google Cloud Run** under `2. Python deployment (Deprecated)` even though `deploy/cloudbuild.yaml` and `deploy/cloud-run.yaml` were switched to Rust `Dockerfile.render` in Task `8.2.1`.
- `README.md:502` vs `README.md:600` vs `implementation-plan-v3.md:132`: Claims `<20 MB` container image (L502) and *"Container image size has not been measured"* (L600), whereas Phase 8 measured `Dockerfile.render` at `45.8 MiB` (`48,065,111` bytes).
- `README.md:403-405`: REST API table omits `?max_nodes=&rank=` on `/overview` & `/skeleton` and `include_record` on `/records`.

### [ALN-L2] `LOW` — Version & Runtime Drift in `docker-compose.yml`, `knowgraph-core`, `cli.py`, and Launcher Scripts
- `docker-compose.yml:5-6`: Still builds deprecated Python `Dockerfile` with `image: knowgraph-app:2.0.0`.
- `rust/knowgraph-core/Cargo.toml:3`: Version is `0.1.0` while `knowgraph-rs` and `pyproject.toml` are `3.0.0`.
- `src/knowgraph_app/cli.py:194`, `scripts/run-wsl.sh:4`, `scripts/run-windows.ps1:3`: Still label the app `v2.0`, and launcher scripts invoke the deprecated Python server instead of `knowgraph-rs`.

---

## 7. Prioritized Alignment Remediation Plan

### P0 — Immediate Production & Platform Blockers
| Priority | Finding(s) | Canonical Source of Truth | Exact Reconciliation Steps |
| :---: | :--- | :--- | :--- |
| **P0** | `ALN-C1` | `implementation-plan-v3.md` Task `10.3.1` | 1. In `rust/knowgraph-rs/src/api/auth_routes.rs:440-445,480-483`, replace direct `sess.inner.lock()` mutations with `state.session_manager.set_selected_folder(...)` / `set_active_mode(...)` (or call `persist_session(&sess).await`).<br>2. Persist `PendingOAuthState` in `SessionStore` (or encrypt PKCE `code_verifier` + `state` + `exp` inside the signed `knowgraph_oauth_tx` cookie with AEAD) so `/login` → `/callback` works across replicas.<br>3. Add multi-replica E2E test covering `/login` on Replica A → `/callback` + `/gdrive/select` on Replica B → `/meta` on Replica A. |
| **P0** | `ALN-C2` | `implementation-plan-v3.md` Task `6.2.3` + `auth_routes.rs` | In `render.yaml`, `deploy/cloud-run.yaml`, and `deploy/cloudbuild.yaml`: either (a) add `KNOWGRAPH_GDRIVE_CLIENT_ID`, `KNOWGRAPH_GDRIVE_CLIENT_SECRET`, and `KNOWGRAPH_GDRIVE_REDIRECT_URI` alongside `KNOWGRAPH_REQUIRE_AUTH=true` for multi-tenant OAuth mode, OR (b) document clearly that single-tenant `KNOWGRAPH_GDRIVE_TOKEN_JSON` mode requires `KNOWGRAPH_REQUIRE_AUTH=false` (or OAuth login). |
| **P0** | `ALN-C3` | `implementation-plan-v2.md` Sec 12 & `storage/gdrive.py` | Either restore `uv sync --frozen --no-dev --extra gdrive` in `Dockerfile:25` (while Python Docker remains supported), OR port `KNOWGRAPH_GDRIVE_TOKEN_JSON` / service-account / ADC token exchange into pure-stdlib `_RestDriveService` so `google-auth`/`googleapiclient` are genuinely unnecessary. |
| **P0** | `ALN-C4` | `pyproject.toml` & Windows launchers | Change `pyproject.toml:16` from `"uvloop>=0.21.0"` to `"uvloop>=0.21.0; sys_platform != 'win32'"` and regenerate `uv.lock`. |

### P1 — High-Severity Contract, Security & Parity Alignments
| Priority | Finding(s) | Canonical Source of Truth | Exact Reconciliation Steps |
| :---: | :--- | :--- | :--- |
| **P1** | `ALN-H1` | `implementation-plan-v3.md` Task `10.2.3` | Emit `preview: { added_ids, updated_ids, conflict_ids }` from both `knowgraph-core/src/delta_studio.rs` and `src/knowgraph_app/engine/delta_studio.py` (derived from `before_state` vs `after_state` diff), and retain/re-apply pending preview diff state in `appState` when switching from `delta-studio` to `graph` view (or render a split-pane/jump-to-canvas preview button). |
| **P1** | `ALN-H2` | `implementation-plan-v3.md` Task `10.3.3` / `11.3` & v2 Sec 7.2 | 1. Route `api.replay`, `api.raw`, `api.archiveFile`, `api.reload`, and `api.validateDeltaDraft` through `localModeProvider` in `api.js` (returning local data or a clear "unsupported in local mode" error instead of hitting HTTP `/api/v1/*`).<br>2. Either wire real `wasm-bindgen` exports from `knowgraph-core` into `local_fs_adapter.js`, OR align `local_fs_adapter.js` with Section 6 fold rules (`(_delta_meta.created_at, filename)` sort, deep-merge `properties`, set-union arrays, null-delete, symmetric `src < dst`) and update docs to reflect pure-JS vs WASM accurately. |
| **P1** | `ALN-H3` | `implementation-plan-v3.md` Task `6.2.2` | In both `app.py:343` and `api/mod.rs:347`, only use `sid:{user_sub}` as rate-limit key **after** verifying the HMAC signature on `knowgraph_sid`; otherwise key on client IP (`ConnectInfo<SocketAddr>` fallback in Rust `api/mod.rs:361` when `X-Forwarded-For` is absent). |
| **P1** | `ALN-H4` | `implementation-plan-v3.md` Task `5.1.3` | In `rust/knowgraph-rs/src/main.rs:423-443` (or `init_app_state`), when `adc_only && cfg.lazy_build` fails in the background build task, fall back to `auth_required` (`ready = true`, clearing `default_context` or storing `ArcSwapOption` for `default_context`) to match Python `app.py:411-418`. |
| **P1** | `ALN-H5` | `rust/knowgraph-rs/src/api/routes.rs` (Phase `10.1.1`) | Port `max_nodes` & `rank=degree\|pagerank` query params to Python `routes.py:268-312` (or mark Python HTTP server explicitly unsupported for `>2,000`-node auto-scaling and add parity assertion). |
| **P1** | `ALN-H6` | `implementation-plan-v3.md` Task `7.3.3` | Wrap `mdata.get_skeleton(&q.layout, ...)` in `tokio::task::spawn_blocking` inside `rust/knowgraph-rs/src/api/routes.rs:445` (checking the read lock fast-path first so cache hits stay lock-free/zero-spawn). |
| **P1** | `ALN-H7`, `ALN-H8` | `rust/knowgraph-rs/src/main.rs` & `mcp/tools.rs` | 1. Either accept positional `file` + `--strict` in `main.rs:95-104` (`validate-delta`) OR update `README.md:219,587` to `--file <path>` (without `--strict`).<br>2. Update `README.md:234,236` MCP tool table to match `mcp/tools.rs` exact parameter names (`query`, `slug`, `limit` for `search_kg`; `slug` for `get_conflicts`). |
| **P1** | `ALN-H9` | `implementation-plan-v3.md` Task `7.2.2` & `11.2` | Lower `PRAGMA mmap_size` to `33554432` (32 MiB) in both `src/knowgraph_app/compiler/sqlite_store.py:16` and `rust/knowgraph-rs/src/store/cold_store.rs:254,309`; wire `search_cold_store()` into `CompiledStore` search when offloaded and either use `CsrTopology` in `analytics.rs` or build it only when `cold_store.is_some()`. |

### P2 — Medium/Low Parity, CI, Security Hygiene & Documentation Cleanups
| Priority | Finding(s) | Canonical Source of Truth | Exact Reconciliation Steps |
| :---: | :--- | :--- | :--- |
| **P2** | `ALN-M1`, `ALN-L1`, `ALN-L2`, `ALN-L5` | `rust/knowgraph-rs/src/config.rs` & `implementation-plan-v3.md` | 1. Sync all 11 missing env vars into `.env.example` and `README.md` main table; fix `KNOWGRAPH_BACKEND` (`local \| gdrive \| github`), `KNOWGRAPH_LOG_FORMAT` default (`json` when headless), CDN/healthcheck/Cloud Run/image-size (`45.8 MiB`) claims, and API table params.<br>2. Update `docker-compose.yml` tag (`3.0.0`), `knowgraph-core/Cargo.toml` version (`3.0.0`), `cli.py:194`, `scripts/run-*.{sh,ps1}` (`v3.0`), and `index.html:164` search placeholder. |
| **P2** | `ALN-M2`, `ALN-M3`, `ALN-M7`, `ALN-M8`, `ALN-L4` | `rust/knowgraph-rs` (per Decision `D2`) | 1. Align `GET /raw` (`line_end < line_start` → `422`), `GET /gdrive/folders` & `POST /gdrive/select` length bounds, case-insensitive `Bearer ` parsing, and `Vary` headers on `304` vs `200` for `?max_nodes=`.<br>2. Load `KNOWGRAPH_METRICS_TOKEN` in `config.rs` instead of `std::env::var` per request.<br>3. Update `.env.example:12` & `README.md:358,386` to note Rust precompresses `.gz` (with dynamic `br` via `tower-http`).<br>4. Use `COMPILER_VERSION` consistently in `routes.py:184,220`. |
| **P2** | `ALN-M4` | `.github/workflows/ci.yml` | Add `cargo test --features sqlite-cold-store`, `cargo clippy --features sqlite-cold-store --all-targets -- -D warnings`, and `cargo check -p knowgraph-core --target wasm32-unknown-unknown` steps to `rust-test-and-pico-docker`. |
| **P2** | `ALN-M5`, `ALN-M6` | `mcp/http.rs` & `auth/session.rs` | 1. Add optional bearer auth, `CorsLayer` (from `KNOWGRAPH_CORS_ORIGINS`), and security headers to `mcp/http.rs`.<br>2. Derive domain-separated subkeys (`SHA-256(master || label)`) for cookie MAC, session encryption, and envelope MAC in `session.rs`. |
| **P2** | `ALN-L3` | `implementation-plan-v3.md` Task `8.4.1` | Track the `v3.2` static asset move (`src/knowgraph_app/static/` → `web/` or `static/`) and Python HTTP server retirement as an explicit follow-up milestone. |
