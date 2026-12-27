# syntax=docker/dockerfile:1.7
FROM python:3.12-slim AS base

ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    PIP_NO_CACHE_DIR=1 \
    UV_SYSTEM_PYTHON=1

WORKDIR /app

# Install uv for fast deterministic builds
RUN pip install --no-cache-dir uv

COPY pyproject.toml README.md ./
COPY src ./src

# Install core + gdrive extras
RUN uv pip install --system ".[gdrive]"

# Default mount points:
#   /data/knowledge-graphs  -> read-only mount of knowledge-graphs/
#   /cache                  -> persistent writable .knowgraph_cache/
#   /secrets                -> optional read-only mount for credentials.json / token.json
RUN mkdir -p /data/knowledge-graphs /cache /secrets

EXPOSE 8420

HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
    CMD python -c "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8420/api/v1/health')" || exit 1

ENTRYPOINT ["knowgraph"]
CMD ["serve", "--root", "/data/knowledge-graphs", "--cache-dir", "/cache", "--host", "0.0.0.0", "--port", "8420", "--watch"]
