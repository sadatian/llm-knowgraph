// Secondary Views: Paginated/Sortable Table Explorer, Deltas & Live Scrubber, Hygiene Audit, Schema Explorer, Stem-Grouped Archive Diff

import { api } from "./api.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";
import { appState } from "./state.js";

const VIRTUAL_TABLE_MAX_ALL_ROWS = 5000;
const VIRTUAL_TABLE_CHUNK_SIZE = 500;

function defaultRecordColumns(rtype) {
  const typeCol = rtype === "edge" ? "edge_rel" : "node_type";
  return [
    {
      key: "record_id",
      label: "ID",
      sortKey: "record_id",
      width: "22%",
      className: "record-id",
      render: (it) => it.record_id ?? "",
    },
    {
      key: "type",
      label: "Type / Rel",
      sortKey: typeCol,
      width: "12%",
      render: (it) => it.node_type || it.edge_rel || it.record_type || "",
    },
    {
      key: "label",
      label: "Label",
      sortKey: "label",
      width: "23%",
      render: (it) => it.label || "",
    },
    {
      key: "status",
      label: "Status",
      sortKey: "status",
      width: "10%",
      render: (it) => el("span", { class: "pill" }, it.status || ""),
    },
    {
      key: "confidence",
      label: "Conf",
      sortKey: "confidence",
      width: "7%",
      render: (it) => it.confidence ?? "—",
    },
    {
      key: "delta_state",
      label: "Delta",
      sortKey: "delta_state",
      width: "10%",
      render: (it) => el("span", { class: "pill" }, it.delta_state || "base"),
    },
    {
      key: "origin",
      label: "Origin",
      sortKey: "origin_line",
      width: "16%",
      className: "muted-note",
      render: (it) => `${it.origin_file ?? ""}:${it.origin_line ?? ""}`,
    },
  ];
}

/**
 * Mount a zero-dependency virtualized table into `host`.
 * Only visible rows plus `overscan` above/below are rendered in `<tbody>`.
 */
