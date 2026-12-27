"""Tests for the Read-Only Delta Draft Studio validator & dry-run fold engine."""

from __future__ import annotations

from pathlib import Path

from fastapi.testclient import TestClient

from knowgraph_app.api.app import create_app
from knowgraph_app.config import AppConfig


def test_delta_studio_validates_canonicalizes_and_never_writes(
    sample_kg_copy: Path, cache_dir: Path
) -> None:
    cfg = AppConfig(root=sample_kg_copy, cache_dir=cache_dir, layout_engine="scipy")
    app = create_app(cfg, auto_build=True)
    deltas_before = sorted(p.name for p in (sample_kg_copy / "deltas").glob("*"))

    with TestClient(app) as client:
        # Valid draft with reversed symmetric edge -> auto-canonicalized + dry-run preview
        resp = client.post(
            "/api/v1/delta-studio/validate",
            json={
                "target_graph": "alpha_pipeline",
                "actor": "user",
                "source_chat": "test:studio",
                "summary": "Add new dataset node and symmetric edge",
                "auto_canonicalize_symmetric": True,
                "ops": [
                    {
                        "op": "add_node",
                        "target_id": "dataset:ar_invoices_v2",
                        "reason": "Add invoice dataset v2",
                        "source": "user:test",
                        "data": {
                            "type": "dataset",
                            "label": "AR Invoices v2",
                            "summary": "Seasoned Net-30 B2B invoice dataset",
                            "confidence": 0.95,
                            "evidence_tier": "tool_output",
                        },
                    },
                    {
                        "op": "add_edge",
                        "target_id": "",
                        "reason": "Link reversed symmetric edge",
                        "source": "user:test",
                        "data": {
                            "src": "tool:xgboost",
                            "rel": "alternative_to",
                            "dst": "dataset:ar_invoices_v2",
                            "polarity": "asserted",
                            "confidence": 0.8,
                            "evidence_tier": "inference",
                        },
                    },
                ],
            },
        )
        assert resp.status_code == 200
        body = resp.json()
        assert body["valid"] is True
        assert body["dry_run"]["before"]["nodes"] == 4
        assert body["dry_run"]["after"]["nodes"] == 5
        assert body["dry_run"]["after"]["edges"] == body["dry_run"]["before"]["edges"] + 1
        assert "dataset:ar_invoices_v2" in body["compiled_jsonl"]
        # Warning confirms symmetric auto-canonicalization happened
        assert any("Auto-canonicalized" in w["message"] for w in body["warnings"])

        # Invalid draft: forbidden :: alias + related_to missing relation_detail
        bad = client.post(
            "/api/v1/delta-studio/validate",
            json={
                "target_graph": "alpha_pipeline",
                "actor": "user",
                "summary": "Bad ::alias summary",
                "ops": [
                    {
                        "op": "add_edge",
                        "target_id": "edge:a__related_to__b__2026-12-27",
                        "reason": "Missing detail",
                        "source": "user:test",
                        "data": {
                            "src": "method:hurdle_model",
                            "rel": "related_to",
                            "dst": "tool:xgboost",
                        },
                    }
                ],
            },
        )
        assert bad.status_code == 200
        bad_body = bad.json()
        assert bad_body["valid"] is False
        assert len(bad_body["errors"]) >= 2

    # Strictly read-only guarantee: zero files added/modified in sample_kg/deltas/
    deltas_after = sorted(p.name for p in (sample_kg_copy / "deltas").glob("*"))
    assert deltas_before == deltas_after
