// Main application bootstrap, keyboard shortcuts, Ctrl+K FTS5 search, and view orchestration

import { api, clearClientCache } from "./api.js";
import {
  applyCanvasFilters,
  clearHighlights,
  focusElement,
  getCy,
  highlightSubset,
  initCanvas,
  renderMetaGraph,
  renderOverviewSupergraph,
  renderSubgraph,
  runDynamicLayout,
  switchPresetLayout,
} from "./canvas.js";
import { renderDeltaStudioView } from "./delta_studio.js";
import { clearInspector, inspectRecord, renderHubInspector } from "./inspector.js";
import { appState, parseInitialHash, syncHash } from "./state.js";
import {
  renderArchiveView,
  renderAuditView,
  renderDeltasView,
  renderSchemaView,
  renderTableView,
} from "./views.js";

function updateCacheTelemetry(health) {
  const pill = document.getElementById("cache-telemetry");
  if (!pill) return;
  const status = health.cache_hit ? "Warm" : "Rebuilt";
  const dirty = (health.dirty_slugs || []).length;
  pill.textContent = `Cache: ${status} (${Number(health.last_build_ms || 0).toFixed(1)} ms) · ${health.slug_count} graph${health.slug_count === 1 ? "" : "s"} · ${dirty} dirty`;
}

function updateDriftBanner(meta) {
  const banner = document.getElementById("drift-banner");
  const text = document.getElementById("drift-banner-text");
  if (meta?.index_drift?.has_drift) {
    const summary = meta.index_drift.items.map((i) => `${i.graph_id}: ${i.reason}`).join(" | ");
    text.textContent = `Index Drift Detected (RULE_TRUTH: serving live graphs/ + deltas/): ${summary}`;
    banner.classList.remove("hidden");
    document.body.classList.add("has-drift");
  } else {
    banner.classList.add("hidden");
    document.body.classList.remove("has-drift");
  }
}

function populateGraphSelector(meta) {
  const sel = document.getElementById("graph-selector");
  const hubs = meta?.hubs || [];
  sel.innerHTML = hubs
    .map((h) => `<option value="${h.id}">${h.id} (${h.folded_counts.nodes}N/${h.folded_counts.edges}E)</option>`)
    .join("");
  if (appState.activeSlug && hubs.some((h) => h.id === appState.activeSlug)) {
    sel.value = appState.activeSlug;
  } else if (hubs.length > 0) {
    appState.activeSlug = hubs[0].id;
    sel.value = appState.activeSlug;
  }
  const navGraph = document.getElementById("nav-graph-btn");
  if (navGraph) navGraph.disabled = !appState.activeSlug;
}

function updateGraphKpis(skeleton) {
  const host = document.getElementById("graph-kpis");
  if (!host || !skeleton) return;
  const m = skeleton.meta;
  host.innerHTML = `
    <div class="kpi-box"><div class="kpi-val">${m.node_count}</div><div class="kpi-lbl">Nodes</div></div>
    <div class="kpi-box"><div class="kpi-val">${m.edge_count}</div><div class="kpi-lbl">Edges</div></div>
    <div class="kpi-box"><div class="kpi-val">${m.conflict_count}</div><div class="kpi-lbl">Conflicts</div></div>
    <div class="kpi-box"><div class="kpi-val">${m.delta_count}</div><div class="kpi-lbl">Deltas</div></div>
  `;
}

function renderNodeTypeChips() {
  const host = document.getElementById("node-type-chips");
  const styles = appState.schema?.visual?.node_styles || {};
  host.innerHTML = Object.entries(styles)
    .map(
      ([ntype, st]) => `<button class="type-chip ${appState.hiddenNodeTypes.has(ntype) ? "off" : ""}" data-type="${ntype}">
        <span class="type-dot" style="background:${st.color}"></span>${ntype}
      </button>`
    )
    .join("");
  host.querySelectorAll(".type-chip").forEach((btn) => {
    btn.addEventListener("click", () => {
      const t = btn.dataset.type;
      if (appState.hiddenNodeTypes.has(t)) appState.hiddenNodeTypes.delete(t);
      else appState.hiddenNodeTypes.add(t);
      btn.classList.toggle("off");
      applyCanvasFilters();
    });
  });
}

async function openGraph(slug, { focusId = null } = {}) {
  appState.activeSlug = slug;
  appState.view = "graph";
  const sel = document.getElementById("graph-selector");
  if (sel) sel.value = slug;
  const navGraph = document.getElementById("nav-graph-btn");
  if (navGraph) navGraph.disabled = false;

  await switchView("graph");
  if (focusId) {
    focusElement(focusId);
    await handleInspectRecord(slug, focusId, "node", { label: focusId });
  }
}

