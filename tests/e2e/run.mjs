#!/usr/bin/env node
// KnowGraph v5 Headless Chromium CDP E2E Suite
// Zero external npm dependencies (Node 22 native WebSocket + fetch).
// Usage: node tests/e2e/run.mjs [--require-wasm] [--screenshots-dir=/path]

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "../..");
const FIXTURE_DIR = path.join(REPO_ROOT, "tests", "fixtures", "sample_kg");
const WEB_DIR = path.join(REPO_ROOT, "web");
const WASM_PATH = path.join(WEB_DIR, "vendor", "knowgraph_core_bg.wasm");
const REQUIRE_WASM = process.argv.includes("--require-wasm");
const SCREENSHOTS_ARG = process.argv.find((a) => a.startsWith("--screenshots-dir="));
const SCREENSHOTS_DIR = SCREENSHOTS_ARG
  ? SCREENSHOTS_ARG.slice("--screenshots-dir=".length)
  : process.env.E2E_SCREENSHOTS_DIR || "";

function findExecutable(candidates) {
  for (const c of candidates) {
    if (!c) continue;
    if (path.isAbsolute(c)) {
      if (fs.existsSync(c)) return c;
      continue;
    }
    for (const dir of (process.env.PATH || "").split(path.delimiter)) {
      const full = path.join(dir, c);
      if (fs.existsSync(full)) return full;
    }
  }
  return null;
}

function findChrome() {
  return findExecutable([
    process.env.CHROME_BIN,
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "google-chrome",
    "chromium",
  ]);
}

function findKnowgraphBin() {
  const candidates = [
    process.env.KNOWGRAPH_BIN,
    path.join(REPO_ROOT, "rust", "target", "release", "knowgraph-rs"),
    path.join(REPO_ROOT, "rust", "target", "debug", "knowgraph-rs"),
  ];
  return candidates.find((p) => p && fs.existsSync(p)) || null;
}

async function getFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      const port = typeof addr === "object" && addr ? addr.port : 0;
      srv.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

