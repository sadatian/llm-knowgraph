// Fetch wrapper with client LRU Map cache + 150ms hover-intent prefetcher + CSRF token support

const MAX_LRU = 256;
const lruCache = new Map();
let hoverTimer = null;
let csrfToken = null;

function lruGet(key) {
  if (!lruCache.has(key)) return null;
  const val = lruCache.get(key);
  lruCache.delete(key);
  lruCache.set(key, val);
  return val;
}

function lruSet(key, val) {
  if (lruCache.has(key)) lruCache.delete(key);
  lruCache.set(key, val);
  if (lruCache.size > MAX_LRU) {
    const oldest = lruCache.keys().next().value;
    lruCache.delete(oldest);
  }
}

export function clearClientCache() {
  lruCache.clear();
}

export function setCsrfToken(token) {
  csrfToken = token || null;
}

export async function apiGet(path, { useCache = true, signal } = {}) {
  if (useCache) {
    const cached = lruGet(path);
    if (cached !== null) return cached;
  }
  const fetchOpts = {
    credentials: "same-origin",
    headers: { Accept: "application/json" },
  };
  if (signal) fetchOpts.signal = signal;
  const resp = await fetch(path, fetchOpts);
  if (!resp.ok) {
    const txt = await resp.text();
    const err = new Error(`HTTP ${resp.status}: ${txt}`);
    err.status = resp.status;
    throw err;
  }
  const data = await resp.json();
  if (useCache) lruSet(path, data);
  return data;
}

export async function apiPost(path, body = null, extraHeaders = {}) {
  const headers = { Accept: "application/json", ...extraHeaders };
  if (csrfToken) {
    headers["X-CSRF-Token"] = csrfToken;
  }
  const opts = {
    method: "POST",
    credentials: "same-origin",
    headers,
  };
  if (body !== null) {
    opts.headers["Content-Type"] = "application/json";
    opts.body = JSON.stringify(body);
  }
  const resp = await fetch(path, opts);
  if (!resp.ok) {
    const txt = await resp.text();
    const err = new Error(`HTTP ${resp.status}: ${txt}`);
    err.status = resp.status;
    throw err;
  }
  return resp.json();
}

let localModeProvider = null;

export function setLocalModeProvider(provider) {
  localModeProvider = provider || null;
  clearClientCache();
}

export function getLocalModeProvider() {
  return localModeProvider;
}

export function scheduleHoverPrefetch(path, delayMs = 150) {
  cancelHoverPrefetch();
  if (localModeProvider) return;
  if (lruCache.has(path)) return;
  hoverTimer = setTimeout(() => {
    apiGet(path, { useCache: true }).catch(() => {});
  }, delayMs);
}

export function cancelHoverPrefetch() {
  if (hoverTimer !== null) {
    clearTimeout(hoverTimer);
    hoverTimer = null;
  }
}

function appendTopKParams(qs, opts) {
  if (!opts || typeof opts !== "object") return;
  if (opts.max_nodes !== undefined && opts.max_nodes !== null && opts.max_nodes !== "") {
    const parsed = Math.floor(Number(opts.max_nodes));
    if (Number.isFinite(parsed) && parsed >= 1) {
      qs.set("max_nodes", String(parsed));
    }
  }
  if (opts.rank === "degree" || opts.rank === "pagerank") {
    qs.set("rank", opts.rank);
  }
}

