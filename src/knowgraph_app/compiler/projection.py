"""Slim topology projection, meta_graph, overview_supergraph, and schema_compiled builders."""

from __future__ import annotations

from collections import defaultdict
from typing import Any

from knowgraph_app.compiler.fold import GraphState
from knowgraph_app.compiler.layout import (
    compute_graph_layouts,
    compute_meta_graph_layout,
    compute_overview_cluster_offsets,
)
from knowgraph_app.models import DEFAULT_SYMMETRIC_EDGE_TYPES, XREF_RE

LAYOUT_NAMES: tuple[str, ...] = ("force", "hierarchical", "concentric")

# Visual encoding palette for all 11 canonical schema v1.1.1 node types
NODE_VISUAL_PALETTE: dict[str, dict[str, str]] = {
    "method": {"shape": "round-rectangle", "color": "#38bdf8", "border": "#0284c7", "badge": "M"},
    "tool": {"shape": "hexagon", "color": "#a78bfa", "border": "#7c3aed", "badge": "T"},
    "concept": {"shape": "ellipse", "color": "#34d399", "border": "#059669", "badge": "C"},
    "dataset": {"shape": "barrel", "color": "#fbbf24", "border": "#d97706", "badge": "D"},
    "compound": {"shape": "diamond", "color": "#f472b6", "border": "#db2777", "badge": "X"},
    "claim": {"shape": "tag", "color": "#fb923c", "border": "#ea580c", "badge": "!"},
    "source": {"shape": "rectangle", "color": "#94a3b8", "border": "#475569", "badge": "S"},
    "event": {"shape": "star", "color": "#facc15", "border": "#ca8a04", "badge": "E"},
    "person": {"shape": "ellipse", "color": "#60a5fa", "border": "#2563eb", "badge": "P"},
    "org": {"shape": "octagon", "color": "#2dd4bf", "border": "#0d9488", "badge": "O"},
    "location": {"shape": "triangle", "color": "#c084fc", "border": "#9333ea", "badge": "L"},
}

EDGE_VISUAL_PALETTE: dict[str, dict[str, str]] = {
    "uses": {"color": "#60a5fa", "style": "solid"},
    "supports": {"color": "#34d399", "style": "solid"},
    "contradicts": {"color": "#f87171", "style": "dashed"},
    "failed_because": {"color": "#ef4444", "style": "dashed"},
    "supersedes": {"color": "#fbbf24", "style": "solid"},
    "isomorphic_to": {"color": "#c084fc", "style": "dotted"},
    "related_to": {"color": "#94a3b8", "style": "dotted"},
    "part_of": {"color": "#38bdf8", "style": "solid"},
    "produced_by": {"color": "#a78bfa", "style": "solid"},
    "interacts_with": {"color": "#f472b6", "style": "solid"},
    "alternative_to": {"color": "#fb923c", "style": "dashed"},
    "same_as_candidate": {"color": "#facc15", "style": "dotted"},
    "causes": {"color": "#f97316", "style": "solid"},
    "applies_to": {"color": "#2dd4bf", "style": "solid"},
}


def compile_schema_artifact(schema: dict[str, Any] | None) -> dict[str, Any]:
    """Build schema_compiled.json combining raw schema.json + dynamic visual legend."""
    raw = dict(schema or {})
    node_types = raw.get("node_types") or {}
    edge_types = raw.get("edge_types") or {}
    edge_dir = raw.get("edge_directionality") or {}

    node_styles: dict[str, dict[str, str]] = {}
    fallback_colors = ["#22d3ee", "#818cf8", "#4ade80", "#fb7185", "#fcd34d"]
    for idx, ntype in enumerate(sorted(set(NODE_VISUAL_PALETTE.keys()) | set(node_types.keys()))):
        if ntype in NODE_VISUAL_PALETTE:
            node_styles[ntype] = dict(NODE_VISUAL_PALETTE[ntype])
        else:
            c = fallback_colors[idx % len(fallback_colors)]
            node_styles[ntype] = {"shape": "round-rectangle", "color": c, "border": c, "badge": ntype[:1].upper()}

    edge_styles: dict[str, dict[str, str]] = {}
    for rel in sorted(set(EDGE_VISUAL_PALETTE.keys()) | set(edge_types.keys())):
        base = dict(EDGE_VISUAL_PALETTE.get(rel, {"color": "#94a3b8", "style": "solid"}))
        dir_spec = edge_dir.get(rel, {})
        base["dir"] = dir_spec.get("dir", "symmetric" if rel in DEFAULT_SYMMETRIC_EDGE_TYPES else "directed")
        base["pattern"] = dir_spec.get("pattern", "")
        edge_styles[rel] = base

    return {
        "schema_version": raw.get("schema_version", "1.1.1"),
        "raw": raw,
        "visual": {
            "node_styles": node_styles,
            "edge_styles": edge_styles,
        },
    }


