//! Data workspace views for KnowGraph v5:
//! - Records: recycled-row virtual table with fixed 38px rows, overscan, filtering, sorting, lazy pagination.
//! - Diagnostics: unified structural & epistemic validation findings with severity/code filters & jump-to-graph.
//! - Schema: Schema v2.0.0 palette/directionality & live observed type/predicate distributions.
//! - Archive: read-only snapshot browser with structural live diff preview.

import { el, replaceChildrenSafe } from "./safe_dom.js";

const ROW_HEIGHT = 38;
const OVERSCAN = 8;
const PAGE_LIMIT = 500;

function fmtBytes(n) {
  const num = Number(n || 0);
  if (num < 1024) return `${num} B`;
  if (num < 1024 * 1024) return `${(num / 1024).toFixed(1)} KB`;
  return `${(num / (1024 * 1024)).toFixed(2)} MB`;
}

function statusPillClass(status) {
  switch (String(status || "").toLowerCase()) {
    case "active":
    case "pass":
    case "ok":
    case "resolved":
      return "pill pill-ok";
    case "disputed":
    case "warn":
    case "warning":
    case "open":
      return "pill pill-warn";
    case "retracted":
    case "fail":
    case "error":
      return "pill pill-fail";
    default:
      return "pill pill-info";
  }
}

export function renderDataSubtab(
  container,
  { subtab = "records", client, graphId = "", schema = null, onSelectRecord, onSelectFinding } = {},
) {
  if (!container) return () => {};
  const cleanups = [];
  let cancelled = false;
  cleanups.push(() => {
    cancelled = true;
  });

  if (!client) {
    replaceChildrenSafe(container, el("div", { class: "empty-state" }, "No active data source."));
    return () => cleanups.forEach((fn) => fn());
  }

  if (subtab === "records") {
    mountRecordsView(container, { client, graphId, onSelectRecord, cleanups, isCancelled: () => cancelled });
  } else if (subtab === "diagnostics") {
    mountDiagnosticsView(container, { client, graphId, onSelectFinding, isCancelled: () => cancelled });
  } else if (subtab === "schema") {
    mountSchemaView(container, { client, schema, isCancelled: () => cancelled });
  } else if (subtab === "archive") {
    mountArchiveView(container, { client, isCancelled: () => cancelled });
  } else {
    replaceChildrenSafe(container, el("div", { class: "empty-state" }, `Unknown data view: ${subtab}`));
  }

  return () => {
    for (const fn of cleanups) {
      try {
        fn();
      } catch {
        // ignore teardown errors
      }
    }
  };
}

