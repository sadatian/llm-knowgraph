/**
 * Strict-CSP ES module wrapping the browser File System Access API
 * for strictly read-only access to a local `knowledge-graphs/` directory
 * and client-side Local Mode graph projection (zero server / zero OAuth).
 */

const DEFAULT_NODE_STYLES = {
  method: { shape: "round-rectangle", color: "#38bdf8", border: "#0284c7", badge: "M" },
  tool: { shape: "hexagon", color: "#a78bfa", border: "#7c3aed", badge: "T" },
  concept: { shape: "ellipse", color: "#34d399", border: "#059669", badge: "C" },
  dataset: { shape: "barrel", color: "#fbbf24", border: "#d97706", badge: "D" },
  compound: { shape: "diamond", color: "#f472b6", border: "#db2777", badge: "X" },
  claim: { shape: "tag", color: "#fb923c", border: "#ea580c", badge: "!" },
  source: { shape: "rectangle", color: "#94a3b8", border: "#475569", badge: "S" },
  event: { shape: "star", color: "#facc15", border: "#ca8a04", badge: "E" },
  person: { shape: "ellipse", color: "#60a5fa", border: "#2563eb", badge: "P" },
  org: { shape: "octagon", color: "#2dd4bf", border: "#0d9488", badge: "O" },
  location: { shape: "triangle", color: "#c084fc", border: "#9333ea", badge: "L" },
};

const DEFAULT_EDGE_STYLES = {
  uses: { color: "#60a5fa", style: "solid", dir: "directed" },
  supports: { color: "#34d399", style: "solid", dir: "directed" },
  contradicts: { color: "#f87171", style: "dashed", dir: "symmetric" },
  failed_because: { color: "#ef4444", style: "dashed", dir: "directed" },
  supersedes: { color: "#fbbf24", style: "solid", dir: "directed" },
  isomorphic_to: { color: "#c084fc", style: "dotted", dir: "symmetric" },
  related_to: { color: "#94a3b8", style: "dotted", dir: "symmetric" },
  part_of: { color: "#38bdf8", style: "solid", dir: "directed" },
  produced_by: { color: "#a78bfa", style: "solid", dir: "directed" },
  interacts_with: { color: "#f472b6", style: "solid", dir: "symmetric" },
  alternative_to: { color: "#fb923c", style: "dashed", dir: "symmetric" },
  same_as_candidate: { color: "#facc15", style: "dotted", dir: "symmetric" },
  causes: { color: "#f97316", style: "solid", dir: "directed" },
  applies_to: { color: "#2dd4bf", style: "solid", dir: "directed" },
};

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

function parseJsonlRecords(text, relpath) {
  const records = [];
  const errors = [];
  const cleaned = String(text || "").replace(/^\uFEFF/, "");
  const lines = cleaned.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const trimmed = lines[i].trim();
    if (!trimmed) continue;
    try {
      const obj = JSON.parse(trimmed);
      if (obj && typeof obj === "object" && !Array.isArray(obj)) {
        records.push({ line_no: i + 1, data: obj });
      } else {
        errors.push({ file: relpath, line_no: i + 1, error: "Expected JSON object" });
      }
    } catch (err) {
      errors.push({ file: relpath, line_no: i + 1, error: String(err.message || err) });
    }
  }
  return { records, errors };
}

function buildVisualSchema(rawSchema) {
  const raw = rawSchema && typeof rawSchema === "object" ? rawSchema : {};
  const nodeStyles = { ...DEFAULT_NODE_STYLES };
  const fallbackColors = ["#22d3ee", "#818cf8", "#4ade80", "#fb7185", "#fcd34d"];
  let idx = 0;
  for (const key of Object.keys(raw.node_types || {})) {
    if (!nodeStyles[key]) {
      const c = fallbackColors[idx % fallbackColors.length];
      nodeStyles[key] = {
        shape: "round-rectangle",
        color: c,
        border: c,
        badge: key.slice(0, 1).toUpperCase(),
      };
      idx += 1;
    }
  }
  const edgeStyles = { ...DEFAULT_EDGE_STYLES };
  for (const key of Object.keys(raw.edge_types || {})) {
    if (!edgeStyles[key]) {
      edgeStyles[key] = { color: "#94a3b8", style: "solid", dir: "directed" };
    }
  }
  return {
    schema_version: raw.schema_version || "1.1.1",
    raw,
    visual: {
      node_styles: nodeStyles,
      edge_styles: edgeStyles,
    },
  };
}

function computeCircularPositions(ids, radiusBase = 220) {
  const sorted = [...ids].sort();
  const n = sorted.length;
  const pos = new Map();
  if (n === 0) return pos;
  if (n === 1) {
    pos.set(sorted[0], { x: 0, y: 0 });
    return pos;
  }
  const r = Math.max(radiusBase, 55 * Math.sqrt(n));
  sorted.forEach((id, i) => {
    const angle = (2 * Math.PI * i) / n;
    pos.set(id, {
      x: Math.round(Math.cos(angle) * r),
      y: Math.round(Math.sin(angle) * r),
    });
  });
  return pos;
}

const SET_UNION_ARRAY_KEYS = new Set(["aliases", "tags", "xrefs"]);
const DEFAULT_SYMMETRIC_RELS = new Set([
  "contradicts",
  "isomorphic_to",
  "related_to",
  "interacts_with",
  "alternative_to",
  "same_as_candidate",
]);

