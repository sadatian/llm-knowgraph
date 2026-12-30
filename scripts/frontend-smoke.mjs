#!/usr/bin/env node
// KnowGraph v5 frontend security & contract smoke test:
// 1. safe_dom.js attribute & URL sanitization (incl. protocol-relative //, action, poster, xlink:href).
// 2. binary_codec.js KGB1 zero-copy SoA decoder roundtrip.
// 3. WorkerTransport HTTP-leak seal (zero fetch() calls in Browser Local Mode).
// 4. Static scan across all web/js/*.js for executable innerHTML / outerHTML / insertAdjacentHTML sinks.

import assert from "node:assert/strict";
import fs from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const jsDir = resolve(root, "web/js");

// 1. Mock minimal DOM for safe_dom.js
globalThis.Node = class Node {};
globalThis.document = {
  createElement(tag) {
    return {
      tagName: tag.toUpperCase(),
      attrs: {},
      nsAttrs: {},
      listeners: [],
      dataset: {},
      children: [],
      setAttribute(k, v) {
        this.attrs[k] = v;
      },
      setAttributeNS(ns, k, v) {
        this.nsAttrs[k] = { ns, v };
      },
      addEventListener(ev) {
        this.listeners.push(ev);
      },
      appendChild(c) {
        this.children.push(c);
      },
    };
  },
  createTextNode(t) {
    return { text: t };
  },
};

const { el, sanitizeUrl } = await import(pathToFileURL(resolve(jsDir, "safe_dom.js")).href);
assert.equal(sanitizeUrl("//evil.com/x.js"), null);
assert.equal(sanitizeUrl("javascript:alert(1)"), null);
assert.equal(sanitizeUrl("data:text/html,<script>"), null);
assert.equal(sanitizeUrl("vbscript:msgbox(1)"), null);
assert.equal(sanitizeUrl("https://example.com/ok"), "https://example.com/ok");
assert.equal(sanitizeUrl("/api/v1/health"), "/api/v1/health");
assert.equal(sanitizeUrl("#graph"), "#graph");

const unsafe = el(
  "form",
  {
    onclick: "alert(1)",
    ONERROR: "alert(2)",
    srcdoc: "<script>alert(3)</script>",
    formaction: "javascript:alert(4)",
    action: "//evil.com/post",
    poster: "javascript:void(0)",
    href: "//evil.com/steal",
    src: "data:text/html,<script>",
    "xlink:href": "javascript:alert(5)",
    title: "safe-title",
  },
  "hello",
);
assert.deepEqual(unsafe.attrs, { title: "safe-title" });
assert.deepEqual(unsafe.nsAttrs, {});
assert.deepEqual(unsafe.listeners, []);

const safe = el("button", {
  onClick: () => {},
  href: "https://example.com/ok",
  formaction: "/submit",
  action: "/ok",
  poster: "/img.png",
  "xlink:href": "#icon",
});
assert.deepEqual(safe.attrs, {
  href: "https://example.com/ok",
  formaction: "/submit",
  action: "/ok",
  poster: "/img.png",
});
assert.deepEqual(safe.nsAttrs["xlink:href"].v, "#icon");
assert.deepEqual(safe.listeners, ["click"]);

// 2. Binary KGB1 roundtrip test
const { decodeKgb1, EF_DIRECTED, NF_CONFLICT } = await import(
  pathToFileURL(resolve(jsDir, "binary_codec.js")).href
);

function buildTestKgb1() {
  const enc = new TextEncoder();
  const strs = [
    enc.encode("concept"),
    enc.encode("supports"),
    enc.encode("concept:a"),
    enc.encode("concept:b"),
    enc.encode("Alpha"),
    enc.encode("Beta"),
    enc.encode("edge:ab"),
  ];
  const strBytesLen = strs.reduce((acc, s) => acc + 4 + s.length, 0);
  // Header 32 + Node SoA (6*8 + 3*4 = 60) + Edge SoA (4+4+4+4+4 = 20) + strings
  const total = 32 + 60 + 20 + strBytesLen;
  const buf = new ArrayBuffer(total);
  const dv = new DataView(buf);
  const u8 = new Uint8Array(buf);
  u8.set([0x4b, 0x47, 0x42, 0x31], 0); // "KGB1"
  dv.setUint32(4, 1, true); // version
  dv.setUint32(8, 2, true); // nodeCount
  dv.setUint32(12, 1, true); // edgeCount
  dv.setUint32(16, 1, true); // typeCount
  dv.setUint32(20, 1, true); // relCount
  dv.setUint32(24, 1, true); // communityCount
  dv.setUint32(28, 0, true); // flags

  let off = 32;
  dv.setFloat32(off, 10, true); dv.setFloat32(off + 4, 30, true); off += 8; // x
  dv.setFloat32(off, -5, true); dv.setFloat32(off + 4, 15, true); off += 8; // y
  dv.setFloat32(off, 0.6, true); dv.setFloat32(off + 4, 0.4, true); off += 8; // pr
  dv.setFloat32(off, 0.1, true); dv.setFloat32(off + 4, 0.0, true); off += 8; // bw
  dv.setFloat32(off, 0.9, true); dv.setFloat32(off + 4, 0.7, true); off += 8; // conf
  dv.setUint32(off, 1, true); dv.setUint32(off + 4, 1, true); off += 8; // deg
  dv.setUint16(off, 0, true); dv.setUint16(off + 2, 0, true); off += 4; // typeIdx
  dv.setUint16(off, 0, true); dv.setUint16(off + 2, 0, true); off += 4; // commIdx
  dv.setUint16(off, NF_CONFLICT, true); dv.setUint16(off + 2, 0, true); off += 4; // nodeFlags

  dv.setUint32(off, 0, true); off += 4; // src
  dv.setUint32(off, 1, true); off += 4; // dst
  dv.setUint16(off, 0, true); off += 4; // relIdx (padded to 4)
  dv.setUint16(off, EF_DIRECTED, true); off += 4; // edgeFlags (padded to 4)
  dv.setFloat32(off, 0.85, true); off += 4; // edgeConf

  for (const s of strs) {
    dv.setUint32(off, s.length, true);
    off += 4;
    u8.set(s, off);
    off += s.length;
  }
  return buf;
}