export function mountVirtualizedTable(
  host,
  items = [],
  {
    columns = null,
    rowHeight = 34,
    overscan = 6,
    sortBy = "",
    sortDir = "asc",
    onSort = null,
    onSelectRow = null,
  } = {},
) {
  if (!host) return null;
  if (typeof host._vtableCleanup === "function") {
    host._vtableCleanup();
    host._vtableCleanup = null;
  }

  const rows = Array.isArray(items) ? items : [];
  const cols = Array.isArray(columns) && columns.length ? columns : defaultRecordColumns("node");
  const baseRowHeight = Math.max(18, Number(rowHeight) || 34);
  const coarseMql =
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(pointer: coarse)")
      : null;
  const resolveRowHeight = () =>
    coarseMql && coarseMql.matches ? Math.max(44, baseRowHeight) : baseRowHeight;
  let safeRowHeight = resolveRowHeight();
  const safeOverscan = Math.max(0, Number(overscan) || 6);
  const colCount = cols.length;

  host.classList.add("table-wrapper");
  if (!host.hasAttribute("tabindex")) host.setAttribute("tabindex", "0");
  if (!host.hasAttribute("role")) host.setAttribute("role", "region");
  if (!host.hasAttribute("aria-label")) host.setAttribute("aria-label", "Records table");
  host.style.setProperty("--vtable-row-height", `${safeRowHeight}px`);

  const arrow = (colKey) => (colKey && sortBy === colKey ? (sortDir === "asc" ? " ▲" : " ▼") : "");
  const ariaSortFor = (colKey) => {
    if (!colKey) return null;
    if (sortBy !== colKey) return "none";
    return sortDir === "asc" ? "ascending" : "descending";
  };

  const thead = el(
    "thead",
    null,
    el(
      "tr",
      { role: "row" },
      cols.map((col) => {
        const sortable = Boolean(col.sortKey && typeof onSort === "function");
        const attrs = {
          scope: "col",
          style: col.width ? `width:${col.width};` : undefined,
          dataset: col.sortKey ? { sort: col.sortKey } : undefined,
          "aria-sort": sortable ? ariaSortFor(col.sortKey) : null,
          tabindex: sortable ? "0" : null,
          class: sortable ? "vtable-sortable" : null,
        };
        const th = el("th", attrs, `${col.label ?? col.key ?? ""}${arrow(col.sortKey)}`);
        if (sortable) {
          th.addEventListener("click", () => onSort(col.sortKey));
          th.addEventListener("keydown", (evt) => {
            if (evt.key === "Enter" || evt.key === " ") {
              evt.preventDefault();
              onSort(col.sortKey);
            }
          });
        }
        return th;
      }),
    ),
  );

  const tbody = el("tbody", null);
  const table = el(
    "table",
    {
      class: "data-table vtable",
      role: "table",
      "aria-rowcount": String(rows.length + 1),
    },
    thead,
    tbody,
  );
  replaceChildrenSafe(host, table);

  let rafId = null;
  let lastStart = -1;
  let lastEnd = -1;
  let activeIndex = -1;
  let destroyed = false;

  const makeSpacerRow = (heightPx) =>
    el(
      "tr",
      { class: "vtable-spacer", "aria-hidden": "true" },
      el("td", {
        colspan: String(colCount),
        style: `height:${heightPx}px;`,
      }),
    );

  const makeDataRow = (item, idx) => {
    const cells = cols.map((col) => {
      const content =
        typeof col.render === "function" ? col.render(item, idx) : (item?.[col.key] ?? "");
      const titleText =
        typeof content === "string" || typeof content === "number" ? String(content) : undefined;
      return el(
        "td",
        { class: col.className || null, title: titleText },
        content,
      );
    });
    const tr = el(
      "tr",
      {
        class: "vtable-row",
        role: "row",
        "aria-rowindex": String(idx + 2),
        tabindex: "0",
        dataset: {
          idx: String(idx),
          id: item?.record_id ?? "",
          rtype: item?.record_type ?? "",
        },
        style: `height:${safeRowHeight}px;`,
      },
      cells,
    );
    tr.addEventListener("focus", () => {
      activeIndex = idx;
    });
    tr.addEventListener("click", () => {
      activeIndex = idx;
      if (typeof onSelectRow === "function") onSelectRow(item, idx);
    });
    tr.addEventListener("keydown", (evt) => {
      if (evt.key === "ArrowDown") {
        evt.preventDefault();
        focusRow(Math.min(rows.length - 1, idx + 1));
      } else if (evt.key === "ArrowUp") {
        evt.preventDefault();
        focusRow(Math.max(0, idx - 1));
      } else if (evt.key === "Enter") {
        evt.preventDefault();
        if (typeof onSelectRow === "function") onSelectRow(item, idx);
      }
    });
    return tr;
  };

  const renderWindow = ({ force = false } = {}) => {
    if (destroyed) return;
    if (rows.length === 0) {
      lastStart = 0;
      lastEnd = 0;
      replaceChildrenSafe(
        tbody,
        el(
          "tr",
          { class: "vtable-empty", role: "row" },
          el("td", { colspan: String(colCount), class: "muted-note" }, "No matching records."),
        ),
      );
      return;
    }

    const headerH = thead.offsetHeight || safeRowHeight;
    const viewH = Math.max(safeRowHeight, (host.clientHeight || 480) - headerH);
    const effectiveScrollTop = Math.max(0, host.scrollTop - headerH);
    const firstVisible = Math.floor(effectiveScrollTop / safeRowHeight);
    const visibleCount = Math.max(1, Math.ceil(viewH / safeRowHeight));

    const start = Math.max(0, firstVisible - safeOverscan);
    const end = Math.min(rows.length, firstVisible + visibleCount + safeOverscan);

    if (!force && start === lastStart && end === lastEnd) return;
    lastStart = start;
    lastEnd = end;

    const focusedRow =
      document.activeElement && tbody.contains(document.activeElement)
        ? document.activeElement.closest("tr[data-idx]")
        : null;
    const focusedIdx = focusedRow ? Number(focusedRow.dataset.idx) : activeIndex;
    const restoreFocus = Boolean(focusedRow);

    const fragRows = [];
    const topPad = start * safeRowHeight;
    const bottomPad = Math.max(0, (rows.length - end) * safeRowHeight);

    if (topPad > 0) fragRows.push(makeSpacerRow(topPad));
    for (let i = start; i < end; i++) {
      fragRows.push(makeDataRow(rows[i], i));
    }
    if (bottomPad > 0) fragRows.push(makeSpacerRow(bottomPad));

    replaceChildrenSafe(tbody, fragRows);

    if (restoreFocus && focusedIdx >= start && focusedIdx < end) {
      const nextEl = tbody.querySelector(`tr[data-idx="${focusedIdx}"]`);
      if (nextEl) nextEl.focus({ preventScroll: true });
    }
  };

  const focusRow = (targetIdx) => {
    if (rows.length === 0) return;
    const idx = Math.max(0, Math.min(rows.length - 1, targetIdx));
    activeIndex = idx;
    const headerH = thead.offsetHeight || safeRowHeight;
    const rowTop = headerH + idx * safeRowHeight;
    const rowBottom = rowTop + safeRowHeight;
    const viewTop = host.scrollTop + headerH;
    const viewBottom = host.scrollTop + (host.clientHeight || 480);

    if (rowTop < viewTop) {
      host.scrollTop = Math.max(0, idx * safeRowHeight);
    } else if (rowBottom > viewBottom) {
      host.scrollTop = Math.max(0, rowBottom - (host.clientHeight || 480));
    }
    renderWindow({ force: true });
    const targetEl = tbody.querySelector(`tr[data-idx="${idx}"]`);
    if (targetEl) targetEl.focus({ preventScroll: true });
  };

  const onScroll = () => {
    if (rafId !== null) return;
    rafId = requestAnimationFrame(() => {
      rafId = null;
      renderWindow();
    });
  };

  const syncRowHeight = () => {
    const next = resolveRowHeight();
    if (next !== safeRowHeight) {
      safeRowHeight = next;
      host.style.setProperty("--vtable-row-height", `${safeRowHeight}px`);
      renderWindow({ force: true });
      return true;
    }
    return false;
  };

  let resizeObserver = null;
  if (typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(() => {
      if (!destroyed && !syncRowHeight()) {
        renderWindow();
      }
    });
    resizeObserver.observe(host);
  }

  const onPointerChange = () => {
    if (!destroyed) syncRowHeight();
  };
  if (coarseMql) {
    if (typeof coarseMql.addEventListener === "function") {
      coarseMql.addEventListener("change", onPointerChange);
    } else if (typeof coarseMql.addListener === "function") {
      coarseMql.addListener(onPointerChange);
    }
  }

  host.addEventListener("scroll", onScroll, { passive: true });
  renderWindow({ force: true });

  const destroy = () => {
    if (destroyed) return;
    destroyed = true;
    host.removeEventListener("scroll", onScroll);
    if (coarseMql) {
      if (typeof coarseMql.removeEventListener === "function") {
        coarseMql.removeEventListener("change", onPointerChange);
      } else if (typeof coarseMql.removeListener === "function") {
        coarseMql.removeListener(onPointerChange);
      }
    }
    if (rafId !== null) {
      cancelAnimationFrame(rafId);
      rafId = null;
    }
    if (resizeObserver) {
      resizeObserver.disconnect();
      resizeObserver = null;
    }
    if (host._vtableCleanup === destroy) {
      host._vtableCleanup = null;
    }
  };

  host._vtableCleanup = destroy;
  return {
    destroy,
    refresh: () => renderWindow({ force: true }),
    scrollToIndex: focusRow,
  };
}