function getSymmetricRels(rawSchema) {
  const ed = rawSchema?.edge_directionality;
  if (!ed || typeof ed !== "object") return DEFAULT_SYMMETRIC_RELS;
  const out = new Set();
  for (const [rel, spec] of Object.entries(ed)) {
    if (spec && typeof spec === "object" && spec.dir === "symmetric") {
      out.add(rel);
    }
  }
  return out.size > 0 ? out : DEFAULT_SYMMETRIC_RELS;
}

function stableJson(value) {
  if (value === null || typeof value !== "object") return JSON.stringify(value);
  if (Array.isArray(value)) return `[${value.map(stableJson).join(",")}]`;
  const keys = Object.keys(value).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${stableJson(value[k])}`).join(",")}}`;
}

function recordsEquivalent(a, b) {
  const strip = (obj) => {
    const out = {};
    for (const [k, v] of Object.entries(obj || {})) {
      if (k !== "updated_at" && k !== "recorded_at") out[k] = v;
    }
    return out;
  };
  return stableJson(strip(a)) === stableJson(strip(b));
}

function setUnionList(existing, incoming) {
  const out = Array.isArray(existing) ? existing.slice() : [];
  const seen = new Set(out.map(stableJson));
  for (const item of incoming) {
    const key = stableJson(item);
    if (!seen.has(key)) {
      out.push(item);
      seen.add(key);
    }
  }
  return out;
}

function dateFromIso(ts) {
  if (typeof ts === "string" && ts.length >= 10 && ts[4] === "-" && ts[7] === "-") {
    return ts.slice(0, 10);
  }
  return String(ts || "");
}

function canonicalizeSymmetricEdge(edge, symmetricRels) {
  const rel = edge?.rel;
  const src = edge?.src;
  const dst = edge?.dst;
  if (symmetricRels.has(rel) && typeof src === "string" && typeof dst === "string" && src > dst) {
    edge.src = dst;
    edge.dst = src;
    if (typeof edge.id === "string") {
      const oldPrefix = `edge:${src}__${rel}__${dst}__`;
      const newPrefix = `edge:${dst}__${rel}__${src}__`;
      if (edge.id.startsWith(oldPrefix)) {
        edge.id = newPrefix + edge.id.slice(oldPrefix.length);
      }
    }
    return true;
  }
  return false;
}

function makeLocalCollisionId(slug, targetId, suffix) {
  const safe = String(targetId || "item")
    .toLowerCase()
    .replace(/[^a-z0-9_]/g, "_")
    .slice(0, 36);
  const sfx = String(suffix || "").replace(/[^a-z0-9_]/g, "_").slice(0, 24);
  return `conflict:delta_collision_${safe}_${sfx}`;
}

function deepMergeProperties(target, patch, prefix, filename, ts, priorWrites, collisions, diffs) {
  for (const [key, val] of Object.entries(patch || {})) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (val === null) {
      if (Object.prototype.hasOwnProperty.call(target, key)) {
        delete target[key];
        diffs.push(`del ${path}`);
      }
      priorWrites.delete(path);
      continue;
    }
    if (
      val &&
      typeof val === "object" &&
      !Array.isArray(val) &&
      target[key] &&
      typeof target[key] === "object" &&
      !Array.isArray(target[key])
    ) {
      deepMergeProperties(target[key], val, path, filename, ts, priorWrites, collisions, diffs);
      continue;
    }
    if (SET_UNION_ARRAY_KEYS.has(key) && Array.isArray(val)) {
      const prev = Array.isArray(target[key]) ? target[key] : [];
      const merged = setUnionList(prev, val);
      if (merged.length !== prev.length) {
        target[key] = merged;
        diffs.push(`union ${path} (+${merged.length - prev.length})`);
      }
      continue;
    }
    let keepIncoming = true;
    const prevWrite = priorWrites.get(path);
    if (prevWrite && prevWrite.filename !== filename && stableJson(prevWrite.val) !== stableJson(val)) {
      collisions.push({ path, oldVal: prevWrite.val, oldDf: prevWrite.filename, newVal: val, newDf: filename });
      if (prevWrite.ts && ts < prevWrite.ts) keepIncoming = false;
    }
    if (keepIncoming) {
      const oldV = target[key];
      target[key] = structuredClone(val);
      priorWrites.set(path, { val: structuredClone(val), filename, ts });
      if (stableJson(oldV) !== stableJson(val)) diffs.push(`set ${path}`);
    }
  }
}

