//! KnowGraph v5.0.0 — Main application orchestrator.
//! Wires `AppStore`, `ServerTransport`/`WorkerTransport`, GPU-first `GraphCanvas`,
//! rolling tab indicators, mobile `inert` drawers, and all workspaces (Graph · Data · Insights).

import { ServerTransport } from "./client.js";
import { renderDataSubtab } from "./data_views.js";
import { renderExplorerPanel } from "./explorer_panel.js";
import { initGDriveModal, openGDriveModal, refreshGDriveStatus } from "./gdrive_modal.js";
import {
  renderInspectorEmpty,
  renderInspectorError,
  renderInspectorLoading,
  renderInspectorRecord,
} from "./inspector.js";
import { renderInsightsView } from "./insights_view.js";
import { loadThemePreference, saveThemePreference } from "./persistence.js";
import { GraphCanvas } from "./renderer.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";
import { initSearchModal } from "./search_modal.js";
import { initSourcesModal } from "./sources_modal.js";
import { AppStore } from "./store.js";
import { initRollingTabIndicator } from "./tab_indicator.js";
import { showWorkspaceGuide } from "./tab_info.js";

const serverClient = new ServerTransport();
let activeClient = serverClient;
const store = new AppStore();

let graphCanvas = null;
let searchModal = null;
let cleanupDataView = () => {};
let cleanupInsightsView = () => {};
let toastTimer = 0;
let currentTopoAbort = null;
let currentGraphKey = "";
let tabIndicators = [];
let themePref = loadThemePreference();
const mobileQuery = window.matchMedia?.("(max-width: 1080px)");
const systemDarkQuery = window.matchMedia?.("(prefers-color-scheme: dark)");

// ---------------------------------------------------------------------------
// Utilities
// ---------------------------------------------------------------------------
function showToast(message, durationMs = 2400) {
  const toast = document.getElementById("status-toast");
  if (!toast || !message) return;
  toast.textContent = message;
  toast.classList.add("visible");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toast.classList.remove("visible"), durationMs);
}

function resolveEffectiveTheme(pref) {
  if (pref === "light" || pref === "dark") return pref;
  return systemDarkQuery?.matches ? "dark" : "light";
}

function applyTheme(pref) {
  themePref = pref;
  const eff = resolveEffectiveTheme(pref);
  document.documentElement.dataset.theme = eff;
  const btn = document.getElementById("btn-theme");
  if (btn) {
    const label = pref === "system" ? `System (${eff})` : eff;
    btn.title = `Theme: ${label} — click to cycle`;
    btn.setAttribute("aria-label", `Toggle color theme (current: ${label})`);
  }
  graphCanvas?.refreshTheme();
}

function cycleTheme() {
  let next;
  if (themePref === "system") {
    next = resolveEffectiveTheme("system") === "dark" ? "light" : "dark";
  } else {
    next = themePref === "dark" ? "light" : "dark";
  }
  saveThemePreference(next);
  applyTheme(next);
  showToast(`Theme: ${next}`);
}

function setSourceChip(label, isLocal) {
  const chip = document.getElementById("source-chip");
  if (!chip) return;
  chip.textContent = isLocal ? label || "Local (WASM)" : label || "Server";
  chip.classList.toggle("local", Boolean(isLocal));
}

function syncGraphSelects() {
  const graphs = store.state.catalog?.graphs || [];
  const activeId = store.state.activeGraphId || "";
  const ids = ["graph-select", "data-graph-select", "insights-graph-select"];
  for (const elId of ids) {
    const sel = document.getElementById(elId);
    if (!sel) continue;
    const includeAll = elId === "data-graph-select";
    replaceChildrenSafe(
      sel,
      includeAll ? el("option", { value: "", selected: !activeId }, "All graphs") : null,
      graphs.map((g) =>
        el(
          "option",
          { value: g.graph_id, selected: activeId === g.graph_id },
          `${g.title || g.graph_id} (${g.node_count})`,
        ),
      ),
    );
  }
}

function setDrawerState(drawerId, btnId, open) {
  const drawer = document.getElementById(drawerId);
  const btn = document.getElementById(btnId);
  if (!drawer) return;
  const isMobile = Boolean(mobileQuery?.matches);
  drawer.classList.toggle("open", Boolean(open && isMobile));
  if (isMobile) {
    drawer.inert = !open;
  } else {
    drawer.inert = false;
  }
  if (btn) btn.setAttribute("aria-expanded", String(Boolean(open && isMobile)));
}

