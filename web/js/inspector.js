//! Lazy, batched Record Inspector panel with copy confirmation and capped expandable relations.

import { el, replaceChildrenSafe } from "./safe_dom.js";

function formatValue(val) {
  if (val === null || val === undefined) return "—";
  if (typeof val === "object") return JSON.stringify(val);
  return String(val);
}

export function renderInspectorEmpty(container) {
  if (!container) return;
  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "empty-state" },
      el("p", { class: "panel-title" }, "Record Inspector"),
      el("p", { class: "muted-note" }, "Click any node on the canvas, or select a row in Data / Insights, to inspect provenance, analytics, and incident relations."),
    ),
  );
}

export function renderInspectorLoading(container, recordId) {
  if (!container) return;
  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "panel-section" },
      el("p", { class: "panel-title" }, "Loading record..."),
      el("p", { class: "insp-id" }, recordId || ""),
    ),
  );
}

export function renderInspectorError(container, recordId, message) {
  if (!container) return;
  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "panel-section" },
      el("p", { class: "panel-title" }, "Inspector"),
      el("p", { class: "insp-id" }, recordId || ""),
      el("div", { class: "banner banner-error" }, message || "Failed loading record."),
    ),
  );
}

export function renderInspectorRecord(container, payload, { onSelectNode, onRunEgo, onSetPathSrc, onSetPathDst, onCopy } = {}) {
  if (!container || !payload) return;
  const rec = payload.record || {};
  const rtype = payload.record_type || "record";
  const recordId = payload.record_id || rec.id || "unknown";
  const label = rec.label || rec.title || recordId;
  const metrics = payload.analytics || payload.metrics || null;
  const incident = Array.isArray(payload.incident_edges) ? payload.incident_edges : [];
  const totalIncident = payload.incident_edge_count ?? payload.incident_total ?? incident.length;

  const status = rec.status || "active";
  const pillClass = status === "active" ? "pill-ok" : status === "disputed" ? "pill-warn" : status === "retracted" ? "pill-fail" : "pill-info";

  const head = el(
    "div",
    { class: "panel-section" },
    el(
      "div",
      { class: "insp-head" },
      el(
        "div",
        null,
        el("h2", { class: "insp-label" }, label),
        el("div", { class: "insp-id" }, recordId),
      ),
      el("button", {
        type: "button",
        class: "btn btn-xs",
        onClick: async () => {
          try {
            await navigator.clipboard.writeText(recordId);
            onCopy?.(`Copied ${recordId}`);
          } catch {
            onCopy?.("Clipboard unavailable");
          }
        },
      }, "Copy ID"),
    ),
    el(
      "div",
      { class: "btn-row" },
      el("span", { class: "pill pill-info" }, rtype),
      rec.type ? el("span", { class: "pill" }, rec.type) : null,
      el("span", { class: `pill ${pillClass}` }, status),
      rec.evidence_tier ? el("span", { class: "pill" }, rec.evidence_tier) : null,
    ),
    rtype === "node"
      ? el(
          "div",
          { class: "btn-row" },
          el("button", { type: "button", class: "btn btn-xs btn-primary", onClick: () => onRunEgo?.(recordId) }, "Ego"),
          el("button", { type: "button", class: "btn btn-xs", onClick: () => onSetPathSrc?.(recordId) }, "Path From"),
          el("button", { type: "button", class: "btn btn-xs", onClick: () => onSetPathDst?.(recordId) }, "Path To"),
        )
      : null,
  );

  const summarySec = rec.summary
    ? el("div", { class: "panel-section" }, el("h3", { class: "panel-title" }, "Summary"), el("p", null, String(rec.summary)))
    : null;

  const metricsSec = metrics
    ? el(
        "div",
        { class: "panel-section" },
        el("h3", { class: "panel-title" }, "Graph Metrics"),
        el(
          "div",
          { class: "insp-metrics" },
          [
            ["Degree", metrics.degree ?? "—"],
            ["Community", metrics.community !== undefined ? `#${metrics.community}` : "—"],
            ["PageRank", typeof metrics.pagerank === "number" ? metrics.pagerank.toFixed(5) : "—"],
            ["Betweenness", typeof metrics.betweenness === "number" ? metrics.betweenness.toFixed(4) : "—"],
            ["Clustering", typeof metrics.clustering === "number" ? metrics.clustering.toFixed(3) : "—"],
            ["Confidence", typeof rec.confidence === "number" ? `${Math.round(rec.confidence * 100)}%` : "—"],
          ].map(([k, v]) =>
            el("div", { class: "metric-box" }, el("div", { class: "metric-box-label" }, k), el("div", { class: "metric-box-val" }, String(v))),
          ),
        ),
      )
    : null;

  let expanded = false;
  const relHost = el("div", { class: "rel-list" });
  const renderRels = () => {
    const slice = expanded ? incident : incident.slice(0, 12);
    replaceChildrenSafe(
      relHost,
      slice.map((edge) =>
        el(
          "button",
          {
            type: "button",
            class: "rel-row",
            onClick: () => onSelectNode?.(edge.other_id),
          },
          el(
            "div",
            { class: "btn-row" },
            el("span", { class: "pill pill-info" }, edge.direction === "in" ? `← ${edge.rel}` : edge.direction === "symmetric" ? `↔ ${edge.rel}` : `→ ${edge.rel}`),
            edge.polarity === "refuted" ? el("span", { class: "pill pill-fail" }, "refuted") : null,
            typeof edge.confidence === "number" ? el("span", { class: "muted-note tabular" }, `${Math.round(edge.confidence * 100)}%`) : null,
          ),
          el("span", null, edge.other_label || edge.other_id),
        ),
      ),
      incident.length > 12
        ? el("button", {
            type: "button",
            class: "btn btn-xs",
            onClick: () => { expanded = !expanded; renderRels(); },
          }, expanded ? "Show fewer" : `Show all ${incident.length} loaded (${totalIncident} total)`)
        : null,
    );
  };
  if (incident.length) renderRels();
  const relSec = incident.length
    ? el("div", { class: "panel-section" }, el("h3", { class: "panel-title" }, `Relations (${totalIncident})`), relHost)
    : null;

  const skipKeys = new Set(["record_type", "id", "label", "type", "status", "summary", "confidence", "evidence_tier"]);
  const kvEntries = Object.entries(rec).filter(([k]) => !skipKeys.has(k));
  const propsSec = el(
    "div",
    { class: "panel-section" },
    el("h3", { class: "panel-title" }, "Provenance & Properties"),
    el(
      "div",
      { class: "kv-list" },
      el("div", { class: "kv-row" }, el("span", { class: "kv-key" }, "Origin"), el("span", { class: "kv-val mono" }, `${payload.origin_file || "—"}:${payload.origin_line || 1}`)),
      kvEntries.map(([k, v]) => el("div", { class: "kv-row" }, el("span", { class: "kv-key" }, k), el("span", { class: "kv-val" }, formatValue(v)))),
    ),
  );

  replaceChildrenSafe(container, head, summarySec, metricsSec, relSec, propsSec);
}
