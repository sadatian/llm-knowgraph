// Level 0 Meta-Graph, Global Overview Supergraph, and Level 1 Subgraph Canvas Engine

import { api, cancelHoverPrefetch, scheduleHoverPrefetch } from "./api.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";
import { appState } from "./state.js";
import { buildCytoscapeStyle } from "./styles_cy.js";

const DELTA_PREVIEW_DIFF_STYLES = [
  {
    selector: "node.delta-preview-added",
    style: {
      "border-style": "dashed",
      "border-width": 3,
      "border-color": "#22c55e",
    },
  },
  {
    selector: "edge.delta-preview-added",
    style: {
      "line-style": "dashed",
      "line-color": "#22c55e",
      "target-arrow-color": "#22c55e",
      width: 3,
    },
  },
  {
    selector: "node.delta-preview-updated",
    style: {
      "border-width": 3,
      "border-color": "#f59e0b",
    },
  },
  {
    selector: "edge.delta-preview-updated",
    style: {
      "line-color": "#f59e0b",
      "target-arrow-color": "#f59e0b",
      width: 3,
    },
  },
  {
    selector: "node.delta-preview-conflict",
    style: {
      "border-color": "#ef4444",
      "border-width": 3,
      "underlay-color": "#ef4444",
      "underlay-padding": 8,
      "underlay-opacity": 0.35,
    },
  },
  {
    selector: "edge.delta-preview-conflict",
    style: {
      "line-color": "#ef4444",
      "target-arrow-color": "#ef4444",
      width: 3.5,
      "underlay-color": "#ef4444",
      "underlay-padding": 4,
      "underlay-opacity": 0.35,
    },
  },
];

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

function resolveNodePos(n, layoutKey) {
  if (typeof n.x === "number" && typeof n.y === "number") {
    return { x: n.x, y: n.y };
  }
  return n.pos?.[layoutKey] || n.pos?.force || { x: 0, y: 0 };
}

let lastHighlightDelta = null;