function applyUpdateRecord(
  existing,
  targetId,
  payload,
  protectedKeys,
  nullableKeys,
  allowSetUnion,
  priorWrites,
  slug,
  filename,
  relpath,
  seq,
  lineNo,
  ts,
  source,
  conflictsMap,
  opKind
) {
  const rec = existing.record;
  const collisions = [];
  const diffs = [];
  for (const [k, v] of Object.entries(payload || {})) {
    if (k === "properties" && v && typeof v === "object" && !Array.isArray(v)) {
      if (!rec.properties || typeof rec.properties !== "object" || Array.isArray(rec.properties)) {
        rec.properties = {};
      }
      deepMergeProperties(rec.properties, v, "properties", filename, ts, priorWrites, collisions, diffs);
      continue;
    }
    if (allowSetUnion && SET_UNION_ARRAY_KEYS.has(k) && Array.isArray(v)) {
      const curList = Array.isArray(rec[k]) ? rec[k] : [];
      const merged = setUnionList(curList, v);
      if (merged.length !== curList.length) {
        rec[k] = merged;
        diffs.push(`union ${k} (+${merged.length - curList.length})`);
      }
      continue;
    }
    if (v === null) {
      if (nullableKeys.has(k)) {
        rec[k] = null;
        diffs.push(`set ${k}=null`);
      } else if (!protectedKeys.has(k) && Object.prototype.hasOwnProperty.call(rec, k)) {
        delete rec[k];
        diffs.push(`del ${k}`);
      }
      priorWrites.delete(k);
      continue;
    }
    let keepIncoming = true;
    const prevWrite = priorWrites.get(k);
    if (prevWrite && prevWrite.filename !== filename && stableJson(prevWrite.val) !== stableJson(v)) {
      collisions.push({ path: k, oldVal: prevWrite.val, oldDf: prevWrite.filename, newVal: v, newDf: filename });
      if (prevWrite.ts && ts < prevWrite.ts) keepIncoming = false;
    }
    if (keepIncoming) {
      const oldV = rec[k];
      rec[k] = structuredClone(v);
      priorWrites.set(k, { val: structuredClone(v), filename, ts });
      if (stableJson(oldV) !== stableJson(v)) diffs.push(`set ${k}`);
    }
  }
  if (ts) rec.updated_at = ts;
  if (existing.delta_state === "base") existing.delta_state = "updated";
  let collisionId = null;
  if (collisions.length > 0) {
    for (const c of collisions) {
      collisionId = makeLocalCollisionId(slug, targetId, `${opKind}_${c.path}_${seq}_${lineNo}`);
      conflictsMap.set(collisionId, {
        record: {
          record_type: "conflict",
          id: collisionId,
          kind: "delta_collision",
          refs: [targetId],
          note: `Uncompacted ${opKind} collision on ${targetId}.${c.path}: ${c.oldDf}=${JSON.stringify(c.oldVal)} vs ${c.newDf}=${JSON.stringify(c.newVal)}; kept latest (${ts})`.slice(0, 240),
          source: source || filename,
          status: "open",
          created_at: ts,
          resolved_at: null,
          resolution_note: null,
          resolved_by: null,
        },
        delta_state: "added",
        origin_file: relpath,
        origin_line: lineNo,
      });
    }
  }
  return { outcome: collisions.length > 0 ? "collision" : "applied", collisionId, diffs };
}

