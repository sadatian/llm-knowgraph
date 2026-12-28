"""On-demand graph analytics: 1-2 hop ego, shortest path, SQLite delta replay scrubber, archive diff."""

from __future__ import annotations

from collections import defaultdict, deque
from typing import Any

from knowgraph_app._json import loads
from knowgraph_app.compiler.fold import (
    build_canonical_state,
    build_canonical_state_from_sqlite,
    fold_graph_with_deltas,
    parsed_deltas_from_sqlite,
)
from knowgraph_app.compiler.loader import parse_delta_jsonl, parse_graph_jsonl
from knowgraph_app.compiler.projection import build_slim_projection
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.storage.base import StorageBackend


def extract_ego(
    skeleton: dict[str, Any],
    node_id: str,
    *,
    hops: int = 1,
) -> dict[str, Any]:
    """Extract 1- or 2-hop ego neighborhood IDs from a pre-compiled slim skeleton."""
    max_hops = 2 if hops >= 2 else 1
    adj: dict[str, list[tuple[str, str]]] = defaultdict(list)
    for e in skeleton.get("edges") or []:
        u, v, eid = e["src"], e["dst"], e["id"]
        adj[u].append((v, eid))
        adj[v].append((u, eid))

    visited_nodes: dict[str, int] = {node_id: 0}
    queue = deque([(node_id, 0)])
    while queue:
        cur, dist = queue.popleft()
        if dist >= max_hops:
            continue
        for nxt, _ in adj.get(cur, []):
            if nxt not in visited_nodes:
                visited_nodes[nxt] = dist + 1
                queue.append((nxt, dist + 1))

    node_set = set(visited_nodes.keys())
    edge_ids = [
        e["id"]
        for e in skeleton.get("edges") or []
        if e["src"] in node_set and e["dst"] in node_set
    ]
    return {
        "center": node_id,
        "hops": max_hops,
        "node_ids": sorted(node_set),
        "edge_ids": edge_ids,
        "distances": visited_nodes,
    }


def find_shortest_path(
    skeleton: dict[str, Any],
    source_id: str,
    target_id: str,
) -> dict[str, Any]:
    """Unweighted undirected BFS shortest path between two nodes in a slim skeleton."""
    if source_id == target_id:
        return {"found": True, "length": 0, "node_ids": [source_id], "edge_ids": []}

    adj: dict[str, list[tuple[str, str]]] = defaultdict(list)
    for e in skeleton.get("edges") or []:
        u, v, eid = e["src"], e["dst"], e["id"]
        adj[u].append((v, eid))
        adj[v].append((u, eid))

    parent: dict[str, tuple[str, str]] = {}
    visited = {source_id}
    queue = deque([source_id])
    found = False
    while queue:
        cur = queue.popleft()
        for nxt, eid in adj.get(cur, []):
            if nxt not in visited:
                visited.add(nxt)
                parent[nxt] = (cur, eid)
                if nxt == target_id:
                    found = True
                    queue.clear()
                    break
                queue.append(nxt)

    if not found:
        return {"found": False, "length": -1, "node_ids": [], "edge_ids": []}

    node_path = [target_id]
    edge_path: list[str] = []
    cur = target_id
    while cur != source_id:
        prev, eid = parent[cur]
        node_path.append(prev)
        edge_path.append(eid)
        cur = prev
    node_path.reverse()
    edge_path.reverse()
    return {
        "found": True,
        "length": len(edge_path),
        "node_ids": node_path,
        "edge_ids": edge_path,
    }


