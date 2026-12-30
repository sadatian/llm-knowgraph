/**
 * Strict-CSP ES module wrapping the browser File System Access API
 * for strictly read-only access to a local `knowledge-graphs/` directory
 * and WASM-powered client-side Local Mode backed by `knowgraph-core`.
 */

import initWasm, {
  wasm_compile_workspace,
  wasm_audit_workspace,
  wasm_replay_graph,
  wasm_validate_delta,
  wasm_diff_archive,
} from "../vendor/knowgraph_core.js";

let wasmInitPromise = null;

/**
 * Lazily initializes the vendored `knowgraph-core` WASM module once per page load.
 * Uses a relative module URL (zero CDN, strict CSP compliant).
 * @returns {Promise<object>}
 */
export async function ensureWasmLoaded() {
  if (!wasmInitPromise) {
    wasmInitPromise = initWasm({
      module_or_path: new URL("../vendor/knowgraph_core_bg.wasm", import.meta.url),
    }).catch((err) => {
      wasmInitPromise = null;
      throw err;
    });
  }
  return wasmInitPromise;
}

/**
 * Returns true if the current environment supports `window.showDirectoryPicker`.
 * @returns {boolean}
 */
export function isLocalFsSupported() {
  return (
    typeof window !== "undefined" &&
    typeof window.showDirectoryPicker === "function"
  );
}

/**
 * Prompts the user to select a local directory in read-only mode.
 * @returns {Promise<FileSystemDirectoryHandle>}
 */
export async function pickKnowledgeGraphsDirectory() {
  if (!isLocalFsSupported()) {
    throw new Error(
      "File System Access API (showDirectoryPicker) is not supported in this browser."
    );
  }
  return window.showDirectoryPicker({ mode: "read" });
}

/**
 * Resolves the `knowledge-graphs/` subdirectory when present on the handle,
 * otherwise returns the provided root handle directly.
 * @param {FileSystemDirectoryHandle} rootHandle
 * @returns {Promise<FileSystemDirectoryHandle>}
 */
export async function resolveKnowledgeGraphsHandle(rootHandle) {
  if (!rootHandle) {
    throw new TypeError("rootHandle is required.");
  }
  if (rootHandle.name === "knowledge-graphs") {
    return rootHandle;
  }
  try {
    return await rootHandle.getDirectoryHandle("knowledge-graphs", {
      create: false,
    });
  } catch {
    return rootHandle;
  }
}

/**
 * Recursively lists files in the given directory handle (read-only).
 * @param {FileSystemDirectoryHandle} dirHandle
 * @param {string} [prefix=""]
 * @returns {Promise<Array<{ path: string, name: string, handle: FileSystemFileHandle }>>}
 */
export async function listLocalFiles(dirHandle, prefix = "") {
  if (!dirHandle) {
    throw new TypeError("dirHandle is required.");
  }
  const results = [];
  for await (const [name, entry] of dirHandle.entries()) {
    const relativePath = prefix ? `${prefix}/${name}` : name;
    if (entry.kind === "file") {
      results.push({ path: relativePath, name, handle: entry });
    } else if (entry.kind === "directory") {
      const nested = await listLocalFiles(entry, relativePath);
      results.push(...nested);
    }
  }
  return results;
}

/**
 * Lists files inside the local `knowledge-graphs/` directory (read-only).
 * @param {FileSystemDirectoryHandle} rootHandle
 * @returns {Promise<Array<{ path: string, name: string, handle: FileSystemFileHandle }>>}
 */
export async function listKnowledgeGraphFiles(rootHandle) {
  const targetHandle = await resolveKnowledgeGraphsHandle(rootHandle);
  return listLocalFiles(targetHandle);
}

/**
 * Reads a file's UTF-8 text content from a `FileSystemFileHandle`.
 * @param {FileSystemFileHandle} fileHandle
 * @returns {Promise<string>}
 */
export async function readLocalFileText(fileHandle) {
  if (!fileHandle || typeof fileHandle.getFile !== "function") {
    throw new TypeError("Valid FileSystemFileHandle is required.");
  }
  const file = await fileHandle.getFile();
  return file.text();
}

/**
 * Reads a file by relative path from the given directory handle (read-only).
 * @param {FileSystemDirectoryHandle} rootHandle
 * @param {string} relativePath
 * @returns {Promise<string>}
 */
export async function readKnowledgeGraphFile(rootHandle, relativePath) {
  const targetHandle = await resolveKnowledgeGraphsHandle(rootHandle);
  const parts = String(relativePath || "")
    .split("/")
    .map((part) => part.trim())
    .filter(Boolean);

  if (parts.length === 0) {
    throw new TypeError("relativePath must be a non-empty path.");
  }

  let currentDir = targetHandle;
  for (let i = 0; i < parts.length - 1; i += 1) {
    currentDir = await currentDir.getDirectoryHandle(parts[i], {
      create: false,
    });
  }

  const fileHandle = await currentDir.getFileHandle(parts[parts.length - 1], {
    create: false,
  });
  return readLocalFileText(fileHandle);
}

