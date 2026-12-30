//! Unified transport layer for KnowGraph v5:
//! - `ServerTransport`: REST + binary `KGB1` fetches with bounded LRU, 150ms prefetch, ETag/304, CSRF.
//! - `WorkerTransport`: same-origin Web Worker hosting `KnowGraphEngine` WASM (zero HTTP leaks!).

import { decodeKgb1 } from "./binary_codec.js";

const MAX_CACHE_ENTRIES = 48;

function createLruCache(limit = MAX_CACHE_ENTRIES) {
  const map = new Map();
  return {
    get(key) {
      if (!map.has(key)) return undefined;
      const val = map.get(key);
      map.delete(key);
      map.set(key, val);
      return val;
    },
    set(key, val) {
      if (map.has(key)) map.delete(key);
      else if (map.size >= limit) {
        const oldest = map.keys().next().value;
        map.delete(oldest);
      }
      map.set(key, val);
    },
    clear() {
      map.clear();
    },
  };
}

let csrfToken = null;
export function setCsrfToken(tok) {
  csrfToken = tok || null;
}

async function fetchJson(url, opts = {}) {
  const headers = { Accept: "application/json", ...(opts.headers || {}) };
  if (opts.method === "POST" && csrfToken) {
    headers["X-CSRF-Token"] = csrfToken;
  }
  const resp = await fetch(url, { credentials: "same-origin", ...opts, headers });
  if (!resp.ok) {
    let msg = `HTTP ${resp.status}`;
    try {
      const err = await resp.json();
      if (err?.detail) msg = err.detail;
    } catch {
      // keep HTTP status message
    }
    const error = new Error(msg);
    error.status = resp.status;
    throw error;
  }
  return resp.json();
}

async function fetchKgb1(url, signal) {
  const resp = await fetch(url, {
    credentials: "same-origin",
    headers: { Accept: "application/octet-stream" },
    signal,
  });
  if (!resp.ok) {
    let msg = `HTTP ${resp.status}`;
    try {
      const err = await resp.json();
      if (err?.detail) msg = err.detail;
    } catch {
      // ignore
    }
    const error = new Error(msg);
    error.status = resp.status;
    throw error;
  }
  const buf = await resp.arrayBuffer();
  return decodeKgb1(buf);
}

export class ServerTransport {
  constructor() {
    this.kind = "server";
    this.isLocal = false;
    this.label = "Server Workspace";
    this.cache = createLruCache();
    this.topoCache = createLruCache(24);
    this.prefetchTimer = null;
  }

  clearCache() {
    this.cache.clear();
    this.topoCache.clear();
  }

  async health() {
    return fetchJson("/api/v1/health");
  }

  async schema() {
    const k = "schema";
    const hit = this.cache.get(k);
    if (hit) return hit;
    const data = await fetchJson("/api/v1/schema");
    this.cache.set(k, data);
    return data;
  }

  async catalog() {
    const k = "catalog";
    const hit = this.cache.get(k);
    if (hit) return hit;
    const data = await fetchJson("/api/v1/catalog");
    this.cache.set(k, data);
    return data;
  }

  async overviewBin({ maxNodes = 0, rank = "pagerank", signal } = {}) {
    const qs = new URLSearchParams({ format: "bin", rank });
    if (maxNodes > 0) qs.set("max_nodes", String(maxNodes));
    const key = `ov:${qs.toString()}`;
    const hit = this.topoCache.get(key);
    if (hit) return hit;
    const decoded = await fetchKgb1(`/api/v1/overview?${qs.toString()}`, signal);
    this.topoCache.set(key, decoded);
    return decoded;
  }

  async topologyBin(graphId, { layout = "force", maxNodes = 0, rank = "pagerank", asOf = "", signal } = {}) {
    const qs = new URLSearchParams({ format: "bin", layout, rank });
    if (maxNodes > 0) qs.set("max_nodes", String(maxNodes));
    if (asOf) qs.set("as_of", asOf);
    const key = `topo:${graphId}:${qs.toString()}`;
    const hit = this.topoCache.get(key);
    if (hit) return hit;
    const decoded = await fetchKgb1(
      `/api/v1/graphs/${encodeURIComponent(graphId)}/topology?${qs.toString()}`,
      signal,
    );
    this.topoCache.set(key, decoded);
    return decoded;
  }

  schedulePrefetch(graphId) {
    if (this.prefetchTimer) clearTimeout(this.prefetchTimer);
    this.prefetchTimer = setTimeout(() => {
      this.topologyBin(graphId, { layout: "force" }).catch(() => {});
    }, 150);
  }

  async insights(graphId) {
    const k = `insights:${graphId}`;
    const hit = this.cache.get(k);
    if (hit) return hit;
    const data = await fetchJson(`/api/v1/graphs/${encodeURIComponent(graphId)}/insights`);
    this.cache.set(k, data);
    return data;
  }

