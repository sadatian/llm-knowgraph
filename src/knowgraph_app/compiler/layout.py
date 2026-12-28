"""Server-side AOT coordinate computation (igraph C-core with NumPy/SciPy fallback)."""

from __future__ import annotations

import math
from collections import defaultdict, deque

try:
    import igraph as _ig

    HAS_IGRAPH = True
except ImportError:  # pragma: no cover
    HAS_IGRAPH = False


def _normalize_coords(
    coords: dict[str, tuple[float, float]],
    *,
    width: float = 1200.0,
    height: float = 820.0,
) -> dict[str, dict[str, float]]:
    if not coords:
        return {}
    xs = [p[0] for p in coords.values()]
    ys = [p[1] for p in coords.values()]
    min_x, max_x = min(xs), max(xs)
    min_y, max_y = min(ys), max(ys)
    span_x = max(max_x - min_x, 1e-6)
    span_y = max(max_y - min_y, 1e-6)
    cx = (min_x + max_x) / 2.0
    cy = (min_y + max_y) / 2.0
    scale = min(width / span_x, height / span_y)
    if len(coords) == 1:
        scale = 1.0
    out: dict[str, dict[str, float]] = {}
    for nid, (x, y) in coords.items():
        nx = (x - cx) * scale
        ny = (y - cy) * scale
        if not (math.isfinite(nx) and math.isfinite(ny)):
            nx, ny = 0.0, 0.0
        out[nid] = {"x": round(nx, 2), "y": round(ny, 2)}
    return out


def _force_layout_scipy(
    node_ids: list[str],
    edges: list[tuple[str, str]],
) -> dict[str, tuple[float, float]]:
    """Deterministic Fruchterman-Reingold force-directed layout in NumPy."""
    n = len(node_ids)
    if n == 0:
        return {}
    if n == 1:
        return {node_ids[0]: (0.0, 0.0)}

    import numpy as np

    idx_map = {nid: i for i, nid in enumerate(node_ids)}
    # Deterministic initial circle placement seeded by node order
    angles = np.linspace(0.0, 2.0 * math.pi, n, endpoint=False)
    radius = max(120.0, 45.0 * math.sqrt(n))
    pos = np.stack([np.cos(angles) * radius, np.sin(angles) * radius], axis=1)

    edge_pairs = [
        (idx_map[u], idx_map[v])
        for u, v in edges
        if u in idx_map and v in idx_map and u != v
    ]
    u_idx = np.array([p[0] for p in edge_pairs], dtype=np.int32) if edge_pairs else None
    v_idx = np.array([p[1] for p in edge_pairs], dtype=np.int32) if edge_pairs else None

    area = max(400.0 * 400.0, n * 18_000.0)
    k = math.sqrt(area / max(n, 1))
    iterations = 75 if n <= 400 else 40
    temp = math.sqrt(area) * 0.12

    for _it in range(iterations):
        # Pairwise repulsion (full vectorized for n <= 512, chunked blockwise for n > 512 to cap RAM)
        if n <= 512:
            delta = pos[:, None, :] - pos[None, :, :]
            dist = np.linalg.norm(delta, axis=2)
            np.fill_diagonal(dist, np.inf)
            dist = np.maximum(dist, 1e-2)
            rep_mag = (k * k) / dist
            disp = np.sum((delta / dist[:, :, None]) * rep_mag[:, :, None], axis=1)
        else:
            disp = np.zeros_like(pos)
            blk = 256
            for start in range(0, n, blk):
                end = min(start + blk, n)
                delta = pos[start:end, None, :] - pos[None, :, :]
                dist = np.linalg.norm(delta, axis=2)
                for row_i in range(end - start):
                    dist[row_i, start + row_i] = np.inf
                dist = np.maximum(dist, 1e-2)
                rep_mag = (k * k) / dist
                disp[start:end] = np.sum((delta / dist[:, :, None]) * rep_mag[:, :, None], axis=1)

        # Edge attraction
        if u_idx is not None and v_idx is not None:
            ed = pos[u_idx] - pos[v_idx]
            ed_dist = np.maximum(np.linalg.norm(ed, axis=1), 1e-2)
            att = (ed_dist * ed_dist) / k
            force_vec = (ed / ed_dist[:, None]) * att[:, None]
            np.add.at(disp, u_idx, -force_vec)
            np.add.at(disp, v_idx, force_vec)

        # Mild center gravity to keep disconnected components cohesive
        disp -= pos * 0.015

        disp_norm = np.maximum(np.linalg.norm(disp, axis=1), 1e-6)
        step = np.minimum(disp_norm, temp)
        pos += (disp / disp_norm[:, None]) * step[:, None]
        temp *= 0.94

    return {node_ids[i]: (float(pos[i, 0]), float(pos[i, 1])) for i in range(n)}


