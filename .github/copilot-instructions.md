# Repository Guidelines for AI Coding & Review Agents

**KnowGraph** (`llm-knowgraph` v5.0.0) is a pure-Rust + static `web/` read-only scientific knowledge graph observatory, diagnostics auditor, and MCP server.

## Architecture
- `rust/knowgraph-core/` — pure-Rust, WASM-ready high-performance engine (`schema`, `arena` LZ4 `PropertySlab`, `graph` SoA + `DualCsr`, `ingest/` with read-only legacy delta compatibility, `science`, `layout`, `diagnostics`, `search` BM25F, `binary` `KGB1`, `projection`, `workspace`, `wasm`). Zero network/async runtime deps.
- `rust/knowgraph-rs/` — Axum HTTP/MCP/CLI server (`api/`, `auth/` with ChaCha20-Poly1305 AEAD session envelopes, `cli/`, `engine/`, `mcp/` with 7 read-only tools, `storage/`, `store/workspace_store`).
- `web/` — zero-build, zero-CDN static ES modules (`web/js/`), GPU-instanced WebGL2 SDF renderer (`renderer_webgl2.js`) with Canvas2D fallback (`renderer_2d.js`), vendored WASM (`web/vendor/knowgraph_core_bg.wasm` loaded inside `graph_worker.js`), and `web/styles.css`.
- `tests/fixtures/sample_kg/` — canonical fixture (including legacy `deltas/` for read-only ingest verification); `tests/e2e/run.mjs` — zero-dependency headless Chromium CDP E2E suite.

## Hard Invariants (Block PRs That Violate Any)
1. **Strictly read-only** against `knowledge-graphs/` across HTTP server, MCP, CLI, and Browser Local Mode (`mode: "read"`, never `"readwrite"`).
2. **Zero-CDN CSP:** `script-src 'self' 'wasm-unsafe-eval'; worker-src 'self';` (no JS `'unsafe-eval'`, no external `<script>`/`<link>` tags). Vendor browser assets in `web/vendor/` with SHA-384 hashes in `web/vendor/VENDOR_VERSIONS.md`.
3. **Zero HTML XSS sinks:** Never introduce executable `innerHTML`, `outerHTML`, or `insertAdjacentHTML` in `web/js/`. Use `el()` and `replaceChildrenSafe()` from `web/js/safe_dom.js`.
4. **Schema `v2.0.0`:** Canonical predicate `analogous_to` (accepting legacy `isomorphic_to` on read). Read-only backward compatibility for legacy `deltas/*.jsonl` at ingest time; no runtime Delta Studio or write-back.
5. **Pure Rust + static web:** Zero `.py` files anywhere in the repository.
6. **Conventional Commits:** PR titles must follow Conventional Commits (`feat:`, `fix:`, `perf:`, `docs:`, `chore:`, `refactor:`, `test:`, `ci:`) for `commitlint` and `release-please`.
7. **Lockstep versioning:** Keep `rust/Cargo.toml`, `.release-please-manifest.json`, `docker-compose.yml`, and `deploy/cloud-run.yaml` version markers intact (`# x-release-please-version`).
8. **Workstream-to-release alignment:** Tie Workstream IDs directly to their target SemVer release version (e.g., `WS-5.0` → `v5.0.0`).

## Review Focus Areas
- Auth/security: fail-closed `/metrics` token (exempted from dev Basic gate when bearer token set), constant-time token comparisons, ChaCha20-Poly1305 session AEAD, CSRF/Origin checks, path traversal guards on `/raw` & `/archive`.
- Terminology: **KnowGraph**, workspaces **Graph · Data · Insights**, graph modes **Catalog · Universe · Partition**, **Diagnostics**.
- CodeGraph: prefer `codegraph impact <symbol>` and `codegraph sync` when navigating/editing (`.codegraph/` stays local-only).

## Verification Commands
```bash
just check      # clippy -D warnings (default + no-default-features) + node --check + frontend-smoke.mjs
just test       # workspace, --no-default-features, wasm
just bench      # 10K/30K and 50K/150K --release benchmark
just e2e        # headless Chromium E2E with --require-wasm
```