function applyDeltaOps(
  slug,
  nodesMap,
  edgesMap,
  conflictsMap,
  deltaOps,
  filename,
  relpath,
  seq,
  dMeta,
  symmetricRels,
  nodeDeltaWrites,
  edgeDeltaWrites
) {
  const outcomes = [];
  for (const rec of deltaOps) {
    const d = rec.data || {};
    const op = String(d.op || "");
    const targetId = String(d.target_id || "");
    const reason = String(d.reason || "");
    const source = String(d.source || "");
    const ts = String(d.ts || dMeta?.created_at || "");
    const payload = d.data && typeof d.data === "object" && !Array.isArray(d.data) ? structuredClone(d.data) : {};

    let outcome = "applied";
    let collisionId = null;
    let diffSummary = [];

    if (op === "add_node") {
      const nodeObj = { record_type: "node", id: targetId, ...payload };
      const nid = String(nodeObj.id || targetId);
      if (!nodesMap.has(nid)) {
        nodesMap.set(nid, {
          record: nodeObj,
          delta_state: "added",
          origin_file: relpath,
          origin_line: rec.line_no,
        });
        diffSummary = [`added node ${nid}`];
      } else if (recordsEquivalent(nodesMap.get(nid).record, nodeObj)) {
        outcome = "noop_duplicate";
      } else {
        outcome = "collision";
        collisionId = makeLocalCollisionId(slug, nid, `add_node_${seq}_${rec.line_no}`);
        conflictsMap.set(collisionId, {
          record: {
            record_type: "conflict",
            id: collisionId,
            kind: "delta_collision",
            refs: [nid],
            note: `add_node collision on ${nid} in ${filename}:${rec.line_no}; existing node retained`.slice(0, 240),
            source: source || filename,
            status: "open",
            created_at: ts,
            resolved_at: null,
            resolution_note: null,
            resolved_by: null,
          },
          delta_state: "added",
          origin_file: relpath,
          origin_line: rec.line_no,
        });
      }
    } else if (op === "update_node") {
      const existing = nodesMap.get(targetId);
      if (!existing) {
        outcome = "missing_target";
      } else {
        if (!nodeDeltaWrites.has(targetId)) nodeDeltaWrites.set(targetId, new Map());
        const res = applyUpdateRecord(
          existing,
          targetId,
          payload,
          new Set(["id", "record_type", "type", "label"]),
          new Set(["valid_to", "updated_at"]),
          true,
          nodeDeltaWrites.get(targetId),
          slug,
          filename,
          relpath,
          seq,
          rec.line_no,
          ts,
          source,
          conflictsMap,
          "update_node"
        );
        outcome = res.outcome;
        collisionId = res.collisionId;
        diffSummary = res.diffs;
      }
    } else if (op === "add_edge") {
      const edgeObj = { record_type: "edge", id: targetId, ...payload };
      const swapped = canonicalizeSymmetricEdge(edgeObj, symmetricRels);
      const eid = String(edgeObj.id || targetId);
      if (!edgesMap.has(eid)) {
        edgesMap.set(eid, {
          record: edgeObj,
          delta_state: "added",
          origin_file: relpath,
          origin_line: rec.line_no,
        });
        diffSummary = [swapped ? `added edge ${eid} (canonicalized src<dst)` : `added edge ${eid}`];
      } else if (recordsEquivalent(edgesMap.get(eid).record, edgeObj)) {
        outcome = "noop_duplicate";
      } else {
        outcome = "collision";
        collisionId = makeLocalCollisionId(slug, eid, `add_edge_${seq}_${rec.line_no}`);
        conflictsMap.set(collisionId, {
          record: {
            record_type: "conflict",
            id: collisionId,
            kind: "delta_collision",
            refs: [eid],
            note: `add_edge collision on ${eid} in ${filename}:${rec.line_no}; existing edge retained`.slice(0, 240),
            source: source || filename,
            status: "open",
            created_at: ts,
            resolved_at: null,
            resolution_note: null,
            resolved_by: null,
          },
          delta_state: "added",
          origin_file: relpath,
          origin_line: rec.line_no,
        });
      }
    } else if (op === "update_edge") {
      const existing = edgesMap.get(targetId);
      if (!existing) {
        outcome = "missing_target";
      } else {
        if (!edgeDeltaWrites.has(targetId)) edgeDeltaWrites.set(targetId, new Map());
        const res = applyUpdateRecord(
          existing,
          targetId,
          payload,
          new Set(["id", "record_type", "src", "rel", "dst"]),
          new Set(["valid_to", "updated_at", "superseded_by"]),
          false,
          edgeDeltaWrites.get(targetId),
          slug,
          filename,
          relpath,
          seq,
          rec.line_no,
          ts,
          source,
          conflictsMap,
          "update_edge"
        );
        outcome = res.outcome;
        collisionId = res.collisionId;
        diffSummary = res.diffs;
      }
    } else if (op === "supersede_edge") {
      const existing = edgesMap.get(targetId);
      if (!existing) {
        outcome = "missing_target";
      } else {
        const supBy = payload.new_edge_id ?? payload.superseded_by ?? null;
        existing.record.status = "superseded";
        existing.record.valid_to = typeof payload.valid_to === "string" ? payload.valid_to : dateFromIso(ts);
        existing.record.superseded_by = supBy;
        if (ts) existing.record.updated_at = ts;
        existing.delta_state = "status_changed";
        diffSummary = [`status=superseded, superseded_by=${supBy || ""}`];
      }
    } else if (op === "retract_edge") {
      const existing = edgesMap.get(targetId);
      if (!existing) {
        outcome = "missing_target";
      } else {
        existing.record.status = "retracted";
        existing.record.valid_to = typeof payload.valid_to === "string" ? payload.valid_to : dateFromIso(ts);
        if (ts) existing.record.updated_at = ts;
        if (!existing.record.properties || typeof existing.record.properties !== "object") {
          existing.record.properties = {};
        }
        existing.record.properties.retraction_reason = reason;
        existing.delta_state = "status_changed";
        diffSummary = ["status=retracted"];
      }
    } else if (op === "flag_conflict") {
      const confObj = {
        record_type: "conflict",
        id: targetId,
        status: "open",
        created_at: ts,
        source,
        note: reason,
        ...payload,
      };
      const cid = String(confObj.id || targetId);
      if (!conflictsMap.has(cid)) {
        conflictsMap.set(cid, {
          record: confObj,
          delta_state: "added",
          origin_file: relpath,
          origin_line: rec.line_no,
        });
        diffSummary = [`flagged conflict ${cid}`];
      } else if (recordsEquivalent(conflictsMap.get(cid).record, confObj)) {
        outcome = "noop_duplicate";
      } else {
        outcome = "collision";
        collisionId = makeLocalCollisionId(slug, cid, `flag_conflict_${seq}_${rec.line_no}`);
        conflictsMap.set(collisionId, {
          record: {
            record_type: "conflict",
            id: collisionId,
            kind: "delta_collision",
            refs: [cid],
            note: `flag_conflict collision on ${cid} in ${filename}:${rec.line_no}; existing conflict retained`.slice(0, 240),
            source: source || filename,
            status: "open",
            created_at: ts,
            resolved_at: null,
            resolution_note: null,
            resolved_by: null,
          },
          delta_state: "added",
          origin_file: relpath,
          origin_line: rec.line_no,
        });
      }
    } else if (op === "resolve_conflict") {
      const existing = conflictsMap.get(targetId);
      if (!existing) {
        outcome = "missing_target";
      } else {
        const newStatus = String(payload.status || "resolved");
        existing.record.status = newStatus;
        existing.record.resolved_at = ts;
        existing.record.resolution_note = reason || payload.resolution_note || null;
        existing.record.resolved_by = source || payload.resolved_by || null;
        existing.delta_state = "status_changed";
        diffSummary = [`conflict status=${newStatus}`];
      }
    } else {
      outcome = "invalid";
    }

    outcomes.push({
      line: rec.line_no,
      op,
      target_id: targetId,
      outcome,
      reason,
      source,
      ts,
      data: payload,
      collision_id: collisionId,
      diff_summary: diffSummary,
    });
  }
  return outcomes;
}