// ---------------------------------------------------------------------------
// 1. Records — Recycled-Row Virtual Table
// ---------------------------------------------------------------------------
function mountRecordsView(container, { client, graphId, onSelectRecord, cleanups, isCancelled }) {
  if (!graphId) {
    replaceChildrenSafe(
      container,
      el("div", { class: "empty-state" }, "Select a graph partition above to browse its records."),
    );
    return;
  }

  const state = {
    q: "",
    recordType: "",
    status: "",
    sortBy: "id",
    sortDir: "asc",
    items: [],
    total: 0,
    loading: false,
    offset: 0,
  };

  let fetchSeq = 0;
  let searchTimer = 0;
  cleanups.push(() => clearTimeout(searchTimer));

  const searchInput = el("input", {
    type: "search",
    class: "input input-sm",
    id: "records-search-input",
    placeholder: "Filter records by ID, label, type...",
    "aria-label": "Filter records",
  });
  searchInput.style.maxWidth = "260px";

  const typeSel = el(
    "select",
    { class: "select select-sm", id: "records-type-select", "aria-label": "Record type filter" },
    [
      ["", "All types"],
      ["node", "Nodes"],
      ["edge", "Edges"],
      ["conflict", "Conflicts"],
    ].map(([v, l]) => el("option", { value: v }, l)),
  );

  const statusSel = el(
    "select",
    { class: "select select-sm", id: "records-status-select", "aria-label": "Status filter" },
    [
      ["", "All statuses"],
      ["active", "Active"],
      ["disputed", "Disputed"],
      ["retracted", "Retracted"],
      ["superseded", "Superseded"],
      ["open", "Open (conflict)"],
      ["resolved", "Resolved (conflict)"],
    ].map(([v, l]) => el("option", { value: v }, l)),
  );

  const sortSel = el(
    "select",
    { class: "select select-sm", id: "records-sort-select", "aria-label": "Sort column" },
    [
      ["id", "Sort: ID"],
      ["label", "Sort: Label"],
      ["confidence", "Sort: Confidence"],
      ["status", "Sort: Status"],
      ["origin_line", "Sort: Line"],
    ].map(([v, l]) => el("option", { value: v }, l)),
  );

  const sortDirBtn = el(
    "button",
    { type: "button", class: "btn btn-sm", id: "records-sort-dir", title: "Toggle sort direction" },
    "Asc ↑",
  );

  const countBadge = el("span", { class: "hud-chip", id: "records-count-badge" }, "Loading...");
  const loadMoreBtn = el(
    "button",
    { type: "button", class: "btn btn-xs btn-primary hidden", id: "records-load-more" },
    "Load more",
  );

  const toolbar = el(
    "div",
    { class: "data-toolbar" },
    searchInput,
    typeSel,
    statusSel,
    sortSel,
    sortDirBtn,
    countBadge,
    loadMoreBtn,
  );

  const makeSortHeader = (col, label, extraClass = "") =>
    el(
      "button",
      {
        type: "button",
        class: `vtable-sort-btn${extraClass ? ` ${extraClass}` : ""}`,
        onClick: () => {
          if (state.sortBy === col) state.sortDir = state.sortDir === "asc" ? "desc" : "asc";
          else {
            state.sortBy = col;
            state.sortDir = col === "confidence" ? "desc" : "asc";
          }
          sortSel.value = state.sortBy;
          sortDirBtn.textContent = state.sortDir === "asc" ? "Asc ↑" : "Desc ↓";
          loadPage(false);
        },
      },
      label,
    );

  const head = el(
    "div",
    { class: "vtable-head", role: "row" },
    makeSortHeader("id", "Record ID"),
    el("span", null, "Kind"),
    el("span", null, "Subtype / Rel"),
    makeSortHeader("label", "Label / Endpoints", "vtable-col-hide-sm"),
    makeSortHeader("status", "Status", "vtable-col-hide-sm"),
    makeSortHeader("confidence", "Conf."),
  );

  const spacer = el("div", { class: "vtable-spacer" });
  const viewport = el("div", { class: "vtable-viewport", role: "grid", "aria-label": "Knowledge graph records" }, spacer);
  const tableWrap = el("div", { class: "vtable-wrap" }, head, viewport);

  replaceChildrenSafe(container, toolbar, tableWrap);

  // Recycled DOM row pool
  const rowPool = [];
  let viewportHeight = 420;
  let rafScroll = 0;

  function createPooledRow() {
    const cId = el("span", { class: "vtable-cell mono" });
    const cKind = el("span", { class: "vtable-cell" });
    const kindPill = el("span", { class: "pill pill-info" });
    cKind.appendChild(kindPill);
    const cSub = el("span", { class: "vtable-cell" });
    const cLabel = el("span", { class: "vtable-cell vtable-col-hide-sm" });
    const cStatus = el("span", { class: "vtable-cell vtable-col-hide-sm" });
    const statusPill = el("span", { class: "pill" });
    cStatus.appendChild(statusPill);
    const cConf = el("span", { class: "vtable-cell tabular" });

    const row = el(
      "div",
      { class: "vtable-row", role: "row", tabindex: "0" },
      cId,
      cKind,
      cSub,
      cLabel,
      cStatus,
      cConf,
    );
    row._kgCells = { cId, kindPill, cSub, cLabel, statusPill, cConf, recordId: null };
    const activate = () => {
      if (row._kgCells.recordId) onSelectRecord?.(graphId, row._kgCells.recordId);
    };
    row.addEventListener("click", activate);
    row.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        activate();
      }
    });
    return row;
  }

  function renderVirtualWindow() {
    if (isCancelled()) return;
    const totalRows = state.items.length;
    spacer.style.height = `${Math.max(ROW_HEIGHT, totalRows * ROW_HEIGHT)}px`;

    if (totalRows === 0) {
      rowPool.forEach((r) => r.classList.add("hidden"));
      let emptyEl = viewport.querySelector(".vtable-empty");
      if (!emptyEl) {
        emptyEl = el("div", { class: "empty-state vtable-empty" });
        viewport.appendChild(emptyEl);
      }
      emptyEl.textContent = state.loading ? "Loading records..." : "No records match the current filters.";
      emptyEl.classList.remove("hidden");
      return;
    }

    const emptyEl = viewport.querySelector(".vtable-empty");
    if (emptyEl) emptyEl.classList.add("hidden");

    const scrollTop = viewport.scrollTop || 0;
    const vh = viewportHeight || viewport.clientHeight || 420;
    const startIdx = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
    const endIdx = Math.min(totalRows, Math.ceil((scrollTop + vh) / ROW_HEIGHT) + OVERSCAN);
    const needed = Math.max(0, endIdx - startIdx);

    while (rowPool.length < needed) {
      const r = createPooledRow();
      rowPool.push(r);
      spacer.appendChild(r);
    }

    for (let p = 0; p < rowPool.length; p += 1) {
      const row = rowPool[p];
      if (p >= needed) {
        row.classList.add("hidden");
        row._kgCells.recordId = null;
        continue;
      }
      const idx = startIdx + p;
      const item = state.items[idx];
      const cells = row._kgCells;
      row.classList.remove("hidden");
      row.style.transform = `translateY(${idx * ROW_HEIGHT}px)`;
      row.setAttribute("aria-rowindex", String(idx + 2));

      cells.recordId = item.record_id;
      cells.cId.textContent = item.record_id || "—";
      cells.cId.title = item.record_id || "";
      cells.kindPill.textContent = item.record_type || "rec";
      const subtype = item.node_type || item.edge_rel || item.conflict_kind || "—";
      cells.cSub.textContent = subtype;
      cells.cSub.title = subtype;
      const desc =
        item.record_type === "edge"
          ? `${item.src || "?"} → ${item.dst || "?"}`
          : item.label || item.record_id || "—";
      cells.cLabel.textContent = desc;
      cells.cLabel.title = desc;
      const st = item.status || "active";
      cells.statusPill.className = statusPillClass(st);
      cells.statusPill.textContent = st;
      cells.cConf.textContent =
        typeof item.confidence === "number" ? `${Math.round(item.confidence * 100)}%` : "—";
    }
  }

  const onScroll = () => {
    if (rafScroll) return;
    rafScroll = requestAnimationFrame(() => {
      rafScroll = 0;
      renderVirtualWindow();
    });
  };
  viewport.addEventListener("scroll", onScroll, { passive: true });
  cleanups.push(() => {
    viewport.removeEventListener("scroll", onScroll);
    if (rafScroll) cancelAnimationFrame(rafScroll);
  });

  if (typeof ResizeObserver === "function") {
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        if (entry.contentRect.height > 0) viewportHeight = entry.contentRect.height;
      }
      renderVirtualWindow();
    });
    ro.observe(viewport);
    cleanups.push(() => ro.disconnect());
  }

  async function loadPage(append = false) {
    const mySeq = ++fetchSeq;
    state.loading = true;
    if (!append) {
      state.offset = 0;
      state.items = [];
      countBadge.textContent = "Loading...";
      renderVirtualWindow();
    } else {
      loadMoreBtn.disabled = true;
      loadMoreBtn.textContent = "Loading...";
    }

    try {
      const res = await client.listRecords(graphId, {
        q: state.q,
        record_type: state.recordType,
        status: state.status,
        sort_by: state.sortBy,
        sort_dir: state.sortDir,
        offset: append ? state.offset : 0,
        limit: PAGE_LIMIT,
      });
      if (isCancelled() || mySeq !== fetchSeq) return;
      const batch = Array.isArray(res?.items) ? res.items : [];
      state.total = Number(res?.total ?? batch.length);
      state.items = append ? state.items.concat(batch) : batch;
      state.offset = state.items.length;
      state.loading = false;
      countBadge.textContent =
        state.items.length < state.total
          ? `${state.items.length.toLocaleString()} / ${state.total.toLocaleString()} records`
          : `${state.total.toLocaleString()} record(s)`;
      loadMoreBtn.classList.toggle("hidden", state.items.length >= state.total);
      loadMoreBtn.disabled = false;
      loadMoreBtn.textContent = `Load more (${(state.total - state.items.length).toLocaleString()} left)`;
      if (!append) viewport.scrollTop = 0;
      renderVirtualWindow();
    } catch (err) {
      if (isCancelled() || mySeq !== fetchSeq) return;
      state.loading = false;
      countBadge.textContent = "Error";
      replaceChildrenSafe(
        container,
        toolbar,
        el("div", { class: "banner banner-error" }, err?.message || "Failed loading records."),
      );
    }
  }

  searchInput.addEventListener("input", () => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      state.q = searchInput.value.trim();
      loadPage(false);
    }, 150);
  });
  typeSel.addEventListener("change", () => {
    state.recordType = typeSel.value;
    loadPage(false);
  });
  statusSel.addEventListener("change", () => {
    state.status = statusSel.value;
    loadPage(false);
  });
  sortSel.addEventListener("change", () => {
    state.sortBy = sortSel.value;
    loadPage(false);
  });
  sortDirBtn.addEventListener("click", () => {
    state.sortDir = state.sortDir === "asc" ? "desc" : "asc";
    sortDirBtn.textContent = state.sortDir === "asc" ? "Asc ↑" : "Desc ↓";
    loadPage(false);
  });
  loadMoreBtn.addEventListener("click", () => loadPage(true));

  loadPage(false);
}

