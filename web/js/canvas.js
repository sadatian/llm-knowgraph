// Level 0 Meta-Graph, Global Overview Supergraph, and Level 1 Subgraph Canvas Engine

import { api, cancelHoverPrefetch, scheduleHoverPrefetch } from "./api.js";
import { shouldUseWebGL, WebGLGraphRenderer } from "./canvas_webgl.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";
import { appState } from "./state.js";
import { buildCytoscapeStyle } from "./styles_cy.js";

export const LARGE_GRAPH_NODE_THRESHOLD = 2000;
export const LARGE_GRAPH_TOP_K = 500;
const WEBGL_AUTO_THRESHOLD = 2000;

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
let cyResizeObserver = null;
let cyResizeRaf = null;
let webglRenderer = null;
let webglCleanup = null;
let webglGraphState = null;
let rendererPreference = "auto"; // auto | canvas2d | webgl
let activeRenderer = "canvas2d"; // canvas2d | webgl
let lastRenderJob = null;

let callbacks = {
  onOpenGraph: () => {},
  onInspectRecord: () => {},
  onInspectHub: () => {},
  onExpandEgo: () => {},
  onClearSelection: () => {},
};

export function initCanvas(cbs) {
  callbacks = { ...callbacks, ...cbs };
}

export function getCy() {
  return cy;
}

export function getRendererPreference() {
  return rendererPreference;
}

export function getActiveRendererType() {
  return activeRenderer;
}

function isLightThemeActive() {
  if (typeof document !== "undefined") {
    const explicit = document.documentElement?.dataset?.theme;
    if (explicit === "light") return true;
    if (explicit === "dark") return false;
  }
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-color-scheme: light)").matches;
  }
  return false;
}

function getCanvasThemePalette() {
  if (isLightThemeActive()) {
    return {
      isLight: true,
      bgHex: "#f4f7fb",
      hubBg: "#ffffff",
      hubBorder: "#0284c7",
      hubText: "#0f172a",
      clusterBg: "#e2e8f0",
      clusterBorder: "#94a3b8",
      clusterText: "#334155",
      nodeText: "#0f172a",
      nodeOutline: "#f8fafc",
      edgeLine: "#64748b",
      edgeText: "#334155",
      edgeTextBg: "#f8fafc",
      selectedColor: "#0f172a",
      hoverEdgeColor: "rgba(2, 132, 199, 0.9)",
      hoverRingColor: "rgba(2, 132, 199, 0.95)",
      hoverTextColor: "#0369a1",
      hubLabelColor: "#0f172a",
      labelOutlineColor: "rgba(248, 250, 252, 0.94)",
      labelPillBg: "rgba(255, 255, 255, 0.94)",
      labelPillText: "#0f172a",
      deltaConflictText: "#dc2626",
      deltaUpdatedText: "#b45309",
      deltaAddedText: "#15803d",
    };
  }
  return {
    isLight: false,
    bgHex: "#0b1120",
    hubBg: "#1e293b",
    hubBorder: "#38bdf8",
    hubText: "#f8fafc",
    clusterBg: "#111827",
    clusterBorder: "#334155",
    clusterText: "#94a3b8",
    nodeText: "#e2e8f0",
    nodeOutline: "#0b1120",
    edgeLine: "#64748b",
    edgeText: "#94a3b8",
    edgeTextBg: "#0b1120",
    selectedColor: "#ffffff",
    hoverEdgeColor: "rgba(56, 189, 248, 0.85)",
    hoverRingColor: "rgba(56, 189, 248, 0.9)",
    hoverTextColor: "#38bdf8",
    hubLabelColor: "#e2e8f0",
    labelOutlineColor: "rgba(11, 17, 32, 0.92)",
    labelPillBg: "rgba(11, 17, 32, 0.9)",
    labelPillText: "#f8fafc",
    deltaConflictText: "#fca5a5",
    deltaUpdatedText: "#fcd34d",
    deltaAddedText: "#86efac",
  };
}

function buildThemeCytoscapeOverrides(palette) {
  return [
    {
      selector: "node.meta-hub",
      style: {
        "background-color": palette.hubBg,
        "border-color": palette.hubBorder,
        color: palette.hubText,
      },
    },
    {
      selector: "node.cluster-box",
      style: {
        "background-color": palette.clusterBg,
        "border-color": palette.clusterBorder,
        color: palette.clusterText,
      },
    },
    {
      selector: "node.kg-node",
      style: {
        color: palette.nodeText,
        "text-outline-color": palette.nodeOutline,
      },
    },
    {
      selector: "edge",
      style: {
        color: palette.edgeText,
        "text-background-color": palette.edgeTextBg,
      },
    },
    {
      selector: ":selected",
      style: {
        "border-color": palette.selectedColor,
        "line-color": palette.selectedColor,
        "target-arrow-color": palette.selectedColor,
      },
    },
  ];
}

export function refreshCanvasTheme() {
  const palette = getCanvasThemePalette();
  if (cy) {
    cy.style([
      ...buildCytoscapeStyle(appState.schema),
      ...DELTA_PREVIEW_DIFF_STYLES,
      ...buildThemeCytoscapeOverrides(palette),
    ]).update();
  }
  if (webglRenderer) {
    webglRenderer.setTheme(palette);
  }
}

