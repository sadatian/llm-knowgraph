## Summary
<!-- What changed and why? Keep it concise. -->

## Type of Change
- [ ] `feat:` minor feature
- [ ] `fix:` bug fix
- [ ] `perf:` performance improvement
- [ ] `refactor:` / `chore:` / `docs:` / `test:` / `ci:`

## Hard Invariants Checklist
- [ ] 100% read-only against `knowledge-graphs/` (server, MCP, CLI, Browser Local Mode)
- [ ] Zero-CDN CSP preserved (`script-src 'self' 'wasm-unsafe-eval'`; vendored assets under `web/vendor/`)
- [ ] Zero executable `innerHTML` / `outerHTML` / `insertAdjacentHTML` sinks in `web/js/` (use `safe_dom.js`)
- [ ] Schema `v1.2.0` (8 delta ops incl. `update_edge`) and `docs/SKILL.md` preserved
- [ ] Zero `.py` files added anywhere in the repo

## Verification
- [ ] `just check` (or `cargo clippy --workspace --all-targets -- -D warnings` + `node scripts/frontend-smoke.mjs`)
- [ ] `just test` (or targeted `cargo test` for modified crates/features)
- [ ] `just e2e` (if `web/` or WASM changed)
