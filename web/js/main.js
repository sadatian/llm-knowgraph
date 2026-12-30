// Main application bootstrap, keyboard shortcuts, Ctrl+K FTS5 search, and view orchestration

import { api, clearClientCache, getLocalModeProvider, setLocalModeProvider } from "./api.js";
import {
  applyCanvasFilters,
  applyDeltaPreviewDiff,
  clearDeltaPreviewDiff,
  clearHighlights,
  fitCanvas,
  focusElement,
  getCy,
  highlightSubset,
  initCanvas,
  LARGE_GRAPH_NODE_THRESHOLD,
  LARGE_GRAPH_TOP_K,
  mergeEgoExpansion,
  refreshCanvasTheme,
  renderMetaGraph,
  renderOverviewSupergraph,
  renderSubgraph,
  resizeActiveCanvas,
  runDynamicLayout,
  setRendererPreference,
  switchPresetLayout,
  updateTruncationHud,
} from "./canvas.js";
import { renderDeltaStudioView } from "./delta_studio.js";
import { initGDriveModal, openGDriveModal, refreshGDriveStatus } from "./gdrive_modal.js";
import { clearInspector, inspectRecord, renderHubInspector } from "./inspector.js";
import {
  isLocalFsSupported,
  loadLocalKnowledgeGraphsWorkspace,
  pickKnowledgeGraphsDirectory,
} from "./local_fs_adapter.js";
import {
  clearClientState,
  loadClientState,
  loadLocalDirHandle,
  loadThemePreference,
  saveClientState,
  saveLocalDirHandle,
  saveThemePreference,
  THEME_STORAGE_KEY,
} from "./persistence.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";
import { initRollingTabIndicator, syncRollingTabIndicator } from "./tab_indicator.js";
import { initSourcesModal, openSourcesModal } from "./sources_modal.js";
import { appState, DATA_SUBTABS, DELTA_STUDIO_TABS, GRAPH_MODES, parseInitialHash, syncHash } from "./state.js";
import { createTabInfoBlock } from "./tab_info.js";
import {
  renderAuditView,
  renderSchemaView,
  renderTableView,
} from "./views.js";

const VALID_VIEWS = new Set([
  "graph-view",
  "meta",
  "overview",
  "graph",
  "data",
  "table",
  "audit",
  "schema",
  "delta-studio",
]);
const VALID_LAYOUTS = new Set(["force", "hierarchical", "concentric"]);
const VALID_RENDERERS = new Set(["auto", "canvas2d", "webgl"]);
const VALID_MODES = new Set(["folded", "canonical"]);
const THEME_CYCLE = ["system", "light", "dark"];
const prefersLightMq =
  typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia("(prefers-color-scheme: light)")
    : null;

let _currentThemePreference = loadThemePreference();

function syncThemeToggleUi(pref) {
  if (typeof document === "undefined") return;
  const btn = document.getElementById("theme-toggle");
  if (!btn) return;
  btn.dataset.themeMode = pref;
  btn.querySelector(".theme-icon-system")?.classList.toggle("hidden", pref !== "system");
  btn.querySelector(".theme-icon-light")?.classList.toggle("hidden", pref !== "light");
  btn.querySelector(".theme-icon-dark")?.classList.toggle("hidden", pref !== "dark");

  const osMode = prefersLightMq?.matches ? "Light" : "Dark";
  const label =
    pref === "light"
      ? "Theme: Light (click for Dark)"
      : pref === "dark"
        ? "Theme: Dark (click for System)"
        : `Theme: System (auto — ${osMode}; click for Light)`;
  btn.setAttribute("aria-label", label);
  btn.setAttribute("title", label);
}

function applyThemePreference(pref, { persist = false, refreshCanvas = true } = {}) {
  const normalized = THEME_CYCLE.includes(pref) ? pref : "system";
  _currentThemePreference = persist ? saveThemePreference(normalized) : normalized;

  if (typeof document !== "undefined") {
    const root = document.documentElement;
    if (normalized === "light" || normalized === "dark") {
      root.dataset.theme = normalized;
    } else {
      delete root.dataset.theme;
    }
    const meta = document.querySelector('meta[name="color-scheme"]');
    if (meta) {
      meta.setAttribute("content", normalized === "system" ? "light dark" : normalized);
    }
  }

  syncThemeToggleUi(_currentThemePreference);
  if (refreshCanvas) {
    refreshCanvasTheme();
  }
}

function cycleThemePreference() {
  const idx = THEME_CYCLE.indexOf(_currentThemePreference);
  const next = THEME_CYCLE[(idx + 1) % THEME_CYCLE.length];
  applyThemePreference(next, { persist: true, refreshCanvas: true });
}

// Apply persisted theme immediately on module load for zero-flash startup
applyThemePreference(_currentThemePreference, { persist: false, refreshCanvas: false });

prefersLightMq?.addEventListener?.("change", () => {
  if (_currentThemePreference === "system") {
    syncThemeToggleUi("system");
    refreshCanvasTheme();
  }
});

if (typeof window !== "undefined") {
  window.addEventListener("storage", (e) => {
    if (e.key === THEME_STORAGE_KEY) {
      applyThemePreference(loadThemePreference(), { persist: false, refreshCanvas: true });
    }
  });
}

let _reloadRequiresToken = false;
let _runGraphRefresh = null;
let _openLocalFolderMode = null;
let _pendingLocalDirHandle = null;

function persistUiState(extra = {}) {
  saveClientState({
    view: appState.view,
    graphMode: appState.graphMode,
    dataSubtab: appState.dataSubtab,
    deltaStudioTab: appState.deltaStudioTab,
    activeSlug: appState.activeSlug,
    layout: appState.layout,
    mode: appState.mode,
    renderer: appState.renderer,
    highlightDelta: appState.highlightDelta,
    onlyConflicts: appState.onlyConflicts,
    hideInactive: appState.hideInactive,
    ...extra,
  });
}

function syncControlsFromState() {
  const fltConflicts = document.getElementById("flt-only-conflicts");
  if (fltConflicts) fltConflicts.checked = Boolean(appState.onlyConflicts);
  const fltInactive = document.getElementById("flt-hide-inactive");
  if (fltInactive) fltInactive.checked = Boolean(appState.hideInactive);

  document.querySelectorAll("#layout-toggle .seg-btn").forEach((b) => {
    b.classList.toggle("active", b.dataset.layout === appState.layout);
  });
  document.querySelectorAll("#renderer-toggle .seg-btn").forEach((b) => {
    b.classList.toggle("active", b.dataset.renderer === appState.renderer);
  });
}

function triggerReload(opts = {}) {
  return _runGraphRefresh ? _runGraphRefresh(opts) : Promise.resolve();
}

const largeGraphState = {
  overrideFull: false,
  rank: "degree",
  maxNodes: LARGE_GRAPH_TOP_K,
};

const drawerMq =
  typeof window.matchMedia === "function"
    ? window.matchMedia("(max-width: 960px), (max-height: 500px) and (max-width: 1024px)")
    : null;
const shortLandscapeMq =
  typeof window.matchMedia === "function" ? window.matchMedia("(max-height: 500px)") : null;
const tabletLandscapeMq =
  typeof window.matchMedia === "function"
    ? window.matchMedia("(min-width: 961px) and (max-width: 1280px) and (min-height: 501px)")
    : null;
const compactTabletMq =
  typeof window.matchMedia === "function"
    ? window.matchMedia("(min-width: 961px) and (max-width: 1120px) and (min-height: 501px)")
    : null;

let _activeDrawer = null;
let _userOpenedInspectorInCompactTablet = false;
let _activeSelectionInfo = null;
let _canvasResizeRaf = null;

function scheduleCanvasResize() {
  if (_canvasResizeRaf !== null) {
    cancelAnimationFrame(_canvasResizeRaf);
  }
  _canvasResizeRaf = requestAnimationFrame(() => {
    _canvasResizeRaf = null;
    resizeActiveCanvas();
  });
}

function isInspectorVisible() {
  if (drawerMq?.matches) {
    return _activeDrawer === "inspector";
  }
  if (tabletLandscapeMq?.matches) {
    const workspaceEl = document.querySelector(".workspace");
    return !workspaceEl?.classList.contains("inspector-collapsed");
  }
  return true;
}

function formatSelectionChipLabel(info) {
  const raw = String(info?.label || "").trim();
  if (!raw) return "Selection";
  if (raw.length <= 28) return raw;
  return `${raw.slice(0, 27)}…`;
}

