# `llm-knowgraph` — Pre-Release `v3.0.0` Implementation Plan (Beta → GA)

- **Document Version:** `3.0.0-rc.1` → `3.0.0` (General Availability Release Gate)
- **Date:** 2026-12-28
- **Status:** `[COMPLETED — READY TO TAG v3.0.0]`
- **Inputs:**
  - Master Combined Ledger: [`docs/red-team-remediations-combined.md`](./red-team-remediations-combined.md)
  - Baseline Plans: [`docs/implementation-plan-v2.md`](./implementation-plan-v2.md), [`docs/implementation-plan-v3.md`](./implementation-plan-v3.md)
  - Deferred Heavy Lifts & Low-Priority Roadmap: [`docs/implementation-plan-v4.md`](./implementation-plan-v4.md)

---

## 0. Release Goal, Scope & Hard Invariants

This plan takes `llm-knowgraph` from **v3 Beta** to a production-hardened **`v3.0.0` GA release** by closing all **25** release-blocking and high/medium-priority remediations (`5` Critical, `11` High, `9` Medium) while deferring non-critical heavy lifts (`wasm-bindgen` WASM mode, full WebGL shader/label parity, per-slug `SearchIndex` partitioning, deep `CsrTopology`/`SqliteColdStore` rewiring, and Python HTTP retirement) to [`docs/implementation-plan-v4.md`](./implementation-plan-v4.md).

### Architectural Decisions Locked In for `v3.0.0`
1. **Default Cloud Deployment Mode (`RC-1.3`):** Multi-tenant Google OAuth (`KNOWGRAPH_REQUIRE_AUTH=true` + declared `KNOWGRAPH_GDRIVE_CLIENT_ID`, `KNOWGRAPH_GDRIVE_CLIENT_SECRET`, `KNOWGRAPH_GDRIVE_REDIRECT_URI`, and `KNOWGRAPH_METRICS_TOKEN`, with fail-closed `GET /metrics`). Single-tenant headless mode (`KNOWGRAPH_GDRIVE_TOKEN_JSON` + `KNOWGRAPH_REQUIRE_AUTH=false`) is preserved as a documented commented option.
2. **Python `Dockerfile` Continuity (`RC-2.1`):** Restore `--extra gdrive` in `Dockerfile` for `v3.0.0` so headless Drive auth works without breakage; retire the Python HTTP server and Python `Dockerfile` in `v4.0.0`.
3. **Browser Local Mode Scope (`RC-4.2`):** Seal all 5 HTTP-leaking `api.js` methods so Local Mode never touches `/api/v1/*`, and label it clearly as **Preview / Beta (Pure-JS)**. Full `wasm-bindgen` WASM compilation ships in `v4.0.0`.
4. **Versioning & Release Policy (`RC-5.1`):** Align every manifest, crate, container tag, CLI banner, and launcher script to **`3.0.0`**. Immediately after `v3.0.0` is tagged, the repository switches to **Semantic Versioning 2.0.0 + Conventional Commits 1.0.0** (automated via `release-please` in `v4.0.0`).

### Hard Invariants (Must Not Regress)
- 100% read-only against `knowledge-graphs/` across Rust, Python, MCP, and Local Mode.
- Zero external CDN scripts (`script-src 'self'` CSP, vendored `/static/vendor/`).
- Zero executable `innerHTML` / `outerHTML` / `insertAdjacentHTML` sinks in `static/js/`.
- Zero `ruff` errors, zero `cargo clippy -- -D warnings` (default, `--no-default-features`, and `--features sqlite-cold-store`), 100% passing Python + Rust + strict parity suites.

### Phase Overview

```mermaid
flowchart TD
    RC1["Phase RC-1: Security & Cloud Release Blockers (P0)<br/>REM-001, 002, 003, 006, 007, 008, 010, 022, 023"] --> RC2
    RC2["Phase RC-2: Packaging, Multi-Backend & Startup Reliability (P0/P1)<br/>REM-004, 005, 009, 015, 019"] --> RC3
    RC3["Phase RC-3: Runtime Efficiency & Cold-Store Safety (P1)<br/>REM-011, 012a, 024"] --> RC4
    RC4["Phase RC-4: Frontend-Backend Contracts & Parity (P1/P2)<br/>REM-013, 014a, 017, 026"] --> RC5
    RC5["Phase RC-5: 3.0.0 Versioning Alignment, CI Gates & Env Sync (P1/P2)<br/>REM-020, 021, 025, 027"] --> GA["Tag v3.0.0 GA"]
```

---

## Phase RC-1 — Security & Cloud Release Blockers (`P0`)

### Task `RC-1.1` — Eliminate GitHub Actions Shell Injection (`REM-001`) `[CRITICAL]` `[COMPLETED]`
- **Completion Note:** Moved all `${{ ... }}` interpolations out of every `run:` block into step `env:` mappings in `.github/actions/knowgraph-audit/action.yml:52-121`.
- **Targets:** `.github/actions/knowgraph-audit/action.yml` (lines 54–108)
- **Action:**
  1. Move every `${{ inputs.* }}` and `${{ steps.build.outputs.bin }}` out of inline `bash` `run:` scripts into explicit step `env:` mappings:
     ```yaml
     - name: Run knowgraph audit
       shell: bash
       env:
         AUDIT_BIN: ${{ steps.build.outputs.bin }}
         INPUT_ROOT: ${{ inputs.root }}
         INPUT_MODE: ${{ inputs.mode }}
         INPUT_FORMAT: ${{ inputs.format }}
         INPUT_FAIL_ON: ${{ inputs.fail-on }}
         INPUT_SLUG: ${{ inputs.slug }}
         INPUT_SARIF_FILE: ${{ inputs.sarif-file }}
       run: |
         set -euo pipefail
         args=(audit --ci --root "$INPUT_ROOT" --mode "$INPUT_MODE" --format "$INPUT_FORMAT" --fail-on "$INPUT_FAIL_ON")
         if [[ -n "$INPUT_SLUG" ]]; then
           args+=(--slug "$INPUT_SLUG")
         fi
         if [[ "$INPUT_FORMAT" == "sarif" ]]; then
           "$AUDIT_BIN" "${args[@]}" > "$INPUT_SARIF_FILE"
         else
           "$AUDIT_BIN" "${args[@]}"
         fi
     ```
  2. Apply the same `env:` pattern to the binary-resolution step (`INPUT_BINARY_PATH: ${{ inputs.binary-path }}`).