  async record(graphId, recordId) {
    const k = `rec:${graphId}:${recordId}`;
    const hit = this.cache.get(k);
    if (hit) return hit;
    const encodedId = recordId.split("/").map(encodeURIComponent).join("/");
    const data = await fetchJson(`/api/v1/graphs/${encodeURIComponent(graphId)}/records/${encodedId}`);
    this.cache.set(k, data);
    return data;
  }

  async recordsBatch(graphId, ids = []) {
    if (!ids.length) return { graph_id: graphId, count: 0, records: [], missing: [] };
    const qs = new URLSearchParams({ ids: ids.slice(0, 100).join(",") });
    return fetchJson(`/api/v1/graphs/${encodeURIComponent(graphId)}/records/batch?${qs.toString()}`);
  }

  async listRecords(graphId, params = {}) {
    const qs = new URLSearchParams();
    for (const [k, v] of Object.entries(params)) {
      if (v !== undefined && v !== null && v !== "") qs.set(k, String(v));
    }
    return fetchJson(`/api/v1/graphs/${encodeURIComponent(graphId)}/records?${qs.toString()}`);
  }

  async ego(graphId, nodeId, { hops = 1, direction = "both", includeInactive = false, asOf = "" } = {}) {
    const qs = new URLSearchParams({
      hops: String(hops),
      direction,
      include_inactive: String(Boolean(includeInactive)),
    });
    if (asOf) qs.set("as_of", asOf);
    const encNode = nodeId.split("/").map(encodeURIComponent).join("/");
    return fetchJson(`/api/v1/graphs/${encodeURIComponent(graphId)}/ego/${encNode}?${qs.toString()}`);
  }

  async path(graphId, { src, dst, weight = "unweighted", directed = false, includeInactive = false, asOf = "" } = {}) {
    const qs = new URLSearchParams({
      src,
      dst,
      weight,
      directed: String(Boolean(directed)),
      include_inactive: String(Boolean(includeInactive)),
    });
    if (asOf) qs.set("as_of", asOf);
    return fetchJson(`/api/v1/graphs/${encodeURIComponent(graphId)}/path?${qs.toString()}`);
  }

  async search(params = {}) {
    const qs = new URLSearchParams();
    for (const [k, v] of Object.entries(params)) {
      if (v !== undefined && v !== null && v !== "") qs.set(k, String(v));
    }
    return fetchJson(`/api/v1/search?${qs.toString()}`);
  }

  async diagnostics(graphId = "") {
    const qs = graphId ? `?graph_id=${encodeURIComponent(graphId)}` : "";
    return fetchJson(`/api/v1/diagnostics${qs}`);
  }

  async rawLines(graphId, { lineStart = 1, lineEnd = 200 } = {}) {
    const qs = new URLSearchParams({ file: "graph", line_start: String(lineStart), line_end: String(lineEnd) });
    return fetchJson(`/api/v1/graphs/${encodeURIComponent(graphId)}/raw?${qs.toString()}`);
  }

  async archiveList() {
    return fetchJson("/api/v1/archive");
  }

  async archiveFile(filename, { diffWithLive = true } = {}) {
    const qs = new URLSearchParams({ diff_with_live: String(Boolean(diffWithLive)) });
    return fetchJson(`/api/v1/archive/${encodeURIComponent(filename)}?${qs.toString()}`);
  }

  async reload(force = false) {
    const res = await fetchJson(`/api/v1/reload?force=${force ? "true" : "false"}`, { method: "POST" });
    this.clearCache();
    return res;
  }

  // Server-only GDrive OAuth helpers
  gdriveStatus() { return fetchJson("/api/v1/auth/gdrive/status"); }
  gdriveFolders(params = {}) {
    const qs = new URLSearchParams();
    for (const [k, v] of Object.entries(params)) {
      if (v !== undefined && v !== null && v !== "") qs.set(k, String(v));
    }
    return fetchJson(`/api/v1/gdrive/folders?${qs.toString()}`);
  }
  gdriveInspectFolder(folderId) {
    return fetchJson(`/api/v1/gdrive/folders/${encodeURIComponent(folderId)}/inspect`);
  }
  gdriveSelectFolder(folderId, folderName = null, forceRebuild = false) {
    return fetchJson("/api/v1/gdrive/select", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ folder_id: folderId, folder_name: folderName, force_rebuild: forceRebuild }),
    });
  }
  gdriveUseLocal() { return fetchJson("/api/v1/gdrive/use-local", { method: "POST" }); }
  gdriveLogout(clearCache = true) {
    return fetchJson(`/api/v1/auth/gdrive/logout?clear_cache=${clearCache ? "true" : "false"}`, { method: "POST" });
  }
}