def replay_graph_up_to(
    storage: StorageBackend | None,
    reader: CacheReader,
    slug: str,
    *,
    up_to_delta: int,
    layout_engine: str = "auto",
) -> dict[str, Any]:
    """Materialize a slim projection at arbitrary historical delta index k (0..N).

    Reads canonical records + deltas directly from store.sqlite (zero storage reads).
    Falls back to storage only if canonical records are absent in SQLite.
    """
    schema_art = reader.get_schema_dict()
    schema = schema_art.get("raw") if isinstance(schema_art, dict) else None

    canon_rows = reader.get_all_canonical_records(slug)
    delta_list = reader.get_deltas(slug)

    if canon_rows:
        canonical = build_canonical_state_from_sqlite(slug, canon_rows)
        parsed_deltas = parsed_deltas_from_sqlite(slug, delta_list[: max(0, up_to_delta)])
    else:
        graph_rel = f"graphs/{slug}.jsonl"
        parsed_graph = None
        if storage is not None:
            try:
                g_bytes = storage.read_bytes(graph_rel)
                parsed_graph = parse_graph_jsonl(slug, graph_rel, g_bytes)
            except Exception:
                parsed_graph = None
        canonical = build_canonical_state(parsed_graph, slug)
        parsed_deltas = []
        if storage is not None:
            for d in delta_list[: max(0, up_to_delta)]:
                drel = f"deltas/{d['filename']}"
                try:
                    d_bytes = storage.read_bytes(drel)
                    parsed_deltas.append(parse_delta_jsonl(slug, drel, d_bytes))
                except Exception:
                    continue

    replayed = fold_graph_with_deltas(
        canonical, parsed_deltas, schema=schema, up_to_delta=up_to_delta
    )
    anchor_coords: dict[str, tuple[float, float]] | None = None
    precomp_bytes = reader.get_skeleton_bytes(
        slug, mode="folded", layout="force"
    ) or reader.get_skeleton_bytes(slug, mode="canonical", layout="force")
    if precomp_bytes:
        precomp = loads(precomp_bytes)
        if isinstance(precomp, dict) and isinstance(precomp.get("nodes"), list):
            anchor_coords = {
                str(n["id"]): (float(n["x"]), float(n["y"]))
                for n in precomp["nodes"]
                if isinstance(n, dict) and "id" in n and "x" in n and "y" in n
            }

    proj = build_slim_projection(
        replayed,
        schema=schema,
        layout_engine=layout_engine,
        layout_name="force",
        layouts=("force",),
        anchor_coords=anchor_coords,
    )
    proj["up_to_delta"] = max(0, min(up_to_delta, len(delta_list)))
    proj["total_deltas"] = len(delta_list)
    return proj


def compute_archive_diff(
    storage: StorageBackend,
    reader: CacheReader,
    filename: str,
    *,
    diff_with_live: bool = True,
) -> dict[str, Any]:
    """Lazy-load an archive file and optionally compute structural diff vs live graph."""
    relpath = f"archive/{filename}"
    raw_bytes = storage.read_bytes(relpath)
    text = raw_bytes.decode("utf-8", errors="replace")

    result: dict[str, Any] = {
        "filename": filename,
        "size_bytes": len(raw_bytes),
        "line_count": len(text.splitlines()),
        "preview": text[:12000],
        "truncated": len(text) > 12000,
        "diff": None,
    }

    if not diff_with_live or not filename.endswith(".jsonl"):
        return result

    stem = filename.split("__archived_", 1)[0]
    if "__" in stem:
        return result

    archived_graph = parse_graph_jsonl(stem, relpath, raw_bytes)
    live_bytes = reader.get_skeleton_bytes(stem, mode="folded")
    if not live_bytes:
        return result
    live_proj = loads(live_bytes)

    arch_nodes = {str(n.data.get("id")) for n in archived_graph.nodes if n.data.get("id")}
    arch_edges = {str(e.data.get("id")) for e in archived_graph.edges if e.data.get("id")}
    live_nodes = {n["id"] for n in live_proj.get("nodes") or []}
    live_edges = {e["id"] for e in live_proj.get("edges") or []}

    result["diff"] = {
        "live_slug": stem,
        "archived_node_count": len(arch_nodes),
        "live_node_count": len(live_nodes),
        "added_nodes": sorted(live_nodes - arch_nodes),
        "removed_nodes": sorted(arch_nodes - live_nodes),
        "archived_edge_count": len(arch_edges),
        "live_edge_count": len(live_edges),
        "added_edges": sorted(live_edges - arch_edges),
        "removed_edges": sorted(arch_edges - live_edges),
    }
    return result