function getAdaptiveFitPadding() {
  const container = document.getElementById("cy");
  const w = container?.clientWidth || (typeof window !== "undefined" ? window.innerWidth : 800) || 800;
  const h = container?.clientHeight || (typeof window !== "undefined" ? window.innerHeight : 600) || 600;
  return Math.max(16, Math.min(36, Math.round(Math.min(w, h) * 0.06)));
}

function cleanupCyResizeObserver() {
  if (cyResizeObserver) {
    cyResizeObserver.disconnect();
    cyResizeObserver = null;
  }
  if (cyResizeRaf !== null) {
    cancelAnimationFrame(cyResizeRaf);
    cyResizeRaf = null;
  }
}

export function resizeActiveCanvas() {
  if (activeRenderer === "webgl" && webglRenderer && webglRenderer.isSupported()) {
    webglRenderer.resize();
  } else if (cy) {
    cy.resize();
  }
}

export function setRendererPreference(pref) {
  const next = pref === "webgl" || pref === "canvas2d" ? pref : "auto";
  rendererPreference = next;
  updateRendererStatusUI();
  if (!lastRenderJob) return;
  if (lastRenderJob.type === "subgraph") {
    renderSubgraph(lastRenderJob.data);
  } else if (lastRenderJob.type === "overview") {
    renderOverviewSupergraph(lastRenderJob.data);
  } else if (lastRenderJob.type === "meta") {
    renderMetaGraph(lastRenderJob.data);
  }
}

export function fitCanvas() {
  const pad = getAdaptiveFitPadding();
  if (activeRenderer === "webgl" && webglRenderer && webglRenderer.isSupported()) {
    webglRenderer.fit(pad);
  } else if (cy) {
    cy.fit(undefined, pad);
  }
}

function setHud(text) {
  const hud = document.getElementById("canvas-hud");
  if (hud) hud.textContent = text;
}

function updateRendererStatusUI(fallbackReason = "") {
  const statusEl = document.getElementById("renderer-status");
  if (!statusEl) return;
  const activeLabel = activeRenderer === "webgl" ? "WebGL" : "Canvas2D";
  const prefLabel =
    rendererPreference === "auto"
      ? "Auto"
      : rendererPreference === "webgl"
        ? "WebGL"
        : "Canvas2D";
  statusEl.textContent = fallbackReason
    ? `Active: ${activeLabel} (${fallbackReason})`
    : `Active: ${activeLabel} (${prefLabel})`;
}

export function updateTruncationHud(data) {
  const hud = document.getElementById("canvas-truncation-hud");
  const txt = document.getElementById("canvas-truncation-text");
  const rankBtn = document.getElementById("btn-truncation-rank");
  if (!hud || !txt) return;

  const shownCount = Array.isArray(data?.nodes) ? data.nodes.length : 0;
  const totalNodes = Number(data?.total_nodes ?? data?.meta?.node_count ?? shownCount);
  const isTruncated = Boolean(data?.truncated) || (shownCount > 0 && totalNodes > shownCount);

  if (!isTruncated) {
    hud.classList.add("hidden");
    return;
  }

  const rank = data?.rank === "pagerank" ? "pagerank" : "degree";
  txt.textContent = `Showing top ${shownCount} of ${totalNodes} nodes (${rank}) — double-tap/click a hub to expand /ego`;
  if (rankBtn) {
    rankBtn.textContent = `Rank: ${rank}`;
  }
  hud.classList.remove("hidden");
}

function destroyWebGL() {
  if (webglCleanup) {
    webglCleanup();
    webglCleanup = null;
  }
  if (webglRenderer) {
    webglRenderer.destroy();
    webglRenderer = null;
  }
  webglGraphState = null;
}

function shouldAttemptWebGL(visibleElements) {
  if (rendererPreference === "webgl") return true;
  if (rendererPreference === "canvas2d") return false;
  return shouldUseWebGL(visibleElements, WEBGL_AUTO_THRESHOLD);
}

function resolveNodePos(n, layoutKey) {
  if (typeof n.x === "number" && typeof n.y === "number") {
    return { x: n.x, y: n.y };
  }
  return n.pos?.[layoutKey] || n.pos?.force || { x: 0, y: 0 };
}

function resolveSchemaNodeColor(node) {
  const nodeStyles = appState.schema?.visual?.node_styles || {};
  const ntype = node.type || (String(node.id || "").includes(":") ? String(node.id).split(":")[0] : "concept");
  if (node.conflict_flag) return "#ef4444";
  return nodeStyles[ntype]?.color || "#38bdf8";
}

function resolveSchemaEdgeColor(edge) {
  const edgeStyles = appState.schema?.visual?.edge_styles || {};
  if (edge.conflict_flag) return "#ef4444";
  if (edge.polarity === "refuted") return "#ef4444";
  if (edge.is_xref) return "#a78bfa";
  return edgeStyles[edge.rel]?.color || "#64748b";
}

function resolveSchemaEdgeStyle(edge) {
  const edgeStyles = appState.schema?.visual?.edge_styles || {};
  if (
    edge.conflict_flag ||
    edge.polarity === "refuted" ||
    edge.is_xref ||
    edge.status === "superseded" ||
    edge.status === "retracted"
  ) {
    return "dashed";
  }
  const s = edgeStyles[edge.rel]?.style;
  return s === "dashed" || s === "dotted" ? s : "solid";
}