function bindLodZoom(instance) {
  let prevHideEdge = null;
  let prevHideNode = null;
  const applyLod = () => {
    const z = instance.zoom();
    const hideEdge = z < 0.75;
    const hideNode = z < 0.35;
    if (hideEdge === prevHideEdge && hideNode === prevHideNode) return;
    instance.batch(() => {
      if (hideEdge !== prevHideEdge) {
        if (hideEdge) instance.edges().addClass("lod-hide-edge-label");
        else instance.edges().removeClass("lod-hide-edge-label");
        prevHideEdge = hideEdge;
      }
      if (hideNode !== prevHideNode) {
        if (hideNode) instance.nodes(".kg-node").addClass("lod-hide-node-label");
        else instance.nodes(".kg-node").removeClass("lod-hide-node-label");
        prevHideNode = hideNode;
      }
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
  lastHighlightDelta = null;
  if (typeof window.cytoscape !== "function") {
    if (container) {
      replaceChildrenSafe(
        container,
        el(
          "div",
          { class: "empty-state", style: "padding:32px;" },
          "Graph canvas library (Cytoscape.js) failed to load. Table, Audit, Deltas, Schema, Archive, and Delta Studio views remain fully operational."
        )
      );
    }
    setHud("Canvas unavailable (Cytoscape.js not loaded) — use Table / Audit / Deltas tabs");
    return null;
  }
  const t0 = performance.now();
  cy = window.cytoscape({
    container,
    elements,
    style: [...buildCytoscapeStyle(appState.schema), ...DELTA_PREVIEW_DIFF_STYLES],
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
  const hubIds = new Set();
  for (const hub of metaData.hubs || []) {
    hubIds.add(hub.id);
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
    if (!e.resolved || !hubIds.has(e.src) || !hubIds.has(e.dst)) continue;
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
  if (paintMs === null || !cy) return;
  setHud(`Level 0 Meta-Graph · ${(metaData.hubs || []).length} graph(s) · paint ${paintMs} ms · click hub to open · right-click for _meta`);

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
  const nodeIds = new Set();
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
    nodeIds.add(n.id);
    elements.push({
      group: "nodes",
      classes: "kg-node",
      data: {
        id: n.id,
        parent: n.parent,
        graph_id: n.graph_id,
        record_id: n.record_id,
        type: n.type || (String(n.id || "").includes(":") ? String(n.id).split(":")[0] : "concept"),
        label: n.label,
        status: n.status || "active",
        audit_status: n.audit_status || "",
        conflict_flag: n.conflict_flag ? 1 : 0,
        delta_state: n.delta_state || "base",
        degree: n.degree || 0,
      },
      position: resolveNodePos(n, "force"),
    });
  }
  let skippedDangling = 0;
  for (const e of overviewData.edges || []) {
    if (!nodeIds.has(e.src) || !nodeIds.has(e.dst)) {
      skippedDangling += 1;
      continue;
    }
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
        dir: e.dir || "directed",
        polarity: e.polarity || "asserted",
        status: e.status || "active",
        delta_state: e.delta_state || "base",
      },
    });
  }

  const paintMs = mountCy(elements, { hideEdgesOnViewport: (overviewData.edges || []).length > 300 });
  if (paintMs === null || !cy) return;
  const danglingNote = skippedDangling ? ` · ${skippedDangling} dangling skipped` : "";
  setHud(
    `Global Overview · ${overviewData.graph_count} graph(s) · ${(overviewData.nodes || []).length}N · ${(overviewData.edges || []).length - skippedDangling}E${danglingNote} · paint ${paintMs} ms`
  );

  cy.on("mouseover", "node.kg-node, edge", (evt) => {
    const d = evt.target.data();
    if (d.graph_id && d.record_id) {
      scheduleHoverPrefetch(
        `/api/v1/graphs/${encodeURIComponent(d.graph_id)}/records/${encodeURIComponent(d.record_id)}?mode=folded`,
        150
      );
    }
  });
  cy.on("mouseout", "node.kg-node, edge", () => cancelHoverPrefetch());

  cy.on("tap", "node.kg-node", (evt) => {
    const d = evt.target.data();
    callbacks.onInspectRecord(d.graph_id, d.record_id, "node", { ...d, _forceMode: "folded" });
  });
  cy.on("tap", "edge", (evt) => {
    const d = evt.target.data();
    if (d.graph_id && d.record_id) {
      callbacks.onInspectRecord(d.graph_id, d.record_id, "edge", { ...d, _forceMode: "folded" });
    }
  });
  cy.on("tap", "node.cluster-box", (evt) => {
    const slug = evt.target.data("graph_id");
    if (slug) callbacks.onOpenGraph(slug);
  });
}

export function renderSubgraph(skeleton) {
  const layoutKey = skeleton.layout || appState.layout || "force";
  const hlClass = appState.highlightDelta ? " delta-hl" : "";
  const isReplay = typeof skeleton.up_to_delta === "number";
  const inspectMode = isReplay ? "folded" : skeleton.mode;
  const elements = [];
  const nodeIds = new Set();

  for (const n of skeleton.nodes || []) {
    nodeIds.add(n.id);
    elements.push({
      group: "nodes",
      classes: `kg-node${hlClass}`,
      data: {
        id: n.id,
        type: n.type || (String(n.id || "").includes(":") ? String(n.id).split(":")[0] : "concept"),
        label: n.label,
        status: n.status || "active",
        audit_status: n.audit_status || "",
        conflict_flag: n.conflict_flag ? 1 : 0,
        delta_state: n.delta_state || "base",
        degree: n.degree || 0,
        xref_count: n.xref_count || 0,
      },
      position: resolveNodePos(n, layoutKey),
    });
  }

  let skippedDangling = 0;
  for (const e of skeleton.edges || []) {
    if (!nodeIds.has(e.src) || !nodeIds.has(e.dst)) {
      skippedDangling += 1;
      continue;
    }
    elements.push({
      group: "edges",
      classes: hlClass.trim(),
      data: {
        id: e.id,
        source: e.src,
        target: e.dst,
        rel: e.rel,
        dir: e.dir || "directed",
        polarity: e.polarity || "asserted",
        status: e.status || "active",
        conflict_flag: e.conflict_flag ? 1 : 0,
        delta_state: e.delta_state || "base",
      },
    });
  }

  const paintMs = mountCy(elements, { hideEdgesOnViewport: (skeleton.edges || []).length > 300 });
  if (paintMs === null || !cy) return;
  const danglingNote = skippedDangling ? ` · ⚠ ${skippedDangling} dangling edge(s) skipped` : "";
  const replayNote = isReplay ? ` · replay Δ${skeleton.up_to_delta}/${skeleton.total_deltas}` : "";
  setHud(
    `${skeleton.graph_id} (${skeleton.mode})${replayNote} · ${skeleton.nodes.length}N · ${skeleton.edges.length - skippedDangling}E${danglingNote} · preset:${layoutKey} · paint ${paintMs} ms`
  );

  // 150ms hover-intent lazy hydration prefetch
  cy.on("mouseover", "node.kg-node, edge", (evt) => {
    const rid = evt.target.id();
    scheduleHoverPrefetch(
      `/api/v1/graphs/${encodeURIComponent(skeleton.graph_id)}/records/${encodeURIComponent(rid)}?mode=${inspectMode}`,
      150
    );
  });
  cy.on("mouseout", "node.kg-node, edge", () => cancelHoverPrefetch());

  cy.on("tap", "node.kg-node", (evt) => {
    const d = evt.target.data();
    callbacks.onInspectRecord(skeleton.graph_id, d.id, "node", { ...d, _forceMode: inspectMode });
  });
  cy.on("tap", "edge", (evt) => {
    const d = evt.target.data();
    callbacks.onInspectRecord(skeleton.graph_id, d.id, "edge", { ...d, _forceMode: inspectMode });
  });

  applyCanvasFilters();
}

export async function switchPresetLayout(layoutKey) {
  if (!cy || !appState.activeSlug) return;
  let skel = appState.currentSkeleton;
  const isReplay = skel && typeof skel.up_to_delta === "number";
  // Replay snapshots already include all 3 preset coordinates in `pos`; avoid clobbering replay with live skeleton
  if (!isReplay && (!skel || skel.layout !== layoutKey)) {
    try {
      skel = await api.skeleton(appState.activeSlug, appState.mode, layoutKey);
      appState.currentSkeleton = skel;
    } catch {
      return;
    }
  }
  const posMap = new Map();
  for (const n of skel.nodes || []) {
    posMap.set(n.id, resolveNodePos(n, layoutKey));
  }
  cy.batch(() => {
    cy.nodes(".kg-node").forEach((ele) => {
      const p = posMap.get(ele.id());
      if (p) ele.position(p);
    });
  });
  cy.fit(undefined, 36);
}

const DYNAMIC_LAYOUT_SCRIPTS = {
  fcose: [
    "/static/vendor/layout-base.js",
    "/static/vendor/cose-base.js",
    "/static/vendor/cytoscape-fcose.js",
  ],
  dagre: [
    "/static/vendor/dagre.min.js",
    "/static/vendor/cytoscape-dagre.js",
  ],
};

const scriptLoadPromises = new Map();
const layoutLoadPromises = new Map();

function loadScriptOnce(src) {
  if (scriptLoadPromises.has(src)) {
    return scriptLoadPromises.get(src);
  }
  const existing = document.querySelector(`script[src="${src}"]`);
  if (existing && existing.dataset.loaded === "true") {
    const resolved = Promise.resolve();
    scriptLoadPromises.set(src, resolved);
    return resolved;
  }
  const promise = new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = src;
    script.async = false;
    script.addEventListener("load", () => {
      script.dataset.loaded = "true";
      resolve();
    });
    script.addEventListener("error", () => {
      scriptLoadPromises.delete(src);
      script.remove();
      reject(new Error(`Failed to load layout script: ${src}`));
    });
    document.head.appendChild(script);
  });
  scriptLoadPromises.set(src, promise);
  return promise;
}

