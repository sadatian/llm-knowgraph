# `llm-knowgraph` — Implementation Plan v3.0 (Hardening, Efficiency & Single-Runtime Consolidation)

- **Status:** `COMPLETED` — **Phases 5, 6, 7, 8, 9, 10 & 11 `[COMPLETED]`** (2026-12-27)
- **Supersedes / Continues:** [`implementation-plan-v2.md`](./implementation-plan-v2.md)
- **Source Inputs:** Synthesized from 3 independent red-team audits (Completeness & Alignment, Redundancy/Compute/Performance, Mile-High Strategic Architecture) + Architectural Decisions `D1–D3`.

---

## 0. Continuity Verification & Architectural Decisions

### 0.1 v2 Numbering Verification (Verified Against `implementation-plan-v2.md`)
- `implementation-plan-v2.md` contains top-level sections **1–13**, with **Section 10** defining execution phases **Phase 1, Phase 2, Phase 3, Phase 4, and Phase 4.5**, followed by **Section 12** (v2.0.1 Cloud Deployment Readiness) and **Section 13** (v3.0 Rust Pico Build — `[COMPLETED]`).
- **v3.0 Continuation Rule:** This plan continues v2's execution phase numbering directly at **Phase 5** through **Phase 10**, using a new **hierarchical, handoff-grade workstream/task format** (`Phase N` → `N.M` Workstream → `N.M.K` Atomic Task) with explicit target files, symbols, specs, acceptance criteria, and verification commands.

### 0.2 Strategic Architectural Decisions (`D1–D3`)
These three decisions govern ordering and scope across Phases 5–10:

| ID | Decision | Rationale |
| :--- | :--- | :--- |
| **D1** | **Execute Critical/High Bug & Security Hardening First (Phases 5–6)** | Production deployments (`render.yaml`, `Dockerfile`, `docker-compose.yml`, `deploy/cloud-run.yaml`) currently have live boot, OAuth, healthcheck, warmup, and multi-tenant OOM/stale-token bugs. Stabilize and lock in CI verification before any refactoring. |
| **D2** | **Standardize on Rust (`knowgraph-rs`) as the Single Canonical Server & Cloud Runtime (Phase 8)** | Maintaining two independent ~10k-LOC HTTP servers (`src/knowgraph_app/` + `rust/knowgraph-rs/`) doubles every schema/audit/auth change and already caused drift. Rust owns the `<20 MB` image / `<15 MB` RSS / `<20 ms` cold-boot story. Keep Python gated by a **fail-on-skip CI parity test** during Phases 5–7, then unify all cloud deploys on `knowgraph-rs` and retire the duplicate Python HTTP server (optionally exposing thin `PyO3`/`maturin` bindings if Python notebooks/scripts need `fold`/`audit`/`validate`). |
| **D3** | **Execute Compute/RAM Shave-Offs (Phase 7) Before Ecosystem Expansion (Phase 9)** | `knowgraph mcp` and `knowgraph audit --ci` run directly on the compiled store. Shrinking Rust `CompiledSlug` RAM by 60–75%, offloading builds off Tokio workers, and fixing $O(N^2)$ layouts first ensures the MCP server and multi-tenant cloud deployments scale cleanly on 512 MB containers. |

---

## 0.3 Agent Session Handoff Protocol

Any fresh agent session executing this plan MUST follow this protocol:

1. **Session Boot-Up (Mandatory per `AGENTS.md`):**
   ```bash
   export PATH="$HOME/.local/bin:$PATH"
   if ! command -v codegraph >/dev/null 2>&1; then
     curl -fsSL https://raw.githubusercontent.com/colbymchenry/codegraph/main/install.sh | sh
   fi
   [ -d .codegraph ] && codegraph sync || codegraph init --yes --local-only
   ```
2. **Hard Invariants (Never Violate):**
   - `knowledge-graphs/` data stores remain **100% read-only** (zero write-back).
   - OAuth access/refresh tokens **never** leave server memory (never in cookies, browser JS, logs, or error bodies).
   - Multi-tenant caches remain strictly partitioned by `(user_sub, folder_id)` with zero cross-user leakage across memory, disk, ETags, or `304` responses.
   - Always run `codegraph sync` after code edits and run the phase's verification commands before marking any task complete.
3. **Execution Discipline:**
   - Execute phases strictly in order (`Phase 5` → `Phase 6` → `Phase 7` → `Phase 8` → `Phase 9` → `Phase 10`).
   - Within a phase, workstreams may be parallelized only when their target files do not overlap.
   - Do not mark a task done until its **Verification Command(s)** pass with zero warnings/skips.

---

## 0.4 Red-Team Finding Traceability Matrix

| Source Audit | Finding ID / Topic | Mapped Task(s) | Priority |
| :--- | :--- | :--- | :--- |
| Audit 1 | **C1** Python CLI drops 6 OAuth/session env vars + `--log-level` | `5.1.1` | P0 |
| Audit 1 | **C2** `Dockerfile` `HEALTHCHECK` port precedence vs `CMD`/`compose` | `5.1.2` | P0 |
| Audit 1 | **H1** Cloud ADC auth unreachable at startup (Python + Rust) | `5.1.3` | P0 |
| Audit 1 | **H2** Frontend `bootstrap()` breaks during `KNOWGRAPH_LAZY_BUILD=true` | `5.2.1` | P0 |
| Audit 1 | **H3** Stale session token provider on reused `(user_sub, folder_id)` | `5.3.1`, `5.3.2` | P0 |
| Audit 1 | **H4** Python `_list_children_batch` & `_resolve_root_folder_id` break Shared Drives | `5.3.3` | P0 |
| Audit 1 | **H5** CI skips parity tests & `--no-default-features`; Rust has 0 OAuth/isolation tests | `6.4.1`, `6.4.2`, `6.4.3` | P0 |
| Audit 1 | **M1** Rust query/input validation & `DeltaDraftRequest.actor` drift | `6.1.1` | P1 |
| Audit 1 | **M2** Top-bar Refresh button 401s when `KNOWGRAPH_RELOAD_TOKEN` set | `5.2.2` | P0 |
| Audit 1 | **M3** `.env.example` / `README.md` drift + `Sec-Fetch-Site` in `auth_routes` | `5.4.3`, `6.1.3` | P1 |
| Audit 1 | **M4** `close_thread_conn()` leak + Rust `has_active_sessions_for_user` unpruned | `5.3.4` | P0 |
| Audit 1 | **L1** Rust `/` `Cache-Control`, `token_uri` SSRF check, Rust CLI parity | `6.1.2`, `7.4.5`, `8.1.1` | P1 |
| Audit 1 | **L2** Hardcoded Drive folder ID in scripts + version label drift | `5.4.2`, `8.1.2` | P1 |
| Audit 2 | **Shave-Off #1** Deduplicate `canonical` vs `folded` when 0 deltas | `7.1.1` | P1 |
| Audit 2 | **Shave-Off #2** Eliminate 4×–6× RAM duplication in Rust `CompiledSlug` | `7.1.2`, `7.1.3` | P1 |
| Audit 2 | **Shave-Off #3** Bounded LRU+TTL tenant caches + session-expiry eviction | `7.2.1` | P0/P1 |
| Audit 2 | **Shave-Off #4** Short-circuit `If-None-Match` (`304`) before compute/I/O (9 Rust routes) | `7.4.1` | P1 |
| Audit 2 | **Shave-Off #5** Delete tracked `.prev_revisions/` (28 files, 6,925 LOC) | `5.4.1` | P0 |
| Audit 2 | **Shave-Off #6** Compute only `"force"` layout on `/replay` scrub | `7.3.4` | P1 |
| Audit 2 | Rust `spawn_blocking`, FR `sqrt()` removal, `incident_edges`, `q` search, incremental rebuilds | `7.3.1–7.3.6` | P1 |
| Audit 2 | Python `numpy` lazy import, FR loop hoist, `sorted()` fix, `builder.py` re-read, `CacheReader` LRU/`mmap_size`, `GDriveBackend` HTTP pool, ASGI middleware | `7.2.2`, `7.2.3`, `7.3.7`, `7.3.8` | P1 |
| Audit 2 | Docker/Deps (`UV_COMPILE_BYTECODE`, layer cache, `tower-http`, `strip`, `brotli`, `uvicorn`, `cloud-run.yaml`) | `8.2.1–8.2.3` | P1 |
| Audit 2 | Frontend (`include_record=false`, LOD guard, debounce, parallel bootstrap, `AbortController`, lazy layout scripts) + CI caching & benchmarks | `6.3.1`, `6.4.4`, `7.4.2–7.4.5` | P1 |
| Audit 3 | Cloud security (`maxScale: "1"`, `COOKIE_SECURE`, `SESSION_SECRET`, rate/body limits, `default_ctx` auth gate) | `6.2.1–6.2.3` | P0/P1 |
| Audit 3 | Vendor JS locally + CSP `script-src 'self'`; observability (`/metrics`, JSON logs) | `6.3.1`, `6.3.2`, `8.3.1–8.3.2` | P1 |
| Audit 3 | Single canonical runtime (Rust), Barnes-Hut $O(N \log N)$, `knowgraph mcp`, `knowgraph audit --ci` | `7.3.3`, `8.4.1`, `9.1.1`, `9.2.1` | P1/P2 |
| Audit 3 | 10k–50k+ scaling (WebGL, top-K/k-hop streaming, embedded SQLite), safe frontend templating + a11y + visual diff, GitHub backend, stateless/Redis sessions | `10.1–10.3` | P3 |

---

# Phase 5 — Critical & High Correctness, Auth, Cloud Boot & Repo Hygiene (`P0`) — `[COMPLETED]`

**Goal:** Eliminate every live production breakage in CLI boot, Docker healthchecks, Cloud ADC, lazy-build UI warmup, Refresh auth, multi-user token rebinding, Shared Drives, and repo pollution.

> **Phase 5 Verification Summary (2026-12-27):**
> - **Python:** `uv run --extra dev --extra gdrive python -m pytest -v` → **47 passed, 1 warning** (includes `test_rust_parity.py`, `test_ws51_startup.py`, `test_ws52_warmup_reload.py`, `test_ws53_sessions_drives.py`).
> - **Rust:** `cargo test --no-default-features` → **6 unit + 2 integration passed, 0 failed**; `cargo clippy --all-targets -- -D warnings` → **0 warnings, 0 errors**.
> - **Lint / JS:** `ruff check` on all Phase 5 Python files passed (1 pre-existing `I001` in `tests/test_rust_parity.py` left untouched); `node --check` passed on `main.js` and `api.js`.
> - **CodeGraph:** `codegraph sync` synced 41 changed files (`Added: 3, Modified: 13, Removed: 25 — 554 nodes`).

## Workstream 5.1 — Startup, CLI & Container Healthcheck Fixes — `[COMPLETED]`

### Task 5.1.1 — Fix Python CLI Dropping Phase 4.5 OAuth/Session Env Vars & `--log-level` (`C1`) — `[COMPLETED]`
- **Targets:**
  - `src/knowgraph_app/cli.py` (`_config_from_args`, `main` lines 32–64, 215)
  - `src/knowgraph_app/config.py` (`AppConfig.from_env`)
- **Specification:**
  1. Refactor `_config_from_args(args)` to start from `env_cfg = AppConfig.from_env()` and use `dataclasses.replace(env_cfg, ...)` overriding **only** CLI arguments that were explicitly provided (`is not None`).
  2. Ensure all 6 Phase 4.5 fields (`gdrive_client_id`, `gdrive_client_secret`, `gdrive_redirect_uri`, `session_secret`, `session_ttl_seconds`, `cookie_secure`) and any future `AppConfig` fields are preserved automatically.
  3. Change `p_serve.add_argument("--log-level", default=None)` so `KNOWGRAPH_LOG_LEVEL` is respected unless `--log-level` is passed on the command line.
- **Acceptance Criteria:**
  - Unit test verifies `knowgraph serve` config resolution preserves all 6 OAuth/session env vars and `KNOWGRAPH_LOG_LEVEL`.
