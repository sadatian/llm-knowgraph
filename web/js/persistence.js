//! Safe client-side persistence (localStorage UI preferences + IndexedDB read-only directory handle).
//! Hard invariant: NEVER store secrets, OAuth tokens, GitHub PATs, or passwords here.

export const STORAGE_KEY = "knowgraph_client_state_v5";
export const THEME_STORAGE_KEY = "knowgraph_theme_v1";
const VALID_THEMES = new Set(["system", "light", "dark"]);
const VALID_WORKSPACES = new Set(["graph", "data", "insights"]);
const VALID_GRAPH_MODES = new Set(["catalog", "universe", "partition"]);
const VALID_DATA_SUBTABS = new Set(["records", "diagnostics", "schema", "archive"]);
const VALID_LAYOUTS = new Set(["force", "hierarchical", "radial", "clustered"]);
const VALID_COLOR_BY = new Set(["type", "community", "pagerank", "betweenness", "confidence", "status"]);
const DB_NAME = "knowgraph_client_store";
const DB_VERSION = 1;
const STORE_NAME = "handles";
const LOCAL_DIR_KEY = "last_local_dir";

export function loadThemePreference() {
  try {
    if (typeof window === "undefined" || !window.localStorage) return "dark";
    const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
    return raw && VALID_THEMES.has(raw) ? raw : "dark";
  } catch {
    return "dark";
  }
}

export function saveThemePreference(pref) {
  const normalized = VALID_THEMES.has(pref) ? pref : "system";
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      if (normalized === "system") window.localStorage.removeItem(THEME_STORAGE_KEY);
      else window.localStorage.setItem(THEME_STORAGE_KEY, normalized);
    }
  } catch {
    // Ignore storage errors in restricted contexts
  }
  return normalized;
}

function sanitizeState(obj) {
  const out = { ...(obj && typeof obj === "object" && !Array.isArray(obj) ? obj : {}) };
  if (out.workspace !== undefined && !VALID_WORKSPACES.has(out.workspace)) delete out.workspace;
  if (out.graphMode !== undefined && !VALID_GRAPH_MODES.has(out.graphMode)) delete out.graphMode;
  if (out.dataSubtab !== undefined && !VALID_DATA_SUBTABS.has(out.dataSubtab)) delete out.dataSubtab;
  if (out.layout !== undefined && !VALID_LAYOUTS.has(out.layout)) delete out.layout;
  if (out.colorBy !== undefined && !VALID_COLOR_BY.has(out.colorBy)) delete out.colorBy;
  return out;
}

export function loadClientState() {
  try {
    if (typeof window === "undefined" || !window.localStorage) return {};
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    return sanitizeState(JSON.parse(raw));
  } catch {
    return {};
  }
}

export function saveClientState(patch) {
  if (!patch || typeof patch !== "object") return loadClientState();
  const next = sanitizeState({ ...loadClientState(), ...patch });
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    }
  } catch {
    // Ignore storage errors
  }
  return next;
}

function openHandleDb() {
  return new Promise((resolve) => {
    try {
      if (typeof indexedDB === "undefined") { resolve(null); return; }
      const req = indexedDB.open(DB_NAME, DB_VERSION);
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains(STORE_NAME)) db.createObjectStore(STORE_NAME);
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => resolve(null);
      req.onblocked = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
}

export async function saveLocalDirHandle(handle) {
  if (!handle) return;
  const db = await openHandleDb();
  if (!db) return;
  try {
    await new Promise((resolve) => {
      try {
        const tx = db.transaction(STORE_NAME, "readwrite");
        tx.objectStore(STORE_NAME).put(handle, LOCAL_DIR_KEY);
        tx.oncomplete = () => resolve();
        tx.onerror = () => resolve();
        tx.onabort = () => resolve();
      } catch { resolve(); }
    });
  } finally {
    try { db.close(); } catch { /* ignore */ }
  }
}

export async function loadLocalDirHandle() {
  const db = await openHandleDb();
  if (!db) return null;
  try {
    return await new Promise((resolve) => {
      try {
        const tx = db.transaction(STORE_NAME, "readonly");
        const req = tx.objectStore(STORE_NAME).get(LOCAL_DIR_KEY);
        req.onsuccess = () => resolve(req.result || null);
        req.onerror = () => resolve(null);
      } catch { resolve(null); }
    });
  } finally {
    try { db.close(); } catch { /* ignore */ }
  }
}

export async function clearLocalDirHandle() {
  const db = await openHandleDb();
  if (!db) return;
  try {
    await new Promise((resolve) => {
      try {
        const tx = db.transaction(STORE_NAME, "readwrite");
        tx.objectStore(STORE_NAME).delete(LOCAL_DIR_KEY);
        tx.oncomplete = () => resolve();
        tx.onerror = () => resolve();
        tx.onabort = () => resolve();
      } catch { resolve(); }
    });
  } finally {
    try { db.close(); } catch { /* ignore */ }
  }
}
