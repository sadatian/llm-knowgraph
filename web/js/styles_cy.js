// Schema-driven Cytoscape.js stylesheet + LOD semantic zoom thresholds
// Precedence order: base shapes/types -> schema dynamic type/rel styles -> semantic overrides (dead/refuted/conflict/delta) -> selection/path/LOD

export function buildCytoscapeStyle(schemaCompiled) {
  const nodeStyles = schemaCompiled?.visual?.node_styles || {};
  const edgeStyles = schemaCompiled?.visual?.edge_styles || {};

  const sheet = [
    // Level 0 Hub Nodes
    {
      selector: "node.meta-hub",
      style: {
        shape: "round-rectangle",
        width: 210,
        height: 76,
        "background-color": "#1e293b",
        "border-width": 2.5,
        "border-color": "#38bdf8",
        label: "data(label)",
        "text-valign": "center",
        "text-halign": "center",
        "text-wrap": "wrap",
        "text-max-width": 190,
        color: "#f8fafc",
        "font-size": 12,
        "font-weight": 700,
      },
    },
    {
      selector: "node.meta-hub[audit_status = 'warn']",
      style: { "border-color": "#fbbf24" },
    },
    {
      selector: "node.meta-hub[audit_status = 'fail']",
      style: { "border-color": "#f87171" },
    },
    // Compound cluster containers in Overview Supergraph
    {
      selector: "node.cluster-box",
      style: {
        shape: "round-rectangle",
        "background-color": "#111827",
        "background-opacity": 0.45,
        "border-width": 1.5,
        "border-style": "dashed",
        "border-color": "#334155",
        label: "data(label)",
        "text-valign": "top",
        "text-halign": "center",
        "text-margin-y": -8,
        color: "#94a3b8",
        "font-size": 13,
        "font-weight": 700,
        padding: 26,
      },
    },
    // Base Level 1 Domain Nodes
    {
      selector: "node.kg-node",
      style: {
        width: "mapData(degree, 0, 15, 34, 62)",
        height: "mapData(degree, 0, 15, 34, 62)",
        "background-color": "#38bdf8",
        "border-width": 2,
        "border-color": "#0284c7",
        label: "data(label)",
        "text-valign": "bottom",
        "text-margin-y": 5,
        "text-wrap": "wrap",
        "text-max-width": 125,
        color: "#e2e8f0",
        "font-size": 10.5,
        "text-outline-color": "#0b1120",
        "text-outline-width": 2,
      },
    },
    // Base Edges
    {
      selector: "edge",
      style: {
        width: 1.8,
        "line-color": "#64748b",
        "target-arrow-color": "#64748b",
        "curve-style": "bezier",
        label: "data(rel)",
        "font-size": 9,
        color: "#94a3b8",
        "text-rotation": "autorotate",
        "text-background-color": "#0b1120",
        "text-background-opacity": 0.75,
        "text-background-padding": 2,
      },
    },
    {
      selector: "edge[dir = 'directed']",
      style: { "target-arrow-shape": "triangle", "arrow-scale": 0.9 },
    },
    {
      selector: "edge[dir = 'symmetric']",
      style: { "target-arrow-shape": "none", "source-arrow-shape": "none" },
    },
  ];

  // Dynamically inject schema node_type styles BEFORE alert/status/selection overrides
  for (const [ntype, st] of Object.entries(nodeStyles)) {
    sheet.push({
      selector: `node.kg-node[type = '${ntype}']`,
      style: {
        shape: st.shape || "ellipse",
        "background-color": st.color || "#38bdf8",
        "border-color": st.border || "#0284c7",
      },
    });
  }

  // Dynamically inject schema edge_type styles BEFORE refuted/conflict/delta/selection overrides
  for (const [rel, st] of Object.entries(edgeStyles)) {
    sheet.push({
      selector: `edge[rel = '${rel}']`,
      style: {
        "line-color": st.color || "#64748b",
        "target-arrow-color": st.color || "#64748b",
        "line-style": st.style || "solid",
      },
    });
  }

  // High-priority semantic status, polarity, conflict, delta, selection, path & LOD rules
  sheet.push(
    {
      selector: "node.kg-node[audit_status = 'dead']",
      style: {
        opacity: 0.48,
        "border-style": "dashed",
        "border-color": "#ef4444",
      },
    },
    {
      selector: "node.kg-node[status = 'superseded'], node.kg-node[status = 'retracted']",
      style: { opacity: 0.42, "border-style": "dotted" },
    },
    {
      selector: "node.kg-node[conflict_flag = 1]",
      style: {
        "border-width": 4,
        "border-color": "#f87171",
        "overlay-color": "#f87171",
        "overlay-opacity": 0.14,
      },
    },
    {
      selector: "node.delta-hl[delta_state = 'added']",
      style: { "border-width": 3.5, "border-color": "#22d3ee" },
    },
    {
      selector: "node.delta-hl[delta_state = 'updated'], node.delta-hl[delta_state = 'status_changed']",
      style: { "border-width": 3.5, "border-color": "#facc15" },
    },
    {
      selector: "edge[polarity = 'refuted']",
      style: {
        "line-color": "#ef4444",
        "target-arrow-color": "#ef4444",
        "line-style": "dashed",
        "target-arrow-shape": "tee",
      },
    },
    {
      selector: "edge[status = 'superseded'], edge[status = 'retracted']",
      style: { opacity: 0.35, "line-style": "dotted" },
    },
    {
      selector: "edge[conflict_flag = 1]",
      style: { "line-color": "#f87171", "target-arrow-color": "#f87171", width: 2.8 },
    },
    {
      selector: "edge.delta-hl[delta_state = 'added']",
      style: { "line-color": "#22d3ee", "target-arrow-color": "#22d3ee", width: 2.6 },
    },
    {
      selector: "edge.delta-hl[delta_state = 'updated'], edge.delta-hl[delta_state = 'status_changed']",
      style: { "line-color": "#facc15", "target-arrow-color": "#facc15", width: 2.6 },
    },
    {
      selector: "edge.xref-edge",
      style: {
        "line-color": "#c084fc",
        "target-arrow-color": "#c084fc",
        "line-style": "dashed",
        width: 2.4,
        "target-arrow-shape": "triangle",
      },
    },
    {
      selector: ":selected",
      style: {
        "border-width": 4,
        "border-color": "#ffffff",
        "line-color": "#ffffff",
        "target-arrow-color": "#ffffff",
        "z-index": 99,
      },
    },
    {
      selector: ".dimmed",
      style: { opacity: 0.14 },
    },
    {
      selector: ".highlighted",
      style: { opacity: 1, "z-index": 50 },
    },
    {
      selector: ".path-hl",
      style: {
        opacity: 1,
        "border-color": "#34d399",
        "border-width": 4,
        "line-color": "#34d399",
        "target-arrow-color": "#34d399",
        width: 3.5,
        "z-index": 80,
      },
    },
    {
      selector: ".lod-hide-edge-label",
      style: { label: "" },
    },
    {
      selector: ".lod-hide-node-label",
      style: { label: "" },
    }
  );

  return sheet;
}
