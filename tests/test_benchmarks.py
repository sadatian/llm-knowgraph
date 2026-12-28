"""Performance regression & scaling benchmarks for warm cache, hydration, layout, audit, replay, and Rust loopback."""

from __future__ import annotations

import json
import os
import shutil
import socket
import subprocess
import time
from pathlib import Path

import httpx
import pytest

from knowgraph_app.compiler.audit import audit_graph_state
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.compiler.fold import GraphState, MaterializedRecord
from knowgraph_app.compiler.layout import compute_graph_layouts
from knowgraph_app.engine.analytics import replay_graph_up_to
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.local_fs import LocalFSBackend

FIXTURE_KG = Path(__file__).resolve().parent / "fixtures" / "sample_kg"


def _per_call_median_ms(benchmark) -> float:
    """Return per-call median latency in milliseconds from pytest-benchmark stats."""
    stats = getattr(benchmark, "stats", None)
    if stats is not None and getattr(stats, "stats", None) is not None:
        return float(stats.stats.median) * 1000.0
    return 0.0


def _find_rust_binary() -> Path | None:
    repo_root = Path(__file__).resolve().parent.parent
    for candidate in (
        repo_root / "rust" / "knowgraph-rs" / "target" / "release" / "knowgraph-rs",
        repo_root / "rust" / "knowgraph-rs" / "target" / "debug" / "knowgraph-rs",
    ):
        if candidate.is_file():
            return candidate
    return None


def _strict_parity_required() -> bool:
    return os.environ.get("KNOWGRAPH_REQUIRE_RUST_PARITY", "").strip().lower() in {
        "1",
        "true",
        "yes",
    }


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def _build_synthetic_state(n_nodes: int) -> tuple[GraphState, list[str], list[tuple[str, str]]]:
    slug = f"synth_{n_nodes}"
    node_ids = [f"concept:n{i:04d}" for i in range(n_nodes)]
    nodes: dict[str, dict] = {}
    edges: dict[str, dict] = {}
    edge_pairs: list[tuple[str, str]] = []

    for i, nid in enumerate(node_ids):
        nodes[nid] = {
            "record_type": "node",
            "id": nid,
            "type": "concept",
            "label": f"Node {i}",
            "summary": f"Synthetic benchmark node {i} for scaling tests",
            "aliases": [],
            "properties": {"idx": i},
            "source": "bench",
            "confidence": 0.9,
            "evidence_tier": "user_assertion",
            "valid_from": "2026-01-01",
            "valid_to": None,
            "recorded_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "status": "active",
        }
        # Sparse ring + cross-links (~2 edges per node)
        nxt = node_ids[(i + 1) % n_nodes]
        e1_id = f"e:ring_{i:04d}"
        edges[e1_id] = {
            "record_type": "edge",
            "id": e1_id,
            "source": nid,
            "target": nxt,
            "type": "related_to",
            "label": "next",
            "weight": 1.0,
            "valid_from": "2026-01-01",
            "valid_to": None,
            "recorded_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "status": "active",
        }
        edge_pairs.append((nid, nxt))
        if i % 5 == 0 and i + 7 < n_nodes:
            tgt = node_ids[i + 7]
            e2_id = f"e:skip_{i:04d}"
            edges[e2_id] = {
                "record_type": "edge",
                "id": e2_id,
                "source": nid,
                "target": tgt,
                "type": "depends_on",
                "label": "skip",
                "weight": 0.5,
                "valid_from": "2026-01-01",
                "valid_to": None,
                "recorded_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z",
                "status": "active",
            }
            edge_pairs.append((nid, tgt))

    origin = f"graphs/{slug}.jsonl"
    meta_dict = {
        "record_type": "_meta",
        "schema_version": "1.1.1",
        "graph_id": slug,
        "title": f"Synthetic {n_nodes}",
        "summary": "Scaling benchmark graph",
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
    }
    state = GraphState(
        slug=slug,
        mode="folded",
        meta=MaterializedRecord(
            record_type="_meta",
            record_id=slug,
            data=meta_dict,
            origin_file=origin,
            origin_line=1,
        ),
        nodes={
            nid: MaterializedRecord(
                record_type="node",
                record_id=nid,
                data=ndata,
                origin_file=origin,
                origin_line=i + 2,
            )
            for i, (nid, ndata) in enumerate(nodes.items())
        },
        edges={
            eid: MaterializedRecord(
                record_type="edge",
                record_id=eid,
                data=edata,
                origin_file=origin,
                origin_line=n_nodes + i + 2,
            )
            for i, (eid, edata) in enumerate(edges.items())
        },
    )
    return state, node_ids, edge_pairs