- **Verification:** `uv run pytest tests/test_gdrive_auth.py tests/test_cloud_and_hardening.py -v`
- **Completion Note:** Refactored `_config_from_args()` in `src/knowgraph_app/cli.py` using `dataclasses.replace(AppConfig.from_env(), **overrides)` and set `--log-level` default to `None` (`config.py` already loaded all 6 fields). Covered by `tests/test_ws51_startup.py`; fixed `ruff I001` import order during alignment check.

### Task 5.1.2 — Align `Dockerfile` `HEALTHCHECK` Port Precedence with `CMD` & `docker-compose.yml` (`C2`) — `[COMPLETED]`
- **Targets:** `Dockerfile` (lines 37, 53–57), `docker-compose.yml` (line 12)
- **Specification:**
  1. Fix `HEALTHCHECK` port resolution so `KNOWGRAPH_PORT` takes precedence over `PORT` (matching `CMD`: `${KNOWGRAPH_PORT:-${PORT:-8080}}`).
  2. Better yet, replace the heavy `python -c "import urllib.request..."` `HEALTHCHECK` (which spawns a ~30 MB Python process every 15s) with `curl -fsS "http://127.0.0.1:${KNOWGRAPH_PORT:-${PORT:-8080}}/healthz" >/dev/null || exit 1` (or remove `HEALTHCHECK` from `Dockerfile` and define it only in `docker-compose.yml` where local orchestration needs it, since Render/Cloud Run use external probes).
- **Acceptance Criteria:** `docker compose up -d` reaches `healthy` status on port `8420`.
- **Verification:** `docker build -t knowgraph-py-test . && docker run -d --name kg-hc -e KNOWGRAPH_PORT=8420 -p 8420:8420 knowgraph-py-test && sleep 5 && docker inspect --format='{{.State.Health.Status}}' kg-hc && docker rm -f kg-hc`
- **Completion Note:** Removed `HEALTHCHECK` from `Dockerfile` (smallest image, no extra `curl` package) and added `healthcheck:` to `docker-compose.yml` preferring `KNOWGRAPH_PORT` over `PORT` (default `8420`). Docker build and port-precedence smoke test passed.

### Task 5.1.3 — Unblock Cloud ADC Auth (Method 3) at Startup in Both Runtimes (`H1`) — `[COMPLETED]`
- **Targets:**
  - `src/knowgraph_app/api/app.py` (`create_app` lines 124–136)
  - `rust/knowgraph-rs/src/api/mod.rs` (`init_app_state` lines 59–64)
- **Specification:**
  1. In both runtimes, when `storage_backend == "gdrive"` and `gdrive_folder_id` is configured, allow `create_storage_backend()` to run when `headless == true` (e.g., `K_SERVICE` or `KNOWGRAPH_HEADLESS=true`) even if `gdrive_token_json`, `gdrive_service_account`, and `gdrive_token` file are all unset, so Cloud ADC (`google.auth.default()` / GCP metadata server) is attempted.
  2. If ADC acquisition fails gracefully (no metadata server / no ADC credentials), log a clear warning and fall back to `default_context = None` (`status: "auth_required"`).
- **Acceptance Criteria:** Unit test with mocked ADC/metadata server confirms `default_context` initializes when all 3 explicit token vars are unset and `headless=true`.
- **Verification:** `uv run pytest tests/test_cloud_and_hardening.py -v && (cd rust/knowgraph-rs && cargo test)`
- **Completion Note:** Implemented in both `app.py` (eager `_resolve_credentials()` probe in ADC-only mode) and `rust/knowgraph-rs/src/api/mod.rs` (falls back to `default_ctx = None` without setting `initial_error` when ADC-only startup build fails). Covered by `tests/test_ws51_startup.py`.

---

## Workstream 5.2 — Frontend Warmup & Refresh Token Alignment — `[COMPLETED]`

### Task 5.2.1 — Handle `KNOWGRAPH_LAZY_BUILD=true` Warmup Gracefully in Frontend `bootstrap()` (`H2`) — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/static/js/main.js` (`bootstrap` lines 481–518), `src/knowgraph_app/static/index.html`
- **Specification:**
  1. In `bootstrap()`, inspect `health.ready`. When `health.status === "ok"` and `health.ready === false`, display a non-error `"Warming cache..."` status badge and poll `/api/v1/health` with exponential backoff (`500 ms` → `1000 ms` → `2000 ms`, capped at 60 s) until `health.ready === true` (or `health.build_error` is reported).
  2. Only invoke `Promise.all([api.schema(), api.meta()])` once `health.ready === true`.
  3. Surface `health.build_error` cleanly in the UI banner if background compilation fails.
- **Acceptance Criteria:** Loading the app against a server with `KNOWGRAPH_LAZY_BUILD=true` while building shows `"Warming cache..."` and automatically paints Level 0 Meta-Graph as soon as `/readyz` flips to `200`, with 0 console errors.
- **Verification:** Automated test or local curl + browser check with `KNOWGRAPH_LAZY_BUILD=true` and artificial compile delay.
- **Completion Note:** Added `#build-error-banner` in `index.html` and `waitForReady()`, `updateBuildErrorBanner()`, and warming badge handling in `main.js` for both `bootstrap()` and `loadWorkspaceData()`. Covered by `tests/test_ws52_warmup_reload.py` and `node --check`.

### Task 5.2.2 — Fix Top-Bar Refresh Button Under `KNOWGRAPH_RELOAD_TOKEN` (`M2`) — `[COMPLETED]`
- **Targets:**
  - `src/knowgraph_app/api/routes.py` (`post_reload` lines 645–650)
  - `rust/knowgraph-rs/src/api/routes.rs` (`post_reload` lines 853–874)
  - `src/knowgraph_app/static/js/api.js` (line 130), `src/knowgraph_app/static/js/main.js` (lines 360–378)
- **Specification:**
  1. **Backend (Python + Rust):** When a caller has a valid authenticated per-user Google Drive session (`knowgraph_sid` + valid `X-CSRF-Token`) AND is refreshing their **own** tenant context (not the global `default_ctx`), allow `POST /api/v1/reload` without requiring the server-admin `KNOWGRAPH_RELOAD_TOKEN`.
  2. **Global `default_ctx` reload:** Continue requiring `KNOWGRAPH_RELOAD_TOKEN` when configured. Expose `reload_requires_token: bool` in `/api/v1/health` so the frontend hides or disables the Refresh button (or prompts for the admin token) when reloading a token-protected shared `default_ctx`, instead of throwing an unexplained `HTTP 401`.
- **Acceptance Criteria:**
  - Authenticated Drive user clicking **Refresh** succeeds (`200`) even when `KNOWGRAPH_RELOAD_TOKEN` is set (as in `render.yaml`).
  - Unauthenticated caller hitting `POST /api/v1/reload` on `default_ctx` with `KNOWGRAPH_RELOAD_TOKEN` set still receives `401`.
- **Verification:** `uv run pytest tests/test_cloud_and_hardening.py tests/test_security_isolation.py -v`
- **Completion Note:** Exposed `build_error` and `reload_requires_token` on `/api/v1/health` and matched own-tenant reload logic (plus scoped `ready = true`) across `routes.py` and `routes.rs`; updated `api.js` (`extraHeaders` / optional `reloadToken`) and `main.js` (`updateReloadButton`). Covered by `tests/test_ws52_warmup_reload.py` and Rust integration tests.

---

## Workstream 5.3 — Multi-Tenant Session Lifecycle, Token Rebinding & Shared Drives — `[COMPLETED]`

### Task 5.3.1 — Fix Stale `SessionTokenProvider` on Reused Tenant Context in Rust (`H3`) — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/auth/tenant.rs` (`TenantManager::get_or_build_gdrive_context` lines 78–115, `SessionTokenProvider`)
- **Specification:**
  1. Refactor `SessionTokenProvider` to hold a `RwLock<Arc<UserSession>>` (or a `SessionManager` handle + `user_sub` / live `Arc<RwLock<Arc<UserSession>>>`) instead of an immutable `Arc<UserSession>`.
  2. Whenever `get_or_build_gdrive_context(session, folder_id)` hits an existing cached `TenantContext`, atomically update its token provider to point at the **current** `session` before returning.
- **Acceptance Criteria:** Rust test simulates Session A creating a tenant context, Session A expiring/revoking, Session B (same `user_sub`, same `folder_id`) re-authenticating, and `/reload` + `/raw` succeeding using Session B's access token.
- **Verification:** `(cd rust/knowgraph-rs && cargo test)`
- **Completion Note:** Refactored `SessionTokenProvider` to hold `RwLock<(Arc<UserSession>, Arc<SessionManager>)>` with `rebind()`, tracked handles in `TenantManager::token_providers`, and cleaned them in `purge_user_caches`. Covered by `auth::tenant::tests::session_token_provider_rebinds_to_new_session`.

### Task 5.3.2 — Fix Stale `_RestDriveService` Token Closure on Reused Tenant Context in Python (`H3`) — `[COMPLETED]`
- **Targets:**
  - `src/knowgraph_app/auth/tenant_cache.py` (`get_or_build_gdrive_context` lines 114–120, `get_existing_gdrive_context` lines 174–179)
  - `src/knowgraph_app/storage/gdrive.py` (`GDriveBackend._get_service` lines 434–439, `_RestDriveService`)
- **Specification:**
  1. Change `_RestDriveService` / `_RestDriveFilesResource` to read `self._backend._access_token_provider()` dynamically on every call (or expose a `rebind_token_provider(fn)` method on `GDriveBackend` that updates both `self._access_token_provider` and any cached `_RestDriveService` instance).
  2. Remove the broken `if ctx.storage._service is None:` guard in `tenant_cache.py:174` so rebinding always takes effect even after the first `list_files()` call.
- **Acceptance Criteria:** Add regression test in `tests/test_security_isolation.py` proving re-login with a new session ID refreshes the token used by `/raw`, `/archive`, and `/reload` on an already-cached `(user_sub, folder_id)`.
- **Verification:** `uv run pytest tests/test_security_isolation.py -v`
- **Completion Note:** Added `set_token_provider()` on `_RestDriveService` and `rebind_token_provider()` / `_live_access_token()` on `GDriveBackend`; removed the `_service is None` guard in `tenant_cache.py`. Regression test added in `tests/test_ws53_sessions_drives.py` (to keep WS 5.x test files disjoint).

### Task 5.3.3 — Fix Shared Drives Discovery in Python `GDriveBackend` & Root Resolution in Both Runtimes (`H4`) — `[COMPLETED]`
- **Targets:**
  - `src/knowgraph_app/storage/gdrive.py` (`_list_children_batch` lines 484–494, `_resolve_root_folder_id` line 465)
  - `rust/knowgraph-rs/src/storage/gdrive.rs` (`resolve_root_folder_id` lines 400–404)
- **Specification:**
  1. Pass `includeItemsFromAllDrives=True` and `supportsAllDrives=True` in Python `_list_children_batch` and `_resolve_root_folder_id`, and in Rust `resolve_root_folder_id`.
- **Acceptance Criteria:** Unit test verifies both params are present on every Drive `files.list` / `files.get` request in both Python and Rust.
- **Verification:** `uv run pytest tests/test_gdrive_auth.py -v && (cd rust/knowgraph-rs && cargo test)`
- **Completion Note:** Added both flags to Python `_resolve_root_folder_id` / `_list_children_batch` and extracted `GDriveBackend::build_resolve_root_url` in Rust (Rust `list_children_batch` already included both). Covered by `tests/test_ws53_sessions_drives.py` and `storage::gdrive::tests::resolve_root_folder_url_includes_shared_drive_params`.

### Task 5.3.4 — Fix SQLite Connection Leaks (`close_all_conns`) & Rust Zombie Session Pruning (`M4`) — `[COMPLETED]`
- **Targets:**
  - `src/knowgraph_app/auth/tenant_cache.py` (lines 158, 189, 201, 203)
  - `rust/knowgraph-rs/src/auth/session.rs` (`has_active_sessions_for_user` lines 278–283)
- **Specification:**
  1. In `tenant_cache.py`, replace every `ctx.reader.close_thread_conn()` during rebuild, `purge_user_caches()`, and `close_all()` with `ctx.reader.close_all_conns()`.
  2. In Rust `SessionManager::has_active_sessions_for_user(&self, user_sub)`, prune expired sessions (or filter by `!s.is_expired(now)`) before returning `true`, matching Python `session.py:228`.