function syncSelectionAffordance(selectionInfo = undefined) {
  if (selectionInfo !== undefined) {
    _activeSelectionInfo = selectionInfo;
  }
  const hasSelection = Boolean(_activeSelectionInfo);
  const inspectorHidden = !isInspectorVisible();
  const isCanvasView = appState.view === "meta" || appState.view === "overview" || appState.view === "graph";

  const showBadge = hasSelection && inspectorHidden;
  const inspectorToggleBtn = document.getElementById("btn-toggle-inspector");
  const badgeEl = document.getElementById("inspector-selection-badge");
  inspectorToggleBtn?.classList.toggle("has-selection", showBadge);
  badgeEl?.classList.toggle("hidden", !showBadge);

  const showChip = hasSelection && inspectorHidden && isCanvasView;
  const chipEl = document.getElementById("canvas-selection-chip");
  const chipLabelEl = document.getElementById("canvas-selection-chip-label");
  chipEl?.classList.toggle("hidden", !showChip);
  if (chipLabelEl) {
    chipLabelEl.textContent = showChip ? formatSelectionChipLabel(_activeSelectionInfo) : "";
  }
}

function getKnownNodeCountForOverview() {
  const kpiTotal = Number(appState.meta?.kpis?.total_nodes);
  if (Number.isFinite(kpiTotal) && kpiTotal > 0) return kpiTotal;
  return (appState.meta?.hubs || []).reduce(
    (acc, h) => acc + (Number(h.folded_counts?.nodes) || 0),
    0
  );
}

function getKnownNodeCountForGraph(slug) {
  const hub = (appState.meta?.hubs || []).find((h) => h.id === slug);
  if (!hub) return 0;
  const counts = appState.mode === "canonical" ? hub.canonical_counts : hub.folded_counts;
  return Number(counts?.nodes ?? hub.folded_counts?.nodes ?? 0);
}

function buildAutoScaleOpts(knownNodeCount) {
  if (!largeGraphState.overrideFull && knownNodeCount > LARGE_GRAPH_NODE_THRESHOLD) {
    return {
      max_nodes: largeGraphState.maxNodes,
      rank: largeGraphState.rank,
    };
  }
  return {};
}

function updateVersionBadge(health) {
  const raw = health?.version;
  if (!raw) return;
  const ver = String(raw).replace(/^v/i, "");
  const brandVer = document.getElementById("brand-version");
  if (brandVer) {
    brandVer.textContent = `[v${ver}]`;
  }
  const badge = document.getElementById("app-version");
  if (badge) {
    badge.textContent = "READ-ONLY";
  }
  document.title = `knowgraph-app [v${ver}] — Read-Only Knowledge Graph Explorer`;
}

function updateCacheTelemetry(health) {
  const pill = document.getElementById("cache-telemetry");
  if (!pill || !health) return;
  if (health.build_error) {
    pill.textContent = "Cache: Build failed";
    pill.style.background = "rgba(248, 113, 113, 0.14)";
    pill.style.color = "var(--fail)";
    pill.style.borderColor = "rgba(248, 113, 113, 0.4)";
    pill.title = String(health.build_error);
    return;
  }
  if (health.status === "ok" && health.ready === false) {
    pill.textContent = "Warming cache...";
    pill.style.background = "rgba(56, 189, 248, 0.12)";
    pill.style.color = "var(--accent)";
    pill.style.borderColor = "rgba(56, 189, 248, 0.35)";
    pill.title = "Background AOT compilation in progress";
    return;
  }
  pill.style.background = "";
  pill.style.color = "";
  pill.style.borderColor = "";
  pill.title = "AOT Cache Status";
  const status = health.cache_hit ? "Warm" : "Rebuilt";
  const dirty = (health.dirty_slugs || []).length;
  pill.textContent = `Cache: ${status} (${Number(health.last_build_ms || 0).toFixed(1)} ms) · ${health.slug_count} graph${health.slug_count === 1 ? "" : "s"} · ${dirty} dirty`;
}

function updateBuildErrorBanner(health) {
  const banner = document.getElementById("build-error-banner");
  const text = document.getElementById("build-error-banner-text");
  if (!banner || !text) return;
  if (health?.build_error) {
    text.textContent = `Background cache compilation failed: ${health.build_error}`;
    banner.classList.remove("hidden");
  } else {
    text.textContent = "";
    banner.classList.add("hidden");
  }
}

function updateReloadButton(health) {
  _reloadRequiresToken = Boolean(health?.reload_requires_token);
  const reloadBtn = document.getElementById("reload-btn");
  if (reloadBtn) {
    reloadBtn.disabled = _reloadRequiresToken;
    reloadBtn.dataset.requiresToken = _reloadRequiresToken ? "true" : "false";
    reloadBtn.title = _reloadRequiresToken
      ? "Refresh disabled: server admin reload token is required for the shared graph"
      : "Check for changes & incrementally recompile (Shift+Click to force full rebuild)";
  }
}

async function waitForReady(initialHealth, { maxTotalMs = 60_000 } = {}) {
  let health = initialHealth;
  const startedAt = Date.now();
  let delayMs = 500;
  const maxDelayMs = 2000;

  while (health && health.status === "ok" && health.ready === false && !health.build_error) {
    const elapsed = Date.now() - startedAt;
    if (elapsed >= maxTotalMs) {
      const pill = document.getElementById("cache-telemetry");
      if (pill) {
        pill.textContent = "Warming cache (still building)...";
        pill.title = "Timed out waiting for background AOT build; click Refresh later or reload the page";
      }
      return health;
    }
    const waitMs = Math.min(delayMs, maxTotalMs - elapsed);
    await new Promise((resolve) => setTimeout(resolve, waitMs));
    delayMs = Math.min(delayMs * 2, maxDelayMs);
    try {
      health = await api.health();
    } catch (_err) {
      // Transient fetch hiccup during warmup; keep retrying until timeout.
      continue;
    }
    updateVersionBadge(health);
    updateCacheTelemetry(health);
    updateBuildErrorBanner(health);
    updateReloadButton(health);
  }
  return health;
}

function getActiveSubgraphLabel() {
  if (!appState.activeSlug) return "";
  const hub = (appState.meta?.hubs || []).find((h) => h.id === appState.activeSlug);
  return String(hub?.title || appState.activeSlug);
}

function syncSubgraphModeButton() {
  const btn = document.getElementById("graph-mode-subgraph-btn");
  if (!btn) return;
  const active = Boolean(appState.hasActiveSubgraph && appState.activeSlug);
  btn.disabled = !active;
  btn.classList.toggle("has-subgraph", active);
  if (active) {
    btn.title = `Active subgraph: ${getActiveSubgraphLabel()}`;
  } else {
    btn.title = "Select a cluster or node subgraph first";
  }
}

let _auditBadgeSeq = 0;

function getKnownRecordCountForGraph(slug) {
  if (!slug) return null;
  const hub = (appState.meta?.hubs || []).find((h) => h.id === slug);
  if (!hub) return null;
  const counts = appState.mode === "canonical" ? hub.canonical_counts : hub.folded_counts;
  const src = counts || hub.folded_counts;
  if (!src) return null;
  return (Number(src.nodes) || 0) + (Number(src.edges) || 0) + (Number(src.conflicts) || 0);
}

function updateTableSubtabBadge(count) {
  const badge = document.getElementById("data-subtab-table-badge");
  if (!badge) return;
  if (count === null || count === undefined || !Number.isFinite(Number(count))) {
    badge.textContent = "";
    badge.classList.add("hidden");
    badge.removeAttribute("title");
    syncRollingTabIndicator(document.getElementById("data-subtab-bar"), { immediate: true });
    return;
  }
  const n = Math.max(0, Math.floor(Number(count)));
  badge.textContent = n.toLocaleString();
  badge.classList.remove("hidden");
  badge.title = `${n.toLocaleString()} record${n === 1 ? "" : "s"}`;
  syncRollingTabIndicator(document.getElementById("data-subtab-bar"), { immediate: true });
}