def _extract_xrefs(state: GraphState) -> list[tuple[str, str, str]]:
    """Return list of (src_node_id, target_graph_id, target_node_id) from properties.xrefs."""
    out: list[tuple[str, str, str]] = []
    for nid, nrec in state.nodes.items():
        props = nrec.data.get("properties")
        if not isinstance(props, dict):
            continue
        xrefs = props.get("xrefs")
        if not isinstance(xrefs, list):
            continue
        for xref in xrefs:
            if not isinstance(xref, str):
                continue
            if XREF_RE.match(xref):
                _, rest = xref.split(":", 1)
                target_graph, target_node = rest.split(":", 1)
                out.append((nid, target_graph, target_node))
    return out


def hydrate_skeleton_layout(
    base_skeleton: dict[str, Any],
    coord_map: dict[str, list[int | float]],
    layout: str,
) -> dict[str, Any]:
    """Hydrate a compact {node_id: [x, y]} coord map onto a base 'force' skeleton."""
    hydrated_nodes: list[dict[str, Any]] = []
    for node in base_skeleton.get("nodes") or []:
        node_copy = dict(node)
        pt = coord_map.get(node["id"])
        if pt is not None and len(pt) >= 2:
            node_copy["x"] = pt[0]
            node_copy["y"] = pt[1]
        hydrated_nodes.append(node_copy)
    out = dict(base_skeleton)
    out["layout"] = layout
    out["nodes"] = hydrated_nodes
    return out