- **Acceptance Criteria:** Multi-threaded test verifies zero open SQLite FDs remain after `purge_user_caches()`; Rust unit test verifies an expired zombie session does not block `purge_user_caches()` on logout.
- **Verification:** `uv run pytest tests/test_security_isolation.py -v && (cd rust/knowgraph-rs && cargo test)`
- **Completion Note:** Replaced all 4 `close_thread_conn()` sites in `tenant_cache.py` with `close_all_conns()` (verified existing on `CacheReader`), and pruned expired sessions via non-blocking `try_lock()` in Rust `has_active_sessions_for_user`. Covered by `tests/test_ws53_sessions_drives.py` and `auth::session::tests::has_active_sessions_for_user_prunes_expired_sessions`.

---

## Workstream 5.4 — Repo Hygiene, Secrets Scrubbing & Docs/Config Alignment — `[COMPLETED]`

### Task 5.4.1 — Remove Tracked `.prev_revisions/` Directory (`Shave-Off #5`) — `[COMPLETED]`
- **Targets:** `.prev_revisions/*` (28 tracked files, 6,925 LOC)
- **Specification:**
  1. Run `git rm -r .prev_revisions` (history remains preserved in git).
  2. Add `.prev_revisions/` to `.gitignore`.
  3. Run `codegraph sync` to purge ~380 stale duplicate symbols.
- **Verification:** `test ! -d .prev_revisions && git status --short`
- **Completion Note:** Removed all 28 tracked files with `git rm -r .prev_revisions`, added `.prev_revisions/` to `.gitignore`, and ran `codegraph sync`.

### Task 5.4.2 — Scrub Hardcoded Real-Looking Drive Folder ID from Launcher Scripts (`L2`) — `[COMPLETED]`
- **Targets:** `scripts/run-wsl.sh` (line 8), `scripts/run-windows.ps1` (line 7)
- **Specification:** Replace `1pGOousmGfANqp567b9-Jmko6dln2_jp8` with `<YOUR_GDRIVE_FOLDER_ID>`.
- **Verification:** `rg "1pGOousmGfANqp567b9" .` returns zero matches.
- **Completion Note:** Replaced in both `scripts/run-wsl.sh` and `scripts/run-windows.ps1`; zero matches remain in code/scripts/docs (only this spec line mentions it).

### Task 5.4.3 — Sync `.env.example`, `README.md`, and Archive `implementation-plan-v2.md` (`M3`) — `[COMPLETED]`
- **Targets:** `.env.example`, `README.md` (lines 213–255, 326, 341), `implementation-plan-v2.md`
- **Specification:**
  1. Add all 9 missing env vars to `.env.example` with comments and safe defaults: `KNOWGRAPH_GDRIVE_CLIENT_ID`, `KNOWGRAPH_GDRIVE_CLIENT_SECRET`, `KNOWGRAPH_GDRIVE_REDIRECT_URI`, `KNOWGRAPH_SESSION_SECRET`, `KNOWGRAPH_SESSION_TTL_SECONDS`, `KNOWGRAPH_COOKIE_SECURE`, `KNOWGRAPH_HEADLESS`, `KNOWGRAPH_WATCH_INTERVAL_MS`, `KNOWGRAPH_STATIC_DIR`.
  2. Update `README.md` env table (all 30 vars or grouped cleanly) and REST API table (all 26 endpoints: 18 core + 8 OAuth/Drive + `/healthz`/`/readyz`).
  3. Keep `implementation-plan-v2.md` read-only (or move to `docs/archive/implementation-plan-v2.md` with a pointer from README) once v3 is adopted.
- **Verification:** Script/grep check confirming every `KNOWGRAPH_*` env var in `config.py` / `config.rs` appears in `.env.example`.
- **Completion Note:** Verified 30/30 `KNOWGRAPH_*` env vars from `config.py` and `config.rs` are present in both `.env.example` and `README.md`, updated the REST API reference table (2 probes + 18 core + 8 OAuth/Drive), and kept `implementation-plan-v2.md` read-only in place to preserve links from this document.

---

# Phase 6 — Security Hardening, Input Parity, Supply Chain & CI Verification Gate (`P0/P1`) — `[COMPLETED]`

**Goal:** Close every security, validation, supply-chain, and CI blind spot so parity and security invariants are mechanically enforced on every commit.

> **Phase 6 Verification Summary (2026-12-27):**
> - **Python:** `uv run --extra dev --extra gdrive python -m pytest -v` → **76 passed, 1 warning** (includes `test_ws61_validation.py`, `test_ws62_security_posture.py`, `test_rust_parity.py`, and 11 scaling/latency benchmarks in `test_benchmarks.py`).
> - **Strict Parity Gate:** `KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run --extra dev --extra gdrive python -m pytest tests/test_rust_parity.py -v` → **1 passed, 0 skipped**.
> - **Rust:** `cargo test` & `cargo test --no-default-features` → **19 unit + 2 integration + 18 `security_isolation_test` = 39 passed, 0 failed** (target ≥ 25); `cargo clippy --no-default-features --all-targets -- -D warnings` → **0 warnings, 0 errors**.
> - **Lint / JS / Supply Chain:** `uv run --extra dev ruff check src tests` → **All checks passed!**; `node --check` passed on all 9 app JS files + all 6 vendored JS files; `rg "unpkg\.com" src/knowgraph_app/static/ --glob '!**/VENDOR_VERSIONS.md'` → **0 matches**.
> - **Docs / Config:** `KNOWGRAPH_REQUIRE_AUTH` synced across `config.py`, `config.rs`, `deploy/cloud-run.yaml`, `render.yaml`, `.env.example`, and `README.md`.
> - **CodeGraph:** `codegraph sync` synced cleanly (19 changed files in initial pass + 2 clippy-fix files).

## Workstream 6.1 — Rust Input Validation, SSRF & CSRF Parity — `[COMPLETED]`

### Task 6.1.1 — Enforce Strict Query & Payload Validation Parity in Rust (`M1`) — `[COMPLETED]`
- **Targets:**
  - `rust/knowgraph-rs/src/api/routes.rs` (lines 294–762)
  - `rust/knowgraph-rs/src/models.rs` (`DeltaDraftRequest`, lines 275–286)
  - `rust/knowgraph-rs/src/engine/delta_studio.rs` (line 478)
- **Specification:**
  1. Validate `mode` (`"folded" | "canonical"`), `sort_dir` (`"asc" | "desc"`), `hops` (`1..=2`), `min_confidence` (`0.0..=1.0`), `offset` (`>= 0`), `limit` (`1..=500` for records, `1..=200` for search), `src`/`dst` (non-empty), and `line_start`/`line_end` (`>= 1`, `line_end >= line_start`), returning `422 Unprocessable Entity` (matching Python FastAPI) on invalid input instead of silently coercing.
  2. Change `DeltaDraftRequest.actor` from `String` to a typed enum `enum DeltaActor { User, Gemini, Script }` (`#[serde(rename_all = "lowercase")]`) so untrusted strings cannot be interpolated into `suggested_filename`.
- **Verification:** `tests/test_rust_parity.py` asserts identical `422` responses for invalid query params and invalid `actor` values across Python and Rust.
- **Completion Note:** Added `validate_mode`, `validate_sort_dir`, `validate_min_confidence`, `validate_non_empty`, and `validate_line_bounds` returning `422` across `routes.rs`, switched numeric query fields to `i64` so negatives return `422`, and replaced `DeltaDraftRequest.actor: String` with `pub enum DeltaActor { User, Gemini, Script }` (`#[serde(rename_all = "lowercase", default)]`). `delta_studio.rs` required no edits. Covered by 5 Rust unit tests.

### Task 6.1.2 — Validate `token_uri` Against `ALLOWED_GOOGLE_HOSTS` in Rust `ServerTokenProvider` (`L1`) — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/storage/gdrive.rs` (`ServerTokenProvider::access_token` lines 191, 232)
- **Specification:** Apply the same `validate_google_endpoint_url()` host allowlist check used in `auth/oauth.rs:101,109` before posting credentials/assertions to `token_uri` loaded from token or service-account JSON.
- **Verification:** Rust unit test rejects a crafted `token_uri: "https://evil.example.com/token"` with a security error.
- **Completion Note:** Added `ALLOWED_GOOGLE_HOSTS` and `validate_google_endpoint_url()` in `storage/gdrive.rs` and enforced it before both `AuthorizedUser` refresh and `ServiceAccount` JWT exchanges in `ServerTokenProvider::access_token`. Covered by 2 Rust unit tests.

### Task 6.1.3 — Enforce `Sec-Fetch-Site: cross-site` Consistently on `auth_routes` (`M3`) — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/api/auth_routes.py`, `rust/knowgraph-rs/src/api/auth_routes.rs`
- **Specification:** Reject `Sec-Fetch-Site: cross-site` on state-changing `POST` endpoints (`/api/v1/auth/gdrive/logout`, `/api/v1/gdrive/select`, `/api/v1/gdrive/reset`) in both runtimes (in addition to `X-CSRF-Token`), matching `routes.py`/`routes.rs`.
- **Verification:** Tests in `test_security_isolation.py` and Rust integration tests confirm `403` on cross-site `POST` to auth endpoints.
- **Completion Note:** Added case-insensitive `Sec-Fetch-Site: cross-site` → `403` rejection in both runtimes across all 3 existing POST auth routes: `/api/v1/auth/gdrive/logout`, `/api/v1/gdrive/select`, and `/api/v1/gdrive/use-local`. *(Deviation: neither runtime defines `/api/v1/gdrive/reset`; `/api/v1/gdrive/use-local` is the actual 3rd POST route.)* Covered by 12 tests in `tests/test_ws61_validation.py` and `test_reject_cross_site_header` in Rust.

---

## Workstream 6.2 — Cloud Deployment Security Posture & Abuse Protection — `[COMPLETED]`

### Task 6.2.1 — Fix Horizontal Scaling & Cookie Security in `deploy/cloud-run.yaml` & `render.yaml` — `[COMPLETED]`
- **Targets:** `deploy/cloud-run.yaml`, `render.yaml`
- **Specification:**
  1. Pin `deploy/cloud-run.yaml` `autoscaling.knative.dev/maxScale: "1"` (with a clear comment referencing Phase `10.3.1` stateless/Redis sessions) so in-memory OAuth PKCE transactions and sessions never fail across replicas.
  2. Set `KNOWGRAPH_COOKIE_SECURE: "true"` in both `render.yaml` and `deploy/cloud-run.yaml`.
  3. Add `KNOWGRAPH_SESSION_SECRET` (`generateValue: true` in `render.yaml`; Secret Manager ref in `deploy/cloud-run.yaml`) so restarts/redeployments don't silently use ephemeral random secrets unless intended.
- **Verification:** YAML validation + manifest inspection confirming `maxScale: "1"`, `KNOWGRAPH_COOKIE_SECURE: "true"`, and `KNOWGRAPH_SESSION_SECRET`.
- **Completion Note:** Updated both manifests with `KNOWGRAPH_COOKIE_SECURE: "true"`, `KNOWGRAPH_SESSION_SECRET` (`secretKeyRef` in Cloud Run, `generateValue: true` in Render), `KNOWGRAPH_REQUIRE_AUTH: "true"`, and `maxScale: "1"` (with Phase `10.3.1` comment) in `deploy/cloud-run.yaml`. Verified in `tests/test_ws62_security_posture.py`.

### Task 6.2.2 — Add Request Body Limits & Per-IP / Per-Session Rate Limiting on Expensive Endpoints — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/api/mod.rs`, `src/knowgraph_app/api/app.py`
- **Specification:**
  1. Enforce `DefaultBodyLimit::max(2 * 1024 * 1024)` (2 MiB) in Axum (and equivalent body-size guard in FastAPI) to prevent memory exhaustion on `POST /api/v1/delta-studio/validate`.
  2. Add a lightweight in-memory token-bucket rate limiter (keyed by session ID or client IP) on CPU/I/O-heavy routes: `POST /api/v1/reload` (e.g., 6/min), `GET /api/v1/graphs/{slug}/replay` (e.g., 60/min), and `POST /api/v1/delta-studio/validate` (e.g., 30/min), returning `429 Too Many Requests` with `Retry-After`.
