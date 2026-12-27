"""ASGI entrypoint for cloud runtimes (uvicorn / gunicorn / Cloud Run / Fly.io)."""

from __future__ import annotations

from knowgraph_app.api.app import create_app

app = create_app()
