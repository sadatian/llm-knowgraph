"""Tests for Read-Only Delta Draft Studio validation, dry-run fold, strict rules, and zero writes."""

from __future__ import annotations

from pathlib import Path

from fastapi.testclient import TestClient

from knowgraph_app.api.app import create_app
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.config import AppConfig
from knowgraph_app.engine.delta_studio import validate_and_preview_delta
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.models import DeltaDraftRequest
from knowgraph_app.storage.local_fs import LocalFSBackend


def test_delta_studio_validates_canonicalizes_and_never_writes(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    before_files = sorted(str(p.relative_to(sample_kg_copy)) for p in sample_kg_copy.rglob("*") if p.is_file())

    cfg = AppConfig(root=sample_kg_copy, cache_dir=cache_dir, layout_engine="scipy")
    app = create_app(cfg, auto_build=True)
    client = TestClient(app)

    resp = client.post(
        "/api/v1/delta-studio/validate",
        json={
            "target_graph": "alpha_pipeline",
            "actor": "user",
            "source_chat": "test_studio",
            "summary": "Add symmetric alternative_to edge to verify canonicalization",
            "auto_canonicalize_symmetric": True,
            "ops": [
                {
                    "op": "add_edge",
                    "target_id": "",
                    "reason": "Compare lightgbm and optuna cleanly",
                    "source": "test",
                    "data": {
                        "src": "tool:optuna",
                        "rel": "alternative_to",
                        "dst": "method:lightgbm",
                        "polarity": "asserted",
                        "confidence": 0.85,
                        "evidence_tier": "user_assertion",
                    },
                }
            ],
        },
    )
    assert resp.status_code == 200
    body = resp.json()
    assert body["valid"] is True
    assert len(body["warnings"]) >= 1
    assert body["dry_run"] is not None
    assert body["dry_run"]["after"]["edges"] == body["dry_run"]["before"]["edges"] + 1
    assert "method:lightgbm" in body["compiled_jsonl"]

    after_files = sorted(str(p.relative_to(sample_kg_copy)) for p in sample_kg_copy.rglob("*") if p.is_file())
    assert after_files == before_files


def test_delta_studio_strict_validation_and_sqlite_dry_run(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    storage = LocalFSBackend(sample_kg_copy)
    CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
    reader = CacheReader(cache_dir)

    bad_draft = DeltaDraftRequest(
        target_graph="alpha_pipeline",
        actor="user",
        summary="Test strict validation errors",
        ops=[
            {
                "op": "add_node",
                "target_id": "tool:bad_conf",
                "reason": "Out of range confidence",
                "data": {"type": "tool", "label": "Bad", "summary": "Bad", "confidence": 1.8},
            },
            {
                "op": "supersede_edge",
                "target_id": "edge:method:lightgbm__uses__tool:optuna__2026-12-26",
                "reason": "Missing new_edge_id",
                "data": {},
            },
            {
                "op": "update_node",
                "target_id": "method:lightgbm",
                "reason": "Empty update data",
                "data": {},
            },
        ],
    )
    # Pass storage=None to verify dry-run fold works directly from SQLite cache
    res = validate_and_preview_delta(bad_draft, storage=None, reader=reader)
    assert res["valid"] is False
    err_fields = {e["field"] for e in res["errors"]}
    assert "data.confidence" in err_fields
    assert "data.new_edge_id" in err_fields
    assert "data" in err_fields
    assert res["dry_run"] is not None