/**
 * Loads a local `knowledge-graphs/` directory strictly read-only into an in-memory
 * client-side workspace compatible with KnowGraph UI views (Meta, Overview, Subgraph,
 * Inspector, Table, Deltas, Audit, Schema, Archive, and Search).
 *
 * @param {FileSystemDirectoryHandle} rootHandle
 * @returns {Promise<object>}
 */
export async function loadLocalKnowledgeGraphsWorkspace(rootHandle) {
  const startedAt = performance.now();
  const targetHandle = await resolveKnowledgeGraphsHandle(rootHandle);
  const files = await listLocalFiles(targetHandle);
  files.sort((a, b) => a.path.localeCompare(b.path));

  let rawSchema = null;
  const graphEntries = new Map();
  const deltaEntries = new Map();
  const archiveFiles = [];

  for (const entry of files) {
    if (entry.path === "schema.json") {
      try {
        rawSchema = JSON.parse(await readLocalFileText(entry.handle));
      } catch {
        rawSchema = null;
      }
    } else if (entry.path.startsWith("graphs/") && entry.path.endsWith(".jsonl")) {
      const slug = entry.path.slice("graphs/".length, -".jsonl".length);
      if (slug && !slug.includes("/")) {
        graphEntries.set(slug, entry);
      }
    } else if (entry.path.startsWith("deltas/") && entry.path.endsWith(".jsonl")) {
      const fname = entry.path.slice("deltas/".length);
      const slug = fname.split("__")[0];
      if (slug) {
        if (!deltaEntries.has(slug)) deltaEntries.set(slug, []);
        deltaEntries.get(slug).push({ ...entry, filename: fname });
      }
    } else if (entry.path.startsWith("archive/")) {
      archiveFiles.push({
        filename: entry.name,
        relpath: entry.path,
        size_bytes: 0,
      });
    }
  }

  const schema = buildVisualSchema(rawSchema);
  const allSlugs = Array.from(new Set([...graphEntries.keys(), ...deltaEntries.keys()])).sort();
  const hubPos = computeCircularPositions(allSlugs, 240);

  const hubs = [];
  const overviewClusters = [];
  const overviewNodes = [];
  const overviewEdges = [];
  const skeletonsBySlug = new Map();
  const recordsBySlug = new Map();
  const deltasBySlug = new Map();
  const rawFilesByRelpath = new Map();
  const parseErrorsAll = [];

  let totalNodes = 0;
  let totalEdges = 0;
  let totalConflicts = 0;
  let totalDeltas = 0;

  const cols = Math.max(1, Math.ceil(Math.sqrt(Math.max(1, allSlugs.length))));
  const clusterSpacingX = 1400;
  const clusterSpacingY = 1050;

  for (let slugIdx = 0; slugIdx < allSlugs.length; slugIdx += 1) {
    const slug = allSlugs[slugIdx];
    const gEntry = graphEntries.get(slug);
    const dList = (deltaEntries.get(slug) || []).sort((a, b) => a.filename.localeCompare(b.filename));

    let metaData = {
      record_type: "_meta",
      graph_id: slug,
      title: slug.replace(/_/g, " "),
      summary: "",
      domain: "",
    };
    const canonicalNodes = new Map();
    const canonicalEdges = new Map();
    const canonicalConflicts = new Map();

    if (gEntry) {
      const text = await readLocalFileText(gEntry.handle);
      rawFilesByRelpath.set(gEntry.path, text);
      const { records, errors } = parseJsonlRecords(text, gEntry.path);
      parseErrorsAll.push(...errors);
      for (const rec of records) {
        const rtype = rec.data.record_type;
        if (rtype === "_meta") {
          metaData = rec.data;
        } else if (rtype === "node" && rec.data.id) {
          canonicalNodes.set(String(rec.data.id), {
            record: rec.data,
            delta_state: "base",
            origin_file: gEntry.path,
            origin_line: rec.line_no,
          });
        } else if (rtype === "edge" && rec.data.id) {
          canonicalEdges.set(String(rec.data.id), {
            record: rec.data,
            delta_state: "base",
            origin_file: gEntry.path,
            origin_line: rec.line_no,
          });
        } else if (rtype === "conflict" && rec.data.id) {
          canonicalConflicts.set(String(rec.data.id), {
            record: rec.data,
            delta_state: "base",
            origin_file: gEntry.path,
            origin_line: rec.line_no,
          });
        }
      }
    }

    const foldedNodes = new Map(
      Array.from(canonicalNodes.entries()).map(([k, v]) => [k, { ...v, record: structuredClone(v.record) }])
    );
    const foldedEdges = new Map(
      Array.from(canonicalEdges.entries()).map(([k, v]) => [k, { ...v, record: structuredClone(v.record) }])
    );
    const foldedConflicts = new Map(
      Array.from(canonicalConflicts.entries()).map(([k, v]) => [k, { ...v, record: structuredClone(v.record) }])
    );

    const symmetricRels = getSymmetricRels(rawSchema);
    const nodeDeltaWrites = new Map();
    const edgeDeltaWrites = new Map();

    // Parse all deltas first so we can sort strictly by (_delta_meta.created_at ASC, filename ASC)
    const preParsedDeltas = [];
    for (const df of dList) {
      const dText = await readLocalFileText(df.handle);
      rawFilesByRelpath.set(df.path, dText);
      const { records, errors } = parseJsonlRecords(dText, df.path);
      parseErrorsAll.push(...errors);
      const dMeta = records.find((r) => r.data.record_type === "_delta_meta")?.data || {};
      const ops = records.filter((r) => r.data.record_type === "delta");
      preParsedDeltas.push({ df, dMeta, ops });
    }
    preParsedDeltas.sort((a, b) => {
      const ca = String(a.dMeta?.created_at || "");
      const cb = String(b.dMeta?.created_at || "");
      if (ca !== cb) return ca < cb ? -1 : 1;
      return a.df.filename < b.df.filename ? -1 : a.df.filename > b.df.filename ? 1 : 0;
    });

    const parsedDeltas = [];
    for (let dIdx = 0; dIdx < preParsedDeltas.length; dIdx += 1) {
      const { df, dMeta, ops } = preParsedDeltas[dIdx];
      const outcomes = applyDeltaOps(
        slug,
        foldedNodes,
        foldedEdges,
        foldedConflicts,
        ops,
        df.filename,
        df.path,
        dIdx + 1,
        dMeta,
        symmetricRels,
        nodeDeltaWrites,
        edgeDeltaWrites
      );
      parsedDeltas.push({
        delta_seq: dIdx + 1,
        filename: df.filename,
        meta: dMeta,
        ops: outcomes,
      });
    }
    deltasBySlug.set(slug, parsedDeltas);

    const buildModeData = (modeName, nMap, eMap, cMap) => {
      const degrees = new Map();
      for (const nid of nMap.keys()) degrees.set(nid, 0);
      for (const eEntry of eMap.values()) {
        const s = String(eEntry.record.src || "");
        const t = String(eEntry.record.dst || "");
        if (degrees.has(s)) degrees.set(s, degrees.get(s) + 1);
        if (degrees.has(t)) degrees.set(t, degrees.get(t) + 1);
      }

      const positions = computeCircularPositions(Array.from(nMap.keys()), 180);
      const nodes = [];
      for (const [nid, entry] of nMap.entries()) {
        const p = positions.get(nid) || { x: 0, y: 0 };
        nodes.push({
          id: nid,
          type: String(entry.record.type || (nid.includes(":") ? nid.split(":")[0] : "concept")),
          label: String(entry.record.label || nid),
          status: String(entry.record.status || "active"),
          delta_state: entry.delta_state,
          conflict_flag: false,
          degree: degrees.get(nid) || 0,
          x: p.x,
          y: p.y,
        });
      }
      const edges = [];
      for (const [eid, entry] of eMap.entries()) {
        edges.push({
          id: eid,
          src: String(entry.record.src || ""),
          dst: String(entry.record.dst || ""),
          rel: String(entry.record.rel || "related_to"),
          dir: schema.visual.edge_styles[entry.record.rel]?.dir || "directed",
          polarity: String(entry.record.polarity || "asserted"),
          status: String(entry.record.status || "active"),
          delta_state: entry.delta_state,
          conflict_flag: false,
        });
      }

      const recordDetailMap = new Map();
      for (const [nid, entry] of nMap.entries()) {
        const incident = [];
        for (const e of edges) {
          if (e.src === nid) {
            incident.push({ ...e, direction: "out", other_id: e.dst });
          } else if (e.dst === nid) {
            incident.push({ ...e, direction: "in", other_id: e.src });
          }
        }
        recordDetailMap.set(nid, {
          graph_id: slug,
          mode: modeName,
          record_id: nid,
          record_type: "node",
          delta_state: entry.delta_state,
          origin_file: entry.origin_file,
          origin_line: entry.origin_line,
          record: entry.record,
          lineage: [],
          incident_edges: incident,
          conflicts: [],
        });
      }
      for (const [eid, entry] of eMap.entries()) {
        recordDetailMap.set(eid, {
          graph_id: slug,
          mode: modeName,
          record_id: eid,
          record_type: "edge",
          delta_state: entry.delta_state,
          origin_file: entry.origin_file,
          origin_line: entry.origin_line,
          record: entry.record,
          lineage: [],
          incident_edges: [],
          conflicts: [],
        });
      }
      for (const [cid, entry] of cMap.entries()) {
        recordDetailMap.set(cid, {
          graph_id: slug,
          mode: modeName,
          record_id: cid,
          record_type: "conflict",
          delta_state: entry.delta_state,
          origin_file: entry.origin_file,
          origin_line: entry.origin_line,
          record: entry.record,
          lineage: [],
          incident_edges: [],
          conflicts: [],
        });
      }

      const skeleton = {
        graph_id: slug,
        mode: modeName,
        layout: "force",
        meta: {
          ...metaData,
          node_count: nodes.length,
          edge_count: edges.length,
          conflict_count: cMap.size,
          delta_count: parsedDeltas.length,
        },
        nodes,
        edges,
      };
      return { skeleton, recordDetailMap };
    };

    const canonicalBuilt = buildModeData("canonical", canonicalNodes, canonicalEdges, canonicalConflicts);
    const foldedBuilt = buildModeData("folded", foldedNodes, foldedEdges, foldedConflicts);

    skeletonsBySlug.set(slug, {
      canonical: canonicalBuilt.skeleton,
      folded: foldedBuilt.skeleton,
    });
    recordsBySlug.set(slug, {
      canonical: canonicalBuilt.recordDetailMap,
      folded: foldedBuilt.recordDetailMap,
    });

    totalNodes += foldedNodes.size;
    totalEdges += foldedEdges.size;
    totalConflicts += foldedConflicts.size;
    totalDeltas += parsedDeltas.length;

    hubs.push({
      id: slug,
      title: String(metaData.title || slug),
      domain: String(metaData.domain || ""),
      summary: String(metaData.summary || ""),
      audit_status: parseErrorsAll.length > 0 ? "warn" : "pass",
      pos: hubPos.get(slug) || { x: 0, y: 0 },
      canonical_counts: {
        nodes: canonicalNodes.size,
        edges: canonicalEdges.size,
        conflicts: canonicalConflicts.size,
        deltas: 0,
      },
      folded_counts: {
        nodes: foldedNodes.size,
        edges: foldedEdges.size,
        conflicts: foldedConflicts.size,
        deltas: parsedDeltas.length,
      },
      meta: metaData,
    });

    const ox = (slugIdx % cols) * clusterSpacingX;
    const oy = Math.floor(slugIdx / cols) * clusterSpacingY;
    const clusterId = `cluster:${slug}`;
    overviewClusters.push({
      id: clusterId,
      graph_id: slug,
      label: String(metaData.title || slug),
      node_count: foldedBuilt.skeleton.nodes.length,
      edge_count: foldedBuilt.skeleton.edges.length,
    });
    for (const n of foldedBuilt.skeleton.nodes) {
      overviewNodes.push({
        ...n,
        id: `${slug}::${n.id}`,
        record_id: n.id,
        graph_id: slug,
        parent: clusterId,
        x: n.x + ox,
        y: n.y + oy,
      });
    }
    for (const e of foldedBuilt.skeleton.edges) {
      overviewEdges.push({
        ...e,
        id: `${slug}::${e.id}`,
        record_id: e.id,
        graph_id: slug,
        src: `${slug}::${e.src}`,
        dst: `${slug}::${e.dst}`,
      });
    }
  }

  const elapsedMs = Math.round((performance.now() - startedAt) * 10) / 10;
  const meta = {
    hubs,
    edges: [],
    kpis: {
      graph_count: allSlugs.length,
      total_nodes: totalNodes,
      total_edges: totalEdges,
      total_conflicts: totalConflicts,
      total_deltas: totalDeltas,
    },
    index_drift: { has_drift: false, items: [] },
  };
  const overview = {
    graph_count: allSlugs.length,
    clusters: overviewClusters,
    nodes: overviewNodes,
    edges: overviewEdges,
  };

  return {
    localMode: true,
    folderName: targetHandle.name || "knowledge-graphs",
    rootHandle,
    elapsedMs,
    slugCount: allSlugs.length,
    parseErrors: parseErrorsAll,
    health: () => ({
      status: "ok",
      ready: true,
      version: "4.0.0-local",
      cache_hit: false,
      last_build_ms: elapsedMs,
      slug_count: allSlugs.length,
      dirty_slugs: [],
      reload_requires_token: false,
      local_mode: true,
    }),
    schema: () => schema,
    meta: () => meta,
    overview: () => overview,
    skeleton: (slug, mode = "folded", layout = "force") => {
      const entry = skeletonsBySlug.get(slug);
      if (!entry) throw new Error(`Graph '${slug}' not found in local folder.`);
      const base = mode === "canonical" ? entry.canonical : entry.folded;
      return { ...base, layout: layout || "force" };
    },
    record: (slug, recordId, mode = "folded") => {
      const entry = recordsBySlug.get(slug);
      const map = entry ? (mode === "canonical" ? entry.canonical : entry.folded) : null;
      const rec = map?.get(recordId);
      if (!rec) throw new Error(`Record '${recordId}' not found in '${slug}'.`);
      return rec;
    },
    records: (slug, params = {}) => {
      const mode = params.mode === "canonical" ? "canonical" : "folded";
      const entry = recordsBySlug.get(slug);
      const map = entry ? entry[mode] : new Map();
      let items = Array.from(map.values()).map((r) => ({
        record_id: r.record_id,
        record_type: r.record_type,
        type: r.record.type || r.record.rel || r.record.kind || "",
        label: r.record.label || r.record.id || r.record_id,
        status: r.record.status || "",
        confidence: r.record.confidence ?? null,
        delta_state: r.delta_state,
        origin_file: r.origin_file,
        origin_line: r.origin_line,
        record: params.include_record ? r.record : undefined,
      }));
      if (params.record_type) {
        items = items.filter((i) => i.record_type === params.record_type);
      }
      if (params.q) {
        const q = String(params.q).toLowerCase();
        items = items.filter(
          (i) =>
            String(i.record_id).toLowerCase().includes(q) ||
            String(i.label).toLowerCase().includes(q)
        );
      }
      const total = items.length;
      const offset = Math.max(0, Number(params.offset) || 0);
      const limit = Math.max(1, Number(params.limit) || 100);
      return {
        graph_id: slug,
        mode,
        total,
        offset,
        limit,
        items: items.slice(offset, offset + limit),
      };
    },
    deltas: (slug) => ({
      graph_id: slug,
      deltas: deltasBySlug.get(slug) || [],
    }),
    audit: (slug = null, mode = "folded") => ({
      mode,
      summaries: hubs
        .filter((h) => !slug || h.id === slug)
        .map((h) => ({
          graph_id: h.id,
          mode,
          status: parseErrorsAll.length > 0 ? "warn" : "pass",
          fail_count: 0,
          warn_count: parseErrorsAll.length,
          info_count: 0,
          total_findings: parseErrorsAll.length,
          node_count: h.folded_counts.nodes,
          edge_count: h.folded_counts.edges,
          conflict_count: h.folded_counts.conflicts,
          delta_count: h.folded_counts.deltas,
        })),
      findings: parseErrorsAll.map((e) => ({
        code: "jsonl_parse_error",
        severity: "warn",
        graph_id: "__local__",
        origin_file: e.file,
        origin_line: e.line_no,
        message: e.error,
      })),
    }),
    search: (params = {}) => {
      const q = String(params.q || "").trim().toLowerCase();
      const typeFilter = params.record_type || "";
      const statusFilter = params.status || "";
      const results = [];
      for (const [slug, modes] of recordsBySlug.entries()) {
        for (const rec of modes.folded.values()) {
          if (typeFilter && rec.record_type !== typeFilter) continue;
          if (statusFilter && String(rec.record.status || "") !== statusFilter) continue;
          const hay = `${rec.record_id} ${rec.record.label || ""} ${rec.record.summary || ""}`.toLowerCase();
          if (!q || hay.includes(q)) {
            results.push({
              graph_id: slug,
              record_id: rec.record_id,
              record_type: rec.record_type,
              label: rec.record.label || rec.record_id,
              status: rec.record.status || "",
              snippet: rec.record.summary || rec.record.note || "",
            });
          }
          if (results.length >= 60) break;
        }
        if (results.length >= 60) break;
      }
      return { query: params.q || "", total: results.length, items: results };
    },
    ego: (slug, nodeId, hops = 1, mode = "folded") => {
      const skel = skeletonsBySlug.get(slug)?.[mode === "canonical" ? "canonical" : "folded"];
      if (!skel) return { center: nodeId, hops, node_ids: [], edge_ids: [], distances: {} };
      const adj = new Map();
      for (const e of skel.edges) {
        if (!adj.has(e.src)) adj.set(e.src, []);
        if (!adj.has(e.dst)) adj.set(e.dst, []);
        adj.get(e.src).push({ other: e.dst, edgeId: e.id });
        adj.get(e.dst).push({ other: e.src, edgeId: e.id });
      }
      const maxHops = hops >= 2 ? 2 : 1;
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
      const edgeIds = skel.edges
        .filter((e) => dist.has(e.src) && dist.has(e.dst))
        .map((e) => e.id)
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
      const skel = skeletonsBySlug.get(slug)?.[mode === "canonical" ? "canonical" : "folded"];
      if (!skel) return { found: false, length: 0, node_ids: [], edge_ids: [] };
      const adj = new Map();
      for (const e of skel.edges) {
        if (!adj.has(e.src)) adj.set(e.src, []);
        if (!adj.has(e.dst)) adj.set(e.dst, []);
        adj.get(e.src).push({ other: e.dst, edgeId: e.id });
        adj.get(e.dst).push({ other: e.src, edgeId: e.id });
      }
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
      if (!found) return { found: false, length: 0, node_ids: [], edge_ids: [] };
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
    archiveList: () => ({ files: archiveFiles }),
    raw: (slug, file = "graph", lineStart = 1, lineEnd = 80) => {
      let relpath;
      if (file === "graph" || file === `graphs/${slug}.jsonl`) {
        relpath = `graphs/${slug}.jsonl`;
      } else if (file.startsWith(`deltas/${slug}__`) && file.endsWith(".jsonl")) {
        relpath = file;
      } else if (!file.includes("/") && file.startsWith(`${slug}__`) && file.endsWith(".jsonl")) {
        relpath = `deltas/${file}`;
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
      const start = Math.max(1, Number(lineStart) || 1);
      const end = lineEnd === null || lineEnd === undefined ? total : Math.min(total, Number(lineEnd));
      const lines = [];
      for (let ln = start; ln <= end; ln += 1) {
        lines.push({ line: ln, text: allLines[ln - 1] ?? "" });
      }
      return {
        relpath,
        total_lines: total,
        line_start: start,
        line_end: Math.max(start, end),
        lines,
      };
    },
    reload: async () => {
      const refreshed = await loadLocalKnowledgeGraphsWorkspace(rootHandle);
      return {
        status: "ok",
        cache_hit: false,
        full_rebuild: true,
        dirty_slugs: [],
        deleted_slugs: [],
        total_slugs: refreshed.slugCount,
        elapsed_ms: refreshed.elapsedMs,
        local_mode: true,
        workspace: refreshed,
      };
    },
  };
}