async function waitForHttpOk(url, timeoutMs = 20000, getLogs = () => "") {
  const deadline = Date.now() + timeoutMs;
  let lastErr = null;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url);
      if (res.status === 200) return res;
      lastErr = new Error(`HTTP ${res.status}`);
    } catch (err) {
      lastErr = err;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out waiting for ${url}: ${lastErr?.message || lastErr}\n${getLogs()}`);
}

// Pure-JS CRC32 + STORE (method 0) ZIP builder to test real ZIP upload -> WASM Worker E2E.
const CRC_TABLE = new Uint32Array(256);
for (let i = 0; i < 256; i += 1) {
  let c = i;
  for (let k = 0; k < 8; k += 1) c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  CRC_TABLE[i] = c >>> 0;
}
function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function buildStoreZip(rootDir, outFile) {
  const entries = [];
  const walk = (dir) => {
    for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
      if (ent.name.startsWith(".")) continue;
      const full = path.join(dir, ent.name);
      if (ent.isDirectory()) walk(full);
      else if (ent.isFile()) {
        const rel = path.relative(rootDir, full).split(path.sep).join("/");
        entries.push({ name: Buffer.from(rel, "utf8"), data: fs.readFileSync(full) });
      }
    }
  };
  walk(rootDir);

  const localParts = [];
  const centralParts = [];
  let offset = 0;
  for (const e of entries) {
    const crc = crc32(e.data);
    const lh = Buffer.alloc(30 + e.name.length);
    lh.writeUInt32LE(0x04034b50, 0);
    lh.writeUInt16LE(20, 4);
    lh.writeUInt16LE(0, 6);
    lh.writeUInt16LE(0, 8); // STORE
    lh.writeUInt16LE(0, 10);
    lh.writeUInt16LE(0, 12);
    lh.writeUInt32LE(crc, 14);
    lh.writeUInt32LE(e.data.length, 18);
    lh.writeUInt32LE(e.data.length, 22);
    lh.writeUInt16LE(e.name.length, 26);
    lh.writeUInt16LE(0, 28);
    e.name.copy(lh, 30);
    localParts.push(lh, e.data);

    const ch = Buffer.alloc(46 + e.name.length);
    ch.writeUInt32LE(0x02014b50, 0);
    ch.writeUInt16LE(20, 4);
    ch.writeUInt16LE(20, 6);
    ch.writeUInt16LE(0, 8);
    ch.writeUInt16LE(0, 10);
    ch.writeUInt16LE(0, 12);
    ch.writeUInt16LE(0, 14);
    ch.writeUInt32LE(crc, 16);
    ch.writeUInt32LE(e.data.length, 20);
    ch.writeUInt32LE(e.data.length, 24);
    ch.writeUInt16LE(e.name.length, 28);
    ch.writeUInt16LE(0, 30);
    ch.writeUInt16LE(0, 32);
    ch.writeUInt16LE(0, 34);
    ch.writeUInt16LE(0, 36);
    ch.writeUInt32LE(0, 38);
    ch.writeUInt32LE(offset, 42);
    e.name.copy(ch, 46);
    centralParts.push(ch);
    offset += lh.length + e.data.length;
  }
  const cdSize = centralParts.reduce((s, b) => s + b.length, 0);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(cdSize, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);
  fs.writeFileSync(outFile, Buffer.concat([...localParts, ...centralParts, eocd]));
}

async function launchChrome(chromePath, userDataDir) {
  const args = [
    "--headless=new",
    "--no-sandbox",
    "--disable-gpu-sandbox",
    "--disable-dev-shm-usage",
    "--use-gl=angle",
    "--use-angle=swiftshader",
    "--enable-unsafe-swiftshader",
    "--disable-background-networking",
    "--no-first-run",
    "--no-default-browser-check",
    "--remote-debugging-port=0",
    `--user-data-dir=${userDataDir}`,
    "--window-size=1440,900",
    "about:blank",
  ];
  const proc = spawn(chromePath, args, { stdio: ["ignore", "pipe", "pipe"] });
  let stderr = "";
  const wsEndpoint = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`Chrome startup timeout\n${stderr}`)), 15000);
    proc.stderr.on("data", (chunk) => {
      stderr += chunk.toString("utf8");
      const m = stderr.match(/DevTools listening on (ws:\/\/[^\s]+)/);
      if (m) {
        clearTimeout(timer);
        resolve(m[1]);
      }
    });
    proc.on("error", (err) => {
      clearTimeout(timer);
      reject(err);
    });
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`Chrome exited early (${code})\n${stderr}`));
    });
  });

  const parsed = new URL(wsEndpoint);
  const targets = await (await fetch(`http://127.0.0.1:${parsed.port}/json/list`)).json();
  const pageTarget = targets.find((t) => t.type === "page") || targets[0];
  assert(pageTarget?.webSocketDebuggerUrl, "No CDP page target found");

  const ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener("open", resolve, { once: true });
    ws.addEventListener("error", reject, { once: true });
  });

  let nextId = 1;
  const pending = new Map();
  const eventListeners = new Map();
  ws.addEventListener("message", (ev) => {
    const msg = JSON.parse(String(ev.data));
    if (msg.id) {
      const p = pending.get(msg.id);
      if (!p) return;
      pending.delete(msg.id);
      if (msg.error) p.reject(new Error(`CDP ${msg.error.message}`));
      else p.resolve(msg.result);
    } else if (msg.method) {
      for (const fn of eventListeners.get(msg.method) || []) fn(msg.params);
    }
  });

  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = nextId++;
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params }));
    });
  const on = (method, fn) => {
    const arr = eventListeners.get(method) || [];
    arr.push(fn);
    eventListeners.set(method, arr);
  };
  const close = () => {
    try { ws.close(); } catch { /* ignore */ }
    try { proc.kill("SIGTERM"); } catch { /* ignore */ }
  };

  return { send, on, close };
}

async function waitFor(cdp, expr, desc, timeoutMs = 12000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const r = await cdp.send("Runtime.evaluate", {
      expression: expr,
      returnByValue: true,
      awaitPromise: true,
    });
    if (r.result?.value) return r.result.value;
    await new Promise((res) => setTimeout(res, 100));
  }
  throw new Error(`Timed out waiting for: ${desc}`);
}

async function evalJs(cdp, expression) {
  const r = await cdp.send("Runtime.evaluate", {
    expression,
    returnByValue: true,
    awaitPromise: true,
  });
  if (r.exceptionDetails) {
    throw new Error(`JS error: ${r.exceptionDetails.text} ${JSON.stringify(r.exceptionDetails.exception || {})}`);
  }
  return r.result?.value;
}

