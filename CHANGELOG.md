# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Release notes are managed by [release-please](https://github.com/googleapis/release-please).

## [4.0.0] - 2026-12-28

### ⚠ BREAKING CHANGES

- **Rust-only consolidation:** remove Python runtime, move static UI to top-level `web/`, and consolidate server/CLI/MCP/audit execution on Rust (`WS-4.1`) ([`2b81a16`](../../commit/2b81a16))

### Features

- **schema:** align Rust, Local Mode, and `SKILL.md` to Schema `v1.2.0` (8 delta ops including `update_edge`) ([`da78640`](../../commit/da78640))
- **audit:** add `docs/SKILL.md` and align hygiene auditors ([`9c981df`](../../commit/9c981df))

### Bug Fixes

- **ci:** fix `session.rs` clippy warning, waive `orjson` pip-audit (prior to Python removal), and prioritize Python removal in v4 plan ([`31a5ae7`](../../commit/31a5ae7))

### Code Refactoring

- erase remaining Python residue and dead Python-era constraints ([`af6ebe9`](../../commit/af6ebe9))

### Documentation

- update living docs to reference Schema `v1.2.0` and 8 delta ops ([`ded40fc`](../../commit/ded40fc))

### Maintenance

- align workspace and deploy version metadata to `4.0.0` and fix README image size ([`e447f40`](../../commit/e447f40))
- align HTTP `User-Agent` with `CARGO_PKG_VERSION` and clean README drift ([`263245b`](../../commit/263245b))

## [3.0.0] - 2026-12-28

### Features

- **phase11:** large-graph auto-scaling, SQLite cold store, workspace split (`knowgraph-core` / `knowgraph-rs`), and E2E suite ([`09ae06a`](../../commit/09ae06a))
- **phase10:** 100% XSS `safe_dom` migration, Cytoscape diff styles, and GitHub/Redis runtime wiring ([`0e319f5`](../../commit/0e319f5))
- **phase10:** cold store CSR, WebGL renderer, WASM core scaffold, FS adapter, and safe DOM migration ([`309ab86`](../../commit/309ab86))
- **phase10:** top-K projection, Redis session store, GitHub backend, accessibility, and safe DOM foundation ([`9dbc273`](../../commit/9dbc273))
- **phase9:** read-only MCP server, CI audit SARIF gate, and GitHub Action ([`3eadd93`](../../commit/3eadd93))
- **phase8:** Rust CLI parity, structured logging, metrics, and cloud unification ([`2a21527`](../../commit/2a21527))
- **phase6:** security hardening, input parity, vendoring, and CI gates ([`62ddc05`](../../commit/62ddc05))
- add Rust pico runtime (`knowgraph-rs`), parity tests, and deployment docs ([`3ee0931`](../../commit/3ee0931))
- add GUI Google Drive OAuth login, directory picker, and multi-user cache isolation ([`df80dd5`](../../commit/df80dd5))

### Performance Improvements

- **phase7:** RAM, caching, Barnes-Hut layout, HTTP `304` short-circuit, and frontend optimizations ([`f79789f`](../../commit/f79789f))

### Bug Fixes

- **phase5:** hardening, auth lifecycle, warmup, and hygiene ([`b38975b`](../../commit/b38975b))

### Documentation

- move v2/v3 plans to `docs/`, add red team audits and v3-prerelease/v4 roadmaps ([`3d579d1`](../../commit/3d579d1))

### Maintenance

- prepare `v3.0.0` GA (RC-1 through RC-5) ([`4f3b535`](../../commit/4f3b535))
- ignore `rust/*/target/` and `rust/knowgraph-core/Cargo.lock` ([`9b46d2f`](../../commit/9b46d2f))