export async function renderTableView(container, slug, { onInspectRecord }) {
  if (!slug) {
    replaceChildrenSafe(
      container,
      el("div", { class: "empty-state" }, "Select a graph first to explore its records table."),
    );
    return;
  }
  const tblState = {
    offset: 0,
    limit: 100, // number | "all"
    sortBy: "record_id",
    sortDir: "asc",
    total: 0,
    reqSeq: 0,
  };

  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "view-toolbar" },
      el("strong", null, `Table Explorer: ${slug} (${appState.mode ?? ""})`),
      el(
        "select",
        { id: "tbl-rtype", class: "select-input-sm" },
        el("option", { value: "node" }, "Nodes"),
        el("option", { value: "edge" }, "Edges"),
        el("option", { value: "conflict" }, "Conflicts"),
      ),
      el(
        "select",
        { id: "tbl-status", class: "select-input-sm" },
        el("option", { value: "" }, "All statuses"),
        el("option", { value: "active" }, "active"),
        el("option", { value: "disputed" }, "disputed"),
        el("option", { value: "superseded" }, "superseded"),
        el("option", { value: "retracted" }, "retracted"),
        el("option", { value: "open" }, "open"),
        el("option", { value: "resolved" }, "resolved"),
      ),
      el(
        "select",
        { id: "tbl-delta", class: "select-input-sm" },
        el("option", { value: "" }, "All Δ states"),
        el("option", { value: "base" }, "base"),
        el("option", { value: "added" }, "added"),
        el("option", { value: "updated" }, "updated"),
        el("option", { value: "status_changed" }, "status_changed"),
      ),
      el("input", {
        id: "tbl-q",
        class: "text-input",
        style: "flex: 1 1 160px; min-width: 0; max-width: 260px;",
        placeholder: "Filter ID / label / JSON...",
      }),
      el(
        "select",
        { id: "tbl-limit", class: "select-input-sm" },
        el("option", { value: "50" }, "50 / page"),
        el("option", { value: "100", selected: true }, "100 / page"),
        el("option", { value: "250" }, "250 / page"),
        el("option", { value: "500" }, "500 / page"),
        el("option", { value: "all" }, "All (virtualized)"),
      ),
      el(
        "div",
        { class: "btn-row" },
        el("button", { class: "btn btn-xs", id: "tbl-prev", disabled: true }, "Prev"),
        el("span", { id: "tbl-count", class: "muted-note" }),
        el("button", { class: "btn btn-xs", id: "tbl-next", disabled: true }, "Next"),
      ),
    ),
    el("div", {
      id: "tbl-host",
      class: "table-wrapper",
      tabindex: "0",
      role: "region",
      "aria-label": "Records table",
    }),
  );

  const loadRows = async () => {
    const seq = ++tblState.reqSeq;
    const rtype = document.getElementById("tbl-rtype").value;
    const status = document.getElementById("tbl-status").value;
    const delta_state = document.getElementById("tbl-delta").value;
    const q = document.getElementById("tbl-q").value;
    const host = document.getElementById("tbl-host");
    const countEl = document.getElementById("tbl-count");
    const prevBtn = document.getElementById("tbl-prev");
    const nextBtn = document.getElementById("tbl-next");

    let items = [];
    let total = 0;

    if (tblState.limit === "all") {
      prevBtn.disabled = true;
      nextBtn.disabled = true;
      let offset = 0;
      while (items.length < VIRTUAL_TABLE_MAX_ALL_ROWS) {
        const res = await api.records(slug, {
          mode: appState.mode,
          record_type: rtype,
          status: status || undefined,
          delta_state: delta_state || undefined,
          q,
          sort_by: tblState.sortBy,
          sort_dir: tblState.sortDir,
          offset,
          limit: Math.min(VIRTUAL_TABLE_CHUNK_SIZE, VIRTUAL_TABLE_MAX_ALL_ROWS - items.length),
          include_record: false,
        });
        if (seq !== tblState.reqSeq) return;
        const batch = Array.isArray(res?.items) ? res.items : [];
        total = Number(res?.total) || batch.length;
        items.push(...batch);
        offset += batch.length;
        if (batch.length === 0 || items.length >= total) break;
      }
      tblState.total = total;
      const startIdx = items.length === 0 ? 0 : 1;
      const capNote = total > VIRTUAL_TABLE_MAX_ALL_ROWS ? ` (capped at ${VIRTUAL_TABLE_MAX_ALL_ROWS.toLocaleString()})` : "";
      countEl.textContent = `${startIdx}–${items.length} of ${total}${capNote} (virtualized)`;
    } else {
      const pageLimit = Number(tblState.limit) || 100;
      const res = await api.records(slug, {
        mode: appState.mode,
        record_type: rtype,
        status: status || undefined,
        delta_state: delta_state || undefined,
        q,
        sort_by: tblState.sortBy,
        sort_dir: tblState.sortDir,
        offset: tblState.offset,
        limit: pageLimit,
        include_record: false,
      });
      if (seq !== tblState.reqSeq) return;
      items = Array.isArray(res?.items) ? res.items : [];
      total = Number(res?.total) || 0;
      tblState.total = total;
      const startIdx = total === 0 ? 0 : tblState.offset + 1;
      const endIdx = Math.min(tblState.offset + items.length, total);
      countEl.textContent = `${startIdx}–${endIdx} of ${total}`;
      prevBtn.disabled = tblState.offset <= 0;
      nextBtn.disabled = tblState.offset + pageLimit >= total;
    }

    if (host) host.scrollTop = 0;
    mountVirtualizedTable(host, items, {
      columns: defaultRecordColumns(rtype),
      rowHeight: 34,
      overscan: 6,
      sortBy: tblState.sortBy,
      sortDir: tblState.sortDir,
      onSort: (col) => {
        if (tblState.sortBy === col) {
          tblState.sortDir = tblState.sortDir === "asc" ? "desc" : "asc";
        } else {
          tblState.sortBy = col;
          tblState.sortDir = "asc";
        }
        tblState.offset = 0;
        loadRows();
      },
      onSelectRow: (it) => {
        onInspectRecord(slug, it.record_id, it.record_type, { label: it.record_id });
      },
    });
  };

  let tblFilterTimer = null;
  document.getElementById("tbl-rtype").addEventListener("change", () => {
    tblState.offset = 0;
    if (tblState.sortBy === "node_type" || tblState.sortBy === "edge_rel") {
      tblState.sortBy = "record_id";
    }
    loadRows();
  });
  document.getElementById("tbl-status").addEventListener("change", () => {
    tblState.offset = 0;
    loadRows();
  });
  document.getElementById("tbl-delta").addEventListener("change", () => {
    tblState.offset = 0;
    loadRows();
  });
  document.getElementById("tbl-q").addEventListener("input", () => {
    tblState.offset = 0;
    clearTimeout(tblFilterTimer);
    tblFilterTimer = setTimeout(loadRows, 150);
  });
  document.getElementById("tbl-limit").addEventListener("change", (e) => {
    tblState.limit = e.target.value === "all" ? "all" : Number(e.target.value) || 100;
    tblState.offset = 0;
    loadRows();
  });
  document.getElementById("tbl-prev").addEventListener("click", () => {
    if (tblState.limit === "all") return;
    tblState.offset = Math.max(0, tblState.offset - tblState.limit);
    loadRows();
  });
  document.getElementById("tbl-next").addEventListener("click", () => {
    if (tblState.limit === "all") return;
    if (tblState.offset + tblState.limit < tblState.total) {
      tblState.offset += tblState.limit;
      loadRows();
    }
  });

  await loadRows();
}

