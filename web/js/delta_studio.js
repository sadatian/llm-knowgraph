// Read-Only Delta Draft Studio UI: build, validate, dry-run fold, and download schema v1.2.0 delta JSONL

import { api } from "./api.js";
import { applyDeltaPreviewDiff, clearDeltaPreviewDiff } from "./canvas.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";
import { appState, DELTA_STUDIO_TABS } from "./state.js";
import { initRollingTabIndicator, syncRollingTabIndicator } from "./tab_indicator.js";
import { createTabInfoBlock } from "./tab_info.js";
import { renderArchiveView } from "./views.js";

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
let studioOpRawTexts = null;
const studioDraftForm = {
  targetGraph: null,
  actor: "user",
  sourceChat: "knowgraph-app:delta-studio",
  summary: "Validated delta draft composed in knowgraph-app Delta Studio",
  autoCanon: true,
  addOpKind: "add_node",
};
let lastCompiled = null;
let lastCompiledTargetGraph = null;

function syncTextareasIntoStudioOps() {
  const textareas = document.querySelectorAll(".ds-op-json");
  if (!textareas.length) return;
  studioOpRawTexts = Array.from(textareas, (ta) => ta.value);
  textareas.forEach((ta, i) => {
    try {
      studioOps[i] = JSON.parse(ta.value);
    } catch {
      // Keep last valid object if user is mid-edit on this textarea
    }
  });
}

function buildLiveDeltasAndModeCard({
  onReload,
  onOpenAudit,
  onModeChange,
  onHighlightDeltaChange,
  reloadRequiresToken,
}) {
  const drift = appState.meta?.index_drift;
  const hasDrift = Boolean(drift?.has_drift);
  const driftSummary =
    drift?.summary ||
    (hasDrift
      ? "Uncompacted deltas or index drift detected."
      : "All graphs in sync with index.json");

  const driftStatusNode = hasDrift
    ? el(
        "div",
        { class: "ds-live-status" },
        el("span", { class: "drift-pill" }, "Live Deltas"),
        el("span", { class: "muted-note" }, driftSummary),
        el(
          "button",
          {
            type: "button",
            class: "btn btn-xs",
            id: "ds-refresh-deltas-btn",
            title: reloadRequiresToken
              ? "Refresh deltas (requires reload token)"
              : "Check for updated graphs and deltas",
            onClick: () => {
              if (typeof onReload === "function") onReload();
            },
          },
          "Refresh Deltas"
        ),
        el(
          "button",
          {
            type: "button",
            class: "btn-link",
            id: "ds-view-audit-btn",
            onClick: () => {
              if (typeof onOpenAudit === "function") onOpenAudit();
            },
          },
          "View Audit"
        )
      )
    : el(
        "div",
        { class: "ds-live-status" },
        el("span", { class: "pill pill-ok" }, "All graphs in sync with index.json")
      );

  const currentMode = appState.mode === "canonical" ? "canonical" : "folded";
  const foldedBtn = el(
    "button",
    {
      type: "button",
      class: currentMode === "folded" ? "seg-btn active" : "seg-btn",
      dataset: { mode: "folded" },
    },
    "Folded Live"
  );
  const canonicalBtn = el(
    "button",
    {
      type: "button",
      class: currentMode === "canonical" ? "seg-btn active" : "seg-btn",
      dataset: { mode: "canonical" },
    },
    "Canonical Base"
  );

  const setActiveModeBtn = (mode) => {
    foldedBtn.classList.toggle("active", mode === "folded");
    canonicalBtn.classList.toggle("active", mode === "canonical");
  };

  foldedBtn.addEventListener("click", () => {
    setActiveModeBtn("folded");
    if (typeof onModeChange === "function") onModeChange("folded");
  });
  canonicalBtn.addEventListener("click", () => {
    setActiveModeBtn("canonical");
    if (typeof onModeChange === "function") onModeChange("canonical");
  });

  const highlightCheckbox = el("input", {
    type: "checkbox",
    id: "ds-toggle-delta-diff",
    checked: Boolean(appState.highlightDelta),
  });
  highlightCheckbox.addEventListener("change", () => {
    if (typeof onHighlightDeltaChange === "function") {
      onHighlightDeltaChange(highlightCheckbox.checked);
    }
  });

  return el(
    "div",
    { class: "meta-card", style: "margin-bottom:12px;" },
    el("div", { class: "section-title" }, "Live Deltas & Materialization Controls"),
    el(
      "div",
      { class: "ds-live-bar" },
      driftStatusNode,
      el(
        "div",
        { class: "ds-mode-controls" },
        el("div", { class: "segmented", id: "ds-mode-toggle" }, foldedBtn, canonicalBtn),
        el(
          "label",
          { class: "check-row" },
          highlightCheckbox,
          el("span", null, "Highlight delta additions/edits")
        )
      )
    )
  );
}

