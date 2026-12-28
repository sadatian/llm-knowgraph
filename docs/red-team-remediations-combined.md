# `llm-knowgraph` — Combined & Deduplicated Red Team Remediations Ledger

- **Compiled Date:** 2026-12-28
- **Repository:** `/home/antigravity/sadatian/llm-knowgraph`
- **Source Audit Reports:**
  1. [`docs/red-team-quality-report.md`](./red-team-quality-report.md) — **24 findings** (`CRIT-01`–`CRIT-03`, `HIGH-01`–`HIGH-08`, `MED-01`–`MED-09`, `LOW-01`–`LOW-04`)
  2. [`docs/red-team-completeness-report.md`](./red-team-completeness-report.md) — **7 deep-dive findings** (`Comp-F1`–`Comp-F7`) + traceability matrix deltas (`Comp-6.4.3`, `Comp-8.1.2`, `Comp-8.4.1`)
  3. [`docs/red-team-alignment-report.md`](./red-team-alignment-report.md) — **26 findings** (`ALN-C1`–`ALN-C4`, `ALN-H1`–`ALN-H9`, `ALN-H9-REG`, `ALN-M1`–`ALN-M8`, `ALN-L1`–`ALN-L5`)
- **Derived Execution Plans:**
  - **v3.0.0 Pre-Release Plan:** [`docs/implementation-plan-v3-prerelease.md`](./implementation-plan-v3-prerelease.md) — Critical, High, and Medium release-gate items + project-wide `3.0.0` versioning alignment + post-`3.0.0` SemVer / Conventional Commits policy (**[COMPLETED]**)
  - **v4.0.0 Roadmap Plan:** [`docs/implementation-plan-v4.md`](./implementation-plan-v4.md) — All Low-priority items + deferred non-critical heavy lifts + automated release pipeline (**[COMPLETED — `WS-4.1`–`WS-4.5`]**)
- **Ledger Status:** **37 / 37 canonical remediations (`REM-001`–`REM-037`) resolved** across `v3.0.0` GA and `v4.0.0` (`WS-4.1`–`WS-4.5`).

---

## 1. Executive Deduplication Summary

Across the three independent red team audits, **57** discrete findings were raised (**24** Quality + **7** Completeness + **26** Alignment). Cross-referencing root causes, file locations, and remediation steps consolidates those 57 findings into **37 canonical remediation entries (`REM-001` – `REM-037`)**, eliminating **20 duplicate / overlapping entries** while preserving 100% of evidence and traceability.

### Consolidation & Triage Breakdown

| Canonical Severity | Total Canonical IDs | Targeted to `v3.0.0 Pre-Release` | Split (`v3` Safety + `v4` Heavy Lift) | Targeted / Deferred to `v4.0.0` |
| :--- | :---: | :---: | :---: | :---: |
| **Critical** | **5** | 5 (`REM-001`–`REM-005`) | 0 | 0 |
| **High** | **13** | 9 (`REM-006`–`REM-011`, `REM-013`, `REM-015`, `REM-017`) | 2 (`REM-012`, `REM-014`) | 2 (`REM-016`, `REM-018`) |
| **Medium** | **11** | 9 (`REM-019`–`REM-027`) | 0 | 2 (`REM-028`, `REM-029`) |
| **Low / Future** | **8** | 0 | 0 | 8 (`REM-030`–`REM-037`) |
| **Total** | **37** | **23** | **2** *(25 total active in v3)* | **12** *(14 total active in v4)* |

### Locked-In Release Triage Policy (v3 Beta → v3.0.0 Release)
1. **Cloud Blueprints (`REM-003`):** Multi-tenant OAuth is the out-of-the-box default (`KNOWGRAPH_REQUIRE_AUTH=true` + declared `KNOWGRAPH_GDRIVE_CLIENT_ID`, `_SECRET`, `_REDIRECT_URI`, and `KNOWGRAPH_METRICS_TOKEN`, with fail-closed `/metrics`).
2. **Python `Dockerfile` (`REM-004`):** Restore `--extra gdrive` in `Dockerfile` for `v3.0.0`; retire the Python HTTP server and Python `Dockerfile` cleanly in `v4.0.0` (`REM-035`).
3. **Non-Critical Heavy Lifts Deferred to `v4.0.0`:** Full `wasm-bindgen` browser mode (`REM-014b` / `REM-037`), full WebGL shader/label parity (`REM-029`), incremental per-slug `SearchIndex` partitioning (`REM-016`), deep `CsrTopology` / `canonical_state` / `search_cold_store()` rewiring (`REM-012b`), and Python-only parity for `?max_nodes`/`?rank` (`REM-018`) and `global_hash` (`REM-028`).
4. **Versioning Strategy (`REM-027`):** Unify the entire repository to `3.0.0` for release, adopt **SemVer 2.0.0 + Conventional Commits 1.0.0** immediately after `3.0.0` ships, and automate releases/changelogs (`release-please`) in `v4.0.0` (`REM-037`).

---

## 2. Master Remediation Index