function updateAuditSubtabBadge(report) {
  const badge = document.getElementById("data-subtab-audit-badge");
  if (!badge) return;
  if (!report) {
    badge.textContent = "";
    badge.classList.add("hidden");
    badge.classList.remove("has-issues", "is-warn-only");
    badge.removeAttribute("title");
    syncRollingTabIndicator(document.getElementById("data-subtab-bar"), { immediate: true });
    return;
  }
  const failCount = Number(report.fail_count ?? 0);
  const warnCount = Number(report.warn_count ?? 0);
  const issueCount =
    report.fail_count !== undefined || report.warn_count !== undefined
      ? failCount + warnCount
      : (report.findings || []).length;
  badge.textContent = String(issueCount);
  badge.classList.remove("hidden");
  badge.classList.toggle("has-issues", issueCount > 0);
  badge.classList.toggle("is-warn-only", failCount === 0 && warnCount > 0);
  badge.title = `${failCount} fail, ${warnCount} warn`;
  syncRollingTabIndicator(document.getElementById("data-subtab-bar"), { immediate: true });
}

function refreshDataSubtabBadges({ fetchAudit = true } = {}) {
  updateTableSubtabBadge(getKnownRecordCountForGraph(appState.activeSlug));
  if (!fetchAudit) return;
  const seq = ++_auditBadgeSeq;
  api
    .audit(null, appState.mode)
    .then((report) => {
      if (seq !== _auditBadgeSeq) return;
      updateAuditSubtabBadge(report);
    })
    .catch(() => {
      // Ignore background audit badge fetch errors
    });
}

function syncDataNavUi(viewName) {
  const isData = DATA_SUBTABS.has(viewName);
  if (isData) {
    appState.dataSubtab = viewName;
  }
  const bar = document.getElementById("data-subtab-bar");
  const wasHidden = Boolean(bar && (bar.hidden || bar.classList.contains("hidden")));
  if (bar) {
    bar.classList.toggle("hidden", !isData);
    bar.hidden = !isData;
  }
  document.querySelectorAll("#data-subtab-bar .workspace-subtab-btn").forEach((b) => {
    const active = isData && b.dataset.dataSubtab === appState.dataSubtab;
    b.classList.toggle("active", active);
    b.setAttribute("aria-selected", active ? "true" : "false");
  });
  if (bar && isData) {
    syncRollingTabIndicator(bar, { immediate: wasHidden });
  }
}

function syncGraphNavUi(viewName) {
  const isCanvas = GRAPH_MODES.has(viewName);
  const isData = DATA_SUBTABS.has(viewName);
  if (isCanvas) {
    appState.graphMode = viewName;
  }
  if (isData) {
    appState.dataSubtab = viewName;
  }
  document.querySelectorAll("#main-nav .nav-btn").forEach((b) => {
    const active = isCanvas
      ? b.dataset.view === "graph-view"
      : isData
        ? b.dataset.view === "data"
        : b.dataset.view === viewName;
    b.classList.toggle("active", active);
    b.setAttribute("aria-selected", active ? "true" : "false");
  });
  document.querySelectorAll("#canvas-mode-switcher .canvas-mode-btn").forEach((b) => {
    const active = isCanvas && b.dataset.graphMode === appState.graphMode;
    b.classList.toggle("active", active);
    b.setAttribute("aria-selected", active ? "true" : "false");
  });
  syncRollingTabIndicator(document.getElementById("main-nav"));
  if (isCanvas) {
    syncRollingTabIndicator(document.getElementById("canvas-mode-switcher"));
  }
  syncSubgraphModeButton();
  syncDataNavUi(viewName);
}

function populateGraphSelector(meta) {
  const sel = document.getElementById("graph-selector");
  const hubs = meta?.hubs || [];
  replaceChildrenSafe(
    sel,
    hubs.map((h) =>
      el(
        "option",
        { value: h.id },
        `${h.id} (${Number(h.folded_counts?.nodes) || 0}N/${Number(h.folded_counts?.edges) || 0}E)`
      )
    )
  );
  if (appState.activeSlug && hubs.some((h) => h.id === appState.activeSlug)) {
    sel.value = appState.activeSlug;
  } else if (hubs.length > 0) {
    appState.activeSlug = hubs[0].id;
    appState.hasActiveSubgraph = false;
    sel.value = appState.activeSlug;
  } else {
    appState.activeSlug = null;
    appState.hasActiveSubgraph = false;
  }
  syncSubgraphModeButton();
  updateTableSubtabBadge(getKnownRecordCountForGraph(appState.activeSlug));
}

function updateGraphKpis(skeleton) {
  const host = document.getElementById("graph-kpis");
  if (!host || !skeleton) return;
  const m = skeleton.meta;
  const nodeTypesCount = new Set((skeleton.nodes || []).map((n) => n.type).filter(Boolean)).size;
  const kpis = [
    [Number(m.node_count) || 0, "Nodes"],
    [Number(m.edge_count) || 0, "Edges"],
    [Number(m.conflict_count) || 0, "Conflicts"],
    [nodeTypesCount, "Types"],
  ];
  replaceChildrenSafe(
    host,
    kpis.map(([val, lbl]) =>
      el("div", { class: "kpi-box" }, el("div", { class: "kpi-val" }, val), el("div", { class: "kpi-lbl" }, lbl))
    )
  );
}

function renderNodeTypeChips() {
  const host = document.getElementById("node-type-chips");
  const styles = appState.schema?.visual?.node_styles || {};
  const chips = Object.entries(styles).map(([ntype, st]) => {
    const dot = el("span", { class: "type-dot" });
    if (st?.color) dot.style.background = String(st.color);
    const btn = el(
      "button",
      {
        class: `type-chip${appState.hiddenNodeTypes.has(ntype) ? " off" : ""}`,
        dataset: { type: ntype },
      },
      dot,
      ntype
    );
    btn.addEventListener("click", () => {
      const t = btn.dataset.type;
      if (appState.hiddenNodeTypes.has(t)) appState.hiddenNodeTypes.delete(t);
      else appState.hiddenNodeTypes.add(t);
      btn.classList.toggle("off");
      applyCanvasFilters();
    });
    return btn;
  });
  replaceChildrenSafe(host, chips);
}

async function openGraph(slug, { focusId = null, recordType = "node" } = {}) {
  if (slug !== appState.activeSlug) {
    largeGraphState.overrideFull = false;
  }
  appState.activeSlug = slug;
  appState.hasActiveSubgraph = Boolean(slug);
  appState.view = "graph";
  appState.graphMode = "graph";
  const sel = document.getElementById("graph-selector");
  if (sel) sel.value = slug;
  syncSubgraphModeButton();
  updateTableSubtabBadge(getKnownRecordCountForGraph(slug));

  await switchView("graph");
  if (focusId) {
    focusElement(focusId);
    await handleInspectRecord(slug, focusId, recordType || "node", { label: focusId });
  }
}

async function handleInspectRecord(slug, recordId, recordType, slimData) {
  appState.selectedRecordId = recordId;
  appState.selectedRecordType = recordType;
  syncSelectionAffordance({
    label: String(slimData?.label || slimData?.rel || recordId || ""),
    type: recordType || "node",
  });
  syncHash();
  await inspectRecord(slug, recordId, recordType, slimData, {
    onJumpXref: (targetGraph, targetNode) => openGraph(targetGraph, { focusId: targetNode, recordType: "node" }),
    onSelectLocalRecord: (targetSlug, targetId, targetType) => {
      focusElement(targetId, targetSlug);
      handleInspectRecord(targetSlug, targetId, targetType, {
        label: targetId,
        _forceMode: appState.view === "overview" ? "folded" : undefined,
      });
    },
  });
}