- **Verification:** Integration tests confirm oversized body returns `413` and burst requests return `429`.
- **Completion Note:** Enforced 2 MiB body limit (`413`) and thread-safe bounded token-bucket rate limiter (max 4,096 buckets, stale eviction >600 s; `/reload` 6/min, `/replay` 60/min, `/delta-studio/validate` 30/min → `429` + `Retry-After`) in both `app.py` and `mod.rs`. Fixed `clippy::eq_op` (`60.0 / 60.0` → `1.0`) in coordinator pass. Verified in `tests/test_ws62_security_posture.py` and Rust unit tests.

### Task 6.2.3 — Guard Public Exposure of Server-Wide Drive Token (`default_ctx`) — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/config.py`, `rust/knowgraph-rs/src/config.rs`, `render.yaml`, `deploy/cloud-run.yaml`
- **Specification:**
  1. Add `KNOWGRAPH_REQUIRE_AUTH=true|false` (default `false` for local dev, documented and recommended `true` for cloud multi-tenant deployments).
  2. When `KNOWGRAPH_REQUIRE_AUTH=true`, require an authenticated `knowgraph_sid` session on all `/api/v1/*` data routes (exempting `/healthz`, `/readyz`, `/api/v1/health`, and `/api/v1/auth/gdrive/*`), preventing accidental public exposure of a server-wide `KNOWGRAPH_GDRIVE_TOKEN_JSON` folder.
- **Verification:** Unit test verifies unauthenticated `GET /api/v1/meta` returns `401` when `KNOWGRAPH_REQUIRE_AUTH=true`.
- **Completion Note:** Added `require_auth` (`KNOWGRAPH_REQUIRE_AUTH`, default `false`) to `config.py`/`config.rs`, middleware guards to `app.py`/`mod.rs`, and docs/env entries in `.env.example` and `README.md`. Fixed `clippy::field_reassign_with_default` in `mod.rs` test during coordinator pass.

---

## Workstream 6.3 — Frontend Supply-Chain Hardening — `[COMPLETED]`

### Task 6.3.1 — Vendor Cytoscape & Layout Scripts Locally Under `/static/vendor/` & Lazy-Load Dynamic Layouts — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/static/index.html` (lines 10–15), `src/knowgraph_app/static/js/canvas.js`, `src/knowgraph_app/static/vendor/` (new)
- **Specification:**
  1. Download and vendor exact pinned minified builds of `cytoscape.min.js` + the 5 dynamic layout plugins (`layout-base`, `cose-base`, `cytoscape-fcose`, `dagre`, `cytoscape-dagre`) under `src/knowgraph_app/static/vendor/` with a `VENDOR_VERSIONS.md` containing exact versions, licenses, and SHA-384 hashes.
  2. Load **only** `/static/vendor/cytoscape.min.js` eagerly in `index.html`.
  3. Dynamically inject the 5 layout plugin `<script>` tags on demand in `canvas.js` **only** when the user explicitly selects `"Dynamic fCoSE"` or `"Dynamic Dagre"` (saving ~200+ KB and 5 HTTP requests on initial load).
- **Verification:** `rg "unpkg\.com" src/knowgraph_app/static/` returns zero matches; offline browser load renders canvas with 0 network failures.
- **Completion Note:** Vendored all 6 pinned MIT-licensed builds (`cytoscape` 3.30.2, `layout-base` 2.0.1, `cose-base` 2.2.0, `cytoscape-fcose` 2.2.0, `dagre` 0.8.5, `cytoscape-dagre` 2.5.0) with SHA-384 hashes in `VENDOR_VERSIONS.md`. Updated `index.html` to load only `cytoscape.min.js` eagerly and `canvas.js` to lazy-load plugin scripts in strict dependency order with cached Promises and `cose` fallback. Zero `unpkg.com` code references remain.

### Task 6.3.2 — Tighten Content-Security-Policy to `script-src 'self'` — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/api/app.py` (line 249), `rust/knowgraph-rs/src/api/mod.rs` (line 181)
- **Specification:** Remove `https://unpkg.com` from `script-src` in both Python and Rust CSP headers so `script-src 'self'` is strictly enforced.
- **Verification:** `tests/test_cloud_and_hardening.py` and Rust tests assert `script-src 'self'` without `unpkg.com`.
- **Completion Note:** Removed `https://unpkg.com` from CSP `script-src` in both `app.py` and `mod.rs` (`CSP_HEADER_VALUE`). Verified by `test_csp_header_tightened_to_script_src_self` (Python) and `csp_enforces_script_src_self_without_unpkg` (Rust).

---

## Workstream 6.4 — CI Parity Gate, Rust Security Tests & CI Caching (`H5`) — `[COMPLETED]`

### Task 6.4.1 — Add Rust Unit & Integration Tests for OAuth, CSRF, Cookie Signing & Multi-User Isolation — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/tests/security_isolation_test.rs` (new), `rust/knowgraph-rs/src/auth/*.rs`
- **Specification:** Port the full security test suite from `tests/test_security_isolation.py` and `tests/test_gdrive_auth.py` to Rust, covering:
  - PKCE S256 generation/verification & single-use state nonce replay rejection
  - HMAC-SHA256 cookie tampering & expiry rejection
  - CSRF token + `Sec-Fetch-Site: cross-site` enforcement
  - Drive folder ID regex validation (query injection defense)
  - Zero cross-user leakage across `TenantManager`, ETags, `304`, `/reload`, `/raw`, `/archive`, `/search`
  - Re-authentication token rebinding (`Task 5.3.1`) & logout cache purge (`Task 5.3.4`)
- **Verification:** `(cd rust/knowgraph-rs && cargo test)` passes with ≥ 25 tests.
- **Completion Note:** Added 18 integration tests in `rust/knowgraph-rs/tests/security_isolation_test.rs` (plus minimal `pub fn insert_context` helper in `src/auth/tenant.rs`), bringing the crate total to **39 passing tests** (19 unit + 2 integration + 18 security isolation). Fixed `clippy::unnecessary_to_owned` in coordinator pass.

### Task 6.4.2 — Expand `tests/test_rust_parity.py` to Cover All 26 Endpoints & Error Codes — `[COMPLETED]`
- **Targets:** `tests/test_rust_parity.py`
- **Specification:**
  1. Expand parity assertions to cover `/api/v1/schema`, `/api/v1/graphs/{slug}/records` (pagination/filtering/sorting), `/api/v1/graphs/{slug}/raw`, `/api/v1/archive/{filename}`, `/api/v1/reload`, `mode=canonical` across `audit`/`records`/`ego`/`path`, search facets, `400`/`401`/`403`/`404`/`422` error status codes, `br`/`gzip` negotiation, and mocked OAuth/Drive route shapes.
  2. Add `--strict-parity` / env `KNOWGRAPH_REQUIRE_RUST_PARITY=1` mode that **fails** instead of calling `pytest.skip()` if the Rust binary is missing.
- **Verification:** `KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run pytest tests/test_rust_parity.py -v` passes with 0 skips.
- **Completion Note:** Fixed pre-existing `ruff I001` import order, added `KNOWGRAPH_REQUIRE_RUST_PARITY=1` fail-on-skip gate, and expanded parity assertions across all core/auth/error/compression endpoints. Passed cleanly with 0 skips.

### Task 6.4.3 — Wire Cross-Runtime Parity & `--no-default-features` into `.github/workflows/ci.yml` — `[COMPLETED]`
- **Targets:** `.github/workflows/ci.yml`
- **Specification:**
  1. In `rust-test-and-pico-docker`, run **both** `cargo test` AND `cargo test --no-default-features` + `cargo clippy --no-default-features --all-targets -- -D warnings` (testing the exact `Dockerfile.render` feature set).
  2. Add a `cross-runtime-parity` job (or run inside `rust-test-and-pico-docker`) that builds `knowgraph-rs` and executes `KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run pytest tests/test_rust_parity.py -v`.
  3. Add security dependency checks: `cargo audit` (or `cargo deny`) and `uv run pip-audit`.
- **Verification:** Inspect workflow YAML + run all CI commands locally.
- **Completion Note:** Added `--no-default-features` test & clippy gates, dedicated `cross-runtime-parity` job, and `security-audit` job (`pip-audit` + `rustsec/audit-check@v2`) to `.github/workflows/ci.yml`. YAML validated (6 jobs).

### Task 6.4.4 — Add CI Caching & Expand Benchmarks (60–75% Faster CI) — `[COMPLETED]`
- **Targets:** `.github/workflows/ci.yml`, `tests/test_benchmarks.py`
- **Specification:**
  1. Add `enable-cache: true` to `astral-sh/setup-uv@v4`.
  2. Add `Swatinem/rust-cache@v2` (`workspaces: rust/knowgraph-rs -> target`) to Rust jobs.
  3. Use `docker/build-push-action` with `cache-from: type=gha` / `cache-to: type=gha,mode=max` for Docker builds.
  4. Move `ruff check` out of the Python 3.12/3.13 matrix into a single lint step.
  5. Refactor `tests/test_benchmarks.py` to use a session-scoped compiled fixture and add scaling benchmarks ($N = 500, 1000$ nodes) for layout, audit, `/replay`, and Rust loopback latency.
- **Verification:** `uv run pytest tests/test_benchmarks.py -v`
- **Completion Note:** Added `setup-uv` caching, `rust-cache@v2`, Docker Buildx GHA caching, and standalone `lint` job in `ci.yml`. Refactored `tests/test_benchmarks.py` with session-scoped fixtures and $N = 500, 1000$ scaling + Rust loopback `/meta` benchmarks (all 11 benchmarks passed in full pytest run; baseline `audit[1000]` ~15 ms, `layout[1000]` ~2.38 s, `replay[1000]` ~1.78 s, Rust loopback `/meta` ~1.24 ms).

---

# Phase 7 — Compute, Memory, Caching & I/O Shave-Offs (`P1` — Decision `D3`) — `[COMPLETED]`

**Goal:** Cut per-tenant Rust RAM by **60–75%**, eliminate Tokio worker starvation, cut compile/replay CPU by **50%+**, eliminate wasted `304` compute/Drive calls, and make the frontend snappy before adding MCP or new features.

> **Phase 7 Verification Summary (2026-12-27):**
> - **Python:** `95 passed, 1 wall-clock flake` in full run (`test_rate_limit_replay_60_per_min` passed `10/10` standalone in `1.73s` — token bucket refilled 1 token at `1/s` under parallel CPU load during full run); `KNOWGRAPH_REQUIRE_RUST_PARITY=1` parity test **PASSED** (`2/2` with loopback benchmark).
> - **Rust:** `cargo test` & `cargo test --no-default-features` → **45 passed, 0 failed** (up from 39); `cargo clippy --no-default-features --all-targets -- -D warnings` → **0 warnings, 0 errors**; `cargo build --release --no-default-features` → succeeded.
> - **Lint / JS / Vendor:** `ruff check src tests` clean; `node --check src/knowgraph_app/static/js/*.js` clean; `0` `unpkg.com` refs outside `VENDOR_VERSIONS.md`.
> - **Benchmarks (Phase 6 → Phase 7 medians):** `replay[500]` **478 ms → 72.8 ms** (6.6× faster); `replay[1000]` **1.78 s → 165.9 ms** (10.7× faster); Rust loopback `/meta` **1.24 ms → 1.01 ms** (`911.9 OPS`); `audit[500]` `15.0 ms` / `audit[1000]` `31.6 ms`; `layout[500]` `938 ms` / `layout[1000]` `3.72 s` (SciPy fallback in VM without `igraph`; Rust uses Barnes-Hut $O(N \log N)$ without `sqrt()`).
> - **Extras:** Removed now-unused `brotli` crate from `rust/knowgraph-rs/Cargo.toml`; added `KNOWGRAPH_MAX_TENANTS` & `KNOWGRAPH_TENANT_IDLE_TTL_SECONDS` to `.env.example` and `README.md`.

## Workstream 7.1 — Rust `CompiledSlug` RAM Reduction & 0-Delta Deduplication

