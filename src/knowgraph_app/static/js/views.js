// Secondary Views: Paginated/Sortable Table Explorer, Deltas & Live Scrubber, Hygiene Audit, Schema Explorer, Stem-Grouped Archive Diff

import { api } from "./api.js";
import { appState } from "./state.js";

function esc(s) {
  return String(s ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

export async function renderTableView(container, slug, { onInspectRecord }) {
  if (!slug) {
    container.innerHTML = `<div class="empty-state">Select a graph first to explore its records table.</div>`;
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

  container.innerHTML = `
    <div class="view-toolbar">
      <strong>Table Explorer: ${esc(slug)} (${esc(appState.mode)})</strong>
      <select id="tbl-rtype" class="select-input-sm">
        <option value="node">Nodes</option>
        <option value="edge">Edges</option>
        <option value="conflict">Conflicts</option>
      </select>
      <select id="tbl-status" class="select-input-sm">
        <option value="">All statuses</option>
        <option value="active">active</option>
        <option value="disputed">disputed</option>
        <option value="superseded">superseded</option>
        <option value="retracted">retracted</option>
        <option value="open">open</option>
        <option value="resolved">resolved</option>
      </select>
      <select id="tbl-delta" class="select-input-sm">
        <option value="">All Δ states</option>
        <option value="base">base</option>
        <option value="added">added</option>
        <option value="updated">updated</option>
        <option value="status_changed">status_changed</option>
      </select>
      <input id="tbl-q" class="text-input" style="max-width:220px;" placeholder="Filter ID / label / JSON..." />
      <select id="tbl-limit" class="select-input-sm">
        <option value="50">50 / page</option>
        <option value="100" selected>100 / page</option>
        <option value="250">250 / page</option>
      </select>
      <div class="btn-row">
        <button class="btn btn-xs" id="tbl-prev" disabled>Prev</button>
        <span id="tbl-count" class="muted-note"></span>
        <button class="btn btn-xs" id="tbl-next" disabled>Next</button>
      </div>
    </div>
    <div id="tbl-host" style="max-height:calc(100vh - 150px); overflow-y:auto;"></div>
  `;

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

    const rows = res.items
      .map(
        (it) => `<tr data-id="${esc(it.record_id)}" data-rtype="${esc(it.record_type)}">
          <td class="record-id">${esc(it.record_id)}</td>
          <td>${esc(it.node_type || it.edge_rel || it.record_type)}</td>
          <td>${esc(it.label || "")}</td>
          <td><span class="pill">${esc(it.status || "")}</span></td>
          <td>${it.confidence ?? "—"}</td>
          <td><span class="pill">${esc(it.delta_state || "base")}</span></td>
          <td class="muted-note">${esc(it.origin_file)}:${esc(it.origin_line)}</td>
        </tr>`
      )
      .join("");

    document.getElementById("tbl-host").innerHTML = `
      <table class="data-table">
        <thead>
          <tr>
            <th data-sort="record_id" style="cursor:pointer;">ID${arrow("record_id")}</th>
            <th data-sort="${rtype === "edge" ? "edge_rel" : "node_type"}" style="cursor:pointer;">Type / Rel${arrow(rtype === "edge" ? "edge_rel" : "node_type")}</th>
            <th data-sort="label" style="cursor:pointer;">Label${arrow("label")}</th>
            <th data-sort="status" style="cursor:pointer;">Status${arrow("status")}</th>
            <th data-sort="confidence" style="cursor:pointer;">Conf${arrow("confidence")}</th>
            <th data-sort="delta_state" style="cursor:pointer;">Delta${arrow("delta_state")}</th>
            <th data-sort="origin_line" style="cursor:pointer;">Origin${arrow("origin_line")}</th>
          </tr>
        </thead>
        <tbody>${rows || `<tr><td colspan="7" class="muted-note">No matching records.</td></tr>`}</tbody>
      </table>
    `;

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
    container.innerHTML = `<div class="empty-state">Select a graph first to inspect its deltas &amp; replay timeline.</div>`;
    return;
  }
  const data = await api.deltas(slug);
  const deltas = data.deltas || [];
  container.innerHTML = `
    <div class="view-toolbar">
      <strong>Delta Timeline &amp; Scrubber: ${esc(slug)}</strong>
      <span class="pill pill-info">${deltas.length} uncompacted delta(s)</span>
    </div>
    <div class="meta-card" style="margin-bottom:12px;">
      <div class="section-title">Time-Travel Scrubber (0 = Canonical Base .. ${deltas.length} = Live Folded)</div>
      <div class="btn-row" style="align-items:center;">
        <input type="range" id="delta-scrubber" min="0" max="${deltas.length}" value="${deltas.length}" style="flex:1;" />
        <span id="scrubber-val" class="pill pill-info">Step ${deltas.length} / ${deltas.length}</span>
        <button class="btn btn-primary btn-xs" id="btn-apply-replay">Render Snapshot on Canvas</button>
      </div>
      <div id="scrubber-preview" class="muted-note">Move slider to preview historical counts from SQLite cache (zero storage reads).</div>
    </div>
    <div class="card-grid">
      ${
        deltas
          .map(
            (d) => `<div class="meta-card">
              <div class="btn-row" style="justify-content:space-between;">
                <span class="pill pill-info">#${d.delta_seq}</span>
                <span class="muted-note">${esc(d.meta?.created_at || "")} · actor:${esc(d.meta?.actor || "")}</span>
              </div>
              <div class="record-id">${esc(d.filename)}</div>
              <div>${esc(d.meta?.summary || "")}</div>
              <div class="muted-note">${(d.ops || []).length} ops</div>
              <div style="max-height:220px; overflow-y:auto;">
                ${(d.ops || [])
                  .map(
                    (o) => `<div style="border-top:1px solid #2c3a4f; padding:4px 0; font-size:11px;">
                      <span class="pill">${esc(o.op)}</span>
                      <span class="pill pill-${o.outcome === "applied" ? "ok" : o.outcome === "collision" ? "fail" : "warn"}">${esc(o.outcome)}</span>
                      <span class="record-id">${esc(o.target_id)}</span>
                      <div class="muted-note">${esc(o.reason)}</div>
                    </div>`
                  )
                  .join("")}
              </div>
            </div>`
          )
          .join("") || `<div class="empty-state">No uncompacted deltas for ${esc(slug)}.</div>`
      }
    </div>
  `;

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
  container.innerHTML = `
    <div class="view-toolbar">
      <strong>Section 7 Hygiene Audit (${esc(report.mode)})</strong>
      <span class="pill pill-${report.overall_status === "fail" ? "fail" : report.overall_status === "warn" ? "warn" : "ok"}">
        Status: ${esc(report.overall_status)}
      </span>
      <span class="pill pill-fail">Fail: ${report.fail_count}</span>
      <span class="pill pill-warn">Warn: ${report.warn_count}</span>
      <span class="pill pill-info">Info: ${report.info_count}</span>
    </div>
    <table class="data-table">
      <thead><tr><th>Severity</th><th>Code</th><th>Graph</th><th>Target</th><th>Origin</th><th>Message</th></tr></thead>
      <tbody>
        ${
          findings
            .map(
              (f, idx) => `<tr data-idx="${idx}">
                <td><span class="pill pill-${f.severity === "fail" ? "fail" : f.severity === "warn" ? "warn" : "info"}">${esc(f.severity)}</span></td>
                <td class="record-id">${esc(f.code)}</td>
                <td>${esc(f.graph_id)}</td>
                <td class="record-id">${esc(f.target_id || "—")}</td>
                <td class="muted-note">${f.origin_file ? `${esc(f.origin_file)}:${esc(f.origin_line || "")}` : "—"}</td>
                <td>${esc(f.message)}</td>
              </tr>`
            )
            .join("") || `<tr><td colspan="6" class="pill-ok">All hygiene checks passed with 0 findings!</td></tr>`
        }
      </tbody>
    </table>
  `;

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

  container.innerHTML = `
    <div class="view-toolbar">
      <strong>Schema Explorer — v${esc(raw.schema_version || "1.1.1")}</strong>
      <span class="pill pill-info">Policy: ${esc(raw.compatibility_policy || "additive_only")}</span>
    </div>
    <div class="card-grid" style="margin-bottom:12px;">
      <div class="meta-card">
        <div class="section-title">Node Types (${nodeTypes.length})</div>
        <table class="kv-table">
          ${nodeTypes.map(([k, v]) => `<tr><td>${esc(k)}</td><td>${esc(v)}</td></tr>`).join("")}
        </table>
      </div>
      <div class="meta-card">
        <div class="section-title">Edge Types &amp; Directionality (${edgeTypes.length})</div>
        <table class="kv-table">
          ${edgeTypes
            .map(
              ([k, v]) =>
                `<tr><td>${esc(k)} <span class="pill">${esc(edgeDir[k]?.dir || "")}</span></td><td>${esc(v)}${edgeDir[k]?.pattern ? `<div class="muted-note">${esc(edgeDir[k].pattern)}</div>` : ""}</td></tr>`
            )
            .join("")}
        </table>
      </div>
      <div class="meta-card">
        <div class="section-title">Char Caps &amp; Partition Limits</div>
        <table class="kv-table">
          ${Object.entries(caps).map(([k, v]) => `<tr><td>${esc(k)}</td><td>${esc(v)} chars</td></tr>`).join("")}
          ${Object.entries(raw.partition_limits || {})
            .map(([k, v]) => `<tr><td>${esc(k)}</td><td>${esc(v)}</td></tr>`)
            .join("")}
        </table>
      </div>
      ${
        foldRules.length
          ? `<div class="meta-card">
               <div class="section-title">Delta Fold Rules (${foldRules.length})</div>
               <table class="kv-table">
                 ${foldRules
                   .map(
                     ([k, v]) =>
                       `<tr><td>${esc(k)}</td><td>${esc(typeof v === "string" ? v : JSON.stringify(v))}</td></tr>`
                   )
                   .join("")}
               </table>
             </div>`
          : ""
      }
    </div>
    <div class="meta-card">
      <div class="section-title">Raw schema.json</div>
      <pre class="code-block">${esc(JSON.stringify(raw, null, 2))}</pre>
    </div>
  `;
}

function renderDiffIdList(label, ids, pillClass) {
  if (!Array.isArray(ids) || ids.length === 0) return "";
  return `<div style="margin:4px 0;">
    <span class="pill ${pillClass}">${esc(label)} (${ids.length})</span>
    <div class="muted-note" style="font-family:monospace; font-size:11px; margin-top:2px; word-break:break-all;">
      ${ids.slice(0, 40).map((id) => esc(id)).join(", ")}${ids.length > 40 ? ` … (+${ids.length - 40} more)` : ""}
    </div>
  </div>`;
}

export async function renderArchiveView(container) {
  const data = await api.archiveList();
  const grouped = data.grouped || {};
  const stems = Object.keys(grouped).sort();
  container.innerHTML = `
    <div class="view-toolbar">
      <strong>Archive Browser</strong>
      <span class="pill pill-info">${data.total || 0} archived file(s) across ${stems.length} stem(s)</span>
    </div>
    <div class="studio-grid">
      <div style="display:flex; flex-direction:column; gap:10px;">
        ${
          stems
            .map(
              (stem) => `<div class="meta-card">
                <div class="section-title">${esc(stem)} (${grouped[stem].length})</div>
                <table class="data-table">
                  <thead><tr><th>Filename</th><th>Kind</th><th>Size</th><th>Archived At</th></tr></thead>
                  <tbody>
                    ${grouped[stem]
                      .map(
                        (it) => `<tr data-file="${esc(it.filename)}">
                          <td class="record-id">${esc(it.filename)}</td>
                          <td><span class="pill">${esc(it.artifact_kind)}</span></td>
                          <td>${Number(it.size_bytes).toLocaleString()} B</td>
                          <td class="muted-note">${esc(it.archived_at || "—")}</td>
                        </tr>`
                      )
                      .join("")}
                  </tbody>
                </table>
              </div>`
            )
            .join("") || `<div class="empty-state">No archived files found.</div>`
        }
      </div>
      <div class="meta-card" id="archive-detail-pane">
        <div class="empty-state">Click an archived snapshot to lazily load its content and inspect structural diff IDs vs. live graph.</div>
      </div>
    </div>
  `;

  container.querySelectorAll("tbody tr[data-file]").forEach((tr) => {
    tr.addEventListener("click", async () => {
      const fname = tr.dataset.file;
      const pane = document.getElementById("archive-detail-pane");
      pane.innerHTML = `<div class="muted-note">Loading ${esc(fname)}...</div>`;
      try {
        const res = await api.archiveFile(fname, true);
        const diffHtml = res.diff
          ? `<div class="btn-row" style="margin:6px 0;">
               <span class="pill pill-ok">+${res.diff.added_nodes.length} nodes</span>
               <span class="pill pill-fail">-${res.diff.removed_nodes.length} nodes</span>
               <span class="pill pill-ok">+${res.diff.added_edges.length} edges</span>
               <span class="pill pill-fail">-${res.diff.removed_edges.length} edges</span>
             </div>
             ${renderDiffIdList("Added Nodes", res.diff.added_nodes, "pill-ok")}
             ${renderDiffIdList("Removed Nodes", res.diff.removed_nodes, "pill-fail")}
             ${renderDiffIdList("Added Edges", res.diff.added_edges, "pill-ok")}
             ${renderDiffIdList("Removed Edges", res.diff.removed_edges, "pill-fail")}`
          : `<div class="muted-note">No live graph structural diff applicable for this artifact kind.</div>`;
        pane.innerHTML = `
          <div class="record-id">${esc(res.filename)}</div>
          <div class="muted-note">${res.size_bytes.toLocaleString()} bytes · ${res.line_count} lines</div>
          ${diffHtml}
          <pre class="code-block">${esc(res.preview)}</pre>
        `;
      } catch (err) {
        pane.innerHTML = `<div class="pill pill-fail">${esc(err.message)}</div>`;
      }
    });
  });
}
