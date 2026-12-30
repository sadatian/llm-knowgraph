//! Keyboard-navigable BM25F Search modal (`<dialog id="search-modal">`).

import { el, replaceChildrenSafe } from "./safe_dom.js";

export function initSearchModal({ getClient, getGraphs, onSelectHit }) {
  const dlg = document.getElementById("search-modal");
  const openBtn = document.getElementById("btn-search");
  const closeBtn = document.getElementById("search-close-btn");
  const input = document.getElementById("search-input");
  const typeSel = document.getElementById("search-type-filter");
  const scopeSel = document.getElementById("search-scope-filter");
  const countEl = document.getElementById("search-count");
  const resultsEl = document.getElementById("search-results");
  if (!dlg || !input || !resultsEl) return { open() {}, refreshScopes() {} };

  let hits = [];
  let activeIdx = -1;
  let timer = 0;
  let seq = 0;

  const refreshScopes = () => {
    const graphs = getGraphs() || [];
    const prev = scopeSel.value;
    replaceChildrenSafe(
      scopeSel,
      el("option", { value: "" }, "All graphs"),
      graphs.map((g) => el("option", { value: g.graph_id, selected: prev === g.graph_id }, g.title || g.graph_id)),
    );
  };

  const renderHits = () => {
    if (!hits.length) {
      replaceChildrenSafe(resultsEl, el("div", { class: "empty-state" }, input.value.trim() ? "No matching records." : "Type a query (e.g. concept, alias, abbreviation like bc / because)."));
      return;
    }
    replaceChildrenSafe(
      resultsEl,
      hits.map((h, i) =>
        el(
          "button",
          {
            type: "button",
            role: "option",
            class: "search-hit",
            "aria-selected": String(i === activeIdx),
            onClick: () => chooseHit(h),
          },
          el(
            "div",
            { class: "search-hit-top" },
            el("span", null, h.label || h.record_id),
            el(
              "span",
              { class: "btn-row" },
              el("span", { class: "pill pill-info" }, h.record_type),
              el("span", { class: "pill" }, h.graph_id),
              el("span", { class: "muted-note tabular" }, Number(h.score || 0).toFixed(2)),
            ),
          ),
          el("div", { class: "muted-note wrap-any" }, h.summary_snippet || h.record_id),
        ),
      ),
    );
  };

  const chooseHit = (h) => {
    dlg.close();
    onSelectHit?.(h);
  };

  const runSearch = async () => {
    const client = getClient();
    if (!client) return;
    const q = input.value.trim();
    if (!q) {
      hits = []; activeIdx = -1;
      countEl.textContent = "Type to search";
      renderHits();
      return;
    }
    const mySeq = ++seq;
    countEl.textContent = "Searching...";
    try {
      const res = await client.search({
        q,
        graph: scopeSel.value || "",
        record_type: typeSel.value || "",
        limit: 40,
      });
      if (mySeq !== seq) return;
      hits = Array.isArray(res?.hits) ? res.hits : [];
      activeIdx = hits.length ? 0 : -1;
      countEl.textContent = `${hits.length} hit(s)`;
      renderHits();
    } catch (err) {
      if (mySeq !== seq) return;
      countEl.textContent = err?.message || "Search error";
    }
  };

  const scheduleSearch = () => {
    clearTimeout(timer);
    timer = setTimeout(runSearch, 110);
  };

  const open = () => {
    refreshScopes();
    if (!dlg.open) dlg.showModal();
    input.focus();
    input.select();
    renderHits();
  };

  openBtn?.addEventListener("click", open);
  closeBtn?.addEventListener("click", () => dlg.close());
  input.addEventListener("input", scheduleSearch);
  typeSel?.addEventListener("change", runSearch);
  scopeSel?.addEventListener("change", runSearch);
  input.addEventListener("keydown", (ev) => {
    if (ev.key === "ArrowDown" && hits.length) {
      ev.preventDefault();
      activeIdx = Math.min(hits.length - 1, activeIdx + 1);
      renderHits();
      resultsEl.children[activeIdx]?.scrollIntoView({ block: "nearest" });
    } else if (ev.key === "ArrowUp" && hits.length) {
      ev.preventDefault();
      activeIdx = Math.max(0, activeIdx - 1);
      renderHits();
      resultsEl.children[activeIdx]?.scrollIntoView({ block: "nearest" });
    } else if (ev.key === "Enter" && activeIdx >= 0 && hits[activeIdx]) {
      ev.preventDefault();
      chooseHit(hits[activeIdx]);
    }
  });

  window.addEventListener("keydown", (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "k") {
      ev.preventDefault();
      open();
    }
  });

  return { open, refreshScopes };
}