function resolveDeltaPreviewForState(graphState, explicitPreview = undefined) {
  const raw = explicitPreview !== undefined ? explicitPreview : graphState?.deltaPreviewDiff ?? appState.deltaPreviewDiff;
  if (!raw || typeof raw !== "object") return null;
  if (graphState?.kind === "subgraph" && raw.slug && graphState.slug && raw.slug !== graphState.slug) {
    return null;
  }
  const mapId = (id) => {
    if (graphState?.kind === "overview" && raw.slug && !String(id).includes("::")) {
      return `${raw.slug}::${id}`;
    }
    return id;
  };
  const added_ids = (Array.isArray(raw.added_ids) ? raw.added_ids : []).map(mapId);
  const updated_ids = (Array.isArray(raw.updated_ids) ? raw.updated_ids : []).map(mapId);
  const conflict_ids = (Array.isArray(raw.conflict_ids) ? raw.conflict_ids : []).map(mapId);
  if (added_ids.length === 0 && updated_ids.length === 0 && conflict_ids.length === 0) {
    return null;
  }
  return {
    slug: raw.slug || graphState?.slug || null,
    added_ids,
    updated_ids,
    conflict_ids,
    addedSet: new Set(added_ids),
    updatedSet: new Set(updated_ids),
    conflictSet: new Set(conflict_ids),
  };
}

function withHexAlpha(hex, alphaHex) {
  if (typeof hex === "string" && /^#[0-9a-f]{6}$/i.test(hex.trim())) {
    return `${hex.trim()}${alphaHex}`;
  }
  return hex;
}

function buildWebGLPayload(graphState) {
  const { kind, layoutKey, nodes, edges, highlightNodeIds, highlightEdgeIds } = graphState;
  const q = kind === "subgraph" ? (appState.localFilter || "").trim().toLowerCase() : "";
  const visibleNodes = [];
  const visibleIds = new Set();
  const hasHighlight = Boolean(highlightNodeIds && highlightNodeIds.size > 0);
  const preview = resolveDeltaPreviewForState(graphState);

  for (const n of nodes) {
    const ntype = n.type || (String(n.id || "").includes(":") ? String(n.id).split(":")[0] : "concept");
    if (kind === "subgraph") {
      if (appState.hiddenNodeTypes.has(ntype)) continue;
      if (appState.onlyConflicts && !n.conflict_flag) continue;
      if (appState.hideInactive && (n.status === "superseded" || n.status === "retracted")) continue;
      if (q && !String(n.id || "").toLowerCase().includes(q) && !String(n.label || "").toLowerCase().includes(q)) {
        continue;
      }
    }
    const pos = resolveNodePos(n, layoutKey);
    const isConflictPreview = Boolean(preview && preview.conflictSet.has(n.id));
    const isUpdatedPreview = Boolean(preview && preview.updatedSet.has(n.id));
    const isAddedPreview = Boolean(preview && preview.addedSet.has(n.id));
    const hasPreview = isConflictPreview || isUpdatedPreview || isAddedPreview;

    let baseColor = resolveSchemaNodeColor(n);
    if (isConflictPreview) baseColor = "#ef4444";
    else if (isUpdatedPreview) baseColor = "#f59e0b";
    else if (isAddedPreview) baseColor = "#22c55e";

    const isHl = !hasHighlight || highlightNodeIds.has(n.id) || hasPreview;
    const degree = Number(n.degree) || 0;
    visibleIds.add(n.id);
    visibleNodes.push({
      id: n.id,
      x: pos.x,
      y: pos.y,
      degree,
      status: n.status || "active",
      conflict_flag: Boolean(n.conflict_flag),
      delta_state: n.delta_state || "base",
      color: isHl ? baseColor : withHexAlpha(baseColor, "33"),
      size:
        Math.min(15, 5 + Math.sqrt(degree) * 1.8) *
        (hasHighlight && isHl ? 1.25 : 1) *
        (isConflictPreview ? 1.15 : 1),
      label: n.label || n.id,
      _raw: n,
    });
  }

  const visibleEdges = [];
  for (const e of edges) {
    if (!visibleIds.has(e.src) || !visibleIds.has(e.dst)) continue;
    if (kind === "subgraph" && appState.hideInactive && (e.status === "superseded" || e.status === "retracted")) {
      continue;
    }
    const isConflictPreview = Boolean(preview && preview.conflictSet.has(e.id));
    const isUpdatedPreview = Boolean(preview && preview.updatedSet.has(e.id));
    const isAddedPreview = Boolean(preview && preview.addedSet.has(e.id));
    const hasPreview = isConflictPreview || isUpdatedPreview || isAddedPreview;

    let baseColor = resolveSchemaEdgeColor(e);
    let style = resolveSchemaEdgeStyle(e);
    if (isConflictPreview) {
      baseColor = "#ef4444";
      style = "dashed";
    } else if (isUpdatedPreview) {
      baseColor = "#f59e0b";
    } else if (isAddedPreview) {
      baseColor = "#22c55e";
      style = "dashed";
    }

    const isHl = !hasHighlight || (highlightEdgeIds && highlightEdgeIds.has(e.id)) || hasPreview;
    const alpha = hasPreview ? "ee" : isHl ? "99" : "1f";
    visibleEdges.push({
      id: e.id,
      src: e.src,
      dst: e.dst,
      dir: e.dir || "directed",
      rel: e.rel || "",
      status: e.status || "active",
      polarity: e.polarity || "asserted",
      conflict_flag: Boolean(e.conflict_flag),
      delta_state: e.delta_state || "base",
      style,
      color: withHexAlpha(baseColor, alpha),
      _raw: e,
    });
  }

  return { nodes: visibleNodes, edges: visibleEdges };
}