export async function renderDeltasView(container, slug, { onOpenReplay }) {
  if (!slug) {
    replaceChildrenSafe(
      container,
      el(
        "div",
        { class: "empty-state" },
        "Select a graph first to inspect its deltas & replay timeline.",
      ),
    );
    return;
  }
  const data = await api.deltas(slug);
  const deltas = data.deltas || [];

  const deltaCards = deltas.length
    ? deltas.map((d) =>
        el(
          "div",
          { class: "meta-card" },
          el(
            "div",
            { class: "btn-row", style: "justify-content:space-between;" },
            el("span", { class: "pill pill-info" }, `#${d.delta_seq}`),
            el(
              "span",
              { class: "muted-note" },
              `${d.meta?.created_at || ""} · actor:${d.meta?.actor || ""}`,
            ),
          ),
          el("div", { class: "record-id" }, d.filename ?? ""),
          el("div", null, d.meta?.summary || ""),
          el("div", { class: "muted-note" }, `${(d.ops || []).length} ops`),
          el(
            "div",
            { style: "max-height: min(220px, 38dvh); overflow-y: auto;" },
            (d.ops || []).map((o) =>
              el(
                "div",
                { style: "border-top: 1px solid var(--border); padding: 4px 0; font-size: 11px;" },
                el("span", { class: "pill" }, o.op ?? ""),
                " ",
                el(
                  "span",
                  {
                    class: `pill pill-${
                      o.outcome === "applied"
                        ? "ok"
                        : o.outcome === "collision"
                          ? "fail"
                          : "warn"
                    }`,
                  },
                  o.outcome ?? "",
                ),
                " ",
                el("span", { class: "record-id" }, o.target_id ?? ""),
                el("div", { class: "muted-note" }, o.reason ?? ""),
              ),
            ),
          ),
        ),
      )
    : [el("div", { class: "empty-state" }, `No uncompacted deltas for ${slug}.`)];

  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "view-toolbar" },
      el("strong", null, `Delta Timeline & Scrubber: ${slug}`),
      el("span", { class: "pill pill-info" }, `${deltas.length} uncompacted delta(s)`),
    ),
    el(
      "div",
      { class: "meta-card", style: "margin-bottom:12px;" },
      el(
        "div",
        { class: "section-title" },
        `Time-Travel Scrubber (0 = Canonical Base .. ${deltas.length} = Live Folded)`,
      ),
      el(
        "div",
        { class: "btn-row", style: "align-items:center;" },
        el("input", {
          type: "range",
          id: "delta-scrubber",
          min: "0",
          max: String(deltas.length),
          value: String(deltas.length),
          style: "min-width: 140px; flex: 1 1 180px;",
        }),
        el(
          "span",
          { id: "scrubber-val", class: "pill pill-info" },
          `Step ${deltas.length} / ${deltas.length}`,
        ),
        el(
          "button",
          { class: "btn btn-primary btn-xs", id: "btn-apply-replay" },
          "Render Snapshot on Canvas",
        ),
      ),
      el(
        "div",
        { id: "scrubber-preview", class: "muted-note" },
        "Move slider to preview historical counts from the in-memory compiled store (zero storage reads).",
      ),
    ),
    el("div", { class: "card-grid" }, deltaCards),
  );

  const slider = document.getElementById("delta-scrubber");
  const valEl = document.getElementById("scrubber-val");
  const prevEl = document.getElementById("scrubber-preview");
  let lastSnapshot = null;
  let debounceTimer = null;

  const fetchPreview = async (k) => {
    try {
      const snap = await api.replay(slug, k);
      lastSnapshot = snap;
      prevEl.textContent = `Snapshot @ delta ${k}/${deltas.length}: ${snap.meta.node_count} nodes · ${snap.meta.edge_count} edges · ${snap.meta.conflict_count} conflicts`;
      return snap;
    } catch (err) {
      prevEl.textContent = `Replay error: ${err.message}`;
      return null;
    }
  };

  slider?.addEventListener("input", () => {
    const k = Number(slider.value);
    valEl.textContent = `Step ${k} / ${deltas.length}`;
    if (debounceTimer) clearTimeout(debounceTimer);
    debounceTimer = setTimeout(() => fetchPreview(k), 120);
  });

  document.getElementById("btn-apply-replay")?.addEventListener("click", async () => {
    const k = Number(slider.value);
    const snap =
      lastSnapshot && lastSnapshot.up_to_delta === k ? lastSnapshot : await fetchPreview(k);
    if (snap && onOpenReplay) onOpenReplay(snap);
  });
}