- **DoD:** Zero `${{ ... }}` occurrences inside any `run:` block in `.github/actions/knowgraph-audit/action.yml`.

---

### Task `RC-1.2` — Fix Multi-Replica Redis Session Persistence, PKCE State & Cross-Replica Logout (`REM-002`) `[CRITICAL]` `[COMPLETED]`
- **Completion Note:** Routed folder/mode mutations through `set_selected_folder`/`set_active_mode` in `rust/knowgraph-rs/src/api/auth_routes.rs:440-490`; persisted encrypted PKCE `PendingOAuthState` in `SessionStore`, added 5s local-cache revalidation TTL, remote fetch-before-delete revocation, and live-state `spawn_persist_session` in `rust/knowgraph-rs/src/auth/session.rs`; verified via multi-replica E2E test in `rust/knowgraph-rs/tests/phase10_e2e_test.rs`.
- **Targets:**
  - `rust/knowgraph-rs/src/api/auth_routes.rs` (lines 440–445, 480–483)
  - `rust/knowgraph-rs/src/auth/session.rs` (lines 67, 252–305, 372–375, 444–466, 504–525)
  - `rust/knowgraph-rs/tests/phase10_e2e_test.rs`
- **Action:**
  1. In `post_gdrive_select_folder` (`auth_routes.rs:440-445`), replace direct `sess.inner.lock().await` mutation with `state.session_manager.set_selected_folder(&sess, safe_folder_id.clone(), folder_name.clone()).await` (ensuring `active_mode = "gdrive"` is persisted via `persist_session`).
  2. In `post_gdrive_use_local` (`auth_routes.rs:480-483`), replace direct `inner.active_mode = "local"` mutation with `state.session_manager.set_active_mode(&sess, "local").await`.
  3. Persist `PendingOAuthState` in `external_store` under key `oauth:{state}` with a `600`-second TTL (encrypted via the session envelope helper) in `create_oauth_transaction()`, and read+delete atomically in `consume_oauth_transaction()` so `/login` on Replica A succeeds on `/callback` at Replica B.
  4. In `delete_session()` (`session.rs:504-525`), if the session is not present in local RAM but `external_store` is configured, load it from Redis before deleting so Google OAuth token revocation still runs.
  5. When `external_store` is configured, attach a short local-cache revalidation TTL (e.g., `5` seconds) on `get_session()` so a logout on Replica B invalidates Replica A promptly rather than lingering for up to 8 hours.
- **DoD:** New multi-replica integration test in `phase10_e2e_test.rs` proves: `/login` on Replica A → `/callback` + `/gdrive/select` on Replica B → `/api/v1/meta` sees selected folder on Replica A → `/logout` on Replica B invalidates session on Replica A and triggers token revocation.

---

### Task `RC-1.3` — Fix Production Cloud Auth Deadlock & Fail-Closed `/metrics` (`REM-003`) `[CRITICAL]` `[COMPLETED]`
- **Completion Note:** Configured multi-tenant OAuth default (`KNOWGRAPH_REQUIRE_AUTH=true`, `KNOWGRAPH_GDRIVE_CLIENT_ID/_SECRET/_REDIRECT_URI`, `KNOWGRAPH_METRICS_TOKEN`, `KNOWGRAPH_TRUST_PROXY=true`) with commented single-tenant option in `render.yaml`, `deploy/cloud-run.yaml`, and `deploy/cloudbuild.yaml`; fail-closed `GET /metrics` (`401`) when `require_auth || headless` and token unset in `rust/knowgraph-rs/src/api/routes.rs:65-95`; tested in `rust/knowgraph-rs/tests/metrics.rs`.
- **Targets:**
  - `render.yaml` (lines 29–42)
  - `deploy/cloud-run.yaml` (lines 47–69)
  - `deploy/cloudbuild.yaml` (lines 41–42)
  - `rust/knowgraph-rs/src/api/routes.rs` (lines 65–85)
  - `rust/knowgraph-rs/tests/metrics.rs`
- **Action:**
  1. Keep `KNOWGRAPH_REQUIRE_AUTH: "true"` as the secure **multi-tenant OAuth default** in `render.yaml`, `deploy/cloud-run.yaml`, and `deploy/cloudbuild.yaml`, and explicitly declare:
     - `KNOWGRAPH_GDRIVE_CLIENT_ID` (`sync: false` / Secret Manager ref)
     - `KNOWGRAPH_GDRIVE_CLIENT_SECRET` (`sync: false` / Secret Manager ref)
     - `KNOWGRAPH_GDRIVE_REDIRECT_URI` (`sync: false` / env placeholder `https://<service-url>/api/v1/auth/gdrive/callback`)
     - `KNOWGRAPH_METRICS_TOKEN` (`generateValue: true` on Render / Secret Manager ref on Cloud Run)
     - Document single-tenant headless (`KNOWGRAPH_GDRIVE_TOKEN_JSON` + `KNOWGRAPH_REQUIRE_AUTH=false`) clearly as a commented alternative.
  2. In `get_metrics` (`routes.rs:65-85`), **fail closed** when `KNOWGRAPH_METRICS_TOKEN` is unset AND `(state.config.require_auth || state.config.headless)` is true — returning `401 Unauthorized` (or `404 Not Found`) instead of serving unauthenticated telemetry to the public internet.
- **DoD:** Cloud manifests pass validation with zero auth deadlocks; unit/integration test verifies `GET /metrics` returns `401` when `require_auth=true` and `KNOWGRAPH_METRICS_TOKEN` is unset, and `200` when valid Bearer token is provided.

---

### Task `RC-1.4` — Guard UTF-8 Char Boundary in `fold.rs::date_from_iso` (`REM-006`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Added `ts.is_char_boundary(10)` guard in `rust/knowgraph-core/src/compiler/fold.rs:167-176` with adversarial multi-byte UTF-8 unit tests in `fold.rs`.
- **Targets:** `rust/knowgraph-core/src/compiler/fold.rs` (lines 167–173)
- **Action:**
  ```rust
  fn date_from_iso(ts: &str) -> String {
      if ts.len() >= 10
          && ts.is_char_boundary(10)
          && ts.as_bytes()[4] == b'-'
          && ts.as_bytes()[7] == b'-'
      {
          ts[..10].to_string()
      } else {
          ts.to_string()
      }
  }
  ```
- **DoD:** Unit test feeds adversarial multi-byte UTF-8 timestamps (e.g., `"aé-b-éé"`, `"2026-01-🔥"`) into `date_from_iso` and `fold_graph_with_deltas` with zero panics.

---