function syncDrawersForViewport() {
  if (!mobileQuery?.matches) {
    setDrawerState("explorer-drawer", "btn-toggle-explorer", false);
    setDrawerState("inspector-drawer", "btn-toggle-inspector", false);
  } else {
    const exOpen = document.getElementById("explorer-drawer")?.classList.contains("open");
    const inOpen = document.getElementById("inspector-drawer")?.classList.contains("open");
    setDrawerState("explorer-drawer", "btn-toggle-explorer", Boolean(exOpen));
    setDrawerState("inspector-drawer", "btn-toggle-inspector", Boolean(inOpen));
  }
}

function updateClearFocusButton() {
  const btn = document.getElementById("btn-clear-focus");
  if (!btn) return;
  const hasFocus = Boolean(
    store.state.highlightNodes?.size ||
      store.state.isolatedCommunity !== null ||
      store.state.filterTypes.size > 0 ||
      store.state.filterStatuses.size > 0 ||
      (store.state.minConfidence || 0) > 0,
  );
  btn.classList.toggle("hidden", !hasFocus);
}

// ---------------------------------------------------------------------------
// Rendering & Data Loading
// ---------------------------------------------------------------------------
function renderCatalogOverlay() {
  const host = document.getElementById("catalog-overlay");
  if (!host) return;
  const catalog = store.state.catalog;
  if (!catalog || !Array.isArray(catalog.graphs) || !catalog.graphs.length) {
    replaceChildrenSafe(host, el("div", { class: "empty-state" }, "No graph partitions available."));
    return;
  }
  const kpis = catalog.kpis || {};
  const kpiStrip = el(
    "div",
    { class: "catalog-kpis" },
    [
      ["Partitions", kpis.graph_count ?? catalog.graphs.length],
      ["Total Nodes", Number(kpis.node_count ?? 0).toLocaleString()],
      ["Total Edges", Number(kpis.edge_count ?? 0).toLocaleString()],
      ["Open Conflicts", kpis.open_conflict_count ?? 0],
      ["Cross-Graph Links", kpis.cross_graph_links ?? 0],
    ].map(([label, value]) =>
      el(
        "div",
        { class: "kpi-card" },
        el("div", { class: "kpi-label" }, label),
        el("div", { class: "kpi-value" }, String(value)),
      ),
    ),
  );

  const cards = el(
    "div",
    { class: "catalog-grid" },
    catalog.graphs.map((g) => {
      const diagSt = g.diagnostics_status || "pass";
      const diagPill =
        diagSt === "fail" ? "pill pill-fail" : diagSt === "warn" ? "pill pill-warn" : "pill pill-ok";
      return el(
        "button",
        {
          type: "button",
          class: "catalog-card",
          onMouseEnter: () => activeClient.schedulePrefetch?.(g.graph_id),
          onClick: () => {
            store.patch({ activeGraphId: g.graph_id, graphMode: "partition", workspace: "graph" }, "open_graph");
            syncActiveTabs();
            loadGraphView({ morph: false });
          },
        },
        el(
          "div",
          { class: "btn-row" },
          el("h3", { class: "catalog-card-title" }, g.title || g.graph_id),
          el("span", { class: diagPill }, diagSt),
        ),
        g.domain ? el("div", { class: "muted-note" }, g.domain) : null,
        g.summary ? el("div", { class: "muted-note" }, String(g.summary).slice(0, 140)) : null,
        el(
          "div",
          { class: "btn-row" },
          el("span", { class: "pill pill-info tabular" }, `${g.node_count} nodes`),
          el("span", { class: "pill tabular" }, `${g.edge_count} edges`),
          el("span", { class: "pill tabular" }, `${g.community_count ?? 0} comm`),
          typeof g.modularity === "number"
            ? el("span", { class: "muted-note tabular" }, `Q ${g.modularity.toFixed(3)}`)
            : null,
        ),
      );
    }),
  );

  replaceChildrenSafe(host, kpiStrip, cards);
}

