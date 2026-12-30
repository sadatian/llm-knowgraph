# syntax=docker/dockerfile:1.7
# Minimal distroless Rust Dockerfile for Render Free Tier (512MB RAM, 0.1 CPU, 15m spin-down)

FROM rust:1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a AS builder

WORKDIR /build

# Cache workspace dependencies first
COPY rust/Cargo.toml rust/Cargo.lock* ./
COPY rust/knowgraph-core/Cargo.toml ./knowgraph-core/Cargo.toml
COPY rust/knowgraph-rs/Cargo.toml ./knowgraph-rs/Cargo.toml
RUN mkdir -p knowgraph-core/src knowgraph-rs/src \
    && echo '' > knowgraph-core/src/lib.rs \
    && echo 'fn main() {}' > knowgraph-rs/src/main.rs \
    && echo '' > knowgraph-rs/src/lib.rs \
    && cargo build -p knowgraph-rs --release --no-default-features \
    && rm -rf knowgraph-core/src knowgraph-rs/src

# Build release binary (opt-level=3, fat LTO, panic=abort, stripped, zero C/OpenSSL deps)
COPY rust/knowgraph-core/src ./knowgraph-core/src
COPY rust/knowgraph-rs/src ./knowgraph-rs/src
RUN touch knowgraph-core/src/lib.rs knowgraph-rs/src/main.rs knowgraph-rs/src/lib.rs \
    && cargo build -p knowgraph-rs --release --no-default-features


FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f AS runtime

ENV KNOWGRAPH_ENV=production \
    KNOWGRAPH_HEADLESS=true \
    KNOWGRAPH_HOST=0.0.0.0 \
    KNOWGRAPH_STATIC_DIR=/app/static \
    KNOWGRAPH_ROOT=/data/knowledge-graphs \
    KNOWGRAPH_LAZY_BUILD=true \
    KNOWGRAPH_HIDE_PATHS=true \
    KNOWGRAPH_PRECOMPRESS_GZIP=true \
    PORT=8080

WORKDIR /app

COPY --from=builder /build/target/release/knowgraph-rs /app/knowgraph-rs
COPY web /app/static

EXPOSE 8080

ENTRYPOINT ["/app/knowgraph-rs", "serve"]