function nowUtcTimestamps() {
  const iso = new Date().toISOString().replace(/\.\d{3}Z$/, "Z");
  return {
    iso_now: iso,
    file_ts: iso.replace(/[-:]/g, ""),
    today_date: iso.slice(0, 10),
  };
}

function projectTopKSkeleton(skeleton, maxNodesRaw, rankRaw = "degree") {
  if (!skeleton || typeof skeleton !== "object") return skeleton;
  const parsed = Number(maxNodesRaw);
  if (!Number.isFinite(parsed) || parsed < 1) return skeleton;
  const maxNodes = Math.floor(parsed);
  const rank = rankRaw === "pagerank" ? "pagerank" : "degree";
  const nodes = Array.isArray(skeleton.nodes) ? skeleton.nodes : [];
  const edges = Array.isArray(skeleton.edges) ? skeleton.edges : [];
  const totalNodes = nodes.length;
  const totalEdges = edges.length;

  if (totalNodes <= maxNodes) {
    return {
      ...skeleton,
      truncated: false,
      total_nodes: totalNodes,
      total_edges: totalEdges,
      rank,
    };
  }

  const idToIdx = new Map();
  const nodeIds = new Array(totalNodes);
  for (let i = 0; i < totalNodes; i += 1) {
    const id = String(nodes[i]?.id || "");
    idToIdx.set(id, i);
    nodeIds[i] = id;
  }

  const degree = new Array(totalNodes).fill(0);
  const adj = rank === "pagerank" ? Array.from({ length: totalNodes }, () => []) : null;

  for (const e of edges) {
    const u = idToIdx.get(String(e?.src || ""));
    const v = idToIdx.get(String(e?.dst || ""));
    if (u !== undefined && v !== undefined) {
      degree[u] += 1;
      degree[v] += 1;
      if (adj) {
        adj[u].push(v);
        if (u !== v) adj[v].push(u);
      }
    }
  }

  let scores;
  if (rank === "pagerank" && totalNodes > 0) {
    const d = 0.85;
    let pr = new Array(totalNodes).fill(1 / totalNodes);
    let next = new Array(totalNodes).fill(0);
    for (let iter = 0; iter < 20; iter += 1) {
      const base = (1 - d) / totalNodes;
      let danglingSum = 0;
      for (let i = 0; i < totalNodes; i += 1) {
        next[i] = base;
        if (adj[i].length === 0) danglingSum += pr[i];
      }
      const danglingContrib = (d * danglingSum) / totalNodes;
      for (let i = 0; i < totalNodes; i += 1) {
        next[i] += danglingContrib;
        const deg = adj[i].length;
        if (deg > 0) {
          const share = (d * pr[i]) / deg;
          for (const nbr of adj[i]) next[nbr] += share;
        }
      }
      const tmp = pr;
      pr = next;
      next = tmp;
    }
    scores = pr;
  } else {
    scores = degree;
  }

  const order = Array.from({ length: totalNodes }, (_, i) => i);
  order.sort((a, b) => {
    if (scores[b] !== scores[a]) return scores[b] - scores[a];
    return nodeIds[a] < nodeIds[b] ? -1 : nodeIds[a] > nodeIds[b] ? 1 : 0;
  });
  order.length = maxNodes;

  const keptSet = new Set(order.map((i) => nodeIds[i]));
  const keptNodes = order.map((i) => nodes[i]);
  const keptEdges = edges.filter(
    (e) => keptSet.has(String(e?.src || "")) && keptSet.has(String(e?.dst || ""))
  );

  return {
    ...skeleton,
    nodes: keptNodes,
    edges: keptEdges,
    truncated: true,
    max_nodes: maxNodes,
    rank,
    total_nodes: totalNodes,
    total_edges: totalEdges,
  };
}

function recordContainsLower(value, qLower) {
  if (value === null || value === undefined) return false;
  if (typeof value === "string") return value.toLowerCase().includes(qLower);
  if (typeof value === "number") return String(value).includes(qLower);
  if (typeof value === "boolean") return (value ? "true" : "false").includes(qLower);
  if (Array.isArray(value)) return value.some((item) => recordContainsLower(item, qLower));
  if (typeof value === "object") {
    for (const [k, v] of Object.entries(value)) {
      if (k.toLowerCase().includes(qLower) || recordContainsLower(v, qLower)) return true;
    }
  }
  return false;
}

function tokenizeSearchText(text) {
  const tokens = [];
  const raw = String(text || "");
  const parts = raw.toLowerCase().split(/[^a-z0-9_]+/).filter(Boolean);
  for (const part of parts) {
    tokens.push(part);
    if (part.includes("_")) {
      for (const seg of part.split("_").filter(Boolean)) {
        if (seg !== part) tokens.push(seg);
      }
    }
  }
  return tokens;
}

