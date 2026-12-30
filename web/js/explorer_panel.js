//! Left Explorer Panel: layouts, Color-By, temporal as_of, entity/status/confidence filters,
//! k-hop Ego extraction, and Unweighted / Confidence-Weighted Shortest Path controls.

import { el, replaceChildrenSafe } from "./safe_dom.js";

const NODE_COLORS = {
  concept: "#38bdf8",
  claim: "#a78bfa",
  evidence: "#34d399",
  source: "#fbbf24",
  person: "#fb7185",
  organization: "#f97316",
  method: "#22d3ee",
  tool: "#818cf8",
  dataset: "#14b8a6",
  event: "#f472b6",
  metric: "#c084fc",
  location: "#4ade80",
};

const LAYOUTS = [
  ["force", "Force (Barnes-Hut)"],
  ["hierarchical", "Hierarchical (Sugiyama)"],
  ["radial", "Radial (Centrality)"],
  ["clustered", "Clustered (Louvain)"],
];

const COLOR_BY = [
  ["type", "Entity Type"],
  ["community", "Community (Louvain)"],
  ["pagerank", "PageRank"],
  ["betweenness", "Betweenness"],
  ["confidence", "Confidence"],
  ["status", "Status"],
];

const STATUSES = ["active", "disputed", "retracted", "superseded"];