### Task `RC-1.5` — Harden Rate Limiter Keys Against Cookie & `X-Forwarded-For` Spoofing (`REM-007`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Added `trust_proxy` (`KNOWGRAPH_TRUST_PROXY`, default `false`) in `rust/knowgraph-rs/src/config.rs` & `src/knowgraph_app/config.py`; verified signed `knowgraph_sid` via `unsign()` and gated `X-Forwarded-For` on `trust_proxy` in `rust/knowgraph-rs/src/api/mod.rs`, `rust/knowgraph-rs/src/main.rs` (`into_make_service_with_connect_info::<SocketAddr>()`), and `src/knowgraph_app/api/app.py`; tested in Rust & Python security suites.
- **Targets:**
  - `rust/knowgraph-rs/src/config.rs`, `src/knowgraph_app/config.py` (add `trust_proxy: bool`, env `KNOWGRAPH_TRUST_PROXY`, default `false`)
  - `rust/knowgraph-rs/src/api/mod.rs` (lines 340–376), `rust/knowgraph-rs/src/main.rs` (`into_make_service_with_connect_info::<SocketAddr>()`)
  - `src/knowgraph_app/api/app.py` (lines 340–363)
- **Action:**
  1. Before keying a rate-limit bucket on `sid:...`, verify the `knowgraph_sid` cookie HMAC signature via `session_manager.unsign(raw_cookie)`. Discard unsigned/forged cookies and fall back to IP keying.
  2. Only read `X-Forwarded-For` when `KNOWGRAPH_TRUST_PROXY=true` (and set `KNOWGRAPH_TRUST_PROXY=true` in `render.yaml` and `deploy/cloud-run.yaml`, which sit behind managed reverse proxies). Otherwise key on the verified peer `SocketAddr` (`ConnectInfo<SocketAddr>` in Rust, `scope["client"]` in Python).
- **DoD:** Rust & Python security tests confirm sending random forged `Cookie: knowgraph_sid=<rand>` or spoofed `X-Forwarded-For` headers (when `trust_proxy=false`) still hits `429` on the exact same bucket.

---

### Task `RC-1.6` — Domain-Separated Session Crypto Subkeys & `sid` AAD Binding (`REM-008`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Derived `k_cookie`, `k_enc`, and `k_mac` via `derive_subkey()` and bound `ENVELOPE_DOMAIN_TAG || aad_key.len() || aad_key` under `k_mac` in `rust/knowgraph-rs/src/auth/session.rs`; added tamper & cross-key transplant tests in `rust/knowgraph-rs/tests/security_isolation_test.rs`.
- **Targets:** `rust/knowgraph-rs/src/auth/session.rs` (lines 230, 770–826)
- **Action:**
  1. Derive three independent 32-byte subkeys from `master_secret` at `SessionManager` construction:
     ```rust
     fn derive_subkey(master: &[u8], domain: &[u8]) -> [u8; 32] {
         let mut h = Sha256::new();
         h.update(domain);
         h.update(b":");
         h.update(master);
         h.finalize().into()
     }
     // k_cookie = derive_subkey(secret, b"knowgraph:cookie-mac:v1")
     // k_enc    = derive_subkey(secret, b"knowgraph:session-enc:v1")
     // k_mac    = derive_subkey(secret, b"knowgraph:session-mac:v1")
     ```
  2. Update `seal_session_json(k_enc, k_mac, aad_key, plaintext)` and `open_session_json(k_enc, k_mac, aad_key, blob)` to authenticate `domain_tag || aad_key.len() || aad_key || nonce || ciphertext` under `k_mac`, binding each ciphertext strictly to its Redis key (`kg:sid:{sid}` or `kg:oauth:{state}`).
- **DoD:** Unit test confirms tampering with ciphertext OR moving a valid ciphertext blob from `kg:sid:A` to `kg:sid:B` fails authentication.

---

### Task `RC-1.7` — Harden MCP Streamable HTTP Transport (`REM-010`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Added `KNOWGRAPH_MCP_TOKEN` (`mcp_token`) to `rust/knowgraph-rs/src/config.rs`; enforced `Origin` allow-listing, constant-time Bearer auth, `CorsLayer`, `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, and `spawn_blocking` in `rust/knowgraph-rs/src/mcp/http.rs`; tested in `rust/knowgraph-rs/tests/mcp.rs`.
- **Targets:**
  - `rust/knowgraph-rs/src/mcp/http.rs` (lines 27–73)
  - `rust/knowgraph-rs/src/config.rs` (add optional `KNOWGRAPH_MCP_TOKEN`)
  - `rust/knowgraph-rs/tests/mcp.rs`
- **Action:**
  1. Enforce MCP Streamable HTTP `Origin` validation: if an `Origin` header is present, accept only `http://localhost:*`, `http://127.0.0.1:*`, `http://[::1]:*`, or origins explicitly listed in `KNOWGRAPH_CORS_ORIGINS`; otherwise return `403 Forbidden` (defeating DNS rebinding).
  2. If `KNOWGRAPH_MCP_TOKEN` is set, require constant-time `Authorization: Bearer <token>` on `POST /mcp` (returning `401` otherwise).
  3. Mount `CorsLayer` (for configured origins) and baseline security headers (`X-Content-Type-Options: nosniff`, `Cache-Control: no-store`).
  4. Offload `handle_jsonrpc_message` onto `tokio::task::spawn_blocking`.
- **DoD:** Integration tests in `tests/mcp.rs` verify evil `Origin: https://evil.example` → `403`, missing/wrong `KNOWGRAPH_MCP_TOKEN` → `401`, and valid localhost request → `200`.

---

### Task `RC-1.8` — Harden `safe_dom.js` Against String `on*` Attributes & Unsafe URL Sinks (`REM-022`) `[MEDIUM]` `[COMPLETED]`
- **Completion Note:** Blocked string `on*` attributes, `srcdoc`, and unsafe `href`/`src`/`formaction` URLs via `sanitizeUrl` in `src/knowgraph_app/static/js/safe_dom.js`; verified via Node runtime test in `tests/test_phase10_frontend.py`.
- **Targets:** `src/knowgraph_app/static/js/safe_dom.js` (lines 19–30), `tests/test_phase10_frontend.py`
- **Action:**
  ```js
  const lowerKey = key.toLowerCase();
  if (lowerKey.startsWith("on")) {
    if (typeof val === "function") {
      node.addEventListener(lowerKey.slice(2), val);
    }
    // Never fall through to setAttribute for string-valued on* handlers.
    continue;
  }
  if (lowerKey === "srcdoc") continue;
  if (lowerKey === "href" || lowerKey === "src" || lowerKey === "formaction") {
    const safeUrl = sanitizeUrl(val);
    if (safeUrl) node.setAttribute(key, safeUrl);
    continue;
  }
  ```
