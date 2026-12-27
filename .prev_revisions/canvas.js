// Level 0 Meta-Graph, Global Overview Supergraph, and Level 1 Subgraph Canvas Engine

import { api, cancelHoverPrefetch, scheduleHoverPrefetch } from "./api.js";
import { appState } from "./state.js";
import { buildCytoscapeStyle } from "./styles_cy.js";

let cy = null;
let callbacks = {
  onOpenGraph: () => {},
  onInspectRecord: () => {},
  onInspectHub: () => {},
};

export function initCanvas(cbs) {
  callbacks = { ...callbacks, ...cbs };
}

export function getCy() {
  return cy;
}

function setHud(text) {
  const hud = document.getElementById("canvas-hud");
  if (hud) hud.textContent = text;
}

function bindLodZoom(instance) {
  const applyLod = () => {
    const z = instance.zoom();
    instance.batch(() => {
      if (z < 0.75) instance.edges().addClass("lod-hide-edge-label");
      else instance.edges().removeClass("lod-hide-edge-label");

      if (z < 0.35) instance.nodes(".kg-node").addClass("lod-hide-node-label");
      else instance.nodes(".kg-node").removeClass("lod-hide-node-label");
    });
  };
  instance.on("zoom", applyLod);
  applyLod();
}

function mountCy(elements, { hideEdgesOnViewport = false } = {}) {
  const container = document.getElementById("cy");
  if (cy) {
    cy.destroy();
    cy = null;
  }
  const t0 = performance.now();
  cy = window.cytoscape({
    container,
    elements,
    style: buildCytoscapeStyle(appState.schema),
    layout: { name: "preset", fit: true, padding: 36 },
    textureOnViewport: true,
    hideEdgesOnViewport,
    motionBlur: false,
    wheelSensitivity: 0.25,
  });
  bindLodZoom(cy);
  return Math.round((performance.now() - t0) * 10) / 10;
}

export function renderMetaGraph(metaData) {
  const elements = [];
  for (const hub of metaData.hubs || []) {
    const fc = hub.folded_counts || {};
    const label = `${hub.title}\n${fc.nodes || 0}N · ${fc.edges || 0}E · ${fc.deltas || 0}Δ`;
    elements.push({
      group: "nodes",
      classes: "meta-hub",
      data: {
        id: hub.id,
        label,
        audit_status: hub.audit_status || "pass",
        hub,
      },
      position: hub.pos || { x: 0, y: 0 },
    });
  }
  for (const e of metaData.edges || []) {
    if (!e.resolved) continue;
    elements.push({
      group: "edges",
      classes: "xref-edge",
      data: {
        id: e.id,
        source: e.src,
        target: e.dst,
        rel: `${e.count} xref${e.count > 1 ? "s" : ""}`,
        dir: "directed",
      },
    });
  }

  const paintMs = mountCy(elements);
  setHud(`Level 0 Meta-Graph · ${(metaData.hubs || []).length} graph(s) · paint ${paintMs} ms · click hub to open`);

  cy.on("mouseover", "node.meta-hub", (evt) => {
    const slug = evt.target.id();
    scheduleHoverPrefetch(
      `/api/v1/graphs/${encodeURIComponent(slug)}/skeleton?mode=${appState.mode}&layout=${appState.layout}`,
      150
    );
  });
  cy.on("mouseout", "node.meta-hub", () => cancelHoverPrefetch());

  cy.on("tap", "node.meta-hub", (evt) => {
    const slug = evt.target.id();
    callbacks.onOpenGraph(slug);
  });
  cy.on("cxttap", "node.meta-hub", (evt) => {
    const hub = evt.target.data("hub");
    callbacks.onInspectHub(hub);
  });
}

export function renderOverviewSupergraph(overviewData) {
  const elements = [];
  for (const cl of overviewData.clusters || []) {
    elements.push({
      group: "nodes",
      classes: "cluster-box",
      data: {
        id: cl.id,
        label: `${cl.label} (${cl.node_count}N / ${cl.edge_count}E)`,
        graph_id: cl.graph_id,
      },
    });
  }
  for (const n of overviewData.nodes || []) {
    elements.push({
      group: "nodes",
      classes: "kg-node",
      data: {
        id: n.id,
        parent: n.parent,
        graph_id: n.graph_id,
        record_id: n.record_id,
        type: n.type,
        label: n.label,
        status: n.status,
        audit_status: n.audit_status || "",
        conflict_flag: n.conflict_flag ? 1 : 0,
        delta_state: n.delta_state,
        degree: n.degree || 0,
      },
      position: n.pos || { x: 0, y: 0 },
    });
  }
  for (const e of overviewData.edges || []) {
    elements.push({
      group: "edges",
      classes: e.is_xref ? "xref-edge" : "",
      data: {
        id: e.id,
        source: e.src,
        target: e.dst,
        graph_id: e.graph_id,
        record_id: e.record_id,
        rel: e.rel,
        dir: e.dir,
        polarity: e.polarity,
        status: e.status,
        delta_state: e.delta_state,
      },
    });
  }

  const paintMs = mountCy(elements, { hideEdgesOnViewport: (overviewData.edges || []).length > 300 });
  setHud(
    `Global Overview · ${overviewData.graph_count} graph(s) · ${(overviewData.nodes || []).length}N · ${(overviewData.edges || []).length}E · paint ${paintMs} ms`
  );

  cy.on("tap", "node.kg-node", (evt) => {
    const d = evt.target.data();
    callbacks.onInspectRecord(d.graph_id, d.record_id, "node", d);
  });
  cy.on("tap", "node.cluster-box", (evt) => {
    const slug = evt.target.data("graph_id");
    if (slug) callbacks.onOpenGraph(slug);
  });
}