function makeSearchSnippet(summary, queryTokens) {
  if (!summary) return "";
  const words = String(summary).split(/\s+/).filter(Boolean);
  if (words.length === 0) return "";
  let firstHit = -1;
  const highlighted = words.map((w, idx) => {
    const lw = w.toLowerCase();
    const matched = queryTokens.some((qt) => lw.startsWith(qt));
    if (matched) {
      if (firstHit < 0) firstHit = idx;
      return `[${w}]`;
    }
    return w;
  });
  const center = firstHit >= 0 ? firstHit : 0;
  const start = Math.max(0, center - 6);
  const end = Math.min(highlighted.length, start + 18);
  let out = highlighted.slice(start, end).join(" ");
  if (start > 0) out = `...${out}`;
  if (end < highlighted.length) out += "...";
  return out;
}

function flattenRecordText(val, out) {
  if (val === null || val === undefined || typeof val === "boolean") return;
  if (typeof val === "number") {
    out.push(String(val));
    return;
  }
  if (typeof val === "string") {
    out.push(val);
    return;
  }
  if (Array.isArray(val)) {
    for (const item of val) flattenRecordText(item, out);
    return;
  }
  if (typeof val === "object") {
    for (const [k, v] of Object.entries(val)) {
      out.push(k);
      flattenRecordText(v, out);
    }
  }
}

function buildAdjacencyFromEdges(edges) {
  const adj = new Map();
  for (const e of edges || []) {
    const s = String(e?.src || "");
    const t = String(e?.dst || "");
    if (!adj.has(s)) adj.set(s, []);
    if (!adj.has(t)) adj.set(t, []);
    adj.get(s).push({ other: t, edgeId: String(e?.id || "") });
    if (t !== s) {
      adj.get(t).push({ other: s, edgeId: String(e?.id || "") });
    }
  }
  return adj;
}

function normalizeInputFiles(filesArray) {
  if (!Array.isArray(filesArray)) {
    throw new TypeError("filesArray must be an array of { relpath, content, size_bytes? }.");
  }
  return filesArray
    .map((f) => {
      const content = typeof f?.content === "string" ? f.content : String(f?.content ?? "");
      const relpath = String(f?.relpath || f?.path || "").trim();
      const entry = {
        relpath,
        content,
        size_bytes:
          typeof f?.size_bytes === "number" && Number.isFinite(f.size_bytes)
            ? f.size_bytes
            : new TextEncoder().encode(content).byteLength,
      };
      if (f?.mime_type) entry.mime_type = String(f.mime_type);
      if (typeof f?.mtime_ns === "number" && Number.isFinite(f.mtime_ns)) {
        entry.mtime_ns = f.mtime_ns;
      }
      return entry;
    })
    .filter((f) => f.relpath.length > 0)
    .sort((a, b) => (a.relpath < b.relpath ? -1 : a.relpath > b.relpath ? 1 : 0));
}

function compareSortValues(a, b) {
  const aNull = a === null || a === undefined;
  const bNull = b === null || b === undefined;
  if (aNull && bNull) return 0;
  if (aNull) return -1;
  if (bNull) return 1;
  if (typeof a === "number" && typeof b === "number") return a - b;
  const sa = String(a);
  const sb = String(b);
  return sa < sb ? -1 : sa > sb ? 1 : 0;
}