// ---------------------------------------------------------------------------
// 2. Diagnostics — Unified Validation & Epistemic Findings
// ---------------------------------------------------------------------------
function mountDiagnosticsView(container, { client, graphId, onSelectFinding, isCancelled }) {
  replaceChildrenSafe(container, el("div", { class: "empty-state" }, "Running diagnostics..."));

  client
    .diagnostics(graphId || "")
    .then((report) => {
      if (isCancelled()) return;
      const findings = Array.isArray(report?.findings) ? report.findings : [];
      const overall = report?.overall_status || "pass";
      let severityFilter = "all";
      let query = "";

      const kpis = el(
        "div",
        { class: "kpi-grid" },
        el(
          "div",
          { class: "kpi-card" },
          el("div", { class: "kpi-label" }, "Overall Status"),
          el("div", { class: "kpi-value" }, el("span", { class: statusPillClass(overall) }, overall)),
        ),
        el(
          "div",
          { class: "kpi-card" },
          el("div", { class: "kpi-label" }, "Failures"),
          el("div", { class: "kpi-value" }, String(report?.fail_count ?? 0)),
        ),
        el(
          "div",
          { class: "kpi-card" },
          el("div", { class: "kpi-label" }, "Warnings"),
          el("div", { class: "kpi-value" }, String(report?.warn_count ?? 0)),
        ),
        el(
          "div",
          { class: "kpi-card" },
          el("div", { class: "kpi-label" }, "Info"),
          el("div", { class: "kpi-value" }, String(report?.info_count ?? 0)),
        ),
      );

      const codeFilter = el("input", {
        type: "search",
        class: "input input-sm",
        placeholder: "Filter by code, graph, or message...",
        "aria-label": "Filter diagnostics",
      });
      codeFilter.style.maxWidth = "260px";

      const listHost = el("div", { class: "finding-list" });
      const chipWrap = el("div", { class: "chip-group" });

      const renderList = () => {
        const ql = query.toLowerCase();
        const filtered = findings.filter((f) => {
          if (severityFilter !== "all" && String(f.severity || "").toLowerCase() !== severityFilter) {
            return false;
          }
          if (!ql) return true;
          return (
            String(f.code || "").toLowerCase().includes(ql) ||
            String(f.message || "").toLowerCase().includes(ql) ||
            String(f.graph_id || "").toLowerCase().includes(ql) ||
            String(f.target_id || "").toLowerCase().includes(ql)
          );
        });

        if (!filtered.length) {
          replaceChildrenSafe(
            listHost,
            el(
              "div",
              { class: "empty-state" },
              findings.length === 0 ? "Zero diagnostic findings — workspace is clean." : "No findings match filter.",
            ),
          );
          return;
        }

        replaceChildrenSafe(
          listHost,
          filtered.map((f) => {
            const origin = f.origin_file
              ? `${f.origin_file}${f.origin_line ? `:${f.origin_line}` : ""}`
              : "";
            const canJump = Boolean(f.target_id && f.graph_id && f.graph_id !== "_workspace");
            return el(
              "div",
              { class: "finding-row" },
              el(
                "div",
                { class: "wrap-any" },
                el(
                  "div",
                  { class: "btn-row" },
                  el("span", { class: statusPillClass(f.severity) }, f.severity || "info"),
                  el("span", { class: "pill mono" }, f.code || "finding"),
                  f.graph_id ? el("span", { class: "pill" }, f.graph_id) : null,
                  origin ? el("span", { class: "muted-note mono" }, origin) : null,
                ),
                el("div", { class: "muted-note", dataset: { role: "finding-msg" } }, f.message || ""),
              ),
              canJump
                ? el(
                    "button",
                    {
                      type: "button",
                      class: "btn btn-xs",
                      onClick: () => onSelectFinding?.(f.graph_id, f.target_id),
                    },
                    "Inspect",
                  )
                : null,
            );
          }),
        );
      };

      const renderChips = () => {
        replaceChildrenSafe(
          chipWrap,
          ["all", "fail", "warn", "info"].map((sev) =>
            el(
              "button",
              {
                type: "button",
                class: "chip",
                "aria-pressed": String(severityFilter === sev),
                onClick: () => {
                  severityFilter = sev;
                  renderChips();
                  renderList();
                },
              },
              sev.toUpperCase(),
            ),
          ),
        );
      };

      codeFilter.addEventListener("input", () => {
        query = codeFilter.value.trim();
        renderList();
      });

      renderChips();
      renderList();

      replaceChildrenSafe(
        container,
        kpis,
        el("div", { class: "data-toolbar" }, chipWrap, codeFilter),
        listHost,
      );
    })
    .catch((err) => {
      if (isCancelled()) return;
      replaceChildrenSafe(
        container,
        el("div", { class: "banner banner-error" }, err?.message || "Failed loading diagnostics."),
      );
    });
}