function ensureDynamicLayoutLoaded(name) {
  const scripts = DYNAMIC_LAYOUT_SCRIPTS[name];
  if (!scripts) {
    return Promise.reject(new Error(`Unknown dynamic layout: ${name}`));
  }
  if (layoutLoadPromises.has(name)) {
    return layoutLoadPromises.get(name);
  }
  const promise = (async () => {
    for (const src of scripts) {
      await loadScriptOnce(src);
    }
    // Browser UMD builds auto-register on window.cytoscape; explicitly ensure registration as a safeguard.
    if (typeof window.cytoscape?.use === "function") {
      if (name === "fcose" && typeof window.cytoscapeFcose === "function") {
        window.cytoscape.use(window.cytoscapeFcose);
      } else if (name === "dagre" && typeof window.cytoscapeDagre === "function") {
        window.cytoscape.use(window.cytoscapeDagre);
      }
    }
  })().catch((err) => {
    layoutLoadPromises.delete(name);
    throw err;
  });
  layoutLoadPromises.set(name, promise);
  return promise;
}

export async function runDynamicLayout(name) {
  if (!cy) return;
  const opts =
    name === "fcose"
      ? { name: "fcose", animate: true, animationDuration: 450, randomize: false, idealEdgeLength: 110 }
      : { name: "dagre", animate: true, animationDuration: 400, rankDir: "TB", nodeSep: 45 };
  try {
    if (!layoutLoadPromises.has(name)) {
      setHud(`Loading ${name === "fcose" ? "fCoSE" : "Dagre"} layout plugin...`);
    }
    await ensureDynamicLayoutLoaded(name);
    cy.layout(opts).run();
  } catch {
    // Graceful fallback if vendored layout extension fails to load
    setHud(`Fallback to built-in CoSE layout (${name} unavailable)`);
    cy.layout({ name: "cose", animate: true, animationDuration: 350 }).run();
  }
}