async function handleExpandEgo(slug, nodeId, { mode = appState.mode, isOverview = false } = {}) {
  if (!slug || !nodeId) return;
  try {
    const ego = await api.ego(slug, nodeId, 1, mode || "folded");
    const egoNodeIds = Array.isArray(ego?.node_ids) ? ego.node_ids : [];
    const egoEdgeIds = Array.isArray(ego?.edge_ids) ? ego.edge_ids : [];

    const existingNodes = new Set();
    const existingEdges = new Set();
    const cyInstance = getCy();
    if (cyInstance) {
      cyInstance.nodes().forEach((n) => existingNodes.add(n.id()));
      cyInstance.edges().forEach((e) => existingEdges.add(e.id()));
    } else if (!isOverview && appState.currentSkeleton) {
      for (const n of appState.currentSkeleton.nodes || []) existingNodes.add(n.id);
      for (const e of appState.currentSkeleton.edges || []) existingEdges.add(e.id);
    }

    const idFor = (rid) => (isOverview && !String(rid).includes("::") ? `${slug}::${rid}` : rid);
    const missingNodeIds = egoNodeIds.filter((nid) => !existingNodes.has(idFor(nid)));
    const missingEdgeIds = egoEdgeIds.filter((eid) => !existingEdges.has(idFor(eid)));

    const MAX_HYDRATE_NODES = 30;
    const MAX_HYDRATE_EDGES = 40;

    const hydratedNodes = await Promise.allSettled(
      missingNodeIds.slice(0, MAX_HYDRATE_NODES).map((nid) => api.record(slug, nid, mode || "folded"))
    );
    const newNodes = missingNodeIds.map((nid, idx) => {
      const res = idx < hydratedNodes.length ? hydratedNodes[idx] : null;
      const rec = res && res.status === "fulfilled" ? res.value?.record || res.value : null;
      return {
        id: nid,
        type: rec?.type || (String(nid).includes(":") ? String(nid).split(":")[0] : "concept"),
        label: rec?.label || nid,
        status: rec?.status || "active",
        delta_state: rec?.delta_state || "base",
        conflict_flag: Boolean(rec?.conflict_flag),
        degree: Number(rec?.degree) || 1,
      };
    });

    const hydratedEdges = await Promise.allSettled(
      missingEdgeIds.slice(0, MAX_HYDRATE_EDGES).map((eid) => api.record(slug, eid, mode || "folded"))
    );
    const newEdges = [];
    const linkedNeighbors = new Set();
    missingEdgeIds.forEach((eid, idx) => {
      const res = idx < hydratedEdges.length ? hydratedEdges[idx] : null;
      const rec = res && res.status === "fulfilled" ? res.value?.record || res.value : null;
      if (rec && rec.src && rec.dst) {
        linkedNeighbors.add(rec.src);
        linkedNeighbors.add(rec.dst);
        newEdges.push({
          id: eid,
          src: rec.src,
          dst: rec.dst,
          rel: rec.rel || "related_to",
          dir: rec.dir || "directed",
          polarity: rec.polarity || "asserted",
          status: rec.status || "active",
          delta_state: rec.delta_state || "base",
          conflict_flag: Boolean(rec.conflict_flag),
        });
      }
    });

    // Ensure any unhydrated missing neighbors still connect visually to the expanded hub
    for (const nid of missingNodeIds) {
      if (nid !== nodeId && !linkedNeighbors.has(nid)) {
        newEdges.push({
          id: `ego:${nodeId}->${nid}`,
          src: nodeId,
          dst: nid,
          rel: "ego",
          dir: "directed",
          polarity: "asserted",
          status: "active",
          delta_state: "base",
        });
      }
    }

    mergeEgoExpansion(nodeId, newNodes, newEdges, {
      egoNodeIds,
      egoEdgeIds,
      slug,
      isOverview,
    });
  } catch (err) {
    console.error("Double-click /ego expansion failed:", err);
  }
}

async function switchView(viewName) {
  if (viewName === "graph-view") {
    const preferred = GRAPH_MODES.has(appState.graphMode) ? appState.graphMode : "meta";
    viewName = preferred === "graph" && !appState.activeSlug ? "meta" : preferred;
  }
  if (viewName === "data") {
    viewName = DATA_SUBTABS.has(appState.dataSubtab) ? appState.dataSubtab : "table";
  }
  if (viewName === "deltas") {
    viewName = "delta-studio";
  }
  if (viewName === "archive") {
    appState.deltaStudioTab = "archive";
    viewName = "delta-studio";
  }
  if (viewName === "graph") {
    if (!appState.activeSlug) return switchView("meta");
    appState.hasActiveSubgraph = true;
  }
  appState.view = viewName;
  syncGraphNavUi(viewName);

  const canvasStage = document.getElementById("canvas-stage");
  const secondary = document.getElementById("secondary-view");
  const isCanvas = GRAPH_MODES.has(viewName);
  const wasCanvasHidden = canvasStage.classList.contains("hidden");
  canvasStage.classList.toggle("hidden", !isCanvas);
  secondary.classList.toggle("hidden", isCanvas);
  if (isCanvas) {
    syncRollingTabIndicator(document.getElementById("canvas-mode-switcher"), {
      immediate: wasCanvasHidden,
    });
  }
  if (isCanvas) {
    const canvasTabInfo = document.getElementById("canvas-tab-info");
    if (canvasTabInfo) {
      replaceChildrenSafe(canvasTabInfo, createTabInfoBlock(viewName, { compact: true }));
    }
  } else {
    updateTruncationHud(null);
  }
  syncSelectionAffordance();
  syncHash();
  persistUiState();

  try {
    if (viewName === "meta") {
      appState.meta = await api.meta();
      renderMetaGraph(appState.meta);
    } else if (viewName === "overview") {
      const ov = await api.overview(buildAutoScaleOpts(getKnownNodeCountForOverview()));
      renderOverviewSupergraph(ov);
    } else if (viewName === "graph") {
      const skel = await api.skeleton(
        appState.activeSlug,
        appState.mode,
        appState.layout,
        buildAutoScaleOpts(getKnownNodeCountForGraph(appState.activeSlug))
      );
      appState.currentSkeleton = skel;
      updateGraphKpis(skel);
      renderSubgraph(skel);
      if (
        appState.deltaPreviewDiff &&
        appState.deltaPreviewDiff.slug === appState.activeSlug
      ) {
        applyDeltaPreviewDiff(appState.deltaPreviewDiff);
      } else {
        clearDeltaPreviewDiff();
      }
    } else if (viewName === "table") {
      await renderTableView(secondary, appState.activeSlug, {
        onInspectRecord: handleInspectRecord,
        onCountChange: (total) => updateTableSubtabBadge(total),
      });
    } else if (viewName === "audit") {
      await renderAuditView(secondary, {
        onFocusFinding: (finding) =>
          openGraph(finding.graph_id, {
            focusId: finding.target_id,
            recordType: finding.record_type || "node",
          }),
        onAuditLoaded: (report) => updateAuditSubtabBadge(report),
      });
    } else if (viewName === "schema") {
      renderSchemaView(secondary, appState.schema);
    } else if (viewName === "delta-studio") {
      await renderDeltaStudioView(secondary, {
        onPreviewOnCanvas: (preview) => {
          if (preview && preview.slug) {
            appState.activeSlug = preview.slug;
            appState.hasActiveSubgraph = true;
            const sel = document.getElementById("graph-selector");
            if (sel) sel.value = preview.slug;
          }
          switchView("graph");
        },
        onOpenReplay: (snapshotProj) => {
          appState.currentSkeleton = snapshotProj;
          appState.hasActiveSubgraph = Boolean(appState.activeSlug);
          appState.view = "graph";
          syncGraphNavUi("graph");
          canvasStage.classList.remove("hidden");
          secondary.classList.add("hidden");
          const canvasTabInfo = document.getElementById("canvas-tab-info");
          if (canvasTabInfo) {
            replaceChildrenSafe(canvasTabInfo, createTabInfoBlock("graph", { compact: true }));
          }
          syncSelectionAffordance();
          syncHash();
          persistUiState();
          updateGraphKpis(snapshotProj);
          renderSubgraph(snapshotProj);
        },
        onReload: triggerReload,
        onOpenAudit: () => switchView("audit"),
        onModeChange: (mode) => {
          appState.mode = mode;
          syncHash();
          persistUiState();
          refreshDataSubtabBadges();
          if (appState.view === "graph" || appState.view === "table" || appState.view === "audit") {
            switchView(appState.view);
          }
        },
        onHighlightDeltaChange: (checked) => {
          appState.highlightDelta = Boolean(checked);
          persistUiState();
          applyCanvasFilters();
        },
        onTabChange: (tab) => {
          if (DELTA_STUDIO_TABS.has(tab)) {
            appState.deltaStudioTab = tab;
            syncHash();
            persistUiState();
          }
        },
        reloadRequiresToken: _reloadRequiresToken,
      });
    }
  } catch (err) {
    console.error(`Failed switching to view '${viewName}':`, err);
    if (!isCanvas) {
      replaceChildrenSafe(
        secondary,
        el("div", { class: "meta-card" }, el("div", { class: "pill pill-fail" }, `View error: ${err.message}`))
      );
    } else {
      const hud = document.getElementById("canvas-hud");
      if (hud) hud.textContent = `Error loading view: ${err.message}`;
    }
  }
}

