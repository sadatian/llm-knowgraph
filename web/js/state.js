// Central reactive application state + URL hash deep-linking

export const GRAPH_MODES = new Set(["meta", "overview", "graph"]);
export const DATA_SUBTABS = new Set(["table", "audit", "schema"]);
export const DELTA_STUDIO_TABS = new Set(["draft", "archive"]);

export const appState = {
  view: "meta", // meta | overview | graph | table | audit | schema | delta-studio
  graphMode: "meta", // meta | overview | graph
  dataSubtab: "table", // table | audit | schema
  deltaStudioTab: "draft", // draft | archive
  hasActiveSubgraph: false,
  activeSlug: null,
  mode: "folded", // folded | canonical
  layout: "force", // force | hierarchical | concentric
  renderer: "auto", // auto | canvas2d | webgl
  highlightDelta: true,
  onlyConflicts: false,
  hideInactive: false,
  localFilter: "",
  hiddenNodeTypes: new Set(),
  selectedRecordId: null,
  selectedRecordType: null,
  schema: null,
  meta: null,
  currentSkeleton: null,
  deltaPreviewDiff: null, // { slug, added_ids, updated_ids, conflict_ids }
};

export function syncHash() {
  const params = new URLSearchParams();
  if (appState.view === "delta-studio" && appState.deltaStudioTab === "archive") {
    params.set("tab", "archive");
  }
  if (appState.mode !== "folded") params.set("mode", appState.mode);
  if (appState.selectedRecordId) params.set("node", appState.selectedRecordId);
  const qs = params.toString() ? `?${params.toString()}` : "";
  const base =
    appState.view === "graph" && appState.activeSlug
      ? `#/graph/${encodeURIComponent(appState.activeSlug)}`
      : `#/${appState.view}`;
  if (window.location.hash !== base + qs) {
    window.history.replaceState(null, "", base + qs);
  }
}

export function parseInitialHash() {
  const raw = window.location.hash.replace(/^#\/?/, "");
  if (!raw) return;
  if (raw.startsWith("view=") || raw.includes("&view=")) {
    const qs = new URLSearchParams(raw);
    const v = qs.get("view");
    if (v) {
      if (v === "graph-view") {
        appState.view = GRAPH_MODES.has(appState.graphMode) ? appState.graphMode : "meta";
      } else if (v === "data") {
        appState.view = DATA_SUBTABS.has(appState.dataSubtab) ? appState.dataSubtab : "table";
      } else if (v === "archive") {
        appState.view = "delta-studio";
        appState.deltaStudioTab = "archive";
      } else if (v === "deltas") {
        appState.view = "delta-studio";
      } else {
        appState.view = v;
        if (GRAPH_MODES.has(v)) appState.graphMode = v;
        if (DATA_SUBTABS.has(v)) appState.dataSubtab = v;
      }
    }
    const tab = qs.get("tab");
    if (appState.view === "delta-studio" && tab && DELTA_STUDIO_TABS.has(tab)) {
      appState.deltaStudioTab = tab;
    }
    const slug = qs.get("slug");
    if (slug) appState.activeSlug = decodeURIComponent(slug);
    if (qs.get("mode") === "canonical") appState.mode = "canonical";
    if (qs.get("node")) appState.selectedRecordId = qs.get("node");
    return;
  }
  const [pathPart, qsPart] = raw.split("?");
  const segs = pathPart.split("/").filter(Boolean);
  if (segs[0]) {
    if (segs[0] === "graph-view") {
      appState.view = GRAPH_MODES.has(appState.graphMode) ? appState.graphMode : "meta";
    } else if (segs[0] === "data") {
      appState.view = DATA_SUBTABS.has(appState.dataSubtab) ? appState.dataSubtab : "table";
    } else if (segs[0] === "archive") {
      appState.view = "delta-studio";
      appState.deltaStudioTab = "archive";
    } else if (segs[0] === "deltas") {
      appState.view = "delta-studio";
    } else {
      appState.view = segs[0];
      if (GRAPH_MODES.has(segs[0])) appState.graphMode = segs[0];
      if (DATA_SUBTABS.has(segs[0])) appState.dataSubtab = segs[0];
    }
  }
  if (segs[0] === "graph" && segs[1]) {
    appState.activeSlug = decodeURIComponent(segs[1]);
  }
  if (qsPart) {
    const qs = new URLSearchParams(qsPart);
    const tab = qs.get("tab");
    if (appState.view === "delta-studio" && tab && DELTA_STUDIO_TABS.has(tab)) {
      appState.deltaStudioTab = tab;
    }
    if (qs.get("mode") === "canonical") appState.mode = "canonical";
    if (qs.get("node")) appState.selectedRecordId = qs.get("node");
  }
}