function updateCanvasHud(kgbData, truncated = false) {
  const hud = document.getElementById("canvas-hud");
  if (hud) {
    hud.textContent = kgbData
      ? `${kgbData.nodeCount.toLocaleString()} nodes · ${kgbData.edgeCount.toLocaleString()} edges`
      : "0 nodes · 0 edges";
  }
  const trunc = document.getElementById("canvas-truncation-hud");
  if (trunc) {
    if (truncated && store.state.maxNodes > 0) {
      trunc.textContent = `Showing top ${store.state.maxNodes.toLocaleString()} nodes (${store.state.rank})`;
      trunc.classList.remove("hidden");
    } else {
      trunc.classList.add("hidden");
    }
  }
}

function pushFiltersToCanvas() {
  const s = store.state;
  graphCanvas?.setFilters({
    types: s.filterTypes.size ? s.filterTypes : null,
    statuses: s.filterStatuses.size ? s.filterStatuses : null,
    minConfidence: s.minConfidence || 0,
    community: s.isolatedCommunity,
    highlightNodes: s.highlightNodes,
    highlightEdges: s.highlightEdges,
  });
  updateClearFocusButton();
}

function renderExplorer() {
  const host = document.getElementById("explorer-drawer");
  renderExplorerPanel(host, store.state, {
    onLayoutChange: (layout) => {
      store.patch({ layout }, "layout");
      loadGraphView({ morph: true, preserveCamera: true });
    },
    onColorByChange: (colorBy) => {
      store.patch({ colorBy }, "colorBy");
      graphCanvas?.setColorBy(colorBy);
    },
    onAsOfChange: (asOf) => {
      store.patch({ asOf }, "asOf");
      renderExplorer();
      loadGraphView({ morph: false, preserveCamera: true });
    },
    onMaxNodesChange: (maxNodes) => {
      store.patch({ maxNodes }, "maxNodes");
      loadGraphView({ morph: false, preserveCamera: false });
    },
    onMinConfidenceChange: (minConfidence) => {
      store.patch({ minConfidence }, "filter");
      pushFiltersToCanvas();
    },
    onToggleType: (t) => {
      const next = new Set(store.state.filterTypes);
      const present = store.state.currentTopology?.typeNames || [];
      if (next.size === 0) {
        present.filter((x) => x !== t).forEach((x) => next.add(x));
      } else if (next.has(t)) {
        next.delete(t);
        if (next.size === 0) next.clear();
      } else {
        next.add(t);
        if (next.size >= present.length) next.clear();
      }
      store.patch({ filterTypes: next }, "filter");
      pushFiltersToCanvas();
      renderExplorer();
    },
    onToggleStatus: (st) => {
      const all = ["active", "disputed", "retracted", "superseded"];
      const next = new Set(store.state.filterStatuses);
      if (next.size === 0) {
        all.filter((x) => x !== st).forEach((x) => next.add(x));
      } else if (next.has(st)) {
        next.delete(st);
      } else {
        next.add(st);
        if (next.size >= all.length) next.clear();
      }
      store.patch({ filterStatuses: next }, "filter");
      pushFiltersToCanvas();
      renderExplorer();
    },
    onClearCommunity: () => {
      store.patch({ isolatedCommunity: null }, "filter");
      pushFiltersToCanvas();
      renderExplorer();
    },
    onEgoOptionsChange: (partial) => {
      store.patch(partial, "ego_opts");
    },
    onRunEgo: (nodeId) => runEgo(nodeId),
    onClearHighlight: () => {
      store.patch({ highlightNodes: null, highlightEdges: null, egoCenter: null }, "clear_hl");
      pushFiltersToCanvas();
      renderExplorer();
    },
    onFindPath: (opts) => runShortestPath(opts),
  });
}

