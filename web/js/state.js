// Central reactive application state + URL hash deep-linking

export const appState = {
  view: "meta", // meta | overview | graph | table | deltas | audit | schema | archive | delta-studio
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
  const [pathPart, qsPart] = raw.split("?");
  const segs = pathPart.split("/").filter(Boolean);
  if (segs[0]) {
    appState.view = segs[0];
  }
  if (segs[0] === "graph" && segs[1]) {
    appState.activeSlug = decodeURIComponent(segs[1]);
  }
  if (qsPart) {
    const qs = new URLSearchParams(qsPart);
    if (qs.get("mode") === "canonical") appState.mode = "canonical";
    if (qs.get("node")) appState.selectedRecordId = qs.get("node");
  }
}
