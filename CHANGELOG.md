# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Release notes are managed by [release-please](https://github.com/googleapis/release-please).

## [4.5.3](https://github.com/sadatian/llm-knowgraph/compare/v5.0.0...v4.5.3) (2026-12-30)


### ⚠ BREAKING CHANGES

* rebuild KnowGraph v5.0.0 (SoA+LZ4 engine, KGB1 binary, WebGL2 SDF, Graph/Data/Insights) (WS-5.0)

### Features

* **dx:** add RecordExt, CompiledStore facades, and CI supply-chain checks ([b7e382c](https://github.com/sadatian/llm-knowgraph/commit/b7e382c1840bd30555f514c74c56eb229e5ea7f6))
* rebuild KnowGraph v5.0.0 (SoA+LZ4 engine, KGB1 binary, WebGL2 SDF, Graph/Data/Insights) (WS-5.0) ([6f58eb3](https://github.com/sadatian/llm-knowgraph/commit/6f58eb3ffad1cd52bceb5a472d01882f49eef00a))
* **render:** disable auto-deploy and add dev-only password gate ([20acea9](https://github.com/sadatian/llm-knowgraph/commit/20acea9a5a8e89c7a8fb8b20b5d52fcea9a0edaa))
* **sources:** add unified multi-source graph loader (GitHub, Local, ZIP, Files, GDrive) (WS-4.8) ([15d7a94](https://github.com/sadatian/llm-knowgraph/commit/15d7a940107d9fe84ec720c5013d15dda18f66cf))
* **ui:** add responsive mobile drawers and calm live-deltas refresh banner ([dafeba8](https://github.com/sadatian/llm-knowgraph/commit/dafeba8f6cc09f8521afefb90d4d17c37a549443))
* **ui:** complete orientation-aware size-adaptive single-page UI (WS-4.6) ([3cb32bd](https://github.com/sadatian/llm-knowgraph/commit/3cb32bd2852764c7d21732aa2be938754361e7b6))
* **ui:** consolidate delta UI into Delta Studio and add collapsed tab info guides ([4bf4aa3](https://github.com/sadatian/llm-knowgraph/commit/4bf4aa38290dc20c173f22acddbe2790defb1afe))
* **ui:** consolidate navigation into 3 unified workspaces (Graph, Data, Delta Studio) (WS-4.5) ([4832611](https://github.com/sadatian/llm-knowgraph/commit/483261121af7ad43cf3e149b1dc6fcde8f416e32))
* **ui:** display bracketed low-opacity app version next to brand name ([6df2c34](https://github.com/sadatian/llm-knowgraph/commit/6df2c3439a33dce0b09fbf13f5f15d3f5724911c))
* **ui:** polish UI alignment and add adaptive Light/Dark/System theming (WS-4.4) ([c1d7e55](https://github.com/sadatian/llm-knowgraph/commit/c1d7e55889bd54ea6b1de65f8860f1ef0b6ebe49))
* **wasm:** compile knowgraph-core to wasm32 and wire Browser Local Mode (WS-4.4) ([33c0aff](https://github.com/sadatian/llm-knowgraph/commit/33c0aff6c905bdf76c645c124a849d341e2f2cc2))
* **web:** add WebGL parity, virtualized table explorer, and Chromium E2E suite (WS-4.5) ([7a0753c](https://github.com/sadatian/llm-knowgraph/commit/7a0753ca3f3f30a46c8fe0054dedd455dd416b93))


### Bug Fixes

* **ci:** allow BSL-1.0 and ignore private crates in deny.toml ([b0db8e3](https://github.com/sadatian/llm-knowgraph/commit/b0db8e36b716c18794828961d3e747378418cb39))
* **security:** harden dev password gate, HSTS, XFF rate limiting, and env docs ([8ffa092](https://github.com/sadatian/llm-knowgraph/commit/8ffa0928ee77fc36cd38ffd4cc9fab97bfafa0c9))
* **security:** upgrade rusqlite to 0.44 (CVE-2026-119375) and grant audit-check permissions ([d1f1aba](https://github.com/sadatian/llm-knowgraph/commit/d1f1aba1d07d1e89241ddc5c814d0fb7bf0accab))
* **ui:** clear node selection and ego highlight on canvas background tap ([be1a927](https://github.com/sadatian/llm-knowgraph/commit/be1a927bd6f32b3a0a45229da9ee8b911c797f21))
* **ui:** open Sources modal in bootstrap on auth_required instead of Google Drive modal ([6d81075](https://github.com/sadatian/llm-knowgraph/commit/6d81075137aacf3d8e49c3a1442669c6163cb184))
* **ui:** open unified Sources modal instead of Google Drive modal on auth_required ([cabdafa](https://github.com/sadatian/llm-knowgraph/commit/cabdafa82d63e7abb00a4db332f4dd2c5cbc98d4))
* **ui:** persist client state, local folder handles, and Drive folder session (WS-4.7) ([88ebcd5](https://github.com/sadatian/llm-knowgraph/commit/88ebcd5fc5124ea18e7d9af1ad0142ddeca80234))
* **ui:** polish segmented tab styling and add dynamic rolling selection indicator (WS-4.5.3) ([2252ccf](https://github.com/sadatian/llm-knowgraph/commit/2252ccfeb780827e2af8bf2d822b68f2a354f98b))
* **ws4:** eliminate perf test race, set release-please bootstrap-sha, and align v4.0.0 docs ([79314ae](https://github.com/sadatian/llm-knowgraph/commit/79314ae69a92b9124bd50f0b36b837f5fee0ee10))


### Performance Improvements

* **bench:** default RSS comparison bench to 10k nodes via KNOWGRAPH_BENCH_NODES ([3693e23](https://github.com/sadatian/llm-knowgraph/commit/3693e2377670837db3ff55ea74f70f4c18f97474))
* **store:** partition SearchIndex, offload canonical_state, and wire CSR analytics (WS-4.3) ([6cba24f](https://github.com/sadatian/llm-knowgraph/commit/6cba24f8343c413c2e220494d4ee5d4d1062b29d))


### Documentation

* **plan:** add Task 4.6.5 for delta consolidation and tab info guides ([fe11ae9](https://github.com/sadatian/llm-knowgraph/commit/fe11ae99befde32b45dc246fde9f44c25bb259f0))
* **plan:** add WS-4.4 (v4.4.0) visual polish & theming and tie WS versions to releases ([1eaff31](https://github.com/sadatian/llm-knowgraph/commit/1eaff314a7872ddd861819a49561a6f9e2a58ba3))
* **plan:** add WS-4.5 navigation consolidation plan ([b5b053e](https://github.com/sadatian/llm-knowgraph/commit/b5b053eeb48efa704615fc5dba8cd2bb120c91ef))
* **plan:** add WS-4.5.3 segmented tab polish and rolling indicator spec ([c130fe5](https://github.com/sadatian/llm-knowgraph/commit/c130fe5160cf3f1dcc2df79053b5c2a1cecaaab5))
* **plan:** note WS-4.4.1 and WS-4.4.2 shipped together in v4.4.0 ([834ee48](https://github.com/sadatian/llm-knowgraph/commit/834ee4823cc402929688c0a93af2e0574bd52922))
* **readme:** update version and UI docs for v4.2.0 release ([48862f5](https://github.com/sadatian/llm-knowgraph/commit/48862f51f5e1bae0cd9730ca0a67dfecdced0250))

## [4.5.4](https://github.com/sadatian/llm-knowgraph/compare/v4.5.3...v4.5.4) (2026-12-30)


### Bug Fixes

* **ui:** clear node selection and ego highlight on canvas background tap ([be1a927](https://github.com/sadatian/llm-knowgraph/commit/be1a927bd6f32b3a0a45229da9ee8b911c797f21))

## [4.5.3](https://github.com/sadatian/llm-knowgraph/compare/v4.5.2...v4.5.3) (2026-12-30)


### Bug Fixes

* **ui:** polish segmented tab styling and add dynamic rolling selection indicator (WS-4.5.3) ([2252ccf](https://github.com/sadatian/llm-knowgraph/commit/2252ccfeb780827e2af8bf2d822b68f2a354f98b))


### Documentation

* **plan:** add WS-4.5.3 segmented tab polish and rolling indicator spec ([c130fe5](https://github.com/sadatian/llm-knowgraph/commit/c130fe5160cf3f1dcc2df79053b5c2a1cecaaab5))

## [4.5.2](https://github.com/sadatian/llm-knowgraph/compare/v4.4.0...v4.5.2) (2026-12-30)


### Features

* **ui:** consolidate navigation into 3 unified workspaces (Graph, Data, Delta Studio) (WS-4.5) ([4832611](https://github.com/sadatian/llm-knowgraph/commit/483261121af7ad43cf3e149b1dc6fcde8f416e32))


### Documentation

* **plan:** add WS-4.5 navigation consolidation plan ([b5b053e](https://github.com/sadatian/llm-knowgraph/commit/b5b053eeb48efa704615fc5dba8cd2bb120c91ef))
* **plan:** note WS-4.4.1 and WS-4.4.2 shipped together in v4.4.0 ([834ee48](https://github.com/sadatian/llm-knowgraph/commit/834ee4823cc402929688c0a93af2e0574bd52922))

## [4.4.0](https://github.com/sadatian/llm-knowgraph/compare/v4.3.1...v4.4.0) (2026-12-30)


### Features

* **ui:** display bracketed low-opacity app version next to brand name ([6df2c34](https://github.com/sadatian/llm-knowgraph/commit/6df2c3439a33dce0b09fbf13f5f15d3f5724911c))
* **ui:** polish UI alignment and add adaptive Light/Dark/System theming (WS-4.4) ([c1d7e55](https://github.com/sadatian/llm-knowgraph/commit/c1d7e55889bd54ea6b1de65f8860f1ef0b6ebe49))


### Bug Fixes

* **ui:** open Sources modal in bootstrap on auth_required instead of Google Drive modal ([6d81075](https://github.com/sadatian/llm-knowgraph/commit/6d81075137aacf3d8e49c3a1442669c6163cb184))


### Documentation

* **plan:** add WS-4.4 (v4.4.0) visual polish & theming and tie WS versions to releases ([1eaff31](https://github.com/sadatian/llm-knowgraph/commit/1eaff314a7872ddd861819a49561a6f9e2a58ba3))

## [4.3.1](https://github.com/sadatian/llm-knowgraph/compare/v4.3.0...v4.3.1) (2026-12-30)


### Bug Fixes

* **ui:** open unified Sources modal instead of Google Drive modal on auth_required ([cabdafa](https://github.com/sadatian/llm-knowgraph/commit/cabdafa82d63e7abb00a4db332f4dd2c5cbc98d4))

## [4.3.0](https://github.com/sadatian/llm-knowgraph/compare/v4.2.1...v4.3.0) (2026-12-30)


### Features

* **sources:** add unified multi-source graph loader (GitHub, Local, ZIP, Files, GDrive) (WS-4.8) ([15d7a94](https://github.com/sadatian/llm-knowgraph/commit/15d7a940107d9fe84ec720c5013d15dda18f66cf))

## [4.2.1](https://github.com/sadatian/llm-knowgraph/compare/v4.2.0...v4.2.1) (2026-12-30)


### Bug Fixes

* **ui:** persist client state, local folder handles, and Drive folder session (WS-4.7) ([88ebcd5](https://github.com/sadatian/llm-knowgraph/commit/88ebcd5fc5124ea18e7d9af1ad0142ddeca80234))


### Documentation

* **readme:** update version and UI docs for v4.2.0 release ([48862f5](https://github.com/sadatian/llm-knowgraph/commit/48862f51f5e1bae0cd9730ca0a67dfecdced0250))

## [4.2.0](https://github.com/sadatian/llm-knowgraph/compare/v4.1.0...v4.2.0) (2026-12-29)


### Features

* **render:** disable auto-deploy and add dev-only password gate ([20acea9](https://github.com/sadatian/llm-knowgraph/commit/20acea9a5a8e89c7a8fb8b20b5d52fcea9a0edaa))
* **ui:** add responsive mobile drawers and calm live-deltas refresh banner ([dafeba8](https://github.com/sadatian/llm-knowgraph/commit/dafeba8f6cc09f8521afefb90d4d17c37a549443))
* **ui:** complete orientation-aware size-adaptive single-page UI (WS-4.6) ([3cb32bd](https://github.com/sadatian/llm-knowgraph/commit/3cb32bd2852764c7d21732aa2be938754361e7b6))
* **ui:** consolidate delta UI into Delta Studio and add collapsed tab info guides ([4bf4aa3](https://github.com/sadatian/llm-knowgraph/commit/4bf4aa38290dc20c173f22acddbe2790defb1afe))


### Bug Fixes

* **security:** harden dev password gate, HSTS, XFF rate limiting, and env docs ([8ffa092](https://github.com/sadatian/llm-knowgraph/commit/8ffa0928ee77fc36cd38ffd4cc9fab97bfafa0c9))


### Documentation

* **plan:** add Task 4.6.5 for delta consolidation and tab info guides ([fe11ae9](https://github.com/sadatian/llm-knowgraph/commit/fe11ae99befde32b45dc246fde9f44c25bb259f0))

## [4.1.0](https://github.com/sadatian/llm-knowgraph/compare/v4.0.0...v4.1.0) (2026-12-29)


### Features

* **dx:** add RecordExt, CompiledStore facades, and CI supply-chain checks ([b7e382c](https://github.com/sadatian/llm-knowgraph/commit/b7e382c1840bd30555f514c74c56eb229e5ea7f6))
* **wasm:** compile knowgraph-core to wasm32 and wire Browser Local Mode (WS-4.4) ([33c0aff](https://github.com/sadatian/llm-knowgraph/commit/33c0aff6c905bdf76c645c124a849d341e2f2cc2))
* **web:** add WebGL parity, virtualized table explorer, and Chromium E2E suite (WS-4.5) ([7a0753c](https://github.com/sadatian/llm-knowgraph/commit/7a0753ca3f3f30a46c8fe0054dedd455dd416b93))


### Bug Fixes

* **ci:** allow BSL-1.0 and ignore private crates in deny.toml ([b0db8e3](https://github.com/sadatian/llm-knowgraph/commit/b0db8e36b716c18794828961d3e747378418cb39))
* **security:** upgrade rusqlite to 0.44 (CVE-2026-119375) and grant audit-check permissions ([d1f1aba](https://github.com/sadatian/llm-knowgraph/commit/d1f1aba1d07d1e89241ddc5c814d0fb7bf0accab))
* **ws4:** eliminate perf test race, set release-please bootstrap-sha, and align v4.0.0 docs ([79314ae](https://github.com/sadatian/llm-knowgraph/commit/79314ae69a92b9124bd50f0b36b837f5fee0ee10))


### Performance Improvements

* **bench:** default RSS comparison bench to 10k nodes via KNOWGRAPH_BENCH_NODES ([3693e23](https://github.com/sadatian/llm-knowgraph/commit/3693e2377670837db3ff55ea74f70f4c18f97474))
* **store:** partition SearchIndex, offload canonical_state, and wire CSR analytics (WS-4.3) ([6cba24f](https://github.com/sadatian/llm-knowgraph/commit/6cba24f8343c413c2e220494d4ee5d4d1062b29d))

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
