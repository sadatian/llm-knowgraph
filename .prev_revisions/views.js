// Secondary Views: Table Explorer, Deltas & Scrubber, Hygiene Audit, Schema Explorer, Archive Diff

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
  container.innerHTML = `
    <div class="view-toolbar">
      <strong>Table Explorer: ${esc(slug)} (${esc(appState.mode)})</strong>
      <select id="tbl-rtype" class="select-input-sm">
        <option value="node">Nodes</option>
        <option value="edge">Edges</option>
        <option value="conflict">Conflicts</option>
      </select>
      <input id="tbl-q" class="text-input" style="max-width:260px;" placeholder="Filter ID / label / JSON..." />
      <span id="tbl-count" class="muted-note"></span>
    </div>
    <div id="tbl-host"></div>
  `;

  const loadRows = async () => {
    const rtype = document.getElementById("tbl-rtype").value;
    const q = document.getElementById("tbl-q").value;
    const res = await api.records(slug, { mode: appState.mode, record_type: rtype, q, limit: 250 });
    document.getElementById("tbl-count").textContent = `${res.items.length} of ${res.total} records`;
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
        <thead><tr><th>ID</th><th>Type / Rel</th><th>Label</th><th>Status</th><th>Conf</th><th>Delta</th><th>Origin</th></tr></thead>
        <tbody>${rows || `<tr><td colspan="7" class="muted-note">No matching records.</td></tr>`}</tbody>
      </table>
    `;
    document.querySelectorAll("#tbl-host tbody tr[data-id]").forEach((tr) => {
      tr.addEventListener("click", () => {
        onInspectRecord(slug, tr.dataset.id, tr.dataset.rtype, { label: tr.dataset.id });
      });
    });
  };

  document.getElementById("tbl-rtype").addEventListener("change", loadRows);
  document.getElementById("tbl-q").addEventListener("input", loadRows);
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
      <div id="scrubber-preview" class="muted-note"></div>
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
  slider?.addEventListener("input", () => {
    valEl.textContent = `Step ${slider.value} / ${deltas.length}`;
  });
  document.getElementById("btn-apply-replay")?.addEventListener("click", async () => {
    const k = Number(slider.value);
    const snap = await api.replay(slug, k);
    document.getElementById("scrubber-preview").textContent =
      `Snapshot @ delta ${k}: ${snap.meta.node_count} nodes, ${snap.meta.edge_count} edges, ${snap.meta.conflict_count} conflicts.`;
    if (onOpenReplay) onOpenReplay(snap);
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
                `<tr><td>${esc(k)} <span class="pill">${esc(edgeDir[k]?.dir || "")}</span></td><td>${esc(v)}</td></tr>`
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
    </div>
    <div class="meta-card">
      <div class="section-title">Raw schema.json</div>
      <pre class="code-block">${esc(JSON.stringify(raw, null, 2))}</pre>
    </div>
  `;
}

export async function renderArchiveView(container) {
  const data = await api.archiveList();
  const items = data.items || [];
  container.innerHTML = `
    <div class="view-toolbar">
      <strong>Archive Browser</strong>
      <span class="pill pill-info">${items.length} archived file(s)</span>
    </div>
    <div class="studio-grid">
      <div>
        <table class="data-table">
          <thead><tr><th>Filename</th><th>Stem</th><th>Kind</th><th>Size</th><th>Archived At</th></tr></thead>
          <tbody>
            ${
              items
                .map(
                  (it) => `<tr data-file="${esc(it.filename)}">
                    <td class="record-id">${esc(it.filename)}</td>
                    <td>${esc(it.stem)}</td>
                    <td><span class="pill">${esc(it.artifact_kind)}</span></td>
                    <td>${Number(it.size_bytes).toLocaleString()} B</td>
                    <td class="muted-note">${esc(it.archived_at || "—")}</td>
                  </tr>`
                )
                .join("") || `<tr><td colspan="5" class="muted-note">No archived files found.</td></tr>`
            }
          </tbody>
        </table>
      </div>
      <div class="meta-card" id="archive-detail-pane">
        <div class="empty-state">Click an archived snapshot to lazily load its content and compute structural diff vs. live graph.</div>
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
             </div>`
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
