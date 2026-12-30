//! High-level `GraphCanvas` orchestrator combining WebGL2 SDF renderer (default),
//! Canvas2D fallback, SpatialIndex hit-testing, ResizeObserver cached dims, single rAF loop,
//! inertial pan/zoom/pinch, keyboard navigation, Color-By encodings, and smooth layout morphing.

import {
  EF_CONFLICT,
  EF_DIRECTED,
  EF_REFUTED,
  EF_XREF_BRIDGE,
  NF_CONFLICT,
  statusNameFromFlags,
} from "./binary_codec.js";
import { Canvas2DRenderer } from "./renderer_2d.js";
import { WebGL2Renderer, hexToRgb } from "./renderer_webgl2.js";
import { SpatialIndex } from "./spatial_index.js";

const DEFAULT_NODE_PALETTE = {
  concept: "#38bdf8",
  claim: "#a78bfa",
  evidence: "#34d399",
  source: "#fbbf24",
  person: "#fb7185",
  organization: "#f97316",
  method: "#22d3ee",
  tool: "#818cf8",
  dataset: "#14b8a6",
  event: "#f472b6",
  metric: "#c084fc",
  location: "#4ade80",
};

const COMMUNITY_PALETTE = [
  "#38bdf8", "#a78bfa", "#34d399", "#fbbf24", "#fb7185",
  "#22d3ee", "#f97316", "#818cf8", "#f472b6", "#4ade80",
  "#e879f9", "#facc15",
];

const STATUS_COLORS = {
  active: "#34d399",
  disputed: "#f59e0b",
  retracted: "#ef4444",
  superseded: "#94a3b8",
};

const DEFAULT_EDGE_PALETTE = {
  supports: "#34d399",
  contradicts: "#ef4444",
  causes: "#fb923c",
  analogous_to: "#c084fc",
  isomorphic_to: "#c084fc",
  supersedes: "#94a3b8",
  uses: "#38bdf8",
  derived_from: "#22d3ee",
  related_to: "#64748b",
  authored_by: "#f472b6",
};

function shapeForType(typeName) {
  switch (typeName) {
    case "method": case "tool": case "organization": return 1; // rounded rect
    case "claim": case "metric": return 2; // diamond
    case "source": case "dataset": return 3; // hexagon
    default: return 0; // circle
  }
}

function heatColor(t) {
  const c = Math.max(0, Math.min(1, t));
  if (c < 0.5) {
    const k = c * 2;
    return [0.16 + 0.08 * k, 0.45 + 0.40 * k, 0.85 - 0.15 * k];
  }
  const k = (c - 0.5) * 2;
  return [0.24 + 0.72 * k, 0.85 - 0.30 * k, 0.70 - 0.55 * k];
}