const kgbBuf = buildTestKgb1();
const decoded = decodeKgb1(kgbBuf);
assert.equal(decoded.nodeCount, 2);
assert.equal(decoded.edgeCount, 1);
assert.deepEqual(decoded.nodes.ids, ["concept:a", "concept:b"]);
assert.deepEqual(decoded.nodes.labels, ["Alpha", "Beta"]);
assert.equal(decoded.nodes.flags[0] & NF_CONFLICT, NF_CONFLICT);
assert.equal(decoded.edges.flags[0] & EF_DIRECTED, EF_DIRECTED);
assert.equal(decoded.nodes.indexById.get("concept:b"), 1);

// 3. WorkerTransport HTTP-leak seal
let fetchCalls = 0;
globalThis.fetch = async (url) => {
  fetchCalls += 1;
  throw new Error(`HTTP leak detected in Local Mode: ${url}`);
};

globalThis.Worker = class MockWorker {
  constructor() {
    this.handlers = new Map();
  }
  addEventListener(ev, fn) {
    const arr = this.handlers.get(ev) || [];
    arr.push(fn);
    this.handlers.set(ev, arr);
  }
  postMessage(msg) {
    const emit = (result) => {
      for (const fn of this.handlers.get("message") || []) {
        fn({ data: { id: msg.id, ok: true, result } });
      }
    };
    switch (msg.cmd) {
      case "load":
      case "health":
        emit({ status: "ok", local_mode: true, graph_count: 1 });
        break;
      case "catalog":
        emit({ graph_count: 1, graphs: [{ graph_id: "alpha" }] });
        break;
      case "topology_bin":
      case "overview_bin":
        emit(kgbBuf.slice(0));
        break;
      case "search":
        emit({ q: msg.payload?.q || "", count: 0, hits: [] });
        break;
      case "diagnostics":
        emit({ overall_status: "pass", fail_count: 0, warn_count: 0, info_count: 0, findings: [] });
        break;
      case "archive_list":
        emit({ total: 0, items: [] });
        break;
      default:
        emit({});
    }
  }
  terminate() {}
};

const { createWorkerTransport } = await import(pathToFileURL(resolve(jsDir, "client.js")).href);
const wt = await createWorkerTransport([{ path: "graphs/alpha.jsonl", content: "" }]);
assert.equal((await wt.catalog()).graph_count, 1);
assert.equal((await wt.topologyBin("alpha")).nodeCount, 2);
assert.equal((await wt.overviewBin()).edgeCount, 1);
assert.equal((await wt.search({ q: "x" })).count, 0);
assert.equal((await wt.diagnostics()).overall_status, "pass");
assert.equal((await wt.archiveList()).total, 0);
wt.dispose();
assert.equal(fetchCalls, 0, "HTTP leak detected during WorkerTransport calls");

// 4. Static scan: zero executable HTML sinks in web/js/
const stripComments = (src) =>
  src.replace(/("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`)|\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (m, lit) => lit || "");
const sinkRe = /\b(innerHTML|outerHTML|insertAdjacentHTML)\b/;
const files = fs.readdirSync(jsDir).filter((f) => f.endsWith(".js"));
assert(files.length > 0);
for (const f of files) {
  const code = stripComments(fs.readFileSync(resolve(jsDir, f), "utf8"));
  assert(!sinkRe.test(code), `Forbidden HTML sink in web/js/${f}`);
}

console.log(`frontend smoke OK (${files.length} JS modules checked, KGB1 roundtrip OK, 0 HTTP leaks)`);
