// Lazy-hydrated Right Inspector (instant slim preview + O(1) SQLite hydration + Structured Tables + Incident Edges + Raw JSONL)

import { api } from "./api.js";
import { appState } from "./state.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";

function renderExternalIdsCard(extIds) {
  if (!extIds || typeof extIds !== "object" || Object.keys(extIds).length === 0) return null;
  const rows = Object.entries(extIds).map(([k, v]) => {
    const s = String(v ?? "");
    const valNode = /^https?:\/\//i.test(s)
      ? el(
          "a",
          {
            href: s,
            target: "_blank",
            rel: "noopener noreferrer",
            class: "accent-text",
          },
          s
        )
      : s;
    return el("tr", null, el("td", null, String(k)), el("td", null, valNode));
  });
  return el(
    "div",
    { class: "meta-card" },
    el("div", { class: "section-title" }, "External IDs"),
    el("div", { className: "kv-table-wrap" }, el("table", { class: "kv-table" }, rows))
  );
}

function renderMetricsTable(title, items) {
  if (!Array.isArray(items) || items.length === 0) return null;
  const rows = items.map((m) => {
    const name = m?.name ?? m?.metric ?? "—";
    const val = m?.value ?? "—";
    const unit = m?.unit ?? "";
    const cond = m?.conditions ?? m?.range ?? "";
    return el(
      "tr",
      null,
      el("td", null, el("strong", null, String(name))),
      el("td", null, `${String(val)} ${String(unit)}`),
      el("td", { class: "muted-note" }, String(cond))
    );
  });
  return el(
    "div",
    { class: "meta-card" },
    el("div", { class: "section-title" }, `${String(title)} (${items.length})`),
    el(
      "div",
      { className: "kv-table-wrap" },
      el(
        "table",
        { class: "kv-table" },
        el(
          "tr",
          null,
          el("th", null, "Metric"),
          el("th", null, "Value"),
          el("th", null, "Conditions / Range")
        ),
        rows
      )
    )
  );
}

function renderPropsEl(props) {
  if (!props || typeof props !== "object") {
    return el("div", { class: "muted-note" }, "No extra properties.");
  }
  const filtered = Object.entries(props).filter(
    ([k]) => !["external_ids", "metrics", "quantifiers", "xrefs"].includes(k)
  );
  if (filtered.length === 0) {
    return el("div", { class: "muted-note" }, "No additional properties.");
  }
  const rows = filtered.map(([k, v]) => {
    const rendered =
      typeof v === "object"
        ? el("pre", { class: "code-block" }, JSON.stringify(v, null, 2))
        : String(v ?? "");
    return el("tr", null, el("td", null, String(k)), el("td", null, rendered));
  });
  return el("div", { className: "kv-table-wrap" }, el("table", { class: "kv-table" }, rows));
}

