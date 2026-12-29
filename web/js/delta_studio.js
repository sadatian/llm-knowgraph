// Read-Only Delta Draft Studio UI: build, validate, dry-run fold, and download schema v1.2.0 delta JSONL

import { api } from "./api.js";
import { applyDeltaPreviewDiff, clearDeltaPreviewDiff } from "./canvas.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";
import { appState } from "./state.js";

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
  update_edge: {
    op: "update_edge",
    target_id: "edge:old_src__uses__old_dst__2026-01-01",
    reason: "Mark edge disputed while contradictory evidence is open",
    source: "user:delta-studio",
    data: {
      status: "disputed",
      properties: { conditions: "regime under review" },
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
      note: "Doc specifies v2.0 while Cargo.toml pins >=2.1",
    },
  },
  resolve_conflict: {
    op: "resolve_conflict",
    target_id: "conflict:example_contradiction",
    reason: "Confirmed Cargo.toml >=2.1 is authoritative",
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

export function renderDeltaStudioView(container, { onPreviewOnCanvas } = {}) {
  const hubs = appState.meta?.hubs || [];
  const defaultSlug = appState.activeSlug || hubs[0]?.id || "";

  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "view-toolbar" },
      el("strong", null, "Read-Only Delta Draft Studio (Schema v1.2.0)"),
      el("span", { class: "pill pill-ok" }, "ZERO WRITES TO knowledge-graphs/")
    ),
    el(
      "div",
      { class: "studio-grid" },
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, "1. Delta Header (_delta_meta)"),
        el("label", { class: "muted-note", for: "ds-target-graph" }, "Target Graph"),
        el(
          "select",
          { id: "ds-target-graph", class: "select-input" },
          hubs.map((h) => el("option", { value: h.id, selected: h.id === defaultSlug }, h.id))
        ),
        el(
          "div",
          { class: "ds-form-row" },
          el(
            "div",
            { class: "ds-form-field" },
            el("label", { class: "muted-note", for: "ds-actor" }, "Actor"),
            el(
              "select",
              { id: "ds-actor", class: "select-input" },
              el("option", { value: "user", selected: true }, "user"),
              el("option", { value: "gemini" }, "gemini"),
              el("option", { value: "script" }, "script")
            )
          ),
          el(
            "div",
            { class: "ds-form-field" },
            el("label", { class: "muted-note", for: "ds-source-chat" }, "Source Chat / Reference"),
            el("input", {
              id: "ds-source-chat",
              class: "text-input",
              value: "knowgraph-app:delta-studio",
            })
          )
        ),
        el("label", { class: "muted-note", for: "ds-summary" }, "Summary (LLM-STE <= 180 chars)"),
        el("input", {
          id: "ds-summary",
          class: "text-input",
          value: "Validated delta draft composed in knowgraph-app Delta Studio",
        }),
        el(
          "label",
          { class: "check-row" },
          el("input", { type: "checkbox", id: "ds-auto-canon", checked: true }),
          el("span", null, "Auto-canonicalize symmetric edges (src < dst)")
        ),
        el(
          "div",
          { class: "section-title", id: "ds-ops-heading", style: "margin-top:6px;" },
          `2. Operations (${studioOps.length})`
        ),
        el(
          "div",
          { class: "btn-row" },
          el(
            "select",
            { id: "ds-add-op-kind", class: "select-input-sm" },
            Object.keys(OP_TEMPLATES).map((k) => el("option", { value: k }, k))
          ),
          el("button", { class: "btn btn-xs", id: "ds-add-op-btn" }, "+ Add Op")
        ),
        el("div", {
          id: "ds-ops-list",
          class: "ds-ops-list",
        }),
        el(
          "div",
          { class: "btn-row", style: "margin-top:8px;" },
          el("button", { class: "btn btn-primary", id: "ds-validate-btn" }, "Validate & Dry-Run Fold")
        )
      ),
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, "3. Validation, Dry-Run Impact & Export"),
        el(
          "div",
          { id: "ds-output" },
          el(
            "div",
            { class: "empty-state" },
            "Click ",
            el("strong", null, "Validate & Dry-Run Fold"),
            " to check schema v1.2.0 compliance, preview exact graph impact without mutating storage, and generate a downloadable .jsonl delta file."
          )
        )
      )
    )
  );

  const renderOpsList = () => {
    const heading = document.getElementById("ds-ops-heading");
    if (heading) heading.textContent = `2. Operations (${studioOps.length})`;
    const host = document.getElementById("ds-ops-list");
    if (!host) return;
    const opCards = studioOps.map((op, idx) =>
      el(
        "div",
        { class: "ds-op-card" },
        el(
          "div",
          { class: "btn-row", style: "justify-content:space-between; margin-bottom:4px;" },
          el("span", { class: "pill pill-info" }, `#${idx + 1} ${op.op}`),
          el(
            "button",
            {
              class: "btn btn-xs ds-del-op",
              dataset: { idx },
              onClick: () => {
                syncTextareasIntoStudioOps();
                studioOps.splice(idx, 1);
                renderOpsList();
              },
            },
            "Remove"
          )
        ),
        el(
          "textarea",
          { class: "textarea-input ds-op-json", dataset: { idx } },
          JSON.stringify(op, null, 2)
        )
      )
    );
    replaceChildrenSafe(host, opCards);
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
      clearDeltaPreviewDiff();
      replaceChildrenSafe(
        out,
        el(
          "div",
          { class: "pill pill-fail ds-status-pill" },
          `JSON parse error in op editor: ${err.message}`
        )
      );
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
      const preview = res.preview || dry;
      const hasPreviewIds =
        preview &&
        ((Array.isArray(preview.added_ids) && preview.added_ids.length > 0) ||
          (Array.isArray(preview.updated_ids) && preview.updated_ids.length > 0) ||
          (Array.isArray(preview.conflict_ids) && preview.conflict_ids.length > 0));
      if (hasPreviewIds) {
        appState.deltaPreviewDiff = {
          slug: payload.target_graph,
          added_ids: preview.added_ids || [],
          updated_ids: preview.updated_ids || [],
          conflict_ids: preview.conflict_ids || [],
        };
        applyDeltaPreviewDiff(appState.deltaPreviewDiff);
      } else {
        appState.deltaPreviewDiff = null;
        clearDeltaPreviewDiff();
      }

      const dryNodes = dry
        ? [
            el(
              "div",
              { class: "btn-row", style: "margin:6px 0;" },
              el("span", { class: "pill" }, `Nodes: ${dry.before.nodes} → ${dry.after.nodes}`),
              el("span", { class: "pill" }, `Edges: ${dry.before.edges} → ${dry.after.edges}`),
              el(
                "span",
                { class: "pill" },
                `Conflicts: ${dry.before.conflicts} → ${dry.after.conflicts}`
              )
            ),
            ...(dry.op_outcomes || []).map((o) => {
              const outcomeKind =
                o.outcome === "applied" ? "ok" : o.outcome === "collision" ? "fail" : "warn";
              const diffText = (o.diff_summary || []).join(", ");
              return el(
                "div",
                { class: "muted-note" },
                `Line ${o.line}: `,
                el("strong", null, o.op),
                ` ${o.target_id} → `,
                el("span", { class: `pill pill-${outcomeKind}` }, o.outcome),
                diffText ? ` ${diffText}` : ""
              );
            }),
          ]
        : [];

      const previewCanvasBtn = hasPreviewIds
        ? el(
            "button",
            {
              class: "btn btn-primary btn-xs",
              id: "ds-preview-canvas-btn",
              onClick: () => {
                if (typeof onPreviewOnCanvas === "function") {
                  onPreviewOnCanvas(appState.deltaPreviewDiff);
                }
              },
            },
            "Preview Diff on Canvas"
          )
        : null;

      const clearPreviewBtn = hasPreviewIds
        ? el(
            "button",
            {
              class: "btn btn-xs",
              id: "ds-clear-preview-btn",
              onClick: () => {
                appState.deltaPreviewDiff = null;
                clearDeltaPreviewDiff();
              },
            },
            "Clear Preview"
          )
        : null;

      const copyBtn = el(
        "button",
        {
          class: "btn btn-xs",
          id: "ds-copy-btn",
          onClick: () => {
            navigator.clipboard?.writeText(lastCompiled.compiled_jsonl).catch(() => {});
          },
        },
        "Copy JSONL"
      );

      const downloadBtn = el(
        "button",
        {
          class: "btn btn-primary btn-xs",
          id: "ds-download-btn",
          title: `Download ${res.suggested_filename}`,
          style: "white-space: normal; overflow-wrap: anywhere; max-width: 100%;",
          onClick: () => {
            const blob = new Blob([lastCompiled.compiled_jsonl], { type: "application/jsonl" });
            const url = URL.createObjectURL(blob);
            const a = document.createElement("a");
            a.href = url;
            a.download = lastCompiled.suggested_filename;
            a.click();
            URL.revokeObjectURL(url);
          },
        },
        `Download ${res.suggested_filename}`
      );

      replaceChildrenSafe(
        out,
        el(
          "div",
          { class: "btn-row" },
          el(
            "span",
            { class: `pill pill-${res.valid ? "ok" : "fail"}` },
            res.valid ? "VALID v1.2.0 DELTA" : `INVALID (${res.errors.length} error(s))`
          ),
          el("span", { class: "pill pill-warn" }, `${res.warnings.length} warning(s)`)
        ),
        el(
          "div",
          { class: "muted-note", style: "margin:6px 0;" },
          "Target filename: ",
          el("span", { class: "record-id" }, res.suggested_relpath)
        ),
        ...res.errors.map((e) =>
          el(
            "div",
            { class: "pill pill-fail ds-status-pill" },
            `[ERR op#${e.index + 1} ${e.field}] ${e.message}`
          )
        ),
        ...res.warnings.map((w) =>
          el(
            "div",
            { class: "pill pill-warn ds-status-pill" },
            `[WARN op#${w.index + 1} ${w.field}] ${w.message}`
          )
        ),
        ...dryNodes,
        el(
          "div",
          { class: "btn-row", style: "margin:8px 0;" },
          previewCanvasBtn,
          clearPreviewBtn,
          downloadBtn,
          copyBtn
        ),
        el("pre", { class: "code-block" }, res.compiled_jsonl)
      );
    } catch (err) {
      appState.deltaPreviewDiff = null;
      clearDeltaPreviewDiff();
      replaceChildrenSafe(
        out,
        el("div", { class: "pill pill-fail ds-status-pill" }, `Validation failed: ${err.message}`)
      );
    }
  });
}