def _force_layout_igraph(
    node_ids: list[str],
    edges: list[tuple[str, str]],
) -> dict[str, tuple[float, float]]:
    idx_map = {nid: i for i, nid in enumerate(node_ids)}
    g = _ig.Graph(n=len(node_ids), directed=False)
    valid_edges = [
        (idx_map[u], idx_map[v])
        for u, v in edges
        if u in idx_map and v in idx_map and u != v
    ]
    if valid_edges:
        g.add_edges(valid_edges)
    # Seeded deterministic Fruchterman-Reingold (pure math, no numpy import needed)
    n = len(node_ids)
    angles = [2.0 * math.pi * i / max(n, 1) for i in range(n)]
    seed = [(math.cos(a), math.sin(a)) for a in angles]
    layout = g.layout_fruchterman_reingold(seed=seed, niter=250)
    return {node_ids[i]: (float(layout[i][0]), float(layout[i][1])) for i in range(n)}


def _hierarchical_layout_igraph(
    node_ids: list[str],
    directed_edges: list[tuple[str, str]],
) -> dict[str, tuple[float, float]]:
    if not node_ids:
        return {}
    idx_map = {nid: i for i, nid in enumerate(node_ids)}
    g = _ig.Graph(n=len(node_ids), directed=True)
    valid_edges = [
        (idx_map[u], idx_map[v])
        for u, v in directed_edges
        if u in idx_map and v in idx_map and u != v
    ]
    if valid_edges:
        g.add_edges(valid_edges)
    try:
        layout = g.layout_sugiyama()
        return {node_ids[i]: (float(layout[i][0]), float(layout[i][1])) for i in range(len(node_ids))}
    except Exception:
        return _hierarchical_layout(node_ids, directed_edges)


def _hierarchical_layout(
    node_ids: list[str],
    directed_edges: list[tuple[str, str]],
) -> dict[str, tuple[float, float]]:
    """Layered Sugiyama-style topological hierarchy (works cleanly on cyclic graphs too)."""
    if not node_ids:
        return {}
    node_set = set(node_ids)
    adj: dict[str, list[str]] = defaultdict(list)
    indeg: dict[str, int] = {nid: 0 for nid in node_ids}

    for u, v in directed_edges:
        if u in node_set and v in node_set and u != v:
            adj[u].append(v)
            indeg[v] += 1

    # Assign layers via Kahn-like BFS; break cycles deterministically by lowest remaining indegree
    layer: dict[str, int] = {}
    remaining = set(node_ids)
    queue = deque(sorted(nid for nid in node_ids if indeg[nid] == 0))

    while remaining:
        if not queue:
            best = min(remaining, key=lambda x: (indeg[x], x))
            queue.append(best)
        while queue:
            u = queue.popleft()
            if u not in remaining:
                continue
            remaining.remove(u)
            u_layer = layer.get(u, 0)
            layer[u] = u_layer
            for v in sorted(adj.get(u, [])):
                if v in remaining:
                    layer[v] = max(layer.get(v, 0), u_layer + 1)
                    indeg[v] = max(0, indeg[v] - 1)
                    if indeg[v] == 0:
                        queue.append(v)

    by_layer: dict[int, list[str]] = defaultdict(list)
    for nid in node_ids:
        by_layer[layer.get(nid, 0)].append(nid)

    coords: dict[str, tuple[float, float]] = {}
    y_gap = 150.0
    x_gap = 185.0
    for lvl in sorted(by_layer.keys()):
        row = sorted(by_layer[lvl])
        total_w = (len(row) - 1) * x_gap
        for i, nid in enumerate(row):
            coords[nid] = (i * x_gap - total_w / 2.0, lvl * y_gap)
    return coords


def _concentric_layout(
    node_ids: list[str],
    degrees: dict[str, int],
) -> dict[str, tuple[float, float]]:
    """Place highest-degree hub nodes near center, lower-degree nodes on outer rings."""
    if not node_ids:
        return {}
    ordered = sorted(node_ids, key=lambda nid: (-degrees.get(nid, 0), nid))
    coords: dict[str, tuple[float, float]] = {}
    coords[ordered[0]] = (0.0, 0.0)
    idx = 1
    ring = 1
    while idx < len(ordered):
        cap = max(6, ring * 8)
        batch = ordered[idx : idx + cap]
        radius = ring * 155.0
        for j, nid in enumerate(batch):
            angle = (2.0 * math.pi * j) / len(batch)
            coords[nid] = (math.cos(angle) * radius, math.sin(angle) * radius)
        idx += len(batch)
        ring += 1
    return coords