- **DoD:** `node` script / unit check verifies `el("a", { onclick: "alert(1)", srcdoc: "<script>", formaction: "javascript:alert(1)" })` produces zero dangerous attributes.

---

### Task `RC-1.9` — Include `; Secure` in `delete_cookie_header` on HTTPS (`REM-023`) `[MEDIUM]` `[COMPLETED]`
- **Completion Note:** Updated `delete_cookie_header(name, path, secure)` in `rust/knowgraph-rs/src/api/mod.rs` and all call sites in `rust/knowgraph-rs/src/api/auth_routes.rs`; verified with HTTPS/HTTP unit test.
- **Targets:** `rust/knowgraph-rs/src/api/mod.rs` (lines 758–761), `rust/knowgraph-rs/src/api/auth_routes.rs`
- **Action:** Update `delete_cookie_header(name: &str, path: &str, secure: bool) -> String` to append `; Secure` whenever `secure == true`, and pass `cookie_secure_flag(&state.config, &headers)` at every call site.
- **DoD:** Unit test confirms `Set-Cookie` logout deletion header includes `; Secure` when `KNOWGRAPH_COOKIE_SECURE=true` or `X-Forwarded-Proto: https`.

---

## Phase RC-2 — Packaging, Multi-Backend & Startup Reliability (`P0/P1`)

### Task `RC-2.1` — Restore `--extra gdrive` in Python `Dockerfile` (`REM-004`) `[CRITICAL]` `[COMPLETED]`
- **Completion Note:** Restored `--extra gdrive` in both `uv sync` layers of `Dockerfile:24-29` for `v3.0.0` headless Drive continuity.
- **Targets:** `Dockerfile` (lines 24–25)
- **Action:** Change `RUN uv sync --frozen --no-dev` to `RUN uv sync --frozen --no-dev --extra gdrive` and update the inline comment to clarify that headless server-wide Drive auth (`KNOWGRAPH_GDRIVE_TOKEN_JSON`, service accounts, Cloud ADC) requires `google-auth` / `googleapiclient` until the Python server is retired in `v4.0.0`.
- **DoD:** Python Docker container imports `google.auth` and `googleapiclient.discovery` cleanly.

---

### Task `RC-2.2` — Fix Windows Install by Guarding `uvloop` Marker (`REM-005`) `[CRITICAL]` `[COMPLETED]`
- **Completion Note:** Added `; sys_platform != 'win32'` marker to `uvloop` in `pyproject.toml:16` and updated `uv.lock` (`uv lock --check` passes).
- **Targets:** `pyproject.toml` (line 16), `uv.lock`
- **Action:** Change `"uvloop>=0.21.0",` to `"uvloop>=0.21.0; sys_platform != 'win32'",` and refresh `uv.lock` via `uv lock`.
- **DoD:** `uv lock --check` passes and `uv.lock` includes platform marker `sys_platform != 'win32'` on `uvloop`.

---

### Task `RC-2.3` — Fix GitHub Backend N+1 `/commits` Calls, Truncation & MIME Types (`REM-009`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Reused `tree_cache` in `read_bytes()`, rejected `truncated: true` trees, inferred extension-based MIME types, and percent-encoded URL path segments in `rust/knowgraph-rs/src/storage/github.rs`; verified 1-call `/commits` guard and truncation rejection in `rust/knowgraph-rs/tests/phase10_e2e_test.rs`.
- **Targets:** `rust/knowgraph-rs/src/storage/github.rs` (lines 149–271), `rust/knowgraph-rs/tests/phase10_e2e_test.rs`
- **Action:**
  1. In `read_bytes()`, read directly from `self.tree_cache` when already populated (calling `ensure_tree()` only if `tree_cache` is empty); reserve `fetch_commit_sha()` refresh for `list_files()`.
  2. Check `body.get("truncated").and_then(Value::as_bool) == Some(true)` in `ensure_tree()` and return an explicit `StorageError` (or loud warning + diagnostic) instead of silently dropping files.
  3. Infer `mime_type` from extension (`.jsonl` → `application/x-ndjson`, `.json` → `application/json`, `.md` → `text/markdown`, fallback `application/octet-stream`).
  4. Percent-encode `owner`, `repo`, and `git_ref` path segments before interpolating into GitHub API URLs.
- **DoD:** Mock-HTTP test in `phase10_e2e_test.rs` asserts a multi-file cold build issues **exactly 1** `/commits/{ref}` request (not $N+1$) and rejects `truncated: true` tree payloads cleanly.

---

### Task `RC-2.4` — Fix Rust `KNOWGRAPH_LAZY_BUILD=true` + Cloud ADC Startup Fallback (`REM-015`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Wrapped `TenantManager.default_context` in `ArcSwapOption<TenantContext>` (`rust/knowgraph-rs/src/auth/tenant.rs`) and added `adc_only` fallback in `run_lazy_initial_build()` (`rust/knowgraph-rs/src/api/mod.rs`); verified `/readyz` → `200` + `status == "auth_required"` in `rust/knowgraph-rs/tests/phase10_e2e_test.rs`.
- **Targets:** `rust/knowgraph-rs/src/api/mod.rs` (lines 159–220), `rust/knowgraph-rs/src/main.rs` (lines 423–443)
- **Action:** Wrap `default_context` in `ArcSwapOption<CompiledStore>` (or check `adc_only` in the background warmup task): when `adc_only && cfg.lazy_build` fails because Cloud ADC credentials are absent, store `None` into `default_context`, leave `build_error = None`, and flip `ready = true` so `/readyz` returns `200` and `/api/v1/health` reports `status = "auth_required"` (matching Python `app.py:411-418`).
- **DoD:** Rust unit/integration test verifies `KNOWGRAPH_BACKEND=gdrive` + `KNOWGRAPH_HEADLESS=true` + `KNOWGRAPH_LAZY_BUILD=true` without credentials transitions cleanly to `/readyz` → `200` and `status == "auth_required"`.

---