async function inspectRecord(graphId, recordId, { fly = false, openDrawer = false } = {}) {
  const host = document.getElementById("inspector-drawer");
  if (!graphId || !recordId) {
    store.patch({ selectedRecordId: null }, "deselect");
    renderInspectorEmpty(host);
    renderExplorer();
    store.writeHash();
    return;
  }

  store.patch({ selectedRecordId: recordId }, "select");
  if (fly) graphCanvas?.selectNodeById(recordId, { fly: true });
  renderInspectorLoading(host, recordId);
  renderExplorer();
  store.writeHash();
  if (openDrawer && mobileQuery?.matches) {
    setDrawerState("explorer-drawer", "btn-toggle-explorer", false);
    setDrawerState("inspector-drawer", "btn-toggle-inspector", true);
  }

  const seq = store.nextNavSeq();
  try {
    const payload = await activeClient.record(graphId, recordId);
    if (store.state.navSeq !== seq) return;
    renderInspectorRecord(host, payload, {
      onSelectNode: (otherId) => inspectRecord(graphId, otherId, { fly: true }),
      onRunEgo: (nid) => runEgo(nid),
      onSetPathSrc: (nid) => {
        store.patch({ pathSrc: nid }, "path_src");
        renderExplorer();
        showToast(`Path source: ${nid}`);
      },
      onSetPathDst: (nid) => {
        store.patch({ pathDst: nid }, "path_dst");
        renderExplorer();
        showToast(`Path target: ${nid}`);
      },
      onCopy: (msg) => showToast(msg),
    });
  } catch (err) {
    if (store.state.navSeq !== seq) return;
    renderInspectorError(host, recordId, err?.message || "Failed loading record.");
  }
}

async function runEgo(nodeId) {
  const gid = store.state.activeGraphId;
  if (!gid || !nodeId) return;
  try {
    const res = await activeClient.ego(gid, nodeId, {
      hops: store.state.egoHops,
      direction: store.state.egoDirection,
      asOf: store.state.asOf,
    });
    const nodeSet = new Set(res?.node_ids || []);
    const edgeSet = new Set(res?.edge_ids || []);
    store.patch({ egoCenter: nodeId, highlightNodes: nodeSet, highlightEdges: edgeSet }, "ego");
    pushFiltersToCanvas();
    renderExplorer();
    showToast(`Ego: ${nodeSet.size} nodes, ${edgeSet.size} edges`);
  } catch (err) {
    showToast(err?.message || "Ego query failed");
  }
}

async function runShortestPath({ src, dst, weight, directed }) {
  const gid = store.state.activeGraphId;
  if (!gid || !src || !dst) {
    showToast("Enter both source and target node IDs");
    return;
  }
  store.patch({ pathSrc: src, pathDst: dst, pathWeight: weight, pathDirected: directed }, "path_opts");
  try {
    const res = await activeClient.path(gid, {
      src,
      dst,
      weight,
      directed,
      asOf: store.state.asOf,
    });
    if (!res?.found) {
      showToast("No path found between selected nodes");
      return;
    }
    const nodeSet = new Set(res.node_ids || []);
    const edgeSet = new Set(res.edge_ids || []);
    store.patch({ highlightNodes: nodeSet, highlightEdges: edgeSet }, "path");
    pushFiltersToCanvas();
    renderExplorer();
    showToast(`Path: ${res.hops ?? Math.max(0, nodeSet.size - 1)} hop(s)`);
  } catch (err) {
    showToast(err?.message || "Shortest path query failed");
  }
}

