#!/usr/bin/env node
// Frontend security smoke test (safe_dom attribute filtering + Local Mode HTTP-leak seal).
// Usage: node scripts/frontend-smoke.mjs   (full browser E2E arrives in WS-4.5)
import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const js = resolve(dirname(fileURLToPath(import.meta.url)), "../web/js");

globalThis.Node = class Node {};
globalThis.document = {
  createElement(tag) {
    return {
      tagName: tag.toUpperCase(), attrs: {}, listeners: [], dataset: {}, children: [],
      setAttribute(k, v) { this.attrs[k] = v; },
      addEventListener(ev) { this.listeners.push(ev); },
      appendChild(c) { this.children.push(c); },
    };
  },
  createTextNode(t) { return { text: t }; },
};
const { el } = await import(pathToFileURL(resolve(js, "safe_dom.js")).href);
const a = el("a", {
  onclick: "alert(1)", ONERROR: "alert(2)", srcdoc: "<script>alert(3)</script>",
  formaction: "javascript:alert(4)", href: "javascript:alert(5)", src: "data:text/html,<script>",
  title: "safe-title",
}, "hello");
const b = el("button", { onClick: () => {}, href: "https://example.com/ok", formaction: "/submit" });
assert.deepEqual(a.attrs, { title: "safe-title" });
assert.deepEqual(a.listeners, []);
assert.deepEqual(b.attrs, { href: "https://example.com/ok", formaction: "/submit" });
assert.deepEqual(b.listeners, ["click"]);

let fetchCalls = 0;
globalThis.fetch = async (url) => { fetchCalls++; throw new Error(`HTTP leak detected: ${url}`); };
const { api, setLocalModeProvider } = await import(pathToFileURL(resolve(js, "api.js")).href);
setLocalModeProvider({
  health: () => ({ status: "ok", local_mode: true }), schema: () => ({}), meta: () => ({ hubs: [] }),
  overview: () => ({ nodes: [], edges: [] }), skeleton: () => ({ nodes: [], edges: [] }),
  record: () => ({ record_id: "n:1" }), records: () => ({ items: [], total: 0 }),
  ego: () => ({ node_ids: [], edge_ids: [] }), shortestPath: () => ({ found: false }),
  deltas: () => ({ deltas: [] }), raw: () => ({ relpath: "graphs/a.jsonl", lines: [] }),
  audit: () => ({ summaries: [], findings: [] }), search: () => ({ results: [] }),
  archiveList: () => ({ files: [] }), reload: () => ({ status: "ok", local_mode: true }),
});
assert.equal((await api.raw("alpha", "graph", 1, 10)).relpath, "graphs/a.jsonl");
assert.equal((await api.reload(true)).local_mode, true);
assert.equal((await api.validateDeltaDraft({ target_graph: "alpha", ops: [] })).local_mode_unsupported, true);
await assert.rejects(api.replay("alpha", 1), /WASM/);
await assert.rejects(api.archiveFile("old.jsonl", true), /WASM/);
setLocalModeProvider({
  health: () => ({ status: "ok", local_mode: true, wasm: true }),
  schema: () => ({}), meta: () => ({ hubs: [] }),
  overview: () => ({ nodes: [], edges: [] }), skeleton: () => ({ nodes: [], edges: [] }),
  record: () => ({ record_id: "n:1" }), records: () => ({ items: [], total: 0 }),
  ego: () => ({ node_ids: [], edge_ids: [] }), shortestPath: () => ({ found: false }),
  deltas: () => ({ deltas: [] }), raw: () => ({ relpath: "graphs/a.jsonl", lines: [] }),
  audit: () => ({ overall_status: "pass", graphs: [], findings: [] }),
  search: () => ({ q: "", count: 0, hits: [] }),
  archiveList: () => ({ total: 0, items: [], grouped: {} }),
  archiveFile: () => ({ filename: "old.jsonl", diff: { added_nodes: [] } }),
  replay: () => ({ up_to_delta: 1, nodes: [], edges: [] }),
  validateDeltaDraft: () => ({ valid: true, errors: [], warnings: [], compiled_jsonl: "" }),
  reload: () => ({ status: "ok", local_mode: true }),
});
assert.equal((await api.replay("alpha", 1)).up_to_delta, 1);
assert.equal((await api.archiveFile("old.jsonl", true)).filename, "old.jsonl");
assert.equal((await api.validateDeltaDraft({ target_graph: "alpha", ops: [] })).valid, true);
assert.equal(fetchCalls, 0, "HTTP leak in Local Mode");
console.log("frontend smoke OK");