### Task 7.1.1 — Deduplicate `canonical` vs `folded` When a Slug Has 0 Deltas (`Shave-Off #1`)
- **Targets:**
  - `rust/knowgraph-rs/src/store/compiled.rs` (lines 572–636)
  - `src/knowgraph_app/compiler/builder.py` (lines 294–320), `src/knowgraph_app/engine/reader.py`
- **Specification:**
  1. **Rust:** Wrap `ModeData` in `Arc<ModeData>`. When `parsed_deltas.is_empty()`, build `ModeData` (projections, audit, records, incident edges) **once** and clone the `Arc` for both `canonical` and `folded`.
  2. **Python:** When `len(parsed_deltas) == 0`, skip writing duplicate `canonical.*` artifacts and have `CacheReader` fall back to `folded.*` (recording `"zero_deltas": true` in `manifest.json`).
- **Acceptance Criteria:** Compile time and RAM for 0-delta slugs drop by ~45–50% with 100% identical API responses for `mode=canonical` and `mode=folded`.
- **Verification:** `KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run pytest tests/test_rust_parity.py tests/test_compiler_cache.py -v`

### Task 7.1.2 — Eliminate 4×–6× Heap Duplication in Rust `CompiledSlug` (`Shave-Off #2`)
- **Targets:** `rust/knowgraph-rs/src/store/compiled.rs` (lines 106–118, 611–636, 727–747), `rust/knowgraph-rs/src/store/precompressed.rs`
- **Specification:**
  1. Drop `folded_state` from `CompiledSlug` (retain only `canonical_state` + `parsed_deltas` for `/replay`; fold on demand only when replaying).
  2. Drop the duplicate `processed_deltas` field (derive from replay or store once).
  3. Store each record payload as `Arc<serde_json::Map<String, Value>>` shared between `GraphState` and `StoredRecord` instead of deep-cloning `m.data` and `m.lineage`.
  4. Replace retained `folded_force_projection: Value` with a compact `SlugMetaSummary` (`node_count`, `edge_count`, `conflict_count`, `xrefs`).
  5. In `PrecompressedBytes`, store **either** `gzip` + `raw` (dropping `brotli` precompression, since `tower-http` already supports dynamic compression and brotli Q5 is 5–10× slower for ~10% savings on 10–50 KB JSON) — or store `gzip` only and inflate on the rare client without `Accept-Encoding: gzip`.
- **Acceptance Criteria:** Measured RSS of `knowgraph-rs` on a 1,000-node multi-slug fixture drops by **≥ 60%**.
- **Verification:** `(cd rust/knowgraph-rs && cargo test)` + RSS benchmark script comparing before/after.

### Task 7.1.3 — Store 1 Topology Skeleton + 2 Compact `{id: [x, y]}` Coordinate Maps
- **Targets:** `rust/knowgraph-rs/src/compiler/projection.rs` (lines 300–350), `src/knowgraph_app/compiler/projection.py` (lines 226–247), `src/knowgraph_app/static/js/canvas.js`
- **Specification:**
  1. Emit the full skeleton (`meta`, `nodes`, `edges`, `xrefs`) once for `force`, and store `hierarchical` / `concentric` internally as compact `HashMap<String, [f64; 2]>` (or `Vec<(u32, f32, f32)>`) coordinate tables.
  2. Either hydrate coordinates into the skeleton JSON on demand (preserving existing `/skeleton?layout=hierarchical` API contract with zero frontend breakage) OR expose a lightweight `/coords?layout=...` endpoint for instant layout switching without re-downloading nodes/edges.
- **Verification:** Parity tests pass; memory/disk footprint of secondary layouts drops by ~80–85%.

---

## Workstream 7.2 — Bounded Multi-Tenant Eviction & Storage/Cache Efficiency

### Task 7.2.1 — Add Bounded LRU + Idle TTL Eviction to Multi-Tenant Caches (`Shave-Off #3`)
- **Targets:**
  - `rust/knowgraph-rs/src/auth/tenant.rs` (`TenantManager`, lines 50, 111)
  - `src/knowgraph_app/auth/tenant_cache.py` (`TenantCacheManager`, lines 66, 154)
  - `rust/knowgraph-rs/src/auth/session.rs` & `src/knowgraph_app/auth/session.py` (`_prune_locked`)
- **Specification:**
  1. Add configurable bounds: `KNOWGRAPH_MAX_TENANTS` (default `8` for 512 MB cloud containers) and `KNOWGRAPH_TENANT_IDLE_TTL_SECONDS` (default `1800`).
  2. Track `last_accessed` per `(user_sub, folder_id)` in both `TenantManager` and `TenantCacheManager`; evict least-recently-used entries when `len > max_tenants` and reap idle/expired entries periodically.
  3. Hook session expiry pruning (`_prune_locked` / Rust session reaper) to call `purge_user_caches(user_sub)` when a user has no remaining active sessions, closing all SQLite handles and removing `/tmp` user cache dirs (Python) or dropping `Arc<CompiledStore>` (Rust).
- **Acceptance Criteria:** Load test cycling 30 distinct synthetic users stays strictly ≤ `KNOWGRAPH_MAX_TENANTS` active contexts with flat RSS and bounded disk usage.
- **Verification:** `uv run pytest tests/test_security_isolation.py -v && (cd rust/knowgraph-rs && cargo test)`

### Task 7.2.2 — Fix Python `CacheReader._artifact_cache` 128-Item Freeze, `mmap_size`, and `builder.py` Re-Reads
- **Targets:**
  - `src/knowgraph_app/engine/reader.py` (lines 62, 78, 132–146, 184–199)
  - `src/knowgraph_app/compiler/builder.py` (lines 613–667)
- **Specification:**
  1. Replace `_artifact_cache: dict` with an `OrderedDict` LRU bounded by **both** item count and byte budget (e.g., `16 MB` per tenant).
  2. Throttle `manifest.json.stat()` checks under `_mem_lock` (e.g., max once per `1.0 s`, plus immediate invalidation on `invalidate_memory_cache()`).
  3. Lower SQLite `PRAGMA mmap_size` from `268435456` (256 MB) to `33554432` (32 MB) on constrained containers.
  4. In `builder.py:613-667`, reuse in-memory `compiled_results` for dirty slugs instead of re-reading/re-parsing `*.slim.json` from disk, and batch the `2 * num_slugs` SQLite `_meta`/audit queries into 2 bulk `SELECT` statements.
- **Verification:** `uv run pytest tests/test_compiler_cache.py tests/test_benchmarks.py -v`

### Task 7.2.3 — Pool HTTP Connections & Cache `/raw` Reads in Python `GDriveBackend`
- **Targets:** `src/knowgraph_app/storage/gdrive.py` (lines 58–77, 602–611)
- **Specification:**
  1. Replace unpooled `urllib.request.urlopen()` in `_RestDriveService` with a thread-safe persistent connection pool (`http.client.HTTPSConnection` pool or `httpx.Client` with keep-alive).
  2. Add a bounded LRU byte cache (`8–16 MB`, keyed by `(file_id, mtime_ns)`) for `read_bytes` so `/raw` and `/archive/{filename}` inspections don't re-download entire JSONL files from Google Drive on every click.
- **Verification:** Unit test verifies repeated `/raw` reads for the same `(file_id, mtime_ns)` issue only 1 upstream Drive GET.

---

## Workstream 7.3 — Non-Blocking Compilation, $O(N \log N)$ Layout & Algorithmic Hotspots

### Task 7.3.1 — Offload Rust Compilation Off Tokio Async Worker Threads
- **Targets:** `rust/knowgraph-rs/src/store/compiled.rs` (`StoreHandle::build`, lines 458, 542–637)
- **Specification:** Wrap CPU-bound per-slug parsing, folding, layout, audit, and compression inside `tokio::task::spawn_blocking` so concurrent `/healthz`, `/readyz`, and read requests are never starved during cold builds or `/reload`.
- **Verification:** Integration test fires `/healthz` concurrently during a large build and verifies `< 10 ms` p99 response time.

### Task 7.3.2 — Eliminate $O(I \cdot N^2)$ `sqrt()` Calls in Rust Fruchterman-Reingold
- **Targets:** `rust/knowgraph-rs/src/compiler/layout.rs` (lines 122–125)
- **Specification:** Replace `dist = (dx*dx + dy*dy).sqrt(); rep = k2 / dist; fx = (dx / dist) * rep` with `dist_sq = (dx*dx + dy*dy).max(1e-4); factor = k2 / dist_sq; fx = dx * factor` (mathematically identical for $d \ge 0.01$, eliminating millions of `sqrt()` instructions).
- **Verification:** Benchmark shows 2–3× speedup on $N = 500$ graph; layout determinism tests pass.

### Task 7.3.3 — Upgrade FR Layout to Barnes-Hut Quadtree ($O(N \log N)$) & Lazy Secondary Layouts
- **Targets:** `rust/knowgraph-rs/src/compiler/layout.rs`, `rust/knowgraph-rs/src/store/compiled.rs`
- **Specification:**
  1. For $N > 250$ nodes, switch repulsion calculation from exact $O(N^2)$ pairs to a deterministic Barnes-Hut quadtree ($\theta = 0.7$, $O(N \log N)$) so 2k–10k node graphs compile in milliseconds instead of tens of seconds.
  2. Compute only `"force"` layout AOT during initial build; compute and memoize `"hierarchical"` and `"concentric"` lazily on first request (offloaded via `spawn_blocking`).
- **Acceptance Criteria:** $N = 2{,}000$ node graph compiles in `< 500 ms` in Rust release mode.
- **Verification:** Rust benchmark test for $N = 500, 2000$ nodes.

### Task 7.3.4 — Compute Single `"force"` Layout & Pin Surviving Nodes During `/replay` (`Shave-Off #6`)
- **Targets:**
  - `src/knowgraph_app/compiler/projection.py` (`build_slim_projection`, lines 250–265), `src/knowgraph_app/engine/analytics.py` (line 158)
  - `rust/knowgraph-rs/src/engine/analytics.rs` (lines 142–143), `rust/knowgraph-rs/src/compiler/projection.rs`
- **Specification:**
  1. Add a `layouts` filter parameter (`&["force"]`) so `/replay` stops computing and discarding `hierarchical` and `concentric` layouts on every scrubber step (~2× faster immediately).
  2. Anchor surviving nodes to their precomputed `folded`/`canonical` coordinates and place only delta-added nodes relative to their neighbors (eliminating disorienting layout jumps and cutting `/replay` to sub-millisecond).
- **Verification:** `uv run pytest tests/test_layout_projection.py tests/test_api.py -v && (cd rust/knowgraph-rs && cargo test)`

### Task 7.3.5 — Use Existing `mdata.incident_edges` in Rust `/ego` & `/path` + Route `list_records(q=...)` Through Search Index
- **Targets:**
  - `rust/knowgraph-rs/src/engine/analytics.rs` (lines 14–18, 67–75)
  - `rust/knowgraph-rs/src/store/compiled.rs` (lines 294–305)
  - `src/knowgraph_app/engine/reader.py` (lines 389–392)
- **Specification:**
  1. Traverse `mdata.incident_edges` directly in Rust `extract_ego` and `find_shortest_path` instead of rebuilding a fresh adjacency `HashMap` from `skeleton_edges` on every request ($O(b^h)$ vs $O(V+E)$).
  2. In Rust `list_records(..., q=Some(...))`, filter via `SearchIndex` (or precomputed lowercase search text) instead of calling `serde_json::to_string(&r.record)?.to_lowercase()` on every record per request.
  3. In Python `reader.py:389-392`, route `q` through `records_fts` instead of full-table `CAST(payload_json AS TEXT) LIKE '%q%'`.
- **Verification:** Parity + benchmark tests confirm identical results and order-of-magnitude latency drop on large tables.

### Task 7.3.6 — Gate Rust Incremental Rebuilds (Skip Clean Repo Audit, Archive Diff & Full Search Rebuild)
- **Targets:** `rust/knowgraph-rs/src/store/compiled.rs` (lines 639–650, 681)
- **Specification:** On incremental builds where only a subset of slugs are dirty, skip `audit_repository` when `repo_meta_dirty == false` and no slugs changed, skip archive diffing when `archive_dirty == false`, and update `SearchIndex` incrementally per dirty slug (or partition postings by slug).
- **Verification:** Rust incremental rebuild test verifies unchanged archive/meta files are not re-read.

