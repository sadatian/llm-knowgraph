//! Same-origin ES Module Web Worker hosting `KnowGraphEngine` (WASM).
//! Keeps the compact SoA `WorkspaceIndex` off the main thread and transfers `KGB1`
//! `ArrayBuffer`s with zero copy.

import initWasm, { KnowGraphEngine } from "../vendor/knowgraph_core.js";

let wasmReady = null;
let engine = null;

async function ensureWasm() {
  if (!wasmReady) {
    wasmReady = initWasm(new URL("../vendor/knowgraph_core_bg.wasm", import.meta.url));
  }
  await wasmReady;
}

function detachBytes(uint8) {
  if (!uint8 || uint8.byteLength === 0) return new ArrayBuffer(0);
  if (uint8.byteOffset === 0 && uint8.byteLength === uint8.buffer.byteLength) {
    return uint8.buffer;
  }
  return uint8.slice().buffer;
}

self.addEventListener("message", async (ev) => {
  const { id, cmd, payload } = ev.data || {};
  try {
    await ensureWasm();

    if (cmd === "load") {
      if (engine && typeof engine.free === "function") {
        engine.free();
      }
      const filesJson = JSON.stringify({ files: payload?.files || [] });
      engine = new KnowGraphEngine(filesJson);
      const health = JSON.parse(engine.health_json());
      self.postMessage({ id, ok: true, result: health });
      return;
    }

    if (cmd === "dispose") {
      if (engine && typeof engine.free === "function") {
        engine.free();
      }
      engine = null;
      self.postMessage({ id, ok: true, result: true });
      return;
    }

    if (!engine) {
      throw new Error("Local WASM workspace is not loaded yet.");
    }

    switch (cmd) {
      case "health":
        self.postMessage({ id, ok: true, result: JSON.parse(engine.health_json()) });
        break;
      case "schema":
        self.postMessage({ id, ok: true, result: JSON.parse(engine.schema_json()) });
        break;
      case "catalog":
        self.postMessage({ id, ok: true, result: JSON.parse(engine.catalog_json()) });
        break;
      case "overview_bin": {
        const bytes = engine.overview_bin(payload?.maxNodes || 0, payload?.rank || "pagerank");
        const buf = detachBytes(bytes);
        self.postMessage({ id, ok: true, result: buf }, [buf]);
        break;
      }
      case "topology_bin": {
        const bytes = engine.topology_bin(
          payload.graphId,
          payload.layout || "force",
          payload.maxNodes || 0,
          payload.rank || "pagerank",
          payload.asOf || "",
        );
        const buf = detachBytes(bytes);
        self.postMessage({ id, ok: true, result: buf }, [buf]);
        break;
      }
      case "insights":
        self.postMessage({ id, ok: true, result: JSON.parse(engine.insights_json(payload.graphId)) });
        break;
      case "record":
        self.postMessage({ id, ok: true, result: JSON.parse(engine.record_json(payload.graphId, payload.recordId)) });
        break;
      case "records_batch":
        self.postMessage({
          id,
          ok: true,
          result: JSON.parse(engine.records_batch_json(payload.graphId, JSON.stringify(payload.ids || []))),
        });
        break;
      case "list_records":
        self.postMessage({
          id,
          ok: true,
          result: JSON.parse(engine.list_records_json(payload.graphId, JSON.stringify(payload.params || {}))),
        });
        break;
      case "ego":
        self.postMessage({
          id,
          ok: true,
          result: JSON.parse(
            engine.ego_json(
              payload.graphId,
              payload.nodeId,
              payload.hops || 1,
              payload.direction || "both",
              Boolean(payload.includeInactive),
              payload.asOf || "",
            ),
          ),
        });
        break;
      case "path":
        self.postMessage({
          id,
          ok: true,
          result: JSON.parse(
            engine.shortest_path_json(
              payload.graphId,
              payload.src,
              payload.dst,
              Boolean(payload.weighted),
              Boolean(payload.directed),
              Boolean(payload.includeInactive),
              payload.asOf || "",
            ),
          ),
        });
        break;
      case "search":
        self.postMessage({ id, ok: true, result: JSON.parse(engine.search_json(JSON.stringify(payload || {}))) });
        break;
      case "diagnostics":
        self.postMessage({ id, ok: true, result: JSON.parse(engine.diagnostics_json(payload?.graphId || "")) });
        break;
      case "raw_lines":
        self.postMessage({
          id,
          ok: true,
          result: JSON.parse(engine.raw_lines_json(payload.graphId, payload.lineStart || 1, payload.lineEnd || 200)),
        });
        break;
      case "archive_list":
        self.postMessage({ id, ok: true, result: JSON.parse(engine.archive_list_json()) });
        break;
      case "archive_file":
        self.postMessage({
          id,
          ok: true,
          result: JSON.parse(engine.archive_file_json(payload.filename, payload.diffWithLive !== false)),
        });
        break;
      default:
        throw new Error(`Unknown worker command: ${cmd}`);
    }
  } catch (err) {
    self.postMessage({
      id,
      ok: false,
      error: err instanceof Error ? err.message : String(err),
    });
  }
});