async function loadGraphView({ morph = false, preserveCamera = false } = {}) {
  const s = store.state;
  const catalogOverlay = document.getElementById("catalog-overlay");
  const emptyOverlay = document.getElementById("graph-empty");
  const hasGraphs = Boolean(s.catalog?.graphs?.length);

  emptyOverlay?.classList.toggle("hidden", hasGraphs);
  if (!hasGraphs) {
    catalogOverlay?.classList.add("hidden");
    updateCanvasHud(null, false);
    return;
  }

  if (s.graphMode === "catalog") {
    catalogOverlay?.classList.remove("hidden");
    renderCatalogOverlay();
    store.writeHash();
    return;
  }
  catalogOverlay?.classList.add("hidden");

  if (currentTopoAbort) currentTopoAbort.abort();
  currentTopoAbort = new AbortController();
  const signal = currentTopoAbort.signal;
  const seq = store.nextNavSeq();

  const nextKey = s.graphMode === "universe" ? "__universe__" : s.activeGraphId || "";
  const canMorph = morph && nextKey === currentGraphKey;

  try {
    let kgb;
    if (s.graphMode === "universe") {
      kgb = await activeClient.overviewBin({
        maxNodes: s.maxNodes || 0,
        rank: s.rank || "pagerank",
        signal,
      });
    } else {
      const gid = s.activeGraphId || s.catalog.graphs[0].graph_id;
      if (s.activeGraphId !== gid) store.patch({ activeGraphId: gid }, "default_graph");
      kgb = await activeClient.topologyBin(gid, {
        layout: s.layout,
        maxNodes: s.maxNodes || 0,
        rank: s.rank || "pagerank",
        asOf: s.asOf || "",
        signal,
      });
    }
    if (store.state.navSeq !== seq || signal.aborted) return;
    currentGraphKey = nextKey;
    store.patch({ currentTopology: kgb }, "topology");
    graphCanvas?.setData(kgb, {
      preserveCamera: preserveCamera || canMorph,
      morph: canMorph,
      selectedId: s.selectedRecordId,
    });
    graphCanvas?.setColorBy(s.colorBy);
    graphCanvas?.setShowLabels(s.showLabels);
    pushFiltersToCanvas();
    const isTruncated = s.maxNodes > 0 && kgb.nodeCount >= s.maxNodes;
    updateCanvasHud(kgb, isTruncated);
    renderExplorer();
    store.writeHash();
  } catch (err) {
    if (err?.name === "AbortError" || store.state.navSeq !== seq) return;
    showToast(err?.message || "Failed loading topology");
  }
}

function renderDataWorkspace() {
  cleanupDataView();
  const host = document.getElementById("data-view-host");
  const sel = document.getElementById("data-graph-select");
  const gid =
    sel?.value ||
    (store.state.dataSubtab === "records"
      ? store.state.activeGraphId || store.state.catalog?.graphs?.[0]?.graph_id || ""
      : "");
  cleanupDataView = renderDataSubtab(host, {
    subtab: store.state.dataSubtab,
    client: activeClient,
    graphId: gid,
    schema: store.state.schema,
    onSelectRecord: (targetGraph, recordId) => {
      store.patch({ workspace: "graph", graphMode: "partition", activeGraphId: targetGraph }, "jump_record");
      syncActiveTabs();
      loadGraphView({ morph: false }).then(() => inspectRecord(targetGraph, recordId, { fly: true, openDrawer: true }));
    },
    onSelectFinding: (targetGraph, targetId) => {
      store.patch({ workspace: "graph", graphMode: "partition", activeGraphId: targetGraph }, "jump_finding");
      syncActiveTabs();
      loadGraphView({ morph: false }).then(() => inspectRecord(targetGraph, targetId, { fly: true, openDrawer: true }));
    },
  });
  store.writeHash();
}

function renderInsightsWorkspace() {
  cleanupInsightsView();
  const host = document.getElementById("insights-host");
  const gid = store.state.activeGraphId || store.state.catalog?.graphs?.[0]?.graph_id || "";
  cleanupInsightsView = renderInsightsView(host, {
    client: activeClient,
    graphId: gid,
    onFlyToNode: (targetGraph, nodeId) => {
      store.patch({ workspace: "graph", graphMode: "partition", activeGraphId: targetGraph }, "fly_insight");
      syncActiveTabs();
      loadGraphView({ morph: false }).then(() => inspectRecord(targetGraph, nodeId, { fly: true, openDrawer: true }));
    },
    onIsolateCommunity: (targetGraph, communityId) => {
      store.patch(
        {
          workspace: "graph",
          graphMode: "partition",
          activeGraphId: targetGraph,
          isolatedCommunity: communityId,
          colorBy: "community",
        },
        "isolate_comm",
      );
      syncActiveTabs();
      loadGraphView({ morph: false }).then(() => {
        graphCanvas?.setColorBy("community");
        pushFiltersToCanvas();
        showToast(`Isolated Community #${communityId}`);
      });
    },
  });
  store.writeHash();
}