function mountWebGL(graphState) {
  const container = document.getElementById("cy");
  if (!container) return null;
  if (typeof WebGLGraphRenderer.isSupported === "function" && !WebGLGraphRenderer.isSupported()) {
    return null;
  }

  cleanupCyResizeObserver();
  if (cy) {
    cy.destroy();
    cy = null;
  }
  destroyWebGL();
  replaceChildrenSafe(container);

  const t0 = performance.now();
  const palette = getCanvasThemePalette();
  const renderer = new WebGLGraphRenderer(container, {
    backgroundColor: palette.bgHex,
    theme: palette,
    enableInteractions: true,
  });
  if (!renderer.isSupported()) {
    renderer.destroy();
    return null;
  }

  webglRenderer = renderer;
  webglGraphState = graphState;
  activeRenderer = "webgl";

  const preview = resolveDeltaPreviewForState(graphState);
  webglGraphState.deltaPreviewDiff = preview ? appState.deltaPreviewDiff : null;

  const payload = buildWebGLPayload(graphState);
  webglGraphState._visibleNodes = payload.nodes;
  renderer.setData(payload);
  renderer.setDeltaPreviewDiff(preview);
  renderer.setSelectedId(appState.selectedRecordId || null);
  renderer.fit(getAdaptiveFitPadding());

  const glCanvas = container.querySelector("canvas:not(.webgl-label-overlay)");
  if (glCanvas) {
    let downX = 0;
    let downY = 0;
    let lastHoverKey = null;
    let lastTouchTapTs = 0;
    let lastTouchTap = null;

    const inspectAt = (clientX, clientY, pointerType = "mouse") => {
      const tol =
        typeof renderer.getPickTolerance === "function"
          ? renderer.getPickTolerance(pointerType)
          : { nodeRadiusPx: pointerType === "touch" ? 24 : 16, edgeTolerancePx: pointerType === "touch" ? 14 : 8 };
      const hitNode = renderer.pickNodeAt(clientX, clientY, tol.nodeRadiusPx);
      if (hitNode && hitNode._raw) {
        const raw = hitNode._raw;
        renderer.setSelectedId(hitNode.id);
        if (graphState.kind === "overview") {
          callbacks.onInspectRecord(raw.graph_id, raw.record_id, "node", { ...raw, _forceMode: "folded" });
        } else {
          callbacks.onInspectRecord(graphState.slug, raw.id, "node", { ...raw, _forceMode: graphState.mode });
        }
        return hitNode;
      }
      const hitEdge = renderer.pickEdgeAt(clientX, clientY, tol.edgeTolerancePx);
      if (hitEdge && hitEdge._raw) {
        const raw = hitEdge._raw;
        renderer.setSelectedId(hitEdge.id);
        if (graphState.kind === "overview") {
          if (raw.graph_id && raw.record_id) {
            callbacks.onInspectRecord(raw.graph_id, raw.record_id, "edge", { ...raw, _forceMode: "folded" });
          }
        } else {
          callbacks.onInspectRecord(graphState.slug, raw.id, "edge", { ...raw, _forceMode: graphState.mode });
        }
        return hitEdge;
      }
      renderer.setSelectedId(null);
      clearHighlights();
      callbacks.onClearSelection();
      return null;
    };

    const expandNodeAt = (clientX, clientY, pointerType = "mouse") => {
      const radiusPx = pointerType === "touch" ? 26 : 18;
      const hit = renderer.pickNodeAt(clientX, clientY, radiusPx);
      if (!hit || !hit._raw) return false;
      const raw = hit._raw;
      if (graphState.kind === "overview") {
        callbacks.onExpandEgo(raw.graph_id, raw.record_id || raw.id, { mode: "folded", isOverview: true });
      } else {
        callbacks.onExpandEgo(graphState.slug, raw.id, { mode: graphState.mode, isOverview: false });
      }
      return true;
    };

    const onDown = (evt) => {
      downX = evt.clientX;
      downY = evt.clientY;
    };
    const onMove = (evt) => {
      if (evt.buttons & 1) return;
      const hitNode = renderer.pickNodeAt(evt.clientX, evt.clientY, 16);
      const hitEdge = hitNode ? null : renderer.pickEdgeAt(evt.clientX, evt.clientY, 8);
      const hit = hitNode || hitEdge;
      const hoverId = hit?.id || null;
      renderer.setHoveredId(hoverId);
      glCanvas.style.cursor = hit ? "pointer" : "";
      if (hoverId === lastHoverKey) return;
      lastHoverKey = hoverId;
      if (hit && hit._raw) {
        const raw = hit._raw;
        if (graphState.kind === "overview") {
          if (raw.graph_id && raw.record_id) {
            scheduleHoverPrefetch(
              `/api/v1/graphs/${encodeURIComponent(raw.graph_id)}/records/${encodeURIComponent(raw.record_id)}?mode=folded`,
              150
            );
          } else {
            cancelHoverPrefetch();
          }
        } else {
          scheduleHoverPrefetch(
            `/api/v1/graphs/${encodeURIComponent(graphState.slug)}/records/${encodeURIComponent(raw.id)}?mode=${graphState.mode}`,
            150
          );
        }
      } else {
        cancelHoverPrefetch();
      }
    };
    const onLeave = () => {
      lastHoverKey = null;
      cancelHoverPrefetch();
      renderer.setHoveredId(null);
      glCanvas.style.cursor = "";
    };
    const onClick = (evt) => {
      if (performance.now() - lastTouchTapTs < 450) return;
      if (Math.hypot(evt.clientX - downX, evt.clientY - downY) > 5) return;
      inspectAt(evt.clientX, evt.clientY, "mouse");
    };
    const onDblClick = (evt) => {
      if (performance.now() - lastTouchTapTs < 450) return;
      expandNodeAt(evt.clientX, evt.clientY, "mouse");
    };
    const onPointerTap = (evt) => {
      const detail = evt?.detail;
      if (!detail || detail.pointerType === "mouse") return;
      const now = performance.now();
      lastTouchTapTs = now;
      if (
        lastTouchTap &&
        now - lastTouchTap.time < 320 &&
        Math.hypot(detail.clientX - lastTouchTap.x, detail.clientY - lastTouchTap.y) < 28
      ) {
        lastTouchTap = null;
        if (expandNodeAt(detail.clientX, detail.clientY, detail.pointerType)) {
          return;
        }
      }
      lastTouchTap = { time: now, x: detail.clientX, y: detail.clientY };
      inspectAt(detail.clientX, detail.clientY, detail.pointerType);
    };

    glCanvas.addEventListener("mousedown", onDown);
    glCanvas.addEventListener("mousemove", onMove);
    glCanvas.addEventListener("mouseleave", onLeave);
    glCanvas.addEventListener("click", onClick);
    glCanvas.addEventListener("dblclick", onDblClick);
    glCanvas.addEventListener("knowgraph:tap", onPointerTap);
    webglCleanup = () => {
      cancelHoverPrefetch();
      glCanvas.removeEventListener("mousedown", onDown);
      glCanvas.removeEventListener("mousemove", onMove);
      glCanvas.removeEventListener("mouseleave", onLeave);
      glCanvas.removeEventListener("click", onClick);
      glCanvas.removeEventListener("dblclick", onDblClick);
      glCanvas.removeEventListener("knowgraph:tap", onPointerTap);
    };
  }

  updateRendererStatusUI();
  return Math.round((performance.now() - t0) * 10) / 10;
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

function mountCy(elements, { hideEdgesOnViewport = false, fallbackReason = "" } = {}) {
  const container = document.getElementById("cy");
  destroyWebGL();
  cleanupCyResizeObserver();
  if (cy) {
    cy.destroy();
    cy = null;
  }
  activeRenderer = "canvas2d";
  updateRendererStatusUI(fallbackReason);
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
    style: [
      ...buildCytoscapeStyle(appState.schema),
      ...DELTA_PREVIEW_DIFF_STYLES,
      ...buildThemeCytoscapeOverrides(getCanvasThemePalette()),
    ],
    layout: { name: "preset", fit: true, padding: getAdaptiveFitPadding() },
    textureOnViewport: true,
    hideEdgesOnViewport,
    motionBlur: false,
    wheelSensitivity: 0.25,
  });
  bindLodZoom(cy);
  cy.on("tap", (evt) => {
    if (evt.target !== cy) return;
    clearHighlights();
    cy.elements(":selected").unselect();
    callbacks.onClearSelection();
  });

  if (typeof ResizeObserver !== "undefined" && container) {
    let lastW = container.clientWidth;
    let lastH = container.clientHeight;
    cyResizeObserver = new ResizeObserver(() => {
      if (!cy || !container) return;
      const w = container.clientWidth;
      const h = container.clientHeight;
      if (w <= 0 || h <= 0) return;
      if (w === lastW && h === lastH) return;
      lastW = w;
      lastH = h;
      if (cyResizeRaf !== null) cancelAnimationFrame(cyResizeRaf);
      cyResizeRaf = requestAnimationFrame(() => {
        cyResizeRaf = null;
        if (cy) cy.resize();
      });
    });
    cyResizeObserver.observe(container);
  }

  return Math.round((performance.now() - t0) * 10) / 10;
}