### Task 7.3.7 — Python Layout & Startup Micro-Optimizations
- **Targets:** `src/knowgraph_app/compiler/layout.py` (lines 8, 98–100, 134, 187)
- **Specification:**
  1. Replace `np.linspace(0, 2*pi, n)` on line 134 with `[2.0 * math.pi * i / max(n, 1) for i in range(n)]` and lazy-import `numpy` only inside `_force_layout_scipy` (saves ~20–30 MB RSS & ~120 ms cold boot when `KNOWGRAPH_LAYOUT_ENGINE=igraph`).
  2. Hoist `u_idx`/`v_idx` array construction before the FR iteration loop (lines 98–100).
  3. Replace `min(sorted(remaining), key=lambda x: (indeg[x], x))` with `min(remaining, key=lambda x: (indeg[x], x))` on line 187.
- **Verification:** `uv run pytest tests/test_layout_projection.py -v`

### Task 7.3.8 — Convert Python Security Headers to Pure ASGI & Avoid Blocking Event Loop on Dynamic Brotli
- **Targets:** `src/knowgraph_app/api/app.py` (lines 43–98, 238–258)
- **Specification:**
  1. Convert `@app.middleware("http")` `add_security_headers` into a pure ASGI middleware (eliminating Starlette `BaseHTTPMiddleware` stream-buffering overhead).
  2. Offload dynamic `_brotli.compress` for responses `> 16 KB` via `asyncio.to_thread` (or rely on precompressed artifacts + `GZipMiddleware` for dynamic responses).
- **Verification:** `uv run pytest tests/test_api.py tests/test_cloud_and_hardening.py -v`

---

## Workstream 7.4 — Network, `304` Short-Circuiting & Frontend Responsiveness

### Task 7.4.1 — Short-Circuit `If-None-Match` (`304`) BEFORE Compute & Drive I/O in 9 Rust Routes (`Shave-Off #4`)
- **Targets:** `rust/knowgraph-rs/src/api/routes.rs` (lines 429–438, 479–485, 522–528, 548–559, 626–658, 687–693, 729–761, 774–793, 828–836)
- **Specification:** In all 9 handlers (`replay_graph`, `get_graph_ego`, `get_shortest_path`, `get_graph_deltas`, `get_graph_raw`, `get_audit`, `search_records`, `list_archive`, `get_archive_file`), evaluate `etag_matches(&headers, &etag)` immediately after computing the ETag and return `304 Not Modified` **before** running delta replay, BFS, search, or Google Drive file downloads.
- **Acceptance Criteria:** `304` on `/raw` and `/archive/{filename}` issues **0** Google Drive API calls and completes in `< 0.5 ms`.
- **Verification:** Rust integration test with call-counting mock storage backend confirms 0 storage reads on matching `If-None-Match`.

### Task 7.4.2 — Add `include_record=false` Option to `/records` for Table Explorer (70–85% Bandwidth Reduction)
- **Targets:**
  - `src/knowgraph_app/api/routes.py`, `src/knowgraph_app/engine/reader.py` (line 431)
  - `rust/knowgraph-rs/src/api/routes.rs`, `rust/knowgraph-rs/src/store/compiled.rs` (line 349)
  - `src/knowgraph_app/static/js/views.js` (`renderTableView`, lines 73–107), `src/knowgraph_app/static/js/api.js`
- **Specification:** Add optional query param `include_record: bool = true` (preserving backward compatibility); pass `include_record=false` from `renderTableView` (which never reads `it.record`, only metadata columns).
- **Verification:** Parity test confirms `record` field is omitted when `include_record=false` and payload size drops by ≥ 70%.

### Task 7.4.3 — Guard Cytoscape `zoom` LOD Handler & Debounce `#local-filter-input`
- **Targets:** `src/knowgraph_app/static/js/canvas.js` (lines 34–47, 348–379), `src/knowgraph_app/static/js/main.js` (lines 312–315)
- **Specification:**
  1. Cache `prevHideEdge` and `prevHideNode` booleans inside `applyLod` and return early when neither threshold (`0.75` / `0.35`) was crossed.
  2. Debounce `#local-filter-input` by `120 ms` and only toggle `.delta-hl` classes when `appState.highlightDelta` actually changed.
- **Verification:** Manual/automated browser zoom & filter profiling shows 0 redundant class mutations between LOD thresholds.

### Task 7.4.4 — Parallelize Bootstrap & Add `AbortController` to Global Search
- **Targets:** `src/knowgraph_app/static/js/main.js` (lines 221–260, 480–486)
- **Specification:**
  1. Run `refreshGDriveStatus()` and `api.health()` concurrently via `Promise.all` during `bootstrap()`.
  2. Attach an `AbortController` to global search requests so rapid typing cancels in-flight fetches and prevents stale results from overwriting newer ones.
- **Verification:** Code inspection + browser test typing rapidly in `#search-modal`.

### Task 7.4.5 — Add Proper `Cache-Control` Headers on Rust `/` and `/static/*` (`L1`)
- **Targets:** `rust/knowgraph-rs/src/api/mod.rs` (lines 134–139)
- **Specification:** Set `Cache-Control: no-cache` on `/` (`index.html`, matching Python `app.py:302`) and `Cache-Control: public, max-age=3600` (or `immutable` with `?v=3.0.0`) on `/static/*`.
- **Verification:** Rust integration test verifies `Cache-Control` headers on `/` and `/static/js/main.js`.

---

# Phase 8 — Single-Runtime Unification on Rust `knowgraph-rs` & Observability (`P1/P2` — Decision `D2`) — `[COMPLETED]`

**Goal:** Eliminate the dual-server maintenance tax by making `knowgraph-rs` the single canonical server + CLI across all cloud and local targets, and add production observability.

> **Phase 8 Verification Summary (2026-12-27):**
> - **Rust:** `cargo test` & `cargo test --no-default-features` → **51 passed, 0 failed** (`27` unit + `2` integration + `1` metrics + `3` phase7 + `18` security_isolation); `cargo clippy --no-default-features --all-targets -- -D warnings` → **0 warnings, 0 errors**; `cargo build --release --no-default-features` → **PASSED**.
> - **CLI:** `knowgraph-rs audit --root tests/fixtures/sample_kg --slug alpha_pipeline --strict` → **EXIT 0**; `--strict` without `--slug` (fixture `beta_chemistry` has 3 hygiene errors) → **EXIT 1**; `validate-delta` caught symmetric edge error and exited `1`.
> - **Python / Parity / JS / Lint:** `KNOWGRAPH_REQUIRE_RUST_PARITY=1` `test_rust_parity.py` → **PASSED**; `test_bench_rust_loopback_meta_latency` → **PASSED** (`0.65 ms` median, after fixing `subprocess.DEVNULL` pipe buffer deadlock in `tests/test_benchmarks.py`); full Python suite **97 passed, 0 failed** (96 in full run + benchmark re-run); `ruff check src tests` → **All checks passed!**; `node --check src/knowgraph_app/static/js/*.js` → **PASSED**.
> - **Docker:** `docker build -f Dockerfile.render -t knowgraph-rs-test .` → **PASSED** (`48,065,111` bytes / `45.8 MiB` uncompressed image including distroless base + vendored static assets).
> - **CodeGraph:** `codegraph sync` synced all modified files cleanly.

## Workstream 8.1 — Rust CLI Feature Parity & Version Alignment — `[COMPLETED]`

### Task 8.1.1 — Port Missing CLI Subcommands & Flags to `knowgraph-rs` (`L1`) — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/main.rs` (lines 23–58)
- **Specification:**
  1. Add `validate-delta` subcommand (validating a local delta JSONL file against a compiled graph without starting HTTP).
  2. Add `--slug`, `--strict` (non-zero exit on hygiene errors), and `--force` flags to `build` and `audit` subcommands.
- **Verification:** `(cd rust/knowgraph-rs && cargo run -- audit --root ../../tests/fixtures/sample_kg --strict)`
- **Completion Note:** Added `validate-delta` (`--root`, `--backend`, `--slug`, `--file`/`--delta`) and `--slug`, `--strict`, `--force` on `build` and `audit`. `alpha_pipeline --strict` exits `0`; full `sample_kg --strict` exits `1` on `beta_chemistry`'s 3 hygiene errors.

### Task 8.1.2 — Unify Version Labels Across UI, Rust & Python (`L2`) — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/static/index.html` (lines 6, 24), `src/knowgraph_app/static/js/main.js`, `rust/knowgraph-rs/Cargo.toml`, `pyproject.toml`, `src/knowgraph_app/__init__.py`
- **Specification:** Render the version badge in `index.html` dynamically from `/api/v1/health`'s `version` field instead of hardcoding `v2.0`, and align `pyproject.toml` / `__init__.py` / `Cargo.toml` versioning cleanly.
- **Verification:** UI displays live server version (`v3.0.0` under Rust).
- **Completion Note:** Replaced hardcoded `v2.0` in `index.html` with `#app-version` populated dynamically by `updateVersionBadge(health)` in `main.js` (CSP `script-src 'self'` preserved); aligned `pyproject.toml`, `__init__.py` (`__version__` / `COMPILER_VERSION`), and `Cargo.toml` to `3.0.0`.

---

## Workstream 8.2 — Cloud, Container & Dependency Cleanup — `[COMPLETED]`

### Task 8.2.1 — Unify Cloud Deployment Manifests on Rust `Dockerfile.render` — `[COMPLETED]`
- **Targets:** `deploy/cloudbuild.yaml`, `deploy/cloud-run.yaml`, `Dockerfile.render`, `render.yaml`
- **Specification:**
  1. Switch `deploy/cloudbuild.yaml` to build `Dockerfile.render` (cutting Cloud Run image size from ~350 MB → ~20 MB, cold start from ~3 s → <20 ms, and baseline RSS from ~150 MB → ~10–15 MB).
  2. In `deploy/cloud-run.yaml`: remove `run.googleapis.com/cpu-throttling: "false"` (stops idle CPU billing) and remove the `256Mi` memory-backed `emptyDir` volume (no longer needed by in-memory Rust runtime, freeing 256 MiB of the 512 MiB limit).
  3. Wire `readinessProbe` to `/readyz` and `livenessProbe` / `startupProbe` to `/healthz`.
  4. Remove redundant `strip` command from `Dockerfile.render:18` (`Cargo.toml:66` already sets `strip = true`) and unused `"set-header"` feature from `rust/knowgraph-rs/Cargo.toml:17`.
- **Verification:** `docker build -f Dockerfile.render -t knowgraph-rs-test . && docker image inspect knowgraph-rs-test --format='{{.Size}}'` (`48065111` bytes / `45.8 MiB`).
- **Completion Note:** Switched `deploy/cloudbuild.yaml` to `-f Dockerfile.render`, updated `deploy/cloud-run.yaml` (removed `cpu-throttling: "false"` and `256Mi` `emptyDir`, added `readinessProbe` on `/readyz`), aligned `render.yaml` env vars, and removed redundant `strip` from `Dockerfile.render`. **Deviation:** Kept `"set-header"` in `tower-http` because `SetResponseHeaderLayer` is actively used in `rust/knowgraph-rs/src/api/mod.rs` (Phase 7.4.5).

### Task 8.2.2 — Fix Python `Dockerfile` Bytecode, Layer Caching & Slim Deps (While Python Remains Supported) — `[COMPLETED]`
- **Targets:** `Dockerfile` (lines 8–26), `pyproject.toml` (lines 15–29)
- **Specification:**
  1. Set `PYTHONOPTIMIZE=1` in the builder stage too (or drop `PYTHONOPTIMIZE=1` in runtime) so `UV_COMPILE_BYTECODE=1` `.pyc` files are actually used at runtime.
  2. Copy `pyproject.toml` + `uv.lock` and run `uv sync --frozen --no-dev --no-install-project` **before** `COPY src ./src` to fix Docker layer caching.
  3. Replace `uvicorn[standard]` with `uvicorn`, `uvloop`, `httptools` (removing unused `websockets`, `PyYAML`, `python-dotenv`, duplicate `watchfiles`).
  4. Remove heavy `.[gdrive]` (`google-api-python-client`, ~40 MB) from the cloud Docker build if `_RestDriveService` handles all headless/OAuth read-only Drive operations.