// ---------------------------------------------------------------------------
// 3. Schema — Schema v2.0.0 Observed Counts & Ontology Palette
// ---------------------------------------------------------------------------
function mountSchemaView(container, { client, schema, isCancelled }) {
  const show = (data) => {
    if (isCancelled()) return;
    const version = data?.schema_version || "2.0.0";
    const nodeStyles = Object.entries(data?.visual?.node_styles || {}).sort(
      (a, b) => Number(b[1]?.observed_count || 0) - Number(a[1]?.observed_count || 0),
    );
    const edgeStyles = Object.entries(data?.visual?.edge_styles || {}).sort(
      (a, b) => Number(b[1]?.observed_count || 0) - Number(a[1]?.observed_count || 0),
    );
    const maxNode = Math.max(1, ...nodeStyles.map(([, v]) => Number(v?.observed_count || 0)));
    const maxEdge = Math.max(1, ...edgeStyles.map(([, v]) => Number(v?.observed_count || 0)));

    const renderBars = (entries, maxCount, metaFn) =>
      entries.map(([name, spec]) => {
        const count = Number(spec?.observed_count || 0);
        const pct = Math.max(count > 0 ? 3 : 0, Math.round((count / maxCount) * 100));
        const fill = el("div", { class: "bar-fill" });
        fill.style.setProperty("--pct", `${pct}%`);
        if (spec?.color) fill.style.backgroundColor = spec.color;
        return el(
          "div",
          { class: "bar-row" },
          el(
            "span",
            { class: "wrap-any" },
            el("strong", null, name),
            " ",
            el("span", { class: "muted-note" }, metaFn(spec)),
          ),
          el("div", { class: "bar-track" }, fill),
          el("span", { class: "tabular muted-note" }, count.toLocaleString()),
        );
      });

    replaceChildrenSafe(
      container,
      el(
        "div",
        { class: "kpi-grid" },
        el(
          "div",
          { class: "kpi-card" },
          el("div", { class: "kpi-label" }, "Schema Version"),
          el("div", { class: "kpi-value" }, `v${version}`),
        ),
        el(
          "div",
          { class: "kpi-card" },
          el("div", { class: "kpi-label" }, "Entity Types"),
          el("div", { class: "kpi-value" }, String(nodeStyles.length)),
        ),
        el(
          "div",
          { class: "kpi-card" },
          el("div", { class: "kpi-label" }, "Edge Predicates"),
          el("div", { class: "kpi-value" }, String(edgeStyles.length)),
        ),
        el(
          "div",
          { class: "kpi-card" },
          el("div", { class: "kpi-label" }, "Legacy Alias"),
          el("div", { class: "muted-note" }, "isomorphic_to → analogous_to"),
        ),
      ),
      el(
        "div",
        { class: "insights-grid" },
        el(
          "div",
          { class: "card" },
          el("h3", { class: "card-title" }, "Node Types (Live Observed Counts)"),
          renderBars(nodeStyles, maxNode, (s) => `(${s?.shape || "circle"})`),
        ),
        el(
          "div",
          { class: "card" },
          el("h3", { class: "card-title" }, "Edge Predicates (Directionality & Style)"),
          renderBars(edgeStyles, maxEdge, (s) => `(${s?.dir || "directed"})`),
        ),
      ),
    );
  };

  if (schema) {
    show(schema);
    return;
  }
  replaceChildrenSafe(container, el("div", { class: "empty-state" }, "Loading schema..."));
  client
    .schema()
    .then(show)
    .catch((err) => {
      if (isCancelled()) return;
      replaceChildrenSafe(
        container,
        el("div", { class: "banner banner-error" }, err?.message || "Failed loading schema."),
      );
    });
}