export async function renderAuditView(container, { onFocusFinding }) {
  const report = await api.audit(null, appState.mode);
  const findings = report.findings || [];

  const statusPillClass =
    report.overall_status === "fail"
      ? "fail"
      : report.overall_status === "warn"
        ? "warn"
        : "ok";

  const findingRows = findings.length
    ? findings.map((f, idx) =>
        el(
          "tr",
          { dataset: { idx: String(idx) } },
          el(
            "td",
            null,
            el(
              "span",
              {
                class: `pill pill-${
                  f.severity === "fail" ? "fail" : f.severity === "warn" ? "warn" : "info"
                }`,
              },
              f.severity ?? "",
            ),
          ),
          el("td", { class: "record-id" }, f.code ?? ""),
          el("td", null, f.graph_id ?? ""),
          el("td", { class: "record-id" }, f.target_id || "—"),
          el(
            "td",
            { class: "muted-note" },
            f.origin_file ? `${f.origin_file}:${f.origin_line || ""}` : "—",
          ),
          el("td", null, f.message ?? ""),
        ),
      )
    : [
        el(
          "tr",
          null,
          el(
            "td",
            { colspan: "6", class: "pill-ok" },
            "All hygiene checks passed with 0 findings!",
          ),
        ),
      ];

  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "view-toolbar" },
      el("strong", null, `Section 7 Hygiene Audit (${report.mode ?? ""})`),
      el("span", { class: `pill pill-${statusPillClass}` }, `Status: ${report.overall_status ?? ""}`),
      el("span", { class: "pill pill-fail" }, `Fail: ${report.fail_count}`),
      el("span", { class: "pill pill-warn" }, `Warn: ${report.warn_count}`),
      el("span", { class: "pill pill-info" }, `Info: ${report.info_count}`),
    ),
    el(
      "div",
      {
        className: "table-wrapper",
        role: "region",
        tabindex: "0",
        "aria-label": "Audit findings table",
      },
      el(
        "table",
        { class: "data-table" },
        el(
          "thead",
          null,
          el(
            "tr",
            null,
            el("th", null, "Severity"),
            el("th", null, "Code"),
            el("th", null, "Graph"),
            el("th", null, "Target"),
            el("th", null, "Origin"),
            el("th", null, "Message"),
          ),
        ),
        el("tbody", null, findingRows),
      ),
    ),
  );

  container.querySelectorAll("tbody tr[data-idx]").forEach((tr) => {
    tr.addEventListener("click", () => {
      const f = findings[Number(tr.dataset.idx)];
      if (f && f.graph_id && f.graph_id !== "__repo__" && onFocusFinding) {
        onFocusFinding(f);
      }
    });
  });
}

