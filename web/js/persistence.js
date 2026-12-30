// Safe client-side persistence (localStorage UI preferences + IndexedDB FileSystemDirectoryHandle).
// Hard invariant: NEVER store secrets, OAuth tokens, or passwords here.

export const STORAGE_KEY = "knowgraph_client_state_v1";
export const THEME_STORAGE_KEY = "knowgraph_theme_v1";
const VALID_THEMES = new Set(["system", "light", "dark"]);
const VALID_GRAPH_MODES = new Set(["meta", "overview", "graph"]);
const VALID_DATA_SUBTABS = new Set(["table", "audit", "schema"]);
const VALID_DELTA_STUDIO_TABS = new Set(["draft", "archive"]);
const DB_NAME = "knowgraph_client_store";
const DB_VERSION = 1;
const STORE_NAME = "handles";
const LOCAL_DIR_KEY = "last_local_dir";

export function loadThemePreference() {
  try {
    if (typeof window === "undefined" || !window.localStorage) return "system";
    const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
    return raw && VALID_THEMES.has(raw) ? raw : "system";
  } catch {
    return "system";
  }
}

export function saveThemePreference(pref) {
  const normalized = VALID_THEMES.has(pref) ? pref : "system";
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      if (normalized === "system") {
        window.localStorage.removeItem(THEME_STORAGE_KEY);
      } else {
        window.localStorage.setItem(THEME_STORAGE_KEY, normalized);
      }
    }
  } catch {
    // Ignore SecurityError / QuotaExceededError in restricted contexts
  }
  return normalized;
}

export function loadClientState() {
  try {
    if (typeof window === "undefined" || !window.localStorage) return {};
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    if (parsed.graphMode !== undefined && !VALID_GRAPH_MODES.has(parsed.graphMode)) {
      delete parsed.graphMode;
    }
    if (parsed.dataSubtab !== undefined && !VALID_DATA_SUBTABS.has(parsed.dataSubtab)) {
      delete parsed.dataSubtab;
    }
    if (parsed.deltaStudioTab !== undefined && !VALID_DELTA_STUDIO_TABS.has(parsed.deltaStudioTab)) {
      delete parsed.deltaStudioTab;
    }
    return parsed;
  } catch {
    return {};
  }
}

export function saveClientState(patch) {
  if (!patch || typeof patch !== "object") return loadClientState();
  const next = { ...loadClientState(), ...patch };
  if (next.graphMode !== undefined && !VALID_GRAPH_MODES.has(next.graphMode)) {
    delete next.graphMode;
  }
  if (next.dataSubtab !== undefined && !VALID_DATA_SUBTABS.has(next.dataSubtab)) {
    delete next.dataSubtab;
  }
  if (next.deltaStudioTab !== undefined && !VALID_DELTA_STUDIO_TABS.has(next.deltaStudioTab)) {
    delete next.deltaStudioTab;
  }
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    }
  } catch {
    // Ignore SecurityError / QuotaExceededError in restricted contexts
  }
  return next;
}

function openHandleDb() {
  return new Promise((resolve) => {
    try {
      if (typeof indexedDB === "undefined") {
        resolve(null);
        return;
      }
      const req = indexedDB.open(DB_NAME, DB_VERSION);
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains(STORE_NAME)) {
          db.createObjectStore(STORE_NAME);
        }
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
      } catch {
        resolve();
      }
    });
  } finally {
    try {
      db.close();
    } catch {
      // ignore
    }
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
      } catch {
        resolve(null);
      }
    });
  } finally {
    try {
      db.close();
    } catch {
      // ignore
    }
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
      } catch {
        resolve();
      }
    });
  } finally {
    try {
      db.close();
    } catch {
      // ignore
    }
  }
}

export async function clearClientState() {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.removeItem(STORAGE_KEY);
    }
  } catch {
    // ignore
  }
  await clearLocalDirHandle();
}
