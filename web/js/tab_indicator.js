//! Lightweight, zero-dependency, zero-innerHTML dynamic rolling selection indicator
//! for segmented tablists (WS-4.5.3). Strict CSP compatible (`script-src 'self'`).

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
  const rect = tablistEl.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0;
}

/**
 * Synchronously measure the active tab in `tablistEl` and position its rolling indicator.
 * Pass `{ immediate: true }` to snap without transition (e.g., initial paint, resize, reveal).
 */
export function syncRollingTabIndicator(tablistEl, { immediate = false } = {}) {
  if (!tablistEl) return false;
  const state = controllers.get(tablistEl);
  if (!state) return false;

  if (!tablistEl.isConnected) {
    state.destroy();
    return false;
  }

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
  const w = tabRect.width;
  const h = tabRect.height;

  const snap = Boolean(immediate) || !state.ready;
  if (snap) {
    tablistEl.classList.remove("has-indicator-ready");
  }

  indicator.style.setProperty("--tab-ind-x", `${x.toFixed(2)}px`);
  indicator.style.setProperty("--tab-ind-y", `${y.toFixed(2)}px`);
  indicator.style.setProperty("--tab-ind-w", `${w.toFixed(2)}px`);
  indicator.style.setProperty("--tab-ind-h", `${h.toFixed(2)}px`);
  tablistEl.classList.add("has-indicator-visible");

  if (snap) {
    if (state.ready) {
      // Force layout flush so the snapped coordinates commit before re-enabling transitions.
      void indicator.offsetWidth;
      tablistEl.classList.add("has-indicator-ready");
    } else if (typeof requestAnimationFrame === "function") {
      if (state.readyRafId) cancelAnimationFrame(state.readyRafId);
      state.readyRafId = requestAnimationFrame(() => {
        state.readyRafId = 0;
        if (!tablistEl.isConnected) return;
        state.ready = true;
        tablistEl.classList.add("has-indicator-ready");
      });
    } else {
      state.ready = true;
      tablistEl.classList.add("has-indicator-ready");
    }
  }

  return true;
}

/**
 * Attach a dynamic rolling selection indicator to a `role="tablist"` container.
 * Safe to call multiple times on the same element (idempotent).
 */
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

  const state = {
    indicator,
    tabSelector,
    ready: false,
    lastHidden: Boolean(tablistEl.hidden || tablistEl.classList.contains("hidden")),
    readyRafId: 0,
    syncRafId: 0,
    resizeObserver: null,
    mutationObserver: null,
    onWindowResize: null,
    handle: null,
    destroy() {
      if (state.readyRafId && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(state.readyRafId);
        state.readyRafId = 0;
      }
      if (state.syncRafId && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(state.syncRafId);
        state.syncRafId = 0;
      }
      state.resizeObserver?.disconnect();
      state.mutationObserver?.disconnect();
      if (state.onWindowResize && typeof window !== "undefined") {
        window.removeEventListener("resize", state.onWindowResize);
      }
      controllers.delete(tablistEl);
    },
  };

  const scheduleImmediateSync = () => {
    if (!tablistEl.isConnected) {
      state.destroy();
      return;
    }
    if (typeof requestAnimationFrame !== "function") {
      syncRollingTabIndicator(tablistEl, { immediate: true });
      return;
    }
    if (state.syncRafId) return;
    state.syncRafId = requestAnimationFrame(() => {
      state.syncRafId = 0;
      syncRollingTabIndicator(tablistEl, { immediate: true });
    });
  };

  const observeTabs = (ro) => {
    if (!ro) return;
    ro.observe(tablistEl);
    tablistEl.querySelectorAll(tabSelector).forEach((tab) => ro.observe(tab));
  };

  if (typeof ResizeObserver === "function") {
    state.resizeObserver = new ResizeObserver(() => {
      scheduleImmediateSync();
    });
    observeTabs(state.resizeObserver);
  } else if (typeof window !== "undefined") {
    state.onWindowResize = () => scheduleImmediateSync();
    window.addEventListener("resize", state.onWindowResize, { passive: true });
  }

  if (typeof MutationObserver === "function") {
    state.mutationObserver = new MutationObserver((mutations) => {
      if (!tablistEl.isConnected) {
        state.destroy();
        return;
      }
      let shouldAnimate = false;
      let shouldSnap = false;
      for (const m of mutations) {
        if (m.target === indicator) continue;
        if (m.target === tablistEl) {
          if (m.type === "attributes" && (m.attributeName === "hidden" || m.attributeName === "class")) {
            const isHiddenNow = Boolean(tablistEl.hidden || tablistEl.classList.contains("hidden"));
            if (isHiddenNow !== state.lastHidden) {
              state.lastHidden = isHiddenNow;
              if (!isHiddenNow) shouldSnap = true;
            }
          } else if (m.type === "childList") {
            observeTabs(state.resizeObserver);
            shouldSnap = true;
          }
          continue;
        }
        if (m.type === "attributes" && m.attributeName === "aria-selected") {
          shouldAnimate = true;
        } else if (m.type === "attributes" && m.attributeName === "class") {
          const elTarget = m.target;
          if (elTarget instanceof Element && elTarget.matches(tabSelector)) {
            shouldAnimate = true;
          } else {
            // Badge or inner element visibility changed -> snap to updated width.
            shouldSnap = true;
          }
        } else {
          // Badge text or child node update -> snap to updated width.
          shouldSnap = true;
        }
      }
      if (shouldAnimate) {
        syncRollingTabIndicator(tablistEl, { immediate: false });
      } else if (shouldSnap) {
        scheduleImmediateSync();
      }
    });
    state.mutationObserver.observe(tablistEl, {
      attributes: true,
      subtree: true,
      childList: true,
      characterData: true,
      attributeFilter: ["aria-selected", "class", "hidden", "disabled"],
    });
  }

  if (typeof document !== "undefined" && document.fonts?.ready) {
    document.fonts.ready.then(() => {
      if (tablistEl.isConnected) {
        syncRollingTabIndicator(tablistEl, { immediate: true });
      }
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