function syncActiveTabs() {
  const s = store.state;
  document.querySelectorAll("#primary-tabs [role='tab']").forEach((btn) => {
    const active = btn.dataset.workspace === s.workspace;
    btn.setAttribute("aria-selected", String(active));
    btn.tabIndex = active ? 0 : -1;
  });
  document.querySelectorAll("#graph-mode-tabs [role='tab']").forEach((btn) => {
    const active = btn.dataset.graphMode === s.graphMode;
    btn.setAttribute("aria-selected", String(active));
    btn.tabIndex = active ? 0 : -1;
  });
  document.querySelectorAll("#data-subtabs [role='tab']").forEach((btn) => {
    const active = btn.dataset.subtab === s.dataSubtab;
    btn.setAttribute("aria-selected", String(active));
    btn.tabIndex = active ? 0 : -1;
  });

  document.getElementById("panel-graph")?.classList.toggle("hidden", s.workspace !== "graph");
  document.getElementById("panel-data")?.classList.toggle("hidden", s.workspace !== "data");
  document.getElementById("panel-insights")?.classList.toggle("hidden", s.workspace !== "insights");

  tabIndicators.forEach((h) => h?.sync({ immediate: false }));
}

function switchWorkspace(ws) {
  if (ws !== "data") {
    cleanupDataView();
    cleanupDataView = () => {};
  }
  if (ws !== "insights") {
    cleanupInsightsView();
    cleanupInsightsView = () => {};
  }
  store.patch({ workspace: ws }, "workspace");
  syncActiveTabs();
  if (ws === "graph") {
    loadGraphView({ morph: false, preserveCamera: true });
    requestAnimationFrame(() => graphCanvas?.requestRender());
  } else if (ws === "data") {
    renderDataWorkspace();
  } else if (ws === "insights") {
    renderInsightsWorkspace();
  }
}

async function bootstrapActiveClient({ initialHash = null, preserveGraphId = null } = {}) {
  try {
    const [catalog, schema, health] = await Promise.all([
      activeClient.catalog(),
      activeClient.schema(),
      activeClient.health().catch(() => null),
    ]);
    const graphs = catalog?.graphs || [];
    const wanted = initialHash?.graphId || preserveGraphId;
    const validWanted = wanted && graphs.some((g) => g.graph_id === wanted) ? wanted : null;
    const activeGraphId = validWanted || graphs[0]?.graph_id || null;

    const patch = { catalog, schema, health, activeGraphId };
    if (initialHash && !initialHash.special) {
      patch.workspace = initialHash.workspace;
      patch.graphMode = initialHash.graphMode;
      patch.dataSubtab = initialHash.dataSubtab;
    }
    store.patch(patch, "boot");
    syncGraphSelects();
    searchModal?.refreshScopes();
    syncActiveTabs();
    renderInspectorEmpty(document.getElementById("inspector-drawer"));
    renderExplorer();

    if (store.state.workspace === "data") renderDataWorkspace();
    else if (store.state.workspace === "insights") renderInsightsWorkspace();
    else await loadGraphView({ morph: false });

    if (initialHash?.nodeId && activeGraphId) {
      await inspectRecord(activeGraphId, initialHash.nodeId, { fly: true });
    }
  } catch (err) {
    showToast(err?.message || "Failed loading workspace");
    const empty = document.getElementById("graph-empty");
    empty?.classList.remove("hidden");
  }
}

async function activateTransport(newTransport) {
  if (activeClient && activeClient !== serverClient && typeof activeClient.dispose === "function") {
    activeClient.dispose();
  }
  activeClient = newTransport;
  currentGraphKey = "";
  store.resetForNewSource({ sourceLabel: newTransport.label, isLocal: newTransport.isLocal });
  setSourceChip(newTransport.label, newTransport.isLocal);
  await bootstrapActiveClient();
  showToast(`Loaded ${newTransport.label}`);
}