/**
 * Isolated browser-local transport backed strictly by the `graph_worker.js` WASM engine.
 * NEVER makes `/api/v1/*` requests to any server.
 */
export class WorkerTransport {
  constructor({ label = "Local Workspace", reloadFn = null } = {}) {
    this.kind = "worker";
    this.isLocal = true;
    this.label = label;
    this.reloadFn = reloadFn;
    this.worker = new Worker(new URL("./graph_worker.js", import.meta.url), { type: "module" });
    this.seq = 1;
    this.pending = new Map();
    this.topoCache = createLruCache(24);
    this.cache = createLruCache(48);
    this.graphCount = 0;

    this.worker.addEventListener("message", (ev) => {
      const { id, ok, result, error } = ev.data || {};
      const entry = this.pending.get(id);
      if (!entry) return;
      this.pending.delete(id);
      if (ok) entry.resolve(result);
      else entry.reject(new Error(error || "Worker error"));
    });
    this.worker.addEventListener("error", (ev) => {
      const err = new Error(ev.message || "Web Worker crashed");
      for (const entry of this.pending.values()) entry.reject(err);
      this.pending.clear();
    });
  }

  _call(cmd, payload = null) {
    return new Promise((resolve, reject) => {
      const id = this.seq++;
      this.pending.set(id, { resolve, reject });
      this.worker.postMessage({ id, cmd, payload });
    });
  }

  async loadFiles(files) {
    this.clearCache();
    const health = await this._call("load", { files });
    this.graphCount = Number(health?.graph_count || 0);
    return health;
  }

  clearCache() {
    this.cache.clear();
    this.topoCache.clear();
  }

  dispose() {
    this._call("dispose").catch(() => {});
    this.worker.terminate();
  }

  async health() { return this._call("health"); }
  async schema() {
    const hit = this.cache.get("schema");
    if (hit) return hit;
    const res = await this._call("schema");
    this.cache.set("schema", res);
    return res;
  }
  async catalog() {
    const hit = this.cache.get("catalog");
    if (hit) return hit;
    const res = await this._call("catalog");
    this.cache.set("catalog", res);
    return res;
  }
  async overviewBin({ maxNodes = 0, rank = "pagerank" } = {}) {
    const key = `ov:${maxNodes}:${rank}`;
    const hit = this.topoCache.get(key);
    if (hit) return hit;
    const buf = await this._call("overview_bin", { maxNodes, rank });
    const decoded = decodeKgb1(buf);
    this.topoCache.set(key, decoded);
    return decoded;
  }
  async topologyBin(graphId, { layout = "force", maxNodes = 0, rank = "pagerank", asOf = "" } = {}) {
    const key = `topo:${graphId}:${layout}:${maxNodes}:${rank}:${asOf}`;
    const hit = this.topoCache.get(key);
    if (hit) return hit;
    const buf = await this._call("topology_bin", { graphId, layout, maxNodes, rank, asOf });
    const decoded = decodeKgb1(buf);
    this.topoCache.set(key, decoded);
    return decoded;
  }
  schedulePrefetch() {}
  async insights(graphId) { return this._call("insights", { graphId }); }
  async record(graphId, recordId) { return this._call("record", { graphId, recordId }); }
  async recordsBatch(graphId, ids = []) { return this._call("records_batch", { graphId, ids }); }
  async listRecords(graphId, params = {}) { return this._call("list_records", { graphId, params }); }
  async ego(graphId, nodeId, { hops = 1, direction = "both", includeInactive = false, asOf = "" } = {}) {
    return this._call("ego", { graphId, nodeId, hops, direction, includeInactive, asOf });
  }
  async path(graphId, { src, dst, weight = "unweighted", directed = false, includeInactive = false, asOf = "" } = {}) {
    return this._call("path", {
      graphId,
      src,
      dst,
      weighted: weight === "confidence",
      directed,
      includeInactive,
      asOf,
    });
  }
  async search(params = {}) { return this._call("search", params); }
  async diagnostics(graphId = "") { return this._call("diagnostics", { graphId }); }
  async rawLines(graphId, { lineStart = 1, lineEnd = 200 } = {}) {
    return this._call("raw_lines", { graphId, lineStart, lineEnd });
  }
  async archiveList() { return this._call("archive_list"); }
  async archiveFile(filename, { diffWithLive = true } = {}) {
    return this._call("archive_file", { filename, diffWithLive });
  }
  async reload() {
    if (typeof this.reloadFn === "function") {
      const files = await this.reloadFn();
      if (files && files.length) {
        return this.loadFiles(files);
      }
    }
    this.clearCache();
    return this.health();
  }
}

export async function createWorkerTransport(files, { label = "Local Workspace", reloadFn = null } = {}) {
  const t = new WorkerTransport({ label, reloadFn });
  await t.loadFiles(files);
  return t;
}
