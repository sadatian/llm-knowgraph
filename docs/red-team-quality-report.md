# `llm-knowgraph` — Adversarial Red Team Quality Audit Report

**Audit Date:** 2026-12-27  
**Target Repository:** `/home/antigravity/sadatian/llm-knowgraph`  
**Audit Baseline Specifications:**
- [`docs/implementation-plan-v2.md`](file:///home/antigravity/sadatian/llm-knowgraph/docs/implementation-plan-v2.md) (v2.0 / v2.0.1 / v3.0 Rust Pico Build)
- [`docs/implementation-plan-v3.md`](file:///home/antigravity/sadatian/llm-knowgraph/docs/implementation-plan-v3.md) (Phases 5–11 Hardening, Efficiency, Single-Runtime Consolidation, MCP/CI, Scale & Multi-Replica SaaS)

**Audit Scope:** Full-stack adversarial review across Rust workspace (`rust/knowgraph-core/`, `rust/knowgraph-rs/`), Python backend (`src/knowgraph_app/`), Browser Frontend (`src/knowgraph_app/static/`), Test Suites (`tests/`, `rust/knowgraph-rs/tests/`), and Infrastructure/Docker/CI/Deploy (`Dockerfile*`, `docker-compose.yml`, `render.yaml`, `deploy/`, `.github/`, `.env.example`).

---

## 1. Executive Summary & Overall Quality Scorecard

The `llm-knowgraph` repository has achieved strong engineering fundamentals on its core read-only AOT graph engine: zero circular imports, clean `ruff` and `cargo clippy -- -D warnings` passes across all feature sets, 100% passing unit/integration tests, zero executable `innerHTML` usage in frontend JS, strict `script-src 'self'` CSP with vendored scripts, and microsecond-level cached reads.

However, an adversarial ground-truth audit against `implementation-plan-v2.md` and `implementation-plan-v3.md` reveals **24 concrete quality, security, reliability, and architectural findings** — including **3 Critical** and **8 High** issues concentrated in the newly shipped Phases 8–11 surfaces (multi-replica Upstash Redis sessions, composite GitHub Action, production cloud manifests, rate-limiting middleware, GitHub storage backend, MCP Streamable HTTP server, browser Local Folder mode, and embedded SQLite cold store).

### Severity Breakdown

| Severity | Count | Key Risk Themes |
| :--- | :---: | :--- |
| **Critical** | **3** | GitHub Actions shell injection (CWE-78); broken multi-replica session persistence, PKCE state & revocation bypass; production cloud auth deadlock + unauthenticated `/metrics` exposure |
| **High** | **8** | Rate-limit bypass & bucket-exhaustion DoS; UTF-8 byte-slice panic (`panic = "abort"`) in `fold.rs`; custom crypto key reuse; GitHub backend API rate-limit exhaustion & silent tree truncation; unauthenticated/unprotected MCP HTTP server; broken JS delta fold in Local Folder Mode; `SqliteColdStore` 256 MiB `mmap_size`, world-readable `/tmp` files & RAM duplication; async worker starvation in Rust routes |
| **Medium** | **9** | Missing periodic idle tenant/session reaper; Python-Rust API drift (`max_nodes`/`rank`); WebGL UX feature gaps; hardcoded 4096B Linux RSS page size; CI blind spots (`sqlite-cold-store`, `wasm32`, JS, `permissions`); vacuous parity tests & flaky wall-clock rate-limit test; `.env.example` drift (10 missing vars); `delete_cookie_header` missing `Secure`; `safe_dom.js` string `on*` fallthrough |
| **Low** | **4** | Unpinned Docker base tags & `pip install uv`; per-request `env::var` for metrics token; `post_reload` `build_error` gap; regex-only frontend regression tests |
| **Total** | **24** | — |

### Subsystem Quality Scorecard

| Subsystem | Grade | Strengths | Primary Deficiencies |
| :--- | :---: | :--- | :--- |
| **Rust Core (`knowgraph-core`)** | **B+** | Deterministic fold/layout/audit, Barnes-Hut $O(N \log N)$, zero clippy warnings | UTF-8 slice panic in `date_from_iso` (`CRIT/HIGH-02`); no real WASM bindings (`HIGH-06`) |
| **Rust Server (`knowgraph-rs`)** | **C+** | Fast `ArcSwap` reads, constant-time HMAC/CSRF, strong single-replica tenant isolation | Broken multi-replica Redis persistence & revocation (`CRIT-02`); rate-limit bypass (`HIGH-01`); custom crypto key reuse (`HIGH-03`); blocking Tokio workers (`HIGH-08`); unauthenticated `/metrics` (`CRIT-03`); GitHub backend N+1 `/commits` calls (`HIGH-04`); MCP HTTP lacks Origin/auth (`HIGH-05`); no periodic reaper (`MED-01`) |
| **Python Backend (`src/knowgraph_app`)** | **B-** | Clean `ruff`, WAL SQLite + FTS5, `close_all_conns` fixed, 100 passing tests | Same unverified-cookie rate-limit bypass (`HIGH-01`); missing `?max_nodes`/`?rank` parity (`MED-02`); no periodic reaper (`MED-01`) |
| **Frontend (`static/`)** | **B-** | Zero `innerHTML`, vendored Cytoscape, native `<dialog>`, ARIA tablist | Local Folder Mode JS fold violates Schema v1.1.1 (`HIGH-06`); WebGL mode loses labels/edges/hover/diff (`MED-03`); `safe_dom.js` `on*` string fallthrough (`MED-09`) |
| **Infra, Docker & CI/CD** | **D+** | Slim 45 MiB distroless Rust image, GHA caching, `pip-audit` + `cargo-audit` | Composite Action shell injection (`CRIT-01`); Render/Cloud Run auth deadlock + open `/metrics` (`CRIT-03`); CI skips `sqlite-cold-store` & `wasm32` (`MED-05`); `.env.example` missing 10 vars (`MED-07`) |
| **Test Suites** | **B-** | Good Rust security isolation coverage (18 tests) & Phase 10 mock-HTTP E2E | Vacuous `kind=`/`type=` filter test & pipe-buffer deadlock risk in `test_rust_parity.py`, wall-clock flake in rate-limit test (`MED-06`), regex-only frontend tests (`LOW-04`) |

---

## 2. Empirical Verification Results

All verification checks were executed non-destructively against the repository state on `2026-12-27`:

| Check | Command | Result | Notes |
| :--- | :--- | :--- | :--- |
| **CodeGraph Cycles** | `codegraph cycles` | **PASS** | `No circular imports found` |
| **Python Lint (`ruff`)** | `uv run --extra dev ruff check src tests` | **PASS** | `All checks passed!` (0 errors) |
| **Python Unit & Benchmark Suite** | `uv run --extra dev --extra gdrive python -m pytest -q` | **PASS (with 2 skips)** | `100 passed, 2 skipped, 1 warning` in 47.41s (skips occurred before Rust debug binary was built; `StarletteDeprecationWarning` from `httpx`) |
| **Strict Rust-Python Parity** | `KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run --extra dev --extra gdrive python -m pytest tests/test_rust_parity.py -v` | **PASS** | `1 passed, 1 warning` in 1.00s (after `cargo test` built `rust/target/debug/knowgraph-rs`) |
| **Rust Workspace Tests (Default)** | `(cd rust && cargo test --workspace)` | **PASS** | `knowgraph-core` + `knowgraph-rs` all passed (0 failed) |
| **Rust Workspace Tests (`--no-default-features`)** | `(cd rust && cargo test --workspace --no-default-features)` | **PASS** | All passed (0 failed; exact `Dockerfile.render` feature set) |
| **Rust Tests (`sqlite-cold-store`)** | `(cd rust && cargo test -p knowgraph-rs --features sqlite-cold-store --quiet)` | **PASS** | `72 passed, 0 failed` (`38` unit + `34` integration across 7 suites) |
| **Rust Clippy (All Features)** | `cargo clippy --workspace --all-targets -- -D warnings` & `--features sqlite-cold-store` | **PASS** | `0 warnings, 0 errors` |
| **Frontend JS Syntax** | `node --check src/knowgraph_app/static/js/*.js` | **PASS** | `JS syntax OK` |

### Key Benchmark Observations (from `pytest` run)
- `test_bench_sqlite_o1_hydration`: **34.3 µs** median (`20,227 OPS`)
- `test_bench_fts5_search`: **57.7 µs** median (`10,467 OPS`)
- `test_bench_slim_skeleton_read`: **53.4 µs** median (`17,345 OPS`)
- `test_bench_warm_cache_hit`: **234.0 µs** median (`2,952 OPS`)
- `test_bench_scaling_audit[1000]`: **17.0 ms** median
- `test_bench_scaling_replay[1000]`: **74.4 ms** median
- `test_bench_scaling_layout[1000]` (Python fallback): **2.72 s** median

---

## 3. Critical & High-Severity Findings

### Critical Findings

#### [CRIT-01] GitHub Actions Expression / Shell Injection in Composite Action (`CWE-78`)
- **Location:** [`.github/actions/knowgraph-audit/action.yml`](file:///home/antigravity/sadatian/llm-knowgraph/.github/actions/knowgraph-audit/action.yml#L54-L108)
- **Evidence:**
  ```yaml
  # Lines 54-55
  if [[ -n "${{ inputs.binary-path }}" ]]; then
    echo "bin=${{ inputs.binary-path }}" >> "$GITHUB_OUTPUT"
  ...
  # Lines 71-85
  args=(
    audit
    --ci
    --root "${{ inputs.root }}"
    --mode "${{ inputs.mode }}"
    --format "${{ inputs.format }}"
    --fail-on "${{ inputs.fail-on }}"
  )
  if [[ -n "${{ inputs.slug }}" ]]; then
    args+=(--slug "${{ inputs.slug }}")
  fi
  if [[ "${{ inputs.format }}" == "sarif" ]]; then
    sarif_path="${{ inputs.sarif-file }}"
    "${{ steps.build.outputs.bin }}" "${args[@]}" > "${sarif_path}"
  ```
- **Impact:** GitHub Actions expands `${{ ... }}` expressions textually *before* passing the script to `bash`. Any workflow passing a PR-controlled or dynamically computed value (e.g., `slug`, `root`, `sarif-file`, `binary-path`) containing `"` or `$(...)` achieves arbitrary shell command execution inside the CI runner with access to `GITHUB_TOKEN` and repository secrets.
- **Remediation:** Pass all `inputs.*` and `steps.*.outputs.*` via step `env:` bindings (`INPUT_ROOT: ${{ inputs.root }}`, etc.) and reference them solely as quoted shell variables (`"$INPUT_ROOT"`).

---

#### [CRIT-02] Broken Multi-Replica Session Persistence, In-Memory PKCE State & Session Revocation Bypass
- **Location:**
  - [`rust/knowgraph-rs/src/api/auth_routes.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/auth_routes.rs#L440-L445) (`post_gdrive_select_folder`)
  - [`rust/knowgraph-rs/src/api/auth_routes.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/auth_routes.rs#L480-L483) (`post_gdrive_use_local`)
  - [`rust/knowgraph-rs/src/auth/session.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/auth/session.rs#L252-L305) (`create_oauth_transaction`, `consume_oauth_transaction`)
  - [`rust/knowgraph-rs/src/auth/session.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/auth/session.rs#L504-L525) (`delete_session`)
- **Evidence:**
  1. **Folder selection & mode never persisted to Redis:** `SessionManager` provides `set_selected_folder()` and `set_active_mode()` (`session.rs:444-466`) which write through to `external_store`, **but neither is called anywhere outside unit tests**. Instead, `auth_routes.rs:440-445` mutates `sess.inner` directly:
     ```rust
     {
         let mut inner = sess.inner.lock().await;
         inner.selected_folder_id = Some(safe_folder_id.clone());
         inner.selected_folder_name = Some(folder_name.clone());
         inner.active_mode = "gdrive".to_string();
     }
     ```
     and `auth_routes.rs:480-483` mutates `inner.active_mode = "local"` directly without calling `persist_session()`. On any multi-replica deployment (`maxScale > 1`), Replica B never sees the selected Drive folder.
  2. **OAuth PKCE `pending` state is strictly local RAM:** `self.pending: RwLock<HashMap<String, PendingOAuthState>>` (`session.rs:67`) is never persisted to `external_store`. When `GET /api/v1/auth/gdrive/login` hits Replica A and Google's redirect to `/callback` lands on Replica B, login fails with `"OAuth state expired or already used"`.
  3. **Cross-replica logout revocation bypass:** In `delete_session()` (`session.rs:504-525`), deleting a session on Replica B removes it from Redis, then hits `let sess = local_sess?;` — if the session was not cached in Replica B's local RAM, `revoke_token()` is skipped AND `None` is returned to `gdrive_oauth_logout`. Worse, Replica A **still holds the session in its local `self.sessions` map** and `get_session()` (`session.rs:372-375`) checks local RAM *first* without revalidating against Redis, so a logged-out cookie remains valid on Replica A for up to `ttl_seconds` (8 hours).
- **Remediation:**
  - Call `state.session_manager.set_selected_folder(...)` and `set_active_mode(...)` in `auth_routes.rs`.
  - Persist `PendingOAuthState` (encrypted, 600s TTL) in `SessionStore` when configured.
  - When `external_store` is active, either treat Redis as the source of truth on `get_session()` (with a short local cache TTL of e.g. 5–15s) or fetch from Redis before deleting in `delete_session()` so token revocation always executes.

---

#### [CRIT-03] Production Cloud Auth Deadlock & Unauthenticated `/metrics` Exposure
- **Location:**
  - [`render.yaml`](file:///home/antigravity/sadatian/llm-knowgraph/render.yaml#L29-L42)
  - [`deploy/cloud-run.yaml`](file:///home/antigravity/sadatian/llm-knowgraph/deploy/cloud-run.yaml#L47-L69)
  - [`rust/knowgraph-rs/src/api/mod.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/mod.rs#L119-L130) (`is_auth_exempt_path`)
  - [`rust/knowgraph-rs/src/api/routes.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/routes.rs#L65-L85) (`get_metrics`)
- **Evidence:**
  1. Both `render.yaml:29-30` and `deploy/cloud-run.yaml:47-48` set `KNOWGRAPH_REQUIRE_AUTH: "true"`, which blocks all `/api/v1/*` data routes unless the caller has an authenticated `knowgraph_sid` cookie. However, **neither manifest declares `KNOWGRAPH_GDRIVE_CLIENT_ID`, `KNOWGRAPH_GDRIVE_CLIENT_SECRET`, or `KNOWGRAPH_GDRIVE_REDIRECT_URI`**. Deploying either blueprint as-is boots into an unusable deadlock (`401` on data routes, `503 Google Drive OAuth is not configured` on login).
  2. `is_auth_exempt_path(path)` (`api/mod.rs:119-121`) exempts *every* path that does not start with `/api/v1/` — including `GET /metrics`. Because neither `render.yaml` nor `deploy/cloud-run.yaml` configures `KNOWGRAPH_METRICS_TOKEN`, `GET /metrics` is **publicly accessible without authentication** on internet-facing cloud deployments, exposing `active_tenants`, `tenant_evictions_total`, `process_resident_memory_bytes`, `http_requests_total`, and `gdrive_api_*` counters.
- **Remediation:**
  - Add `KNOWGRAPH_GDRIVE_CLIENT_ID`, `KNOWGRAPH_GDRIVE_CLIENT_SECRET`, `KNOWGRAPH_GDRIVE_REDIRECT_URI`, and `KNOWGRAPH_METRICS_TOKEN` (`generateValue: true` / Secret Manager ref) to `render.yaml` and `deploy/cloud-run.yaml`.
  - Fail closed on `GET /metrics` when `KNOWGRAPH_ENV=production` or `KNOWGRAPH_REQUIRE_AUTH=true` and `KNOWGRAPH_METRICS_TOKEN` is unset (return `404` or `401` unless explicitly enabled or bound to loopback).

---

### High-Severity Findings

#### [HIGH-01] Trivial Rate-Limit Bypass & Bucket-Exhaustion DoS in Both Rust and Python
- **Location:**
  - [`rust/knowgraph-rs/src/api/mod.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/mod.rs#L340-L376) (`rate_limit_middleware`)
  - [`src/knowgraph_app/api/app.py`](file:///home/antigravity/sadatian/llm-knowgraph/src/knowgraph_app/api/app.py#L340-L363) (`SecurityHeadersMiddleware.__call__`)
- **Evidence:**
  ```rust
  // rust/knowgraph-rs/src/api/mod.rs:347-362
  let key = if let Some(sid) =
      extract_cookie(req.headers(), SESSION_COOKIE).filter(|s| !s.is_empty())
  {
      format!("sid:{sid}")
  } else if let Some(xff) = req
      .headers()
      .get("x-forwarded-for")
      ...
  ```
- **Impact:** Both runtimes construct the rate-limit bucket key from the **unsigned/unverified** `knowgraph_sid` cookie string and the **client-spoofable** `X-Forwarded-For` header. Whenever `KNOWGRAPH_REQUIRE_AUTH=false` (the default), an unauthenticated attacker can bypass rate limits on `POST /api/v1/reload`, `GET /api/v1/graphs/{slug}/replay`, and `POST /api/v1/delta-studio/validate` indefinitely by sending a random `Cookie: knowgraph_sid=<uuid>` or `X-Forwarded-For: <random-ip>` per request. Sending 4,096 such requests also fills `RATE_LIMIT_MAX_BUCKETS` and evicts legitimate clients' buckets.
- **Remediation:** Verify the session cookie HMAC via `session_manager.unsign(...)` before keying on `sid:`; otherwise key on the verified peer socket address (`ConnectInfo<SocketAddr>`) and only honor `X-Forwarded-For` when an explicit `KNOWGRAPH_TRUST_PROXY=true` setting is enabled (taking the rightmost untrusted hop).

---

#### [HIGH-02] Remote-Triggerable Process Abort (`panic = "abort"`) via UTF-8 Byte Slicing in `fold.rs`
- **Location:** [`rust/knowgraph-core/src/compiler/fold.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-core/src/compiler/fold.rs#L167-L173) (`date_from_iso`)
- **Evidence:**
  ```rust
  fn date_from_iso(ts: &str) -> String {
      if ts.len() >= 10 && ts.as_bytes()[4] == b'-' && ts.as_bytes()[7] == b'-' {
          ts[..10].to_string()
      } else {
          ts.to_string()
      }
  }
  ```
- **Impact:** `ts[..10]` panics with `byte index 10 is not a char boundary` whenever `ts` is a UTF-8 string whose byte 4 and byte 7 are `'-'` and byte 10 falls inside a multi-byte character (e.g., `"aé-b-éé"`). Because `rust/Cargo.toml` compiles release binaries with `panic = "abort"`, a single malformed timestamp in a user-selected Google Drive delta file or `POST /api/v1/delta-studio/validate` payload **crashes the entire server process for all tenants**.
- **Remediation:** Check `ts.is_char_boundary(10)` (or `ts.is_ascii()` for the first 10 bytes) before slicing:
  ```rust
  if ts.len() >= 10 && ts.is_char_boundary(10) && ts.as_bytes()[4] == b'-' && ts.as_bytes()[7] == b'-' {
      ts[..10].to_string()
  }
  ```

---

#### [HIGH-03] Custom Stream-Cipher Cryptography Without Key Separation (`seal_session_json`)
- **Location:** [`rust/knowgraph-rs/src/auth/session.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/auth/session.rs#L770-L826)
- **Evidence:**
  ```rust
  let ciphertext = keystream_xor(key, &nonce, plaintext);
  let mut mac = HmacSha256::new_from_slice(key).map_err(|e| e.to_string())?;
  mac.update(&nonce);
  mac.update(&ciphertext);
  ```
- **Impact:** `seal_session_json` implements a custom `SHA-256(key || nonce || counter)` CTR stream cipher and authenticates it with `HMAC-SHA256` using the **exact same 32-byte key** (`enc_key`) for both encryption and MACing, violating cryptographic key-separation principles. It also omits Associated Data (AAD) binding the ciphertext to the Redis key / `session_id`, meaning an attacker with Redis write access could swap encrypted session blobs between two `kg:sid:*` keys.
- **Remediation:** Derive independent domain-separated `k_enc` and `k_mac` keys (or replace the custom construction with a standard audited AEAD crate such as `chacha20poly1305` / `ring::aead`) and bind `sid` as AAD.

---

#### [HIGH-04] GitHub Storage Backend Exhausts API Rate Limits (`N` Redundant `/commits/{ref}` Calls) & Silently Truncates Large Trees
- **Location:** [`rust/knowgraph-rs/src/storage/github.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/storage/github.rs#L149-L223) (`ensure_tree`), [`rust/knowgraph-rs/src/storage/github.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/storage/github.rs#L236-L271) (`read_bytes`)
- **Evidence:**
  - `read_bytes()` calls `self.ensure_tree().await?` on every call, and `ensure_tree()` unconditionally executes `self.fetch_commit_sha().await?` (a live HTTP GET to `/repos/{owner}/{repo}/commits/{ref}`). During a cold build of 20 graphs + 30 deltas (50 files), `read_bytes_batch` fires **50 redundant `/commits` requests** plus 50 `/git/blobs` requests = **100 API calls**, immediately breaching GitHub's 60 req/hr unauthenticated rate limit.
  - `ensure_tree()` never checks `body.get("truncated").and_then(Value::as_bool)` on the recursive Git Trees response; repositories exceeding GitHub's recursive tree cap silently lose files.
  - `ensure_tree()` hardcodes `mime_type: "application/octet-stream"` (`github.rs:209`) for all blobs, causing false-positive MIME hygiene warnings.
  - `owner`, `repo`, and `git_ref` are interpolated directly into URL paths without percent-encoding.
- **Remediation:** Only call `fetch_commit_sha()` in `list_files()` (or cache the tree by TTL/ETag) and read directly from `tree_cache` in `read_bytes()` when populated; return an explicit error or warning when `truncated == true`; infer MIME from file extension; URL-encode path segments.

---

#### [HIGH-05] MCP Streamable HTTP Transport Lacks Origin Validation (DNS Rebinding), Auth, Rate Limits & CPU Offloading
- **Location:** [`rust/knowgraph-rs/src/mcp/http.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/mcp/http.rs#L27-L73), [`rust/knowgraph-rs/src/mcp/tools.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/mcp/tools.rs#L179-L277)
- **Evidence:** `build_router()` exposes `POST /mcp` with no `Origin` header validation, no optional Bearer token auth, no security headers, no rate limiting, and invokes `handle_jsonrpc_message(&state.store, &raw)` directly on the Tokio async worker thread (where `validate_delta` or 4-hop `get_ego` can block the runtime).
- **Impact:** Per the MCP Streamable HTTP specification, local HTTP MCP servers **must** validate the `Origin` header to prevent DNS rebinding attacks where a malicious webpage exfiltrates local knowledge-graph contents from `http://127.0.0.1:8421/mcp`.
- **Remediation:** Reject requests with a non-localhost `Origin` header (unless explicitly allowlisted), support optional `KNOWGRAPH_MCP_TOKEN` Bearer auth, add security headers, and offload `handle_jsonrpc_message` via `tokio::task::spawn_blocking`.

---

#### [HIGH-06] Browser Local Folder Mode Diverges from Schema v1.1.1 Delta Fold & Lacks Real WASM Integration
- **Location:**
  - [`src/knowgraph_app/static/js/local_fs_adapter.js`](file:///home/antigravity/sadatian/llm-knowgraph/src/knowgraph_app/static/js/local_fs_adapter.js#L234-L290) (`applyDeltaOps`), [`local_fs_adapter.js:364`](file:///home/antigravity/sadatian/llm-knowgraph/src/knowgraph_app/static/js/local_fs_adapter.js#L364)
  - [`rust/knowgraph-core/Cargo.toml`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-core/Cargo.toml#L1-L20)
- **Evidence:**
  - Although Phase 10.3.3 / 11.3 split `rust/knowgraph-core/` as a `cdylib` "WASM-ready core crate", it contains **zero `wasm-bindgen` or `extern "C"` exports** and is never compiled to `wasm32-unknown-unknown`.
  - Instead, `local_fs_adapter.js` re-implements delta folding in a 55-line JS function `applyDeltaOps` that violates Section 6 of Schema v1.1.1 in 7 ways:
    1. Sorts deltas by `filename` only (line 364), ignoring `_delta_meta.created_at`.
    2. Shallow-spreads `update_node` (`{ ...existing.record, ...payload }`), **clobbering** nested `properties` dicts instead of deep-merging.
    3. Does not set-union `aliases`, `tags`, or `xrefs`.
    4. Does not delete optional keys on explicit `null`.
    5. Does not canonicalize symmetric edges (`src < dst`).
    6. Does not emit `delta_collision` conflicts on divergent edits.
    7. Does not populate `_lineage` and computes only circular coordinates.
- **Impact:** Users opening a local folder in the browser silently view corrupted/divergent folded graphs compared to `knowgraph-rs`.
- **Remediation:** Either wire real `wasm-bindgen` exports in `knowgraph-core` and load the `.wasm` bundle in `local_fs_adapter.js`, or bring `applyDeltaOps` into strict parity with `fold.rs` (backed by parity tests against `tests/fixtures/sample_kg`).

---

#### [HIGH-07] `SqliteColdStore` Re-Introduces 256 MiB `mmap_size`, World-Readable `/tmp` Files, Drop-Order Hazard & Retained RAM Duplication
- **Location:**
  - [`rust/knowgraph-rs/src/store/cold_store.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/store/cold_store.rs#L238-L255), [`cold_store.rs:290-310`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/store/cold_store.rs#L290-L310)
  - [`rust/knowgraph-rs/src/store/compiled.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/store/compiled.rs#L194), [`compiled.rs:1352-1378`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/store/compiled.rs#L1352-L1378)
- **Evidence:**
  1. `SqliteColdStore::MMAP_SIZE_BYTES = 268_435_456` (256 MiB) — re-introducing the exact 256 MiB `mmap_size` that Task 7.2.2 reduced to 32 MiB in Python for 512 MiB cloud containers.
  2. `open_temp()` creates `/tmp/knowgraph-cold-store/{safe_prefix}-{pid}-{seq}.sqlite` using default umask (typically `0755`/`0644`), exposing private multi-tenant Google Drive payloads on disk to other local users; and `Drop::drop` removes the `.sqlite`/`.wal`/`.shm` files *before* Rust drops the `conn: Mutex<rusqlite::Connection>` field. Crash/OOM leaves stale `.sqlite` files in `/tmp` forever.
  3. `CompiledSlug` (`compiled.rs:194`) still retains the entire `canonical_state: GraphState` in RAM with all 50,000+ `MaterializedRecord` JSON maps, defeating the RAM savings of offloading `ModeData::records`.
  4. In the default `--no-default-features` build (`Dockerfile.render`), exceeding `cold_store_threshold` falls back to `InMemoryColdStore`, which **increases** heap usage by duplicating serialized JSON strings in a `HashMap<String, Vec<u8>>` while forcing `serde_json::from_str` on every read.
- **Remediation:**
  - Lower `MMAP_SIZE_BYTES` to `33_554_432` (32 MiB), enforce `0700`/`0600` permissions on temp dirs/files, wrap `conn` in `Option<rusqlite::Connection>` and drop it before removing files, and clean stale PID files on startup.
  - Only trigger cold offloading when `sqlite-cold-store` is enabled (never fall back to `InMemoryColdStore` for "offloading"), and offload `canonical_state` payloads as well.

---

#### [HIGH-08] Async Tokio Worker Starvation on Large-Graph Routes & Blocking LocalFS I/O
- **Location:**
  - [`rust/knowgraph-rs/src/api/routes.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/routes.rs#L374-L378) (`get_overview`), [`routes.rs:445,460-464`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/routes.rs#L445-L464) (`get_graph_skeleton`), [`routes.rs:688`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/routes.rs#L688) (`replay_graph`), [`routes.rs:840`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/routes.rs#L840) (`get_graph_deltas`)
  - [`rust/knowgraph-rs/src/store/compiled.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/store/compiled.rs#L160-L188) (`ModeData::get_skeleton`), [`compiled.rs:204-211`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/store/compiled.rs#L204-L211) (`CompiledSlug::processed_deltas`)
  - [`rust/knowgraph-rs/src/storage/local_fs.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/storage/local_fs.rs#L131-L150)
- **Evidence:**
  - Task 7.3.3 explicitly required lazy `"hierarchical"` and `"concentric"` layout computation to be **offloaded via `spawn_blocking`**. `ModeData::get_skeleton()` runs `compute_layout_coords(...)` + JSON parse/hydrate + gzip compression **synchronously on the Tokio worker thread**.
  - `?max_nodes=...&rank=pagerank` on `/overview` and `/skeleton` re-parses the full multi-MB skeleton JSON and runs 20-iteration PageRank synchronously on Tokio workers on every request (with no memoization).
  - `GET /api/v1/graphs/{slug}/deltas` calls `s.processed_deltas(...)`, which **re-runs `fold_graph_with_deltas` from scratch** synchronously on every request.
  - `GET /replay` runs `replay_graph_up_to` synchronously on Tokio workers.
  - `LocalFSBackend::list_files()` and `read_bytes()` invoke blocking `std::fs` directly inside `async fn`.
- **Impact:** On 0.1–1 vCPU cloud containers (Render Free Tier / Cloud Run), a single concurrent large-graph `/skeleton?max_nodes=500&rank=pagerank`, lazy layout, or `/replay` request stalls `/healthz` and all other tenant requests.
- **Remediation:** Offload `get_skeleton` (on cache miss), `project_top_k_skeleton` (and cache top-K results per `(slug, mode, layout, max_nodes, rank)`), `replay_graph_up_to`, `processed_deltas`, and `LocalFSBackend` I/O via `tokio::task::spawn_blocking`.

---

## 4. Medium & Low-Severity Findings

### Medium-Severity Findings

#### [MED-01] No Background Periodic Session / Tenant Idle Reaper in Either Runtime
- **Location:** [`rust/knowgraph-rs/src/main.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/main.rs#L418-L466), [`src/knowgraph_app/api/app.py`](file:///home/antigravity/sadatian/llm-knowgraph/src/knowgraph_app/api/app.py#L454-L500)
- **Evidence:** Both `SessionManager::prune_expired_sessions()` and `TenantManager::reap_idle()` exist, but neither `run_server()` (Rust) nor `lifespan()` (Python) spawns a periodic timer task to invoke them.
- **Impact:** Idle tenants and expired sessions remain pinned in RAM (and `/tmp` disk in Python) indefinitely until another user triggers a session/tenant write.
- **Remediation:** Spawn a lightweight background interval task (e.g., every 60–120s) invoking `session_manager.prune_expired_sessions()` and `tenant_manager.reap_idle()`.

#### [MED-02] Cross-Runtime API Drift & Deprecated Server Still Default in `docker-compose.yml`
- **Location:** [`src/knowgraph_app/api/routes.py`](file:///home/antigravity/sadatian/llm-knowgraph/src/knowgraph_app/api/routes.py#L268-L312), [`docker-compose.yml`](file:///home/antigravity/sadatian/llm-knowgraph/docker-compose.yml#L3-L6)
- **Evidence:** Python's `/api/v1/overview` and `/api/v1/graphs/{slug}/skeleton` do not accept `max_nodes` or `rank` query params (FastAPI silently ignores them), so the frontend's Phase 11 auto-truncation silently fails against Python. Meanwhile `docker-compose.yml` still builds the deprecated Python `Dockerfile` tagged `knowgraph-app:2.0.0`.
- **Remediation:** Switch `docker-compose.yml` to `Dockerfile.render` (`knowgraph-rs:3.0.0`) per Decision `D2`, or add `max_nodes`/`rank` support to Python while it remains active.

#### [MED-03] WebGL Renderer Feature Gaps on Large Graphs (≥ 2,000 Elements)
- **Location:** [`src/knowgraph_app/static/js/canvas_webgl.js`](file:///home/antigravity/sadatian/llm-knowgraph/src/knowgraph_app/static/js/canvas_webgl.js#L1-L400), [`src/knowgraph_app/static/js/canvas.js`](file:///home/antigravity/sadatian/llm-knowgraph/src/knowgraph_app/static/js/canvas.js#L261-L358)
- **Evidence:** While `canvas.js:294-354` wires node click and double-click picking onto the WebGL canvas, WebGL mode omits node labels, edge click picking, 150 ms hover-intent prefetching, and Delta Studio visual preview diff styling (`applyDeltaPreviewDiff` operates exclusively on `cy`).
- **Remediation:** Add a lightweight 2D overlay canvas for top-degree/hovered node labels in WebGL mode, document WebGL limitations in the renderer toggle tooltip, and fall back to Canvas2D (or tint nodes/edges) when Delta Studio preview diff is active.

#### [MED-04] Hardcoded `4096` Page Size in Linux RSS Metric (`metrics.rs`)
- **Location:** [`rust/knowgraph-rs/src/metrics.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/metrics.rs#L173-L187)
- **Evidence:** `rss_pages.saturating_mul(4096)` assumes 4 KiB OS pages. On ARM64 Linux hosts with 16 KiB or 64 KiB page sizes, `process_resident_memory_bytes` underreports actual RSS by 4×–16×.
- **Remediation:** Parse `VmRSS:` (reported directly in KiB) from `/proc/self/status`, avoiding any page-size assumption.

#### [MED-05] CI Workflow Blind Spots & Missing Least-Privilege `permissions:`
- **Location:** [`.github/workflows/ci.yml`](file:///home/antigravity/sadatian/llm-knowgraph/.github/workflows/ci.yml#L1-L140)
- **Evidence:**
  - Never builds or tests `--features sqlite-cold-store` (Phase 11.2) or `wasm32-unknown-unknown` (`knowgraph-core`).
  - Never runs `node --check src/knowgraph_app/static/js/*.js`.
  - Lacks top-level `permissions: contents: read` (and job-level least privilege).
  - Pins all GitHub Actions by mutable major tags (`@v4`, `@v2`, `@v6`) instead of commit SHAs.
- **Remediation:** Add `permissions: contents: read`, add `--features sqlite-cold-store` and `node --check` steps, and pin third-party actions to full commit SHAs.

#### [MED-06] Test Suite Quality Gaps (Vacuous Parity Assertions, Pipe Deadlock Risk & Wall-Clock Flake)
- **Location:** [`tests/test_rust_parity.py`](file:///home/antigravity/sadatian/llm-knowgraph/tests/test_rust_parity.py#L58-L63), [`test_rust_parity.py:186-187,209-210,279-285`](file:///home/antigravity/sadatian/llm-knowgraph/tests/test_rust_parity.py#L186-L285), [`tests/test_ws62_security_posture.py`](file:///home/antigravity/sadatian/llm-knowgraph/tests/test_ws62_security_posture.py#L119-L125)
- **Evidence:**
  1. `test_rust_parity.py:186`: `flt_url = f"/api/v1/graphs/alpha_pipeline/records?mode={mode}&kind=node&type=tool"` uses **nonexistent query params** (`kind` and `type` instead of `record_type` and `node_type`). Both servers silently ignore them and return all records, making the assertion pass vacuously.
  2. `test_rust_parity.py:209`: `if "facets" in py_s and "facets" in rs_s:` is dead code because neither runtime returns `"facets"`.
  3. `test_rust_parity.py:58-63`: Spawns `knowgraph-rs` with `stdout=subprocess.PIPE, stderr=subprocess.PIPE` without draining — the exact 64 KB pipe-buffer deadlock that had to be fixed in `test_benchmarks.py` during Phase 8.
  4. `test_rust_parity.py:279-285`: Only tests `422` for `mode` and `layout`, omitting `actor="evil"`, `hops=99`, `min_confidence=2.0`, `offset=-1`, `limit=9999`, `line_end < line_start`, and `include_record=false`.
  5. `test_ws62_security_posture.py:119-125`: `test_rate_limit_replay_60_per_min` fires 60 sequential `TestClient` requests against a real `time.monotonic()` clock; under CPU contention (>1.0s elapsed), 1 token refills and the 61st request returns `404` instead of `429`.
- **Remediation:** Fix query params to `record_type=node&node_type=tool` and assert filtered `total < unfiltered_total`; switch `Popen` to `DEVNULL` (or temp log file); expand `422` parity cases; inject/freeze monotonic clock in `test_rate_limit_replay_60_per_min`.

#### [MED-07] `.env.example` Drift (10 Phase 8–11 Environment Variables Missing)
- **Location:** [`.env.example`](file:///home/antigravity/sadatian/llm-knowgraph/.env.example#L1-L54), [`rust/knowgraph-rs/src/config.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/config.rs#L46-L87)
- **Evidence:** Missing `KNOWGRAPH_LOG_FORMAT`, `KNOWGRAPH_METRICS_TOKEN`, `KNOWGRAPH_COLD_STORE_THRESHOLD`, `KNOWGRAPH_GITHUB_OWNER`, `KNOWGRAPH_GITHUB_REPO`, `KNOWGRAPH_GITHUB_REF`, `KNOWGRAPH_GITHUB_PREFIX`, `KNOWGRAPH_GITHUB_TOKEN`, `KNOWGRAPH_GITHUB_API_BASE`, `UPSTASH_REDIS_REST_URL`, and `UPSTASH_REDIS_REST_TOKEN`. Header still reads `v2.0`.
- **Remediation:** Sync all 11 variables into `.env.example` and update the header to `v3.0`.

#### [MED-08] `delete_cookie_header` Omits `Secure` Attribute
- **Location:** [`rust/knowgraph-rs/src/api/mod.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/mod.rs#L758-L761)
- **Evidence:** `delete_cookie_header(name, path)` does not accept `secure: bool` and omits `; Secure`, unlike `set_cookie_header`. Strict browsers on HTTPS may ignore a non-`Secure` deletion header for a `Secure` cookie.
- **Remediation:** Pass `cookie_secure_flag(&state.config, &headers)` into `delete_cookie_header` and append `; Secure` when true.

#### [MED-09] `safe_dom.js` Allows String-Valued `on*` Attributes to Fall Through to `setAttribute`
- **Location:** [`src/knowgraph_app/static/js/safe_dom.js`](file:///home/antigravity/sadatian/llm-knowgraph/src/knowgraph_app/static/js/safe_dom.js#L19-L30)
- **Evidence:** `else if (key.startsWith("on") && typeof val === "function")` lets a string-valued `onclick: "..."` fall into `else { node.setAttribute(key, String(val)); }`.
- **Remediation:** Check `if (key.toLowerCase().startsWith("on"))` first, attach via `addEventListener` only if `typeof val === "function"`, and otherwise silently drop it (also block `srcdoc` / `formaction` unless URL-validated).

---

### Low-Severity Findings

#### [LOW-01] Unpinned Mutable Docker Base Image Tags & Unpinned `pip install uv`
- **Location:** [`Dockerfile`](file:///home/antigravity/sadatian/llm-knowgraph/Dockerfile#L4-L28), [`Dockerfile.render`](file:///home/antigravity/sadatian/llm-knowgraph/Dockerfile.render#L4-L26)
- **Evidence:** `rust:1-slim-bookworm`, `gcr.io/distroless/cc-debian12:nonroot`, `python:3.12-slim`, and `pip install --no-cache-dir uv` are unpinned by digest/version.
- **Remediation:** Pin base images by `@sha256:...` digest and pin `uv==<version>` in `Dockerfile`.

#### [LOW-02] `KNOWGRAPH_METRICS_TOKEN` Read via `std::env::var` Per Request
- **Location:** [`rust/knowgraph-rs/src/api/routes.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/routes.rs#L66)
- **Evidence:** `get_metrics` calls `std::env::var("KNOWGRAPH_METRICS_TOKEN")` on every scrape instead of reading from `state.config`.
- **Remediation:** Add `pub metrics_token: Option<String>` to `AppConfig`.

#### [LOW-03] `post_reload` Failure on `default_ctx` Does Not Record `state.build_error`
- **Location:** [`rust/knowgraph-rs/src/api/routes.rs`](file:///home/antigravity/sadatian/llm-knowgraph/rust/knowgraph-rs/src/api/routes.rs#L1264-L1287)
- **Evidence:** On failure, `post_reload` returns `500` without updating `state.build_error` (and on success it doesn't clear a prior `state.build_error`), leaving `/api/v1/health` stale after recovery.
- **Remediation:** Clear `*state.build_error.write() = None` on successful `default_ctx` reload and record `Some(e.0)` on failure.

#### [LOW-04] Frontend Regression Tests Are Regex-Only Static Checks
- **Location:** [`tests/test_phase10_frontend.py`](file:///home/antigravity/sadatian/llm-knowgraph/tests/test_phase10_frontend.py#L1-L94)
- **Evidence:** Verifies HTML/JS contracts solely via string/regex matching (no headless browser or DOM execution test for `safe_dom.js`, `local_fs_adapter.js`, `<dialog>`, or WebGL fallback).
- **Remediation:** Add a lightweight Node/Playwright smoke test exercising `safe_dom.js` XSS vectors and `local_fs_adapter.js` fold parity.

---

## 5. Prioritized Remediation Roadmap

### P0 — Immediate (Block Production / Cloud Multi-Replica Deployments)
1. **Fix `.github/actions/knowgraph-audit/action.yml` shell injection (`CRIT-01`):** Move all `${{ inputs.* }}` and outputs into `env:` blocks.
2. **Fix production cloud manifests & `/metrics` exposure (`CRIT-03`):** Add OAuth env vars + `KNOWGRAPH_METRICS_TOKEN` to `render.yaml` and `deploy/cloud-run.yaml`, and fail-closed on `/metrics` when auth is required and token is unset.
3. **Fix Rust UTF-8 slice panic (`HIGH-02`):** Guard `ts.is_char_boundary(10)` in `rust/knowgraph-core/src/compiler/fold.rs:169`.
4. **Fix rate-limit bypass in both runtimes (`HIGH-01`):** Verify `knowgraph_sid` HMAC before using it as a rate-limit key and stop trusting spoofable `X-Forwarded-For` without `KNOWGRAPH_TRUST_PROXY`.
5. **Fix multi-replica Upstash Redis sessions (`CRIT-02`):** Wire `set_selected_folder` / `set_active_mode` in `auth_routes.rs`, persist PKCE `pending` state in `SessionStore`, and fix cross-replica logout revocation.

### P1 — Short-Term (Before Multi-Tenant / Large-Graph Scale-Up)
6. **Upgrade session envelope crypto (`HIGH-03`):** Separate `k_enc`/`k_mac` (or use `chacha20poly1305`) and bind `sid` as AAD.
7. **Fix GitHub backend N+1 `/commits` calls & truncation (`HIGH-04`):** Cache tree across `read_bytes_batch`, handle `truncated: true`, infer MIME types.
8. **Harden MCP Streamable HTTP (`HIGH-05`):** Add `Origin` allowlist check, optional Bearer auth, and `spawn_blocking`.
9. **Offload CPU-heavy Rust routes (`HIGH-08`):** Wrap lazy layouts, top-K PageRank (with caching), `/replay`, `/deltas`, and `LocalFSBackend` in `spawn_blocking`.
10. **Fix `SqliteColdStore` (`HIGH-07`):** 32 MiB `mmap_size`, `0700`/`0600` temp permissions, close connection before unlink, disable `InMemoryColdStore` fallback on `--no-default-features`, and offload `canonical_state`.
11. **Add periodic session/tenant idle reaper (`MED-01`)** and **fix vacuous parity tests & pipe handling (`MED-06`)**.

### P2 — Hardening & Maintainability
12. **Resolve Local Folder Mode fold divergence (`HIGH-06`):** Wire real `wasm-bindgen` exports in `knowgraph-core` or align JS `applyDeltaOps` with Schema v1.1.1.
13. **Expand CI coverage (`MED-05`):** Add `--features sqlite-cold-store`, `node --check`, `permissions: contents: read`, and SHA-pinned actions.
14. **Align `.env.example`, `docker-compose.yml`, `metrics.rs` RSS (`VmRSS`), `delete_cookie_header` (`Secure`), `safe_dom.js`, and Docker digests (`MED-02`, `MED-04`, `MED-07`, `MED-08`, `MED-09`, `LOW-01–LOW-04`).**