### Task `RC-2.5` — Spawn Periodic Background Session & Idle Tenant Reaper (`REM-019`) `[MEDIUM]` `[COMPLETED]`
- **Completion Note:** Added 60s background session & idle tenant reaper wired to graceful shutdown in `rust/knowgraph-rs/src/main.rs` and `src/knowgraph_app/api/app.py` (with `prune_expired()` in `src/knowgraph_app/auth/session.py`).
- **Targets:** `rust/knowgraph-rs/src/main.rs` (lines 418–466), `src/knowgraph_app/api/app.py` (lines 454–500)
- **Action:**
  1. In Rust `run_server()`, spawn a background Tokio task ticking every `60s` (`tokio::time::interval`) calling `state.session_manager.prune_expired_sessions().await` and `state.tenant_manager.reap_idle().await`, wired to the graceful shutdown signal.
  2. In Python `lifespan()`, spawn a matching `asyncio.create_task` loop ticking every `60s` calling `session_manager.prune_expired()` and `tenant_manager.reap_idle()`, cancelled cleanly in `finally:`.
- **DoD:** Both runtimes cancel the reaper cleanly on shutdown with zero task leaks in tests.

---

## Phase RC-3 — Runtime Efficiency & Cold-Store Safety (`P1`)

### Task `RC-3.1` — Offload Blocking Rust Routes & `LocalFSBackend` I/O to `spawn_blocking` (`REM-011`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Offloaded `LocalFSBackend::list_files`/`read_bytes` (`rust/knowgraph-rs/src/storage/local_fs.rs`), added `try_get_cached_skeleton` fast path + bounded `top_k_cache` (`rust/knowgraph-rs/src/store/compiled.rs`), and offloaded overview top-K, skeleton lazy layout/top-K, replay, and deltas to `spawn_blocking` (`rust/knowgraph-rs/src/api/routes.rs`).
- **Targets:**
  - `rust/knowgraph-rs/src/api/routes.rs` (lines 374–378, 445, 460–464, 688, 840)
  - `rust/knowgraph-rs/src/store/compiled.rs` (lines 160–188, 204–211)
  - `rust/knowgraph-rs/src/storage/local_fs.rs` (lines 131–150)
- **Action:**
  1. Split `ModeData::get_skeleton()` into a lock-free/read-locked cache hit fast path (`try_get_cached_skeleton`) and a `tokio::task::spawn_blocking` miss path that computes layout + hydration + gzip compression off Tokio workers.
  2. Offload `project_top_k_skeleton` (with a small bounded LRU cache keyed by `(slug, mode, layout, max_nodes, rank)`), `replay_graph_up_to`, and `processed_deltas` via `spawn_blocking`.
  3. Wrap blocking `std::fs` traversal/reads in `LocalFSBackend::list_files()` and `read_bytes()` with `tokio::task::spawn_blocking`.
- **DoD:** Zero synchronous layout/PageRank/fold/filesystem calls remain on Tokio worker threads in HTTP request handlers; `cargo test --workspace` passes.

---

### Task `RC-3.2` — `SqliteColdStore` Safety & Memory Fixes (`REM-012a`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Lowered `PRAGMA mmap_size` to 32 MiB (`33_554_432`) in `rust/knowgraph-rs/src/store/cold_store.rs` and `src/knowgraph_app/compiler/sqlite_store.py`; enforced `0700`/`0600` Unix perms, stale PID cleanup, and drop-before-unlink `Mutex<Option<Connection>>` in `cold_store.rs`; disabled `InMemoryColdStore` fallback on `--no-default-features` and set `csr_topology = None` in `rust/knowgraph-rs/src/store/compiled.rs`.
- **Targets:**
  - `rust/knowgraph-rs/src/store/cold_store.rs` (lines 238–255, 290–310)
  - `rust/knowgraph-rs/src/store/compiled.rs` (lines 126, 1350–1378)
  - `src/knowgraph_app/compiler/sqlite_store.py` (line 16)
- **Action:**
  1. Lower `PRAGMA mmap_size` from `268_435_456` (256 MiB) to `33_554_432` (32 MiB) in both `rust/knowgraph-rs/src/store/cold_store.rs:254,309` and `src/knowgraph_app/compiler/sqlite_store.py:16`.
  2. Enforce `0700` directory permissions on `/tmp/knowgraph-cold-store` and `0600` file permissions on `.sqlite` files on Unix (`std::os::unix::fs::PermissionsExt`).
  3. Wrap `conn` in `Option<rusqlite::Connection>` inside `Mutex` so `Drop::drop` explicitly drops the SQLite connection **before** calling `remove_file` on `.sqlite` / `.sqlite-wal` / `.sqlite-shm`. Add startup cleanup of stale PID files in `/tmp/knowgraph-cold-store`.
  4. When `--no-default-features` (no `sqlite-cold-store`) is active, do **not** fall back to `InMemoryColdStore` above `cold_store_threshold` (preventing heap duplication + per-read JSON reparsing).
  5. Stop building unused `csr_topology` during normal compile (`Option<CsrTopology>` set to `None` until `v4` `WS-4.3` wires it into `analytics.rs`), eliminating dead RAM overhead on every slug.
- **DoD:** `cargo test --features sqlite-cold-store` passes; Unix temp file permissions test asserts `0600`/`0700`; `PRAGMA mmap_size` is `33554432` across both Python and Rust. *(Deep `search_cold_store()`, `canonical_state` offload, and `CsrTopology` analytics rewiring are tracked in `v4` `WS-4.3`.)*

---

### Task `RC-3.3` — Read Linux RSS via `/proc/self/status` (`VmRSS:`) (`REM-024`) `[MEDIUM]` `[COMPLETED]`
- **Completion Note:** Replaced `/proc/self/statm` × 4096 with `parse_proc_status_vm_rss_bytes` parsing `VmRSS:` from `/proc/self/status` in `rust/knowgraph-rs/src/metrics.rs` + unit test.
- **Targets:** `rust/knowgraph-rs/src/metrics.rs` (lines 173–187)
- **Action:** Replace `/proc/self/statm` × hardcoded `4096` with parsing the `VmRSS:` line from `/proc/self/status` (converting KiB × `1024`), eliminating 4×–16× underreporting on 16 KiB / 64 KiB ARM64 kernels.
- **DoD:** Unit test parses sample `/proc/self/status` output and matches expected byte count regardless of host page size.

---

## Phase RC-4 — Frontend-Backend Contracts, Local Mode Guard & Parity (`P1/P2`)