let _searchTimer = null;
let _searchAbortController = null;
async function runGlobalSearch() {
  if (_searchAbortController) {
    _searchAbortController.abort();
  }
  const controller = new AbortController();
  _searchAbortController = controller;

  const q = document.getElementById("global-search-input").value;
  const record_type = document.getElementById("search-type-filter").value;
  const status = document.getElementById("search-status-filter").value;
  const host = document.getElementById("search-results");
  const t0 = performance.now();
  try {
    const res = await api.search({ q, record_type, status, limit: 40 }, { signal: controller.signal });
    if (_searchAbortController !== controller) return;
    const ms = (performance.now() - t0).toFixed(1);
    document.getElementById("search-latency").textContent = `${res.count} hit(s) in ${ms} ms`;

    const hits = res.hits || [];
    if (hits.length === 0) {
      replaceChildrenSafe(host, el("div", { class: "empty-state" }, "No matches found."));
    } else {
      replaceChildrenSafe(
        host,
        hits.map((h) => {
          const hitEl = el(
            "div",
            {
              class: "search-hit",
              dataset: {
                graph: h.graph_id ?? "",
                id: h.record_id ?? "",
                rtype: h.record_type ?? "",
              },
            },
            el(
              "div",
              { class: "btn-row", style: "justify-content:space-between;" },
              el("strong", null, h.label || h.record_id || ""),
              el("span", { class: "pill pill-info" }, h.graph_id || "")
            ),
            el(
              "div",
              { class: "record-id" },
              `${h.record_id ?? ""} · ${h.node_type || h.edge_rel || h.record_type || ""} · ${h.status || ""}`
            ),
            h.summary_snippet ? el("div", { class: "muted-note" }, h.summary_snippet) : null
          );
          hitEl.addEventListener("click", () => {
            const modal = document.getElementById("search-modal");
            if (modal) {
              if (typeof modal.close === "function" && modal.open) {
                modal.close();
              }
              modal.classList.add("hidden");
            }
            // FTS5 indexes folded state; ensure folded mode so delta-added hits hydrate cleanly
            if (appState.mode !== "folded") {
              appState.mode = "folded";
            }
            openGraph(hitEl.dataset.graph, { focusId: hitEl.dataset.id, recordType: hitEl.dataset.rtype || "node" });
          });
          return hitEl;
        })
      );
    }
  } catch (err) {
    if (err.name === "AbortError") return;
    replaceChildrenSafe(
      host,
      el("div", { class: "meta-card" }, el("div", { class: "pill pill-fail" }, `Search error: ${err.message}`))
    );
  } finally {
    if (_searchAbortController === controller) {
      _searchAbortController = null;
    }
  }
}