function renderValidationResult(out, res, { onPreviewOnCanvas } = {}) {
  if (!out || !res) return;
  const dry = res.dry_run;
  const preview = res.preview || dry;
  const hasPreviewIds =
    preview &&
    ((Array.isArray(preview.added_ids) && preview.added_ids.length > 0) ||
      (Array.isArray(preview.updated_ids) && preview.updated_ids.length > 0) ||
      (Array.isArray(preview.conflict_ids) && preview.conflict_ids.length > 0));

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
          type: "button",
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
          type: "button",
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
      type: "button",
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
      type: "button",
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
}

export async function renderDeltaStudioView(
  container,
  {
    onPreviewOnCanvas,
    onOpenReplay,
    onReload,
    onOpenAudit,
    onModeChange,
    onHighlightDeltaChange,
    onTabChange,
    reloadRequiresToken = false,
  } = {}
) {
  const hubs = appState.meta?.hubs || [];
  const defaultSlug = appState.activeSlug || hubs[0]?.id || "";
  const selectedTargetSlug =
    studioDraftForm.targetGraph && hubs.some((h) => h.id === studioDraftForm.targetGraph)
      ? studioDraftForm.targetGraph
      : defaultSlug;
  const activeSlug = appState.activeSlug || "";
  const initialTab = DELTA_STUDIO_TABS.has(appState.deltaStudioTab)
    ? appState.deltaStudioTab
    : "draft";
  appState.deltaStudioTab = initialTab;

  let deltas = [];
  let deltasError = null;
  if (activeSlug) {
    try {
      const data = await api.deltas(activeSlug);
      deltas = data.deltas || [];
    } catch (err) {
      deltasError = err.message || String(err);
    }
  }

  const timelineSection = activeSlug
    ? (() => {
        const deltaCards = deltasError
          ? [el("div", { class: "pill pill-fail ds-status-pill" }, `Failed to load deltas: ${deltasError}`)]
          : deltas.length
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
                      `${d.meta?.created_at || ""} · actor:${d.meta?.actor || ""}`
                    )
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
                          o.outcome ?? ""
                        ),
                        " ",
                        el("span", { class: "record-id" }, o.target_id ?? ""),
                        el("div", { class: "muted-note" }, o.reason ?? "")
                      )
                    )
                  )
                )
              )
            : [el("div", { class: "empty-state" }, `No uncompacted deltas for ${activeSlug}.`)];

        return el(
          "div",
          { style: "margin-bottom:16px;" },
          el(
            "div",
            { class: "view-toolbar" },
            el("strong", null, `Delta Timeline & Time-Travel Scrubber: ${activeSlug}`),
            el("span", { class: "pill pill-info" }, `${deltas.length} uncompacted delta(s)`)
          ),
          el(
            "div",
            { class: "meta-card", style: "margin-bottom:12px;" },
            el(
              "div",
              { class: "section-title" },
              `Time-Travel Scrubber (0 = Canonical Base .. ${deltas.length} = Live Folded)`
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
                `Step ${deltas.length} / ${deltas.length}`
              ),
              el(
                "button",
                { type: "button", class: "btn btn-primary btn-xs", id: "btn-apply-replay" },
                "Render Snapshot on Canvas"
              )
            ),
            el(
              "div",
              { id: "scrubber-preview", class: "muted-note" },
              "Move slider to preview historical counts from the in-memory compiled store (zero storage reads)."
            )
          ),
          el("div", { class: "card-grid" }, deltaCards)
        );
      })()
    : el(
        "div",
        { class: "meta-card", style: "margin-bottom:16px;" },
        el("div", { class: "section-title" }, "Delta Timeline & Time-Travel Scrubber"),
        el(
          "div",
          { class: "empty-state" },
          "Select an active graph first to inspect its uncompacted deltas and time-travel replay timeline."
        )
      );

  const draftTabBtn = el(
    "button",
    {
      type: "button",
      id: "ds-tab-draft",
      class: initialTab === "draft" ? "workspace-subtab-btn active" : "workspace-subtab-btn",
      role: "tab",
      "aria-selected": initialTab === "draft" ? "true" : "false",
      dataset: { dsTab: "draft" },
    },
    "Draft & Deltas"
  );

  const archiveTabBtn = el(
    "button",
    {
      type: "button",
      id: "ds-tab-archive",
      class: initialTab === "archive" ? "workspace-subtab-btn active" : "workspace-subtab-btn",
      role: "tab",
      "aria-selected": initialTab === "archive" ? "true" : "false",
      dataset: { dsTab: "archive" },
    },
    "Archive"
  );

  const subtabBar = el(
    "div",
    {
      id: "ds-subtab-bar",
      class: "workspace-subtab-bar ds-subtab-bar",
      role: "tablist",
      "aria-label": "Delta Studio sections",
    },
    draftTabBtn,
    archiveTabBtn
  );

  const draftPanel = el(
    "div",
    {
      id: "ds-panel-draft",
      class: "ds-tabpanel",
      role: "tabpanel",
      "aria-labelledby": "ds-tab-draft",
      hidden: initialTab !== "draft",
    },
    createTabInfoBlock("delta-studio"),
    buildLiveDeltasAndModeCard({
      onReload,
      onOpenAudit,
      onModeChange,
      onHighlightDeltaChange,
      reloadRequiresToken,
    }),
    timelineSection,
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
          hubs.map((h) => el("option", { value: h.id, selected: h.id === selectedTargetSlug }, h.id))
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
              el("option", { value: "user", selected: studioDraftForm.actor === "user" }, "user"),
              el("option", { value: "gemini", selected: studioDraftForm.actor === "gemini" }, "gemini"),
              el("option", { value: "script", selected: studioDraftForm.actor === "script" }, "script")
            )
          ),
          el(
            "div",
            { class: "ds-form-field" },
            el("label", { class: "muted-note", for: "ds-source-chat" }, "Source Chat / Reference"),
            el("input", {
              id: "ds-source-chat",
              class: "text-input",
              value: studioDraftForm.sourceChat,
            })
          )
        ),
        el("label", { class: "muted-note", for: "ds-summary" }, "Summary (LLM-STE <= 180 chars)"),
        el("input", {
          id: "ds-summary",
          class: "text-input",
          value: studioDraftForm.summary,
        }),
        el(
          "label",
          { class: "check-row" },
          el("input", { type: "checkbox", id: "ds-auto-canon", checked: Boolean(studioDraftForm.autoCanon) }),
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
            Object.keys(OP_TEMPLATES).map((k) =>
              el("option", { value: k, selected: studioDraftForm.addOpKind === k }, k)
            )
          ),
          el("button", { type: "button", class: "btn btn-xs", id: "ds-add-op-btn" }, "+ Add Op")
        ),
        el("div", {
          id: "ds-ops-list",
          class: "ds-ops-list",
        }),
        el(
          "div",
          { class: "btn-row", style: "margin-top:8px;" },
          el("button", { type: "button", class: "btn btn-primary", id: "ds-validate-btn" }, "Validate & Dry-Run Fold")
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

  const archivePanel = el("div", {
    id: "ds-panel-archive",
    class: "ds-tabpanel",
    role: "tabpanel",
    "aria-labelledby": "ds-tab-archive",
    hidden: initialTab !== "archive",
  });

  replaceChildrenSafe(container, subtabBar, draftPanel, archivePanel);
  initRollingTabIndicator(subtabBar);

  let archiveLoaded = false;
  let archiveLoading = null;

  const ensureArchiveLoaded = async () => {
    if (archiveLoaded) return;
    if (archiveLoading) return archiveLoading;
    replaceChildrenSafe(archivePanel, el("div", { class: "muted-note" }, "Loading archive..."));
    archiveLoading = renderArchiveView(archivePanel)
      .then(() => {
        archiveLoaded = true;
      })
      .catch((err) => {
        replaceChildrenSafe(
          archivePanel,
          el(
            "div",
            { class: "meta-card" },
            el("div", { class: "pill pill-fail ds-status-pill" }, `Failed to load archive: ${err?.message || err}`),
            el(
              "div",
              { class: "btn-row", style: "margin-top:8px;" },
              el(
                "button",
                {
                  type: "button",
                  class: "btn btn-xs",
                  onClick: () => {
                    archiveLoaded = false;
                    ensureArchiveLoaded();
                  },
                },
                "Retry"
              )
            )
          )
        );
      })
      .finally(() => {
        archiveLoading = null;
      });
    return archiveLoading;
  };

  const activateTab = (tab, { notify = true } = {}) => {
    const nextTab = DELTA_STUDIO_TABS.has(tab) ? tab : "draft";
    syncTextareasIntoStudioOps();
    appState.deltaStudioTab = nextTab;
    const isDraft = nextTab === "draft";
    draftTabBtn.classList.toggle("active", isDraft);
    draftTabBtn.setAttribute("aria-selected", isDraft ? "true" : "false");
    archiveTabBtn.classList.toggle("active", !isDraft);
    archiveTabBtn.setAttribute("aria-selected", !isDraft ? "true" : "false");
    syncRollingTabIndicator(subtabBar);
    draftPanel.hidden = !isDraft;
    archivePanel.hidden = isDraft;
    if (notify && typeof onTabChange === "function") {
      onTabChange(nextTab);
    }
    if (!isDraft) {
      ensureArchiveLoaded();
    }
  };

  draftTabBtn.addEventListener("click", () => activateTab("draft"));
  archiveTabBtn.addEventListener("click", () => activateTab("archive"));
  subtabBar.addEventListener("keydown", (e) => {
    if (!["ArrowRight", "ArrowLeft", "Home", "End"].includes(e.key)) return;
    const tabs = Array.from(subtabBar.querySelectorAll(".workspace-subtab-btn:not(:disabled)"));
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

  const renderOpsList = () => {
    const heading = document.getElementById("ds-ops-heading");
    if (heading) heading.textContent = `2. Operations (${studioOps.length})`;
    const host = document.getElementById("ds-ops-list");
    if (!host) return;
    const opCards = studioOps.map((op, idx) => {
      const rawText =
        Array.isArray(studioOpRawTexts) && typeof studioOpRawTexts[idx] === "string"
          ? studioOpRawTexts[idx]
          : JSON.stringify(op, null, 2);
      const ta = el("textarea", { class: "textarea-input ds-op-json", dataset: { idx } }, rawText);
      ta.addEventListener("input", () => {
        if (!Array.isArray(studioOpRawTexts) || studioOpRawTexts.length !== studioOps.length) {
          studioOpRawTexts = studioOps.map((item) => JSON.stringify(item, null, 2));
        }
        studioOpRawTexts[idx] = ta.value;
        try {
          studioOps[idx] = JSON.parse(ta.value);
        } catch {
          // Keep last valid object while user is mid-edit
        }
      });
      return el(
        "div",
        { class: "ds-op-card" },
        el(
          "div",
          { class: "btn-row", style: "justify-content:space-between; margin-bottom:4px;" },
          el("span", { class: "pill pill-info" }, `#${idx + 1} ${op.op}`),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-xs ds-del-op",
              dataset: { idx },
              onClick: () => {
                syncTextareasIntoStudioOps();
                studioOps.splice(idx, 1);
                if (Array.isArray(studioOpRawTexts)) studioOpRawTexts.splice(idx, 1);
                renderOpsList();
              },
            },
            "Remove"
          )
        ),
        ta
      );
    });
    replaceChildrenSafe(host, opCards);
  };

  renderOpsList();

  document.getElementById("ds-target-graph")?.addEventListener("change", (e) => {
    studioDraftForm.targetGraph = e.target.value;
  });
  document.getElementById("ds-actor")?.addEventListener("change", (e) => {
    studioDraftForm.actor = e.target.value;
  });
  document.getElementById("ds-source-chat")?.addEventListener("input", (e) => {
    studioDraftForm.sourceChat = e.target.value;
  });
  document.getElementById("ds-summary")?.addEventListener("input", (e) => {
    studioDraftForm.summary = e.target.value;
  });
  document.getElementById("ds-auto-canon")?.addEventListener("change", (e) => {
    studioDraftForm.autoCanon = Boolean(e.target.checked);
  });
  document.getElementById("ds-add-op-kind")?.addEventListener("change", (e) => {
    studioDraftForm.addOpKind = e.target.value;
  });

  if (lastCompiled && (!lastCompiledTargetGraph || lastCompiledTargetGraph === selectedTargetSlug)) {
    renderValidationResult(document.getElementById("ds-output"), lastCompiled, {
      onPreviewOnCanvas,
    });
  }

  if (activeSlug) {
    const slider = document.getElementById("delta-scrubber");
    const valEl = document.getElementById("scrubber-val");
    const prevEl = document.getElementById("scrubber-preview");
    let lastSnapshot = null;
    let debounceTimer = null;

    const fetchPreview = async (k) => {
      try {
        const snap = await api.replay(activeSlug, k);
        lastSnapshot = snap;
        if (prevEl) {
          prevEl.textContent = `Snapshot @ delta ${k}/${deltas.length}: ${snap.meta.node_count} nodes · ${snap.meta.edge_count} edges · ${snap.meta.conflict_count} conflicts`;
        }
        return snap;
      } catch (err) {
        if (prevEl) prevEl.textContent = `Replay error: ${err.message}`;
        return null;
      }
    };

    slider?.addEventListener("input", () => {
      const k = Number(slider.value);
      if (valEl) valEl.textContent = `Step ${k} / ${deltas.length}`;
      if (debounceTimer) clearTimeout(debounceTimer);
      debounceTimer = setTimeout(() => fetchPreview(k), 120);
    });

    document.getElementById("btn-apply-replay")?.addEventListener("click", async () => {
      const k = Number(slider?.value ?? deltas.length);
      const snap = lastSnapshot && lastSnapshot.delta_k === k ? lastSnapshot : await fetchPreview(k);
      if (snap && typeof onOpenReplay === "function") {
        onOpenReplay(snap);
      }
    });
  }

  document.getElementById("ds-add-op-btn")?.addEventListener("click", () => {
    syncTextareasIntoStudioOps();
    const kind = document.getElementById("ds-add-op-kind").value;
    const nextOp = structuredClone(OP_TEMPLATES[kind]);
    studioOps.push(nextOp);
    if (Array.isArray(studioOpRawTexts)) {
      studioOpRawTexts.push(JSON.stringify(nextOp, null, 2));
    }
    renderOpsList();
  });

  document.getElementById("ds-validate-btn")?.addEventListener("click", async () => {
    const out = document.getElementById("ds-output");
    const parsedOps = [];
    try {
      const textareas = document.querySelectorAll(".ds-op-json");
      studioOpRawTexts = Array.from(textareas, (ta) => ta.value);
      textareas.forEach((ta, i) => {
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
    studioDraftForm.targetGraph = payload.target_graph;
    studioDraftForm.actor = payload.actor;
    studioDraftForm.sourceChat = payload.source_chat;
    studioDraftForm.summary = payload.summary;
    studioDraftForm.autoCanon = payload.auto_canonicalize_symmetric;

    try {
      const res = await api.validateDeltaDraft(payload);
      lastCompiled = res;
      lastCompiledTargetGraph = payload.target_graph;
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
      renderValidationResult(out, res, { onPreviewOnCanvas });
    } catch (err) {
      appState.deltaPreviewDiff = null;
      clearDeltaPreviewDiff();
      replaceChildrenSafe(
        out,
        el("div", { class: "pill pill-fail ds-status-pill" }, `Validation failed: ${err.message}`)
      );
    }
  });

  if (initialTab === "archive") {
    await ensureArchiveLoaded();
  }
}