def build_slim_projections(
    state: GraphState,
    *,
    schema: dict[str, Any] | None,
    layout_engine: str = "auto",
    slug_hash: str = "",
    layouts: tuple[str, ...] | None = None,
    anchor_coords: dict[str, tuple[float, float]] | None = None,
    compact_secondary_layouts: bool = True,
) -> dict[str, dict[str, Any]]:
    """Build slim topology skeleton for 'force' and compact {id: [x, y]} maps for secondary layouts.

    When compact_secondary_layouts is True and 'force' is included alongside 'hierarchical' /
    'concentric', secondary layouts are emitted as compact {id: [x, y]} coordinate maps to cut
    on-disk cache size by ~60% (hydrated on demand by CacheReader).
    """
    requested = layouts if layouts is not None else LAYOUT_NAMES
    edge_dir = schema.get("edge_directionality") if schema else None
    symmetric_rels = (
        frozenset(
            rel
            for rel, spec in edge_dir.items()
            if isinstance(spec, dict) and spec.get("dir") == "symmetric"
        )
        if isinstance(edge_dir, dict)
        else DEFAULT_SYMMETRIC_EDGE_TYPES
    )

    open_conflict_refs: set[str] = set()
    for crec in state.conflicts.values():
        if crec.data.get("status") == "open":
            for ref in crec.data.get("refs") or []:
                open_conflict_refs.add(str(ref))

    degrees: dict[str, int] = {nid: 0 for nid in state.nodes}
    layout_edges: list[tuple[str, str]] = []
    for erec in state.edges.values():
        src = str(erec.data.get("src") or "")
        dst = str(erec.data.get("dst") or "")
        if src in degrees:
            degrees[src] += 1
        if dst in degrees:
            degrees[dst] += 1
        if src in state.nodes and dst in state.nodes:
            layout_edges.append((src, dst))

    computed_layouts = compute_graph_layouts(
        list(state.nodes.keys()),
        layout_edges,
        engine=layout_engine,
        layouts=requested,
        anchor_coords=anchor_coords,
    )

    # Shared compact base fields for nodes (default/null values omitted for byte efficiency)
    base_nodes: list[dict[str, Any]] = []
    for nid in sorted(state.nodes.keys()):
        nrec = state.nodes[nid]
        d = nrec.data
        props = d.get("properties") if isinstance(d.get("properties"), dict) else {}
        xrefs = props.get("xrefs") if isinstance(props.get("xrefs"), list) else []
        deg = degrees.get(nid, 0)
        ntype = str(d.get("type") or "concept")
        entry: dict[str, Any] = {
            "id": nid,
            "label": d.get("label", nid),
        }
        if not nid.startswith(f"{ntype}:"):
            entry["type"] = ntype
        if deg:
            entry["degree"] = deg
        status = d.get("status", "active")
        if status != "active":
            entry["status"] = status
        audit_status = props.get("audit_status")
        if audit_status:
            entry["audit_status"] = audit_status
        if nid in open_conflict_refs:
            entry["conflict_flag"] = True
        if nrec.delta_state != "base":
            entry["delta_state"] = nrec.delta_state
        if xrefs:
            entry["xref_count"] = len(xrefs)
        base_nodes.append(entry)

    # Shared compact edges (omit defaults: dir=directed, polarity=asserted, status=active, delta_state=base)
    slim_edges: list[dict[str, Any]] = []
    for eid in sorted(state.edges.keys()):
        erec = state.edges[eid]
        d = erec.data
        rel = str(d.get("rel") or "related_to")
        entry = {
            "id": eid,
            "src": d.get("src", ""),
            "dst": d.get("dst", ""),
            "rel": rel,
        }
        if rel in symmetric_rels:
            entry["dir"] = "symmetric"
        polarity = d.get("polarity", "asserted")
        if polarity != "asserted":
            entry["polarity"] = polarity
        status = d.get("status", "active")
        if status != "active":
            entry["status"] = status
        if eid in open_conflict_refs:
            entry["conflict_flag"] = True
        if erec.delta_state != "base":
            entry["delta_state"] = erec.delta_state
        slim_edges.append(entry)

    open_conflicts = sum(1 for c in state.conflicts.values() if c.data.get("status") == "open")
    m = state.meta.data
    meta_summary = {
        "graph_id": state.slug,
        "title": m.get("title", state.slug),
        "domain": m.get("domain", ""),
        "tags": m.get("tags") if isinstance(m.get("tags"), list) else [],
        "updated_at": m.get("updated_at") or m.get("created_at") or "",
        "node_count": len(state.nodes),
        "edge_count": len(state.edges),
        "conflict_count": len(state.conflicts),
        "open_conflict_count": open_conflicts,
        "delta_count": len(state.processed_deltas),
    }

    xref_list = [
        {"src_node": s, "target_graph": tg, "target_node": tn}
        for s, tg, tn in _extract_xrefs(state)
    ]

    emit_compact = compact_secondary_layouts and "force" in requested
    result: dict[str, dict[str, Any]] = {}
    for layout_name in requested:
        coord_map = computed_layouts.get(layout_name, {})
        if emit_compact and layout_name != "force":
            result[layout_name] = {
                bn["id"]: [
                    int(round(float(coord_map.get(bn["id"], {"x": 0.0, "y": 0.0})["x"]))),
                    int(round(float(coord_map.get(bn["id"], {"x": 0.0, "y": 0.0})["y"]))),
                ]
                for bn in base_nodes
            }
            continue
        nodes_for_layout: list[dict[str, Any]] = []
        for bn in base_nodes:
            pt = coord_map.get(bn["id"], {"x": 0.0, "y": 0.0})
            node_copy = dict(bn)
            node_copy["x"] = int(round(float(pt["x"])))
            node_copy["y"] = int(round(float(pt["y"])))
            nodes_for_layout.append(node_copy)
        payload: dict[str, Any] = {
            "graph_id": state.slug,
            "mode": state.mode,
            "layout": layout_name,
            "meta": meta_summary,
            "nodes": nodes_for_layout,
            "edges": slim_edges,
        }
        if xref_list:
            payload["xrefs"] = xref_list
        result[layout_name] = payload
    return result


def build_slim_projection(
    state: GraphState,
    *,
    schema: dict[str, Any] | None,
    layout_engine: str = "auto",
    slug_hash: str = "",
    layout_name: str = "force",
    layouts: tuple[str, ...] | None = None,
    anchor_coords: dict[str, tuple[float, float]] | None = None,
) -> dict[str, Any]:
    """Build a single slim topology skeleton (defaults to 'force' layout)."""
    requested = layouts if layouts is not None else (layout_name,)
    all_layouts = build_slim_projections(
        state,
        schema=schema,
        layout_engine=layout_engine,
        slug_hash=slug_hash,
        layouts=requested,
        anchor_coords=anchor_coords,
        compact_secondary_layouts=False,
    )
    if layout_name in all_layouts:
        return all_layouts[layout_name]
    return next(iter(all_layouts.values()))