function bindEvents() {
  const workspaceEl = document.querySelector(".workspace");
  const sidebarEl = document.getElementById("left-sidebar");
  const inspectorEl = document.getElementById("right-inspector");
  const backdropEl = document.getElementById("drawer-backdrop");
  const sidebarToggleBtn = document.getElementById("btn-toggle-sidebar");
  const inspectorToggleBtn = document.getElementById("btn-toggle-inspector");
  const selectionChipBtn = document.getElementById("canvas-selection-chip");

  const syncPanelToggleAria = () => {
    if (drawerMq?.matches) {
      sidebarToggleBtn?.setAttribute("aria-expanded", String(_activeDrawer === "sidebar"));
      inspectorToggleBtn?.setAttribute("aria-expanded", String(_activeDrawer === "inspector"));
    } else if (tabletLandscapeMq?.matches) {
      const sidebarCollapsed = Boolean(workspaceEl?.classList.contains("sidebar-collapsed"));
      const inspectorCollapsed = Boolean(workspaceEl?.classList.contains("inspector-collapsed"));
      sidebarToggleBtn?.setAttribute("aria-expanded", String(!sidebarCollapsed));
      inspectorToggleBtn?.setAttribute("aria-expanded", String(!inspectorCollapsed));
    } else {
      sidebarToggleBtn?.setAttribute("aria-expanded", "true");
      inspectorToggleBtn?.setAttribute("aria-expanded", "true");
    }
  };

  const setMobileDrawer = (which) => {
    const isDrawerMode = drawerMq ? drawerMq.matches : false;
    const next = isDrawerMode ? which : null;
    _activeDrawer = next;

    const sidebarOpen = next === "sidebar";
    const inspectorOpen = next === "inspector";

    if (sidebarEl) {
      sidebarEl.classList.toggle("drawer-open", sidebarOpen);
      if (sidebarOpen) {
        sidebarEl.setAttribute("role", "dialog");
        sidebarEl.setAttribute("aria-modal", "true");
      } else {
        sidebarEl.removeAttribute("role");
        sidebarEl.removeAttribute("aria-modal");
      }
    }
    if (inspectorEl) {
      inspectorEl.classList.toggle("drawer-open", inspectorOpen);
      if (inspectorOpen) {
        inspectorEl.setAttribute("role", "dialog");
        inspectorEl.setAttribute("aria-modal", "true");
      } else {
        inspectorEl.removeAttribute("role");
        inspectorEl.removeAttribute("aria-modal");
      }
    }
    if (backdropEl) {
      backdropEl.classList.toggle("hidden", !next);
    }
    syncPanelToggleAria();
    syncSelectionAffordance();
  };

  const closeMobileDrawers = () => {
    const prev = _activeDrawer;
    setMobileDrawer(null);
    if (prev === "sidebar") sidebarToggleBtn?.focus();
    else if (prev === "inspector") inspectorToggleBtn?.focus();
  };

  const openInspectorPanel = () => {
    if (drawerMq?.matches) {
      setMobileDrawer("inspector");
    } else if (tabletLandscapeMq?.matches && workspaceEl) {
      workspaceEl.classList.remove("inspector-collapsed");
      _userOpenedInspectorInCompactTablet = true;
      syncPanelToggleAria();
      syncSelectionAffordance();
      scheduleCanvasResize();
    }
  };

  const applyResponsiveLayoutState = () => {
    if (drawerMq?.matches) {
      workspaceEl?.classList.remove("sidebar-collapsed", "inspector-collapsed");
    } else {
      if (_activeDrawer) {
        setMobileDrawer(null);
      }
      if (tabletLandscapeMq?.matches) {
        if (compactTabletMq?.matches && !_userOpenedInspectorInCompactTablet) {
          workspaceEl?.classList.add("inspector-collapsed");
        }
      } else {
        // Widening above 1280px restores full 3-column desktop seamlessly
        workspaceEl?.classList.remove("sidebar-collapsed", "inspector-collapsed");
        _userOpenedInspectorInCompactTablet = false;
      }
    }
    syncPanelToggleAria();
    syncSelectionAffordance();
    scheduleCanvasResize();
  };

  sidebarToggleBtn?.addEventListener("click", () => {
    if (drawerMq?.matches) {
      setMobileDrawer(_activeDrawer === "sidebar" ? null : "sidebar");
    } else if (tabletLandscapeMq?.matches && workspaceEl) {
      workspaceEl.classList.toggle("sidebar-collapsed");
      syncPanelToggleAria();
      scheduleCanvasResize();
    }
  });
  inspectorToggleBtn?.addEventListener("click", () => {
    if (drawerMq?.matches) {
      setMobileDrawer(_activeDrawer === "inspector" ? null : "inspector");
    } else if (tabletLandscapeMq?.matches && workspaceEl) {
      const nowCollapsed = workspaceEl.classList.toggle("inspector-collapsed");
      if (compactTabletMq?.matches) {
        _userOpenedInspectorInCompactTablet = !nowCollapsed;
      }
      syncPanelToggleAria();
      syncSelectionAffordance();
      scheduleCanvasResize();
    }
  });
  selectionChipBtn?.addEventListener("click", openInspectorPanel);

  document.getElementById("sidebar-close")?.addEventListener("click", closeMobileDrawers);
  document.getElementById("inspector-drawer-close")?.addEventListener("click", closeMobileDrawers);
  backdropEl?.addEventListener("click", closeMobileDrawers);

  const onLayoutMqChange = () => {
    if (!drawerMq?.matches) {
      setMobileDrawer(null);
    }
    applyResponsiveLayoutState();
  };
  drawerMq?.addEventListener?.("change", onLayoutMqChange);
  shortLandscapeMq?.addEventListener?.("change", onLayoutMqChange);
  tabletLandscapeMq?.addEventListener?.("change", onLayoutMqChange);
  compactTabletMq?.addEventListener?.("change", onLayoutMqChange);
  applyResponsiveLayoutState();

  syncThemeToggleUi(_currentThemePreference);
  document.getElementById("theme-toggle")?.addEventListener("click", cycleThemePreference);

  document.getElementById("brand-home")?.addEventListener("click", () => {
    setMobileDrawer(null);
    switchView("meta");
  });
  document.getElementById("inspector-close")?.addEventListener("click", () => {
    appState.selectedRecordId = null;
    clearInspector();
    syncSelectionAffordance(null);
    syncHash();
  });

  initRollingTabIndicator(document.getElementById("main-nav"));
  initRollingTabIndicator(document.getElementById("canvas-mode-switcher"));
  initRollingTabIndicator(document.getElementById("data-subtab-bar"));

  document.querySelectorAll(".nav-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (!btn.disabled) {
        setMobileDrawer(null);
        switchView(btn.dataset.view);
      }
    });
  });

  document.querySelectorAll("#canvas-mode-switcher .canvas-mode-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (btn.disabled) return;
      const mode = btn.dataset.graphMode;
      if (mode && GRAPH_MODES.has(mode)) {
        setMobileDrawer(null);
        switchView(mode);
      }
    });
  });

  document.getElementById("canvas-mode-switcher")?.addEventListener("keydown", (e) => {
    if (!["ArrowRight", "ArrowLeft", "Home", "End"].includes(e.key)) return;
    const tabs = Array.from(
      document.querySelectorAll("#canvas-mode-switcher .canvas-mode-btn:not(:disabled)")
    );
    if (!tabs.length) return;
    const idx = tabs.indexOf(document.activeElement);
    if (idx === -1) return;
    e.preventDefault();
    let nextIdx = idx;
    if (e.key === "ArrowRight") nextIdx = (idx + 1) % tabs.length;
    else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + tabs.length) % tabs.length;
    else if (e.key === "Home") nextIdx = 0;
    else if (e.key === "End") nextIdx = tabs.length - 1;
    tabs[nextIdx].focus();
  });

  document.querySelectorAll("#data-subtab-bar .workspace-subtab-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (btn.disabled) return;
      const subtab = btn.dataset.dataSubtab;
      if (subtab && DATA_SUBTABS.has(subtab)) {
        setMobileDrawer(null);
        switchView(subtab);
      }
    });
  });

  document.getElementById("data-subtab-bar")?.addEventListener("keydown", (e) => {
    if (!["ArrowRight", "ArrowLeft", "Home", "End"].includes(e.key)) return;
    const tabs = Array.from(
      document.querySelectorAll("#data-subtab-bar .workspace-subtab-btn:not(:disabled)")
    );
    if (!tabs.length) return;
    const idx = tabs.indexOf(document.activeElement);
    if (idx === -1) return;
    e.preventDefault();
    let nextIdx = idx;
    if (e.key === "ArrowRight") nextIdx = (idx + 1) % tabs.length;
    else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + tabs.length) % tabs.length;
    else if (e.key === "Home") nextIdx = 0;
    else if (e.key === "End") nextIdx = tabs.length - 1;
    tabs[nextIdx].focus();
  });

  document.getElementById("graph-selector")?.addEventListener("change", (e) => {
    setMobileDrawer(null);
    openGraph(e.target.value);
  });

  document.querySelectorAll("#layout-toggle .seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("#layout-toggle .seg-btn").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      appState.layout = btn.dataset.layout;
      persistUiState();
      if (appState.view === "graph") {
        switchPresetLayout(appState.layout, buildAutoScaleOpts(getKnownNodeCountForGraph(appState.activeSlug)));
      }
    });
  });

  document.querySelectorAll("#renderer-toggle .seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("#renderer-toggle .seg-btn").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      appState.renderer = btn.dataset.renderer || "auto";
      persistUiState();
      setRendererPreference(appState.renderer);
    });
  });

  document.getElementById("btn-truncation-rank")?.addEventListener("click", () => {
    largeGraphState.rank = largeGraphState.rank === "degree" ? "pagerank" : "degree";
    if (appState.view === "graph" || appState.view === "overview") {
      switchView(appState.view);
    }
  });

  document.getElementById("btn-truncation-full")?.addEventListener("click", () => {
    largeGraphState.overrideFull = true;
    if (appState.view === "graph" || appState.view === "overview") {
      switchView(appState.view);
    }
  });

  document.getElementById("flt-only-conflicts")?.addEventListener("change", (e) => {
    appState.onlyConflicts = e.target.checked;
    persistUiState();
    applyCanvasFilters();
  });
  document.getElementById("flt-hide-inactive")?.addEventListener("change", (e) => {
    appState.hideInactive = e.target.checked;
    persistUiState();
    applyCanvasFilters();
  });
  let _localFilterTimer = null;
  document.getElementById("local-filter-input")?.addEventListener("input", (e) => {
    appState.localFilter = e.target.value;
    clearTimeout(_localFilterTimer);
    _localFilterTimer = setTimeout(applyCanvasFilters, 120);
  });

  document.getElementById("btn-live-fcose")?.addEventListener("click", () => runDynamicLayout("fcose"));
  document.getElementById("btn-live-dagre")?.addEventListener("click", () => runDynamicLayout("dagre"));
  document.getElementById("btn-fit")?.addEventListener("click", () => fitCanvas());

  const runEgo = async (hops) => {
    if (appState.view !== "graph" || !appState.activeSlug || !appState.selectedRecordId) return;
    if (appState.selectedRecordType && appState.selectedRecordType !== "node") return;
    try {
      const ego = await api.ego(appState.activeSlug, appState.selectedRecordId, hops, appState.mode);
      highlightSubset(ego.node_ids, ego.edge_ids, "highlighted");
    } catch (err) {
      console.error("Ego query failed:", err);
    }
  };
  document.getElementById("btn-ego-1")?.addEventListener("click", () => runEgo(1));
  document.getElementById("btn-ego-2")?.addEventListener("click", () => runEgo(2));
  document.getElementById("btn-ego-reset")?.addEventListener("click", () => {
    clearHighlights();
    document.getElementById("path-result").textContent = "";
  });

  document.getElementById("btn-find-path")?.addEventListener("click", async () => {
    const dst = document.getElementById("path-target-input").value.trim();
    const out = document.getElementById("path-result");
    if (!appState.activeSlug || !appState.selectedRecordId || !dst) {
      out.textContent = "Select a source node first and enter a target node ID.";
      return;
    }
    try {
      const res = await api.shortestPath(appState.activeSlug, appState.selectedRecordId, dst, appState.mode);
      if (!res.found) {
        out.textContent = "No path found between selected nodes.";
        return;
      }
      highlightSubset(res.node_ids, res.edge_ids, "path-hl");
      out.textContent = `Shortest path: ${res.length} hop(s) (${res.node_ids.join(" → ")})`;
    } catch (err) {
      out.textContent = `Path query failed: ${err.message}`;
    }
  });

  const openLocalFolderMode = async (existingHandle = null) => {
    const pill = document.getElementById("cache-telemetry");
    const hud = document.getElementById("canvas-hud");
    if (!existingHandle && !isLocalFsSupported()) {
      const msg =
        "Local Folder API (showDirectoryPicker) is unsupported in this browser. Use Chrome/Edge or the local server.";
      if (pill) {
        pill.textContent = "Local Folder: unsupported browser";
        pill.title = msg;
      }
      if (hud) hud.textContent = msg;
      return;
    }
    try {
      const handle = existingHandle || (await pickKnowledgeGraphsDirectory());
      if (pill) pill.textContent = "Local Mode: reading folder...";
      const workspace = await loadLocalKnowledgeGraphsWorkspace(handle);
      setLocalModeProvider(workspace);
      await saveLocalDirHandle(handle);
      saveClientState({
        lastSource: "local-wasm",
        lastLocalFolderName: handle.name || workspace.folderName || "knowledge-graphs",
      });
      _pendingLocalDirHandle = null;
      document.getElementById("reconnect-local-banner")?.classList.add("hidden");
      clearInspector();
      syncSelectionAffordance(null);
      appState.selectedRecordId = null;
      appState.activeSlug = null;
      appState.hasActiveSubgraph = false;
      appState.currentSkeleton = null;

      const health = workspace.health();
      appState.schema = workspace.schema();
      appState.meta = workspace.meta();
      updateVersionBadge(health);
      updateBuildErrorBanner(health);
      updateReloadButton(health);
      if (pill) {
        pill.style.background = "";
        pill.style.color = "";
        pill.style.borderColor = "";
        pill.title = `Browser-only Read-Only Local Mode (${workspace.folderName})`;
        pill.textContent = `Local Mode: ${workspace.folderName} (${workspace.elapsedMs} ms) · ${workspace.slugCount} graph${workspace.slugCount === 1 ? "" : "s"}`;
      }
      populateGraphSelector(appState.meta);
      renderNodeTypeChips();
      refreshDataSubtabBadges();
      await switchView("meta");
    } catch (err) {
      if (err && err.name === "AbortError") return;
      const msg = `Local folder error: ${err?.message || err}`;
      if (pill) {
        pill.textContent = msg;
        pill.title = msg;
      }
      if (hud) hud.textContent = msg;
    }
  };
  _openLocalFolderMode = openLocalFolderMode;

  document.getElementById("btn-open-local-folder")?.addEventListener("click", () => {
    openLocalFolderMode();
  });

  document.getElementById("btn-reconnect-local")?.addEventListener("click", async () => {
    const handle = _pendingLocalDirHandle;
    if (!handle) {
      document.getElementById("reconnect-local-banner")?.classList.add("hidden");
      return;
    }
    try {
      if (typeof handle.requestPermission === "function") {
        const perm = await handle.requestPermission({ mode: "read" });
        if (perm !== "granted") return;
      }
      await openLocalFolderMode(handle);
    } catch (err) {
      if (err && err.name === "AbortError") return;
      console.error("Failed reconnecting local folder:", err);
    }
  });

  document.getElementById("btn-dismiss-reconnect")?.addEventListener("click", () => {
    _pendingLocalDirHandle = null;
    document.getElementById("reconnect-local-banner")?.classList.add("hidden");
  });

  document.getElementById("btn-reset-client-state")?.addEventListener("click", async () => {
    _pendingLocalDirHandle = null;
    document.getElementById("reconnect-local-banner")?.classList.add("hidden");
    appState.layout = "force";
    appState.mode = "folded";
    appState.renderer = "auto";
    appState.graphMode = "meta";
    appState.dataSubtab = "table";
    appState.deltaStudioTab = "draft";
    appState.hasActiveSubgraph = false;
    appState.highlightDelta = true;
    appState.onlyConflicts = false;
    appState.hideInactive = false;
    appState.localFilter = "";
    appState.hiddenNodeTypes.clear();
    const filterInput = document.getElementById("local-filter-input");
    if (filterInput) filterInput.value = "";
    syncControlsFromState();
    syncSubgraphModeButton();
    syncDataNavUi(appState.view);
    if (appState.view === "delta-studio") {
      document.getElementById("ds-tab-draft")?.click();
    }
    setRendererPreference("auto");
    renderNodeTypeChips();
    applyCanvasFilters();
    await clearClientState();
  });

  const reloadBtn = document.getElementById("reload-btn");
  if (reloadBtn) reloadBtn.title = "Check for changes & incrementally recompile (Shift+Click to force full rebuild)";

  let _refreshInFlight = false;
  const runGraphRefresh = async ({ force = false, triggerBtn = reloadBtn, idleLabel = "Refresh" } = {}) => {
    if (_refreshInFlight) return;
    const localProvider = getLocalModeProvider();
    if (localProvider?.rootHandle) {
      _refreshInFlight = true;
      if (triggerBtn) {
        triggerBtn.disabled = true;
        triggerBtn.textContent = "Reloading...";
      }
      try {
        await openLocalFolderMode(localProvider.rootHandle);
      } finally {
        _refreshInFlight = false;
        if (triggerBtn) {
          triggerBtn.disabled = false;
          triggerBtn.textContent = idleLabel;
        }
      }
      return;
    }
    if (_reloadRequiresToken) return;
    _refreshInFlight = true;
    if (triggerBtn) {
      triggerBtn.disabled = true;
      triggerBtn.textContent = force ? "Rebuilding..." : "Refreshing...";
    }
    try {
      await api.reload(force);
      clearClientCache();
      const [health, meta] = await Promise.all([api.health(), api.meta()]);
      appState.meta = meta;
      updateVersionBadge(health);
      updateCacheTelemetry(health);
      updateBuildErrorBanner(health);
      updateReloadButton(health);
      populateGraphSelector(meta);
      refreshDataSubtabBadges();
      await switchView(appState.view);
    } catch (err) {
      const pill = document.getElementById("cache-telemetry");
      if (pill) pill.textContent = `Reload error: ${err.message}`;
    } finally {
      _refreshInFlight = false;
      if (triggerBtn) {
        triggerBtn.disabled = _reloadRequiresToken;
        triggerBtn.textContent = idleLabel;
      }
    }
  };
  _runGraphRefresh = runGraphRefresh;

  reloadBtn?.addEventListener("click", (e) => {
    runGraphRefresh({ force: Boolean(e.shiftKey), triggerBtn: reloadBtn, idleLabel: "Refresh" });
  });

  const openModal = () => {
    const m = document.getElementById("search-modal");
    if (!m) return;
    m.classList.remove("hidden");
    if (typeof m.showModal === "function" && !m.open) {
      m.showModal();
    }
    const inp = document.getElementById("global-search-input");
    inp?.focus();
    inp?.select();
    runGlobalSearch();
  };
  const closeModal = () => {
    const m = document.getElementById("search-modal");
    if (!m) return;
    if (typeof m.close === "function" && m.open) {
      m.close();
    }
    m.classList.add("hidden");
  };
  document.getElementById("main-nav")?.addEventListener("keydown", (e) => {
    if (!["ArrowRight", "ArrowLeft", "Home", "End"].includes(e.key)) return;
    const tabs = Array.from(document.querySelectorAll("#main-nav .nav-btn:not(:disabled)"));
    if (!tabs.length) return;
    const idx = tabs.indexOf(document.activeElement);
    if (idx === -1) return;
    e.preventDefault();
    let nextIdx = idx;
    if (e.key === "ArrowRight") nextIdx = (idx + 1) % tabs.length;
    else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + tabs.length) % tabs.length;
    else if (e.key === "Home") nextIdx = 0;
    else if (e.key === "End") nextIdx = tabs.length - 1;
    tabs[nextIdx].focus();
  });
  document.getElementById("open-search-btn")?.addEventListener("click", openModal);
  document.getElementById("close-search-btn")?.addEventListener("click", closeModal);
  document.getElementById("search-modal")?.addEventListener("click", (e) => {
    if (e.target.id === "search-modal") closeModal();
  });
  document.getElementById("search-modal")?.addEventListener("close", () => {
    document.getElementById("search-modal")?.classList.add("hidden");
  });
  document.getElementById("global-search-input")?.addEventListener("input", () => {
    clearTimeout(_searchTimer);
    _searchTimer = setTimeout(runGlobalSearch, 120);
  });
  document.getElementById("search-type-filter")?.addEventListener("change", runGlobalSearch);
  document.getElementById("search-status-filter")?.addEventListener("change", runGlobalSearch);

  window.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      openModal();
    } else if (e.key === "Escape") {
      if (_activeDrawer) {
        closeMobileDrawers();
        return;
      }
      closeModal();
      clearHighlights();
    } else {
      const tag = document.activeElement?.tagName;
      if (tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT") {
        if (e.key === "1") runEgo(1);
        else if (e.key === "2") runEgo(2);
      }
    }
  });

  window.addEventListener("hashchange", async () => {
    parseInitialHash();
    await switchView(appState.view);
    if (appState.view === "graph" && appState.selectedRecordId && appState.activeSlug) {
      focusElement(appState.selectedRecordId, appState.activeSlug);
      await handleInspectRecord(appState.activeSlug, appState.selectedRecordId, "node", {
        label: appState.selectedRecordId,
      });
    }
  });
}