export const api = {
  health: () => (localModeProvider ? Promise.resolve(localModeProvider.health()) : apiGet("/api/v1/health", { useCache: false })),
  schema: () => (localModeProvider ? Promise.resolve(localModeProvider.schema()) : apiGet("/api/v1/schema")),
  meta: () => (localModeProvider ? Promise.resolve(localModeProvider.meta()) : apiGet("/api/v1/meta")),
  overview: (opts = {}) => {
    if (localModeProvider) return Promise.resolve(localModeProvider.overview(opts));
    const qs = new URLSearchParams();
    appendTopKParams(qs, opts);
    const query = qs.toString();
    return apiGet(query ? `/api/v1/overview?${query}` : "/api/v1/overview");
  },
  skeleton: (slug, mode = "folded", layout = "force", opts = {}) => {
    let resolvedMode = mode;
    let resolvedLayout = layout;
    let resolvedOpts = opts;
    if (mode && typeof mode === "object") {
      resolvedOpts = mode;
      resolvedMode = resolvedOpts.mode || "folded";
      resolvedLayout = resolvedOpts.layout || "force";
    }
    if (localModeProvider) {
      return Promise.resolve(
        localModeProvider.skeleton(slug, resolvedMode || "folded", resolvedLayout || "force", resolvedOpts)
      );
    }
    const qs = new URLSearchParams({
      mode: resolvedMode || "folded",
      layout: resolvedLayout || "force",
    });
    appendTopKParams(qs, resolvedOpts);
    return apiGet(`/api/v1/graphs/${encodeURIComponent(slug)}/skeleton?${qs.toString()}`);
  },
  record: (slug, recordId, mode = "folded") =>
    localModeProvider
      ? Promise.resolve(localModeProvider.record(slug, recordId, mode))
      : apiGet(`/api/v1/graphs/${encodeURIComponent(slug)}/records/${encodeURIComponent(recordId)}?mode=${mode}`),
  records: (slug, params = {}) => {
    if (localModeProvider) return Promise.resolve(localModeProvider.records(slug, params));
    const entries = Object.entries(params).filter(
      ([, v]) => v !== null && v !== undefined && v !== ""
    );
    const qs = new URLSearchParams(entries);
    if (params.include_record !== undefined && params.include_record !== null) {
      qs.set("include_record", String(Boolean(params.include_record)));
    }
    return apiGet(`/api/v1/graphs/${encodeURIComponent(slug)}/records?${qs.toString()}`, { useCache: false });
  },
  replay: (slug, upToDelta) => {
    if (localModeProvider) {
      if (typeof localModeProvider.replay === "function") {
        return Promise.resolve(localModeProvider.replay(slug, upToDelta));
      }
      return Promise.reject(
        new Error("Delta replay requires knowgraph-rs server (WASM local mode provider required)")
      );
    }
    return apiGet(`/api/v1/graphs/${encodeURIComponent(slug)}/replay?up_to_delta=${upToDelta}`, {
      useCache: false,
    });
  },
  ego: (slug, nodeId, hops = 1, mode = "folded") =>
    localModeProvider
      ? Promise.resolve(localModeProvider.ego(slug, nodeId, hops, mode))
      : apiGet(`/api/v1/graphs/${encodeURIComponent(slug)}/ego/${encodeURIComponent(nodeId)}?hops=${hops}&mode=${mode}`, { useCache: false }),
  shortestPath: (slug, src, dst, mode = "folded") =>
    localModeProvider
      ? Promise.resolve(localModeProvider.shortestPath(slug, src, dst, mode))
      : apiGet(`/api/v1/graphs/${encodeURIComponent(slug)}/path?src=${encodeURIComponent(src)}&dst=${encodeURIComponent(dst)}&mode=${mode}`, { useCache: false }),
  deltas: (slug) =>
    localModeProvider
      ? Promise.resolve(localModeProvider.deltas(slug))
      : apiGet(`/api/v1/graphs/${encodeURIComponent(slug)}/deltas`),
  raw: (slug, file = "graph", lineStart = 1, lineEnd = 80) =>
    localModeProvider
      ? Promise.resolve(localModeProvider.raw(slug, file, lineStart, lineEnd))
      : apiGet(`/api/v1/graphs/${encodeURIComponent(slug)}/raw?file=${encodeURIComponent(file)}&line_start=${lineStart}&line_end=${lineEnd}`, { useCache: false }),
  audit: (slug = null, mode = "folded") => {
    if (localModeProvider) return Promise.resolve(localModeProvider.audit(slug, mode));
    const qs = new URLSearchParams({ mode });
    if (slug) qs.set("slug", slug);
    return apiGet(`/api/v1/audit?${qs.toString()}`);
  },
  search: (params = {}, { signal } = {}) => {
    if (localModeProvider) return Promise.resolve(localModeProvider.search(params));
    const qs = new URLSearchParams(
      Object.entries(params).filter(([, v]) => v !== null && v !== undefined && v !== "")
    ).toString();
    return apiGet(`/api/v1/search?${qs}`, { useCache: false, signal });
  },
  archiveList: () =>
    localModeProvider ? Promise.resolve(localModeProvider.archiveList()) : apiGet("/api/v1/archive"),
  archiveFile: (filename, diffWithLive = true) => {
    if (localModeProvider) {
      if (typeof localModeProvider.archiveFile === "function") {
        return Promise.resolve(localModeProvider.archiveFile(filename, diffWithLive));
      }
      return Promise.reject(
        new Error("Archive diff requires knowgraph-rs server (WASM local mode provider required)")
      );
    }
    return apiGet(
      `/api/v1/archive/${encodeURIComponent(filename)}?diff_with_live=${diffWithLive}`,
      { useCache: false }
    );
  },
  reload: (force = false, reloadToken = null) => {
    if (localModeProvider) {
      return Promise.resolve(localModeProvider.reload(force));
    }
    return apiPost(
      `/api/v1/reload?force=${force}`,
      null,
      reloadToken ? { "X-Knowgraph-Reload-Token": reloadToken } : {}
    );
  },
  validateDeltaDraft: (draft) => {
    if (localModeProvider) {
      if (typeof localModeProvider.validateDeltaDraft === "function") {
        return Promise.resolve(localModeProvider.validateDeltaDraft(draft));
      }
      return Promise.resolve({
        valid: false,
        suggested_filename: "",
        suggested_relpath: "",
        errors: [
          {
            index: -1,
            field: "local_mode",
            message:
              "Delta Studio validation requires knowgraph-rs server (WASM local mode provider required)",
          },
        ],
        warnings: [],
        compiled_jsonl: "",
        dry_run: null,
        preview: null,
        local_mode_unsupported: true,
      });
    }
    return apiPost("/api/v1/delta-studio/validate", draft);
  },

  // Google Drive OAuth & Directory Picker endpoints
  gdriveStatus: () => apiGet("/api/v1/auth/gdrive/status", { useCache: false }),
  gdriveFolders: (params = {}) => {
    const qs = new URLSearchParams(
      Object.entries(params).filter(([, v]) => v !== null && v !== undefined && v !== "")
    ).toString();
    return apiGet(`/api/v1/gdrive/folders?${qs}`, { useCache: false });
  },
  gdriveInspectFolder: (folderId) =>
    apiGet(`/api/v1/gdrive/folders/${encodeURIComponent(folderId)}/inspect`, { useCache: false }),
  gdriveSelectFolder: (folderId, folderName = null, forceRebuild = false) =>
    apiPost("/api/v1/gdrive/select", {
      folder_id: folderId,
      folder_name: folderName,
      force_rebuild: forceRebuild,
    }),
  gdriveUseLocal: () => apiPost("/api/v1/gdrive/use-local"),
  gdriveLogout: (clearCache = true) => apiPost(`/api/v1/auth/gdrive/logout?clear_cache=${clearCache}`),
};

export const fetchOverview = (opts = {}) => api.overview(opts);
export const fetchSkeleton = (slug, modeOrOpts = "folded", layout = "force", opts = {}) =>
  api.skeleton(slug, modeOrOpts, layout, opts);
export const fetchEgo = (slug, nodeId, hops = 1, mode = "folded") =>
  api.ego(slug, nodeId, hops, mode);