def _anchored_force_layout(
    node_ids: list[str],
    edges: list[tuple[str, str]],
    anchor_coords: dict[str, tuple[float, float]],
) -> dict[str, dict[str, float]]:
    """Keep surviving nodes pinned at anchor_coords and place only new nodes near neighbors."""
    out: dict[str, dict[str, float]] = {}
    adj: dict[str, list[str]] = defaultdict(list)
    for u, v in edges:
        if u != v:
            adj[u].append(v)
            adj[v].append(u)

    unanchored: list[str] = []
    for nid in node_ids:
        if nid in anchor_coords:
            ax, ay = anchor_coords[nid]
            if not (math.isfinite(ax) and math.isfinite(ay)):
                ax, ay = 0.0, 0.0
            out[nid] = {"x": round(float(ax), 2), "y": round(float(ay), 2)}
        else:
            unanchored.append(nid)

    if not unanchored:
        return out

    # Fallback ring around centroid of anchored nodes for completely disconnected new nodes
    if out:
        cx = sum(p["x"] for p in out.values()) / len(out)
        cy = sum(p["y"] for p in out.values()) / len(out)
    else:
        cx, cy = 0.0, 0.0

    for idx, nid in enumerate(unanchored):
        nbr_pts = [
            (out[nb]["x"], out[nb]["y"])
            for nb in adj.get(nid, [])
            if nb in out
        ]
        angle = 2.0 * math.pi * idx / max(len(unanchored), 1)
        if nbr_pts:
            mx = sum(p[0] for p in nbr_pts) / len(nbr_pts)
            my = sum(p[1] for p in nbr_pts) / len(nbr_pts)
            offset = 75.0
            nx = mx + math.cos(angle) * offset
            ny = my + math.sin(angle) * offset
        else:
            offset = 180.0
            nx = cx + math.cos(angle) * offset
            ny = cy + math.sin(angle) * offset
        if not (math.isfinite(nx) and math.isfinite(ny)):
            nx, ny = 0.0, 0.0
        out[nid] = {"x": round(nx, 2), "y": round(ny, 2)}

    return out


def compute_graph_layouts(
    node_ids: list[str],
    edges: list[tuple[str, str]],
    *,
    engine: str = "auto",
    layouts: tuple[str, ...] | None = None,
    anchor_coords: dict[str, tuple[float, float]] | None = None,
) -> dict[str, dict[str, dict[str, float]]]:
    """Pre-compute requested layout presets (default: force, hierarchical, concentric)."""
    requested = layouts if layouts is not None else ("force", "hierarchical", "concentric")
    sorted_ids = sorted(node_ids)
    use_igraph = HAS_IGRAPH and engine in {"auto", "igraph"}
    result: dict[str, dict[str, dict[str, float]]] = {}

    if "force" in requested:
        if anchor_coords:
            result["force"] = _anchored_force_layout(sorted_ids, edges, anchor_coords)
        else:
            raw_force = (
                _force_layout_igraph(sorted_ids, edges)
                if use_igraph
                else _force_layout_scipy(sorted_ids, edges)
            )
            result["force"] = _normalize_coords(raw_force)

    if "hierarchical" in requested:
        raw_hier = (
            _hierarchical_layout_igraph(sorted_ids, edges)
            if use_igraph
            else _hierarchical_layout(sorted_ids, edges)
        )
        result["hierarchical"] = _normalize_coords(raw_hier)

    if "concentric" in requested:
        degrees: dict[str, int] = {nid: 0 for nid in sorted_ids}
        for u, v in edges:
            if u in degrees:
                degrees[u] += 1
            if v in degrees:
                degrees[v] += 1
        raw_conc = _concentric_layout(sorted_ids, degrees)
        result["concentric"] = _normalize_coords(raw_conc)

    return result


def compute_meta_graph_layout(
    slugs: list[str],
    xref_edges: list[tuple[str, str]],
) -> dict[str, dict[str, float]]:
    """Compute preset coordinates for Level 0 Meta-Graph hubs."""
    sorted_slugs = sorted(slugs)
    if not sorted_slugs:
        return {}
    if len(sorted_slugs) == 1:
        return {sorted_slugs[0]: {"x": 0.0, "y": 0.0}}
    raw = _force_layout_scipy(sorted_slugs, xref_edges)
    return _normalize_coords(raw, width=900.0, height=600.0)


def compute_overview_cluster_offsets(slugs: list[str]) -> dict[str, tuple[float, float]]:
    """Assign non-overlapping spatial cluster centers for the Overview Supergraph."""
    sorted_slugs = sorted(slugs)
    n = len(sorted_slugs)
    if n == 0:
        return {}
    if n == 1:
        return {sorted_slugs[0]: (0.0, 0.0)}
    cols = max(1, math.ceil(math.sqrt(n)))
    spacing_x = 1550.0
    spacing_y = 1150.0
    offsets: dict[str, tuple[float, float]] = {}
    for i, slug in enumerate(sorted_slugs):
        r, c = divmod(i, cols)
        offsets[slug] = (c * spacing_x, r * spacing_y)
    return offsets