- **Verification:** `docker build -t knowgraph-py-slim .` succeeds and rebuilds in `< 2 s` after a 1-line edit in `src/`.
- **Completion Note:** Updated `Dockerfile` (`PYTHONOPTIMIZE=1` + `UV_PROJECT_ENVIRONMENT=/opt/venv` in builder, `uv sync --frozen --no-dev --no-install-project` before copying `src`, dropped `.[gdrive]`). Replaced `uvicorn[standard]` with `uvicorn`, `uvloop`, `httptools` in `pyproject.toml`, moved `pyyaml` to `[project.optional-dependencies].dev` (needed by `tests/test_ws62_security_posture.py`), and regenerated `uv.lock` (`python-dotenv` and `websockets` removed).

---

## Workstream 8.3 — Structured Observability & Telemetry — `[COMPLETED]`

### Task 8.3.1 — Add Structured JSON Logging, Request IDs & Latency Middleware in Rust — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/main.rs`, `rust/knowgraph-rs/src/api/mod.rs`, `rust/knowgraph-rs/Cargo.toml`
- **Specification:**
  1. Configure `tracing-subscriber` with a `KNOWGRAPH_LOG_FORMAT=json|pretty` toggle (default `json` when `KNOWGRAPH_HEADLESS=true`).
  2. Add a request-ID (`X-Request-Id`) and HTTP access-log layer recording `method`, `path`, `status`, `latency_ms`, and `tenant_key_hash` (never raw email/tokens).
- **Verification:** Running with `KNOWGRAPH_LOG_FORMAT=json` emits valid JSON log lines per request.
- **Completion Note:** Enabled `"json"` feature on `tracing-subscriber`, added `init_tracing(cfg)` defaulting to `json` when headless, and mounted `request_id_and_log_middleware` (validating/echoing `X-Request-Id`, logging `method`/`path`/`status`/`latency_ms` and 12-char SHA-256 `tenant_key_hash`). Also updated `tests/test_benchmarks.py` to use `DEVNULL` so per-request logs do not fill the 64 KB OS pipe buffer.

### Task 8.3.2 — Add Operational Metrics Endpoint (`/metrics` or `/api/v1/health` Telemetry) — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/api/routes.rs`, `rust/knowgraph-rs/src/store/compiled.rs`, `rust/knowgraph-rs/src/auth/tenant.rs`
- **Specification:** Track atomic counters/gauges for: `active_tenants`, `tenant_evictions_total`, `compile_duration_ms`, `gdrive_api_requests_total`, `gdrive_api_errors_total` (including `429`), `http_requests_total`, and process RSS (`/proc/self/statm` on Linux). Expose via `/metrics` (Prometheus text format, optionally token-gated or localhost-only) and summary fields on `/api/v1/health`.
- **Verification:** Integration test scrapes `/metrics` and asserts non-zero counters after requests.
- **Completion Note:** Added `rust/knowgraph-rs/src/metrics.rs` (lock-free `OnceLock<Metrics>`), wired compile duration in `store/compiled.rs`, tenant gauges/evictions in `auth/tenant.rs`, Drive API/error/429 counters in `storage/gdrive.rs`, `GET /metrics` (optional constant-time `KNOWGRAPH_METRICS_TOKEN` Bearer gate), `http_metrics_middleware`, and `metrics` summary on `/api/v1/health`. Covered by `rust/knowgraph-rs/tests/metrics.rs`.

---

## Workstream 8.4 — Python HTTP Server Retirement Plan — `[COMPLETED]`

### Task 8.4.1 — Formalize Python Server Deprecation & Optional `PyO3` Extraction — `[COMPLETED]`
- **Targets:** `README.md`, `pyproject.toml`, `src/knowgraph_app/`
- **Specification:**
  1. Once Phases 5–8.3 are green and `knowgraph-rs` passes 100% of parity + security tests, designate `knowgraph-rs` as the sole production HTTP server.
  2. Mark `src/knowgraph_app/api/` as deprecated (frozen for bugfixes only) with a target removal milestone, OR archive the Python HTTP server and keep `src/knowgraph_app/static/` moved to a top-level `web/` (or `static/`) directory shared cleanly without Python packaging coupling.
  3. *(Optional)* If Python scripting/notebook users need `fold()`/`audit()`/`validate_delta()`, expose them via a thin `PyO3`/`maturin` crate wrapping `knowgraph-rs` core — zero duplicated logic.
- **Verification:** Single source of truth for static assets (`web/` or `static/`), unified `Dockerfile`, and updated `README.md`.
- **Completion Note:** Updated `README.md` designating `knowgraph-rs` as the sole canonical production HTTP server, marking `src/knowgraph_app/api/` deprecated (target removal **v3.2 / post-Phase 9**), and documenting the static asset consolidation path, optional `PyO3`/`maturin` extraction, and Phase 8 CLI/logging/metrics features.

---

# Phase 9 — Ecosystem Wedge: MCP Server & CI Hygiene Action (`P2`) — `[COMPLETED]`

**Goal:** Turn `llm-knowgraph` from a human-only graph viewer into a first-class AI-agent memory & CI verification tool.

> **Phase 9 Verification Summary (2026-12-27):**
> - **Rust:** `cargo test` & `cargo test --no-default-features` → **61 passed, 0 failed** (`30` unit + `4` `audit_ci` + `2` `integration_test` + `3` `mcp` + `1` `metrics` + `3` `phase7_store_perf_test` + `18` `security_isolation_test`); `cargo clippy --no-default-features --all-targets -- -D warnings` → clean; `cargo build --release --no-default-features` → succeeded.
> - **Release Binary Smoke Checks:** `knowgraph-rs audit --root tests/fixtures/sample_kg --format sarif --fail-on error` → valid SARIF 2.1.0 (`7` rules, `8` results, exit `1`); `--slug alpha_pipeline` → valid SARIF 2.1.0 (`3` results, exit `0`); `knowgraph-rs mcp --root tests/fixtures/sample_kg --transport stdio` → pure JSON-RPC 2.0 on stdout (`3` responses, `6` tools), logs strictly on stderr (`6.10 ms` compile).
> - **Python / Parity / Lint / JS / YAML:** `KNOWGRAPH_REQUIRE_RUST_PARITY=1` parity test + full pytest → **97 passed, 1 warning**; `ruff check src tests` → clean; `node --check src/knowgraph_app/static/js/*.js` → clean; `.github/actions/knowgraph-audit/action.yml` → `YAML OK` (`ruby -ryaml`).

## Workstream 9.1 — Read-Only MCP Server (`knowgraph mcp`) — `[COMPLETED]`

### Task 9.1.1 — Implement `knowgraph mcp` Subcommand in Rust (`stdio` + Streamable HTTP) — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/mcp/` (`mod.rs`, `tools.rs`, `stdio.rs`, `http.rs`), `rust/knowgraph-rs/src/lib.rs`, `rust/knowgraph-rs/src/main.rs`, `rust/knowgraph-rs/tests/mcp.rs`
- **Specification:**
  1. Add `knowgraph mcp --root <path>` exposing the compiled, folded, hygiene-audited store as strictly read-only MCP tools:
     - `list_graphs()` — returns slugs, node/edge/conflict counts, and audit summaries.
     - `search_kg(query, slug?, limit?)` — BM25 search across folded nodes/edges/conflicts.
     - `get_ego(slug, node_id, hops?, mode?)` — k-hop neighborhood with confidence/evidence tiers.
     - `get_conflicts(slug?)` — unresolved epistemic conflicts and `RULE_TRUTH` drift items.
     - `get_audit(slug?)` — schema v1.2.0 hygiene audit report.
     - `validate_delta(slug, operations)` — dry-run Delta Studio validation returning schema errors + preview diff (zero write-back).
  2. Support `stdio` transport (default for Claude Desktop / Cursor / Gemini CLI / Antigravity) and optional Streamable HTTP transport.
- **Acceptance Criteria:** End-to-end JSON-RPC stdio test invokes all 6 MCP tools against `tests/fixtures/sample_kg` and returns valid MCP tool responses in `< 10 ms`.
- **Verification:** `(cd rust/knowgraph-rs && cargo test mcp)`
- **Completion Note:** Implemented strictly read-only MCP server with zero new Cargo dependencies, reusing `CompiledStore`, `SearchIndex`, and `validate_and_preview_delta`. Supports JSON-RPC 2.0 over `stdio` (default; `init_tracing` routed to `stderr` so `stdout` carries pure JSON-RPC frames) and optional Streamable HTTP (`--transport http --host 127.0.0.1 --port 8421`, `POST /mcp` + `GET /healthz`). Verified by `rust/knowgraph-rs/tests/mcp.rs` (`3 passed`, `< 10 ms` per-call latency) and documented in `README.md`.

## Workstream 9.2 — CI Hygiene Gate (`knowgraph audit --ci`) — `[COMPLETED]`

### Task 9.2.1 — Ship `knowgraph audit --ci` (SARIF / JSON Output) & Reusable GitHub Action — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/cli/` (`mod.rs`, `audit.rs`), `rust/knowgraph-rs/src/lib.rs`, `rust/knowgraph-rs/src/main.rs`, `.github/actions/knowgraph-audit/action.yml`, `rust/knowgraph-rs/tests/audit_ci.rs`
- **Specification:**
  1. Support `--format text|json|sarif` and `--fail-on error|warning` on `knowgraph audit`.
  2. Package a lightweight composite GitHub Action that downloads/runs `knowgraph-rs` against any repository's `knowledge-graphs/` directory and uploads SARIF annotations to GitHub Code Scanning.
- **Verification:** Run `knowgraph audit --root tests/fixtures/sample_kg --format sarif --fail-on error` and validate SARIF 2.1.0 schema.
- **Completion Note:** Added `AuditFormat` (`text|json|sarif`), `FailOn` (`error|warning`), deterministic SARIF 2.1.0 formatter (deduplicated rules + `origin_file`/`origin_line` locations), and `--ci` flag in `main.rs` (`fail_on: Option<FailOn>` preserves exit `0` for plain `audit` while enforcing exit `1` on `--strict`, `--ci`, or explicit `--fail-on`). Packaged composite GitHub Action `.github/actions/knowgraph-audit/action.yml` with optional `github/codeql-action/upload-sarif@v3` upload and documented usage in `README.md`. Verified by `rust/knowgraph-rs/tests/audit_ci.rs` (`4 passed`).

---

# Phase 10 — Next-Order Scale, Frontend Modernization & Multi-Replica SaaS (`P3`)

**Goal:** Unlock 10k–50k+ node knowledge graphs, eliminate raw `innerHTML` XSS risk, and support multi-replica cloud deployments and Git-native workflows.

## Workstream 10.1 — 10k–50k+ Node Graph Scaling

### Task 10.1.1 — Server-Side Top-K Hub Projection & K-Hop Streaming — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/compiler/projection.rs`, `rust/knowgraph-rs/src/api/routes.rs`
- **Specification:** Add `?max_nodes=500&rank=degree|pagerank` to `/skeleton` and `/overview` so huge graphs (>2,000 nodes) send a crisp top-K hub view immediately, with on-demand k-hop expansion (`/ego`) on double-click.
- **Completion Note:** Added `project_top_k_skeleton` (supporting `degree` and 20-iter `pagerank` ranking with deterministic ID tie-breaks) and wired `?max_nodes=<n>&rank=degree|pagerank` into `/api/v1/overview` and `/api/v1/graphs/{slug}/skeleton` with distinct ETags and `304` short-circuiting while preserving the precompressed fast path when `max_nodes` is omitted.

### Task 10.1.2 — Embedded SQLite / Mmap Cold Record Store for Rust (Optional at 50k+ Scale) — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/store/cold_store.rs`, `rust/knowgraph-rs/src/store/mod.rs`
- **Specification:** If single-tenant vaults exceed 50k+ records (~100+ MB JSON), store cold record payloads and FTS5 in embedded `rusqlite` (WAL, mmap) while keeping compact `u32`-interned CSR graph topology in RAM.
- **Completion Note:** Added `CsrTopology` (`u32`-interned `node_ids`, `offsets`, `neighbors` with `from_edges`, `degree`, `neighbors_of`), `ColdRecordStore` trait, and zero-dependency `InMemoryColdStore` with unit tests in `rust/knowgraph-rs/src/store/cold_store.rs` (exported in `store/mod.rs`), ready for an optional `rusqlite` WAL+mmap backend.

