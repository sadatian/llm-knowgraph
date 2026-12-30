//! Graph Science & Epistemic Insights workspace view for KnowGraph v5.

import { el, replaceChildrenSafe } from "./safe_dom.js";

const CONF_LABELS = ["0.00–0.39", "0.40–0.59", "0.60–0.79", "0.80–1.00"];

function pctWidth(val, max) {
  if (!max || val <= 0) return "0%";
  return `${Math.max(3, Math.round((val / max) * 100))}%`;
}

function makeBarRow(label, count, max, color = "") {
  const fill = el("div", { class: "bar-fill" });
  fill.style.setProperty("--pct", pctWidth(count, max));
  if (color) fill.style.backgroundColor = color;
  return el(
    "div",
    { class: "bar-row" },
    el("span", { class: "wrap-any" }, label),
    el("div", { class: "bar-track" }, fill),
    el("span", { class: "tabular muted-note" }, Number(count || 0).toLocaleString()),
  );
}

export function renderInsightsView(
  container,
  { client, graphId = "", onFlyToNode, onIsolateCommunity } = {},
) {
  if (!container) return () => {};
  let cancelled = false;

  const subtitleEl = document.getElementById("insights-subtitle");
  if (!client || !graphId) {
    if (subtitleEl) subtitleEl.textContent = "";
    replaceChildrenSafe(
      container,
      el("div", { class: "empty-state" }, "Select a graph partition above to compute science & epistemic insights."),
    );
    return () => {
      cancelled = true;
    };
  }

  replaceChildrenSafe(container, el("div", { class: "empty-state" }, "Loading graph science metrics..."));

  client
    .insights(graphId)
    .then((data) => {
      if (cancelled) return;
      const sum = data?.summary || {};
      const cent = data?.centrality || {};
      const comms = Array.isArray(data?.communities) ? data.communities : [];
      const struct = data?.structural || {};
      const ep = data?.epistemic || {};

      if (subtitleEl) {
        subtitleEl.textContent = `${data.title || graphId} · density ${Number(sum.density ?? 0).toFixed(4)}`;
      }

      const fmtDate = (v) => {
        const s = String(v ?? "");
        if (/^\d{8}$/.test(s)) return `${s.slice(0, 4)}-${s.slice(4, 6)}-${s.slice(6, 8)}`;
        return s || "?";
      };
      const plural = (n, one, many = `${one}s`) => `${Number(n || 0).toLocaleString()} ${Number(n) === 1 ? one : many}`;

      // 1. KPI strip
      const kpiGrid = el(
        "div",
        { class: "kpi-grid" },
        [
          ["Nodes", Number(sum.node_count ?? 0).toLocaleString(), `${sum.wcc_count ?? 0} WCC (max ${sum.largest_wcc_size ?? 0})`],
          ["Edges", Number(sum.edge_count ?? 0).toLocaleString(), `${Number(sum.active_edge_count ?? 0).toLocaleString()} active`],
          ["Communities", String(sum.community_count ?? 0), `Modularity Q = ${Number(sum.modularity ?? 0).toFixed(4)}`],
          ["Avg Clustering", Number(sum.avg_clustering ?? 0).toFixed(4), plural(sum.triangle_count ?? 0, "triangle")],
          ["Resilience", String(sum.articulation_count ?? 0), plural(sum.bridge_count ?? 0, "bridge")],
          ["Contradictions", String(sum.contradiction_count ?? 0), plural(sum.open_conflict_count ?? 0, "open conflict")],
        ].map(([label, val, sub]) =>
          el(
            "div",
            { class: "kpi-card" },
            el("div", { class: "kpi-label" }, label),
            el("div", { class: "kpi-value" }, val),
            el("div", { class: "muted-note" }, sub),
          ),
        ),
      );

      // 2. Centrality leaderboard card with switcher
      let metric = "pagerank";
      const centListHost = el("div", { class: "rank-list" });
      const centTabs = el("div", { class: "chip-group" });
      const renderCent = () => {
        replaceChildrenSafe(
          centTabs,
          [
            ["pagerank", "PageRank"],
            ["betweenness", "Betweenness"],
            ["degree", "Degree"],
          ].map(([key, lbl]) =>
            el(
              "button",
              {
                type: "button",
                class: "chip",
                "aria-pressed": String(metric === key),
                onClick: () => {
                  metric = key;
                  renderCent();
                },
              },
              lbl,
            ),
          ),
        );
        const rows = Array.isArray(cent[metric]) ? cent[metric].slice(0, 15) : [];
        if (!rows.length) {
          replaceChildrenSafe(centListHost, el("p", { class: "muted-note" }, "No centrality scores available."));
          return;
        }
        replaceChildrenSafe(
          centListHost,
          rows.map((item, idx) => {
            const scoreStr =
              metric === "degree"
                ? `deg ${item.degree ?? 0}`
                : metric === "betweenness"
                  ? Number(item.betweenness ?? 0).toFixed(4)
                  : Number(item.pagerank ?? 0).toFixed(5);
            return el(
              "button",
              {
                type: "button",
                class: "rank-item",
                onClick: () => onFlyToNode?.(graphId, item.id),
              },
              el(
                "span",
                { class: "wrap-any" },
                el("span", { class: "muted-note tabular" }, `${idx + 1}. `),
                el("strong", null, item.label || item.id),
                " ",
                el("span", { class: "pill" }, item.type || "node"),
              ),
              el("span", { class: "mono tabular muted-note" }, scoreStr),
            );
          }),
        );
      };
      renderCent();
      const centralityCard = el(
        "div",
        { class: "card" },
        el("h3", { class: "card-title" }, "Centrality Leaderboard"),
        el("div", { class: "data-toolbar" }, centTabs),
        centListHost,
      );

      // 3. Louvain communities card
      const commCard = el(
        "div",
        { class: "card" },
        el("h3", { class: "card-title" }, `Louvain Communities (${comms.length})`),
        comms.length
          ? el(
              "div",
              { class: "rank-list" },
              comms.slice(0, 18).map((c) => {
                const tops = (c.top_nodes || [])
                  .slice(0, 3)
                  .map((n) => n.label || n.id)
                  .join(", ");
                return el(
                  "button",
                  {
                    type: "button",
                    class: "rank-item",
                    onClick: () => onIsolateCommunity?.(graphId, c.id),
                  },
                  el(
                    "div",
                    { class: "wrap-any" },
                    el("strong", null, `Community #${c.id}`),
                    tops ? el("div", { class: "muted-note" }, tops) : null,
                  ),
                  el("span", { class: "pill pill-info tabular" }, plural(c.size, "node")),
                );
              }),
            )
          : el("p", { class: "muted-note" }, "No communities detected."),
      );

      // 4. Structural resilience card
      const artPts = Array.isArray(struct.articulation_points) ? struct.articulation_points : [];
      const bridges = Array.isArray(struct.bridges) ? struct.bridges : [];
      const structCard = el(
        "div",
        { class: "card" },
        el("h3", { class: "card-title" }, "Structural Resilience (Tarjan)"),
        el("h4", { class: "panel-title" }, `Articulation Points (${artPts.length})`),
        artPts.length
          ? el(
              "div",
              { class: "rank-list" },
              artPts.slice(0, 10).map((ap) =>
                el(
                  "button",
                  {
                    type: "button",
                    class: "rank-item",
                    onClick: () => onFlyToNode?.(graphId, ap.id),
                  },
                  el("span", { class: "wrap-any" }, ap.label || ap.id),
                  el("span", { class: "muted-note tabular" }, `deg ${ap.degree ?? 0}`),
                ),
              ),
            )
          : el("p", { class: "muted-note" }, "No single-point-of-failure nodes."),
        el("h4", { class: "panel-title" }, `Bridge Edges (${bridges.length})`),
        bridges.length
          ? el(
              "div",
              { class: "rank-list" },
              bridges.slice(0, 8).map((br) =>
                el(
                  "div",
                  { class: "rank-item" },
                  el("span", { class: "wrap-any mono" }, `${br.src} —${br.rel}→ ${br.dst}`),
                  typeof br.confidence === "number"
                    ? el("span", { class: "muted-note tabular" }, `${Math.round(br.confidence * 100)}%`)
                    : null,
                ),
              ),
            )
          : el("p", { class: "muted-note" }, "No critical bridge edges."),
      );

      // 5. Epistemic calibration & integrity card
      const bands = Array.isArray(ep.confidence_bands) ? ep.confidence_bands : [0, 0, 0, 0];
      const maxBand = Math.max(1, ...bands.map((v) => Number(v || 0)));
      const bandColors = ["#ef4444", "#f59e0b", "#38bdf8", "#34d399"];

      const tiers = Object.entries(ep.evidence_tier_counts || {});
      const maxTier = Math.max(1, ...tiers.map(([, v]) => Number(v || 0)));

      const issuesSummary = [
        ["Opposing polarity pairs", ep.opposing_polarity_pairs?.length ?? 0],
        ["Unflagged contradicts", ep.unflagged_contradicts?.length ?? 0],
        ["Supersession issues", ep.supersession_issues?.length ?? 0],
        ["Causal cycles", ep.causal_cycles?.length ?? 0],
        ["Calibration anomalies", ep.calibration_anomalies?.length ?? 0],
      ];

      const epCard = el(
        "div",
        { class: "card" },
        el("h3", { class: "card-title" }, "Epistemic Calibration & Integrity"),
        el("h4", { class: "panel-title" }, "Confidence Distribution"),
        CONF_LABELS.map((lbl, i) => makeBarRow(lbl, Number(bands[i] || 0), maxBand, bandColors[i])),
        tiers.length ? el("h4", { class: "panel-title" }, "Evidence Tiers") : null,
        tiers.map(([tier, cnt]) => makeBarRow(tier.replaceAll("_", " "), Number(cnt || 0), maxTier)),
        ep.min_valid_from || ep.max_valid_from
          ? el(
              "p",
              { class: "muted-note" },
              `Temporal span: ${fmtDate(ep.min_valid_from)} → ${fmtDate(ep.max_valid_from)}`,
            )
          : null,
        el("h4", { class: "panel-title" }, "Integrity Checks"),
        el(
          "div",
          { class: "kv-list" },
          issuesSummary.map(([lbl, cnt]) =>
            el(
              "div",
              { class: "field-inline" },
              el("span", null, lbl),
              el("span", { class: cnt > 0 ? "pill pill-warn tabular" : "pill pill-ok tabular" }, String(cnt)),
            ),
          ),
        ),
      );

      replaceChildrenSafe(
        container,
        kpiGrid,
        el("div", { class: "insights-grid" }, centralityCard, commCard, structCard, epCard),
      );
    })
    .catch((err) => {
      if (cancelled) return;
      replaceChildrenSafe(
        container,
        el("div", { class: "banner banner-error" }, err?.message || "Failed loading insights."),
      );
    });

  return () => {
    cancelled = true;
  };
}