def _write_synthetic_kg(root: Path, n_nodes: int) -> str:
    state, _, _ = _build_synthetic_state(n_nodes)
    graphs_dir = root / "graphs"
    deltas_dir = root / "deltas"
    graphs_dir.mkdir(parents=True, exist_ok=True)
    deltas_dir.mkdir(parents=True, exist_ok=True)

    schema = {
        "schema_version": "1.1.1",
        "node_types": {"concept": {"description": "Concept"}},
        "edge_types": {
            "related_to": {"description": "Related"},
            "depends_on": {"description": "Depends on"},
        },
    }
    (root / "schema.json").write_text(json.dumps(schema), encoding="utf-8")

    lines = [
        state.meta.data,
        *(r.data for r in state.nodes.values()),
        *(r.data for r in state.edges.values()),
    ]
    (graphs_dir / f"{state.slug}.jsonl").write_text(
        "\n".join(json.dumps(row) for row in lines) + "\n",
        encoding="utf-8",
    )
    delta_lines = [
        {
            "op": "add_node",
            "target_id": f"concept:delta_{n_nodes}",
            "reason": "Bench delta",
            "data": {
                "type": "concept",
                "label": "Delta Bench Node",
                "summary": "Added during replay benchmark",
            },
        }
    ]
    (deltas_dir / f"{state.slug}__1.jsonl").write_text(
        "\n".join(json.dumps(row) for row in delta_lines) + "\n",
        encoding="utf-8",
    )
    return state.slug


@pytest.fixture(scope="session")
def compiled_sample_kg(tmp_path_factory: pytest.TempPathFactory) -> tuple[Path, Path, CompilerBuilder, CacheReader]:
    """Session-scoped compiled fixture reused across micro-benchmarks."""
    base = tmp_path_factory.mktemp("bench_sample_kg")
    kg_root = base / "kg"
    cache_dir = base / "cache"
    shutil.copytree(FIXTURE_KG, kg_root)
    storage = LocalFSBackend(kg_root)
    builder = CompilerBuilder(storage, cache_dir, layout_engine="scipy")
    builder.build()
    reader = CacheReader(cache_dir)
    return kg_root, cache_dir, builder, reader


@pytest.fixture(scope="session")
def compiled_scaling_kgs(
    tmp_path_factory: pytest.TempPathFactory,
) -> dict[int, tuple[GraphState, list[str], list[tuple[str, str]], LocalFSBackend, CacheReader, str]]:
    """Session-scoped synthetic graphs (N=500, 1000) for scaling benchmarks."""
    result: dict[int, tuple[GraphState, list[str], list[tuple[str, str]], LocalFSBackend, CacheReader, str]] = {}
    for n in (500, 1000):
        base = tmp_path_factory.mktemp(f"bench_scale_{n}")
        kg_root = base / "kg"
        cache_dir = base / "cache"
        slug = _write_synthetic_kg(kg_root, n)
        storage = LocalFSBackend(kg_root)
        CompilerBuilder(storage, cache_dir, layout_engine="scipy").build()
        reader = CacheReader(cache_dir)
        state, node_ids, edge_pairs = _build_synthetic_state(n)
        result[n] = (state, node_ids, edge_pairs, storage, reader, slug)
    return result


@pytest.mark.benchmark
def test_bench_warm_cache_hit(benchmark, compiled_sample_kg) -> None:
    _, _, builder, _ = compiled_sample_kg
    rep = benchmark(builder.build)
    median_ms = _per_call_median_ms(benchmark)
    assert rep.cache_hit is True
    assert median_ms < 20.0, f"Warm cache hit median too slow: {median_ms:.3f} ms"


@pytest.mark.benchmark
def test_bench_slim_skeleton_read(benchmark, compiled_sample_kg) -> None:
    _, _, _, reader = compiled_sample_kg
    raw = benchmark(reader.get_skeleton_bytes, "alpha_pipeline", "folded")
    median_ms = _per_call_median_ms(benchmark)
    assert raw is not None and len(raw) > 100
    assert median_ms < 5.0, f"Slim skeleton read median too slow: {median_ms:.3f} ms"


