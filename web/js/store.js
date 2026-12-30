//! Reactive state store with `navSeq` race guard, hash router (with v4 legacy alias map),
//! and clean source-switch reset.

const LEGACY_WORKSPACE_MAP = {
  explorer: "graph",
  overview: "graph",
  meta: "graph",
  graph: "graph",
  data: "data",
  audit: "data",
  schema: "data",
  archive: "data",
  table: "data",
  insights: "insights",
  analytics: "insights",
  delta: "graph",
  "delta-studio": "graph",
};

const LEGACY_SUBTAB_MAP = {
  audit: "diagnostics",
  diagnostics: "diagnostics",
  table: "records",
  records: "records",
  schema: "schema",
  archive: "archive",
};

export function createInitialState() {
  return {
    workspace: "graph", // "graph" | "data" | "insights"
    graphMode: "partition", // "catalog" | "universe" | "partition"
    dataSubtab: "records", // "records" | "diagnostics" | "schema" | "archive"
    activeGraphId: null,
    layout: "force", // "force" | "hierarchical" | "radial" | "clustered"
    colorBy: "type", // "type" | "community" | "pagerank" | "betweenness" | "confidence" | "status"
    rank: "pagerank",
    maxNodes: 0,
    asOf: "",
    showLabels: true,
    selectedRecordId: null,
    selectedNodeIds: new Set(),
    egoCenter: null,
    egoHops: 1,
    egoDirection: "both",
    pathSrc: "",
    pathDst: "",
    pathWeight: "unweighted",
    pathDirected: false,
    filterTypes: new Set(), // empty = all visible
    filterStatuses: new Set(), // empty = all visible
    minConfidence: 0,
    isolatedCommunity: null,
    highlightNodes: null,
    highlightEdges: null,
    sourceLabel: "Server Workspace",
    isLocal: false,
    navSeq: 0,
    catalog: null,
    schema: null,
    health: null,
    currentTopology: null,
    currentInsights: null,
    rendererKind: "webgl2",
  };
}

export class AppStore {
  constructor() {
    this.state = createInitialState();
    this.listeners = new Set();
  }

  subscribe(fn) {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  patch(partial, reason = "update") {
    Object.assign(this.state, partial);
    for (const fn of this.listeners) fn(this.state, reason);
  }

  nextNavSeq() {
    this.state.navSeq += 1;
    return this.state.navSeq;
  }

  resetForNewSource({ sourceLabel = "Server Workspace", isLocal = false } = {}) {
    const prevWorkspace = this.state.workspace;
    const next = createInitialState();
    next.workspace = prevWorkspace;
    next.sourceLabel = sourceLabel;
    next.isLocal = isLocal;
    next.navSeq = this.state.navSeq + 1;
    this.state = next;
    for (const fn of this.listeners) fn(this.state, "source_reset");
  }

  readHash() {
    const raw = String(window.location.hash || "").replace(/^#/, "").trim();
    if (!raw) return null;
    if (raw === "gdrive-picker" || raw.startsWith("gdrive-error=")) return { special: raw };
    const [pathPart, qsPart] = raw.split("?");
    const segs = pathPart.split("/").filter(Boolean).map(decodeURIComponent);
    const params = new URLSearchParams(qsPart || "");
    const first = (segs[0] || "graph").toLowerCase();
    const workspace = LEGACY_WORKSPACE_MAP[first] || "graph";
    let graphMode = params.get("mode");
    if (first === "meta") graphMode = "catalog";
    else if (first === "overview") graphMode = "universe";
    else if (!["catalog", "universe", "partition"].includes(graphMode)) graphMode = "partition";

    let dataSubtab = LEGACY_SUBTAB_MAP[first] || LEGACY_SUBTAB_MAP[params.get("tab") || ""] || "records";
    const graphId = params.get("graph") || (segs[1] && workspace !== "data" ? segs[1] : null);
    const nodeId = params.get("node") || null;
    return { workspace, graphMode, dataSubtab, graphId, nodeId };
  }

  writeHash() {
    const s = this.state;
    const params = new URLSearchParams();
    if (s.activeGraphId) params.set("graph", s.activeGraphId);
    if (s.workspace === "graph" && s.graphMode !== "partition") params.set("mode", s.graphMode);
    if (s.workspace === "data") params.set("tab", s.dataSubtab);
    if (s.selectedRecordId) params.set("node", s.selectedRecordId);
    const qs = params.toString();
    const target = `#${s.workspace}${qs ? `?${qs}` : ""}`;
    if (window.location.hash !== target) {
      window.history.replaceState(null, "", target);
    }
  }
}