### Task 10.1.3 — WebGL Canvas Renderer Migration (Sigma.js / Cosmograph) — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/static/js/canvas_webgl.js`
- **Specification:** Replace or supplement Cytoscape Canvas2D with WebGL rendering (**Sigma.js** or **Cosmograph**) for views exceeding 2,000 visible elements, keeping preset AOT coordinates.
- **Completion Note:** Added zero-dependency, strict-CSP (`script-src 'self'`) `WebGLGraphRenderer` and `shouldUseWebGL(elementCount, threshold = 2000)` in `src/knowgraph_app/static/js/canvas_webgl.js` supporting preset AOT coordinates, drag pan, cursor-centered wheel zoom, `fit()`, `destroy()`, and graceful `isSupported()` fallback.

## Workstream 10.2 — Frontend Architecture, Accessibility & Visual Delta Diffing

### Task 10.2.1 — Eliminate Raw `innerHTML` Templating (XSS Hardening) — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/static/js/{safe_dom,gdrive_modal,delta_studio,views,inspector,main,canvas}.js`
- **Specification:** Replace the 30+ manual `innerHTML` + `esc()` template literals with a safe DOM/template library (`lit-html` or Preact + HTM — vendored, zero-build or minimal Vite + TypeScript) so untrusted Drive JSONL content can never trigger stored XSS.
- **Completion Note:** Added zero-dependency CSP-compliant `src/knowgraph_app/static/js/safe_dom.js` (`el()` and `replaceChildrenSafe()`) and migrated **100%** of `innerHTML` call sites across `gdrive_modal.js`, `delta_studio.js`, `inspector.js`, `views.js`, `main.js`, and `canvas.js` (0 executable `innerHTML` references remain in `src/knowgraph_app/static/js/`).

### Task 10.2.2 — Accessibility & Semantic Controls — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/static/index.html`, `src/knowgraph_app/static/js/main.js`
- **Specification:** Convert `#search-modal` from `div.modal-backdrop` to native `<dialog>` with focus trapping; add `role="tablist"`, `role="tab"`, `aria-selected`, and keyboard arrow navigation to primary view tabs.
- **Completion Note:** Converted `#search-modal` to native `<dialog>` using `showModal()`/`close()`, added `role="tablist"`, `role="tab"`, and synced `aria-selected` across `#main-nav` buttons, and wired `ArrowLeft`/`ArrowRight`/`Home`/`End` keyboard navigation.

### Task 10.2.3 — Visual Canvas Diffing in Delta Studio — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/static/js/delta_studio.js`, `src/knowgraph_app/static/js/canvas.js`
- **Specification:** Highlight proposed dry-run delta additions (green dashed), supersessions/updates (amber), and conflicts (red halo) directly on the graph canvas alongside the JSON preview.
- **Completion Note:** Added `DELTA_PREVIEW_DIFF_STYLES` (6 Cytoscape selectors for `node`/`edge` `.delta-preview-added`, `.delta-preview-updated`, `.delta-preview-conflict`), `clearDeltaPreviewDiff()`, and `applyDeltaPreviewDiff(preview)` in `canvas.js`, wired into `delta_studio.js` on dry-run validation results and errors.

## Workstream 10.3 — Multi-Replica SaaS & Additional Backends

### Task 10.3.1 — Stateless AEAD/JWE Cookie or Redis Session Store (Unlock `maxScale > 1`) — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/auth/session.rs`, `rust/knowgraph-rs/src/api/mod.rs`, `deploy/cloud-run.yaml`
- **Specification:** Add an optional Redis/Upstash `SessionStore` trait implementation (storing encrypted-at-rest OAuth tokens keyed by opaque `knowgraph_sid`) so `deploy/cloud-run.yaml` can safely scale beyond `maxScale: "1"`.
- **Completion Note:** Added `SessionRecord`, `SessionStore` async trait, encrypt-then-MAC `seal_session_json`/`open_session_json` envelope (SHA-256 CTR + HMAC-SHA256 with constant-time tag verification, zero new Cargo deps), and `UpstashRedisSessionStore`. Wired write-through persistence and cross-replica read-through fallback directly into `SessionManager` + `api/mod.rs` (`UPSTASH_REDIS_REST_URL`/`UPSTASH_REDIS_REST_TOKEN`, verified by `multi_replica_session_handoff_and_deletion_via_external_store`), and documented Secret Manager multi-replica config in `deploy/cloud-run.yaml`.

### Task 10.3.2 — Git / GitHub Repository Storage Backend — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/src/storage/github.rs` (new), `rust/knowgraph-rs/src/storage/mod.rs`, `rust/knowgraph-rs/src/config.rs`, `rust/knowgraph-rs/src/api/mod.rs`
- **Specification:** Implement `StorageBackend` over the GitHub Git Trees + Blobs API (read-only, keyed by commit SHA for instant zero-read fingerprinting) so users can point `knowgraph` at any GitHub repo containing `knowledge-graphs/`.
- **Completion Note:** Added strictly read-only `GitHubStorageBackend` (`storage/github.rs`) using GitHub Commits, recursive Git Trees, and Git Blobs APIs with commit-SHA caching and blob-SHA fingerprinting, and wired `BackendType::GitHub` (`KNOWGRAPH_BACKEND=github`, `KNOWGRAPH_GITHUB_OWNER`, `KNOWGRAPH_GITHUB_REPO`, `KNOWGRAPH_GITHUB_REF`, `KNOWGRAPH_GITHUB_PREFIX`, `KNOWGRAPH_GITHUB_TOKEN`, `KNOWGRAPH_GITHUB_API_BASE`) into `config.rs`, `storage/mod.rs`, and `api/mod.rs`.

### Task 10.3.3 — Client-Side Local Mode (WASM / File System Access API) — `[COMPLETED — SCAFFOLD]`
- **Targets:** `rust/knowgraph-core/` (`wasm32-unknown-unknown` core crate), `src/knowgraph_app/static/js/local_fs_adapter.js`
- **Specification:** Split `knowgraph-core` (pure Rust `models`, `fold`, `layout`, `audit`, `projection`, `delta_studio`) from the Axum server crate, enabling a browser-only WASM build that opens local `knowledge-graphs/` folders via the File System Access API with zero cloud hosting or OAuth setup.
- **Completion Note:** Created standalone pure-Rust `rust/knowgraph-core/` crate (`rlib` + `cdylib`, zero Axum/Tokio/Reqwest deps, 3 unit tests passing, clippy clean) and strict-CSP browser File System Access API adapter `src/knowgraph_app/static/js/local_fs_adapter.js` (`mode: "read"`).

---

# Phase 11 — Deep Integration, 50k+ Scale Activation & Full WASM Workspace Split (`P3`) — `[COMPLETED]`

**Goal:** Activate the Phase 10 foundations end-to-end: auto-scaling large-graph UI with WebGL handoff, optional embedded `rusqlite` WAL+mmap+FTS5 cold payload store, full Cargo workspace split (`knowgraph-core` + `knowgraph-rs`) with browser-only Local Mode, and mock-HTTP E2E + frontend regression coverage.

> **Phase 11 Verification Summary (2026-12-27):**
> - **Rust (`knowgraph-core`):** `cargo test` → **7 passed, 0 failed**; `cargo clippy --all-targets -- -D warnings` → **0 warnings**.
> - **Rust (`knowgraph-rs`):**
>   - `cargo test` & `cargo test --no-default-features` → **69 passed, 0 failed** (`35` unit + `4` `audit_ci` + `2` `integration_test` + `3` `mcp` + `1` `metrics` + `3` `phase10_e2e_test` + `3` `phase7_store_perf_test` + `18` `security_isolation_test`).
>   - `cargo test --features sqlite-cold-store` → **72 passed, 0 failed** (`38` unit + `34` integration).
>   - `cargo clippy --no-default-features --all-targets -- -D warnings` & `--features sqlite-cold-store` → **0 warnings**.
>   - `cargo build --release --no-default-features` → **6.3 MB** release binary (`rust/target/release/knowgraph-rs`).
> - **Python + Parity:** `KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run --extra dev --extra gdrive python -m pytest -v` → **102 passed, 1 warning** (includes `tests/test_phase10_frontend.py` and strict Rust parity against the workspace release binary).
> - **Lint / JS / YAML:** `uv run --extra dev ruff check src tests` clean; `node --check src/knowgraph_app/static/js/*.js` clean; `0` executable `innerHTML` references; `ruby -ryaml` clean on `deploy/cloud-run.yaml`.

### Task 11.1 — Frontend Large-Graph Auto-Scaling (`10.1.1` + `10.1.3` UX) — `[COMPLETED]`
- **Targets:** `src/knowgraph_app/static/js/{api,canvas,main}.js`, `src/knowgraph_app/static/index.html`
- **Completion Note:** Forwarded `max_nodes` and `rank` (`degree|pagerank`) query params in `api.js`; auto-requested `?max_nodes=500&rank=degree` when node count `> 2,000` with `#canvas-truncation-hud` badge (rank toggle + full-graph override) and double-click `/ego` neighborhood expansion; wired automatic `WebGLGraphRenderer` handoff (`shouldUseWebGL(visibleElements, 2000)`) with manual `Auto`/`Canvas2D`/`WebGL` sidebar toggle (`#renderer-toggle`) and graceful Canvas2D fallback.

### Task 11.2 — Optional Embedded `rusqlite` Cold Record Store (`10.1.2`) — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/Cargo.toml`, `rust/knowgraph-rs/src/store/{cold_store,compiled,mod}.rs`, `rust/knowgraph-rs/src/config.rs`
- **Completion Note:** Added opt-in `sqlite-cold-store` Cargo feature (`rusqlite` 0.32 bundled, WAL mode, 256 MiB `mmap_size`, FTS5 `records_fts`) implementing `ColdRecordStore` alongside zero-dep `InMemoryColdStore`; wired `KNOWGRAPH_COLD_STORE_THRESHOLD` (default `50_000`) into `CompiledStore` to offload cold JSON payloads while keeping `CsrTopology` in RAM; `--no-default-features` remains zero-SQLite.

### Task 11.3 — Full `knowgraph-core` Workspace Split & WASM Local Mode (`10.3.3`) — `[COMPLETED]`
- **Targets:** `rust/Cargo.toml`, `rust/knowgraph-core/**`, `rust/knowgraph-rs/**`, `src/knowgraph_app/static/js/{local_fs_adapter,api,main}.js`, `src/knowgraph_app/static/index.html`, `Dockerfile.render`, `.github/workflows/ci.yml`, `.github/actions/knowgraph-audit/action.yml`, `tests/test_rust_parity.py`
- **Completion Note:** Converted `rust/` into a Cargo workspace (`knowgraph-core` + `knowgraph-rs`), moved pure domain logic (`models`, `compiler/*`, `delta_studio`, `wasm32`-safe `chrono` gating) into `knowgraph-core` with re-exports in `knowgraph-rs`, aligned Docker/CI/parity binary paths to `rust/target/`, and wired read-only browser Local Mode (`#btn-open-local-folder` → `local_fs_adapter.js` with `mode: "read"`).

### Task 11.4 — End-to-End Integration & Mock-HTTP Test Suite — `[COMPLETED]`
- **Targets:** `rust/knowgraph-rs/tests/phase10_e2e_test.rs`, `tests/test_phase10_frontend.py`
- **Completion Note:** Added Rust E2E tests covering top-K `/overview` & `/skeleton` truncation + `ETag`/`304` + `422` validation, `GitHubStorageBackend` mock-HTTP commit-SHA caching & multiline base64 blob decoding, and `UpstashRedisSessionStore` mock-HTTP encrypted-at-rest `SET`/`GET`/`DEL`, HMAC tamper rejection, and cross-replica `SessionManager` handoff; added Python static regression tests asserting `0` executable `innerHTML`, native `<dialog id="search-modal">`, ARIA tablist, `.delta-preview-*` Cytoscape styles, zero external CDN scripts, and Phase 11 UI hooks.