### Task `RC-4.1` — Wire Delta Studio Visual Canvas Diffing End-to-End (`REM-013`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Emitted matching `preview: { added_ids, updated_ids, conflict_ids }` in `rust/knowgraph-core/src/delta_studio.rs` and `src/knowgraph_app/engine/delta_studio.py`; wired `deltaPreviewDiff`, "Preview Diff on Canvas" / "Clear Preview" buttons, and post-render re-application in `src/knowgraph_app/static/js/{state,delta_studio,main}.js`; verified in `tests/test_rust_parity.py`.
- **Targets:**
  - `rust/knowgraph-core/src/delta_studio.rs` (lines 579–604)
  - `src/knowgraph_app/engine/delta_studio.py` (lines 436–468)
  - `src/knowgraph_app/static/js/delta_studio.js` (lines 281–292), `state.js`, `main.js` (lines 398, 423)
- **Action:**
  1. Emit `preview: { added_ids: Vec<String>, updated_ids: Vec<String>, conflict_ids: Vec<String> }` in both Rust `delta_studio.rs` and Python `delta_studio.py` by diffing `before` vs `after` folded states.
  2. Store the active `deltaPreviewDiff` in `appState` (per slug), expose a **"Preview Diff on Canvas"** button in Delta Studio that switches to `graph` view, and re-apply `applyDeltaPreviewDiff(appState.deltaPreviewDiff)` immediately after `renderSubgraph()` completes (with a **"Clear Preview"** pill to reset).
- **DoD:** Parity test asserts both Python and Rust `/api/v1/delta-studio/validate` return matching `preview.{added_ids,updated_ids,conflict_ids}` arrays.

---

### Task `RC-4.2` — Seal Local Mode HTTP Leaks & Label as Preview / Beta (`REM-014a`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Sealed all 5 HTTP-leaking `api.js` methods (`raw`/`reload` wired to `local_fs_adapter.js`; `replay`/`archiveFile`/`validateDeltaDraft` intercepted cleanly with zero HTTP fetch), labeled UI & `README.md` as `Local Folder (Preview — Pure-JS)`, and added Node regression test in `tests/test_phase10_frontend.py`.
- **Targets:**
  - `src/knowgraph_app/static/js/api.js` (lines 166–205)
  - `src/knowgraph_app/static/js/local_fs_adapter.js`
  - `src/knowgraph_app/static/index.html`, `README.md`
- **Action:**
  1. Guard all 5 bypassing methods in `api.js` when `localModeProvider != null`:
     - Wire `api.raw` and `api.reload` directly to `localModeProvider.raw(...)` and `localModeProvider.reload(...)` (re-reading the selected `FileSystemDirectoryHandle`).
     - Intercept `api.replay`, `api.archiveFile`, and `api.validateDeltaDraft` in Local Mode to return a clean, structured client-side notice (`"Requires knowgraph-rs server (WASM support planned in v4)"`) without issuing any `fetch("/api/v1/...")`.
  2. Label Browser Local Mode clearly as **`Local Folder (Preview — Pure-JS)`** in the UI button/banner and `README.md`.
- **DoD:** Static + JS regression test confirms zero `api.*` methods bypass `localModeProvider` when Local Mode is active. *(True `wasm-bindgen` compilation is tracked in `v4` `WS-4.4`.)*

---

### Task `RC-4.3` — Reconcile CLI `validate-delta` & MCP Tool Schemas (`REM-017`) `[HIGH]` `[COMPLETED]`
- **Completion Note:** Added optional positional `file_pos` + `--strict` flag to `ValidateDelta` in `rust/knowgraph-rs/src/main.rs` with integration test in `rust/knowgraph-rs/tests/audit_ci.rs`; aligned `search_kg` & `get_conflicts` docs in `README.md:235-237` with `rust/knowgraph-rs/src/mcp/tools.rs`.
- **Targets:**
  - `rust/knowgraph-rs/src/main.rs` (lines 95–104, 270–378)
  - `README.md` (lines 219, 234, 236, 587)
- **Action:**
  1. In `main.rs` `ValidateDelta` subcommand, accept an optional positional `file: Option<PathBuf>` alongside `--file` / `--delta` and add `--strict` (exit non-zero on warnings as well as errors) so `knowgraph-rs validate-delta ./path/to/delta.jsonl --strict` works out of the box.
  2. Update `README.md:234,236` MCP tool table so `search_kg` documents exact args (`query`, `slug`, `limit`) and `get_conflicts` documents exact arg (`slug`), matching `rust/knowgraph-rs/src/mcp/tools.rs:34-98` verbatim.
- **DoD:** Integration test executes `knowgraph-rs validate-delta <positional> --strict` cleanly and verifies MCP schema alignment.

---

### Task `RC-4.4` — Reconcile Minor Python-vs-Rust API & Header Parity (`REM-026`) `[MEDIUM]` `[COMPLETED]`
- **Completion Note:** Added `422` on `line_end < line_start` in `src/knowgraph_app/api/routes.py`, length caps + `422` on empty `folder_id` in `rust/knowgraph-rs/src/api/auth_routes.rs`, case-insensitive `Bearer` scheme + consistent `Vary: Accept-Encoding` on `?max_nodes=` `304` in `rust/knowgraph-rs/src/api/routes.rs`, and clarified `.gz` AOT + dynamic Brotli in `.env.example` & `README.md`.
- **Targets:**
  - `src/knowgraph_app/api/routes.py` (line 534)
  - `rust/knowgraph-rs/src/api/auth_routes.rs` (lines 320–407)
  - `rust/knowgraph-rs/src/api/routes.rs` (lines 372–378, 458–464, 1189–1190)
  - `.env.example` (line 12), `README.md` (lines 358, 386)
- **Action:**
  1. In Python `routes.py:534`, return `422` when `line_end < line_start` (matching Rust).
  2. In Rust `auth_routes.rs`, enforce length caps (`q <= 120`, `page_token <= 512`, `folder_name <= 256`) and return `422` on empty `folder_id` (matching Python).
  3. In Rust `routes.rs:1189`, match `Authorization` scheme case-insensitively (`scheme.eq_ignore_ascii_case("bearer")`).
  4. In Rust `routes.rs:372-378,458-464`, emit consistent `Vary: Accept-Encoding` on both `304` and `200` for `?max_nodes=` responses.
  5. Clarify in `.env.example` and `README.md` that Rust precompresses `.gz` AOT and serves dynamic Brotli via `tower-http`.
- **DoD:** Parity test verifies matching status codes and headers across both runtimes.

---

## Phase RC-5 — Project-Wide `3.0.0` Versioning Alignment, Conventional Versioning Policy, CI & Env Sync (`P1/P2`)