async function handleInspectRecord(slug, recordId, recordType, slimData) {
  appState.selectedRecordId = recordId;
  appState.selectedRecordType = recordType;
  syncHash();
  await inspectRecord(slug, recordId, recordType, slimData, {
    onJumpXref: (targetGraph, targetNode) => openGraph(targetGraph, { focusId: targetNode }),
  });
}

async function switchView(viewName) {
  appState.view = viewName;
  document.querySelectorAll(".nav-btn").forEach((b) => {
    b.classList.toggle("active", b.dataset.view === viewName);
  });

  const canvasStage = document.getElementById("canvas-stage");
  const secondary = document.getElementById("secondary-view");
  const isCanvas = viewName === "meta" || viewName === "overview" || viewName === "graph";
  canvasStage.classList.toggle("hidden", !isCanvas);
  secondary.classList.toggle("hidden", isCanvas);
  syncHash();

  if (viewName === "meta") {
    appState.meta = await api.meta();
    updateDriftBanner(appState.meta);
    renderMetaGraph(appState.meta);
  } else if (viewName === "overview") {
    const ov = await api.overview();
    renderOverviewSupergraph(ov);
  } else if (viewName === "graph") {
    if (!appState.activeSlug) return switchView("meta");
    const skel = await api.skeleton(appState.activeSlug, appState.mode, appState.layout);
    appState.currentSkeleton = skel;
    updateGraphKpis(skel);
    renderSubgraph(skel);
  } else if (viewName === "table") {
    await renderTableView(secondary, appState.activeSlug, {
      onInspectRecord: handleInspectRecord,
    });
  } else if (viewName === "deltas") {
    await renderDeltasView(secondary, appState.activeSlug, {
      onOpenReplay: (snapshotProj) => {
        appState.currentSkeleton = snapshotProj;
        appState.view = "graph";
        canvasStage.classList.remove("hidden");
        secondary.classList.add("hidden");
        updateGraphKpis(snapshotProj);
        renderSubgraph(snapshotProj);
      },
    });
  } else if (viewName === "audit") {
    await renderAuditView(secondary, {
      onFocusFinding: (finding) => openGraph(finding.graph_id, { focusId: finding.target_id }),
    });
  } else if (viewName === "schema") {
    renderSchemaView(secondary, appState.schema);
  } else if (viewName === "archive") {
    await renderArchiveView(secondary);
  } else if (viewName === "delta-studio") {
    renderDeltaStudioView(secondary);
  }
}

async function runGlobalSearch() {
  const q = document.getElementById("global-search-input").value;
  const record_type = document.getElementById("search-type-filter").value;
  const status = document.getElementById("search-status-filter").value;
  const t0 = performance.now();
  const res = await api.search({ q, record_type, status, limit: 40 });
  const ms = (performance.now() - t0).toFixed(1);
  document.getElementById("search-latency").textContent = `${res.count} hit(s) in ${ms} ms`;

  const host = document.getElementById("search-results");
  host.innerHTML =
    (res.hits || [])
      .map(
        (h) => `<div class="search-hit" data-graph="${h.graph_id}" data-id="${h.record_id}" data-rtype="${h.record_type}">
          <div class="btn-row" style="justify-content:space-between;">
            <strong>${h.label || h.record_id}</strong>
            <span class="pill pill-info">${h.graph_id}</span>
          </div>
          <div class="record-id">${h.record_id} · ${h.node_type || h.edge_rel || h.record_type} · ${h.status || ""}</div>
          ${h.summary_snippet ? `<div class="muted-note">${h.summary_snippet}</div>` : ""}
        </div>`
      )
      .join("") || `<div class="empty-state">No matches found.</div>`;

  host.querySelectorAll(".search-hit").forEach((el) => {
    el.addEventListener("click", () => {
      document.getElementById("search-modal").classList.add("hidden");
      openGraph(el.dataset.graph, { focusId: el.dataset.id });
    });
  });
}