| Canonical ID | Severity | Priority | Merged Source IDs | Primary Subsystem | Target Plan |
| :--- | :---: | :---: | :--- | :--- | :--- |
| **`REM-001`** | Critical | `P0` | `CRIT-01` | GitHub Action (`.github/actions/`) | `v3-prerelease` (`RC-1.1`) |
| **`REM-002`** | Critical | `P0` | `CRIT-02`, `ALN-C1` | Rust Auth & Multi-Replica Redis | `v3-prerelease` (`RC-1.2`) |
| **`REM-003`** | Critical | `P0` | `CRIT-03`, `ALN-C2` | Cloud Manifests & `/metrics` Auth | `v3-prerelease` (`RC-1.3`) |
| **`REM-004`** | Critical | `P0` | `ALN-C3` | Python Docker Packaging | `v3-prerelease` (`RC-2.1`) |
| **`REM-005`** | Critical | `P0` | `ALN-C4` | Python Packaging (Windows) | `v3-prerelease` (`RC-2.2`) |
| **`REM-006`** | High | `P0` | `HIGH-02` | Rust Core (`fold.rs`) | `v3-prerelease` (`RC-1.4`) |
| **`REM-007`** | High | `P0` | `HIGH-01`, `ALN-H3` | Rust & Python Rate Limiter | `v3-prerelease` (`RC-1.5`) |
| **`REM-008`** | High | `P1` | `HIGH-03`, `ALN-M6` | Rust Session Envelope Crypto | `v3-prerelease` (`RC-1.6`) |
| **`REM-009`** | High | `P1` | `HIGH-04` | Rust GitHub Storage Backend | `v3-prerelease` (`RC-2.3`) |
| **`REM-010`** | High | `P1` | `HIGH-05`, `ALN-M5` | Rust MCP Streamable HTTP | `v3-prerelease` (`RC-1.7`) |
| **`REM-011`** | High | `P1` | `HIGH-08`, `ALN-H6` | Rust Async Runtime & LocalFS | `v3-prerelease` (`RC-3.1`) |
| **`REM-012`** | High | `P1` | `HIGH-07`, `Comp-F2`, `ALN-H9`, `ALN-H9-REG` | Cold Store (`sqlite-cold-store`) & `CsrTopology` | **`v3-prerelease` (`RC-3.2` safety)** + **`v4` (`WS-4.3` rewiring)** |
| **`REM-013`** | High | `P1` | `ALN-H1` | Delta Studio Visual Diff Contract | `v3-prerelease` (`RC-4.1`) |
| **`REM-014`** | High | `P1` | `HIGH-06`, `Comp-F1`, `ALN-H2` | Browser Local Mode (`api.js` / `local_fs_adapter.js`) | **`v3-prerelease` (`RC-4.2` HTTP leak guard)** + **`v4` (`WS-4.4` WASM)** |
| **`REM-015`** | High | `P1` | `ALN-H4` | Rust Lazy Build + Cloud ADC Fallback | `v3-prerelease` (`RC-2.4`) |
| **`REM-016`** | High *(Heavy)* | `P2` | `Comp-F3` | Rust `SearchIndex` Incremental Updates | `v4` (`WS-4.3` — deferred heavy lift) |
| **`REM-017`** | High | `P1` | `ALN-H7`, `ALN-H8` | CLI `validate-delta` & MCP Docs Contract | `v3-prerelease` (`RC-4.3`) |
| **`REM-018`** | High *(Heavy)* | `P2` | `MED-02`, `ALN-H5` | Python `?max_nodes`/`?rank` Parity | `v4` (`WS-4.2` — retired w/ Python server) |
| **`REM-019`** | Medium | `P1` | `MED-01` | Rust & Python Background Idle Reaper | `v3-prerelease` (`RC-2.5`) |
| **`REM-020`** | Medium | `P1` | `MED-06`, `Comp-F4` | Parity & Security Test Suite Rigor | `v3-prerelease` (`RC-5.3`) |
| **`REM-021`** | Medium | `P1` | `MED-05`, `Comp-6.4.3`, `ALN-M4` | GitHub Actions CI Coverage & Hardening | `v3-prerelease` (`RC-5.4`) |
| **`REM-022`** | Medium | `P1` | `MED-09` | Frontend `safe_dom.js` XSS Guard | `v3-prerelease` (`RC-1.8`) |
| **`REM-023`** | Medium | `P1` | `MED-08` | Rust `delete_cookie_header` `Secure` Flag | `v3-prerelease` (`RC-1.9`) |
| **`REM-024`** | Medium | `P2` | `MED-04` | Rust Linux RSS Metric (`VmRSS:`) | `v3-prerelease` (`RC-3.3`) |
| **`REM-025`** | Medium | `P2` | `MED-07`, `Comp-F5`, `ALN-M1` | `.env.example` & `README.md` Env Sync | `v3-prerelease` (`RC-5.2`) |
| **`REM-026`** | Medium | `P2` | `ALN-M2`, `ALN-M3`, `ALN-M8` | Minor Python/Rust Validation, `Vary` & Precompression Parity | `v3-prerelease` (`RC-4.4`) |
| **`REM-027`** | Medium | `P1` | `Comp-8.1.2`, `ALN-L2`, `ALN-L4`, `MED-02` | Project-Wide `3.0.0` Versioning Alignment & SemVer Policy | `v3-prerelease` (`RC-5.1`) |
| **`REM-028`** | Medium *(Heavy)* | `P2` | `ALN-M7` | Python vs. Rust `global_hash` / `ETag` Format | `v4` (`WS-4.2` — retired w/ Python server) |
| **`REM-029`** | Medium *(Heavy)* | `P2` | `MED-03`, `Comp-F6` | WebGL Renderer Feature Parity | `v4` (`WS-4.5` — deferred heavy lift) |
| **`REM-030`** | Low | `P3` | `LOW-01` | Pin Docker Base Digests & `uv` Version | `v4` (`WS-4.1`) |
| **`REM-031`** | Low | `P3` | `LOW-02`, `ALN-M1` | Move `KNOWGRAPH_METRICS_TOKEN` to `AppConfig` | `v4` (`WS-4.1`) |
| **`REM-032`** | Low | `P3` | `LOW-03` | Sync `state.build_error` in `post_reload` | `v4` (`WS-4.1`) |
| **`REM-033`** | Low | `P3` | `LOW-04` | Headless Playwright / Node DOM Frontend Tests | `v4` (`WS-4.5`) |
| **`REM-034`** | Low | `P3` | `ALN-L1` | Clean Up Remaining Stale `README.md` Claims | `v4` (`WS-4.2`) |
| **`REM-035`** | Low | `P3` | `Comp-F5`, `Comp-8.4.1`, `ALN-L3` | Consolidate Static Assets & Retire Python HTTP Server | `v4` (`WS-4.2`) |
| **`REM-036`** | Low | `P3` | `Comp-F7`, `ALN-L5` | Search Placeholder Copy & v2 Archive Wording/Badges | `v4` (`WS-4.2`) |
| **`REM-037`** | Low / Future | `P3` | `Comp-F1`, `Comp-F6`, `Comp-F7` | Full `wasm-bindgen` WASM Mode, Virtualized Table & `release-please` CI | `v4` (`WS-4.1`, `WS-4.4`, `WS-4.5`) |

---

## 3. Canonical Remediation Specifications (`REM-001` – `REM-037`)

### Critical Findings (`REM-001` – `REM-005`)

#### `REM-001` — GitHub Actions Expression / Shell Injection (`CWE-78`)
- **Sources:** Quality `CRIT-01`
- **Target Plan:** `v3-prerelease` (`RC-1.1`)
- **Affected Files:** `.github/actions/knowgraph-audit/action.yml:54-108`
- **Root Cause & Impact:** Composite action steps interpolate `${{ inputs.binary-path }}`, `${{ inputs.root }}`, `${{ inputs.mode }}`, `${{ inputs.format }}`, `${{ inputs.fail-on }}`, `${{ inputs.slug }}`, `${{ inputs.sarif-file }}`, and `${{ steps.build.outputs.bin }}` directly inside `bash` `run:` scripts. Any untrusted or specially crafted value containing `"` or `$(...)` achieves arbitrary shell execution on the runner with access to `GITHUB_TOKEN`.
- **Canonical Fix:** Bind all action inputs and step outputs in step `env:` maps (`INPUT_ROOT: ${{ inputs.root }}`, etc.) and reference them strictly as double-quoted shell variables (`"$INPUT_ROOT"`).

#### `REM-002` — Multi-Replica Redis Session Persistence Bypassed, Local-Only PKCE State & Revocation Gap
- **Sources:** Quality `CRIT-02`, Alignment `ALN-C1`
- **Target Plan:** `v3-prerelease` (`RC-1.2`)
- **Affected Files:** `rust/knowgraph-rs/src/api/auth_routes.rs:440-445,480-483`, `rust/knowgraph-rs/src/auth/session.rs:67,252-305,372-375,444-466,504-525`
- **Root Cause & Impact:**
  1. `post_gdrive_select_folder` and `post_gdrive_use_local` lock `sess.inner` directly and mutate `selected_folder_id`, `selected_folder_name`, and `active_mode` without invoking `SessionManager::set_selected_folder()` / `set_active_mode()` / `persist_session()`, leaving Redis stale on multi-replica deployments.
  2. `SessionManager::pending` stores OAuth PKCE state strictly in local RAM; `/login` on Replica A followed by `/callback` on Replica B fails with `"OAuth state expired or already used"`.
  3. `delete_session()` skips Google token revocation when a session is absent from Replica B's local RAM, while Replica A's `get_session()` continues trusting its stale local cache for up to 8 hours after logout.