async function saveScreenshot(cdp, filename) {
  if (!SCREENSHOTS_DIR) return;
  fs.mkdirSync(SCREENSHOTS_DIR, { recursive: true });
  await new Promise((r) => setTimeout(r, 250));
  const res = await cdp.send("Page.captureScreenshot", { format: "png" });
  const outPath = path.join(SCREENSHOTS_DIR, filename);
  fs.writeFileSync(outPath, Buffer.from(res.data, "base64"));
  console.log(`  [screenshot] ${outPath}`);
}

async function main() {
  const chromePath = findChrome();
  assert(chromePath, "Headless Chrome not found (set CHROME_BIN)");
  const binPath = findKnowgraphBin();
  assert(binPath, "knowgraph-rs binary not found — run cargo build -p knowgraph-rs --bin knowgraph-rs");
  if (REQUIRE_WASM) {
    assert(fs.existsSync(WASM_PATH), `Missing WASM artifact: ${WASM_PATH}`);
  }

  const port = await getFreePort();
  const baseUrl = `http://127.0.0.1:${port}`;
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "knowgraph-e2e-"));
  const zipPath = path.join(tmpDir, "sample_kg.zip");
  buildStoreZip(FIXTURE_DIR, zipPath);

  let srvLogs = "";
  const srv = spawn(
    binPath,
    ["serve", "--root", FIXTURE_DIR, "--host", "127.0.0.1", "--port", String(port)],
    {
      env: { ...process.env, KNOWGRAPH_STATIC_DIR: WEB_DIR, KNOWGRAPH_LOG_LEVEL: "warn" },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  srv.stdout.on("data", (d) => { srvLogs += d.toString("utf8"); });
  srv.stderr.on("data", (d) => { srvLogs += d.toString("utf8"); });

  let cdp = null;
  const consoleErrors = [];
  const pageErrors = [];
  const failedRequests = [];
  const apiRequests = [];

  try {
    await waitForHttpOk(`${baseUrl}/readyz`, 20000, () => srvLogs);
    console.log(`Server ready at ${baseUrl}`);

    cdp = await launchChrome(chromePath, path.join(tmpDir, "chrome-profile"));
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    await cdp.send("Network.enable");
    await cdp.send("DOM.enable");
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1440,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    });

    cdp.on("Runtime.consoleAPICalled", (ev) => {
      if (ev.type === "error") {
        const text = (ev.args || []).map((a) => a.value ?? a.description ?? "").join(" ");
        consoleErrors.push(text);
      }
    });
    cdp.on("Runtime.exceptionThrown", (ev) => {
      pageErrors.push(ev.exceptionDetails?.text || "unknown exception");
    });
    cdp.on("Network.requestWillBeSent", (ev) => {
      if (ev.request?.url?.includes("/api/v1/")) apiRequests.push(ev.request.url);
    });
    cdp.on("Network.responseReceived", (ev) => {
      if (ev.response?.status >= 400 && !ev.response.url.includes("favicon")) {
        failedRequests.push(`${ev.response.status} ${ev.response.url}`);
      }
    });

    // 1. Boot & Graph Partition
    await cdp.send("Page.navigate", { url: `${baseUrl}/` });
    await waitFor(
      cdp,
      `document.getElementById('canvas-hud')?.textContent?.includes('nodes') && window.__knowgraphTest?.getState()?.currentTopology?.nodeCount > 0`,
      "initial topology loaded",
    );
    const initialRenderer = await evalJs(cdp, `window.__knowgraphTest.getRendererKind()`);
    console.log(`Initial renderer: ${initialRenderer}`);
    assert(["webgl2", "canvas2d"].includes(initialRenderer));

    // Verify zero CSP violations / console errors / failed requests
    assert.equal(consoleErrors.length, 0, `Console errors: ${consoleErrors.join("; ")}`);
    assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
    assert.equal(failedRequests.length, 0, `Failed requests: ${failedRequests.join("; ")}`);

    // 2. Search (Ctrl+K equivalent) & Inspector hydration
    await evalJs(cdp, `document.getElementById('btn-search').click()`);
    await waitFor(cdp, `document.getElementById('search-modal')?.open === true`, "search modal open");
    await evalJs(cdp, `
      const inp = document.getElementById('search-input');
      inp.value = 'XGBoost';
      inp.dispatchEvent(new Event('input', { bubbles: true }));
    `);
    await waitFor(cdp, `document.querySelectorAll('#search-results .search-hit').length > 0`, "search hits");
    await evalJs(cdp, `document.querySelector('#search-results .search-hit').click()`);
    await waitFor(
      cdp,
      `document.getElementById('inspector-drawer')?.textContent?.includes('XGBoost')`,
      "inspector hydrated with XGBoost",
    );
    await saveScreenshot(cdp, "v5_desktop_dark.png");
    console.log("  ✓ Partition + Search + Inspector verified");

    // 3. Graph modes: Catalog & Universe + Light Theme
    await evalJs(cdp, `document.querySelector('#graph-mode-tabs [data-graph-mode="catalog"]').click()`);
    await waitFor(cdp, `document.querySelectorAll('#catalog-overlay .catalog-card').length === 2`, "catalog cards");
    await evalJs(cdp, `document.querySelector('#graph-mode-tabs [data-graph-mode="universe"]').click()`);
    await waitFor(cdp, `window.__knowgraphTest.getState().currentTopology?.clusters?.length === 2`, "universe clusters");

    // Switch to Light theme and back to Partition for screenshot
    await evalJs(cdp, `document.getElementById('btn-theme').click()`);
    await waitFor(cdp, `document.documentElement.dataset.theme === 'light'`, "light theme active");
    await evalJs(cdp, `document.querySelector('#graph-mode-tabs [data-graph-mode="partition"]').click()`);
    await waitFor(cdp, `window.__knowgraphTest.getState().graphMode === 'partition' && !document.getElementById('catalog-overlay')?.offsetParent`, "partition active in light mode");
    await saveScreenshot(cdp, "v5_desktop_light.png");
    // Return to Dark theme for Insights/Data screenshots
    await evalJs(cdp, `document.getElementById('btn-theme').click();`);
    await waitFor(cdp, `document.documentElement.dataset.theme === 'dark'`, "dark theme restored");
    console.log("  ✓ Catalog + Universe + Dark/Light themes verified");

    // 4. Renderer toggle (WebGL2 <-> Canvas2D)
    const beforeToggle = await evalJs(cdp, `window.__knowgraphTest.getRendererKind()`);
    await evalJs(cdp, `document.getElementById('renderer-toggle').click()`);
    const afterToggle = await evalJs(cdp, `window.__knowgraphTest.getRendererKind()`);
    assert.notEqual(beforeToggle, afterToggle, "renderer toggle must switch mode");
    await evalJs(cdp, `document.getElementById('renderer-toggle').click()`);
    const restored = await evalJs(cdp, `window.__knowgraphTest.getRendererKind()`);
    assert.equal(restored, beforeToggle);
    console.log(`  ✓ Renderer toggle (${beforeToggle} <-> ${afterToggle}) verified`);

    // 5. Data workspace (Records, Diagnostics, Schema, Archive)
    await evalJs(cdp, `document.getElementById('tab-data').click()`);
    await waitFor(cdp, `document.querySelectorAll('.vtable-row').length > 0`, "virtual table rows");
    await saveScreenshot(cdp, "v5_data_table.png");
    await evalJs(cdp, `document.querySelector('#data-subtabs [data-subtab="diagnostics"]').click()`);
    await waitFor(cdp, `document.querySelectorAll('.finding-row').length > 0`, "diagnostics findings");
    await evalJs(cdp, `document.querySelector('#data-subtabs [data-subtab="schema"]').click()`);
    await waitFor(cdp, `document.getElementById('data-view-host')?.textContent?.includes('analogous_to')`, "schema v2 view");
    await evalJs(cdp, `document.querySelector('#data-subtabs [data-subtab="archive"]').click()`);
    await waitFor(cdp, `document.getElementById('data-view-host')?.textContent?.includes('alpha_pipeline__archived')`, "archive list");
    console.log("  ✓ Data workspace (Records, Diagnostics, Schema, Archive) verified");

    // 6. Insights workspace
    await evalJs(cdp, `document.getElementById('tab-insights').click()`);
    await waitFor(cdp, `document.getElementById('insights-host')?.textContent?.includes('Modularity Q')`, "insights view");
    await saveScreenshot(cdp, "v5_insights.png");
    console.log("  ✓ Insights workspace verified");

    // 7. 5K synthetic graph frame-render benchmark (WebGL2 & Canvas2D)
    await evalJs(cdp, `document.getElementById('tab-graph').click()`);
    await waitFor(cdp, `!document.getElementById('panel-graph')?.classList.contains('hidden')`, "graph workspace active");
    const bench = await evalJs(cdp, `(() => {
      const N = 5000, E = 15000;
      const x = new Float32Array(N), y = new Float32Array(N);
      const pr = new Float32Array(N), bw = new Float32Array(N), cf = new Float32Array(N);
      const deg = new Uint32Array(N), tIdx = new Uint16Array(N), cIdx = new Uint16Array(N), nf = new Uint16Array(N);
      const ids = new Array(N), labels = new Array(N), indexById = new Map();
      for (let i = 0; i < N; i++) {
        const a = i * 2.3999632;
        const r = Math.sqrt(i) * 14;
        x[i] = Math.cos(a) * r; y[i] = Math.sin(a) * r;
        pr[i] = 1 / (i + 10); bw[i] = (i % 100) / 100; cf[i] = 0.8; deg[i] = 6;
        tIdx[i] = i % 6; cIdx[i] = i % 10; nf[i] = 0;
        ids[i] = 'n:' + i; labels[i] = 'Node ' + i; indexById.set(ids[i], i);
      }
      const src = new Uint32Array(E), dst = new Uint32Array(E);
      const rIdx = new Uint16Array(E), ef = new Uint16Array(E), ecf = new Float32Array(E);
      const eIds = new Array(E), eIdx = new Map();
      for (let i = 0; i < E; i++) {
        src[i] = i % N; dst[i] = (i * 7 + 13) % N; rIdx[i] = i % 4; ef[i] = 1; ecf[i] = 0.8;
        eIds[i] = 'e:' + i; eIdx.set(eIds[i], i);
      }
      const kgb = {
        version: 1, nodeCount: N, edgeCount: E, communityCount: 10,
        typeNames: ['concept','claim','evidence','method','tool','dataset'],
        relNames: ['supports','uses','causes','derived_from'],
        nodes: { x, y, pagerank: pr, betweenness: bw, confidence: cf, degree: deg, typeIdx: tIdx, communityIdx: cIdx, flags: nf, ids, labels, indexById },
        edges: { src, dst, relIdx: rIdx, flags: ef, confidence: ecf, ids: eIds, indexById: eIdx },
        clusters: [], bounds: { minX: -1000, maxX: 1000, minY: -1000, maxY: 1000 },
        stats: { maxPr: 0.1, maxBw: 1, maxDeg: 6 },
      };
      window.__knowgraphTest.loadSyntheticTopology(kgb);
      const t0 = window.__knowgraphTest.renderOnce();
      document.getElementById('renderer-toggle').click();
      const k2 = window.__knowgraphTest.getRendererKind();
      const t1 = window.__knowgraphTest.renderOnce();
      document.getElementById('renderer-toggle').click();
      return { primaryKind: '${initialRenderer}', primaryMs: Number(t0.toFixed(2)), altKind: k2, altMs: Number(t1.toFixed(2)) };
    })()`);
    console.log(`  ✓ 5K/15K synthetic frame render: ${bench.primaryKind}=${bench.primaryMs}ms, ${bench.altKind}=${bench.altMs}ms`);

    // 8. WASM Web Worker Local Mode parity via real ZIP upload (zero /api/v1/* leaks!)
    if (REQUIRE_WASM) {
      await evalJs(cdp, `document.getElementById('btn-open-sources').click()`);
      await waitFor(cdp, `document.getElementById('sources-dialog')?.open === true`, "sources dialog open");
      const doc = await cdp.send("DOM.getDocument");
      const zipInput = await cdp.send("DOM.querySelector", {
        nodeId: doc.root.nodeId,
        selector: "#src-input-zip",
      });
      assert(zipInput.nodeId > 0, "#src-input-zip missing");
      await cdp.send("DOM.setFileInputFiles", {
        nodeId: zipInput.nodeId,
        files: [zipPath],
      });
      await waitFor(
        cdp,
        `document.getElementById('source-chip')?.classList?.contains('local') && !document.getElementById('sources-dialog')?.open && window.__knowgraphTest.getState().catalog?.graph_count === 2`,
        "WASM worker loaded sample_kg.zip",
        20000,
      );
      const apiCountBefore = apiRequests.length;
      await evalJs(cdp, `document.getElementById('tab-data').click()`);
      await waitFor(cdp, `document.querySelectorAll('.vtable-row').length > 0`, "local mode records");
      await evalJs(cdp, `document.getElementById('tab-insights').click()`);
      await waitFor(cdp, `document.getElementById('insights-host')?.textContent?.includes('Modularity Q')`, "local mode insights");
      await evalJs(cdp, `document.getElementById('tab-graph').click()`);
      await waitFor(cdp, `window.__knowgraphTest.getState().currentTopology?.nodeCount > 0`, "local mode graph");
      assert.equal(
        apiRequests.length,
        apiCountBefore,
        `HTTP leak in WASM Local Mode: ${apiRequests.slice(apiCountBefore).join(", ")}`,
      );
      console.log("  ✓ WASM Web Worker Local Mode parity (ZIP upload, 0 HTTP leaks) verified");
    }

    // 9. 10-viewport responsive matrix in Dark & Light themes + rolling indicator alignment
    const viewports = [
      [1440, 900], [1280, 800], [1080, 720], [1024, 768], [900, 700],
      [768, 1024], [680, 800], [430, 932], [390, 844], [360, 800],
    ];
    for (const theme of ["dark", "light"]) {
      await evalJs(cdp, `document.documentElement.dataset.theme = '${theme}';`);
      for (const [vw, vh] of viewports) {
        await cdp.send("Emulation.setDeviceMetricsOverride", {
          width: vw,
          height: vh,
          deviceScaleFactor: 1,
          mobile: vw <= 680,
        });
        await new Promise((r) => setTimeout(r, 120));
        const metrics = await evalJs(cdp, `(() => {
          const sw = document.documentElement.scrollWidth;
          const iw = window.innerWidth;
          const tb = document.querySelector('.topbar');
          const tbSw = tb ? tb.scrollWidth : 0;
          const tab = document.querySelector('#primary-tabs [aria-selected="true"]')?.getBoundingClientRect();
          const ind = document.querySelector('#primary-tabs > .tab-roll-indicator')?.getBoundingClientRect();
          const alignErr = tab && ind ? Math.abs(tab.left - ind.left) : 0;
          return { sw, iw, tbSw, alignErr };
        })()`);
        assert(
          metrics.sw <= metrics.iw + 1 && metrics.tbSw <= metrics.iw + 1,
          `Horizontal overflow at ${vw}x${vh} (${theme}): scrollWidth=${metrics.sw}, topbar=${metrics.tbSw}, innerWidth=${metrics.iw}`,
        );
        assert(
          metrics.alignErr <= 3.0,
          `Rolling indicator misalignment at ${vw}x${vh} (${theme}): ${metrics.alignErr.toFixed(2)}px`,
        );
        if (theme === "dark" && vw === 390 && vh === 844) {
          await evalJs(cdp, `document.getElementById('btn-fit')?.click();`);
          await new Promise((r) => setTimeout(r, 650));
          await saveScreenshot(cdp, "v5_mobile_portrait.png");
        }
      }
    }
    console.log("  ✓ 10-viewport responsive matrix (Light + Dark) & rolling indicator verified");

    assert.equal(consoleErrors.length, 0, `Console errors: ${consoleErrors.join("; ")}`);
    assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
    assert.equal(failedRequests.length, 0, `Failed requests: ${failedRequests.join("; ")}`);
    console.log("E2E SUITE PASSED (0 console errors, 0 page errors, 0 failed requests)");
  } finally {
    if (cdp) cdp.close();
    try { srv.kill("SIGTERM"); } catch { /* ignore */ }
    try { fs.rmSync(tmpDir, { recursive: true, force: true }); } catch { /* ignore */ }
  }
}

main().catch((err) => {
  console.error("E2E FAILED:", err);
  process.exit(1);
});