function buildWorkspaceProvider(compiled, normalizedFiles, folderName, rootHandle, elapsedMs) {
  const slugsMap = compiled.slugs || {};
  const allSlugs = Object.keys(slugsMap).sort();
  const rawFilesByRelpath = new Map();
  for (const f of normalizedFiles) {
    rawFilesByRelpath.set(f.relpath.replace(/^\/+/, "").replace(/^\.\//, ""), f.content);
  }
  for (const [slug, sdata] of Object.entries(slugsMap)) {
    if (sdata.raw_graph_jsonl && !rawFilesByRelpath.has(`graphs/${slug}.jsonl`)) {
      rawFilesByRelpath.set(`graphs/${slug}.jsonl`, sdata.raw_graph_jsonl);
    }
    for (const d of sdata.raw_deltas || []) {
      if (d?.relpath && !rawFilesByRelpath.has(d.relpath)) {
        rawFilesByRelpath.set(d.relpath, d.content || "");
      }
    }
  }

  const rawSchemaObj = compiled.schema?.raw || null;
  const coreVersion = compiled.version || "4.0.0";
  const schemaVersion = compiled.schema_version || compiled.schema?.schema_version || "1.2.0";
  const parseErrors = [];
  for (const f of compiled.audit?.folded?.findings || []) {
    if (f?.code === "parse_error") parseErrors.push(f);
  }

  // Pre-build compact folded search documents for fast client-side Ctrl+K search.
  const searchDocs = [];
  let totalDocLen = 0;
  for (const slug of allSlugs) {
    const recMap = slugsMap[slug]?.records?.folded || {};
    for (const rec of Object.values(recMap)) {
      if (rec.record_type === "_meta") continue;
      const bodyParts = [rec.record_id || "", rec.label || ""];
      flattenRecordText(rec.record, bodyParts);
      const tokens = tokenizeSearchText(bodyParts.join(" "));
      const tf = new Map();
      for (const t of tokens) tf.set(t, (tf.get(t) || 0) + 1);
      totalDocLen += tokens.length;
      const summary = String(rec.record?.summary || rec.record?.note || "");
      searchDocs.push({
        graph_id: slug,
        record_id: rec.record_id,
        record_type: rec.record_type,
        node_type: rec.node_type ?? null,
        edge_rel: rec.edge_rel ?? null,
        label: rec.label || rec.record_id,
        status: rec.status ?? null,
        polarity: rec.polarity ?? null,
        evidence_tier: rec.evidence_tier ?? null,
        confidence: rec.confidence ?? null,
        delta_state: rec.delta_state || "base",
        summary,
        docLen: Math.max(1, tokens.length),
        tf,
      });
    }
  }
  const avgDocLen = searchDocs.length > 0 ? totalDocLen / searchDocs.length : 1;

  const getSlugOrThrow = (slug) => {
    const entry = slugsMap[slug];
    if (!entry) throw new Error(`Graph '${slug}' not found in local folder.`);
    return entry;
  };

  const archivePayload = compiled.archive || { total: 0, items: [], grouped: {} };

  return {
    localMode: true,
    wasm: true,
    folderName,
    rootHandle,
    elapsedMs,
    slugCount: allSlugs.length,
    globalHash: compiled.global_hash || "",
    parseErrors,
    health: () => ({
      status: "ok",
      ready: true,
      version: `${coreVersion}-wasm`,
      compiler_version: coreVersion,
      schema_version: schemaVersion,
      cache_hit: false,
      last_build_ms: elapsedMs,
      slug_count: allSlugs.length,
      slugs: allSlugs,
      dirty_slugs: [],
      global_hash: compiled.global_hash || "",
      reload_requires_token: false,
      read_only: true,
      local_mode: true,
      wasm: true,
      backend: { backend: "browser_wasm", read_only: true, folder: folderName },
    }),
    schema: () => compiled.schema,
    meta: () => compiled.meta,
    overview: (opts = {}) => {
      const ov = compiled.overview;
      if (opts && opts.max_nodes !== undefined && opts.max_nodes !== null && opts.max_nodes !== "") {
        return projectTopKSkeleton(ov, opts.max_nodes, opts.rank || "degree");
      }
      return ov;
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
      const entry = getSlugOrThrow(slug);
      const safeMode = resolvedMode === "canonical" ? "canonical" : "folded";
      const safeLayout =
        resolvedLayout === "hierarchical" || resolvedLayout === "concentric"
          ? resolvedLayout
          : "force";
      const skel = entry.skeletons?.[safeMode]?.[safeLayout] || entry.skeletons?.[safeMode]?.force;
      if (
        resolvedOpts &&
        resolvedOpts.max_nodes !== undefined &&
        resolvedOpts.max_nodes !== null &&
        resolvedOpts.max_nodes !== ""
      ) {
        return projectTopKSkeleton(skel, resolvedOpts.max_nodes, resolvedOpts.rank || "degree");
      }
      return skel;
    },
    record: (slug, recordId, mode = "folded") => {
      const entry = getSlugOrThrow(slug);
      const safeMode = mode === "canonical" ? "canonical" : "folded";
      const rec = entry.records?.[safeMode]?.[recordId];
      if (!rec) throw new Error(`Record '${recordId}' not found in '${slug}'.`);
      return rec;
    },
    records: (slug, params = {}) => {
      const safeMode = params.mode === "canonical" ? "canonical" : "folded";
      const safeOffset = Math.max(0, Math.floor(Number(params.offset) || 0));
      const safeLimit = Math.min(500, Math.max(1, Math.floor(Number(params.limit) || 100)));
      const entry = slugsMap[slug];
      if (!entry) {
        return {
          graph_id: slug,
          mode: safeMode,
          total: 0,
          offset: safeOffset,
          limit: safeLimit,
          items: [],
        };
      }

      const recMap = entry.records?.[safeMode] || {};
      const qRaw = params.q !== undefined && params.q !== null ? String(params.q).trim() : "";
      const qLower = qRaw ? qRaw.toLowerCase() : "";
      const minConf =
        params.min_confidence !== undefined &&
        params.min_confidence !== null &&
        params.min_confidence !== ""
          ? Number(params.min_confidence)
          : null;

      let filtered = Object.values(recMap).filter((r) => {
        if (params.record_type && r.record_type !== params.record_type) return false;
        if (params.node_type && r.node_type !== params.node_type) return false;
        if (params.edge_rel && r.edge_rel !== params.edge_rel) return false;
        if (params.status && r.status !== params.status) return false;
        if (params.polarity && r.polarity !== params.polarity) return false;
        if (params.evidence_tier && r.evidence_tier !== params.evidence_tier) return false;
        if (params.delta_state && r.delta_state !== params.delta_state) return false;
        if (minConf !== null && Number.isFinite(minConf)) {
          if (typeof r.confidence !== "number" || r.confidence < minConf) return false;
        }
        if (qLower) {
          const inId = String(r.record_id || "").toLowerCase().includes(qLower);
          const inLabel = !inId && String(r.label || "").toLowerCase().includes(qLower);
          const inJson = !inId && !inLabel && recordContainsLower(r.record, qLower);
          if (!inId && !inLabel && !inJson) return false;
        }
        return true;
      });

      const sortBy = String(params.sort_by || "record_id");
      const desc = String(params.sort_dir || "asc").toLowerCase() === "desc";
      filtered.sort((a, b) => {
        const ord = compareSortValues(a[sortBy] ?? a.record_id, b[sortBy] ?? b.record_id);
        const primary = desc ? -ord : ord;
        if (primary !== 0) return primary;
        return compareSortValues(a.record_id, b.record_id);
      });

      const total = filtered.length;
      const includeRecord =
        params.include_record === undefined || params.include_record === null
          ? true
          : Boolean(params.include_record);
      const items = filtered.slice(safeOffset, safeOffset + safeLimit).map((r) => {
        const item = {
          record_id: r.record_id,
          record_type: r.record_type,
          node_type: r.node_type ?? null,
          edge_rel: r.edge_rel ?? null,
          label: r.label,
          status: r.status ?? null,
          polarity: r.polarity ?? null,
          evidence_tier: r.evidence_tier ?? null,
          confidence: r.confidence ?? null,
          delta_state: r.delta_state,
          origin_file: r.origin_file,
          origin_line: r.origin_line,
        };
        if (includeRecord) item.record = r.record;
        return item;
      });

      return {
        graph_id: slug,
        mode: safeMode,
        total,
        offset: safeOffset,
        limit: safeLimit,
        items,
      };
    },
    deltas: (slug) => ({
      graph_id: slug,
      deltas: slugsMap[slug]?.deltas || [],
    }),
    audit: (slug = null, mode = "folded") => {
      const safeMode = mode === "canonical" ? "canonical" : "folded";
      const report = compiled.audit?.[safeMode] || {
        mode: safeMode,
        overall_status: "pass",
        fail_count: 0,
        warn_count: 0,
        info_count: 0,
        graphs: [],
        findings: [],
      };
      if (!slug) return report;
      const summary = (report.graphs || []).find((g) => g.graph_id === slug) || null;
      if (!summary) return { summary: null, findings: [] };
      const findings = (report.findings || []).filter((f) => f.graph_id === slug);
      return { summary, findings };
    },
    auditWorkspace: () => {
      const filesJson = JSON.stringify(normalizedFiles);
      return JSON.parse(wasm_audit_workspace(filesJson));
    },
    search: (params = {}) => {
      const qRaw = String(params.q || "");
      const safeLimit = Math.min(200, Math.max(1, Math.floor(Number(params.limit) || 40)));
      const minConf =
        params.min_confidence !== undefined &&
        params.min_confidence !== null &&
        params.min_confidence !== ""
          ? Number(params.min_confidence)
          : null;

      const matchesFacets = (d) => {
        if (params.graph && d.graph_id !== params.graph) return false;
        if (params.record_type && d.record_type !== params.record_type) return false;
        if (params.node_type && d.node_type !== params.node_type) return false;
        if (params.status && d.status !== params.status) return false;
        if (params.polarity && d.polarity !== params.polarity) return false;
        if (params.evidence_tier && d.evidence_tier !== params.evidence_tier) return false;
        if (minConf !== null && Number.isFinite(minConf)) {
          if (typeof d.confidence !== "number" || d.confidence < minConf) return false;
        }
        return true;
      };

      const qTokens = tokenizeSearchText(qRaw);
      if (qTokens.length === 0) {
        const hits = searchDocs
          .filter(matchesFacets)
          .slice(0, safeLimit)
          .map((d) => ({
            graph_id: d.graph_id,
            record_id: d.record_id,
            record_type: d.record_type,
            node_type: d.node_type,
            edge_rel: d.edge_rel,
            label: d.label,
            status: d.status,
            polarity: d.polarity,
            evidence_tier: d.evidence_tier,
            confidence: d.confidence,
            delta_state: d.delta_state,
            summary_snippet: d.summary,
          }));
        return { q: qRaw, count: hits.length, hits };
      }

      const nDocs = Math.max(1, searchDocs.length);
      const k1 = 1.2;
      const b = 0.75;
      const facetDocs = searchDocs.filter(matchesFacets);
      const scored = [];

      for (const doc of facetDocs) {
        let totalScore = 0;
        let allMatched = true;
        for (const qt of qTokens) {
          let tf = 0;
          for (const [term, count] of doc.tf.entries()) {
            if (term.startsWith(qt)) tf += count;
          }
          if (tf === 0) {
            allMatched = false;
            break;
          }
          totalScore += ((tf * (k1 + 1)) / (tf + k1 * (1 - b + (b * doc.docLen) / avgDocLen)));
        }
        if (allMatched) {
          // Negate to mirror SQLite FTS5 / knowgraph-rs BM25 rank convention (lower = better).
          const boost = Math.log(1 + nDocs / (1 + 1));
          scored.push({ doc, rank: -(totalScore * boost) });
        }
      }

      scored.sort((a, bItem) => {
        if (a.rank !== bItem.rank) return a.rank - bItem.rank;
        return compareSortValues(a.doc.record_id, bItem.doc.record_id);
      });

      const hits = scored.slice(0, safeLimit).map(({ doc, rank }) => ({
        graph_id: doc.graph_id,
        record_id: doc.record_id,
        record_type: doc.record_type,
        node_type: doc.node_type,
        edge_rel: doc.edge_rel,
        label: doc.label,
        status: doc.status,
        polarity: doc.polarity,
        evidence_tier: doc.evidence_tier,
        confidence: doc.confidence,
        delta_state: doc.delta_state,
        summary_snippet: makeSearchSnippet(doc.summary, qTokens),
        rank,
      }));
      return { q: qRaw, count: hits.length, hits };
    },
    ego: (slug, nodeId, hops = 1, mode = "folded") => {
      const safeMode = mode === "canonical" ? "canonical" : "folded";
      const skel = slugsMap[slug]?.skeletons?.[safeMode]?.force;
      const maxHops = Number(hops) >= 2 ? 2 : 1;
      if (!skel) return { center: nodeId, hops: maxHops, node_ids: [], edge_ids: [], distances: {} };
      const adj = buildAdjacencyFromEdges(skel.edges);
      const dist = new Map([[nodeId, 0]]);
      const queue = [[nodeId, 0]];
      while (queue.length > 0) {
        const [cur, d] = queue.shift();
        if (d >= maxHops) continue;
        for (const nb of adj.get(cur) || []) {
          if (!dist.has(nb.other)) {
            dist.set(nb.other, d + 1);
            queue.push([nb.other, d + 1]);
          }
        }
      }
      const nodeIds = Array.from(dist.keys()).sort();
      const edgeIds = (skel.edges || [])
        .filter((e) => dist.has(String(e.src)) && dist.has(String(e.dst)))
        .map((e) => String(e.id))
        .sort();
      return {
        center: nodeId,
        hops: maxHops,
        node_ids: nodeIds,
        edge_ids: edgeIds,
        distances: Object.fromEntries(dist.entries()),
      };
    },
    shortestPath: (slug, src, dst, mode = "folded") => {
      if (src === dst) return { found: true, length: 0, node_ids: [src], edge_ids: [] };
      const safeMode = mode === "canonical" ? "canonical" : "folded";
      const skel = slugsMap[slug]?.skeletons?.[safeMode]?.force;
      if (!skel) return { found: false, length: -1, node_ids: [], edge_ids: [] };
      const adj = buildAdjacencyFromEdges(skel.edges);
      const parent = new Map();
      const visited = new Set([src]);
      const queue = [src];
      let found = false;
      while (queue.length > 0) {
        const cur = queue.shift();
        if (cur === dst) {
          found = true;
          break;
        }
        for (const nb of adj.get(cur) || []) {
          if (!visited.has(nb.other)) {
            visited.add(nb.other);
            parent.set(nb.other, { prev: cur, edgeId: nb.edgeId });
            queue.push(nb.other);
          }
        }
      }
      if (!found) return { found: false, length: -1, node_ids: [], edge_ids: [] };
      const nodeIds = [];
      const edgeIds = [];
      let cur = dst;
      while (cur !== src) {
        nodeIds.push(cur);
        const step = parent.get(cur);
        edgeIds.push(step.edgeId);
        cur = step.prev;
      }
      nodeIds.push(src);
      nodeIds.reverse();
      edgeIds.reverse();
      return { found: true, length: edgeIds.length, node_ids: nodeIds, edge_ids: edgeIds };
    },
    archiveList: () => ({
      total: archivePayload.total ?? (archivePayload.items || []).length,
      items: archivePayload.items || [],
      grouped: archivePayload.grouped || {},
      files: archivePayload.items || [],
    }),
    archiveFile: (filename, diffWithLive = true) => {
      const safeName = String(filename || "").trim();
      if (!safeName || safeName.includes("/") || safeName.includes("\\") || safeName.includes("..")) {
        throw new Error("Invalid archive filename");
      }
      const archContent = rawFilesByRelpath.get(`archive/${safeName}`);
      if (archContent === undefined) {
        throw new Error(`Archive file not found in local folder: archive/${safeName}`);
      }
      const stem = safeName.includes("__archived_") ? safeName.split("__archived_")[0] : "";
      const liveEntry = stem && !stem.includes("__") ? slugsMap[stem] : null;
      let currentJson = "";
      if (liveEntry && diffWithLive) {
        const foldedRecords = Object.values(liveEntry.records?.folded || {});
        const liveNodes = foldedRecords
          .filter((r) => r.record_type === "node")
          .map((r) => r.record_id);
        const liveEdges = foldedRecords
          .filter((r) => r.record_type === "edge")
          .map((r) => r.record_id);
        currentJson = JSON.stringify({
          slug: stem,
          live_nodes: liveNodes,
          live_edges: liveEdges,
        });
      }
      const archiveReq = JSON.stringify({
        filename: safeName,
        content: archContent,
        diff_with_live: Boolean(diffWithLive),
      });
      return JSON.parse(wasm_diff_archive(currentJson, archiveReq));
    },
    replay: (slug, upToDelta = 0) => {
      const entry = getSlugOrThrow(slug);
      const pinnedCoords = {};
      for (const node of entry.skeletons?.folded?.force?.nodes || []) {
        pinnedCoords[node.id] = [Number(node.x) || 0, Number(node.y) || 0];
      }
      const graphReq = JSON.stringify({
        slug,
        relpath: `graphs/${slug}.jsonl`,
        graph_jsonl: entry.raw_graph_jsonl || "",
        schema: rawSchemaObj,
        pinned_coords: pinnedCoords,
      });
      const deltasReq = JSON.stringify(entry.raw_deltas || []);
      const clampedUpTo = Math.max(0, Math.floor(Number(upToDelta) || 0));
      return JSON.parse(wasm_replay_graph(graphReq, deltasReq, clampedUpTo));
    },
    validateDeltaDraft: (draft) => {
      const targetGraph = String(draft?.target_graph || "").trim();
      const entry = targetGraph ? slugsMap[targetGraph] : null;
      const graphReq = JSON.stringify({
        slug: targetGraph || "graph",
        relpath: `graphs/${targetGraph || "graph"}.jsonl`,
        graph_jsonl: entry?.raw_graph_jsonl || "",
        schema: rawSchemaObj,
        timestamps: nowUtcTimestamps(),
      });
      const deltasReq = JSON.stringify(entry?.raw_deltas || []);
      return JSON.parse(wasm_validate_delta(graphReq, deltasReq, JSON.stringify(draft || {})));
    },
    raw: (slug, file = "graph", lineStart = 1, lineEnd = 80) => {
      const rawFile = String(file || "graph").trim();
      if (rawFile.includes("..") || rawFile.includes("\\") || rawFile.startsWith("/")) {
        throw new Error("Invalid raw file path");
      }
      let relpath;
      if (rawFile === "graph" || rawFile === `graphs/${slug}.jsonl`) {
        relpath = `graphs/${slug}.jsonl`;
      } else if (rawFile === "schema.json" || rawFile === "index.json") {
        relpath = rawFile;
      } else if (rawFile.startsWith(`deltas/${slug}__`) && rawFile.endsWith(".jsonl")) {
        const dname = rawFile.slice("deltas/".length);
        if (dname.includes("/")) throw new Error("Invalid delta file for requested graph slug");
        relpath = rawFile;
      } else if (!rawFile.includes("/") && rawFile.startsWith(`${slug}__`) && rawFile.endsWith(".jsonl")) {
        relpath = `deltas/${rawFile}`;
      } else {
        throw new Error("Requested raw file is not associated with this graph slug");
      }
      const text = rawFilesByRelpath.get(relpath);
      if (text === undefined) {
        throw new Error(`File not found in local folder: ${relpath}`);
      }
      const allLines = text.split(/\r?\n/);
      if (allLines.length > 0 && allLines[allLines.length - 1] === "") {
        allLines.pop();
      }
      const total = allLines.length;
      const start = Math.max(1, Math.floor(Number(lineStart) || 1));
      const end =
        lineEnd === null || lineEnd === undefined
          ? total
          : Math.min(total, Math.max(start, Math.floor(Number(lineEnd))));
      const lines = [];
      for (let ln = start; ln <= end; ln += 1) {
        lines.push({ line: ln, text: allLines[ln - 1] ?? "" });
      }
      return {
        relpath,
        total_lines: total,
        line_start: start,
        line_end: end,
        lines,
      };
    },
    reload: async () => {
      const refreshed = rootHandle
        ? await loadLocalKnowledgeGraphsWorkspace(rootHandle)
        : await compileLocalFilesWithWasm(normalizedFiles, folderName, null);
      return {
        status: "ok",
        cache_hit: false,
        full_rebuild: true,
        dirty_slugs: [],
        deleted_slugs: [],
        total_slugs: refreshed.slugCount,
        elapsed_ms: refreshed.elapsedMs,
        global_hash: refreshed.globalHash,
        local_mode: true,
        wasm: true,
        workspace: refreshed,
      };
    },
  };
}

/**
 * Compiles an in-memory array of `{ relpath, content, size_bytes? }` files using the
 * vendored `knowgraph-core` WASM compiler into a Local Mode provider matching `knowgraph-rs`.
 *
 * @param {Array<{ relpath: string, content: string, size_bytes?: number, mime_type?: string, mtime_ns?: number }>} filesArray
 * @param {string} [folderName="knowledge-graphs"]
 * @param {FileSystemDirectoryHandle|null} [rootHandle=null]
 * @returns {Promise<object>}
 */
export async function compileLocalFilesWithWasm(
  filesArray,
  folderName = "knowledge-graphs",
  rootHandle = null
) {
  const startedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
  await ensureWasmLoaded();
  const normalizedFiles = normalizeInputFiles(filesArray);
  const compiled = JSON.parse(wasm_compile_workspace(JSON.stringify(normalizedFiles)));
  const finishedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
  const elapsedMs = Math.round((finishedAt - startedAt) * 10) / 10;
  return buildWorkspaceProvider(compiled, normalizedFiles, folderName, rootHandle, elapsedMs);
}

/**
 * Loads a local `knowledge-graphs/` directory strictly read-only into an in-memory
 * WASM-compiled workspace compatible with all KnowGraph UI views.
 *
 * @param {FileSystemDirectoryHandle} rootHandle
 * @returns {Promise<object>}
 */
export async function loadLocalKnowledgeGraphsWorkspace(rootHandle) {
  const targetHandle = await resolveKnowledgeGraphsHandle(rootHandle);
  const entries = await listLocalFiles(targetHandle);
  entries.sort((a, b) => a.path.localeCompare(b.path));

  const filesArray = [];
  for (const entry of entries) {
    const file = await entry.handle.getFile();
    let content = "";
    const lower = entry.path.toLowerCase();
    const isTextCandidate =
      lower.endsWith(".json") ||
      lower.endsWith(".jsonl") ||
      lower.endsWith(".ndjson") ||
      lower.endsWith(".txt") ||
      lower.endsWith(".md") ||
      entry.path.startsWith("archive/");
    if (isTextCandidate) {
      content = await file.text();
    }
    filesArray.push({
      relpath: entry.path,
      content,
      size_bytes: typeof file.size === "number" ? file.size : undefined,
      mime_type: file.type || undefined,
      mtime_ns: typeof file.lastModified === "number" ? file.lastModified * 1_000_000 : undefined,
    });
  }

  return compileLocalFilesWithWasm(
    filesArray,
    targetHandle.name || "knowledge-graphs",
    rootHandle
  );
}

const WORKSPACE_ROOT_DIRS = new Set(["graphs", "deltas", "archive", "schema"]);

function normalizeFileMapEntries(fileMap) {
  if (!fileMap || typeof fileMap !== "object") {
    throw new TypeError("fileMap must be a plain object mapping relative paths to text content.");
  }

  let entries = [];
  for (const [rawKey, rawVal] of Object.entries(fileMap)) {
    const cleanKey = String(rawKey || "")
      .replace(/\\/g, "/")
      .replace(/^\/+/, "")
      .replace(/^\.\//, "")
      .trim();
    if (!cleanKey || cleanKey.endsWith("/") || cleanKey.includes("..")) continue;
    entries.push({
      relpath: cleanKey,
      content: typeof rawVal === "string" ? rawVal : String(rawVal ?? ""),
    });
  }

  if (entries.length === 0) {
    throw new Error("No readable knowledge-graph files were found.");
  }

  // Strip common wrapper directories (e.g. `my-export/knowledge-graphs/graphs/a.jsonl` -> `graphs/a.jsonl`)
  // while preserving canonical workspace directories (`graphs/`, `deltas/`, `archive/`, `schema/`).
  for (let depth = 0; depth < 6; depth += 1) {
    const firstSlash = entries[0].relpath.indexOf("/");
    if (firstSlash <= 0) break;
    const candidate = entries[0].relpath.slice(0, firstSlash);
    if (WORKSPACE_ROOT_DIRS.has(candidate.toLowerCase())) break;
    const prefix = `${candidate}/`;
    const allShare = entries.every(
      (e) => e.relpath.startsWith(prefix) && e.relpath.length > prefix.length
    );
    if (!allShare) break;
    entries = entries.map((e) => ({
      relpath: e.relpath.slice(prefix.length),
      content: e.content,
    }));
  }

  // If bare `.jsonl` files were uploaded at root without any `graphs/` directory,
  // place them under `graphs/<name>` so even a single dropped `.jsonl` file loads cleanly.
  const hasGraphsDir = entries.some((e) => e.relpath.startsWith("graphs/"));
  if (!hasGraphsDir) {
    entries = entries.map((e) => {
      if (!e.relpath.includes("/") && e.relpath.toLowerCase().endsWith(".jsonl")) {
        return { relpath: `graphs/${e.relpath}`, content: e.content };
      }
      return e;
    });
  }

  return entries;
}

/**
 * Compiles an in-memory `{ [relPath]: textContent }` map (from ZIP, file upload,
 * webkitdirectory, or GitHub raw fetch) using `knowgraph-core` WASM into a Local Mode
 * workspace provider.
 *
 * @param {Record<string, string>} fileMap
 * @param {string} [sourceLabel="Uploaded Files"]
 * @returns {Promise<object>}
 */
export async function createLocalModeProviderFromFileMap(
  fileMap,
  sourceLabel = "Uploaded Files"
) {
  const entries = normalizeFileMapEntries(fileMap);
  const label = String(sourceLabel || "Uploaded Files").trim() || "Uploaded Files";
  const provider = await compileLocalFilesWithWasm(entries, label, null);
  return {
    ...provider,
    isLocalMode: true,
    sourceLabel: label,
  };
}