- **Canonical Fix:** Route folder/mode mutations through `set_selected_folder` / `set_active_mode`; persist encrypted `PendingOAuthState` (600 s TTL) in `SessionStore`; when `external_store` is active, fetch before delete in `delete_session()` so revocation always executes and bound local cache revalidation TTL (e.g. 5–10 s or direct Redis read-through).

#### `REM-003` — Production Cloud Auth Deadlock & Unauthenticated `/metrics` Exposure
- **Sources:** Quality `CRIT-03`, Alignment `ALN-C2`
- **Target Plan:** `v3-prerelease` (`RC-1.3`)
- **Affected Files:** `render.yaml:29-42`, `deploy/cloud-run.yaml:47-69`, `deploy/cloudbuild.yaml:41-42`, `rust/knowgraph-rs/src/api/mod.rs:119-130`, `rust/knowgraph-rs/src/api/routes.rs:65-85`
- **Root Cause & Impact:**
  1. All three production manifests set `KNOWGRAPH_REQUIRE_AUTH=true` while declaring only server-wide `KNOWGRAPH_GDRIVE_TOKEN_JSON` and omitting `KNOWGRAPH_GDRIVE_CLIENT_ID`, `KNOWGRAPH_GDRIVE_CLIENT_SECRET`, and `KNOWGRAPH_GDRIVE_REDIRECT_URI` — booting into a 100% user lockout (`401` on data routes, `503` on login).
  2. `is_auth_exempt_path` exempts `GET /metrics`, and no manifest declares `KNOWGRAPH_METRICS_TOKEN`, exposing internal operational metrics publicly on internet-facing deployments.
- **Canonical Fix:** Adopt multi-tenant OAuth as the default cloud blueprint: declare `KNOWGRAPH_GDRIVE_CLIENT_ID`, `KNOWGRAPH_GDRIVE_CLIENT_SECRET`, `KNOWGRAPH_GDRIVE_REDIRECT_URI`, and `KNOWGRAPH_METRICS_TOKEN` in `render.yaml`, `deploy/cloud-run.yaml`, and `deploy/cloudbuild.yaml` (documenting single-tenant `TOKEN_JSON` + `REQUIRE_AUTH=false` as a commented alternative). Fail closed (`401`/`404`) on `GET /metrics` when `KNOWGRAPH_REQUIRE_AUTH=true` (or `KNOWGRAPH_HEADLESS=true`) and `KNOWGRAPH_METRICS_TOKEN` is unset.

#### `REM-004` — Python `Dockerfile` Dropped `--extra gdrive`, Breaking Headless Drive Auth
- **Sources:** Alignment `ALN-C3`
- **Target Plan:** `v3-prerelease` (`RC-2.1`)
- **Affected Files:** `Dockerfile:24-25`, `src/knowgraph_app/storage/gdrive.py:449-453,553,742`
- **Root Cause & Impact:** `Dockerfile` runs `uv sync --frozen --no-dev` assuming `_RestDriveService` covers Drive, but `gdrive.py` unconditionally imports `google.auth` and `googleapiclient` for `KNOWGRAPH_GDRIVE_TOKEN_JSON`, `KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT`, and Cloud ADC.
- **Canonical Fix:** Restore `RUN uv sync --frozen --no-dev --extra gdrive` in `Dockerfile` for `v3.0.0` (low-risk fix), with full Python `Dockerfile` retirement scheduled for `v4.0.0` (`REM-035`).

#### `REM-005` — Unconditional `uvloop>=0.21.0` Breaks Windows Installation
- **Sources:** Alignment `ALN-C4`
- **Target Plan:** `v3-prerelease` (`RC-2.2`)
- **Affected Files:** `pyproject.toml:16`, `uv.lock`
- **Root Cause & Impact:** Replacing `uvicorn[standard]` with unconditional `"uvloop>=0.21.0"` broke `uv sync` / `pip install` on Windows (`scripts/run-windows.ps1`, `scripts/run-windows.bat`) because `uvloop` has no Windows support.
- **Canonical Fix:** Change to `"uvloop>=0.21.0; sys_platform != 'win32'"` in `pyproject.toml` and regenerate `uv.lock`.

---

### High Findings (`REM-006` – `REM-018`)

#### `REM-006` — Remote-Triggerable Process Abort (`panic = "abort"`) via UTF-8 Byte Slicing in `fold.rs`
- **Sources:** Quality `HIGH-02`
- **Target Plan:** `v3-prerelease` (`RC-1.4`)
- **Affected Files:** `rust/knowgraph-core/src/compiler/fold.rs:167-173`
- **Root Cause & Impact:** `date_from_iso()` slices `ts[..10]` after checking only byte length and `'-'` at offsets 4 and 7. A multi-byte UTF-8 timestamp crossing byte 10 triggers a panic that immediately aborts the release binary (`panic = "abort"`), crashing the server for all tenants via a crafted Drive delta or `/delta-studio/validate` request.
- **Canonical Fix:** Require `ts.is_char_boundary(10)` (or `ts.as_bytes()[..10].is_ascii()`) before slicing, and add a regression unit test with multi-byte UTF-8 timestamps.

#### `REM-007` — Trivial Rate-Limit Bypass & Bucket-Exhaustion DoS in Rust and Python
- **Sources:** Quality `HIGH-01`, Alignment `ALN-H3`
- **Target Plan:** `v3-prerelease` (`RC-1.5`)
- **Affected Files:** `rust/knowgraph-rs/src/api/mod.rs:340-376`, `src/knowgraph_app/api/app.py:340-363`
- **Root Cause & Impact:** Both runtimes construct rate-limit keys from raw, unverified `knowgraph_sid` cookies and spoofable `X-Forwarded-For` headers, enabling unlimited bypasses and eviction of the 4,096-entry bucket map. Additionally, Rust collapses all non-proxied clients into a single `"ip:unknown"` bucket instead of reading peer socket IP (`ConnectInfo<SocketAddr>`).
- **Canonical Fix:** Only key on `sid:{sub}` after verifying the HMAC signature via `session_manager.unsign(...)`; otherwise key on peer `SocketAddr` (via `into_make_service_with_connect_info::<SocketAddr>()` in Rust / `scope["client"]` in Python), honoring `X-Forwarded-For` only when an explicit `KNOWGRAPH_TRUST_PROXY=true` config flag is enabled.