function bindEvents() {
  document.getElementById("brand-home")?.addEventListener("click", () => switchView("meta"));
  document.getElementById("drift-banner-audit")?.addEventListener("click", () => switchView("audit"));
  document.getElementById("inspector-close")?.addEventListener("click", () => {
    appState.selectedRecordId = null;
    clearInspector();
    syncHash();
  });

  document.querySelectorAll(".nav-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (!btn.disabled) switchView(btn.dataset.view);
    });
  });

  document.getElementById("graph-selector")?.addEventListener("change", (e) => {
    openGraph(e.target.value);
  });

  document.querySelectorAll("#mode-toggle .seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("#mode-toggle .seg-btn").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      appState.mode = btn.dataset.mode;
      if (appState.view === "graph" || appState.view === "table" || appState.view === "audit") {
        switchView(appState.view);
      }
    });
  });

  document.querySelectorAll("#layout-toggle .seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("#layout-toggle .seg-btn").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      appState.layout = btn.dataset.layout;
      if (appState.view === "graph") switchPresetLayout(appState.layout);
    });
  });

  document.getElementById("toggle-delta-diff")?.addEventListener("change", (e) => {
    appState.highlightDelta = e.target.checked;
    applyCanvasFilters();
  });
  document.getElementById("flt-only-conflicts")?.addEventListener("change", (e) => {
    appState.onlyConflicts = e.target.checked;
    applyCanvasFilters();
  });
  document.getElementById("flt-hide-inactive")?.addEventListener("change", (e) => {
    appState.hideInactive = e.target.checked;
    applyCanvasFilters();
  });
  document.getElementById("local-filter-input")?.addEventListener("input", (e) => {
    appState.localFilter = e.target.value;
    applyCanvasFilters();
  });

  document.getElementById("btn-live-fcose")?.addEventListener("click", () => runDynamicLayout("fcose"));
  document.getElementById("btn-live-dagre")?.addEventListener("click", () => runDynamicLayout("dagre"));
  document.getElementById("btn-fit")?.addEventListener("click", () => getCy()?.fit(undefined, 36));

  const runEgo = async (hops) => {
    if (!appState.activeSlug || !appState.selectedRecordId) return;
    const ego = await api.ego(appState.activeSlug, appState.selectedRecordId, hops, appState.mode);
    highlightSubset(ego.node_ids, ego.edge_ids, "highlighted");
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
    const res = await api.shortestPath(appState.activeSlug, appState.selectedRecordId, dst, appState.mode);
    if (!res.found) {
      out.textContent = "No path found between selected nodes.";
      return;
    }
    highlightSubset(res.node_ids, res.edge_ids, "path-hl");
    out.textContent = `Shortest path: ${res.length} hop(s) (${res.node_ids.join(" → ")})`;
  });

  // Reload / incremental recompile
  document.getElementById("reload-btn")?.addEventListener("click", async () => {
    const btn = document.getElementById("reload-btn");
    btn.textContent = "Checking...";
    try {
      await api.reload(false);
      clearClientCache();
      const [health, meta] = await Promise.all([api.health(), api.meta()]);
      appState.meta = meta;
      updateCacheTelemetry(health);
      updateDriftBanner(meta);
      populateGraphSelector(meta);
      await switchView(appState.view);
    } finally {
      btn.textContent = "Refresh";
    }
  });

  // Search modal
  const openModal = () => {
    const m = document.getElementById("search-modal");
    m.classList.remove("hidden");
    const inp = document.getElementById("global-search-input");
    inp.focus();
    inp.select();
    runGlobalSearch();
  };
  const closeModal = () => document.getElementById("search-modal").classList.add("hidden");
  document.getElementById("open-search-btn")?.addEventListener("click", openModal);
  document.getElementById("close-search-btn")?.addEventListener("click", closeModal);
  document.getElementById("search-modal")?.addEventListener("click", (e) => {
    if (e.target.id === "search-modal") closeModal();
  });
  document.getElementById("global-search-input")?.addEventListener("input", runGlobalSearch);
  document.getElementById("search-type-filter")?.addEventListener("change", runGlobalSearch);
  document.getElementById("search-status-filter")?.addEventListener("change", runGlobalSearch);

  // Keyboard shortcuts
  window.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      openModal();
    } else if (e.key === "Escape") {
      closeModal();
      clearHighlights();
    } else if (document.activeElement?.tagName !== "INPUT" && document.activeElement?.tagName !== "TEXTAREA") {
      if (e.key === "1") runEgo(1);
      else if (e.key === "2") runEgo(2);
    }
  });
}

async function bootstrap() {
  parseInitialHash();
  initCanvas({
    onOpenGraph: (slug) => openGraph(slug),
    onInspectRecord: handleInspectRecord,
    onInspectHub: (hub) => renderHubInspector(hub, (slug) => openGraph(slug)),
  });
  bindEvents();

  const [health, schema, meta] = await Promise.all([api.health(), api.schema(), api.meta()]);
  appState.schema = schema;
  appState.meta = meta;
  updateCacheTelemetry(health);
  updateDriftBanner(meta);
  populateGraphSelector(meta);
  renderNodeTypeChips();

  await switchView(appState.view);
  if (appState.view === "graph" && appState.selectedRecordId && appState.activeSlug) {
    focusElement(appState.selectedRecordId);
    await handleInspectRecord(appState.activeSlug, appState.selectedRecordId, "node", {
      label: appState.selectedRecordId,
    });
  }
}

window.addEventListener("DOMContentLoaded", () => {
  bootstrap().catch((err) => {
    console.error("Bootstrap failed:", err);
  });
});