### Task `RC-5.1` — Project-Wide `3.0.0` Versioning Alignment & Post-`3.0.0` Conventional Versioning Policy (`REM-027`) `[MEDIUM — RELEASE GATE]` `[COMPLETED]`
- **Completion Note:** Unified `[workspace.package] version = "3.0.0"` in `rust/Cargo.toml`, `version.workspace = true` in `knowgraph-core` & `knowgraph-rs`, `env!("CARGO_PKG_VERSION")` in `lib.rs`, `COMPILER_VERSION` in `src/knowgraph_app/api/routes.py:184,220`, `cli.py`, `docker-compose.yml`, `.env.example`, launcher scripts, `README.md` Versioning & Release Policy, and `tests/test_version_alignment.py`.

#### A. Complete Repository Version Alignment Map (`→ 3.0.0`)

| File | Current Value | Target Value (`v3.0.0` GA) |
| :--- | :--- | :--- |
| `rust/Cargo.toml` | *(no `[workspace.package]`)* | `[workspace.package] version = "3.0.0"` |
| `rust/knowgraph-core/Cargo.toml:3` | `version = "0.1.0"` | `version.workspace = true` |
| `rust/knowgraph-rs/Cargo.toml:3` | `version = "3.0.0"` | `version.workspace = true` |
| `rust/knowgraph-core/src/lib.rs:14-17` | `COMPILER_VERSION = "3.0.0"` (hardcoded) | `pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");` |
| `rust/knowgraph-rs/src/lib.rs:17` | `VERSION = "3.0.0"` (hardcoded) | `pub const VERSION: &str = env!("CARGO_PKG_VERSION");` |
| `pyproject.toml:7` | `version = "3.0.0"` | `version = "3.0.0"` *(verified)* |
| `src/knowgraph_app/__init__.py:3-4` | `__version__ = COMPILER_VERSION = "3.0.0"` | `"3.0.0"` *(verified)* |
| `src/knowgraph_app/api/routes.py:184,220` | `compiler_version: __version__` | `compiler_version: COMPILER_VERSION` |
| `src/knowgraph_app/cli.py:194` | `"knowgraph-app v2.0 ..."` | `f"knowgraph-app v{__version__} ..."` |
| `docker-compose.yml:5-6` | `dockerfile: Dockerfile` / `knowgraph-app:2.0.0` | `dockerfile: Dockerfile.render` / `knowgraph-app:3.0.0` |
| `deploy/cloud-run.yaml:24` | `knowgraph-app:3.0.0` | `knowgraph-app:3.0.0` *(verified)* |
| `.env.example:1` | `# knowgraph-app v2.0 ...` | `# knowgraph-app v3.0.0 ...` |
| `scripts/run-wsl.sh:4` & `scripts/run-windows.ps1:3` | `v2.0` | `v3.0.0` |

#### B. Concrete Versioning Alignment Snippets

```toml
# rust/Cargo.toml
[workspace]
members = ["knowgraph-core", "knowgraph-rs"]
resolver = "2"

[workspace.package]
version = "3.0.0"
edition = "2021"
```

```toml
# rust/knowgraph-core/Cargo.toml & rust/knowgraph-rs/Cargo.toml
[package]
version.workspace = true
edition.workspace = true
```

```rust
// rust/knowgraph-core/src/lib.rs
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

// rust/knowgraph-rs/src/lib.rs
pub use knowgraph_core::COMPILER_VERSION;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
```

```python
# tests/test_version_alignment.py (CI Release Guard)
import re
import tomllib
from pathlib import Path
import knowgraph_app

ROOT = Path(__file__).resolve().parents[1]

def test_project_versions_aligned():
    py_ver = tomllib.loads((ROOT / "pyproject.toml").read_text())["project"]["version"]
    ws_ver = tomllib.loads((ROOT / "rust/Cargo.toml").read_text())["workspace"]["package"]["version"]
    core_pkg = tomllib.loads((ROOT / "rust/knowgraph-core/Cargo.toml").read_text())["package"]
    rs_pkg = tomllib.loads((ROOT / "rust/knowgraph-rs/Cargo.toml").read_text())["package"]

    assert knowgraph_app.__version__ == py_ver == ws_ver
    assert knowgraph_app.COMPILER_VERSION == py_ver
    assert core_pkg["version"] == {"workspace": True}
    assert rs_pkg["version"] == {"workspace": True}

    for path in (ROOT / "docker-compose.yml", ROOT / "deploy/cloud-run.yaml"):
        assert f"knowgraph-app:{py_ver}" in path.read_text(), f"Version drift in {path}"
    assert not re.search(r"\bv2\.0\b", (ROOT / ".env.example").read_text())
```

#### C. Post-`v3.0.0` Conventional Versioning Policy (Effective Immediately After `v3.0.0` Tag)

Add a **Versioning & Release Policy** section to `README.md` (and `CONTRIBUTING.md` if added):
- **Standard:** Strict **Semantic Versioning 2.0.0** (`MAJOR.MINOR.PATCH`) driven by **Conventional Commits 1.0.0**:
  - `fix:` / `perf:` / `security:` → **PATCH** (`3.0.1`, `3.0.2`, ...) — backward-compatible bug, security, or performance fixes.
  - `feat:` → **MINOR** (`3.1.0`, `3.2.0`, ...) — backward-compatible new endpoints, CLI flags, storage backends, or UI features.
  - `feat!:` / `fix!:` / `BREAKING CHANGE:` footer → **MAJOR** (`4.0.0`) — breaking API/CLI/config changes (e.g., retiring Python HTTP server or moving static directory in `v4.0.0`).
  - Pre-releases use SemVer suffixes: `3.1.0-rc.1`, `4.0.0-alpha.1`.
  - Git tags follow `vMAJOR.MINOR.PATCH` (e.g., `v3.0.0`), and `tests/test_version_alignment.py` enforces lockstep synchronization across `rust/Cargo.toml`, `pyproject.toml`, `src/knowgraph_app/__init__.py`, `docker-compose.yml`, and `deploy/cloud-run.yaml`.
  - Automated release PRs and `CHANGELOG.md` generation via `release-please` + `commitlint` CI are scheduled in [`docs/implementation-plan-v4.md`](./implementation-plan-v4.md) (`WS-4.1`).

- **DoD:** `pytest tests/test_version_alignment.py` passes with every manifest aligned to `3.0.0`, and the post-`3.0.0` SemVer + Conventional Commits policy is documented in `README.md`.

---

