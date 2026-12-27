# syntax=docker/dockerfile:1.7
# Multi-stage production Dockerfile optimized for Render Free Tier (512MB RAM, 0.1 CPU) & Cloud Run

FROM python:3.12-slim AS builder

ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    UV_COMPILE_BYTECODE=1 \
    UV_LINK_MODE=copy

WORKDIR /build

RUN pip install --no-cache-dir uv && uv venv /opt/venv

COPY pyproject.toml README.md ./
COPY src ./src

# Install core + gdrive extras into isolated venv (no uv/pip needed in runtime image)
RUN uv pip install --python /opt/venv/bin/python ".[gdrive]"


FROM python:3.12-slim AS runtime

ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    PYTHONOPTIMIZE=1 \
    MALLOC_ARENA_MAX=2 \
    PATH="/opt/venv/bin:$PATH" \
    KNOWGRAPH_ENV=production \
    KNOWGRAPH_HEADLESS=true \
    KNOWGRAPH_HOST=0.0.0.0 \
    KNOWGRAPH_CACHE_DIR=/tmp/knowgraph_cache \
    KNOWGRAPH_ROOT=/data/knowledge-graphs \
    KNOWGRAPH_LAZY_BUILD=true \
    KNOWGRAPH_PARALLEL_WORKERS=1 \
    KNOWGRAPH_LAYOUT_ENGINE=igraph \
    PORT=8080

WORKDIR /app

# Create non-root user & writable cache/mount directories
RUN groupadd --gid 10001 knowgraph \
    && useradd --uid 10001 --gid 10001 --create-home --shell /usr/sbin/nologin knowgraph \
    && mkdir -p /data/knowledge-graphs /cache /tmp/knowgraph_cache /secrets \
    && chown -R knowgraph:knowgraph /app /cache /tmp/knowgraph_cache

COPY --from=builder --chown=knowgraph:knowgraph /opt/venv /opt/venv

USER knowgraph

EXPOSE 8080

HEALTHCHECK --interval=15s --timeout=3s --start-period=10s --retries=3 \
    CMD python -c "import os, urllib.request; port = os.environ.get('PORT', os.environ.get('KNOWGRAPH_PORT', '8080')); urllib.request.urlopen(f'http://127.0.0.1:{port}/healthz', timeout=2)" || exit 1

# Honor standard cloud $PORT while supporting KNOWGRAPH_* overrides
CMD ["sh", "-c", "exec knowgraph serve --host \"${KNOWGRAPH_HOST:-0.0.0.0}\" --port \"${KNOWGRAPH_PORT:-${PORT:-8080}}\""]
