//! Accurate v5 workspace guides rendered safely inside <dialog id="info-dialog">.

import { el, replaceChildrenSafe } from "./safe_dom.js";

const GUIDES = {
  graph: {
    title: "Graph Observatory",
    sections: [
      {
        heading: "Modes",
        body: "Switch between Catalog (partition overview cards + KPIs), Universe (combined cross-partition KGB1 layout), and Partition (single graph deep-dive).",
      },
      {
        heading: "Layouts & Color-By",
        body: "Choose Force (WCC shelf-packed Barnes-Hut), Hierarchical (Sugiyama layered DAG), Radial (centrality concentric), or Clustered (Louvain communities). Color nodes by Entity Type, Community, PageRank, Betweenness, Confidence, or Status.",
      },
      {
        heading: "Subgraph Analysis",
        body: "Inspect k-hop Ego neighborhoods (1–4 hops, both/out/in) and run Shortest Path using Unweighted Bidirectional BFS or Confidence-Weighted Dijkstra (-ln(confidence)). Scrub temporal state with the as_of date filter.",
      },
      {
        heading: "Shortcuts & Renderer",
        body: "Press Ctrl+K / Cmd+K for BM25F search, +/- to zoom, 0 to fit, and arrow keys to pan. Toggle between GPU-instanced WebGL2 SDF shaders and the HiDPI Canvas2D fallback at any time.",
      },
    ],
  },
  data: {
    title: "Data, Diagnostics & Schema",
    sections: [
      {
        heading: "Records",
        body: "Browse nodes, edges, and conflicts in a recycled-row virtual table with live filtering and sorting. Full record JSON is hydrated lazily from the LZ4 property slab.",
      },
      {
        heading: "Diagnostics",
        body: "Unified structural, schema, Gregorian date, validity window, epistemic contradiction, orphan, and dangling-edge validation checks. Click any finding to jump directly to the graph node.",
      },
      {
        heading: "Schema & Archive",
        body: "Schema v2.0.0 displays live observed counts and palette mappings (with legacy isomorphic_to read alias -> analogous_to). Archive previews historical snapshots and computes live structural diffs read-only.",
      },
    ],
  },
  insights: {
    title: "Graph Science & Epistemic Insights",
    sections: [
      {
        heading: "Directed Confidence-Weighted PageRank",
        body: "Computes importance over active, non-refuted edges with proper dangling-node mass redistribution and L1 convergence checks.",
      },
      {
        heading: "Louvain Communities & Modularity (Q)",
        body: "Deterministic multi-level Louvain clustering maximizes modularity Q. Click any community row to isolate it on the Graph canvas.",
      },
      {
        heading: "Centrality & Structural Resilience",
        body: "Brandes Betweenness centrality (exact for <=1,500 nodes, 128-pivot sampled above), iterative Tarjan bridges and articulation points, and Watts-Strogatz clustering coefficients identify structural bottlenecks.",
      },
      {
        heading: "Epistemic Calibration",
        body: "Detects opposing asserted/refuted polarities, unflagged contradicts edges, supersession anomalies, causal cycles, and confidence/evidence-tier distributions.",
      },
    ],
  },
};

export function showWorkspaceGuide(workspace = "graph") {
  const dlg = document.getElementById("info-dialog");
  const titleEl = document.getElementById("info-modal-title");
  const bodyEl = document.getElementById("info-modal-body");
  if (!dlg || !bodyEl) return;
  const info = GUIDES[workspace] || GUIDES.graph;
  if (titleEl) titleEl.textContent = info.title;
  replaceChildrenSafe(
    bodyEl,
    info.sections.map((sec) =>
      el(
        "div",
        { class: "panel-section" },
        el("h3", { class: "source-card-title" }, sec.heading),
        el("p", { class: "muted-note" }, sec.body),
      ),
    ),
  );
  if (!dlg.open) dlg.showModal();
}