def build_meta_graph(
    folded_projections: dict[str, dict[str, Any]],
    *,
    canonical_counts: dict[str, dict[str, int]],
    audit_summaries: dict[str, dict[str, Any]],
    index_data: dict[str, Any] | None,
    archive_count: int,
    meta_summaries: dict[str, str] | None = None,
) -> dict[str, Any]:
    """Build Level 0 Meta-Graph JSON (hubs, badges, cross-graph xref edges, index drift)."""
    index_by_slug: dict[str, dict[str, Any]] = {}
    if index_data and isinstance(index_data.get("graphs"), list):
        for entry in index_data["graphs"]:
            if isinstance(entry, dict) and entry.get("graph_id"):
                index_by_slug[str(entry["graph_id"])] = entry

    slugs = sorted(folded_projections.keys())
    xref_pair_counts: dict[tuple[str, str], list[dict[str, str]]] = defaultdict(list)

    for slug in slugs:
        proj = folded_projections[slug]
        for xr in proj.get("xrefs") or []:
            tg = xr["target_graph"]
            if tg != slug:
                xref_pair_counts[(slug, tg)].append(xr)

    layout_edges = [(s, t) for (s, t) in xref_pair_counts.keys() if t in folded_projections]
    hub_coords = compute_meta_graph_layout(slugs, layout_edges)

    hubs: list[dict[str, Any]] = []
    drift_items: list[dict[str, Any]] = []
    total_nodes = 0
    total_edges = 0
    total_conflicts = 0
    total_open_conflicts = 0
    total_deltas = 0

    for slug in slugs:
        proj = folded_projections[slug]
        meta = proj["meta"]
        can = canonical_counts.get(slug, {})
        aud = audit_summaries.get(slug, {})
        idx_entry = index_by_slug.get(slug)

        has_drift = False
        drift_reason = ""
        if idx_entry is None:
            has_drift = True
            drift_reason = "Missing from index.json"
        else:
            diffs = []
            if idx_entry.get("node_count") != meta["node_count"]:
                diffs.append(f"nodes {idx_entry.get('node_count')}->{meta['node_count']}")
            if idx_entry.get("edge_count") != meta["edge_count"]:
                diffs.append(f"edges {idx_entry.get('edge_count')}->{meta['edge_count']}")
            if idx_entry.get("conflict_count") != meta["conflict_count"]:
                diffs.append(f"conflicts {idx_entry.get('conflict_count')}->{meta['conflict_count']}")
            if diffs:
                has_drift = True
                drift_reason = ", ".join(diffs)

        if has_drift:
            drift_items.append({"graph_id": slug, "reason": drift_reason})

        total_nodes += meta["node_count"]
        total_edges += meta["edge_count"]
        total_conflicts += meta["conflict_count"]
        total_open_conflicts += meta["open_conflict_count"]
        total_deltas += meta["delta_count"]

        summary_txt = (meta_summaries or {}).get(slug, meta.get("summary", ""))
        hubs.append(
            {
                "id": slug,
                "title": meta["title"],
                "domain": meta["domain"],
                "summary": summary_txt,
                "tags": meta.get("tags", []),
                "updated_at": meta.get("updated_at", ""),
                "folded_counts": {
                    "nodes": meta["node_count"],
                    "edges": meta["edge_count"],
                    "conflicts": meta["conflict_count"],
                    "open_conflicts": meta["open_conflict_count"],
                    "deltas": meta["delta_count"],
                },
                "canonical_counts": can,
                "audit_status": aud.get("status", "pass"),
                "audit_fail_count": aud.get("fail_count", 0),
                "audit_warn_count": aud.get("warn_count", 0),
                "index_drift": has_drift,
                "index_drift_reason": drift_reason,
                "pos": hub_coords.get(slug, {"x": 0.0, "y": 0.0}),
            }
        )

    for idx_slug in sorted(set(index_by_slug.keys()) - set(slugs)):
        drift_items.append({"graph_id": idx_slug, "reason": "Listed in index.json but missing in graphs/"})

    inter_edges: list[dict[str, Any]] = []
    for (src_g, dst_g), items in sorted(xref_pair_counts.items()):
        inter_edges.append(
            {
                "id": f"meta_xref:{src_g}->{dst_g}",
                "src": src_g,
                "dst": dst_g,
                "count": len(items),
                "resolved": dst_g in folded_projections,
                "samples": items[:5],
            }
        )

    return {
        "kpis": {
            "graph_count": len(slugs),
            "total_nodes": total_nodes,
            "total_edges": total_edges,
            "total_conflicts": total_conflicts,
            "open_conflicts": total_open_conflicts,
            "uncompacted_deltas": total_deltas,
            "archive_files": archive_count,
            "xref_links": sum(e["count"] for e in inter_edges),
        },
        "index_drift": {
            "has_drift": len(drift_items) > 0,
            "items": drift_items,
        },
        "hubs": hubs,
        "edges": inter_edges,
    }