### Task `RC-5.2` — Sync `.env.example` & `README.md` Environment Variables (`REM-025`) `[MEDIUM]` `[COMPLETED]`
- **Completion Note:** Synced all 13 missing/new `KNOWGRAPH_*` & `UPSTASH_*` env vars, `KNOWGRAPH_BACKEND=local|gdrive|github`, and `KNOWGRAPH_LOG_FORMAT` default across `.env.example` and `README.md`; verified automatically by `tests/test_version_alignment.py::test_env_vars_synced_in_env_example_and_readme`.
- **Targets:** `.env.example`, `README.md` (lines 344–380, 513–524)
- **Action:**
  1. Add all **13** missing/new env vars to `.env.example` (grouped by section):
     - Observability & Security: `KNOWGRAPH_LOG_FORMAT`, `KNOWGRAPH_METRICS_TOKEN`, `KNOWGRAPH_TRUST_PROXY`, `KNOWGRAPH_MCP_TOKEN`
     - Scale & Cold Store: `KNOWGRAPH_COLD_STORE_THRESHOLD`
     - GitHub Backend: `KNOWGRAPH_GITHUB_OWNER`, `KNOWGRAPH_GITHUB_REPO`, `KNOWGRAPH_GITHUB_REF`, `KNOWGRAPH_GITHUB_PREFIX`, `KNOWGRAPH_GITHUB_TOKEN`, `KNOWGRAPH_GITHUB_API_BASE`
     - Multi-Replica Sessions: `UPSTASH_REDIS_REST_URL`, `UPSTASH_REDIS_REST_TOKEN`
  2. Update `KNOWGRAPH_BACKEND` allowed values to `local | gdrive | github` in both `.env.example` and `README.md` main table, fix `KNOWGRAPH_LOG_FORMAT` default (`json` when headless, `pretty` locally), and document all 6 `KNOWGRAPH_GITHUB_*` vars in `README.md`.
- **DoD:** Automated check confirms 100% of `KNOWGRAPH_*` / `UPSTASH_*` env vars read in `config.rs` and `config.py` appear in both `.env.example` and `README.md`.

---

### Task `RC-5.3` — Fix Vacuous Parity Test, Pipe Deadlock & Flaky Rate-Limit Test (`REM-020`) `[MEDIUM]` `[COMPLETED]`
- **Completion Note:** Fixed `tests/test_rust_parity.py` (DEVNULL + temp stderr file, `?record_type=node&node_type=tool` filter assertion, Delta Studio preview parity, expanded 422 & OAuth login/callback parity) and froze `time.monotonic` in `tests/test_ws62_security_posture.py::test_rate_limit_replay_60_per_min`.
- **Targets:** `tests/test_rust_parity.py` (lines 58–63, 186–187, 209–210, 279–306), `tests/test_ws62_security_posture.py` (lines 119–125)
- **Action:**
  1. Fix `test_rust_parity.py:186` from `?kind=node&type=tool` to `?record_type=node&node_type=tool` and explicitly assert `0 < py_flt["total"] < py_all["total"]` and `py_flt["total"] == rs_flt["total"]`.
  2. Replace `stdout=subprocess.PIPE, stderr=subprocess.PIPE` in `test_rust_parity.py:58-63` with `subprocess.DEVNULL` (or temp log file) to eliminate 64 KB pipe-buffer deadlocks.
  3. Remove dead `"facets"` check (`L209`), add `422` parity assertions (`actor="evil"`, `hops=99`, `min_confidence=2.0`, `offset=-1`, `line_end < line_start`, `include_record=false`), and add parity checks for `/api/v1/auth/gdrive/login` + `/callback`.
  4. Freeze/inject monotonic clock in `test_ws62_security_posture.py:119-125` (`test_rate_limit_replay_60_per_min`) so it never flakes under CI CPU load.
- **DoD:** `KNOWGRAPH_REQUIRE_RUST_PARITY=1 pytest -m "not benchmark"` passes deterministically with real filter assertions.

---

### Task `RC-5.4` — Harden GitHub Actions CI Coverage & Least-Privilege Permissions (`REM-021`) `[MEDIUM]` `[COMPLETED]`
- **Completion Note:** Added top-level `permissions: contents: read`, `node --check src/knowgraph_app/static/js/*.js`, `--features sqlite-cold-store` clippy/test, and immutable commit SHA pinning across `.github/workflows/ci.yml` and `.github/actions/knowgraph-audit/action.yml`.
- **Targets:** `.github/workflows/ci.yml` (lines 1–140)
- **Action:**
  1. Add top-level `permissions: contents: read` (and job-level permissions only where needed).
  2. Add `node --check src/knowgraph_app/static/js/*.js` to the `lint` job.
  3. Add `cargo clippy --features sqlite-cold-store --all-targets -- -D warnings` and `cargo test --features sqlite-cold-store` to the Rust CI job.
  4. Pin all third-party actions (`actions/checkout`, `astral-sh/setup-uv`, `Swatinem/rust-cache`, `docker/setup-buildx-action`, `docker/build-push-action`, `github/codeql-action/upload-sarif`, etc.) to immutable full commit SHAs with trailing `# vX.Y.Z` comments.
- **DoD:** CI workflow validates cleanly, executes all feature sets including `sqlite-cold-store` and `node --check`, and enforces least-privilege permissions.

---

## Final `v3.0.0` GA Release Gate Verification Checklist

Run all commands below before tagging `v3.0.0`:

```bash
# 1. CodeGraph & static hygiene
export PATH="$HOME/.local/bin:$PATH"
codegraph sync && codegraph cycles
uv run --extra dev ruff check src tests
node --check src/knowgraph_app/static/js/*.js

# 2. Rust workspace — all 3 feature matrices
(cd rust && cargo clippy --workspace --all-targets -- -D warnings)
(cd rust && cargo clippy -p knowgraph-rs --no-default-features --all-targets -- -D warnings)
(cd rust && cargo clippy -p knowgraph-rs --features sqlite-cold-store --all-targets -- -D warnings)
(cd rust && cargo test --workspace)
(cd rust && cargo test -p knowgraph-rs --no-default-features)
(cd rust && cargo test -p knowgraph-rs --features sqlite-cold-store)

# 3. Python + strict Rust parity + version alignment
uv lock --check
KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run --extra dev --extra gdrive python -m pytest -m "not benchmark" -v
uv run --extra dev python -m pytest tests/test_version_alignment.py -v

# 4. Security & container smoke checks
rg -n '\$\{\{' .github/actions/knowgraph-audit/action.yml  # Must NOT appear inside run: blocks
docker build -f Dockerfile.render -t knowgraph-app:3.0.0 .
```