async function loadWorkspaceData({ preserveLocalProvider = false } = {}) {
  if (!preserveLocalProvider) {
    setLocalModeProvider(null);
  }
  clearInspector();
  syncSelectionAffordance(null);
  appState.selectedRecordId = null;
  appState.activeSlug = null;
  appState.hasActiveSubgraph = false;
  appState.currentSkeleton = null;

  let health = await api.health();
  updateVersionBadge(health);
  updateCacheTelemetry(health);
  updateBuildErrorBanner(health);
  updateReloadButton(health);
  if (health.status === "auth_required") {
    appState.meta = { hubs: [], edges: [], kpis: { graph_count: 0 } };
    appState.schema = null;
    getCy()?.elements().remove();
    const secondary = document.getElementById("secondary-view");
    if (secondary) replaceChildrenSafe(secondary);
    populateGraphSelector(appState.meta);
    updateAuditSubtabBadge(null);
    openSourcesModal();
    return;
  }

  if (health.status === "ok" && health.ready === false && !health.build_error) {
    health = await waitForReady(health);
  }
  if (health.status !== "ok" || health.ready === false || health.build_error) {
    return;
  }

  const [schema, meta] = await Promise.all([api.schema(), api.meta()]);
  appState.schema = schema;
  appState.meta = meta;
  populateGraphSelector(meta);
  renderNodeTypeChips();
  refreshDataSubtabBadges();
  await switchView("meta");
}