def build_overview_supergraph(
    folded_projections: dict[str, dict[str, Any]],
) -> dict[str, Any]:
    """Build merged 'Big Image' overview supergraph with disjoint cluster bounding boxes."""
    slugs = sorted(folded_projections.keys())
    offsets = compute_overview_cluster_offsets(slugs)

    clusters: list[dict[str, Any]] = []
    nodes: list[dict[str, Any]] = []
    edges: list[dict[str, Any]] = []
    existing_composite: set[str] = set()

    for slug in slugs:
        proj = folded_projections[slug]
        ox, oy = offsets.get(slug, (0.0, 0.0))
        cluster_id = f"cluster:{slug}"
        clusters.append(
            {
                "id": cluster_id,
                "graph_id": slug,
                "label": proj["meta"]["title"],
                "domain": proj["meta"]["domain"],
                "node_count": proj["meta"]["node_count"],
                "edge_count": proj["meta"]["edge_count"],
            }
        )
        for n in proj["nodes"]:
            cid = f"{slug}::{n['id']}"
            existing_composite.add(cid)
            if "x" in n and "y" in n:
                nx, ny = float(n["x"]), float(n["y"])
            else:
                fpos = n.get("pos", {}).get("force", {"x": 0.0, "y": 0.0})
                nx, ny = float(fpos.get("x", 0.0)), float(fpos.get("y", 0.0))
            nodes.append(
                {
                    "id": cid,
                    "graph_id": slug,
                    "record_id": n["id"],
                    "parent": cluster_id,
                    "type": n.get("type") or (n["id"].split(":", 1)[0] if ":" in n["id"] else "concept"),
                    "label": n["label"],
                    "status": n.get("status", "active"),
                    "audit_status": n.get("audit_status"),
                    "conflict_flag": bool(n.get("conflict_flag", False)),
                    "delta_state": n.get("delta_state", "base"),
                    "degree": n.get("degree", 0),
                    "x": round(nx + ox, 1),
                    "y": round(ny + oy, 1),
                }
            )
        for e in proj["edges"]:
            edges.append(
                {
                    "id": f"{slug}::{e['id']}",
                    "graph_id": slug,
                    "record_id": e["id"],
                    "src": f"{slug}::{e['src']}",
                    "dst": f"{slug}::{e['dst']}",
                    "rel": e["rel"],
                    "dir": e.get("dir", "directed"),
                    "polarity": e.get("polarity", "asserted"),
                    "status": e.get("status", "active"),
                    "delta_state": e.get("delta_state", "base"),
                    "is_xref": False,
                }
            )

    xref_idx = 0
    for slug in slugs:
        proj = folded_projections[slug]
        for xr in proj.get("xrefs") or []:
            src_c = f"{slug}::{xr['src_node']}"
            dst_c = f"{xr['target_graph']}::{xr['target_node']}"
            if src_c in existing_composite and dst_c in existing_composite:
                xref_idx += 1
                edges.append(
                    {
                        "id": f"xref_bridge:{xref_idx}",
                        "graph_id": slug,
                        "record_id": f"xref:{xr['target_graph']}:{xr['target_node']}",
                        "src": src_c,
                        "dst": dst_c,
                        "rel": "xref",
                        "dir": "directed",
                        "polarity": "asserted",
                        "status": "active",
                        "delta_state": "base",
                        "is_xref": True,
                    }
                )

    return {
        "graph_count": len(slugs),
        "clusters": clusters,
        "nodes": nodes,
        "edges": edges,
    }