#### `REM-008` — Custom Session Stream Cipher Lacks Key Separation & AAD Binding
- **Sources:** Quality `HIGH-03`, Alignment `ALN-M6`
- **Target Plan:** `v3-prerelease` (`RC-1.6`)
- **Affected Files:** `rust/knowgraph-rs/src/auth/session.rs:230,770-826`
- **Root Cause & Impact:** `seal_session_json` reuses the exact same 32-byte `secret_bytes` for cookie HMAC signing, SHA-256-CTR keystream generation, and encrypt-then-MAC authentication, and omits `sid` as Associated Data (allowing blob swapping across Redis `kg:sid:*` keys).
- **Canonical Fix:** Derive three independent domain-separated 32-byte subkeys via `SHA-256(master || domain_label)` (`"knowgraph:cookie-mac:v1"`, `"knowgraph:session-enc:v1"`, `"knowgraph:session-mac:v1"`) and include `sid` (AAD) in the MAC input (versioned envelope prefix `v2:` with `v1:` decode fallback if desired, or clean `v2:` cutover before 3.0.0).

#### `REM-009` — GitHub Storage Backend API Rate-Limit Exhaustion & Silent Tree Truncation
- **Sources:** Quality `HIGH-04`
- **Target Plan:** `v3-prerelease` (`RC-2.3`)
- **Affected Files:** `rust/knowgraph-rs/src/storage/github.rs:149-271`
- **Root Cause & Impact:** `read_bytes()` calls `ensure_tree()` → `fetch_commit_sha()` on every blob read, issuing $N$ redundant `/commits/{ref}` HTTP calls during cold builds (immediately breaching the 60 req/hr unauthenticated limit). `ensure_tree()` ignores `"truncated": true`, hardcodes `"application/octet-stream"` MIME types, and interpolates `owner`/`repo`/`git_ref` without URL-encoding.
- **Canonical Fix:** Refresh commit SHA/tree only in `list_files()` (or when `tree_cache` is empty / TTL expired); check `truncated == true` and surface an explicit error/warning; infer MIME from file extension (`.jsonl` → `application/x-ndjson`, `.json` → `application/json`, `.md` → `text/markdown`); percent-encode path segments.

#### `REM-010` — MCP Streamable HTTP Lacks Origin Validation (DNS Rebinding), CORS, Auth & CPU Offloading
- **Sources:** Quality `HIGH-05`, Alignment `ALN-M5`
- **Target Plan:** `v3-prerelease` (`RC-1.7`)
- **Affected Files:** `rust/knowgraph-rs/src/mcp/http.rs:27-73`, `rust/knowgraph-rs/src/mcp/tools.rs:179-277`
- **Root Cause & Impact:** `POST /mcp` performs no `Origin` header check (exposing local `127.0.0.1` servers to browser DNS rebinding exfiltration), provides no optional Bearer token (`KNOWGRAPH_MCP_TOKEN`), mounts no CORS or security headers, and runs JSON-RPC tool handlers synchronously on Tokio workers.
- **Canonical Fix:** Enforce localhost/allowlisted `Origin` validation per the MCP Streamable HTTP spec, add optional `KNOWGRAPH_MCP_TOKEN` Bearer auth, mount `CorsLayer` (from `KNOWGRAPH_CORS_ORIGINS`) + baseline security headers, and offload `handle_jsonrpc_message` via `tokio::task::spawn_blocking`.

#### `REM-011` — Async Tokio Worker Starvation on Large-Graph Routes & Blocking LocalFS I/O
- **Sources:** Quality `HIGH-08`, Alignment `ALN-H6`
- **Target Plan:** `v3-prerelease` (`RC-3.1`)
- **Affected Files:** `rust/knowgraph-rs/src/api/routes.rs:374-378,445,460-464,688,840`, `rust/knowgraph-rs/src/store/compiled.rs:160-188,204-211`, `rust/knowgraph-rs/src/storage/local_fs.rs:131-150`
- **Root Cause & Impact:** Lazy secondary layouts (`ModeData::get_skeleton`), `?max_nodes&rank=pagerank` top-K projection (unmemoized 20-iter PageRank + full JSON parse), `/replay`, `/deltas` (`processed_deltas` re-folding from scratch), and `LocalFSBackend` (`std::fs`) execute synchronously on Tokio worker threads, stalling `/healthz` and concurrent tenants on 0.1–1 vCPU containers.
- **Canonical Fix:** Fast-path cached hits lock-free, offload cache-miss `get_skeleton`, `project_top_k_skeleton` (plus small bounded memo cache per `(slug, mode, layout, max_nodes, rank)`), `replay_graph_up_to`, `processed_deltas`, and `LocalFSBackend` filesystem reads via `tokio::task::spawn_blocking`.

#### `REM-012` — `SqliteColdStore` Safety/RAM Hazards & Orphaned `CsrTopology` / `search_cold_store()`
- **Sources:** Quality `HIGH-07`, Completeness `Comp-F2`, Alignment `ALN-H9`, `ALN-H9-REG`
- **Target Plan:** **Split** → **`v3-prerelease` (`RC-3.2` safety & RAM fixes)** + **`v4` (`WS-4.3` deep cold-store & CSR rewiring)**
- **Affected Files:** `rust/knowgraph-rs/src/store/cold_store.rs:238-255,290-310`, `rust/knowgraph-rs/src/store/compiled.rs:126,154-156,194,935-943,1350-1378`, `src/knowgraph_app/compiler/sqlite_store.py:16`
- **Root Cause & Impact:**
  - **Safety & RAM bugs (v3):** `MMAP_SIZE_BYTES = 256 MiB` in Rust `cold_store.rs` and Python `sqlite_store.py:16` violates Task `7.2.2` (32 MiB cap for 512 MiB containers); `/tmp/knowgraph-cold-store/*.sqlite` uses default umask (`0755`/`0644`); `Drop::drop` deletes `.sqlite`/`.wal`/`.shm` before closing `rusqlite::Connection`; falling back to `InMemoryColdStore` on `--no-default-features` increases RAM; `CsrTopology` is built on every slug in RAM while never being read.
  - **Heavy-lift scale rewiring (v4):** `CompiledSlug.canonical_state` retains all canonical JSON records in RAM, `ModeData::search_cold_store()` is never called by `CompiledStore::search()`, and `analytics.rs` reads `incident_edges` rather than `CsrTopology`.
- **Canonical Fix:**
  - **`v3-prerelease` (`RC-3.2`):** Lower `PRAGMA mmap_size` to `33_554_432` (32 MiB) in both `cold_store.rs` and `sqlite_store.py`; enforce `0700`/`0600` temp permissions + close `Option<Connection>` before unlinking + prune stale PIDs on startup; disable cold offloading when `sqlite-cold-store` is not compiled (no `InMemoryColdStore` bloat); stop building unused `CsrTopology` by default.
  - **`v4` (`WS-4.3`):** Route `CompiledStore::search()` to `search_cold_store()` when offloaded, offload `canonical_state` payloads, and wire `CsrTopology` into `analytics.rs`.