export function applyCanvasFilters() {
  if (!cy || appState.view !== "graph") return;
  const q = (appState.localFilter || "").trim().toLowerCase();
  const hlDelta = Boolean(appState.highlightDelta);
  cy.batch(() => {
    if (hlDelta !== lastHighlightDelta) {
      cy.elements().removeClass("delta-hl");
      if (hlDelta) {
        cy.elements().addClass("delta-hl");
      }
      lastHighlightDelta = hlDelta;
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

export function focusElement(recordId, slug = null) {
  if (!cy) return;
  let ele = cy.getElementById(recordId);
  if ((!ele || ele.length === 0) && slug) {
    ele = cy.getElementById(`${slug}::${recordId}`);
  }
  if (ele && ele.length > 0) {
    cy.elements().unselect();
    ele.select();
    cy.animate({ center: { eles: ele }, zoom: Math.max(cy.zoom(), 1.15) }, { duration: 220 });
  }
}

/**
 * Highlight dry-run Delta Studio preview diffs directly on the Cytoscape canvas:
 * - additions: green dashed border/line
 * - updates/supersessions: amber border/line
 * - conflicts: red halo/underlay
 */
export function clearDeltaPreviewDiff() {
  if (!cy) return;
  cy.batch(() => {
    cy.elements(".delta-preview-added, .delta-preview-updated, .delta-preview-conflict")
      .removeClass("delta-preview-added delta-preview-updated delta-preview-conflict");
    cy.elements("[data-delta-preview='true']").remove();
  });
}

export function applyDeltaPreviewDiff(preview) {
  if (!cy || !preview || typeof preview !== "object") return;
  clearDeltaPreviewDiff();
  const added = Array.isArray(preview.added_ids) ? preview.added_ids : [];
  const updated = Array.isArray(preview.updated_ids) ? preview.updated_ids : [];
  const conflicts = Array.isArray(preview.conflict_ids) ? preview.conflict_ids : [];
  cy.batch(() => {
    for (const id of added) {
      const ele = cy.getElementById(id);
      if (ele && ele.length > 0) ele.addClass("delta-preview-added");
    }
    for (const id of updated) {
      const ele = cy.getElementById(id);
      if (ele && ele.length > 0) ele.addClass("delta-preview-updated");
    }
    for (const id of conflicts) {
      const ele = cy.getElementById(id);
      if (ele && ele.length > 0) ele.addClass("delta-preview-conflict");
    }
  });
}
