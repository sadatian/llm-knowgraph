# syntax=docker/dockerfile:1.7
# Multi-stage production Dockerfile optimized for Render Free Tier (512MB RAM, 0.1 CPU) & Cloud Run

FROM python:3.12-slim AS builder

ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    PYTHONOPTIMIZE=1 \
    UV_COMPILE_BYTECODE=1 \
    UV_LINK_MODE=copy \
    UV_PROJECT_ENVIRONMENT=/opt/venv

WORKDIR /build

RUN pip install --no-cache-dir uv

# Cache dependencies before copying source code (include --extra gdrive for headless Drive auth in v3.0.0)
COPY pyproject.toml uv.lock ./
RUN uv sync --frozen --no-dev --extra gdrive --no-install-project

COPY README.md ./
COPY src ./src

# Install project into isolated venv (headless Drive auth requires google-auth/googleapiclient until Python HTTP server retirement in v4.0.0)
RUN uv sync --frozen --no-dev --extra gdrive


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

# Honor standard cloud $PORT while supporting KNOWGRAPH_* overrides
CMD ["sh", "-c", "exec knowgraph serve --host \"${KNOWGRAPH_HOST:-0.0.0.0}\" --port \"${KNOWGRAPH_PORT:-${PORT:-8080}}\""]
