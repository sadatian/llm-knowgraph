# Repository Guidelines for AI Coding & Review Agents

`llm-knowgraph` is a pure-Rust + static `web/` read-only knowledge graph explorer, hygiene auditor, MCP server, and Delta Draft Studio.

## Architecture
- `rust/knowgraph-core/` — pure-Rust, WASM-ready compiler pipeline (`models`, `compiler/*`, `delta_studio`, `wasm`). Zero network/async runtime deps.
- `rust/knowgraph-rs/` — Axum HTTP/MCP/CLI server (`api/`, `auth/`, `cli/`, `engine/`, `mcp/`, `storage/`, `store/`).
- `web/` — zero-build, zero-CDN static ES modules (`web/js/`), vendored dependencies (`web/vendor/` including `knowgraph_core_bg.wasm`), and `web/css/styles.css`.
- `tests/fixtures/sample_kg/` — canonical fixture; `tests/e2e/run.mjs` — zero-dependency headless Chromium CDP E2E suite.

## Hard Invariants (Block PRs That Violate Any)
1. **Strictly read-only** against `knowledge-graphs/` across HTTP server, MCP, CLI, and Browser Local Mode (`mode: "read"`, never `"readwrite"`).
2. **Zero-CDN CSP:** `script-src 'self' 'wasm-unsafe-eval';` (no JS `'unsafe-eval'`, no external `<script>`/`<link>` tags). Vendor browser assets in `web/vendor/` with SHA-384 hashes in `web/vendor/VENDOR_VERSIONS.md`.
3. **Zero HTML XSS sinks:** Never introduce executable `innerHTML`, `outerHTML`, or `insertAdjacentHTML` in `web/js/`. Use `el()` and `replaceChildrenSafe()` from `web/js/safe_dom.js`.
4. **Schema `v1.2.0`:** Preserve all 8 delta ops (including `update_edge`) and alignment with `docs/SKILL.md`.
5. **Pure Rust + static web:** Zero `.py` files anywhere in the repository.
6. **Conventional Commits:** PR titles must follow Conventional Commits (`feat:`, `fix:`, `perf:`, `docs:`, `chore:`, `refactor:`, `test:`, `ci:`) for `commitlint` and `release-please`.
7. **Lockstep versioning:** Keep `rust/Cargo.toml`, `docker-compose.yml`, and `deploy/cloud-run.yaml` version markers intact (`# x-release-please-version`).
8. **Workstream-to-release alignment:** Tie Workstream IDs directly to their target SemVer release version (e.g., `WS-4.4` → `v4.4.0`, `WS-4.3.2` → `v4.3.2`, `WS-5.0` → `v5.0.0`).

## Review Focus Areas
- Auth/security: fail-closed `/metrics` token, constant-time token comparisons, CSRF/Origin checks, path traversal guards on `/raw` & `/archive`.
- Cold-store parity: any code touching `CompiledStore` or `ModeData` must work when `cold_store.is_some()` (where `incident_edges` and `canonical_state` are offloaded — use `CsrTopology`, `resolve_record_map()`, and `resolve_canonical_state()`).
- CodeGraph: prefer `codegraph impact <symbol>` and `codegraph sync` when navigating/editing (`.codegraph/` stays local-only).

## Verification Commands
```bash
just check      # clippy -D warnings + node --check + frontend-smoke.mjs
just test       # workspace, --no-default-features, sqlite-cold-store, wasm
just e2e        # headless Chromium E2E with --require-wasm
```
