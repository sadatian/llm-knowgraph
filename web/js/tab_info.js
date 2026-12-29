// Collapsible per-tab documentation & usage guide blocks (collapsed by default).
// Strict CSP / safe DOM: uses safe_dom el() exclusively.

import { el } from "./safe_dom.js";

const TAB_GUIDES = {
  meta: {
    title: "Meta-Graph (Level 0)",
    summaryLabel: "About Meta-Graph",
    lead: "Top-level directory of every knowledge graph in the workspace, showing cross-graph links, node/edge counts, and uncompacted delta status at a glance.",
    sections: [
      {
        heading: "How to Use",
        items: [
          "Click any graph hub to inspect its metadata, counts, and health in the right-hand Inspector.",
          "Double-click a graph hub (or use the Active Graph selector in Controls) to drill into its Level 1 Big Image supergraph.",
          "Edges between hubs represent cross-graph references and shared entities.",
        ],
      },
      {
        heading: "Key Controls & Shortcuts",
        items: [
          "Press Ctrl+K anywhere to run cross-graph BM25 full-text search across all nodes, edges, and conflicts.",
          "Use Open Local Folder (WASM) or Google Drive in the top bar to switch read-only data sources without uploading files.",
          "Scroll or pinch to zoom; drag the background to pan; click Fit in Controls to recenter.",
        ],
      },
    ],
  },
  overview: {
    title: "Big Image (Level 1 Supergraph)",
    summaryLabel: "About Big Image",
    lead: "Clustered supergraph of the active knowledge graph, grouping nodes by type or community so large graphs stay legible and fast to navigate.",
    sections: [
      {
        heading: "How to Use",
        items: [
          "Click a cluster supernode to inspect its member breakdown and top hubs in the Inspector.",
          "Double-click any cluster supernode to open its detailed Level 2 Subgraph.",
          "Use AOT Preset Layout (Force, Hier, Ring) or Dynamic fCoSE / Dagre in Controls to reorganize the view.",
        ],
      },
      {
        heading: "Key Controls & Tips",
        items: [
          "Switch Canvas Renderer (Auto, Canvas2D, WebGL) in Controls when exploring very large graphs.",
          "Use the Filters panel to narrow by label/ID, hide superseded/retracted records, or isolate open conflicts.",
          "On touch screens, tap a node to reveal the bottom selection chip, then tap Inspect to open the drawer.",
        ],
      },
    ],
  },
  graph: {
    title: "Subgraph Explorer (Level 2)",
    summaryLabel: "About Subgraph",
    lead: "Detailed node-and-edge canvas for a selected cluster, ego neighborhood, search result, or historical delta replay snapshot.",
    sections: [
      {
        heading: "How to Use",
        items: [
          "Click any node or edge to lazy-hydrate its full properties, provenance, metrics, and raw JSONL in the Inspector.",
          "Use 1-Hop Ego (key 1) or 2-Hop Ego (key 2) to focus on the selected node's immediate neighborhood; press Esc to reset.",
          "Enter a target node ID in Shortest Path and click Find Path to highlight the shortest route from the selected node.",
        ],
      },
      {
        heading: "Truncation & Delta Overlays",
        items: [
          "Large subgraphs start with top-K hub truncation for speed; use the top HUD to switch ranking (degree vs. PageRank) or Load Full.",
          "Delta additions/edits and Delta Studio dry-run previews are highlighted directly on the canvas.",
        ],
      },
    ],
  },
  table: {
    title: "Table Explorer",
    summaryLabel: "About Table Explorer",
    lead: "High-speed virtualized tabular browser for inspecting, sorting, and filtering every node, edge, and conflict in the active graph.",
    sections: [
      {
        heading: "How to Use",
        items: [
          "Filter by record type (Nodes, Edges, Conflicts), status, delta state, or live text query.",
          "Click any column header (or press Enter/Space when focused) to sort ascending or descending.",
          "Click any row (or navigate with ArrowUp / ArrowDown + Enter) to open the full record in the Inspector.",
        ],
      },
      {
        heading: "Tips",
        items: [
          "Switch page size to All (up to 5,000 rows) to scroll smoothly through the virtualized table without pagination.",
          "Materialization mode (Folded Live vs. Canonical Base) is controlled in Delta Studio and reflected here.",
        ],
      },
    ],
  },
  audit: {
    title: "Hygiene Audit",
    summaryLabel: "About Hygiene Audit",
    lead: "Automated structural and semantic health report for the workspace, surfacing index drift, dangling references, open conflicts, and schema anomalies.",
    sections: [
      {
        heading: "What It Checks",
        items: [
          "Index drift between index.json and live graph/delta files on disk.",
          "Open or unresolved conflicts, low-confidence assertions, and superseded/retracted chains.",
          "Per-graph hygiene metrics and actionable issue lists.",
        ],
      },
      {
        heading: "Tips",
        items: [
          "Click any flagged record ID to inspect its provenance and raw JSONL.",
          "Use Refresh in the top bar (or Refresh Deltas in Delta Studio) after updating files to re-run incremental checks.",
        ],
      },
    ],
  },
  schema: {
    title: "Schema Explorer",
    summaryLabel: "About Schema Explorer",
    lead: "Interactive reference of node types, relationship predicates, property keys, and status distributions observed in the active graph.",
    sections: [
      {
        heading: "How to Use",
        items: [
          "Inspect the frequency and structure of node types and edge relations to understand the graph's ontology.",
          "Use observed types and predicates as a reference when composing new operations in Delta Studio.",
        ],
      },
    ],
  },
  archive: {
    title: "Archive Diff",
    summaryLabel: "About Archive Diff",
    lead: "Stem-grouped comparison of archived graph snapshots against current state, showing added, updated, and retired records over time.",
    sections: [
      {
        heading: "How to Use",
        items: [
          "Select an archive stem or snapshot pair to inspect structural deltas and record-level changes.",
          "Click record IDs to cross-check their current materialized state in the Inspector.",
        ],
      },
    ],
  },
  "delta-studio": {
    title: "Delta Studio (Live Deltas, Timeline & Draft Composer)",
    summaryLabel: "About Delta Studio",
    lead: "Unified workspace for live delta status, materialization mode, time-travel replay, and strictly read-only Schema v1.2.0 delta drafting.",
    sections: [
      {
        heading: "Live Deltas & Materialization",
        items: [
          "View live index drift status, trigger Refresh Deltas, or jump to Hygiene Audit.",
          "Toggle between Folded Live (canonical + uncompacted deltas) and Canonical Base, and control canvas delta highlighting.",
        ],
      },
      {
        heading: "Time-Travel Scrubber & Draft Composer",
        items: [
          "Drag the Time-Travel Scrubber to preview historical node/edge/conflict counts at any delta step and render that snapshot on the Canvas.",
          "Compose add/update/supersede/retract/conflict ops, run Validate & Dry-Run Fold with zero writes to storage, preview the diff on Canvas, and download the compiled .jsonl file.",
        ],
      },
    ],
  },
};