// ---------------------------------------------------------------------------
// 4. Archive — Read-Only Snapshot Browser & Structural Diff
// ---------------------------------------------------------------------------
function mountArchiveView(container, { client, isCancelled }) {
  replaceChildrenSafe(container, el("div", { class: "empty-state" }, "Loading archive..."));

  client
    .archiveList()
    .then((res) => {
      if (isCancelled()) return;
      const items = Array.isArray(res?.items) ? res.items : [];
      if (!items.length) {
        replaceChildrenSafe(
          container,
          el("div", { class: "empty-state" }, "No archived snapshots found in archive/."),
        );
        return;
      }

      const listPane = el("div", { class: "rank-list" });
      const detailPane = el(
        "div",
        { class: "card" },
        el("h3", { class: "card-title" }, "Snapshot Preview"),
        el("p", { class: "muted-note" }, "Select an archived file to preview contents and compute a live structural diff."),
      );

      let selected = "";
      const renderItems = () => {
        replaceChildrenSafe(
          listPane,
          items.map((item) =>
            el(
              "button",
              {
                type: "button",
                class: "rank-item",
                "aria-pressed": String(selected === item.filename),
                onClick: () => openFile(item.filename),
              },
              el(
                "div",
                { class: "wrap-any" },
                el("div", { class: "mono" }, item.filename),
                el("div", { class: "muted-note" }, `${item.archived_at || "unknown"} · ${fmtBytes(item.size_bytes)}`),
              ),
              el("span", { class: "pill" }, item.kind || "snapshot"),
            ),
          ),
        );
      };

      const openFile = async (filename) => {
        selected = filename;
        renderItems();
        replaceChildrenSafe(
          detailPane,
          el("h3", { class: "card-title mono wrap-any" }, filename),
          el("p", { class: "muted-note" }, "Loading snapshot and computing diff..."),
        );
        try {
          const data = await client.archiveFile(filename, { diffWithLive: true });
          if (isCancelled()) return;
          const diff = data?.diff;
          const diffBlock =
            diff && typeof diff === "object"
              ? el(
                  "div",
                  { class: "panel-section" },
                  el("h4", { class: "panel-title" }, `Structural Diff vs Live "${diff.graph_id}"`),
                  el(
                    "div",
                    { class: "kpi-grid" },
                    el(
                      "div",
                      { class: "metric-box" },
                      el("div", { class: "metric-box-label" }, "Added Nodes"),
                      el("div", { class: "metric-box-val" }, String(diff.added_nodes?.length ?? 0)),
                    ),
                    el(
                      "div",
                      { class: "metric-box" },
                      el("div", { class: "metric-box-label" }, "Removed Nodes"),
                      el("div", { class: "metric-box-val" }, String(diff.removed_nodes?.length ?? 0)),
                    ),
                    el(
                      "div",
                      { class: "metric-box" },
                      el("div", { class: "metric-box-label" }, "Added Edges"),
                      el("div", { class: "metric-box-val" }, String(diff.added_edges?.length ?? 0)),
                    ),
                    el(
                      "div",
                      { class: "metric-box" },
                      el("div", { class: "metric-box-label" }, "Removed Edges"),
                      el("div", { class: "metric-box-val" }, String(diff.removed_edges?.length ?? 0)),
                    ),
                  ),
                )
              : null;

          replaceChildrenSafe(
            detailPane,
            el("h3", { class: "card-title mono wrap-any" }, data.filename || filename),
            el(
              "p",
              { class: "muted-note" },
              `${data.line_count ?? 0} line(s) · ${fmtBytes(data.size_bytes)}${data.truncated ? " · preview truncated" : ""}`,
            ),
            diffBlock,
            el("pre", { class: "code-block mono" }, data.preview || ""),
          );
        } catch (err) {
          if (isCancelled()) return;
          replaceChildrenSafe(
            detailPane,
            el("div", { class: "banner banner-error" }, err?.message || "Failed loading archive snapshot."),
          );
        }
      };

      renderItems();
      replaceChildrenSafe(
        container,
        el(
          "div",
          { class: "insights-grid" },
          el("div", { class: "card" }, el("h3", { class: "card-title" }, `Archive Snapshots (${items.length})`), listPane),
          detailPane,
        ),
      );
    })
    .catch((err) => {
      if (isCancelled()) return;
      replaceChildrenSafe(
        container,
        el("div", { class: "banner banner-error" }, err?.message || "Failed listing archive."),
      );
    });
}