export class GraphCanvas {
  constructor(container, { onSelectNode, onHoverNode, onRendererChange, preferredRenderer = "webgl2" } = {}) {
    this.container = container;
    this.onSelectNode = onSelectNode || (() => {});
    this.onHoverNode = onHoverNode || (() => {});
    this.onRendererChange = onRendererChange || (() => {});
    this.preferredRenderer = preferredRenderer;

    this.glCanvas = document.createElement("canvas");
    this.glCanvas.className = "graph-surface graph-surface-gl";
    this.glCanvas.setAttribute("aria-hidden", "true");

    this.overlayCanvas = document.createElement("canvas");
    this.overlayCanvas.className = "graph-surface graph-surface-overlay";
    this.overlayCanvas.setAttribute("role", "img");
    this.overlayCanvas.setAttribute("aria-label", "Interactive knowledge graph visualization");
    this.overlayCanvas.tabIndex = 0;

    this.container.replaceChildren(this.glCanvas, this.overlayCanvas);

    this.renderer = null;
    this.initRenderer(preferredRenderer);

    this.spatial = new SpatialIndex();
    this.data = null;
    this.colorBy = "type";
    this.showLabels = true;
    this.activeFilters = {
      types: null,
      statuses: null,
      minConfidence: 0,
      community: null,
      highlightNodes: null,
      highlightEdges: null,
    };

    // Camera state
    this.panX = 0;
    this.panY = 0;
    this.zoom = 1;
    this.targetPanX = 0;
    this.targetPanY = 0;
    this.targetZoom = 1;
    this.animatingCamera = false;

    // Layout morph state
    this.morphStart = 0;
    this.morph = 1;
    this.morphDuration = 320;
    this.lastPositions = null;

    // Interaction state
    this.hoveredIdx = -1;
    this.selectedIdx = -1;
    this.isDragging = false;
    this.dragMoved = false;
    this.lastPtrX = 0;
    this.lastPtrY = 0;
    this.activePointers = new Map();
    this.pinchDist0 = 0;
    this.pinchZoom0 = 1;

    // Cached dimensions (zero layout thrash during mousemove/wheel!)
    this.width = Math.max(1, container.clientWidth || 800);
    this.height = Math.max(1, container.clientHeight || 600);
    this.dpr = Math.min(2, window.devicePixelRatio || 1);
    this.rectLeft = 0;
    this.rectTop = 0;

    this.nodeState = new Float32Array(0);
    this.edgeState = new Float32Array(0);
    this.nodeRadii = new Float32Array(0);
    this.rafId = 0;
    this.dirty = false;
    this.theme = this._readTheme();

    this.ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        this.width = Math.max(1, entry.contentRect.width);
        this.height = Math.max(1, entry.contentRect.height);
      }
      const r = this.overlayCanvas.getBoundingClientRect();
      this.rectLeft = r.left;
      this.rectTop = r.top;
      this.dpr = Math.min(2, window.devicePixelRatio || 1);
      this.renderer?.resize(this.width, this.height, this.dpr);
      this.requestRender();
    });
    this.ro.observe(this.container);

    this._bindEvents();
  }

  initRenderer(mode = "webgl2") {
    this.renderer?.dispose?.();
    if (mode === "webgl2") {
      try {
        this.renderer = new WebGL2Renderer(this.glCanvas, this.overlayCanvas);
        this.glCanvas.classList.remove("hidden");
      } catch {
        this.renderer = new Canvas2DRenderer(this.overlayCanvas);
        this.glCanvas.classList.add("hidden");
      }
    } else {
      this.renderer = new Canvas2DRenderer(this.overlayCanvas);
      this.glCanvas.classList.add("hidden");
    }
    this.renderer.resize(this.width || 800, this.height || 600, this.dpr || 1);
    this.onRendererChange(this.renderer.kind);
  }

  setRendererMode(mode) {
    if (this.renderer?.kind === mode) return;
    this.preferredRenderer = mode;
    this.initRenderer(mode);
    if (this.data) {
      this._uploadCurrentData(false);
      this.recomputeStates();
      this.requestRender();
    }
  }

  _readTheme() {
    const isDark = document.documentElement.dataset.theme
      ? document.documentElement.dataset.theme === "dark"
      : window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? true;
    return isDark
      ? {
          isDark: true,
          bgRgb: [0.05, 0.07, 0.11],
          bgCss: "#0f172a",
          accentRgb: [0.22, 0.74, 0.97],
          accentCss: "rgba(56,189,248,0.34)",
          accentSolid: "#38bdf8",
          dangerRgb: [0.94, 0.27, 0.27],
          dangerCss: "rgba(239,68,68,0.34)",
          dangerSolid: "#ef4444",
          label: "#e2e8f0",
          labelMuted: "#94a3b8",
          labelFocus: "#ffffff",
          labelBg: "rgba(15, 23, 42, 0.80)",
          labelBgFocus: "rgba(14, 116, 144, 0.92)",
        }
      : {
          isDark: false,
          bgRgb: [0.97, 0.98, 0.99],
          bgCss: "#ffffff",
          accentRgb: [0.01, 0.52, 0.78],
          accentCss: "rgba(2,132,199,0.28)",
          accentSolid: "#0284c7",
          dangerRgb: [0.86, 0.15, 0.15],
          dangerCss: "rgba(220,38,38,0.28)",
          dangerSolid: "#dc2626",
          label: "#0f172a",
          labelMuted: "#475569",
          labelFocus: "#ffffff",
          labelBg: "rgba(255, 255, 255, 0.88)",
          labelBgFocus: "rgba(2, 132, 199, 0.94)",
        };
  }

  refreshTheme() {
    this.theme = this._readTheme();
    this.requestRender();
  }

  _buildNodeColors(data) {
    const n = data.nodeCount;
    const colors = new Float32Array(n * 4);
    const maxPr = data.stats.maxPr || 1;
    const maxBw = data.stats.maxBw || 1;
    for (let i = 0; i < n; i += 1) {
      let rgb;
      if (this.colorBy === "community") {
        const cid = data.nodes.communityIdx[i];
        rgb = hexToRgb(COMMUNITY_PALETTE[cid % COMMUNITY_PALETTE.length]);
      } else if (this.colorBy === "pagerank") {
        rgb = heatColor(Math.sqrt(data.nodes.pagerank[i] / maxPr));
      } else if (this.colorBy === "betweenness") {
        rgb = heatColor(Math.sqrt(data.nodes.betweenness[i] / maxBw));
      } else if (this.colorBy === "confidence") {
        rgb = heatColor(data.nodes.confidence[i]);
      } else if (this.colorBy === "status") {
        const st = statusNameFromFlags(data.nodes.flags[i]);
        rgb = hexToRgb(STATUS_COLORS[st] || "#64748b");
      } else {
        const tname = data.typeNames[data.nodes.typeIdx[i]] || "concept";
        rgb = hexToRgb(DEFAULT_NODE_PALETTE[tname] || "#64748b");
      }
      colors[i * 4] = rgb[0];
      colors[i * 4 + 1] = rgb[1];
      colors[i * 4 + 2] = rgb[2];
      colors[i * 4 + 3] = 1.0;
    }
    return colors;
  }

  _uploadCurrentData(shouldMorph = false) {
    const data = this.data;
    if (!data) return;
    const n = data.nodeCount;
    const e = data.edgeCount;
    const radii = new Float32Array(n);
    const shapes = new Float32Array(n);
    const maxPr = data.stats.maxPr || 1;
    for (let i = 0; i < n; i += 1) {
      const imp = Math.sqrt(data.nodes.pagerank[i] / maxPr);
      radii[i] = 5.0 + imp * 13.0 + Math.min(5.0, Math.log1p(data.nodes.degree[i]) * 1.4);
      shapes[i] = shapeForType(data.typeNames[data.nodes.typeIdx[i]]);
    }
    this.nodeRadii = radii;
    const colors = this._buildNodeColors(data);

    const edgeColors = new Float32Array(e * 4);
    const edgeWidths = new Float32Array(e);
    const edgeStyles = new Float32Array(e);
    for (let i = 0; i < e; i += 1) {
      const rel = data.relNames[data.edges.relIdx[i]] || "related_to";
      const ef = data.edges.flags[i];
      const rgb = (ef & EF_REFUTED) !== 0
        ? hexToRgb("#ef4444")
        : (ef & EF_XREF_BRIDGE) !== 0
          ? hexToRgb("#38bdf8")
          : hexToRgb(DEFAULT_EDGE_PALETTE[rel] || "#64748b");
      edgeColors[i * 4] = rgb[0];
      edgeColors[i * 4 + 1] = rgb[1];
      edgeColors[i * 4 + 2] = rgb[2];
      edgeColors[i * 4 + 3] = 0.85;
      edgeWidths[i] = 1.0 + (data.edges.confidence[i] || 0.5) * 1.6;
      let style = 0;
      if ((ef & EF_REFUTED) !== 0) style = 1;
      else if ((ef & EF_XREF_BRIDGE) !== 0) style = 2;
      if ((ef & EF_DIRECTED) !== 0) style |= 8;
      edgeStyles[i] = style;
    }

    const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    const canMorph = shouldMorph && !reduced && this.lastPositions && this.lastPositions.length === n * 2;
    this.renderer.uploadData(data, {
      radii,
      colors,
      shapes,
      edgeColors,
      edgeWidths,
      edgeStyles,
      prevPositions: canMorph ? this.lastPositions : null,
    });
    this.spatial.build(data.nodes.x, data.nodes.y, radii, n);
    this.nodeState = new Float32Array(n);
    this.edgeState = new Float32Array(e);

    const nextPos = new Float32Array(n * 2);
    for (let i = 0; i < n; i += 1) {
      nextPos[i * 2] = data.nodes.x[i];
      nextPos[i * 2 + 1] = data.nodes.y[i];
    }
    this.lastPositions = nextPos;

    if (canMorph) {
      this.morphStart = performance.now();
      this.morph = 0;
    } else {
      this.morph = 1;
    }
  }

  setData(kgbData, { preserveCamera = false, morph = false, selectedId = null } = {}) {
    this.data = kgbData;
    this._uploadCurrentData(morph);
    this.selectedIdx = selectedId ? (kgbData.nodes.indexById.get(selectedId) ?? -1) : -1;
    this.hoveredIdx = -1;
    this.overlayCanvas.setAttribute(
      "aria-label",
      `Knowledge graph with ${kgbData.nodeCount} nodes and ${kgbData.edgeCount} edges`,
    );
    this.recomputeStates();
    if (!preserveCamera) this.fit({ animate: false });
    else this.requestRender();
  }

  setColorBy(mode) {
    this.colorBy = mode;
    if (!this.data) return;
    const colors = this._buildNodeColors(this.data);
    this.renderer.updateColors(colors);
    this.requestRender();
  }

  setShowLabels(show) {
    this.showLabels = Boolean(show);
    this.requestRender();
  }

  setFilters(patch) {
    this.activeFilters = { ...this.activeFilters, ...patch };
    this.recomputeStates();
    this.requestRender();
  }

  clearHighlights() {
    this.activeFilters.highlightNodes = null;
    this.activeFilters.highlightEdges = null;
    this.recomputeStates();
    this.requestRender();
  }

  selectNodeById(nodeId, { fly = true } = {}) {
    if (!this.data) return;
    const idx = nodeId ? (this.data.nodes.indexById.get(nodeId) ?? -1) : -1;
    this.selectedIdx = idx;
    this.recomputeStates();
    if (fly && idx >= 0) this.flyToIndex(idx);
    else this.requestRender();
  }

  recomputeStates() {
    if (!this.data) return;
    const { types, statuses, minConfidence, community, highlightNodes, highlightEdges } = this.activeFilters;
    const n = this.data.nodeCount;
    const e = this.data.edgeCount;
    const hasHl = highlightNodes && highlightNodes.size > 0;
    const ns = this.nodeState;
    const es = this.edgeState;

    for (let i = 0; i < n; i += 1) {
      let st = 0;
      const tname = this.data.typeNames[this.data.nodes.typeIdx[i]];
      const sname = statusNameFromFlags(this.data.nodes.flags[i]);
      const conf = this.data.nodes.confidence[i];
      const comm = this.data.nodes.communityIdx[i];
      const hidden =
        (types && !types.has(tname)) ||
        (statuses && !statuses.has(sname)) ||
        conf < (minConfidence || 0) ||
        (community !== null && community !== undefined && comm !== community);
      if (hidden) st |= 1;
      if (hasHl && !highlightNodes.has(this.data.nodes.ids[i])) st |= 2;
      if (i === this.hoveredIdx) st |= 4;
      if (i === this.selectedIdx) st |= 8;
      if ((this.data.nodes.flags[i] & NF_CONFLICT) !== 0) st |= 16;
      ns[i] = st;
    }

    const hasEdgeHl = highlightEdges && highlightEdges.size > 0;
    for (let i = 0; i < e; i += 1) {
      const s = this.data.edges.src[i];
      const d = this.data.edges.dst[i];
      let st = 0;
      if ((ns[s] & 1) !== 0 || (ns[d] & 1) !== 0) st |= 1;
      if (hasHl || hasEdgeHl) {
        const hit = hasEdgeHl
          ? highlightEdges.has(this.data.edges.ids[i])
          : highlightNodes.has(this.data.nodes.ids[s]) && highlightNodes.has(this.data.nodes.ids[d]);
        if (hit) st |= 4;
        else st |= 2;
      } else if (this.selectedIdx >= 0 && (s === this.selectedIdx || d === this.selectedIdx)) {
        st |= 4;
      } else if ((this.data.edges.flags[i] & EF_CONFLICT) !== 0) {
        st |= 4;
      }
      es[i] = st;
    }

    this.renderer.updateStates(ns, es);
  }

  fit({ padding = 56, animate = false } = {}) {
    if (!this.data || this.data.nodeCount === 0) return;
    const { minX, maxX, minY, maxY } = this.data.bounds;
    const bw = Math.max(40, maxX - minX);
    const bh = Math.max(40, maxY - minY);
    const cx = (minX + maxX) * 0.5;
    const cy = (minY + maxY) * 0.5;
    const availW = Math.max(100, this.width - padding * 2);
    const availH = Math.max(100, this.height - padding * 2);
    const z = Math.max(0.06, Math.min(2.6, Math.min(availW / bw, availH / bh)));
    const tx = -cx * z;
    const ty = -cy * z;
    if (animate) {
      this.targetZoom = z;
      this.targetPanX = tx;
      this.targetPanY = ty;
      this.animatingCamera = true;
    } else {
      this.zoom = z; this.panX = tx; this.panY = ty;
      this.targetZoom = z; this.targetPanX = tx; this.targetPanY = ty;
      this.animatingCamera = false;
    }
    this.requestRender();
  }

  flyToIndex(idx) {
    if (!this.data || idx < 0 || idx >= this.data.nodeCount) return;
    if (this.data.nodeCount <= 12) {
      this.fit({ animate: true });
      return;
    }
    const z = Math.max(this.zoom, 1.05);
    this.targetZoom = Math.min(2.6, z);
    this.targetPanX = -this.data.nodes.x[idx] * this.targetZoom;
    this.targetPanY = -this.data.nodes.y[idx] * this.targetZoom;
    this.animatingCamera = true;
    this.requestRender();
  }

  zoomBy(factor, clientX = null, clientY = null) {
    const sx = clientX !== null ? clientX - this.rectLeft - this.width * 0.5 : 0;
    const sy = clientY !== null ? clientY - this.rectTop - this.height * 0.5 : 0;
    const wx = (sx - this.panX) / this.zoom;
    const wy = (sy - this.panY) / this.zoom;
    const nextZ = Math.max(0.04, Math.min(6.0, this.zoom * factor));
    this.zoom = nextZ;
    this.panX = sx - wx * nextZ;
    this.panY = sy - wy * nextZ;
    this.targetZoom = this.zoom;
    this.targetPanX = this.panX;
    this.targetPanY = this.panY;
    this.animatingCamera = false;
    this.requestRender();
  }

  screenToWorld(clientX, clientY) {
    const sx = clientX - this.rectLeft - this.width * 0.5;
    const sy = clientY - this.rectTop - this.height * 0.5;
    return [(sx - this.panX) / this.zoom, (sy - this.panY) / this.zoom];
  }

  requestRender() {
    this.dirty = true;
    if (this.rafId) return;
    this.rafId = requestAnimationFrame((now) => this._frame(now));
  }

  _frame(now) {
    this.rafId = 0;
    let keepGoing = false;

    if (this.morph < 1) {
      const t = Math.min(1, (now - this.morphStart) / this.morphDuration);
      this.morph = 1 - Math.pow(1 - t, 3); // cubic ease-out
      if (t < 1) keepGoing = true;
    }

    if (this.animatingCamera) {
      this.panX += (this.targetPanX - this.panX) * 0.22;
      this.panY += (this.targetPanY - this.panY) * 0.22;
      this.zoom += (this.targetZoom - this.zoom) * 0.22;
      if (
        Math.abs(this.targetPanX - this.panX) > 0.3 ||
        Math.abs(this.targetPanY - this.panY) > 0.3 ||
        Math.abs(this.targetZoom - this.zoom) > 0.002
      ) {
        keepGoing = true;
      } else {
        this.panX = this.targetPanX;
        this.panY = this.targetPanY;
        this.zoom = this.targetZoom;
        this.animatingCamera = false;
      }
    }

    this.dirty = false;
    this.renderer?.render({
      panX: this.panX,
      panY: this.panY,
      zoom: this.zoom,
      morph: this.morph,
      theme: this.theme,
      hoveredIdx: this.hoveredIdx,
      selectedIdx: this.selectedIdx,
      nodeState: this.nodeState,
      edgeState: this.edgeState,
      showLabels: this.showLabels,
    });

    if (keepGoing || this.dirty) {
      this.rafId = requestAnimationFrame((t) => this._frame(t));
    }
  }

  _updateRect() {
    const r = this.overlayCanvas.getBoundingClientRect();
    this.rectLeft = r.left;
    this.rectTop = r.top;
  }

  _bindEvents() {
    const el = this.overlayCanvas;

    el.addEventListener("pointerdown", (ev) => {
      this._updateRect();
      el.setPointerCapture(ev.pointerId);
      this.activePointers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
      if (this.activePointers.size === 2) {
        const pts = Array.from(this.activePointers.values());
        this.pinchDist0 = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
        this.pinchZoom0 = this.zoom;
        this.isDragging = false;
        return;
      }
      this.isDragging = true;
      this.dragMoved = false;
      this.lastPtrX = ev.clientX;
      this.lastPtrY = ev.clientY;
    });

    el.addEventListener("pointermove", (ev) => {
      if (this.activePointers.has(ev.pointerId)) {
        this.activePointers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
      }
      if (this.activePointers.size === 2) {
        const pts = Array.from(this.activePointers.values());
        const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
        const midX = (pts[0].x + pts[1].x) * 0.5;
        const midY = (pts[0].y + pts[1].y) * 0.5;
        const desired = this.pinchZoom0 * (dist / this.pinchDist0);
        this.zoomBy(desired / this.zoom, midX, midY);
        return;
      }
      if (this.isDragging) {
        const dx = ev.clientX - this.lastPtrX;
        const dy = ev.clientY - this.lastPtrY;
        if (Math.abs(dx) > 2 || Math.abs(dy) > 2) this.dragMoved = true;
        this.lastPtrX = ev.clientX;
        this.lastPtrY = ev.clientY;
        this.panX += dx;
        this.panY += dy;
        this.targetPanX = this.panX;
        this.targetPanY = this.panY;
        this.animatingCamera = false;
        this.requestRender();
        return;
      }
      if (!this.data) return;
      const [wx, wy] = this.screenToWorld(ev.clientX, ev.clientY);
      const hit = this.spatial.hitTest(wx, wy, 5 / Math.max(0.2, this.zoom));
      if (hit !== this.hoveredIdx && (hit < 0 || (this.nodeState[hit] & 1) === 0)) {
        this.hoveredIdx = hit;
        el.style.cursor = hit >= 0 ? "pointer" : "grab";
        this.recomputeStates();
        this.onHoverNode(hit >= 0 ? this.data.nodes.ids[hit] : null, hit >= 0 ? this.data.nodes.labels[hit] : null, ev.clientX, ev.clientY);
        this.requestRender();
      }
    });

    const onUp = (ev) => {
      this.activePointers.delete(ev.pointerId);
      if (this.isDragging && !this.dragMoved && this.data) {
        this._updateRect();
        const [wx, wy] = this.screenToWorld(ev.clientX, ev.clientY);
        const hit = this.spatial.hitTest(wx, wy, 6 / Math.max(0.2, this.zoom));
        const valid = hit >= 0 && (this.nodeState[hit] & 1) === 0 ? hit : -1;
        this.selectedIdx = valid;
        this.recomputeStates();
        this.onSelectNode(valid >= 0 ? this.data.nodes.ids[valid] : null);
        this.requestRender();
      }
      this.isDragging = false;
    };
    el.addEventListener("pointerup", onUp);
    el.addEventListener("pointercancel", onUp);
    el.addEventListener("pointerleave", () => {
      if (this.hoveredIdx >= 0) {
        this.hoveredIdx = -1;
        this.recomputeStates();
        this.onHoverNode(null, null, 0, 0);
        this.requestRender();
      }
    });

    el.addEventListener("wheel", (ev) => {
      ev.preventDefault();
      this._updateRect();
      const factor = Math.exp(-ev.deltaY * 0.0014);
      this.zoomBy(factor, ev.clientX, ev.clientY);
    }, { passive: false });

    el.addEventListener("keydown", (ev) => {
      if (ev.key === "+" || ev.key === "=") { ev.preventDefault(); this.zoomBy(1.22); }
      else if (ev.key === "-") { ev.preventDefault(); this.zoomBy(0.82); }
      else if (ev.key === "0") { ev.preventDefault(); this.fit({ animate: true }); }
      else if (ev.key === "ArrowLeft") { this.panX += 48; this.requestRender(); }
      else if (ev.key === "ArrowRight") { this.panX -= 48; this.requestRender(); }
      else if (ev.key === "ArrowUp") { this.panY += 48; this.requestRender(); }
      else if (ev.key === "ArrowDown") { this.panY -= 48; this.requestRender(); }
    });
  }

  getRendererKind() {
    return this.renderer?.kind || "webgl2";
  }

  dispose() {
    if (this.rafId) cancelAnimationFrame(this.rafId);
    this.ro.disconnect();
    this.renderer?.dispose?.();
  }
}