/**
 * Create a collapsible `<details>` guide block for a given view key.
 * Always collapsed by default (no `open` attribute).
 */
export function createTabInfoBlock(viewKey, { compact = false } = {}) {
  const info = TAB_GUIDES[viewKey] || {
    title: "View Guide",
    summaryLabel: "About this view",
    lead: "Inspect and navigate knowledge graph records in read-only mode.",
    sections: [],
  };

  const sectionNodes = info.sections.map((sec) =>
    el(
      "div",
      { class: "tab-info-section" },
      el("div", { class: "tab-info-heading" }, sec.heading),
      el(
        "ul",
        { class: "tab-info-list" },
        sec.items.map((item) => el("li", null, item)),
      ),
    ),
  );

  return el(
    "details",
    {
      class: compact ? "tab-info-details tab-info-compact" : "tab-info-details",
      dataset: { tabInfo: viewKey },
    },
    el(
      "summary",
      { class: "tab-info-summary" },
      el("span", { class: "tab-info-icon", "aria-hidden": "true" }, "ⓘ"),
      el("span", { class: "tab-info-label" }, compact ? "Guide" : info.summaryLabel),
    ),
    el(
      "div",
      { class: "tab-info-body" },
      el("div", { class: "tab-info-title" }, info.title),
      el("p", { class: "tab-info-lead" }, info.lead),
      ...sectionNodes,
    ),
  );
}