export function renderExplorerPanel(container, state, actions) {
  if (!container) return;
  const topo = state.currentTopology;
  const presentTypes = topo?.typeNames || [];
  const nodeIds = topo?.nodes?.ids || [];

  const layoutSelect = el(
    "select",
    {
      id: "explorer-layout",
      class: "select select-sm",
      value: state.layout,
      onChange: (e) => actions.onLayoutChange(e.target.value),
    },
    LAYOUTS.map(([val, label]) => el("option", { value: val, selected: state.layout === val }, label)),
  );

  const colorSelect = el(
    "select",
    {
      id: "explorer-color-by",
      class: "select select-sm",
      onChange: (e) => actions.onColorByChange(e.target.value),
    },
    COLOR_BY.map(([val, label]) => el("option", { value: val, selected: state.colorBy === val }, label)),
  );

  const asOfInput = el("input", {
    id: "explorer-as-of",
    class: "input input-sm",
    type: "date",
    value: state.asOf || "",
    onChange: (e) => actions.onAsOfChange(e.target.value || ""),
  });

  const maxNodesSelect = el(
    "select",
    {
      id: "explorer-max-nodes",
      class: "select select-sm",
      onChange: (e) => actions.onMaxNodesChange(Number(e.target.value || 0)),
    },
    [
      [0, "All nodes"],
      [250, "Top 250"],
      [1000, "Top 1,000"],
      [2500, "Top 2,500"],
      [5000, "Top 5,000"],
    ].map(([val, label]) => el("option", { value: String(val), selected: state.maxNodes === val }, label)),
  );

  const confValueLabel = el("span", { class: "tabular muted-note" }, `${Math.round((state.minConfidence || 0) * 100)}%`);
  const confRange = el("input", {
    id: "explorer-min-conf",
    type: "range",
    min: "0",
    max: "1",
    step: "0.05",
    value: String(state.minConfidence || 0),
    onInput: (e) => {
      const v = Number(e.target.value);
      confValueLabel.textContent = `${Math.round(v * 100)}%`;
      actions.onMinConfidenceChange(v);
    },
  });

  const typeChips = presentTypes.map((t) => {
    const active = state.filterTypes.size === 0 || state.filterTypes.has(t);
    return el(
      "button",
      {
        type: "button",
        class: "chip",
        "aria-pressed": String(active),
        onClick: () => actions.onToggleType(t),
      },
      el("span", { class: "chip-dot", dataset: { type: t } }),
      t,
    );
  });
  // Color dots without inline style attribute? Use CSS rules or style prop via JS!
  typeChips.forEach((chip, i) => {
    const dot = chip.querySelector(".chip-dot");
    if (dot) dot.style.backgroundColor = NODE_COLORS[presentTypes[i]] || "#64748b";
  });

  const statusChips = STATUSES.map((st) => {
    const active = state.filterStatuses.size === 0 || state.filterStatuses.has(st);
    return el(
      "button",
      {
        type: "button",
        class: "chip",
        "aria-pressed": String(active),
        onClick: () => actions.onToggleStatus(st),
      },
      st,
    );
  });

  const egoCenterVal = state.egoCenter || state.selectedRecordId || "";
  const egoHopsSelect = el(
    "select",
    {
      id: "explorer-ego-hops",
      class: "select select-xs",
      onChange: (e) => actions.onEgoOptionsChange({ hops: Number(e.target.value) }),
    },
    [1, 2, 3, 4].map((h) => el("option", { value: String(h), selected: state.egoHops === h }, `${h} hop${h > 1 ? "s" : ""}`)),
  );
  const egoDirSelect = el(
    "select",
    {
      id: "explorer-ego-dir",
      class: "select select-xs",
      onChange: (e) => actions.onEgoOptionsChange({ direction: e.target.value }),
    },
    [["both", "Both"], ["out", "Out"], ["in", "In"]].map(([v, l]) =>
      el("option", { value: v, selected: state.egoDirection === v }, l),
    ),
  );

  const datalistId = "explorer-node-ids";
  const nodeDatalist = el(
    "datalist",
    { id: datalistId },
    nodeIds.slice(0, 600).map((id) => el("option", { value: id })),
  );

  const pathSrcInput = el("input", {
    id: "explorer-path-src",
    class: "input input-xs",
    type: "text",
    list: datalistId,
    placeholder: "Source node ID",
    value: state.pathSrc || "",
  });
  const pathDstInput = el("input", {
    id: "explorer-path-dst",
    class: "input input-xs",
    type: "text",
    list: datalistId,
    placeholder: "Target node ID",
    value: state.pathDst || "",
  });
  const pathWeightSelect = el(
    "select",
    { id: "explorer-path-weight", class: "select select-xs" },
    [
      ["unweighted", "Unweighted (BFS)"],
      ["confidence", "Confidence (Dijkstra)"],
    ].map(([v, l]) => el("option", { value: v, selected: state.pathWeight === v }, l)),
  );

  const pathDirCheck = el("input", {
    id: "explorer-path-directed",
    type: "checkbox",
    checked: Boolean(state.pathDirected),
  });

  replaceChildrenSafe(
    container,
    el(
      "div",
      { class: "panel-section" },
      el("h2", { class: "panel-title" }, "Layout & Encoding"),
      el("label", { class: "field", for: "explorer-layout" }, el("span", null, "Layout"), layoutSelect),
      el("label", { class: "field", for: "explorer-color-by" }, el("span", null, "Color by"), colorSelect),
      el("label", { class: "field", for: "explorer-max-nodes" }, el("span", null, "Node cap"), maxNodesSelect),
      el(
        "label",
        { class: "field", for: "explorer-as-of" },
        el("span", null, "Temporal slice (as_of)"),
        el("div", { class: "btn-row" }, asOfInput, state.asOf ? el("button", { type: "button", class: "btn btn-xs", onClick: () => actions.onAsOfChange("") }, "Clear") : null),
      ),
    ),
    el(
      "div",
      { class: "panel-section" },
      el("h2", { class: "panel-title" }, "Filters"),
      el("div", { class: "field-inline" }, el("label", { for: "explorer-min-conf" }, "Min confidence"), confValueLabel),
      confRange,
      presentTypes.length ? el("div", { class: "field" }, el("span", null, "Entity types"), el("div", { class: "chip-group" }, typeChips)) : null,
      el("div", { class: "field" }, el("span", null, "Status"), el("div", { class: "chip-group" }, statusChips)),
      state.isolatedCommunity !== null
        ? el(
            "button",
            {
              type: "button",
              class: "btn btn-xs btn-primary",
              onClick: () => actions.onClearCommunity(),
            },
            `Exit community #${state.isolatedCommunity}`,
          )
        : null,
    ),
    el(
      "div",
      { class: "panel-section" },
      el("h2", { class: "panel-title" }, "Ego Neighborhood"),
      el("div", { class: "btn-row" }, egoHopsSelect, egoDirSelect),
      el(
        "div",
        { class: "btn-row" },
        el("button", {
          type: "button",
          class: "btn btn-xs btn-primary",
          disabled: !egoCenterVal,
          onClick: () => actions.onRunEgo(egoCenterVal),
        }, "Focus Ego"),
        state.highlightNodes ? el("button", { type: "button", class: "btn btn-xs", onClick: () => actions.onClearHighlight() }, "Clear") : null,
      ),
      egoCenterVal ? el("p", { class: "muted-note mono wrap-any" }, `Center: ${egoCenterVal}`) : el("p", { class: "muted-note" }, "Select a node to extract its k-hop ego."),
    ),
    el(
      "div",
      { class: "panel-section" },
      el("h2", { class: "panel-title" }, "Shortest Path"),
      nodeDatalist,
      el("label", { class: "field", for: "explorer-path-src" }, el("span", null, "From"), pathSrcInput),
      el("label", { class: "field", for: "explorer-path-dst" }, el("span", null, "To"), pathDstInput),
      el("label", { class: "field", for: "explorer-path-weight" }, el("span", null, "Weighting"), pathWeightSelect),
      el("label", { class: "field-inline", for: "explorer-path-directed" }, el("span", null, "Directed edges only"), pathDirCheck),
      el(
        "button",
        {
          type: "button",
          class: "btn btn-xs btn-primary",
          onClick: () =>
            actions.onFindPath({
              src: pathSrcInput.value.trim(),
              dst: pathDstInput.value.trim(),
              weight: pathWeightSelect.value,
              directed: pathDirCheck.checked,
            }),
        },
        "Trace Path",
      ),
    ),
  );
}
