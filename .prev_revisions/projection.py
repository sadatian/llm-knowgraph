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
                # xref:<graph_id>:<type>:<slug>
                _, rest = xref.split(":", 1)
                target_graph, target_node = rest.split(":", 1)
                out.append((nid, target_graph, target_node))
    return out


def build_slim_projection(
    state: GraphState,
    *,
    schema: dict[str, Any] | None,
    layout_engine: str = "auto",
    slug_hash: str = "",
) -> dict[str, Any]:
    """Build slim topology skeleton (~80-90% smaller than raw JSONL) with preset x/y layouts."""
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

    # Identify nodes/edges referenced by open conflicts
    open_conflict_refs: set[str] = set()
    for crec in state.conflicts.values():
        if crec.data.get("status") == "open":
            for ref in crec.data.get("refs") or []:
                open_conflict_refs.add(str(ref))

    # Compute degrees and valid edge pairs for layout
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

    layouts = compute_graph_layouts(list(state.nodes.keys()), layout_edges, engine=layout_engine)

    slim_nodes: list[dict[str, Any]] = []
    for nid in sorted(state.nodes.keys()):
        nrec = state.nodes[nid]
        d = nrec.data
        props = d.get("properties") if isinstance(d.get("properties"), dict) else {}
        xrefs = props.get("xrefs") if isinstance(props.get("xrefs"), list) else []
        slim_nodes.append(
            {
                "id": nid,
                "type": d.get("type", "concept"),
                "label": d.get("label", nid),
                "status": d.get("status", "active"),
                "audit_status": props.get("audit_status"),
                "conflict_flag": nid in open_conflict_refs,
                "delta_state": nrec.delta_state,
                "degree": degrees.get(nid, 0),
                "xref_count": len(xrefs),
                "pos": {
                    "force": layouts["force"].get(nid, {"x": 0.0, "y": 0.0}),
                    "hierarchical": layouts["hierarchical"].get(nid, {"x": 0.0, "y": 0.0}),
                    "concentric": layouts["concentric"].get(nid, {"x": 0.0, "y": 0.0}),
                },
            }
        )

    slim_edges: list[dict[str, Any]] = []
    for eid in sorted(state.edges.keys()):
        erec = state.edges[eid]
        d = erec.data
        rel = str(d.get("rel") or "related_to")
        slim_edges.append(
            {
                "id": eid,
                "src": d.get("src", ""),
                "dst": d.get("dst", ""),
                "rel": rel,
                "dir": "symmetric" if rel in symmetric_rels else "directed",
                "polarity": d.get("polarity", "asserted"),
                "status": d.get("status", "active"),
                "conflict_flag": eid in open_conflict_refs,
                "delta_state": erec.delta_state,
            }
        )

    open_conflicts = sum(1 for c in state.conflicts.values() if c.data.get("status") == "open")
    m = state.meta.data
    meta_summary = {
        "graph_id": state.slug,
        "title": m.get("title", state.slug),
        "domain": m.get("domain", ""),
        "summary": m.get("summary", ""),
        "schema_version": m.get("schema_version", "1.1.1"),
        "node_count": len(state.nodes),
        "edge_count": len(state.edges),
        "conflict_count": len(state.conflicts),
        "open_conflict_count": open_conflicts,
        "delta_count": len(state.processed_deltas),
        "updated_at": m.get("updated_at", ""),
        "tags": m.get("tags", []),
        "open_questions": m.get("open_questions", []),
    }

    return {
        "graph_id": state.slug,
        "mode": state.mode,
        "slug_hash": slug_hash,
        "meta": meta_summary,
        "nodes": slim_nodes,
        "edges": slim_edges,
        "xrefs": [
            {"src_node": s, "target_graph": tg, "target_node": tn}
            for s, tg, tn in _extract_xrefs(state)
        ],
    }


def build_meta_graph(
    folded_projections: dict[str, dict[str, Any]],
    *,
    canonical_counts: dict[str, dict[str, int]],
    audit_summaries: dict[str, dict[str, Any]],
    index_data: dict[str, Any] | None,
    archive_count: int,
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

        hubs.append(
            {
                "id": slug,
                "title": meta["title"],
                "domain": meta["domain"],
                "summary": meta["summary"],
                "tags": meta["tags"],
                "updated_at": meta["updated_at"],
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

    # Also detect phantom entries in index.json that don't exist in graphs/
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
            fpos = n["pos"]["force"]
            nodes.append(
                {
                    "id": cid,
                    "graph_id": slug,
                    "record_id": n["id"],
                    "parent": cluster_id,
                    "type": n["type"],
                    "label": n["label"],
                    "status": n["status"],
                    "audit_status": n["audit_status"],
                    "conflict_flag": n["conflict_flag"],
                    "delta_state": n["delta_state"],
                    "degree": n["degree"],
                    "pos": {"x": round(fpos["x"] + ox, 2), "y": round(fpos["y"] + oy, 2)},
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
                    "dir": e["dir"],
                    "polarity": e["polarity"],
                    "status": e["status"],
                    "delta_state": e["delta_state"],
                    "is_xref": False,
                }
            )

    # Add cross-graph xref bridge edges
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