#### `REM-013` — Delta Studio Visual Canvas Diffing (`Task 10.2.3`) Is Dead Code
- **Sources:** Alignment `ALN-H1`
- **Target Plan:** `v3-prerelease` (`RC-4.1`)
- **Affected Files:** `src/knowgraph_app/static/js/delta_studio.js:281-292`, `src/knowgraph_app/static/js/main.js:398,423`, `src/knowgraph_app/engine/delta_studio.py:436-468`, `rust/knowgraph-core/src/delta_studio.rs:579-604`
- **Root Cause & Impact:** Frontend expects `res.preview` (or `res.dry_run`) to contain `added_ids`, `updated_ids`, and `conflict_ids`, but neither Rust nor Python emits those fields; moreover, `#canvas-stage` is hidden in `delta-studio` view and recreated on switching back to `graph` view, wiping any applied classes.
- **Canonical Fix:** Emit `preview: { added_ids, updated_ids, conflict_ids }` from both `knowgraph-core/src/delta_studio.rs` and `src/knowgraph_app/engine/delta_studio.py` (computed from `before` vs `after` state diff), store the active preview diff in `appState`, add a "Preview on Canvas" action that switches to `graph` view, and re-apply `applyDeltaPreviewDiff()` after `renderSubgraph()`.

#### `REM-014` — Browser Local Mode HTTP Leakage & Divergent JS Delta Fold (Zero WASM)
- **Sources:** Quality `HIGH-06`, Completeness `Comp-F1`, Alignment `ALN-H2`
- **Target Plan:** **Split** → **`v3-prerelease` (`RC-4.2` HTTP leak guard + Preview label)** + **`v4` (`WS-4.4` true `wasm-bindgen` WASM mode)**
- **Affected Files:** `src/knowgraph_app/static/js/api.js:166-205`, `src/knowgraph_app/static/js/local_fs_adapter.js:214-290,330-364,633-754`, `rust/knowgraph-core/Cargo.toml`
- **Root Cause & Impact:** `rust/knowgraph-core` has zero WASM exports; `local_fs_adapter.js` is a simplified pure-JS reimplementation with Schema v1.1.1 fold drift, stubbed `audit()`, circular-only layout, and empty `meta.edges`. Critically, 5 methods in `api.js` (`replay`, `raw`, `archiveFile`, `validateDeltaDraft`, `reload`) bypass `localModeProvider` and still send HTTP requests to `/api/v1/*`.
- **Canonical Fix:**
  - **`v3-prerelease` (`RC-4.2`):** Intercept all 5 bypassing methods in `api.js` when `localModeProvider` is active (wire `raw` and `reload` locally in `local_fs_adapter.js`, and return clean, non-HTTP local errors/messages for `replay`/`archiveFile`/`validateDeltaDraft` rather than leaking requests to `/api/v1/*`), and clearly label Browser Local Mode as **Preview / Beta (Pure-JS)** in the UI and `README.md`.
  - **`v4` (`WS-4.4`):** Add real `wasm-bindgen` exports in `rust/knowgraph-core` (`fold`, `audit`, `layout`, `projection`, `validate_delta`), compile/bundle `.wasm`, and replace the JS fold reimplementation (`REM-037`).