export function renderSubgraph(skeleton) {
  const layoutKey = appState.layout || "force";
  const hlClass = appState.highlightDelta ? " delta-hl" : "";
  const elements = [];

  for (const n of skeleton.nodes || []) {
    const pos = n.pos?.[layoutKey] || n.pos?.force || { x: 0, y: 0 };
    elements.push({
      group: "nodes",
      classes: `kg-node${hlClass}`,
      data: {
        id: n.id,
        type: n.type,
        label: n.label,
        status: n.status,
        audit_status: n.audit_status || "",
        conflict_flag: n.conflict_flag ? 1 : 0,
        delta_state: n.delta_state || "base",
        degree: n.degree || 0,
        xref_count: n.xref_count || 0,
      },
      position: pos,
    });
  }

  for (const e of skeleton.edges || []) {
    elements.push({
      group: "edges",
      classes: hlClass.trim(),
      data: {
        id: e.id,
        source: e.src,
        target: e.dst,
        rel: e.rel,
        dir: e.dir,
        polarity: e.polarity,
        status: e.status,
        conflict_flag: e.conflict_flag ? 1 : 0,
        delta_state: e.delta_state || "base",
      },
    });
  }

  const paintMs = mountCy(elements, { hideEdgesOnViewport: (skeleton.edges || []).length > 300 });
  setHud(
    `${skeleton.graph_id} (${skeleton.mode}) · ${skeleton.nodes.length}N · ${skeleton.edges.length}E · preset:${layoutKey} · paint ${paintMs} ms`
  );

  // 150ms hover-intent lazy hydration prefetch
  cy.on("mouseover", "node.kg-node, edge", (evt) => {
    const rid = evt.target.id();
    scheduleHoverPrefetch(
      `/api/v1/graphs/${encodeURIComponent(skeleton.graph_id)}/records/${encodeURIComponent(rid)}?mode=${skeleton.mode}`,
      150
    );
  });
  cy.on("mouseout", "node.kg-node, edge", () => cancelHoverPrefetch());

  cy.on("tap", "node.kg-node", (evt) => {
    const d = evt.target.data();
    callbacks.onInspectRecord(skeleton.graph_id, d.id, "node", d);
  });
  cy.on("tap", "edge", (evt) => {
    const d = evt.target.data();
    callbacks.onInspectRecord(skeleton.graph_id, d.id, "edge", d);
  });

  applyCanvasFilters();
}

export function switchPresetLayout(layoutKey) {
  if (!cy || !appState.currentSkeleton) return;
  const posMap = new Map();
  for (const n of appState.currentSkeleton.nodes || []) {
    posMap.set(n.id, n.pos?.[layoutKey] || n.pos?.force || { x: 0, y: 0 });
  }
  cy.batch(() => {
    cy.nodes(".kg-node").forEach((ele) => {
      const p = posMap.get(ele.id());
      if (p) ele.position(p);
    });
  });
  cy.fit(undefined, 36);
}

export function runDynamicLayout(name) {
  if (!cy) return;
  const opts =
    name === "fcose"
      ? { name: "fcose", animate: true, animationDuration: 450, randomize: false, idealEdgeLength: 110 }
      : { name: "dagre", animate: true, animationDuration: 400, rankDir: "TB", nodeSep: 45 };
  cy.layout(opts).run();
}

export function applyCanvasFilters() {
  if (!cy || appState.view !== "graph") return;
  const q = (appState.localFilter || "").trim().toLowerCase();
  cy.batch(() => {
    cy.elements().removeClass("delta-hl");
    if (appState.highlightDelta) {
      cy.elements().addClass("delta-hl");
    }

    cy.nodes(".kg-node").forEach((n) => {
      const d = n.data();
      let visible = true;
      if (appState.hiddenNodeTypes.has(d.type)) visible = false;
      if (appState.onlyConflicts && !d.conflict_flag) visible = false;
      if (appState.hideInactive && (d.status === "superseded" || d.status === "retracted")) visible = false;
      if (q && !d.id.toLowerCase().includes(q) && !String(d.label || "").toLowerCase().includes(q)) {
        visible = false;
      }
      n.style("display", visible ? "element" : "none");
    });

    cy.edges().forEach((e) => {
      const d = e.data();
      let visible =
        e.source().style("display") !== "none" && e.target().style("display") !== "none";
      if (appState.hideInactive && (d.status === "superseded" || d.status === "retracted")) {
        visible = false;
      }
      e.style("display", visible ? "element" : "none");
    });
  });
}

export function highlightSubset(nodeIds, edgeIds, cls = "highlighted") {
  if (!cy) return;
  const nSet = new Set(nodeIds);
  const eSet = new Set(edgeIds);
  cy.batch(() => {
    cy.elements().removeClass("highlighted path-hl").addClass("dimmed");
    cy.nodes().forEach((n) => {
      if (nSet.has(n.id())) n.removeClass("dimmed").addClass(cls);
    });
    cy.edges().forEach((e) => {
      if (eSet.has(e.id())) e.removeClass("dimmed").addClass(cls);
    });
  });
}

export function clearHighlights() {
  if (!cy) return;
  cy.batch(() => {
    cy.elements().removeClass("dimmed highlighted path-hl");
  });
}

export function focusElement(recordId) {
  if (!cy) return;
  const ele = cy.getElementById(recordId);
  if (ele && ele.length > 0) {
    cy.elements().unselect();
    ele.select();
    cy.animate({ center: { eles: ele }, zoom: Math.max(cy.zoom(), 1.15) }, { duration: 220 });
  }
}
