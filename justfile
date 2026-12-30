# Developer task runner for KnowGraph v5 (https://github.com/casey/just)
set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# Fast local check: clippy + frontend syntax + smoke test
check: clippy smoke

# Workspace clippy with warnings denied
clippy:
    cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
    cargo clippy --manifest-path rust/Cargo.toml -p knowgraph-rs --no-default-features --lib --bins -- -D warnings

# Run all Rust tests (default, no-default-features, wasm)
test:
    cargo test --manifest-path rust/Cargo.toml --workspace
    cargo test --manifest-path rust/Cargo.toml -p knowgraph-rs --no-default-features --lib --bins
    cargo test --manifest-path rust/Cargo.toml -p knowgraph-core --no-default-features --features wasm --lib

# Release-mode 10K/30K and 50K/150K benchmark suite
bench:
    cargo test --manifest-path rust/Cargo.toml -p knowgraph-rs --release --test perf_v5_bench -- --nocapture

# Build & vendor knowgraph-core WASM artifacts into web/vendor/
wasm:
    cargo build --manifest-path rust/Cargo.toml -p knowgraph-core --profile wasm-release --no-default-features --features wasm --target wasm32-unknown-unknown
    wasm-bindgen --target web --no-typescript --out-dir web/vendor --out-name knowgraph_core rust/target/wasm32-unknown-unknown/wasm-release/knowgraph_core.wasm
    @if command -v wasm-opt >/dev/null 2>&1; then wasm-opt -Oz -o web/vendor/knowgraph_core_bg.wasm web/vendor/knowgraph_core_bg.wasm; fi
    node --check web/vendor/knowgraph_core.js

# Frontend syntax + security smoke checks
smoke:
    node --check web/js/*.js
    node scripts/frontend-smoke.mjs

# Headless Chromium E2E suite (requires google-chrome / chromium)
e2e:
    cargo build --manifest-path rust/Cargo.toml -p knowgraph-rs --bin knowgraph-rs
    node tests/e2e/run.mjs --require-wasm

# Full release verification gate
gate: check test bench wasm e2e docker
    test -z "$(find . -name '*.py' -not -path './.git/*' -not -path './rust/target/*' -not -path './.codegraph/*')"
    @echo "All verification gates passed."

# Build distroless production Docker image
docker tag="local":
    docker build -t knowgraph-app:{{tag}} .

# Supply-chain checks (install via: cargo install cargo-deny cargo-audit cargo-machete)
deny:
    cargo deny --manifest-path rust/Cargo.toml check

audit:
    cargo audit --file rust/Cargo.lock

unused-deps:
    cargo machete rust

# CodeGraph helpers (local-only .codegraph/ index)
graph-sync:
    codegraph sync

graph-impact symbol:
    codegraph impact {{symbol}}
