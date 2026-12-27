// Read-Only Delta Draft Studio UI: build, validate, dry-run fold, and download schema v1.1.1 delta JSONL

import { api } from "./api.js";
import { appState } from "./state.js";

function esc(s) {
  return String(s ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

const OP_TEMPLATES = {
  add_node: {
    op: "add_node",
    target_id: "method:example_estimator",
    reason: "Add new validated method node from latest benchmark",
    source: "user:delta-studio",
    data: {
      type: "method",
      label: "Example Estimator",
      summary: "Concise LLM-STE summary <=180 chars w/ exact metrics",
      aliases: ["example model"],
      properties: { audit_status: "alive" },
      confidence: 0.9,
      evidence_tier: "user_assertion",
      status: "active",
    },
  },
  update_node: {
    op: "update_node",
    target_id: "tool:xgboost",
    reason: "Update pinned version & benchmark property",
    source: "user:delta-studio",
    data: {
      properties: { external_ids: { version: ">=2.1" } },
    },
  },
  add_edge: {
    op: "add_edge",
    target_id: "",
    reason: "Link method to dependency w/ exact operating conditions",
    source: "user:delta-studio",
    data: {
      src: "method:example_estimator",
      rel: "uses",
      dst: "tool:xgboost",
      polarity: "asserted",
      properties: { conditions: "tabular panel; GPU enabled" },
      confidence: 0.85,
      evidence_tier: "user_assertion",
    },
  },
  supersede_edge: {
    op: "supersede_edge",
    target_id: "edge:old_src__uses__old_dst__2026-01-01",
    reason: "Superseded by newer verified benchmark",
    source: "user:delta-studio",
    data: { new_edge_id: "edge:new_src__uses__new_dst__2026-12-27" },
  },
  retract_edge: {
    op: "retract_edge",
    target_id: "edge:old_src__uses__old_dst__2026-01-01",
    reason: "Retracted after reproducing error in raw logs",
    source: "user:delta-studio",
    data: {},
  },
  flag_conflict: {
    op: "flag_conflict",
    target_id: "conflict:example_contradiction",
    reason: "Flag contradiction between doc and code",
    source: "user:delta-studio",
    data: {
      kind: "contradiction",
      refs: ["tool:xgboost"],
      note: "Doc specifies v2.0 while pyproject pins >=2.1",
    },
  },
  resolve_conflict: {
    op: "resolve_conflict",
    target_id: "conflict:example_contradiction",
    reason: "Confirmed pyproject.toml >=2.1 is authoritative",
    source: "user:delta-studio",
    data: { status: "resolved" },
  },
};

let studioOps = [structuredClone(OP_TEMPLATES.update_node)];
let lastCompiled = null;

function syncTextareasIntoStudioOps() {
  document.querySelectorAll(".ds-op-json").forEach((ta, i) => {
    try {
      studioOps[i] = JSON.parse(ta.value);
    } catch {
      // Keep last valid object if user is mid-edit on this textarea
    }
  });
}

export function renderDeltaStudioView(container) {
  const hubs = appState.meta?.hubs || [];
  const defaultSlug = appState.activeSlug || hubs[0]?.id || "";

  container.innerHTML = `
    <div class="view-toolbar">
      <strong>Read-Only Delta Draft Studio (Schema v1.1.1)</strong>
      <span class="pill pill-ok">ZERO WRITES TO knowledge-graphs/</span>
    </div>

    <div class="studio-grid">
      <div class="meta-card">
        <div class="section-title">1. Delta Header (_delta_meta)</div>
        <label class="muted-note">Target Graph</label>
        <select id="ds-target-graph" class="select-input">
          ${hubs.map((h) => `<option value="${esc(h.id)}" ${h.id === defaultSlug ? "selected" : ""}>${esc(h.id)}</option>`).join("")}
        </select>

        <div class="btn-row">
          <div style="flex:1;">
            <label class="muted-note">Actor</label>
            <select id="ds-actor" class="select-input">
              <option value="user" selected>user</option>
              <option value="gemini">gemini</option>
              <option value="script">script</option>
            </select>
          </div>
          <div style="flex:2;">
            <label class="muted-note">Source Chat / Reference</label>
            <input id="ds-source-chat" class="text-input" value="knowgraph-app:delta-studio" />
          </div>
        </div>

        <label class="muted-note">Summary (LLM-STE &lt;= 180 chars)</label>
        <input id="ds-summary" class="text-input" value="Validated delta draft composed in knowgraph-app Delta Studio" />

        <label class="check-row">
          <input type="checkbox" id="ds-auto-canon" checked />
          <span>Auto-canonicalize symmetric edges (src &lt; dst)</span>
        </label>

        <div class="section-title" id="ds-ops-heading" style="margin-top:6px;">2. Operations (${studioOps.length})</div>
        <div class="btn-row">
          <select id="ds-add-op-kind" class="select-input-sm">
            ${Object.keys(OP_TEMPLATES).map((k) => `<option value="${k}">${k}</option>`).join("")}
          </select>
          <button class="btn btn-xs" id="ds-add-op-btn">+ Add Op</button>
        </div>
        <div id="ds-ops-list" style="display:flex; flex-direction:column; gap:8px; max-height:420px; overflow-y:auto;"></div>

        <div class="btn-row" style="margin-top:8px;">
          <button class="btn btn-primary" id="ds-validate-btn">Validate &amp; Dry-Run Fold</button>
        </div>
      </div>

      <div class="meta-card">
        <div class="section-title">3. Validation, Dry-Run Impact &amp; Export</div>
        <div id="ds-output">
          <div class="empty-state">Click <strong>Validate &amp; Dry-Run Fold</strong> to check schema v1.1.1 compliance, preview exact graph impact without mutating storage, and generate a downloadable .jsonl delta file.</div>
        </div>
      </div>
    </div>
  `;

  const renderOpsList = () => {
    const heading = document.getElementById("ds-ops-heading");
    if (heading) heading.textContent = `2. Operations (${studioOps.length})`;
    const host = document.getElementById("ds-ops-list");
    host.innerHTML = studioOps
      .map(
        (op, idx) => `<div style="background:#0b1120; border:1px solid #2c3a4f; border-radius:6px; padding:7px;">
          <div class="btn-row" style="justify-content:space-between; margin-bottom:4px;">
            <span class="pill pill-info">#${idx + 1} ${esc(op.op)}</span>
            <button class="btn btn-xs ds-del-op" data-idx="${idx}">Remove</button>
          </div>
          <textarea class="textarea-input ds-op-json" data-idx="${idx}">${esc(JSON.stringify(op, null, 2))}</textarea>
        </div>`
      )
      .join("");

    host.querySelectorAll(".ds-del-op").forEach((btn) => {
      btn.addEventListener("click", () => {
        syncTextareasIntoStudioOps();
        studioOps.splice(Number(btn.dataset.idx), 1);
        renderOpsList();
      });
    });
  };

  renderOpsList();

  document.getElementById("ds-add-op-btn")?.addEventListener("click", () => {
    syncTextareasIntoStudioOps();
    const kind = document.getElementById("ds-add-op-kind").value;
    studioOps.push(structuredClone(OP_TEMPLATES[kind]));
    renderOpsList();
  });

  document.getElementById("ds-validate-btn")?.addEventListener("click", async () => {
    const out = document.getElementById("ds-output");
    const parsedOps = [];
    try {
      document.querySelectorAll(".ds-op-json").forEach((ta, i) => {
        const obj = JSON.parse(ta.value);
        studioOps[i] = obj;
        parsedOps.push(obj);
      });
    } catch (err) {
      out.innerHTML = `<div class="pill pill-fail">JSON parse error in op editor: ${esc(err.message)}</div>`;
      return;
    }

    const payload = {
      target_graph: document.getElementById("ds-target-graph").value,
      actor: document.getElementById("ds-actor").value,
      source_chat: document.getElementById("ds-source-chat").value,
      summary: document.getElementById("ds-summary").value,
      ops: parsedOps,
      auto_canonicalize_symmetric: document.getElementById("ds-auto-canon").checked,
    };

    try {
      const res = await api.validateDeltaDraft(payload);
      lastCompiled = res;
      const dry = res.dry_run;
      const dryHtml = dry
        ? `<div class="btn-row" style="margin:6px 0;">
             <span class="pill">Nodes: ${dry.before.nodes} → ${dry.after.nodes}</span>
             <span class="pill">Edges: ${dry.before.edges} → ${dry.after.edges}</span>
             <span class="pill">Conflicts: ${dry.before.conflicts} → ${dry.after.conflicts}</span>
           </div>
           ${(dry.op_outcomes || [])
             .map(
               (o) => `<div class="muted-note">Line ${o.line}: <strong>${esc(o.op)}</strong> ${esc(o.target_id)} → <span class="pill pill-${o.outcome === "applied" ? "ok" : o.outcome === "collision" ? "fail" : "warn"}">${esc(o.outcome)}</span> ${esc((o.diff_summary || []).join(", "))}</div>`
             )
             .join("")}`
        : "";

      out.innerHTML = `
        <div class="btn-row">
          <span class="pill pill-${res.valid ? "ok" : "fail"}">${res.valid ? "VALID v1.1.1 DELTA" : `INVALID (${res.errors.length} error(s))`}</span>
          <span class="pill pill-warn">${res.warnings.length} warning(s)</span>
        </div>
        <div class="muted-note" style="margin:6px 0;">Target filename: <span class="record-id">${esc(res.suggested_relpath)}</span></div>
        ${res.errors.map((e) => `<div class="pill pill-fail" style="display:block; margin:3px 0;">[ERR op#${e.index + 1} ${esc(e.field)}] ${esc(e.message)}</div>`).join("")}
        ${res.warnings.map((w) => `<div class="pill pill-warn" style="display:block; margin:3px 0;">[WARN op#${w.index + 1} ${esc(w.field)}] ${esc(w.message)}</div>`).join("")}
        ${dryHtml}
        <div class="btn-row" style="margin:8px 0;">
          <button class="btn btn-primary btn-xs" id="ds-download-btn">Download ${esc(res.suggested_filename)}</button>
          <button class="btn btn-xs" id="ds-copy-btn">Copy JSONL</button>
        </div>
        <pre class="code-block">${esc(res.compiled_jsonl)}</pre>
      `;

      document.getElementById("ds-copy-btn")?.addEventListener("click", () => {
        navigator.clipboard?.writeText(lastCompiled.compiled_jsonl).catch(() => {});
      });
      document.getElementById("ds-download-btn")?.addEventListener("click", () => {
        const blob = new Blob([lastCompiled.compiled_jsonl], { type: "application/jsonl" });
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        a.download = lastCompiled.suggested_filename;
        a.click();
        URL.revokeObjectURL(url);
      });
    } catch (err) {
      out.innerHTML = `<div class="pill pill-fail">Validation failed: ${esc(err.message)}</div>`;
    }
  });
}