export function renderMetaGraph(metaData) {
  lastRenderJob = { type: "meta", data: metaData };
  updateTruncationHud(null);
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
  setHud(`Level 0 Meta-Graph · ${(metaData.hubs || []).length} graph(s) · paint ${paintMs} ms · tap/click hub to open · right-click/long-press for _meta`);

  cy.on("mouseover", "node.meta-hub", (evt) => {
    const slug = evt.target.id();
    const hub = evt.target.data("hub");
    const counts = appState.mode === "canonical" ? hub?.canonical_counts : hub?.folded_counts;
    const knownNodes = Number(counts?.nodes || hub?.folded_counts?.nodes || 0);
    const topKQs =
      knownNodes > LARGE_GRAPH_NODE_THRESHOLD
        ? `&max_nodes=${LARGE_GRAPH_TOP_K}&rank=degree`
        : "";
    scheduleHoverPrefetch(
      `/api/v1/graphs/${encodeURIComponent(slug)}/skeleton?mode=${appState.mode}&layout=${appState.layout}${topKQs}`,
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
  lastRenderJob = { type: "overview", data: overviewData };
  updateTruncationHud(overviewData);

  const rawNodes = overviewData.nodes || [];
  const rawEdges = overviewData.edges || [];
  const nodeIds = new Set(rawNodes.map((n) => n.id));
  const validEdges = [];
  let skippedDangling = 0;
  for (const e of rawEdges) {
    if (!nodeIds.has(e.src) || !nodeIds.has(e.dst)) {
      skippedDangling += 1;
      continue;
    }
    validEdges.push(e);
  }

  const visibleElements = rawNodes.length + validEdges.length;
  let fallbackReason = "";
  if (shouldAttemptWebGL(visibleElements)) {
    const paintMs = mountWebGL({
      kind: "overview",
      slug: null,
      mode: "folded",
      layoutKey: "force",
      nodes: rawNodes,
      edges: validEdges,
      highlightNodeIds: null,
      highlightEdgeIds: null,
      rawData: overviewData,
    });
    if (paintMs !== null) {
      const danglingNote = skippedDangling ? ` · ${skippedDangling} dangling skipped` : "";
      setHud(
        `Global Overview [WebGL] · ${overviewData.graph_count} graph(s) · ${rawNodes.length}N · ${validEdges.length}E${danglingNote} · paint ${paintMs} ms`
      );
      return;
    }
    fallbackReason = "WebGL unsupported";
  }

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
  for (const n of rawNodes) {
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
  for (const e of validEdges) {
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

  const paintMs = mountCy(elements, {
    hideEdgesOnViewport: validEdges.length > 300,
    fallbackReason,
  });
  if (paintMs === null || !cy) return;
  const danglingNote = skippedDangling ? ` · ${skippedDangling} dangling skipped` : "";
  setHud(
    `Global Overview · ${overviewData.graph_count} graph(s) · ${rawNodes.length}N · ${validEdges.length}E${danglingNote} · paint ${paintMs} ms`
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
  cy.on("dbltap", "node.kg-node", (evt) => {
    const d = evt.target.data();
    if (d.graph_id && (d.record_id || d.id)) {
      callbacks.onExpandEgo(d.graph_id, d.record_id || d.id, { mode: "folded", isOverview: true });
    }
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
  lastRenderJob = { type: "subgraph", data: skeleton };
  updateTruncationHud(skeleton);

  const layoutKey = skeleton.layout || appState.layout || "force";
  const hlClass = appState.highlightDelta ? " delta-hl" : "";
  const isReplay = typeof skeleton.up_to_delta === "number";
  const inspectMode = isReplay ? "folded" : skeleton.mode;
  const rawNodes = skeleton.nodes || [];
  const rawEdges = skeleton.edges || [];
  const nodeIds = new Set(rawNodes.map((n) => n.id));
  const validEdges = [];
  let skippedDangling = 0;

  for (const e of rawEdges) {
    if (!nodeIds.has(e.src) || !nodeIds.has(e.dst)) {
      skippedDangling += 1;
      continue;
    }
    validEdges.push(e);
  }

  const visibleElements = rawNodes.length + validEdges.length;
  let fallbackReason = "";
  if (shouldAttemptWebGL(visibleElements)) {
    const paintMs = mountWebGL({
      kind: "subgraph",
      slug: skeleton.graph_id,
      mode: inspectMode,
      layoutKey,
      nodes: rawNodes,
      edges: validEdges,
      highlightNodeIds: null,
      highlightEdgeIds: null,
      rawData: skeleton,
    });
    if (paintMs !== null) {
      const danglingNote = skippedDangling ? ` · ⚠ ${skippedDangling} dangling edge(s) skipped` : "";
      const replayNote = isReplay ? ` · replay Δ${skeleton.up_to_delta}/${skeleton.total_deltas}` : "";
      setHud(
        `${skeleton.graph_id} (${skeleton.mode}) [WebGL]${replayNote} · ${rawNodes.length}N · ${validEdges.length}E${danglingNote} · preset:${layoutKey} · paint ${paintMs} ms`
      );
      return;
    }
    fallbackReason = "WebGL unsupported";
  }

  const elements = [];
  for (const n of rawNodes) {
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

  for (const e of validEdges) {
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

  const paintMs = mountCy(elements, {
    hideEdgesOnViewport: validEdges.length > 300,
    fallbackReason,
  });
  if (paintMs === null || !cy) return;
  const danglingNote = skippedDangling ? ` · ⚠ ${skippedDangling} dangling edge(s) skipped` : "";
  const replayNote = isReplay ? ` · replay Δ${skeleton.up_to_delta}/${skeleton.total_deltas}` : "";
  setHud(
    `${skeleton.graph_id} (${skeleton.mode})${replayNote} · ${rawNodes.length}N · ${validEdges.length}E${danglingNote} · preset:${layoutKey} · paint ${paintMs} ms`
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
  cy.on("dbltap", "node.kg-node", (evt) => {
    const d = evt.target.data();
    callbacks.onExpandEgo(skeleton.graph_id, d.id, { mode: inspectMode, isOverview: false });
  });
  cy.on("tap", "edge", (evt) => {
    const d = evt.target.data();
    callbacks.onInspectRecord(skeleton.graph_id, d.id, "edge", { ...d, _forceMode: inspectMode });
  });

  applyCanvasFilters();
}

export async function switchPresetLayout(layoutKey, fetchOpts = {}) {
  if ((!cy && !webglRenderer) || !appState.activeSlug) return;
  let skel = appState.currentSkeleton;
  const isReplay = skel && typeof skel.up_to_delta === "number";
  // Replay snapshots already include all 3 preset coordinates in `pos`; avoid clobbering replay with live skeleton
  if (!isReplay && (!skel || skel.layout !== layoutKey)) {
    try {
      const reqOpts = { ...fetchOpts };
      if (!reqOpts.max_nodes && skel?.truncated && skel?.max_nodes) {
        reqOpts.max_nodes = skel.max_nodes;
        reqOpts.rank = skel.rank || "degree";
      }
      skel = await api.skeleton(appState.activeSlug, appState.mode, layoutKey, reqOpts);
      appState.currentSkeleton = skel;
    } catch {
      return;
    }
  }
  const posMap = new Map();
  for (const n of skel.nodes || []) {
    posMap.set(n.id, resolveNodePos(n, layoutKey));
  }
  const pad = getAdaptiveFitPadding();
  if (activeRenderer === "webgl" && webglRenderer && webglGraphState) {
    webglGraphState.layoutKey = layoutKey;
    for (const n of webglGraphState.nodes || []) {
      const p = posMap.get(n.id);
      if (p) {
        n.x = p.x;
        n.y = p.y;
      }
    }
    const payload = buildWebGLPayload(webglGraphState);
    webglGraphState._visibleNodes = payload.nodes;
    webglRenderer.setData(payload);
    webglRenderer.fit(pad);
    return;
  }
  if (!cy) return;
  cy.batch(() => {
    cy.nodes(".kg-node").forEach((ele) => {
      const p = posMap.get(ele.id());
      if (p) ele.position(p);
    });
  });
  cy.fit(undefined, pad);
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
  if (appState.view !== "graph") return;
  if (activeRenderer === "webgl" && webglRenderer && webglGraphState) {
    const payload = buildWebGLPayload(webglGraphState);
    webglGraphState._visibleNodes = payload.nodes;
    webglRenderer.setData(payload);
    webglRenderer.render();
    return;
  }
  if (!cy) return;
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
  const nSet = new Set(nodeIds || []);
  const eSet = new Set(edgeIds || []);
  if (activeRenderer === "webgl" && webglRenderer && webglGraphState) {
    webglGraphState.highlightNodeIds = nSet;
    webglGraphState.highlightEdgeIds = eSet;
    const payload = buildWebGLPayload(webglGraphState);
    webglGraphState._visibleNodes = payload.nodes;
    webglRenderer.setData(payload);
    webglRenderer.render();
    return;
  }
  if (!cy) return;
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
  if (activeRenderer === "webgl" && webglRenderer && webglGraphState) {
    if (webglGraphState.highlightNodeIds || webglGraphState.highlightEdgeIds) {
      webglGraphState.highlightNodeIds = null;
      webglGraphState.highlightEdgeIds = null;
      const payload = buildWebGLPayload(webglGraphState);
      webglGraphState._visibleNodes = payload.nodes;
      webglRenderer.setData(payload);
      webglRenderer.render();
    }
    return;
  }
  if (!cy) return;
  cy.batch(() => {
    cy.elements().removeClass("dimmed highlighted path-hl");
  });
}

/**
 * Merge newly fetched /ego neighborhood nodes and edges into the active canvas
 * (both Cytoscape Canvas2D and WebGL) and highlight the expanded neighborhood.
 */
export function mergeEgoExpansion(
  centerId,
  newNodes = [],
  newEdges = [],
  { egoNodeIds = [], egoEdgeIds = [], slug = null, isOverview = false } = {}
) {
  const idFor = (rid) => (isOverview && slug && !String(rid).includes("::") ? `${slug}::${rid}` : rid);
  const resolvedCenterId = idFor(centerId);
  const hlClass = appState.highlightDelta ? " delta-hl" : "";

  let centerPos = { x: 0, y: 0 };
  if (cy) {
    const cEle = cy.getElementById(resolvedCenterId);
    if (cEle && cEle.length > 0) {
      centerPos = cEle.position();
    }
  } else if (webglGraphState) {
    const found = (webglGraphState.nodes || []).find((n) => n.id === resolvedCenterId);
    if (found) centerPos = resolveNodePos(found, webglGraphState.layoutKey || "force");
  }

  let addedNodes = 0;
  let addedEdges = 0;
  const totalNew = Math.max(1, newNodes.length);
  const radius = Math.max(120, Math.min(260, 90 + totalNew * 6));

  const positionedNodes = newNodes.map((n, idx) => {
    const nid = idFor(n.id);
    const angle = (2 * Math.PI * idx) / totalNew;
    const hasPos = typeof n.x === "number" && typeof n.y === "number";
    const x = hasPos ? n.x : centerPos.x + Math.cos(angle) * radius;
    const y = hasPos ? n.y : centerPos.y + Math.sin(angle) * radius;
    return {
      ...n,
      id: nid,
      record_id: n.record_id || n.id,
      graph_id: n.graph_id || slug || undefined,
      type: n.type || (String(n.id || "").includes(":") ? String(n.id).split(":")[0] : "concept"),
      label: n.label || n.id,
      status: n.status || "active",
      delta_state: n.delta_state || "base",
      degree: Number(n.degree) || 1,
      x,
      y,
    };
  });

  const normalizedEdges = newEdges.map((e) => ({
    ...e,
    id: idFor(e.id),
    record_id: e.record_id || e.id,
    graph_id: e.graph_id || slug || undefined,
    src: idFor(e.src),
    dst: idFor(e.dst),
    rel: e.rel || "related_to",
    dir: e.dir || "directed",
    polarity: e.polarity || "asserted",
    status: e.status || "active",
    delta_state: e.delta_state || "base",
  }));

  // Keep underlying skeleton/job data in sync so renderer toggles retain expanded nodes
  const targetData = lastRenderJob?.data;
  if (targetData && Array.isArray(targetData.nodes) && Array.isArray(targetData.edges)) {
    const existingN = new Set(targetData.nodes.map((n) => n.id));
    const existingE = new Set(targetData.edges.map((e) => e.id));
    for (const n of positionedNodes) {
      if (!existingN.has(n.id)) {
        targetData.nodes.push(n);
        existingN.add(n.id);
      }
    }
    for (const e of normalizedEdges) {
      if (!existingE.has(e.id) && existingN.has(e.src) && existingN.has(e.dst)) {
        targetData.edges.push(e);
        existingE.add(e.id);
      }
    }
  }

  if (activeRenderer === "webgl" && webglRenderer && webglGraphState) {
    const existingN = new Set((webglGraphState.nodes || []).map((n) => n.id));
    const existingE = new Set((webglGraphState.edges || []).map((e) => e.id));
    for (const n of positionedNodes) {
      if (!existingN.has(n.id)) {
        webglGraphState.nodes.push(n);
        existingN.add(n.id);
        addedNodes += 1;
      }
    }
    for (const e of normalizedEdges) {
      if (!existingE.has(e.id) && existingN.has(e.src) && existingN.has(e.dst)) {
        webglGraphState.edges.push(e);
        existingE.add(e.id);
        addedEdges += 1;
      }
    }
  } else if (cy) {
    const toAdd = [];
    const presentNodes = new Set();
    cy.nodes().forEach((ele) => presentNodes.add(ele.id()));
    for (const n of positionedNodes) {
      if (presentNodes.has(n.id)) continue;
      presentNodes.add(n.id);
      addedNodes += 1;
      toAdd.push({
        group: "nodes",
        classes: `kg-node${hlClass}`,
        data: {
          id: n.id,
          graph_id: n.graph_id,
          record_id: n.record_id,
          type: n.type,
          label: n.label,
          status: n.status,
          audit_status: n.audit_status || "",
          conflict_flag: n.conflict_flag ? 1 : 0,
          delta_state: n.delta_state,
          degree: n.degree,
          xref_count: n.xref_count || 0,
        },
        position: { x: n.x, y: n.y },
      });
    }
    for (const e of normalizedEdges) {
      if (cy.getElementById(e.id).length > 0) continue;
      if (!presentNodes.has(e.src) || !presentNodes.has(e.dst)) continue;
      addedEdges += 1;
      toAdd.push({
        group: "edges",
        classes: hlClass.trim(),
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
          conflict_flag: e.conflict_flag ? 1 : 0,
          delta_state: e.delta_state,
        },
      });
    }
    if (toAdd.length > 0) {
      cy.batch(() => {
        cy.add(toAdd);
      });
      applyCanvasFilters();
    }
  }

  const hlNodes = egoNodeIds.map(idFor);
  const hlEdges = egoEdgeIds.map(idFor);
  highlightSubset(hlNodes, hlEdges, "highlighted");

  if (targetData) {
    updateTruncationHud(targetData);
  }
  const deltaSummary = addedNodes || addedEdges ? ` (+${addedNodes}N, +${addedEdges}E merged)` : "";
  setHud(`Expanded /ego for ${centerId} · ${hlNodes.length}N · ${hlEdges.length}E${deltaSummary}`);
  return { addedNodes, addedEdges };
}

export function focusElement(recordId, slug = null) {
  if (activeRenderer === "webgl" && webglRenderer && webglRenderer.isSupported()) {
    if (webglRenderer.centerOnNode(recordId, 1.15)) {
      webglRenderer.setSelectedId(recordId);
      return;
    }
    if (slug) {
      const prefixed = `${slug}::${recordId}`;
      if (webglRenderer.centerOnNode(prefixed, 1.15)) {
        webglRenderer.setSelectedId(prefixed);
        return;
      }
    }
    webglRenderer.setSelectedId(recordId);
    return;
  }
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
 * Highlight dry-run Delta Studio preview diffs directly on the active canvas (Canvas2D or WebGL):
 * - additions: green dashed border/line
 * - updates/supersessions: amber border/line
 * - conflicts: red halo/underlay
 */
export function clearDeltaPreviewDiff() {
  if (activeRenderer === "webgl" && webglRenderer && webglGraphState) {
    webglGraphState.deltaPreviewDiff = null;
    const payload = buildWebGLPayload(webglGraphState);
    webglGraphState._visibleNodes = payload.nodes;
    webglRenderer.setDeltaPreviewDiff(null);
    webglRenderer.setData(payload);
    webglRenderer.render();
    return;
  }
  if (!cy) return;
  cy.batch(() => {
    cy.elements(".delta-preview-added, .delta-preview-updated, .delta-preview-conflict")
      .removeClass("delta-preview-added delta-preview-updated delta-preview-conflict");
    cy.elements("[data-delta-preview='true']").remove();
  });
}

export function applyDeltaPreviewDiff(preview) {
  if (!preview || typeof preview !== "object") return;
  if (activeRenderer === "webgl" && webglRenderer && webglGraphState) {
    const resolved = resolveDeltaPreviewForState(webglGraphState, preview);
    webglGraphState.deltaPreviewDiff = resolved ? preview : null;
    const payload = buildWebGLPayload(webglGraphState);
    webglGraphState._visibleNodes = payload.nodes;
    webglRenderer.setDeltaPreviewDiff(resolved);
    webglRenderer.setData(payload);
    webglRenderer.render();
    return;
  }
  if (!cy) return;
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