export function clearInspector() {
  const body = document.getElementById("inspector-body");
  const title = document.getElementById("inspector-title");
  if (title) title.textContent = "Inspector";
  if (body) {
    replaceChildrenSafe(
      body,
      el(
        "div",
        { class: "empty-state" },
        "Tap or click any graph hub, node, edge, or conflict to inspect full lazy-hydrated metadata, properties, metrics, incident edges, lineage, and raw JSONL."
      )
    );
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
  const auditPillClass = `pill pill-${hub.audit_status === "fail" ? "fail" : hub.audit_status === "warn" ? "warn" : "ok"}`;

  replaceChildrenSafe(
    body,
    el(
      "div",
      { class: "meta-card" },
      el("div", { class: "record-id" }, String(hub.id ?? "")),
      el("strong", null, String(hub.title ?? "")),
      el("div", { class: "muted-note" }, String(hub.domain ?? "")),
      el("p", { style: "margin:4px 0; line-height:1.45;" }, String(hub.summary ?? "")),
      el(
        "div",
        { class: "btn-row" },
        el(
          "span",
          { class: "pill pill-info" },
          `Folded: ${fc.nodes || 0}N / ${fc.edges || 0}E / ${fc.conflicts || 0}C`
        ),
        el("span", { class: "pill" }, `Canonical: ${cc.nodes || 0}N / ${cc.edges || 0}E`),
        el("span", { class: auditPillClass }, `Audit: ${String(hub.audit_status ?? "")}`)
      ),
      tags.length
        ? el("div", { class: "muted-note" }, el("strong", null, "Tags:"), ` ${tags.join(", ")}`)
        : null,
      hub.index_drift
        ? el(
            "div",
            { class: "pill pill-warn" },
            `Index drift: ${String(hub.index_drift_reason || "stale index.json")}`
          )
        : null,
      el(
        "div",
        { class: "btn-row", style: "margin-top:6px;" },
        el("button", { class: "btn btn-primary btn-sm", id: "btn-open-hub-graph" }, "Open Subgraph"),
        el("button", { class: "btn btn-sm", id: "btn-load-hub-raw" }, "View Raw _meta")
      ),
      el("div", { id: "hub-meta-extra" }),
      el("div", { id: "hub-raw-slot" })
    )
  );

  document.getElementById("btn-open-hub-graph")?.addEventListener("click", () => onOpenGraph(hub.id));
  document.getElementById("btn-load-hub-raw")?.addEventListener("click", async () => {
    const slot = document.getElementById("hub-raw-slot");
    replaceChildrenSafe(slot, el("div", { class: "muted-note" }, "Loading raw _meta line..."));
    try {
      const raw = await api.raw(hub.id, "graph", 1, 1);
      const text = (raw.lines || []).map((l) => `${l.line}: ${l.text}`).join("\n");
      replaceChildrenSafe(slot, el("pre", { class: "code-block" }, text || "(unavailable)"));
    } catch (err) {
      replaceChildrenSafe(slot, el("div", { class: "pill pill-fail" }, String(err.message ?? "")));
    }
  });
  try {
    const hydrated = await api.record(hub.id, "_meta", "folded");
    if (reqId !== _inspectReqSeq) return;
    const m = hydrated.record || {};
    const extra = document.getElementById("hub-meta-extra");
    if (extra) {
      replaceChildrenSafe(
        extra,
        el(
          "div",
          { className: "kv-table-wrap" },
          el(
            "table",
            { class: "kv-table", style: "margin-top:8px;" },
            el("tr", null, el("td", null, "schema_version"), el("td", null, String(m.schema_version || "1.1.1"))),
            el("tr", null, el("td", null, "created_at"), el("td", null, String(m.created_at || "—"))),
            el("tr", null, el("td", null, "updated_at"), el("td", null, String(m.updated_at || hub.updated_at || "—"))),
            el(
              "tr",
              null,
              el("td", null, "origin"),
              el("td", null, `${String(hydrated.origin_file ?? "")}:${String(hydrated.origin_line ?? "")}`)
            )
          )
        )
      );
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
    slimData?.type ? el("span", { class: "pill pill-info" }, String(slimData.type)) : null,
    slimData?.rel ? el("span", { class: "pill pill-info" }, String(slimData.rel)) : null,
    slimData?.status ? el("span", { class: "pill" }, String(slimData.status)) : null,
    slimData?.polarity ? el("span", { class: "pill" }, String(slimData.polarity)) : null,
    slimData?.delta_state ? el("span", { class: "pill" }, `Δ:${String(slimData.delta_state)}`) : null,
    typeof slimData?.degree === "number" ? el("span", { class: "pill" }, `deg:${slimData.degree}`) : null,
  ].filter(Boolean);

  replaceChildrenSafe(
    body,
    el(
      "div",
      { class: "meta-card" },
      el("div", { class: "record-id" }, String(recordId ?? "")),
      el("strong", null, String(slimData?.label || recordId || "")),
      previewBadges.length ? el("div", { class: "btn-row" }, previewBadges) : null,
      el("div", { class: "muted-note" }, "Hydrating full metadata from SQLite...")
    )
  );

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

    const edgeEndpointsCard =
      hydrated.record_type === "edge"
        ? el(
            "div",
            { class: "meta-card" },
            el("div", { class: "section-title" }, "Edge Endpoints"),
            el(
              "div",
              { class: "btn-row" },
              el("span", { class: "muted-note" }, "src:"),
              el(
                "button",
                { class: "btn btn-xs local-jump", "data-id": String(rec.src || ""), "data-rtype": "node" },
                String(rec.src || "—")
              ),
              el("span", { class: "muted-note" }, "→ dst:"),
              el(
                "button",
                { class: "btn btn-xs local-jump", "data-id": String(rec.dst || ""), "data-rtype": "node" },
                String(rec.dst || "—")
              )
            ),
            rec.superseded_by
              ? el(
                  "div",
                  { class: "muted-note", style: "margin-top:4px;" },
                  el("strong", null, "superseded_by:"),
                  " ",
                  el(
                    "button",
                    { class: "btn btn-xs local-jump", "data-id": String(rec.superseded_by), "data-rtype": "edge" },
                    String(rec.superseded_by)
                  )
                )
              : null
          )
        : null;

    const conflictDetailsCard =
      hydrated.record_type === "conflict"
        ? el(
            "div",
            { class: "meta-card" },
            el("div", { class: "section-title" }, "Conflict References & Resolution"),
            conflictRefs.length
              ? el(
                  "div",
                  { class: "btn-row" },
                  conflictRefs.map((r) =>
                    el(
                      "button",
                      {
                        class: "btn btn-xs local-jump",
                        "data-id": String(r ?? ""),
                        "data-rtype": String(r).startsWith("edge:") ? "edge" : "node",
                      },
                      String(r ?? "")
                    )
                  )
                )
              : el("div", { class: "muted-note" }, "No refs listed."),
            rec.resolved_at || rec.resolution_note || rec.resolved_by
              ? el(
                  "div",
                  { className: "kv-table-wrap" },
                  el(
                    "table",
                    { class: "kv-table", style: "margin-top:6px;" },
                    el("tr", null, el("td", null, "resolved_at"), el("td", null, String(rec.resolved_at || "—"))),
                    el("tr", null, el("td", null, "resolved_by"), el("td", null, String(rec.resolved_by || "—"))),
                    el("tr", null, el("td", null, "resolution_note"), el("td", null, String(rec.resolution_note || "—")))
                  )
                )
              : null
          )
        : null;

    const xrefCard = xrefs.length
      ? el(
          "div",
          { class: "meta-card" },
          el("div", { class: "section-title" }, "Cross-Graph Links (xrefs)"),
          el(
            "div",
            { class: "btn-row" },
            xrefs.map((x) =>
              el("button", { class: "btn btn-xs xref-jump", "data-xref": String(x ?? "") }, String(x ?? ""))
            )
          )
        )
      : null;

    const incidentCard = incidentEdges.length
      ? el(
          "div",
          { class: "meta-card" },
          el("div", { class: "section-title" }, `Incident Edges (${incidentEdges.length})`),
          el(
            "div",
            { class: "inspector-edges-list" },
            incidentEdges.map((ie) =>
              el(
                "div",
                { class: "inspector-edge-row" },
                el("span", { class: "pill" }, `${ie.direction === "out" ? "→" : "←"} ${String(ie.rel ?? "")}`),
                ie.polarity === "refuted" ? el("span", { class: "pill pill-fail" }, "refuted") : null,
                el(
                  "button",
                  { class: "btn btn-xs local-jump", "data-id": String(ie.other_id ?? ""), "data-rtype": "node" },
                  String(ie.other_id ?? "")
                ),
                el(
                  "button",
                  {
                    class: "btn btn-xs local-jump",
                    "data-id": String(ie.id ?? ""),
                    "data-rtype": "edge",
                    title: "Inspect edge",
                  },
                  "edge"
                )
              )
            )
          )
        )
      : null;

    const lineageCard = lineage.length
      ? el(
          "div",
          { class: "meta-card" },
          el("div", { class: "section-title" }, `Delta Lineage (${lineage.length})`),
          lineage.map((l) =>
            el(
              "div",
              { class: "muted-note inspector-edge-row" },
              el("span", { class: "pill pill-info" }, String(l.op ?? "")),
              el("span", { class: "pill" }, String(l.outcome ?? "")),
              el("div", null, `${String(l.delta_file ?? "")}:${String(l.line ?? "")} · ${String(l.ts ?? "")}`),
              el("div", null, String(l.reason ?? ""))
            )
          )
        )
      : null;

    const statusPillClass = `pill pill-${rec.status === "active" ? "ok" : rec.status === "disputed" ? "warn" : "fail"}`;

    replaceChildrenSafe(
      body,
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "record-id" }, String(hydrated.record_id ?? "")),
        el("strong", null, String(rec.label || rec.rel || rec.kind || hydrated.record_id || "")),
        el(
          "div",
          { class: "btn-row" },
          el("span", { class: "pill pill-info" }, String(rec.type || rec.rel || rec.kind || hydrated.record_type || "")),
          el("span", { class: statusPillClass }, String(rec.status || "n/a")),
          rec.polarity
            ? el(
                "span",
                { class: `pill pill-${rec.polarity === "refuted" ? "fail" : "ok"}` },
                String(rec.polarity)
              )
            : null,
          el("span", { class: "pill" }, `Δ:${String(hydrated.delta_state ?? "")}`)
        ),
        rec.summary ? el("p", { style: "margin:4px 0; line-height:1.45;" }, String(rec.summary)) : null,
        rec.note ? el("p", { style: "margin:4px 0; line-height:1.45;" }, String(rec.note)) : null,
        aliases.length
          ? el("div", { class: "muted-note" }, el("strong", null, "Aliases:"), ` ${aliases.join(", ")}`)
          : null
      ),
      edgeEndpointsCard,
      conflictDetailsCard,
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, "Provenance & Bitemporal"),
        el(
          "div",
          { className: "kv-table-wrap" },
          el(
            "table",
            { class: "kv-table" },
            el("tr", null, el("td", null, "source"), el("td", null, String(rec.source || "—"))),
            el("tr", null, el("td", null, "confidence"), el("td", null, String(rec.confidence ?? "—"))),
            el("tr", null, el("td", null, "evidence_tier"), el("td", null, String(rec.evidence_tier || "—"))),
            el("tr", null, el("td", null, "valid_from"), el("td", null, String(rec.valid_from || "—"))),
            el("tr", null, el("td", null, "valid_to"), el("td", null, String(rec.valid_to || "null (current)"))),
            el("tr", null, el("td", null, "recorded_at"), el("td", null, String(rec.recorded_at || rec.created_at || "—"))),
            el("tr", null, el("td", null, "updated_at"), el("td", null, String(rec.updated_at || "—"))),
            el(
              "tr",
              null,
              el("td", null, "origin"),
              el("td", null, `${String(hydrated.origin_file ?? "")}:${String(hydrated.origin_line ?? "")}`)
            )
          )
        )
      ),
      renderExternalIdsCard(props.external_ids),
      renderMetricsTable("Metrics", props.metrics),
      renderMetricsTable("Quantifiers", props.quantifiers),
      xrefCard,
      incidentCard,
      el(
        "div",
        { class: "meta-card" },
        el("div", { class: "section-title" }, "Other Properties"),
        renderPropsEl(props)
      ),
      lineageCard,
      el(
        "div",
        { class: "meta-card" },
        el(
          "div",
          { class: "btn-row" },
          el("button", { class: "btn btn-xs", id: "btn-load-raw-jsonl" }, "View Raw JSONL"),
          el("button", { class: "btn btn-xs", id: "btn-copy-id" }, "Copy ID")
        ),
        el("div", { id: "raw-jsonl-slot" })
      )
    );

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
      replaceChildrenSafe(slot, el("div", { class: "muted-note" }, "Loading raw line from storage..."));
      try {
        const ln = Math.max(1, Number(hydrated.origin_line) || 1);
        const raw = await api.raw(slug, hydrated.origin_file, ln, ln);
        const text = (raw.lines || []).map((l) => `${l.line}: ${l.text}`).join("\n");
        replaceChildrenSafe(slot, el("pre", { class: "code-block" }, text || "(line unavailable)"));
      } catch (err) {
        replaceChildrenSafe(slot, el("div", { class: "pill pill-fail" }, String(err.message ?? "")));
      }
    });
  } catch (err) {
    if (reqId !== _inspectReqSeq) return;
    replaceChildrenSafe(
      body,
      el("div", { class: "meta-card" }, el("div", { class: "pill pill-fail" }, `Hydration error: ${String(err.message ?? "")}`))
    );
  }
}
