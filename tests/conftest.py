"""Shared pytest fixtures for knowgraph-app."""

from __future__ import annotations

import shutil
from pathlib import Path

import pytest

FIXTURE_KG = Path(__file__).resolve().parent / "fixtures" / "sample_kg"


@pytest.fixture()
def sample_kg_copy(tmp_path: Path) -> Path:
    """Return an isolated writable copy of sample_kg/ for cache-invalidation tests."""
    dest = tmp_path / "knowledge-graphs"
    shutil.copytree(FIXTURE_KG, dest)
    return dest


@pytest.fixture()
def cache_dir(tmp_path: Path) -> Path:
    return tmp_path / ".knowgraph_cache"
