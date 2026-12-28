// Secondary Views: Paginated/Sortable Table Explorer, Deltas & Live Scrubber, Hygiene Audit, Schema Explorer, Stem-Grouped Archive Diff

import { api } from "./api.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";
import { appState } from "./state.js";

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
    limit: 100,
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
        style: "max-width:220px;",
        placeholder: "Filter ID / label / JSON...",
      }),
      el(
        "select",
        { id: "tbl-limit", class: "select-input-sm" },
        el("option", { value: "50" }, "50 / page"),
        el("option", { value: "100", selected: true }, "100 / page"),
        el("option", { value: "250" }, "250 / page"),
      ),
      el(
        "div",
        { class: "btn-row" },
        el("button", { class: "btn btn-xs", id: "tbl-prev", disabled: true }, "Prev"),
        el("span", { id: "tbl-count", class: "muted-note" }),
        el("button", { class: "btn btn-xs", id: "tbl-next", disabled: true }, "Next"),
      ),
    ),
    el("div", { id: "tbl-host", style: "max-height:calc(100vh - 150px); overflow-y:auto;" }),
  );

  const loadRows = async () => {
    const seq = ++tblState.reqSeq;
    const rtype = document.getElementById("tbl-rtype").value;
    const status = document.getElementById("tbl-status").value;
    const delta_state = document.getElementById("tbl-delta").value;
    const q = document.getElementById("tbl-q").value;
    const res = await api.records(slug, {
      mode: appState.mode,
      record_type: rtype,
      status: status || undefined,
      delta_state: delta_state || undefined,
      q,
      sort_by: tblState.sortBy,
      sort_dir: tblState.sortDir,
      offset: tblState.offset,
      limit: tblState.limit,
      include_record: false,
    });
    if (seq !== tblState.reqSeq) return;
    tblState.total = res.total || 0;
    const startIdx = tblState.total === 0 ? 0 : tblState.offset + 1;
    const endIdx = Math.min(tblState.offset + res.items.length, tblState.total);
    document.getElementById("tbl-count").textContent = `${startIdx}–${endIdx} of ${tblState.total}`;
    document.getElementById("tbl-prev").disabled = tblState.offset <= 0;
    document.getElementById("tbl-next").disabled = tblState.offset + tblState.limit >= tblState.total;

    const arrow = (col) =>
      tblState.sortBy === col ? (tblState.sortDir === "asc" ? " ▲" : " ▼") : "";

    const typeCol = rtype === "edge" ? "edge_rel" : "node_type";
    const rows = res.items.map((it) =>
      el(
        "tr",
        { dataset: { id: it.record_id ?? "", rtype: it.record_type ?? "" } },
        el("td", { class: "record-id" }, it.record_id ?? ""),
        el("td", null, it.node_type || it.edge_rel || it.record_type || ""),
        el("td", null, it.label || ""),
        el("td", null, el("span", { class: "pill" }, it.status || "")),
        el("td", null, it.confidence ?? "—"),
        el("td", null, el("span", { class: "pill" }, it.delta_state || "base")),
        el("td", { class: "muted-note" }, `${it.origin_file ?? ""}:${it.origin_line ?? ""}`),
      ),
    );

    const tbodyChildren = rows.length
      ? rows
      : [
          el(
            "tr",
            null,
            el("td", { colspan: "7", class: "muted-note" }, "No matching records."),
          ),
        ];

    replaceChildrenSafe(
      document.getElementById("tbl-host"),
      el(
        "table",
        { class: "data-table" },
        el(
          "thead",
          null,
          el(
            "tr",
            null,
            el(
              "th",
              { dataset: { sort: "record_id" }, style: "cursor:pointer;" },
              `ID${arrow("record_id")}`,
            ),
            el(
              "th",
              { dataset: { sort: typeCol }, style: "cursor:pointer;" },
              `Type / Rel${arrow(typeCol)}`,
            ),
            el(
              "th",
              { dataset: { sort: "label" }, style: "cursor:pointer;" },
              `Label${arrow("label")}`,
            ),
            el(
              "th",
              { dataset: { sort: "status" }, style: "cursor:pointer;" },
              `Status${arrow("status")}`,
            ),
            el(
              "th",
              { dataset: { sort: "confidence" }, style: "cursor:pointer;" },
              `Conf${arrow("confidence")}`,
            ),
            el(
              "th",
              { dataset: { sort: "delta_state" }, style: "cursor:pointer;" },
              `Delta${arrow("delta_state")}`,
            ),
            el(
              "th",
              { dataset: { sort: "origin_line" }, style: "cursor:pointer;" },
              `Origin${arrow("origin_line")}`,
            ),
          ),
        ),
        el("tbody", null, tbodyChildren),
      ),
    );

    document.querySelectorAll("#tbl-host thead th[data-sort]").forEach((th) => {
      th.addEventListener("click", () => {
        const col = th.dataset.sort;
        if (tblState.sortBy === col) {
          tblState.sortDir = tblState.sortDir === "asc" ? "desc" : "asc";
        } else {
          tblState.sortBy = col;
          tblState.sortDir = "asc";
        }
        tblState.offset = 0;
        loadRows();
      });
    });

    document.querySelectorAll("#tbl-host tbody tr[data-id]").forEach((tr) => {
      tr.addEventListener("click", () => {
        onInspectRecord(slug, tr.dataset.id, tr.dataset.rtype, { label: tr.dataset.id });
      });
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
    tblState.limit = Number(e.target.value) || 100;
    tblState.offset = 0;
    loadRows();
  });
  document.getElementById("tbl-prev").addEventListener("click", () => {
    tblState.offset = Math.max(0, tblState.offset - tblState.limit);
    loadRows();
  });
  document.getElementById("tbl-next").addEventListener("click", () => {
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
            { style: "max-height:220px; overflow-y:auto;" },
            (d.ops || []).map((o) =>
              el(
                "div",
                { style: "border-top:1px solid #2c3a4f; padding:4px 0; font-size:11px;" },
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
          style: "flex:1;",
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
        "Move slider to preview historical counts from SQLite cache (zero storage reads).",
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
          "table",
          { class: "kv-table" },
          nodeTypes.map(([k, v]) => el("tr", null, el("td", null, k), el("td", null, v ?? ""))),
        ),
      ),
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, `Edge Types & Directionality (${edgeTypes.length})`),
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
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, "Char Caps & Partition Limits"),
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
      foldRules.length
        ? el(
            "div",
            { class: "meta-card" },
            el("div", { class: "section-title" }, `Delta Fold Rules (${foldRules.length})`),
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
      el("div", { style: "display:flex; flex-direction:column; gap:10px;" }, stemCards),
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
