// Lazy-hydrated Right Inspector (instant slim preview + O(1) SQLite hydration + Structured Tables + Incident Edges + Raw JSONL)

import { api } from "./api.js";
import { appState } from "./state.js";

function esc(str) {
  return String(str ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function renderExternalIdsCard(extIds) {
  if (!extIds || typeof extIds !== "object" || Object.keys(extIds).length === 0) return "";
  const rows = Object.entries(extIds)
    .map(([k, v]) => {
      const s = String(v ?? "");
      const valHtml = /^https?:\/\//i.test(s)
        ? `<a href="${esc(s)}" target="_blank" rel="noopener noreferrer" style="color:#38bdf8;">${esc(s)}</a>`
        : esc(s);
      return `<tr><td>${esc(k)}</td><td>${valHtml}</td></tr>`;
    })
    .join("");
  return `<div class="meta-card">
    <div class="section-title">External IDs</div>
    <table class="kv-table">${rows}</table>
  </div>`;
}

function renderMetricsTable(title, items) {
  if (!Array.isArray(items) || items.length === 0) return "";
  const rows = items
    .map((m) => {
      const name = m?.name ?? m?.metric ?? "—";
      const val = m?.value ?? "—";
      const unit = m?.unit ?? "";
      const cond = m?.conditions ?? m?.range ?? "";
      return `<tr>
        <td><strong>${esc(name)}</strong></td>
        <td>${esc(val)} ${esc(unit)}</td>
        <td class="muted-note">${esc(cond)}</td>
      </tr>`;
    })
    .join("");
  return `<div class="meta-card">
    <div class="section-title">${esc(title)} (${items.length})</div>
    <table class="kv-table">
      <tr><th>Metric</th><th>Value</th><th>Conditions / Range</th></tr>
      ${rows}
    </table>
  </div>`;
}

function renderPropsHtml(props) {
  if (!props || typeof props !== "object") {
    return `<div class="muted-note">No extra properties.</div>`;
  }
  const filtered = Object.entries(props).filter(
    ([k]) => !["external_ids", "metrics", "quantifiers", "xrefs"].includes(k)
  );
  if (filtered.length === 0) {
    return `<div class="muted-note">No additional properties.</div>`;
  }
  const rows = filtered
    .map(([k, v]) => {
      const rendered =
        typeof v === "object" ? `<pre class="code-block">${esc(JSON.stringify(v, null, 2))}</pre>` : esc(v);
      return `<tr><td>${esc(k)}</td><td>${rendered}</td></tr>`;
    })
    .join("");
  return `<table class="kv-table">${rows}</table>`;
}

export function clearInspector() {
  const body = document.getElementById("inspector-body");
  const title = document.getElementById("inspector-title");
  if (title) title.textContent = "Inspector";
  if (body) {
    body.innerHTML = `<div class="empty-state">Click any graph hub, node, edge, or conflict to inspect full lazy-hydrated metadata, properties, metrics, incident edges, lineage, and raw JSONL.</div>`;
  }
}

let _inspectReqSeq = 0;

export async function renderHubInspector(hub, onOpenGraph) {
  const reqId = ++_inspectReqSeq;
  const title = document.getElementById("inspector-title");
  const body = document.getElementById("inspector-body");
  title.textContent = "Graph Hub Metadata (_meta)";
  const fc = hub.folded_counts || {};
  const cc = hub.canonical_counts || {};
  const tags = Array.isArray(hub.tags) && hub.tags.length ? hub.tags : [];
  body.innerHTML = `
    <div class="meta-card">
      <div class="record-id">${esc(hub.id)}</div>
      <strong>${esc(hub.title)}</strong>
      <div class="muted-note">${esc(hub.domain)}</div>
      <p style="margin:4px 0; line-height:1.45;">${esc(hub.summary)}</p>
      <div class="btn-row">
        <span class="pill pill-info">Folded: ${fc.nodes || 0}N / ${fc.edges || 0}E / ${fc.conflicts || 0}C</span>
        <span class="pill">Canonical: ${cc.nodes || 0}N / ${cc.edges || 0}E</span>
        <span class="pill pill-${hub.audit_status === "fail" ? "fail" : hub.audit_status === "warn" ? "warn" : "ok"}">Audit: ${esc(hub.audit_status)}</span>
      </div>
      ${tags.length ? `<div class="muted-note"><strong>Tags:</strong> ${esc(tags.join(", "))}</div>` : ""}
      ${hub.index_drift ? `<div class="pill pill-warn">Index drift: ${esc(hub.index_drift_reason || "stale index.json")}</div>` : ""}
      <div class="btn-row" style="margin-top:6px;">
        <button class="btn btn-primary btn-sm" id="btn-open-hub-graph">Open Subgraph</button>
        <button class="btn btn-xs" id="btn-load-hub-raw">View Raw _meta</button>
      </div>
      <div id="hub-meta-extra"></div>
      <div id="hub-raw-slot"></div>
    </div>
  `;
  document.getElementById("btn-open-hub-graph")?.addEventListener("click", () => onOpenGraph(hub.id));
  document.getElementById("btn-load-hub-raw")?.addEventListener("click", async () => {
    const slot = document.getElementById("hub-raw-slot");
    slot.innerHTML = `<div class="muted-note">Loading raw _meta line...</div>`;
    try {
      const raw = await api.raw(hub.id, "graph", 1, 1);
      const text = (raw.lines || []).map((l) => `${l.line}: ${l.text}`).join("\n");
      slot.innerHTML = `<pre class="code-block">${esc(text || "(unavailable)")}</pre>`;
    } catch (err) {
      slot.innerHTML = `<div class="pill pill-fail">${esc(err.message)}</div>`;
    }
  });
  try {
    const hydrated = await api.record(hub.id, "_meta", "folded");
    if (reqId !== _inspectReqSeq) return;
    const m = hydrated.record || {};
    const extra = document.getElementById("hub-meta-extra");
    if (extra) {
      extra.innerHTML = `
        <table class="kv-table" style="margin-top:8px;">
          <tr><td>schema_version</td><td>${esc(m.schema_version || "1.1.1")}</td></tr>
          <tr><td>created_at</td><td>${esc(m.created_at || "—")}</td></tr>
          <tr><td>updated_at</td><td>${esc(m.updated_at || hub.updated_at || "—")}</td></tr>
          <tr><td>origin</td><td>${esc(hydrated.origin_file)}:${esc(hydrated.origin_line)}</td></tr>
        </table>
      `;
    }
  } catch {
    // Hub summary is already displayed
  }
}

export async function inspectRecord(
  slug,
  recordId,
  recordType,
  slimData,
  { onJumpXref, onSelectLocalRecord } = {}
) {
  const reqId = ++_inspectReqSeq;
  const title = document.getElementById("inspector-title");
  const body = document.getElementById("inspector-body");
  title.textContent = `Inspecting ${recordType}`;

  const previewBadges = [
    slimData?.type ? `<span class="pill pill-info">${esc(slimData.type)}</span>` : "",
    slimData?.rel ? `<span class="pill pill-info">${esc(slimData.rel)}</span>` : "",
    slimData?.status ? `<span class="pill">${esc(slimData.status)}</span>` : "",
    slimData?.polarity ? `<span class="pill">${esc(slimData.polarity)}</span>` : "",
    slimData?.delta_state ? `<span class="pill">Δ:${esc(slimData.delta_state)}</span>` : "",
    typeof slimData?.degree === "number" ? `<span class="pill">deg:${slimData.degree}</span>` : "",
  ]
    .filter(Boolean)
    .join("");

  body.innerHTML = `
    <div class="meta-card">
      <div class="record-id">${esc(recordId)}</div>
      <strong>${esc(slimData?.label || recordId)}</strong>
      ${previewBadges ? `<div class="btn-row">${previewBadges}</div>` : ""}
      <div class="muted-note">Hydrating full metadata from SQLite...</div>
    </div>
  `;

  try {
    const modeToFetch = slimData?._forceMode || appState.mode;
    const hydrated = await api.record(slug, recordId, modeToFetch);
    if (reqId !== _inspectReqSeq) return;
    const rec = hydrated.record || {};
    const props = rec.properties || {};
    const xrefs = Array.isArray(props.xrefs) ? props.xrefs : [];
    const aliases = Array.isArray(rec.aliases) ? rec.aliases : [];
    const lineage = Array.isArray(hydrated.lineage) ? hydrated.lineage : [];
    const incidentEdges = Array.isArray(hydrated.incident_edges) ? hydrated.incident_edges : [];
    const conflictRefs = Array.isArray(rec.refs) ? rec.refs : [];

    title.textContent = `Inspecting ${hydrated.record_type || recordType}`;

    const edgeEndpointsHtml =
      hydrated.record_type === "edge"
        ? `<div class="meta-card">
             <div class="section-title">Edge Endpoints</div>
             <div class="btn-row">
               <span class="muted-note">src:</span>
               <button class="btn btn-xs local-jump" data-id="${esc(rec.src || "")}" data-rtype="node">${esc(rec.src || "—")}</button>
               <span class="muted-note">→ dst:</span>
               <button class="btn btn-xs local-jump" data-id="${esc(rec.dst || "")}" data-rtype="node">${esc(rec.dst || "—")}</button>
             </div>
             ${rec.superseded_by ? `<div class="muted-note" style="margin-top:4px;"><strong>superseded_by:</strong> <button class="btn btn-xs local-jump" data-id="${esc(rec.superseded_by)}" data-rtype="edge">${esc(rec.superseded_by)}</button></div>` : ""}
           </div>`
        : "";

    const conflictDetailsHtml =
      hydrated.record_type === "conflict"
        ? `<div class="meta-card">
             <div class="section-title">Conflict References &amp; Resolution</div>
             ${
               conflictRefs.length
                 ? `<div class="btn-row">${conflictRefs
                     .map(
                       (r) =>
                         `<button class="btn btn-xs local-jump" data-id="${esc(r)}" data-rtype="${String(r).startsWith("edge:") ? "edge" : "node"}">${esc(r)}</button>`
                     )
                     .join("")}</div>`
                 : `<div class="muted-note">No refs listed.</div>`
             }
             ${
               rec.resolved_at || rec.resolution_note || rec.resolved_by
                 ? `<table class="kv-table" style="margin-top:6px;">
                      <tr><td>resolved_at</td><td>${esc(rec.resolved_at || "—")}</td></tr>
                      <tr><td>resolved_by</td><td>${esc(rec.resolved_by || "—")}</td></tr>
                      <tr><td>resolution_note</td><td>${esc(rec.resolution_note || "—")}</td></tr>
                    </table>`
                 : ""
             }
           </div>`
        : "";

    const xrefHtml = xrefs.length
      ? `<div class="meta-card">
           <div class="section-title">Cross-Graph Links (xrefs)</div>
           <div class="btn-row">${xrefs
             .map((x) => `<button class="btn btn-xs xref-jump" data-xref="${esc(x)}">${esc(x)}</button>`)
             .join("")}</div>
         </div>`
      : "";

    const incidentHtml = incidentEdges.length
      ? `<div class="meta-card">
           <div class="section-title">Incident Edges (${incidentEdges.length})</div>
           <div style="max-height:190px; overflow-y:auto; display:flex; flex-direction:column; gap:4px;">
             ${incidentEdges
               .map(
                 (ie) => `<div style="border-bottom:1px solid #2c3a4f; padding:4px 0; font-size:11px;">
                   <span class="pill">${ie.direction === "out" ? "→" : "←"} ${esc(ie.rel)}</span>
                   ${ie.polarity === "refuted" ? `<span class="pill pill-fail">refuted</span>` : ""}
                   <button class="btn btn-xs local-jump" data-id="${esc(ie.other_id)}" data-rtype="node">${esc(ie.other_id)}</button>
                   <button class="btn btn-xs local-jump" data-id="${esc(ie.id)}" data-rtype="edge" title="Inspect edge">edge</button>
                 </div>`
               )
               .join("")}
           </div>
         </div>`
      : "";

    const lineageHtml = lineage.length
      ? `<div class="meta-card">
           <div class="section-title">Delta Lineage (${lineage.length})</div>
           ${lineage
             .map(
               (l) =>
                 `<div class="muted-note" style="border-bottom:1px solid #2c3a4f; padding:4px 0;">
                   <span class="pill pill-info">${esc(l.op)}</span>
                   <span class="pill">${esc(l.outcome)}</span>
                   <div>${esc(l.delta_file)}:${esc(l.line)} · ${esc(l.ts)}</div>
                   <div>${esc(l.reason)}</div>
                 </div>`
             )
             .join("")}
         </div>`
      : "";

    body.innerHTML = `
      <div class="meta-card">
        <div class="record-id">${esc(hydrated.record_id)}</div>
        <strong>${esc(rec.label || rec.rel || rec.kind || hydrated.record_id)}</strong>
        <div class="btn-row">
          <span class="pill pill-info">${esc(rec.type || rec.rel || rec.kind || hydrated.record_type)}</span>
          <span class="pill pill-${rec.status === "active" ? "ok" : rec.status === "disputed" ? "warn" : "fail"}">${esc(rec.status || "n/a")}</span>
          ${rec.polarity ? `<span class="pill pill-${rec.polarity === "refuted" ? "fail" : "ok"}">${esc(rec.polarity)}</span>` : ""}
          <span class="pill">Δ:${esc(hydrated.delta_state)}</span>
        </div>
        ${rec.summary ? `<p style="margin:4px 0; line-height:1.45;">${esc(rec.summary)}</p>` : ""}
        ${rec.note ? `<p style="margin:4px 0; line-height:1.45;">${esc(rec.note)}</p>` : ""}
        ${aliases.length ? `<div class="muted-note"><strong>Aliases:</strong> ${esc(aliases.join(", "))}</div>` : ""}
      </div>

      ${edgeEndpointsHtml}
      ${conflictDetailsHtml}

      <div class="meta-card">
        <div class="section-title">Provenance &amp; Bitemporal</div>
        <table class="kv-table">
          <tr><td>source</td><td>${esc(rec.source || "—")}</td></tr>
          <tr><td>confidence</td><td>${rec.confidence ?? "—"}</td></tr>
          <tr><td>evidence_tier</td><td>${esc(rec.evidence_tier || "—")}</td></tr>
          <tr><td>valid_from</td><td>${esc(rec.valid_from || "—")}</td></tr>
          <tr><td>valid_to</td><td>${esc(rec.valid_to || "null (current)")}</td></tr>
          <tr><td>recorded_at</td><td>${esc(rec.recorded_at || rec.created_at || "—")}</td></tr>
          <tr><td>updated_at</td><td>${esc(rec.updated_at || "—")}</td></tr>
          <tr><td>origin</td><td>${esc(hydrated.origin_file)}:${esc(hydrated.origin_line)}</td></tr>
        </table>
      </div>

      ${renderExternalIdsCard(props.external_ids)}
      ${renderMetricsTable("Metrics", props.metrics)}
      ${renderMetricsTable("Quantifiers", props.quantifiers)}
      ${xrefHtml}
      ${incidentHtml}

      <div class="meta-card">
        <div class="section-title">Other Properties</div>
        ${renderPropsHtml(props)}
      </div>

      ${lineageHtml}

      <div class="meta-card">
        <div class="btn-row">
          <button class="btn btn-xs" id="btn-load-raw-jsonl">View Raw JSONL</button>
          <button class="btn btn-xs" id="btn-copy-id">Copy ID</button>
        </div>
        <div id="raw-jsonl-slot"></div>
      </div>
    `;

    body.querySelectorAll(".xref-jump").forEach((btn) => {
      btn.addEventListener("click", () => {
        const xr = btn.getAttribute("data-xref") || "";
        const parts = xr.split(":");
        if (parts.length >= 4 && onJumpXref) {
          const targetGraph = parts[1];
          const targetNode = parts.slice(2).join(":");
          onJumpXref(targetGraph, targetNode);
        }
      });
    });

    body.querySelectorAll(".local-jump").forEach((btn) => {
      btn.addEventListener("click", () => {
        const id = btn.getAttribute("data-id");
        const rt = btn.getAttribute("data-rtype") || "node";
        if (id && onSelectLocalRecord) {
          onSelectLocalRecord(slug, id, rt);
        }
      });
    });

    document.getElementById("btn-copy-id")?.addEventListener("click", () => {
      navigator.clipboard?.writeText(hydrated.record_id).catch(() => {});
    });

    document.getElementById("btn-load-raw-jsonl")?.addEventListener("click", async () => {
      const slot = document.getElementById("raw-jsonl-slot");
      slot.innerHTML = `<div class="muted-note">Loading raw line from storage...</div>`;
      try {
        const ln = Math.max(1, Number(hydrated.origin_line) || 1);
        const raw = await api.raw(slug, hydrated.origin_file, ln, ln);
        const text = (raw.lines || []).map((l) => `${l.line}: ${l.text}`).join("\n");
        slot.innerHTML = `<pre class="code-block">${esc(text || "(line unavailable)")}</pre>`;
      } catch (err) {
        slot.innerHTML = `<div class="pill pill-fail">${esc(err.message)}</div>`;
      }
    });
  } catch (err) {
    if (reqId !== _inspectReqSeq) return;
    body.innerHTML = `<div class="meta-card"><div class="pill pill-fail">Hydration error: ${esc(err.message)}</div></div>`;
  }
}