@pytest.mark.benchmark
def test_bench_sqlite_o1_hydration(benchmark, compiled_sample_kg) -> None:
    _, _, _, reader = compiled_sample_kg
    rec = benchmark(reader.get_record, "alpha_pipeline", "tool:lightgbm", "folded")
    median_ms = _per_call_median_ms(benchmark)
    assert rec is not None
    assert median_ms < 2.0, f"SQLite O(1) hydration median too slow: {median_ms:.3f} ms"


@pytest.mark.benchmark
def test_bench_fts5_search(benchmark, compiled_sample_kg) -> None:
    _, _, _, reader = compiled_sample_kg
    hits = benchmark(reader.search_fts, "LightGBM")
    median_ms = _per_call_median_ms(benchmark)
    assert len(hits) >= 1
    assert median_ms < 2.0, f"FTS5 search median too slow: {median_ms:.3f} ms"


@pytest.mark.benchmark
@pytest.mark.parametrize("n_nodes", [500, 1000])
def test_bench_scaling_layout(benchmark, compiled_scaling_kgs, n_nodes: int) -> None:
    _, node_ids, edge_pairs, _, _, _ = compiled_scaling_kgs[n_nodes]
    layouts = benchmark(compute_graph_layouts, node_ids, edge_pairs, engine="scipy")
    assert "force" in layouts and len(layouts["force"]) == n_nodes


@pytest.mark.benchmark
@pytest.mark.parametrize("n_nodes", [500, 1000])
def test_bench_scaling_audit(benchmark, compiled_scaling_kgs, n_nodes: int) -> None:
    state, _, _, _, reader, _ = compiled_scaling_kgs[n_nodes]
    schema_art = reader.get_schema_dict()
    schema = schema_art.get("raw") if isinstance(schema_art, dict) else None
    summary, _ = benchmark(
        audit_graph_state,
        state,
        schema=schema,
        graph_size_bytes=50_000,
        delta_count=1,
    )
    assert summary.get("graph_id") == state.slug
    assert "status" in summary


@pytest.mark.benchmark
@pytest.mark.parametrize("n_nodes", [500, 1000])
def test_bench_scaling_replay(benchmark, compiled_scaling_kgs, n_nodes: int) -> None:
    _, _, _, storage, reader, slug = compiled_scaling_kgs[n_nodes]
    res = benchmark(
        replay_graph_up_to,
        storage,
        reader,
        slug,
        up_to_delta=1,
        layout_engine="scipy",
    )
    assert res["meta"]["node_count"] >= n_nodes


@pytest.mark.benchmark
def test_bench_rust_loopback_meta_latency(benchmark, compiled_sample_kg) -> None:
    bin_path = _find_rust_binary()
    if bin_path is None:
        if _strict_parity_required():
            pytest.fail("KNOWGRAPH_REQUIRE_RUST_PARITY=1 is set, but knowgraph-rs binary is missing")
        pytest.skip("knowgraph-rs binary not built yet")

    kg_root, _, _, _ = compiled_sample_kg
    port = _free_port()
    repo_root = Path(__file__).resolve().parent.parent
    static_dir = repo_root / "src" / "knowgraph_app" / "static"
    env = {
        **os.environ,
        "KNOWGRAPH_ROOT": str(kg_root),
        "KNOWGRAPH_STATIC_DIR": str(static_dir),
        "KNOWGRAPH_HOST": "127.0.0.1",
        "KNOWGRAPH_PORT": str(port),
        "KNOWGRAPH_BACKEND": "local",
        "KNOWGRAPH_LAZY_BUILD": "false",
    }
    proc = subprocess.Popen(
        [str(bin_path), "serve"],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    base_url = f"http://127.0.0.1:{port}"
    try:
        deadline = time.perf_counter() + 5.0
        while time.perf_counter() < deadline:
            try:
                if httpx.get(f"{base_url}/healthz", timeout=0.5).status_code == 200:
                    break
            except Exception:
                time.sleep(0.02)
        else:
            raise AssertionError("knowgraph-rs failed to boot within 5s")

        with httpx.Client(base_url=base_url, timeout=5.0) as client:
            resp = benchmark(client.get, "/api/v1/meta")
            assert resp.status_code == 200
            median_ms = _per_call_median_ms(benchmark)
            assert median_ms < 25.0, f"Rust loopback /meta median too slow: {median_ms:.3f} ms"
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