export function renderSchemaView(container, schemaCompiled) {
  const raw = schemaCompiled?.raw || {};
  const nodeTypes = Object.entries(raw.node_types || {});
  const edgeTypes = Object.entries(raw.edge_types || {});
  const edgeDir = raw.edge_directionality || {};
  const caps = raw.text_style_policy?.char_caps || {};
  const foldRules = Object.entries(raw.delta_fold_semantics || raw.delta_ops || {});

  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "view-toolbar" },
      el("strong", null, `Schema Explorer — v${raw.schema_version || "1.1.1"}`),
      el("span", { class: "pill pill-info" }, `Policy: ${raw.compatibility_policy || "additive_only"}`),
    ),
    el(
      "div",
      { class: "card-grid", style: "margin-bottom:12px;" },
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, `Node Types (${nodeTypes.length})`),
        el(
          "div",
          { className: "kv-table-wrap" },
          el(
            "table",
            { class: "kv-table" },
            nodeTypes.map(([k, v]) => el("tr", null, el("td", null, k), el("td", null, v ?? ""))),
          ),
        ),
      ),
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, `Edge Types & Directionality (${edgeTypes.length})`),
        el(
          "div",
          { className: "kv-table-wrap" },
          el(
            "table",
            { class: "kv-table" },
            edgeTypes.map(([k, v]) =>
              el(
                "tr",
                null,
                el("td", null, `${k} `, el("span", { class: "pill" }, edgeDir[k]?.dir || "")),
                el(
                  "td",
                  null,
                  v ?? "",
                  edgeDir[k]?.pattern ? el("div", { class: "muted-note" }, edgeDir[k].pattern) : null,
                ),
              ),
            ),
          ),
        ),
      ),
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, "Char Caps & Partition Limits"),
        el(
          "div",
          { className: "kv-table-wrap" },
          el(
            "table",
            { class: "kv-table" },
            Object.entries(caps).map(([k, v]) =>
              el("tr", null, el("td", null, k), el("td", null, `${v ?? ""} chars`)),
            ),
            Object.entries(raw.partition_limits || {}).map(([k, v]) =>
              el("tr", null, el("td", null, k), el("td", null, v ?? "")),
            ),
          ),
        ),
      ),
      foldRules.length
        ? el(
            "div",
            { class: "meta-card" },
            el("div", { class: "section-title" }, `Delta Fold Rules (${foldRules.length})`),
            el(
              "div",
              { className: "kv-table-wrap" },
              el(
                "table",
                { class: "kv-table" },
                foldRules.map(([k, v]) =>
                  el(
                    "tr",
                    null,
                    el("td", null, k),
                    el("td", null, typeof v === "string" ? v : JSON.stringify(v)),
                  ),
                ),
              ),
            ),
          )
        : null,
    ),
    el(
      "div",
      { class: "meta-card" },
      el("div", { class: "section-title" }, "Raw schema.json"),
      el("pre", { class: "code-block" }, JSON.stringify(raw, null, 2)),
    ),
  );
}