async function bootstrap() {
  const rawHash = window.location.hash || "";
  const openPickerOnLoad = rawHash === "#gdrive-picker";
  const gdriveErrMatch = rawHash.match(/^#gdrive-error=([a-z0-9_-]+)$/i);
  if (openPickerOnLoad || gdriveErrMatch) {
    window.history.replaceState(null, "", "#/meta");
  }

  const hasExplicitHash = Boolean(window.location.hash.replace(/^#\/?/, ""));
  const saved = loadClientState();
  if (VALID_LAYOUTS.has(saved.layout)) appState.layout = saved.layout;
  if (VALID_RENDERERS.has(saved.renderer)) appState.renderer = saved.renderer;
  if (typeof saved.highlightDelta === "boolean") appState.highlightDelta = saved.highlightDelta;
  if (typeof saved.onlyConflicts === "boolean") appState.onlyConflicts = saved.onlyConflicts;
  if (typeof saved.hideInactive === "boolean") appState.hideInactive = saved.hideInactive;
  if (GRAPH_MODES.has(saved.graphMode)) {
    appState.graphMode = saved.graphMode;
  } else if (GRAPH_MODES.has(saved.view)) {
    appState.graphMode = saved.view;
  }
  if (DATA_SUBTABS.has(saved.dataSubtab)) {
    appState.dataSubtab = saved.dataSubtab;
  } else if (DATA_SUBTABS.has(saved.view)) {
    appState.dataSubtab = saved.view;
  }
  if (DELTA_STUDIO_TABS.has(saved.deltaStudioTab)) {
    appState.deltaStudioTab = saved.deltaStudioTab;
  }
  if (!hasExplicitHash) {
    if (saved.view === "graph-view") {
      appState.view = appState.graphMode || "meta";
    } else if (saved.view === "data") {
      appState.view = appState.dataSubtab || "table";
    } else if (saved.view === "archive") {
      appState.view = "delta-studio";
      appState.deltaStudioTab = "archive";
    } else if (saved.view === "deltas") {
      appState.view = "delta-studio";
    } else if (VALID_VIEWS.has(saved.view)) {
      appState.view = saved.view;
    }
    if (typeof saved.activeSlug === "string" && saved.activeSlug) appState.activeSlug = saved.activeSlug;
    if (VALID_MODES.has(saved.mode)) appState.mode = saved.mode;
  }

  parseInitialHash();
  if (GRAPH_MODES.has(appState.view)) {
    appState.graphMode = appState.view;
  }
  if (DATA_SUBTABS.has(appState.view)) {
    appState.dataSubtab = appState.view;
  }
  if ((appState.view === "graph" || appState.graphMode === "graph") && appState.activeSlug) {
    appState.hasActiveSubgraph = true;
  }
  syncControlsFromState();

  initCanvas({
    onOpenGraph: (slug) => openGraph(slug),
    onInspectRecord: handleInspectRecord,
    onInspectHub: (hub) => {
      syncSelectionAffordance({
        label: String(hub?.title || hub?.id || "_meta"),
        type: "hub",
      });
      renderHubInspector(hub, (slug) => openGraph(slug));
    },
    onExpandEgo: handleExpandEgo,
    onClearSelection: () => {
      appState.selectedRecordId = null;
      clearInspector();
      syncSelectionAffordance(null);
      persistUiState();
    },
  });
  bindEvents();
  if (appState.renderer && appState.renderer !== "auto") {
    setRendererPreference(appState.renderer);
  }
  initGDriveModal({
    onSourceChanged: async () => {
      await loadWorkspaceData();
    },
  });
  initSourcesModal({
    onActivateProvider: async (provider, meta = {}) => {
      setLocalModeProvider(provider);
      _pendingLocalDirHandle = null;
      document.getElementById("reconnect-local-banner")?.classList.add("hidden");
      clearInspector();
      syncSelectionAffordance(null);
      appState.selectedRecordId = null;
      appState.activeSlug = null;
      appState.hasActiveSubgraph = false;
      appState.currentSkeleton = null;
      await loadWorkspaceData({ preserveLocalProvider: true });
      const pill = document.getElementById("cache-telemetry");
      if (pill) {
        const label = meta?.sourceLabel || provider?.folderName || "Browser WASM";
        const slugCount = Number(provider?.slugCount ?? appState.meta?.hubs?.length ?? 0);
        const elapsedPart =
          provider?.elapsedMs !== undefined ? ` (${provider.elapsedMs} ms)` : "";
        pill.style.background = "";
        pill.style.color = "";
        pill.style.borderColor = "";
        pill.title = `Browser-only Read-Only WASM Source (${label})`;
        pill.textContent = `Source: ${label}${elapsedPart} · ${slugCount} graph${slugCount === 1 ? "" : "s"}`;
      }
    },
    onSwitchServer: async () => {
      setLocalModeProvider(null);
      saveClientState({ lastSource: "server" });
      await loadWorkspaceData();
    },
    onOpenGDrive: () => {
      document.getElementById("gdrive-btn")?.click();
    },
    onOpenLocalDirPicker: () => {
      if (_openLocalFolderMode) {
        _openLocalFolderMode();
      }
    },
  });

  if (saved.lastSource === "local-wasm") {
    try {
      const savedHandle = await loadLocalDirHandle();
      if (savedHandle) {
        const perm =
          typeof savedHandle.queryPermission === "function"
            ? await savedHandle.queryPermission({ mode: "read" })
            : "prompt";
        if (perm === "granted" && _openLocalFolderMode) {
          await _openLocalFolderMode(savedHandle);
          return;
        }
        _pendingLocalDirHandle = savedHandle;
        const banner = document.getElementById("reconnect-local-banner");
        const text = document.getElementById("reconnect-local-text");
        const folderLabel = savedHandle.name || saved.lastLocalFolderName || "knowledge-graphs";
        if (text) text.textContent = `Reconnect local folder: ${folderLabel}`;
        banner?.classList.remove("hidden");
      }
    } catch {
      // Ignore handle permission query errors and fall through to server mode.
    }
  }

  let [, health] = await Promise.all([refreshGDriveStatus({ autoRestore: true }), api.health()]);
  updateVersionBadge(health);
  updateCacheTelemetry(health);
  updateBuildErrorBanner(health);
  updateReloadButton(health);

  if (health.status === "ok" && health.ready === false && !health.build_error) {
    health = await waitForReady(health);
  }

  if (health.status === "ok" && health.ready !== false && !health.build_error) {
    const [schema, meta] = await Promise.all([api.schema(), api.meta()]);
    appState.schema = schema;
    appState.meta = meta;
    populateGraphSelector(meta);
    renderNodeTypeChips();
    refreshDataSubtabBadges();

    await switchView(appState.view);
    if (appState.view === "graph" && appState.selectedRecordId && appState.activeSlug) {
      focusElement(appState.selectedRecordId, appState.activeSlug);
      await handleInspectRecord(appState.activeSlug, appState.selectedRecordId, "node", {
        label: appState.selectedRecordId,
      });
    }
  } else if (health.status === "auth_required") {
    populateGraphSelector({ hubs: [] });
    updateAuditSubtabBadge(null);
  }

  if (gdriveErrMatch) {
    const code = gdriveErrMatch[1];
    const msg =
      code === "access_denied"
        ? "Google Drive sign-in was cancelled."
        : "Google Drive sign-in failed. Please try again.";
    await openGDriveModal({ errorMessage: msg });
  } else if (openPickerOnLoad) {
    await openGDriveModal();
  } else if (health.status === "auth_required") {
    openSourcesModal();
  }
}

window.addEventListener("DOMContentLoaded", () => {
  bootstrap().catch((err) => {
    console.error("Bootstrap failed:", err);
  });
});
