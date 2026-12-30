//! Zero-forced-reflow dynamic rolling selection indicator with roving tabindex keyboard navigation.

import { el } from "./safe_dom.js";

const controllers = new WeakMap();
const DEFAULT_TAB_SELECTOR = '[role="tab"]';

function findActiveTab(tablistEl, tabSelector) {
  return (
    tablistEl.querySelector(`${tabSelector}[aria-selected="true"]`) ||
    tablistEl.querySelector(`${tabSelector}.active`)
  );
}

function isTablistVisible(tablistEl) {
  if (!tablistEl || !tablistEl.isConnected) return false;
  if (tablistEl.hidden || tablistEl.classList.contains("hidden")) return false;
  return tablistEl.offsetWidth > 0 && tablistEl.offsetHeight > 0;
}

export function syncRollingTabIndicator(tablistEl, { immediate = false } = {}) {
  if (!tablistEl) return false;
  const state = controllers.get(tablistEl);
  if (!state) return false;
  if (!tablistEl.isConnected) { state.destroy(); return false; }

  const { indicator, tabSelector } = state;
  const activeTab = findActiveTab(tablistEl, tabSelector);
  if (!activeTab || !isTablistVisible(tablistEl)) {
    tablistEl.classList.remove("has-indicator-visible");
    return false;
  }

  const containerRect = tablistEl.getBoundingClientRect();
  const tabRect = activeTab.getBoundingClientRect();
  if (tabRect.width <= 0 || tabRect.height <= 0) {
    tablistEl.classList.remove("has-indicator-visible");
    return false;
  }

  const x = tabRect.left - containerRect.left + tablistEl.scrollLeft - tablistEl.clientLeft;
  const y = tabRect.top - containerRect.top + tablistEl.scrollTop - tablistEl.clientTop;
  const snap = Boolean(immediate) || !state.ready;

  if (snap) tablistEl.classList.remove("has-indicator-ready");
  indicator.style.setProperty("--tab-ind-x", `${x.toFixed(2)}px`);
  indicator.style.setProperty("--tab-ind-y", `${y.toFixed(2)}px`);
  indicator.style.setProperty("--tab-ind-w", `${tabRect.width.toFixed(2)}px`);
  indicator.style.setProperty("--tab-ind-h", `${tabRect.height.toFixed(2)}px`);
  tablistEl.classList.add("has-indicator-visible");

  if (snap) {
    if (state.readyRafId) cancelAnimationFrame(state.readyRafId);
    // Double-rAF commits snapped coordinates without forcing synchronous layout reflow.
    state.readyRafId = requestAnimationFrame(() => {
      state.readyRafId = requestAnimationFrame(() => {
        state.readyRafId = 0;
        if (!tablistEl.isConnected) return;
        state.ready = true;
        tablistEl.classList.add("has-indicator-ready");
      });
    });
  }
  return true;
}

export function initRollingTabIndicator(tablistEl, options = {}) {
  if (!tablistEl) return null;
  const existing = controllers.get(tablistEl);
  if (existing) {
    syncRollingTabIndicator(tablistEl, { immediate: true });
    return existing.handle;
  }

  const tabSelector = options.tabSelector || DEFAULT_TAB_SELECTOR;
  let indicator = tablistEl.querySelector(":scope > .tab-roll-indicator");
  if (!indicator) {
    indicator = el("span", { class: "tab-roll-indicator", "aria-hidden": "true" });
    tablistEl.prepend(indicator);
  }
  tablistEl.classList.add("has-rolling-indicator");

  const onKeyDown = (ev) => {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(ev.key)) return;
    const tabs = Array.from(tablistEl.querySelectorAll(tabSelector)).filter((t) => !t.disabled);
    if (!tabs.length) return;
    const cur = tabs.indexOf(document.activeElement);
    let nextIdx = cur >= 0 ? cur : 0;
    if (ev.key === "ArrowRight") nextIdx = (nextIdx + 1) % tabs.length;
    else if (ev.key === "ArrowLeft") nextIdx = (nextIdx - 1 + tabs.length) % tabs.length;
    else if (ev.key === "Home") nextIdx = 0;
    else if (ev.key === "End") nextIdx = tabs.length - 1;
    ev.preventDefault();
    tabs.forEach((t, i) => { t.tabIndex = i === nextIdx ? 0 : -1; });
    tabs[nextIdx].focus();
    tabs[nextIdx].click();
  };
  tablistEl.addEventListener("keydown", onKeyDown);

  const state = {
    indicator,
    tabSelector,
    ready: false,
    readyRafId: 0,
    syncRafId: 0,
    ro: null,
    mo: null,
    handle: null,
    destroy() {
      if (state.readyRafId) cancelAnimationFrame(state.readyRafId);
      if (state.syncRafId) cancelAnimationFrame(state.syncRafId);
      state.ro?.disconnect();
      state.mo?.disconnect();
      tablistEl.removeEventListener("keydown", onKeyDown);
      controllers.delete(tablistEl);
    },
  };

  const scheduleSync = (immediate = true) => {
    if (!tablistEl.isConnected) { state.destroy(); return; }
    if (state.syncRafId) return;
    state.syncRafId = requestAnimationFrame(() => {
      state.syncRafId = 0;
      syncRollingTabIndicator(tablistEl, { immediate });
    });
  };

  if (typeof ResizeObserver === "function") {
    state.ro = new ResizeObserver(() => scheduleSync(true));
    state.ro.observe(tablistEl);
    tablistEl.querySelectorAll(tabSelector).forEach((t) => state.ro.observe(t));
  }

  if (typeof MutationObserver === "function") {
    state.mo = new MutationObserver((mutations) => {
      let anim = false;
      for (const m of mutations) {
        if (m.target === indicator) continue;
        if (m.type === "attributes" && m.attributeName === "aria-selected") {
          anim = true;
          const tabs = tablistEl.querySelectorAll(tabSelector);
          tabs.forEach((t) => {
            t.tabIndex = t.getAttribute("aria-selected") === "true" ? 0 : -1;
          });
        }
      }
      scheduleSync(!anim);
    });
    state.mo.observe(tablistEl, {
      attributes: true,
      subtree: true,
      childList: true,
      attributeFilter: ["aria-selected", "class", "hidden"],
    });
  }

  state.handle = {
    sync: (opts) => syncRollingTabIndicator(tablistEl, opts),
    destroy: () => state.destroy(),
  };
  controllers.set(tablistEl, state);
  syncRollingTabIndicator(tablistEl, { immediate: true });
  return state.handle;
}