// ---------------------------------------------------------------------------
// Initialization
// ---------------------------------------------------------------------------
function init() {
  applyTheme(themePref);
  systemDarkQuery?.addEventListener("change", () => {
    if (themePref === "system") applyTheme("system");
  });

  const tooltip = document.getElementById("node-tooltip");
  graphCanvas = new GraphCanvas(document.getElementById("canvas-host"), {
    onSelectNode: (nodeId) => {
      if (!nodeId) {
        inspectRecord(store.state.activeGraphId, null);
        return;
      }
      const gid = store.state.activeGraphId;
      if (gid && store.state.graphMode === "partition") {
        inspectRecord(gid, nodeId, { fly: false, openDrawer: true });
      }
    },
    onHoverNode: (nodeId, label, cx, cy) => {
      if (!tooltip) return;
      if (!nodeId) {
        tooltip.classList.add("hidden");
        return;
      }
      tooltip.textContent = label ? `${label} (${nodeId})` : nodeId;
      tooltip.style.left = `${Math.min(window.innerWidth - 270, cx + 14)}px`;
      tooltip.style.top = `${Math.min(window.innerHeight - 40, cy + 14)}px`;
      tooltip.classList.remove("hidden");
    },
    onRendererChange: (kind) => {
      store.patch({ rendererKind: kind }, "renderer");
      const btn = document.getElementById("renderer-toggle");
      if (btn) btn.textContent = kind === "webgl2" ? "WebGL2" : "Canvas2D";
    },
  });

  tabIndicators = [
    initRollingTabIndicator(document.getElementById("primary-tabs")),
    initRollingTabIndicator(document.getElementById("graph-mode-tabs")),
    initRollingTabIndicator(document.getElementById("data-subtabs")),
  ];

  // Primary workspace tabs
  document.querySelectorAll("#primary-tabs [role='tab']").forEach((btn) => {
    btn.addEventListener("click", () => switchWorkspace(btn.dataset.workspace));
  });

  // Graph mode tabs
  document.querySelectorAll("#graph-mode-tabs [role='tab']").forEach((btn) => {
    btn.addEventListener("click", () => {
      store.patch({ graphMode: btn.dataset.graphMode }, "graph_mode");
      syncActiveTabs();
      loadGraphView({ morph: false });
    });
  });

  // Data subtabs
  document.querySelectorAll("#data-subtabs [role='tab']").forEach((btn) => {
    btn.addEventListener("click", () => {
      store.patch({ dataSubtab: btn.dataset.subtab }, "data_subtab");
      syncActiveTabs();
      renderDataWorkspace();
    });
  });

  // Partition selectors
  document.getElementById("graph-select")?.addEventListener("change", (e) => {
    store.patch({ activeGraphId: e.target.value, graphMode: "partition", isolatedCommunity: null, highlightNodes: null, highlightEdges: null, selectedRecordId: null }, "graph_select");
    syncGraphSelects();
    syncActiveTabs();
    renderInspectorEmpty(document.getElementById("inspector-drawer"));
    loadGraphView({ morph: false });
  });
  document.getElementById("data-graph-select")?.addEventListener("change", () => {
    renderDataWorkspace();
  });
  document.getElementById("insights-graph-select")?.addEventListener("change", (e) => {
    store.patch({ activeGraphId: e.target.value }, "insights_select");
    syncGraphSelects();
    renderInsightsWorkspace();
  });

  // Toolbar controls
  document.getElementById("btn-labels")?.addEventListener("click", (e) => {
    const next = !store.state.showLabels;
    store.patch({ showLabels: next }, "labels");
    e.currentTarget.setAttribute("aria-pressed", String(next));
    graphCanvas?.setShowLabels(next);
  });
  document.getElementById("renderer-toggle")?.addEventListener("click", () => {
    const next = graphCanvas.getRendererKind() === "webgl2" ? "canvas2d" : "webgl2";
    graphCanvas.setRendererMode(next);
    showToast(`Renderer: ${next === "webgl2" ? "WebGL2 SDF" : "Canvas2D"}`);
  });
  document.getElementById("btn-fit")?.addEventListener("click", () => graphCanvas?.fit({ animate: true }));
  document.getElementById("btn-zoom-in")?.addEventListener("click", () => graphCanvas?.zoomBy(1.25));
  document.getElementById("btn-zoom-out")?.addEventListener("click", () => graphCanvas?.zoomBy(0.8));
  document.getElementById("btn-clear-focus")?.addEventListener("click", () => {
    store.patch(
      {
        highlightNodes: null,
        highlightEdges: null,
        isolatedCommunity: null,
        filterTypes: new Set(),
        filterStatuses: new Set(),
        minConfidence: 0,
        egoCenter: null,
      },
      "reset_focus",
    );
    pushFiltersToCanvas();
    renderExplorer();
    showToast("Cleared highlights & filters");
  });

  document.getElementById("btn-theme")?.addEventListener("click", cycleTheme);
  document.getElementById("btn-info")?.addEventListener("click", () => showWorkspaceGuide(store.state.workspace));
  document.getElementById("info-close-btn")?.addEventListener("click", () => document.getElementById("info-dialog")?.close());
  document.getElementById("btn-refresh")?.addEventListener("click", async () => {
    try {
      await activeClient.reload(false);
      await bootstrapActiveClient({ preserveGraphId: store.state.activeGraphId });
      showToast("Workspace refreshed");
    } catch (err) {
      showToast(err?.message || "Refresh failed");
    }
  });

  // Mobile drawers
  document.getElementById("btn-toggle-explorer")?.addEventListener("click", () => {
    const open = !document.getElementById("explorer-drawer")?.classList.contains("open");
    setDrawerState("inspector-drawer", "btn-toggle-inspector", false);
    setDrawerState("explorer-drawer", "btn-toggle-explorer", open);
  });
  document.getElementById("btn-toggle-inspector")?.addEventListener("click", () => {
    const open = !document.getElementById("inspector-drawer")?.classList.contains("open");
    setDrawerState("explorer-drawer", "btn-toggle-explorer", false);
    setDrawerState("inspector-drawer", "btn-toggle-inspector", open);
  });
  mobileQuery?.addEventListener("change", syncDrawersForViewport);
  syncDrawersForViewport();

  // Search modal
  searchModal = initSearchModal({
    getClient: () => activeClient,
    getGraphs: () => store.state.catalog?.graphs || [],
    onSelectHit: (hit) => {
      if (!hit?.graph_id) return;
      store.patch({ workspace: "graph", graphMode: "partition", activeGraphId: hit.graph_id }, "search_jump");
      syncGraphSelects();
      syncActiveTabs();
      loadGraphView({ morph: false }).then(() =>
        inspectRecord(hit.graph_id, hit.record_id, { fly: true, openDrawer: true }),
      );
    },
  });

  // Sources & GDrive modals
  initSourcesModal({
    onActivateTransport: activateTransport,
    onSwitchServer: async () => {
      serverClient.clearCache();
      await activateTransport(serverClient);
      await refreshGDriveStatus();
    },
    onOpenGDrive: () => openGDriveModal(),
  });
  initGDriveModal({
    serverClient,
    onSourceChanged: async (label) => {
      serverClient.clearCache();
      if (activeClient !== serverClient && typeof activeClient.dispose === "function") {
        activeClient.dispose();
      }
      activeClient = serverClient;
      store.resetForNewSource({ sourceLabel: label || "Google Drive", isLocal: false });
      setSourceChip(label || "Google Drive", false);
      await bootstrapActiveClient();
    },
  });

  // Clean read-only test/diagnostic hook for headless E2E verification
  window.__knowgraphTest = {
    getState: () => store.state,
    getRendererKind: () => graphCanvas?.getRendererKind(),
    loadSyntheticTopology: (kgbData) => {
      store.patch({ currentTopology: kgbData }, "synthetic");
      graphCanvas?.setData(kgbData, { preserveCamera: false, morph: false });
      updateCanvasHud(kgbData, false);
    },
    renderOnce: () => {
      const t0 = performance.now();
      graphCanvas?.renderer?.render({
        panX: graphCanvas.panX,
        panY: graphCanvas.panY,
        zoom: graphCanvas.zoom,
        morph: 1,
        theme: graphCanvas.theme,
        hoveredIdx: graphCanvas.hoveredIdx,
        selectedIdx: graphCanvas.selectedIdx,
        nodeState: graphCanvas.nodeState,
        edgeState: graphCanvas.edgeState,
        showLabels: graphCanvas.showLabels,
      });
      return performance.now() - t0;
    },
  };

  // Handle initial hash & Google Drive OAuth redirect return
  const initialHash = store.readHash();
  refreshGDriveStatus().catch(() => {});
  bootstrapActiveClient({ initialHash }).then(() => {
    if (initialHash?.special === "gdrive-picker") {
      openGDriveModal();
    } else if (initialHash?.special?.startsWith("gdrive-error=")) {
      const msg = decodeURIComponent(initialHash.special.slice("gdrive-error=".length));
      openGDriveModal({ errorMessage: msg || "Google Drive authentication failed." });
    }
  });
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", init);
} else {
  init();
}