function renderDiffIdList(label, ids, pillClass) {
  if (!Array.isArray(ids) || ids.length === 0) return null;
  const idText = `${ids
    .slice(0, 40)
    .map((id) => String(id ?? ""))
    .join(", ")}${ids.length > 40 ? ` … (+${ids.length - 40} more)` : ""}`;
  return el(
    "div",
    { style: "margin:4px 0;" },
    el("span", { class: `pill ${pillClass}` }, `${label} (${ids.length})`),
    el(
      "div",
      {
        class: "muted-note",
        style: "font-family:monospace; font-size:11px; margin-top:2px; word-break:break-all;",
      },
      idText,
    ),
  );
}

export async function renderArchiveView(container) {
  const data = await api.archiveList();
  const grouped = data.grouped || {};
  const stems = Object.keys(grouped).sort();

  const stemCards = stems.length
    ? stems.map((stem) =>
        el(
          "div",
          { class: "meta-card" },
          el("div", { class: "section-title" }, `${stem} (${grouped[stem].length})`),
          el(
            "div",
            {
              className: "table-wrapper",
              role: "region",
              tabindex: "0",
              "aria-label": `Archive files for ${stem}`,
            },
            el(
              "table",
              { class: "data-table" },
              el(
                "thead",
                null,
                el(
                  "tr",
                  null,
                  el("th", null, "Filename"),
                  el("th", null, "Kind"),
                  el("th", null, "Size"),
                  el("th", null, "Archived At"),
                ),
              ),
              el(
                "tbody",
                null,
                grouped[stem].map((it) =>
                  el(
                    "tr",
                    { dataset: { file: it.filename ?? "" } },
                    el("td", { class: "record-id" }, it.filename ?? ""),
                    el("td", null, el("span", { class: "pill" }, it.artifact_kind ?? "")),
                    el("td", null, `${Number(it.size_bytes).toLocaleString()} B`),
                    el("td", { class: "muted-note" }, it.archived_at || "—"),
                  ),
                ),
              ),
            ),
          ),
        ),
      )
    : [el("div", { class: "empty-state" }, "No archived files found.")];

  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "view-toolbar" },
      el("strong", null, "Archive Browser"),
      el(
        "span",
        { class: "pill pill-info" },
        `${data.total || 0} archived file(s) across ${stems.length} stem(s)`,
      ),
    ),
    el(
      "div",
      { class: "studio-grid" },
      el("div", { style: "display:flex; flex-direction:column; gap:10px; min-width:0;" }, stemCards),
      el(
        "div",
        { class: "meta-card", id: "archive-detail-pane" },
        el(
          "div",
          { class: "empty-state" },
          "Click an archived snapshot to lazily load its content and inspect structural diff IDs vs. live graph.",
        ),
      ),
    ),
  );

  container.querySelectorAll("tbody tr[data-file]").forEach((tr) => {
    tr.addEventListener("click", async () => {
      const fname = tr.dataset.file;
      const pane = document.getElementById("archive-detail-pane");
      replaceChildrenSafe(pane, el("div", { class: "muted-note" }, `Loading ${fname ?? ""}...`));
      try {
        const res = await api.archiveFile(fname, true);
        const diffNodes = res.diff
          ? [
              el(
                "div",
                { class: "btn-row", style: "margin:6px 0;" },
                el("span", { class: "pill pill-ok" }, `+${res.diff.added_nodes.length} nodes`),
                el("span", { class: "pill pill-fail" }, `-${res.diff.removed_nodes.length} nodes`),
                el("span", { class: "pill pill-ok" }, `+${res.diff.added_edges.length} edges`),
                el("span", { class: "pill pill-fail" }, `-${res.diff.removed_edges.length} edges`),
              ),
              renderDiffIdList("Added Nodes", res.diff.added_nodes, "pill-ok"),
              renderDiffIdList("Removed Nodes", res.diff.removed_nodes, "pill-fail"),
              renderDiffIdList("Added Edges", res.diff.added_edges, "pill-ok"),
              renderDiffIdList("Removed Edges", res.diff.removed_edges, "pill-fail"),
            ]
          : [
              el(
                "div",
                { class: "muted-note" },
                "No live graph structural diff applicable for this artifact kind.",
              ),
            ];
        replaceChildrenSafe(
          pane,
          el("div", { class: "record-id" }, res.filename ?? ""),
          el(
            "div",
            { class: "muted-note" },
            `${res.size_bytes.toLocaleString()} bytes · ${res.line_count} lines`,
          ),
          diffNodes,
          el("pre", { class: "code-block" }, res.preview ?? ""),
        );
      } catch (err) {
        replaceChildrenSafe(pane, el("div", { class: "pill pill-fail" }, err.message ?? ""));
      }
    });
  });
}