#### `REM-015` — Rust `KNOWGRAPH_LAZY_BUILD=true` + Cloud ADC Failure Leaves `/readyz` Permanently `503`
- **Sources:** Alignment `ALN-H4`
- **Target Plan:** `v3-prerelease` (`RC-2.4`)
- **Affected Files:** `rust/knowgraph-rs/src/api/mod.rs:159-220`, `rust/knowgraph-rs/src/main.rs:423-443`
- **Root Cause & Impact:** When `KNOWGRAPH_BACKEND=gdrive`, `KNOWGRAPH_HEADLESS=true`, `KNOWGRAPH_LAZY_BUILD=true`, and no explicit token is present (`adc_only`), Rust defers ADC initialization to a background task whose failure leaves `default_ctx = Some(...)` and `ready = false`, causing `/readyz` to return `503` forever (unlike Python's clean fallback to `auth_required` + `ready = true`).
- **Canonical Fix:** Wrap `default_context` in `ArcSwapOption` (or eagerly probe ADC availability / clear `default_context` and set `ready = true` when background ADC auth fails in `adc_only` mode) so Cloud Run `/readyz` transitions cleanly to `200` (`auth_required`) matching Python.

#### `REM-016` — Rust Incremental Rebuild Still Rebuilds Entire `SearchIndex` From Scratch (`Task 7.3.6`)
- **Sources:** Completeness `Comp-F3`
- **Target Plan:** `v4` (`WS-4.3` — deferred non-critical heavy lift)
- **Affected Files:** `rust/knowgraph-rs/src/store/compiled.rs:988-1009`, `rust/knowgraph-rs/src/store/search.rs`
- **Root Cause & Impact:** When any single slug is dirty, `compiled.rs` reconstructs `GraphState` for all clean slugs and rebuilds the entire `SearchIndex` from scratch instead of updating per dirty slug.
- **Canonical Fix (v4):** Partition `SearchIndex` postings by `slug` (`HashMap<String, SlugSearchIndex>`) so dirty-slug reloads only re-index modified slugs in $O(\text{dirty slug records})$.

#### `REM-017` — CLI `validate-delta` & MCP Tool Parameter Schemas in `README.md` Contradict Code
- **Sources:** Alignment `ALN-H7`, `ALN-H8`
- **Target Plan:** `v3-prerelease` (`RC-4.3`)
- **Affected Files:** `README.md:219,234,236,587`, `rust/knowgraph-rs/src/main.rs:95-104`, `rust/knowgraph-rs/src/mcp/tools.rs:34-52,92-98`
- **Root Cause & Impact:** `README.md` documents `knowgraph-rs validate-delta ./delta.jsonl --strict` (which fails `clap` parsing because `main.rs` requires `--file` and has no `--strict` flag), and documents wrong MCP parameter names for `search_kg` (`q, graph, record_type...` vs actual `query, slug, limit` with `additionalProperties: false`) and `get_conflicts` (`status` vs actual `slug` only).
- **Canonical Fix:** Support optional positional `file` + `--strict` flag in `main.rs` (preserving `--file`/`--delta` aliases) so CLI matches both docs and Python, and update `README.md:234,236` MCP schema table to match `mcp/tools.rs` verbatim (plus a doc-contract test).

#### `REM-018` — Python `/overview` & `/skeleton` Ignore `?max_nodes` and `?rank`
- **Sources:** Quality `MED-02`, Alignment `ALN-H5`
- **Target Plan:** `v4` (`WS-4.2` — deferred heavy lift; superseded by Python HTTP server retirement in v4, while `docker-compose.yml` switches to Rust in `v3` via `REM-027`)
- **Affected Files:** `src/knowgraph_app/api/routes.py:268-312`
- **Root Cause & Impact:** FastAPI silently ignores `?max_nodes` and `?rank` sent by the Phase 11 frontend auto-scaling logic.
- **Canonical Fix:** Document explicitly in `README.md` (`v3.0.0`) that `?max_nodes`/`?rank` auto-scaling is supported exclusively on canonical `knowgraph-rs`, and retire the Python HTTP server in `v4.0.0` (`REM-035`).

---

### Medium Findings (`REM-019` – `REM-029`)

#### `REM-019` — Missing Background Periodic Session & Idle Tenant Reaper
- **Sources:** Quality `MED-01`
- **Target Plan:** `v3-prerelease` (`RC-2.5`)
- **Affected Files:** `rust/knowgraph-rs/src/main.rs:418-466`, `src/knowgraph_app/api/app.py:454-500`
- **Root Cause & Impact:** `prune_expired_sessions()` and `reap_idle()` exist in both runtimes but are never scheduled on a background timer, leaving idle tenants pinned in RAM/disk until another user writes.
- **Canonical Fix:** Spawn a lightweight background interval task (every 60 s) in both Rust `run_server()` and Python `lifespan()` calling both cleanup methods and cancelling cleanly on shutdown.

#### `REM-020` — Vacuous `/records` Filter Parity Test, Pipe Deadlock Risk & Flaky Rate-Limit Test
- **Sources:** Quality `MED-06`, Completeness `Comp-F4`
- **Target Plan:** `v3-prerelease` (`RC-5.3`)
- **Affected Files:** `tests/test_rust_parity.py:58-63,186-187,209-210,279-306`, `tests/test_ws62_security_posture.py:119-125`
- **Root Cause & Impact:**
  1. `test_rust_parity.py:186` queries `?kind=node&type=tool` instead of `?record_type=node&node_type=tool`, passing vacuously without testing filtering.
  2. `subprocess.Popen(..., stdout=PIPE, stderr=PIPE)` risks a 64 KB pipe-buffer deadlock.
  3. `test_rust_parity.py:209` checks dead `"facets"` key; `422` tests cover only `mode`/`layout`; `/auth/gdrive/login` + `/callback` are omitted.
  4. `test_rate_limit_replay_60_per_min` depends on wall-clock `time.monotonic()`, risking CI flakes under load.
- **Canonical Fix:** Fix query params to `record_type=node&node_type=tool` and assert `0 < filtered_total < unfiltered_total`; switch `Popen` to `DEVNULL` (or temp log); expand `422` + OAuth route parity assertions; mock/freeze monotonic clock in `test_rate_limit_replay_60_per_min`.

#### `REM-021` — CI Workflow Blind Spots & Missing Least-Privilege `permissions:`
- **Sources:** Quality `MED-05`, Completeness `Comp-6.4.3`, Alignment `ALN-M4`
- **Target Plan:** `v3-prerelease` (`RC-5.4`)
- **Affected Files:** `.github/workflows/ci.yml:1-140`
- **Root Cause & Impact:** CI omits `--features sqlite-cold-store` clippy/tests, omits `node --check src/knowgraph_app/static/js/*.js`, lacks top-level `permissions: contents: read`, and pins third-party Actions by mutable tags (`@v4`, `@v2`, `@v6`).
- **Canonical Fix:** Add top-level `permissions: contents: read`, add `--features sqlite-cold-store` clippy + test steps, add `node --check` step in `lint`, and pin third-party actions to full commit SHAs (with `# vX.Y.Z` comments).

#### `REM-022` — `safe_dom.js` String-Valued `on*` Attribute Fallthrough
- **Sources:** Quality `MED-09`
- **Target Plan:** `v3-prerelease` (`RC-1.8`)
- **Affected Files:** `src/knowgraph_app/static/js/safe_dom.js:19-30`
- **Root Cause & Impact:** `else if (key.startsWith("on") && typeof val === "function")` lets a string-valued `onclick: "alert(1)"` fall through to `node.setAttribute(key, String(val))`.
- **Canonical Fix:** Handle `key.toLowerCase().startsWith("on")` as a dedicated branch that registers `addEventListener` only for functions and drops all non-function values; also block `srcdoc` and validate `formaction` URLs.

#### `REM-023` — `delete_cookie_header` Omits `Secure` Attribute on HTTPS
- **Sources:** Quality `MED-08`
- **Target Plan:** `v3-prerelease` (`RC-1.9`)
- **Affected Files:** `rust/knowgraph-rs/src/api/mod.rs:758-761`, `rust/knowgraph-rs/src/api/auth_routes.rs`
- **Root Cause & Impact:** Deleting a `Secure` session cookie without `; Secure` can be ignored by strict HTTPS browsers.
- **Canonical Fix:** Pass `secure: bool` (from `cookie_secure_flag`) into `delete_cookie_header()` and append `; Secure` when `true`.

#### `REM-024` — Hardcoded `4096` Page Size in Linux RSS Metric
- **Sources:** Quality `MED-04`
- **Target Plan:** `v3-prerelease` (`RC-3.3`)
- **Affected Files:** `rust/knowgraph-rs/src/metrics.rs:173-187`
- **Root Cause & Impact:** `rss_pages.saturating_mul(4096)` underreports RSS by 4×–16× on 16 KiB / 64 KiB page ARM64 Linux hosts.
- **Canonical Fix:** Parse `VmRSS:` (explicitly in KiB) from `/proc/self/status` and multiply by `1024`.

#### `REM-025` — `.env.example` & `README.md` Environment Variable Drift
- **Sources:** Quality `MED-07`, Completeness `Comp-F5`, Alignment `ALN-M1`
- **Target Plan:** `v3-prerelease` (`RC-5.2`)
- **Affected Files:** `.env.example:1-54`, `README.md:344-380,513-524`
- **Root Cause & Impact:** `.env.example` is missing 11 active env vars (`KNOWGRAPH_LOG_FORMAT`, `KNOWGRAPH_METRICS_TOKEN`, `KNOWGRAPH_COLD_STORE_THRESHOLD`, 6 `KNOWGRAPH_GITHUB_*`, 2 `UPSTASH_REDIS_REST_*`); `README.md` is missing all 6 `KNOWGRAPH_GITHUB_*` vars, has a self-contradictory `KNOWGRAPH_BACKEND` value list, and lists the wrong default for `KNOWGRAPH_LOG_FORMAT`.
- **Canonical Fix:** Sync all 11 variables into `.env.example`, unify `README.md` env tables (`local | gdrive | github`, headless default `json` for `KNOWGRAPH_LOG_FORMAT`), and add `KNOWGRAPH_TRUST_PROXY` + `KNOWGRAPH_MCP_TOKEN`.

#### `REM-026` — Minor Python-vs-Rust API Validation, `Bearer` Case, `Vary` & Precompression Parity
- **Sources:** Alignment `ALN-M2`, `ALN-M3`, `ALN-M8`
- **Target Plan:** `v3-prerelease` (`RC-4.4`)
- **Affected Files:** `src/knowgraph_app/api/routes.py:534`, `rust/knowgraph-rs/src/api/routes.rs:372-378,458-464,1189-1190`, `rust/knowgraph-rs/src/api/auth_routes.rs:320-407`, `.env.example:12`, `README.md:358,386`
- **Root Cause & Impact:** Small contract drifts: Python clamps `line_end < line_start` to `200` vs Rust `422`; Rust lacks length caps on `gdrive/folders` & `gdrive/select` and returns `400` vs Python `422` on empty `folder_id`; Rust `Bearer` scheme match is case-sensitive (`Bearer`/`bearer` only); Rust `304` vs `200` `Vary` header differs on `?max_nodes=`; docs still describe `.br` precompression on Rust.
- **Canonical Fix:** Return `422` on `line_end < line_start` in Python; add length caps (`q<=120`, `page_token<=512`, `folder_name<=256`) and `422` on empty `folder_id` in Rust; use `.eq_ignore_ascii_case("bearer")` in Rust; emit consistent `Vary: Accept-Encoding` on `304` and `200`; clarify `.gz` precompression + dynamic `br` in docs.

#### `REM-027` — Project-Wide `3.0.0` Versioning Alignment & Post-`3.0.0` SemVer / Conventional Commits Policy
- **Sources:** Completeness `Comp-8.1.2`, Quality `MED-02`, Alignment `ALN-L2`, `ALN-L4`
- **Target Plan:** `v3-prerelease` (`RC-5.1`)
- **Affected Files:** `rust/Cargo.toml`, `rust/knowgraph-core/Cargo.toml:3`, `rust/knowgraph-rs/Cargo.toml:3`, `rust/knowgraph-core/src/lib.rs:14-17`, `rust/knowgraph-rs/src/lib.rs:17`, `pyproject.toml:7`, `src/knowgraph_app/__init__.py:3-4`, `src/knowgraph_app/api/routes.py:184,220`, `src/knowgraph_app/cli.py:194`, `docker-compose.yml:5-6`, `.env.example:1`, `scripts/run-wsl.sh:4`, `scripts/run-windows.ps1:3`
- **Root Cause & Impact:** Version strings are fractured across the repo (`0.1.0` in `knowgraph-core`, `2.0.0` in `docker-compose.yml`, `v2.0` in `cli.py`/`.env.example`/launchers, `3.0.0` in `pyproject.toml`/`knowgraph-rs`/`cloud-run.yaml`), and `routes.py` falls back to `__version__` instead of `COMPILER_VERSION`.
- **Canonical Fix:** Introduce `[workspace.package] version = "3.0.0"` in `rust/Cargo.toml`, derive Rust version constants from `env!("CARGO_PKG_VERSION")`, align all remaining files and `docker-compose.yml` (switching default compose build to `Dockerfile.render` / `knowgraph-app:3.0.0`), add `tests/test_version_alignment.py`, and document the **Post-`3.0.0` SemVer 2.0.0 + Conventional Commits 1.0.0** versioning policy.

#### `REM-028` — Python vs. Rust `global_hash` / `ETag` Hashing Divergence
- **Sources:** Alignment `ALN-M7`
- **Target Plan:** `v4` (`WS-4.2` — deferred heavy lift; superseded by Python HTTP server retirement in v4)
- **Affected Files:** `src/knowgraph_app/compiler/fingerprint.py:14-19`, `rust/knowgraph-core/src/compiler/fingerprint.rs:9-16`
- **Root Cause & Impact:** Python hashes `repr(tuple)` while Rust hashes pipe-delimited strings, yielding different `global_hash` and `ETag` values for identical repositories (not interchangeable behind a mixed load balancer).
- **Canonical Fix (v4):** Standardize solely on `knowgraph-core` (`knowgraph-rs`) upon retiring the Python HTTP server (`REM-035`).

#### `REM-029` — WebGL Renderer Feature Parity Gaps (`≥ 2,000` Elements)
- **Sources:** Quality `MED-03`, Completeness `Comp-F6`
- **Target Plan:** `v4` (`WS-4.5` — deferred non-critical heavy lift)
- **Affected Files:** `src/knowgraph_app/static/js/canvas_webgl.js:1-400`, `src/knowgraph_app/static/js/canvas.js:261-358`
- **Root Cause & Impact:** WebGL mode renders colored points/lines with click-pick and double-click `/ego` but lacks node/edge labels, arrowheads, dashed edge styles, 150 ms hover prefetch, and Delta Studio preview diff highlights.
- **Canonical Fix (v4):** Add a 2D overlay canvas for top-hub/hovered labels, edge styling/arrowheads, hover prefetch, and Delta Studio diff tinting/fallback in WebGL mode.

---

### Low & Future Findings (`REM-030` – `REM-037`)

#### `REM-030` — Unpinned Mutable Docker Base Image Tags & `pip install uv`
- **Sources:** Quality `LOW-01`
- **Target Plan:** `v4` (`WS-4.1`)
- **Affected Files:** `Dockerfile:4-28`, `Dockerfile.render:4-26`
- **Canonical Fix:** Pin base images by `@sha256:...` digest and pin `uv==<exact>` (or retire Python `Dockerfile` in `REM-035`).

#### `REM-031` — `KNOWGRAPH_METRICS_TOKEN` Read via `std::env::var` Per Request
- **Sources:** Quality `LOW-02`, Alignment `ALN-M1`
- **Target Plan:** `v4` (`WS-4.1`)
- **Affected Files:** `rust/knowgraph-rs/src/api/routes.rs:66`, `rust/knowgraph-rs/src/config.rs`
- **Canonical Fix:** Add `pub metrics_token: Option<String>` to `AppConfig` and read from `state.config.metrics_token`.

#### `REM-032` — `post_reload` on `default_ctx` Does Not Update/Clear `state.build_error`
- **Sources:** Quality `LOW-03`
- **Target Plan:** `v4` (`WS-4.1`)
- **Affected Files:** `rust/knowgraph-rs/src/api/routes.rs:1264-1287`
- **Canonical Fix:** Clear `*state.build_error.write() = None` on successful reload and store `Some(err)` on failure so `/api/v1/health` reflects recovery accurately.

#### `REM-033` — Regex-Only Frontend Regression Tests
- **Sources:** Quality `LOW-04`
- **Target Plan:** `v4` (`WS-4.5`)
- **Affected Files:** `tests/test_phase10_frontend.py:1-94`
- **Canonical Fix:** Add headless Playwright / Node DOM execution tests exercising `safe_dom.js` XSS vectors, `<dialog>`, ARIA tablist keyboard navigation, Local Mode, and WebGL toggle.

#### `REM-034` — Stale & Contradictory Claims in `README.md`
- **Sources:** Alignment `ALN-L1`
- **Target Plan:** `v4` (`WS-4.2`)
- **Affected Files:** `README.md:403-405,436,455-457,502,569,600,615`
- **Canonical Fix:** Remove stale CDN bundle claims, remove stale `Dockerfile` healthcheck claim, update directory tree (`docs/`, `rust/`, `deploy/`, `render.yaml`, `Dockerfile.render`), move Cloud Run under canonical Rust section, record measured `45.8 MiB` image size, and update REST API query param table.

#### `REM-035` — Consolidate Static Assets & Retire Python HTTP Server (`Task 8.4.1`)
- **Sources:** Completeness `Comp-F5`, `Comp-8.4.1`, Alignment `ALN-L3`
- **Target Plan:** `v4` (`WS-4.2`)
- **Affected Files:** `src/knowgraph_app/static/`, `Dockerfile`, `Dockerfile.render`, `scripts/run-*.{sh,ps1,bat}`
- **Canonical Fix:** Move frontend static assets to top-level `web/` (or `static/`), unify on a single Rust `Dockerfile`, update launcher scripts to invoke `knowgraph-rs`, and formally retire the Python HTTP server (resolving `REM-018` and `REM-028`).

#### `REM-036` — Search Placeholder Copy & v2 Plan Wording/Badge Alignment
- **Sources:** Completeness `Comp-F7`, Alignment `ALN-L5`
- **Target Plan:** `v4` (`WS-4.2`)
- **Affected Files:** `src/knowgraph_app/static/index.html:164`, `docs/implementation-plan-v2.md`
- **Canonical Fix:** Update search modal placeholder from `(SQLite FTS5)` to `(BM25 / FTS5)`; mark v2 Phase 4.5 `[COMPLETED]` and align v2 Sections 5/6/9.2 wording ("Paginated Table Explorer").

#### `REM-037` — Full Browser WASM Mode (`knowgraph-core` → `wasm32`), Virtualized Table & Automated Conventional Release Pipeline
- **Sources:** Completeness `Comp-F1`, `Comp-F6`, `Comp-F7` + User Versioning Roadmap
- **Target Plan:** `v4` (`WS-4.1`, `WS-4.4`, `WS-4.5`)
- **Affected Files:** `rust/knowgraph-core/`, `src/knowgraph_app/static/js/local_fs_adapter.js`, `src/knowgraph_app/static/js/views.js`, `.github/workflows/`
- **Canonical Fix:**
  1. Add `wasm-bindgen` exports to `knowgraph-core`, build/vendor the `.wasm` artifact, wire CI `wasm32-unknown-unknown` build, and replace the pure-JS fold/audit/layout fallback in `local_fs_adapter.js`.
  2. Upgrade Table Explorer (`views.js`) to optional virtualized scrolling for 10k+ row tables.
  3. Add automated post-`3.0.0` SemVer + Conventional Commits release workflow (`release-please`, `CHANGELOG.md`, `commitlint` PR check).

---

## 4. 100% Provenance Reverse-Lookup Matrix

Every single finding ID from all three red team reports is accounted for below:

### From `docs/red-team-quality-report.md` (24 / 24 Mapped)
| Source ID | Canonical ID | Target Plan | Source ID | Canonical ID | Target Plan |
| :--- | :---: | :---: | :--- | :---: | :---: |
| `CRIT-01` | `REM-001` | `v3-prerelease` | `MED-02` | `REM-018` / `REM-027` | `v4` / `v3-prerelease` |
| `CRIT-02` | `REM-002` | `v3-prerelease` | `MED-03` | `REM-029` | `v4` |
| `CRIT-03` | `REM-003` | `v3-prerelease` | `MED-04` | `REM-024` | `v3-prerelease` |
| `HIGH-01` | `REM-007` | `v3-prerelease` | `MED-05` | `REM-021` | `v3-prerelease` |
| `HIGH-02` | `REM-006` | `v3-prerelease` | `MED-06` | `REM-020` | `v3-prerelease` |
| `HIGH-03` | `REM-008` | `v3-prerelease` | `MED-07` | `REM-025` | `v3-prerelease` |
| `HIGH-04` | `REM-009` | `v3-prerelease` | `MED-08` | `REM-023` | `v3-prerelease` |
| `HIGH-05` | `REM-010` | `v3-prerelease` | `MED-09` | `REM-022` | `v3-prerelease` |
| `HIGH-06` | `REM-014` | `v3` + `v4` | `LOW-01` | `REM-030` | `v4` |
| `HIGH-07` | `REM-012` | `v3` + `v4` | `LOW-02` | `REM-031` | `v4` |
| `HIGH-08` | `REM-011` | `v3-prerelease` | `LOW-03` | `REM-032` | `v4` |
| `MED-01` | `REM-019` | `v3-prerelease` | `LOW-04` | `REM-033` | `v4` |

### From `docs/red-team-completeness-report.md` (7 / 7 Deep-Dives + Matrix Deltas Mapped)
| Source ID | Canonical ID | Target Plan |
| :--- | :---: | :---: |
| `Finding 1` (`Comp-F1`: WASM / Local Mode) | `REM-014` & `REM-037` | `v3` (`api.js` leak guard) + `v4` (WASM) |
| `Finding 2` (`Comp-F2`: `CsrTopology` / `SqliteColdStore`) | `REM-012` | `v3` (safety/RAM) + `v4` (rewiring) |
| `Finding 3` (`Comp-F3`: Incremental `SearchIndex`) | `REM-016` | `v4` |
| `Finding 4` (`Comp-F4`: No-op `/records` filter parity test) | `REM-020` | `v3-prerelease` |
| `Finding 5` (`Comp-F5`: Env, version, static dir drift) | `REM-025`, `REM-027`, `REM-035` | `v3-prerelease` + `v4` |
| `Finding 6` (`Comp-F6`: WebGL UX limitations) | `REM-029` | `v4` |
| `Finding 7` (`Comp-F7`: Paginated vs. Virtualized Table & v2 badges) | `REM-036` & `REM-037` | `v4` |
| Matrix Deltas (`Task 6.4.3`, `Task 8.1.2`, `Task 8.4.1`) | `REM-021`, `REM-027`, `REM-035` | `v3-prerelease` + `v4` |

### From `docs/red-team-alignment-report.md` (26 / 26 Mapped)
| Source ID | Canonical ID | Target Plan | Source ID | Canonical ID | Target Plan |
| :--- | :---: | :---: | :--- | :---: | :---: |
| `ALN-C1` | `REM-002` | `v3-prerelease` | `ALN-M1` | `REM-025` / `REM-031` | `v3-prerelease` / `v4` |
| `ALN-C2` | `REM-003` | `v3-prerelease` | `ALN-M2` | `REM-026` | `v3-prerelease` |
| `ALN-C3` | `REM-004` | `v3-prerelease` | `ALN-M3` | `REM-026` | `v3-prerelease` |
| `ALN-C4` | `REM-005` | `v3-prerelease` | `ALN-M4` | `REM-021` | `v3-prerelease` |
| `ALN-H1` | `REM-013` | `v3-prerelease` | `ALN-M5` | `REM-010` | `v3-prerelease` |
| `ALN-H2` | `REM-014` | `v3` + `v4` | `ALN-M6` | `REM-008` | `v3-prerelease` |
| `ALN-H3` | `REM-007` | `v3-prerelease` | `ALN-M7` | `REM-028` | `v4` |
| `ALN-H4` | `REM-015` | `v3-prerelease` | `ALN-M8` | `REM-026` | `v3-prerelease` |
| `ALN-H5` | `REM-018` | `v4` | `ALN-L1` | `REM-034` | `v4` |
| `ALN-H6` | `REM-011` | `v3-prerelease` | `ALN-L2` | `REM-027` | `v3-prerelease` |
| `ALN-H7` | `REM-017` | `v3-prerelease` | `ALN-L3` | `REM-035` | `v4` |
| `ALN-H8` | `REM-017` | `v3-prerelease` | `ALN-L4` | `REM-027` | `v3-prerelease` |
| `ALN-H9` (+ `ALN-H9-REG`) | `REM-012` | `v3` + `v4` | `ALN-L5` | `REM-036` | `v4` |
