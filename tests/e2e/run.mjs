#!/usr/bin/env node
// Headless Chromium DOM, XSS, Accessibility, WebGL, Virtual Table & WASM E2E Suite (Task 4.5.3 / REM-033).
// Zero external npm dependencies: uses Node 22 native WebSocket + fetch against Chrome DevTools Protocol.
// Usage: node tests/e2e/run.mjs [--require-wasm]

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

function findExecutable(candidates) {
  for (const candidate of candidates) {
    if (!candidate) continue;
    if (path.isAbsolute(candidate)) {
      if (fs.existsSync(candidate)) return candidate;
      continue;
    }
    const pathEntries = (process.env.PATH || "").split(path.delimiter);
    for (const dir of pathEntries) {
      const full = path.join(dir, candidate);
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
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
  ]);
}

function findKnowgraphBin() {
  const candidates = [
    process.env.KNOWGRAPH_BIN,
    path.join(REPO_ROOT, "rust", "target", "release", "knowgraph-rs"),
    path.join(REPO_ROOT, "rust", "target", "debug", "knowgraph-rs"),
  ];
  for (const candidate of candidates) {
    if (candidate && fs.existsSync(candidate)) return candidate;
  }
  return null;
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

function readFixtureFiles(rootDir) {
  const files = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (entry.name.startsWith(".")) continue;
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (entry.isFile()) {
        const relpath = path.relative(rootDir, full).split(path.sep).join("/");
        const content = fs.readFileSync(full, "utf8");
        files.push({
          relpath,
          content,
          size_bytes: Buffer.byteLength(content, "utf8"),
        });
      }
    }
  };
  walk(rootDir);
  return files;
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
    "--window-size=1280,860",
    "about:blank",
  ];

  const proc = spawn(chromePath, args, { stdio: ["ignore", "pipe", "pipe"] });
  let stderr = "";
  const wsEndpoint = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(new Error(`Timed out waiting for Chrome DevTools endpoint.\nStderr:\n${stderr}`));
    }, 15000);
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
      reject(new Error(`Chrome exited prematurely with code ${code}.\nStderr:\n${stderr}`));
    });
  });

  const parsed = new URL(wsEndpoint);
  const targetsRes = await fetch(`http://127.0.0.1:${parsed.port}/json/list`);
  const targets = await targetsRes.json();
  let pageTarget = targets.find((t) => t.type === "page");
  if (!pageTarget) {
    const newRes = await fetch(`http://127.0.0.1:${parsed.port}/json/new?about:blank`, {
      method: "PUT",
    });
    pageTarget = await newRes.json();
  }
  return { proc, wsUrl: pageTarget.webSocketDebuggerUrl };
}

class CdpClient {
  constructor(wsUrl) {
    this._wsUrl = wsUrl;
    this._ws = null;
    this._nextId = 1;
    this._pending = new Map();
    this._listeners = new Map();
  }

  async connect() {
    if (typeof globalThis.WebSocket !== "function") {
      throw new Error("Node 22 native globalThis.WebSocket is required.");
    }
    this._ws = new globalThis.WebSocket(this._wsUrl);
    await new Promise((resolve, reject) => {
      const onOpen = () => {
        cleanup();
        resolve();
      };
      const onError = (evt) => {
        cleanup();
        reject(new Error(`CDP WebSocket connection failed: ${evt?.message || "unknown error"}`));
      };
      const cleanup = () => {
        this._ws.removeEventListener("open", onOpen);
        this._ws.removeEventListener("error", onError);
      };
      this._ws.addEventListener("open", onOpen);
      this._ws.addEventListener("error", onError);
    });

    this._ws.addEventListener("message", (event) => {
      let msg;
      try {
        msg = JSON.parse(typeof event.data === "string" ? event.data : String(event.data));
      } catch {
        return;
      }
      if (msg.id) {
        const entry = this._pending.get(msg.id);
        if (!entry) return;
        this._pending.delete(msg.id);
        clearTimeout(entry.timer);
        if (msg.error) {
          entry.reject(new Error(`CDP ${entry.method} error: ${msg.error.message} (${msg.error.code})`));
        } else {
          entry.resolve(msg.result);
        }
      } else if (msg.method) {
        const handlers = this._listeners.get(msg.method);
        if (handlers) {
          for (const h of handlers) h(msg.params);
        }
      }
    });
  }

  on(method, handler) {
    let handlers = this._listeners.get(method);
    if (!handlers) {
      handlers = [];
      this._listeners.set(method, handlers);
    }
    handlers.push(handler);
  }

  send(method, params = {}, timeoutMs = 15000) {
    const id = this._nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this._pending.delete(id);
        reject(new Error(`CDP timeout waiting for ${method} (${timeoutMs}ms)`));
      }, timeoutMs);
      this._pending.set(id, { method, resolve, reject, timer });
      this._ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async evalJs(expression, { awaitPromise = true, returnByValue = true } = {}) {
    const res = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise,
      returnByValue,
      userGesture: true,
    });
    if (res.exceptionDetails) {
      const detail =
        res.exceptionDetails.exception?.description ||
        res.exceptionDetails.text ||
        "Runtime.evaluate exception";
      throw new Error(`Browser JS exception: ${detail}`);
    }
    return returnByValue ? res.result?.value : res.result;
  }

  async waitFor(expression, { timeoutMs = 10000, intervalMs = 60, label = expression } = {}) {
    const deadline = Date.now() + timeoutMs;
    let lastVal = null;
    while (Date.now() < deadline) {
      lastVal = await this.evalJs(expression);
      if (lastVal) return lastVal;
      await new Promise((r) => setTimeout(r, intervalMs));
    }
    throw new Error(`Timed out waiting for condition: ${label} (last=${JSON.stringify(lastVal)})`);
  }

  async dispatchKey({ key, code, keyCode, modifiers = 0 }) {
    await this.send("Input.dispatchKeyEvent", {
      type: "keyDown",
      key,
      code,
      windowsVirtualKeyCode: keyCode,
      nativeVirtualKeyCode: keyCode,
      modifiers,
    });
    await this.send("Input.dispatchKeyEvent", {
      type: "keyUp",
      key,
      code,
      windowsVirtualKeyCode: keyCode,
      nativeVirtualKeyCode: keyCode,
      modifiers,
    });
  }

  close() {
    for (const [, entry] of this._pending) {
      clearTimeout(entry.timer);
      entry.reject(new Error("CDP closed"));
    }
    this._pending.clear();
    if (this._ws) {
      try {
        this._ws.close();
      } catch {
        // ignore
      }
      this._ws = null;
    }
  }
}

function isExpectedXssProbeNoise(text) {
  return text.includes("nonexistent-xss-probe.png");
}

function isCspMessage(text) {
  return /content security policy|refused to (load|execute|connect|evaluate|compile)/i.test(text);
}

function sortedCopy(arr) {
  return Array.isArray(arr) ? arr.slice().map(String).sort() : [];
}

async function runSuite() {
  const startedAt = Date.now();
  const chromePath = findChrome();
  if (!chromePath) {
    throw new Error(
      "Headless Chrome/Chromium binary not found. Checked CHROME_BIN, /usr/bin/google-chrome, google-chrome-stable, chromium, chromium-browser.",
    );
  }
  const serverBin = findKnowgraphBin();
  if (!serverBin) {
    throw new Error(
      "knowgraph-rs binary not found in KNOWGRAPH_BIN, rust/target/release/knowgraph-rs, or rust/target/debug/knowgraph-rs. Build it before running tests/e2e/run.mjs.",
    );
  }

  const port = await getFreePort();
  const baseUrl = `http://127.0.0.1:${port}`;
  const tmpProfile = fs.mkdtempSync(path.join(os.tmpdir(), "knowgraph-e2e-chrome-"));
  let serverProc = null;
  let chromeProc = null;
  let cdp = null;
  let serverLogs = "";

  const runtimeExceptions = [];
  const cspViolations = [];
  const consoleErrors = [];
  const results = [];

  try {
    // 1. Start knowgraph-rs serve read-only against tests/fixtures/sample_kg
    serverProc = spawn(
      serverBin,
      [
        "serve",
        "--root",
        FIXTURE_DIR,
        "--static-dir",
        WEB_DIR,
        "--host",
        "127.0.0.1",
        "--port",
        String(port),
      ],
      {
        cwd: REPO_ROOT,
        stdio: ["ignore", "pipe", "pipe"],
        env: {
          ...process.env,
          KNOWGRAPH_ROOT: FIXTURE_DIR,
          KNOWGRAPH_STATIC_DIR: WEB_DIR,
          KNOWGRAPH_HOST: "127.0.0.1",
          KNOWGRAPH_PORT: String(port),
          KNOWGRAPH_WATCH: "false",
        },
      },
    );
    serverProc.stdout.on("data", (d) => {
      serverLogs += d.toString("utf8");
    });
    serverProc.stderr.on("data", (d) => {
      serverLogs += d.toString("utf8");
    });

    await waitForHttpOk(`${baseUrl}/readyz`, 20000, () => serverLogs);

    // 2. Launch headless Chrome with SwiftShader WebGL enabled
    const launched = await launchChrome(chromePath, tmpProfile);
    chromeProc = launched.proc;
    cdp = new CdpClient(launched.wsUrl);
    await cdp.connect();

    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    await cdp.send("Log.enable");

    cdp.on("Runtime.exceptionThrown", (params) => {
      const desc =
        params?.exceptionDetails?.exception?.description ||
        params?.exceptionDetails?.text ||
        "unknown exception";
      runtimeExceptions.push(desc);
    });
    cdp.on("Runtime.consoleAPICalled", (params) => {
      const txt = (params.args || []).map((a) => a.value ?? a.description ?? "").join(" ");
      if (isExpectedXssProbeNoise(txt)) return;
      if (isCspMessage(txt)) {
        cspViolations.push(txt);
      } else if (params.type === "error") {
        consoleErrors.push(txt);
      }
    });
    cdp.on("Log.entryAdded", (params) => {
      const entry = params?.entry || {};
      const txt = `${entry.text || ""} ${entry.url || ""}`;
      if (isExpectedXssProbeNoise(txt)) return;
      if (entry.source === "security" || isCspMessage(txt)) {
        cspViolations.push(txt);
      } else if (entry.level === "error") {
        consoleErrors.push(txt);
      }
    });

    // Navigate and wait for bootstrap
    await cdp.send("Page.navigate", { url: `${baseUrl}/` });
    await cdp.waitFor(
      `document.querySelectorAll('#graph-selector option').length >= 2 && document.getElementById('cache-telemetry')?.textContent?.includes('Cache:')`,
      { timeoutMs: 15000, label: "app bootstrap complete" },
    );

    const runTest = async (name, fn) => {
      const t0 = Date.now();
      const exBefore = runtimeExceptions.length;
      const cspBefore = cspViolations.length;
      const errBefore = consoleErrors.length;
      try {
        const outcome = await fn();
        if (outcome && outcome.skip) {
          results.push({ name, status: "SKIP", ms: Date.now() - t0, note: outcome.reason });
          console.log(`[SKIP] ${name}: ${outcome.reason}`);
          return;
        }
        assert.equal(
          runtimeExceptions.length,
          exBefore,
          `Unexpected Runtime.exceptionThrown: ${runtimeExceptions.slice(exBefore).join(" | ")}`,
        );
        assert.equal(
          cspViolations.length,
          cspBefore,
          `Unexpected CSP violation: ${cspViolations.slice(cspBefore).join(" | ")}`,
        );
        assert.equal(
          consoleErrors.length,
          errBefore,
          `Unexpected console error: ${consoleErrors.slice(errBefore).join(" | ")}`,
        );
        results.push({ name, status: "PASS", ms: Date.now() - t0 });
        console.log(`[PASS] ${name} (${Date.now() - t0} ms)`);
      } catch (err) {
        results.push({ name, status: "FAIL", ms: Date.now() - t0, error: err.message });
        console.error(`[FAIL] ${name} (${Date.now() - t0} ms): ${err.message}`);
      }
    };

    // Test 1: safe_dom.js XSS vectors under real server CSP
    await runTest("1. safe_dom.js XSS vectors", async () => {
      const report = await cdp.evalJs(`(async () => {
        const { el } = await import("/static/js/safe_dom.js");
        window.__xssTriggered = 0;
        window.__safeClick = 0;
        const box = document.createElement("div");
        box.id = "e2e-xss-box";
        const imgJs = el("img", { id: "xss-img-js", src: "javascript:window.__xssTriggered++", onerror: "window.__xssTriggered++" });
        const imgErr = el("img", { id: "xss-img-err", src: "/nonexistent-xss-probe.png", ONERROR: "window.__xssTriggered++" });
        const btn = el("button", { id: "xss-btn", onclick: "window.__xssTriggered++" }, "Click");
        const link = el("a", { id: "xss-link", href: "javascript:window.__xssTriggered++" }, "Link");
        const frame = el("iframe", { id: "xss-frame", srcdoc: "<script>parent.__xssTriggered++<\\/script>" });
        const formBtn = el("button", { id: "xss-formbtn", formaction: "javascript:window.__xssTriggered++" }, "Submit");
        const textDiv = el("div", { id: "xss-text" }, "<img src=x onerror='window.__xssTriggered++'>");
        const safeBtn = el("button", { id: "xss-safe-btn", onClick: () => { window.__safeClick += 1; }, href: "https://example.com" }, "Safe");
        box.append(imgJs, imgErr, btn, link, frame, formBtn, textDiv, safeBtn);
        document.body.appendChild(box);
        btn.click();
        link.click();
        formBtn.click();
        safeBtn.click();
        await new Promise((r) => setTimeout(r, 150));
        const res = {
          xssTriggered: window.__xssTriggered,
          safeClick: window.__safeClick,
          imgJsHasSrc: imgJs.hasAttribute("src"),
          imgJsHasOnError: imgJs.hasAttribute("onerror"),
          imgErrHasOnError: imgErr.hasAttribute("onerror"),
          btnHasOnClick: btn.hasAttribute("onclick"),
          linkHasHref: link.hasAttribute("href"),
          frameHasSrcdoc: frame.hasAttribute("srcdoc"),
          formBtnHasFormAction: formBtn.hasAttribute("formaction"),
          textHasImgChild: Boolean(textDiv.querySelector("img")),
          textContent: textDiv.textContent,
        };
        box.remove();
        delete window.__xssTriggered;
        delete window.__safeClick;
        return res;
      })()`);
      assert.equal(report.xssTriggered, 0, "XSS handler executed!");
      assert.equal(report.safeClick, 1, "Legitimate onClick function listener failed");
      assert.equal(report.imgJsHasSrc, false, "javascript: img src was not stripped");
      assert.equal(report.imgJsHasOnError, false, "string onerror was not stripped");
      assert.equal(report.imgErrHasOnError, false, "uppercase ONERROR was not stripped");
      assert.equal(report.btnHasOnClick, false, "string onclick was not stripped");
      assert.equal(report.linkHasHref, false, "javascript: href was not stripped");
      assert.equal(report.frameHasSrcdoc, false, "srcdoc attribute was not stripped");
      assert.equal(report.formBtnHasFormAction, false, "javascript: formaction was not stripped");
      assert.equal(report.textHasImgChild, false, "string child was parsed as HTML element");
      assert.ok(report.textContent.includes("<img"), "text child should preserve literal escaped text");
    });

    // Test 2: <dialog id="search-modal"> & ARIA tablist keyboard navigation
    await runTest("2. search-modal <dialog> & ARIA tablist keyboard nav", async () => {
      await cdp.dispatchKey({ key: "k", code: "KeyK", keyCode: 75, modifiers: 2 });
      await cdp.waitFor(`document.getElementById('search-modal')?.open === true`, {
        timeoutMs: 5000,
        label: "search modal opened via Ctrl+K",
      });
      await cdp.evalJs(`(() => {
        const inp = document.getElementById("global-search-input");
        inp.value = "hurdle";
        inp.dispatchEvent(new Event("input", { bubbles: true }));
      })()`);
      await cdp.waitFor(
        `document.querySelectorAll('#search-results .search-hit').length > 0 && document.getElementById('search-results').textContent.toLowerCase().includes('hurdle')`,
        { timeoutMs: 5000, label: "live BM25 hits rendered" },
      );

      await cdp.dispatchKey({ key: "Escape", code: "Escape", keyCode: 27 });
      await cdp.waitFor(`document.getElementById('search-modal')?.open === false`, {
        timeoutMs: 5000,
        label: "search modal closed via Escape",
      });

      const tabOrder = await cdp.evalJs(`(() => {
        const tabs = Array.from(document.querySelectorAll('#main-nav [role="tab"]:not(:disabled)'));
        tabs[0].focus();
        return tabs.map((t) => t.dataset.view);
      })()`);
      assert.deepEqual(
        tabOrder,
        ["graph-view", "data", "delta-studio"],
        `Expected exact 3 topbar tabs, got ${JSON.stringify(tabOrder)}`,
      );

      await cdp.dispatchKey({ key: "ArrowRight", code: "ArrowRight", keyCode: 39 });
      assert.equal(await cdp.evalJs(`document.activeElement?.dataset?.view`), tabOrder[1]);

      await cdp.dispatchKey({ key: "End", code: "End", keyCode: 35 });
      assert.equal(
        await cdp.evalJs(`document.activeElement?.dataset?.view`),
        tabOrder[tabOrder.length - 1],
      );

      await cdp.dispatchKey({ key: "ArrowLeft", code: "ArrowLeft", keyCode: 37 });
      assert.equal(
        await cdp.evalJs(`document.activeElement?.dataset?.view`),
        tabOrder[tabOrder.length - 2],
      );

      await cdp.dispatchKey({ key: "Home", code: "Home", keyCode: 36 });
      assert.equal(await cdp.evalJs(`document.activeElement?.dataset?.view`), tabOrder[0]);
    });

    // Test 3: Delta Studio visual canvas diff preview round-trip (Cytoscape + WebGL)
    await runTest("3. Delta Studio visual canvas diff preview round-trip", async () => {
      const skelRes = await fetch(`${baseUrl}/api/v1/graphs/alpha_pipeline/skeleton?mode=folded&layout=force`);
      assert.equal(skelRes.status, 200, "Failed to fetch alpha_pipeline skeleton");
      const skel = await skelRes.json();
      assert.ok(Array.isArray(skel.nodes) && skel.nodes.length > 0, "Expected nodes in alpha_pipeline");
      const targetNodeId = skel.nodes[0].id;

      await cdp.evalJs(`document.querySelector('#main-nav button[data-view="delta-studio"]').click()`);
      await cdp.waitFor(`Boolean(document.getElementById('ds-target-graph') && document.querySelector('.ds-op-json'))`, {
        timeoutMs: 5000,
        label: "Delta Studio rendered",
      });

      const opJson = JSON.stringify(
        {
          op: "update_node",
          target_id: targetNodeId,
          reason: "E2E visual diff preview",
          source: "user:e2e",
          data: { properties: { e2e_preview: true } },
        },
        null,
        2,
      );
      await cdp.evalJs(`(() => {
        const sel = document.getElementById("ds-target-graph");
        sel.value = "alpha_pipeline";
        sel.dispatchEvent(new Event("change", { bubbles: true }));
        const ta = document.querySelector(".ds-op-json");
        ta.value = ${JSON.stringify(opJson)};
        document.getElementById("ds-validate-btn").click();
      })()`);

      await cdp.waitFor(
        `document.getElementById('ds-output')?.textContent?.includes('VALID') && Boolean(document.getElementById('ds-preview-canvas-btn'))`,
        { timeoutMs: 8000, label: "Delta Studio validate succeeded with preview button" },
      );

      await cdp.evalJs(`document.getElementById('ds-preview-canvas-btn').click()`);
      await cdp.waitFor(
        `document.getElementById('nav-graph-workspace-btn')?.classList.contains('active') && document.getElementById('graph-mode-subgraph-btn')?.classList.contains('active') && Boolean(document.querySelector('#cy canvas'))`,
        { timeoutMs: 8000, label: "Switched to subgraph view for preview" },
      );

      const hasClass = await cdp.evalJs(`(async () => {
        const { getCy } = await import("/static/js/canvas.js");
        const cy = getCy();
        return Boolean(cy && cy.getElementById(${JSON.stringify(targetNodeId)}).hasClass("delta-preview-updated"));
      })()`);
      assert.equal(hasClass, true, `Expected node ${targetNodeId} to carry .delta-preview-updated in Cytoscape`);

      // Switch to WebGL and verify preview renders cleanly without errors
      await cdp.evalJs(`document.querySelector('#renderer-toggle button[data-renderer="webgl"]').click()`);
      await cdp.waitFor(
        `document.getElementById('renderer-status')?.textContent?.includes('WebGL') && Boolean(document.querySelector('#cy canvas.webgl-label-overlay'))`,
        { timeoutMs: 8000, label: "Delta preview switched to WebGL" },
      );
      await cdp.evalJs(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);
    });

    // Test 4: WebGL renderer toggle, 2D label overlay, & Canvas2D fallback
    await runTest("4. WebGL renderer toggle, 2D label overlay & fallback", async () => {
      await cdp.evalJs(`document.querySelector('#renderer-toggle button[data-renderer="webgl"]').click()`);
      await cdp.waitFor(
        `document.getElementById('renderer-status')?.textContent?.includes('Active: WebGL')`,
        { timeoutMs: 8000, label: "WebGL renderer active" },
      );

      const webglState = await cdp.evalJs(`(() => {
        const canvases = Array.from(document.querySelectorAll("#cy canvas"));
        const overlay = document.querySelector("#cy canvas.webgl-label-overlay");
        const status = document.getElementById("renderer-status")?.textContent || "";
        return {
          status,
          canvasCount: canvases.length,
          hasOverlay: Boolean(overlay),
          dims: canvases.map((c) => ({
            cls: c.className || "webgl",
            w: c.width,
            h: c.height,
            cw: c.clientWidth,
            ch: c.clientHeight,
          })),
        };
      })()`);
      assert.ok(webglState.status.includes("WebGL"), `Unexpected status: ${webglState.status}`);
      assert.equal(webglState.hasOverlay, true, "Missing .webgl-label-overlay canvas");
      assert.ok(webglState.canvasCount >= 2, `Expected >= 2 canvases in #cy, got ${webglState.canvasCount}`);
      for (const d of webglState.dims) {
        assert.ok(d.w > 0 && d.h > 0 && d.cw > 0 && d.ch > 0, `Canvas has zero dimension: ${JSON.stringify(d)}`);
      }

      // Exercise hover & click events on WebGL canvas
      await cdp.evalJs(`(() => {
        const glCanvas = document.querySelector("#cy canvas:not(.webgl-label-overlay)");
        const r = glCanvas.getBoundingClientRect();
        const cx = r.left + r.width / 2;
        const cy = r.top + r.height / 2;
        glCanvas.dispatchEvent(new MouseEvent("mousemove", { clientX: cx, clientY: cy, bubbles: true }));
        glCanvas.dispatchEvent(new MouseEvent("mousedown", { clientX: cx, clientY: cy, button: 0, bubbles: true }));
        glCanvas.dispatchEvent(new MouseEvent("mouseup", { clientX: cx, clientY: cy, button: 0, bubbles: true }));
        glCanvas.dispatchEvent(new MouseEvent("click", { clientX: cx, clientY: cy, button: 0, bubbles: true }));
      })()`);

      // Force getContext("webgl*") -> null and assert graceful fallback to Canvas2D
      const fallbackResult = await cdp.evalJs(`(async () => {
        const origGetContext = HTMLCanvasElement.prototype.getContext;
        HTMLCanvasElement.prototype.getContext = function (type, ...args) {
          if (type === "webgl2" || type === "webgl" || type === "experimental-webgl") {
            return null;
          }
          return origGetContext.call(this, type, ...args);
        };
        try {
          document.querySelector('#renderer-toggle button[data-renderer="canvas2d"]').click();
          document.querySelector('#renderer-toggle button[data-renderer="webgl"]').click();
          await new Promise((r) => setTimeout(r, 150));
          const { getCy, getActiveRendererType } = await import("/static/js/canvas.js");
          return {
            status: document.getElementById("renderer-status")?.textContent || "",
            active: getActiveRendererType(),
            hasCy: Boolean(getCy()),
            hasOverlay: Boolean(document.querySelector("#cy canvas.webgl-label-overlay")),
          };
        } finally {
          HTMLCanvasElement.prototype.getContext = origGetContext;
          document.querySelector('#renderer-toggle button[data-renderer="auto"]').click();
        }
      })()`);
      assert.equal(fallbackResult.active, "canvas2d", `Expected canvas2d fallback, got ${fallbackResult.active}`);
      assert.ok(fallbackResult.status.includes("Canvas2D"), `Unexpected fallback status: ${fallbackResult.status}`);
      assert.equal(fallbackResult.hasCy, true, "Expected Cytoscape fallback instance");
      assert.equal(fallbackResult.hasOverlay, false, "Overlay canvas should be removed on fallback");
    });

    // Test 5: Virtualized Table Explorer (1,500 synthetic rows)
    await runTest("5. Virtualized Table Explorer (1,500 rows)", async () => {
      const vt = await cdp.evalJs(`(async () => {
        const { mountVirtualizedTable } = await import("/static/js/views.js");
        const host = document.createElement("div");
        host.id = "e2e-vtable-host";
        host.className = "table-wrapper";
        host.style.cssText = "height:480px; width:960px; overflow:auto; position:fixed; top:0; left:0; z-index:9999; max-height:480px;";
        document.body.appendChild(host);

        const items = Array.from({ length: 1500 }, (_, i) => ({
          record_id: "concept:item_" + String(i).padStart(4, "0"),
          record_type: "node",
          node_type: "concept",
          label: "Synthetic Item " + i,
          status: "active",
          confidence: 0.9,
          delta_state: "base",
          origin_file: "synthetic.jsonl",
          origin_line: i + 1,
        }));

        const handle = mountVirtualizedTable(host, items, {
          rowHeight: 34,
          overscan: 6,
          sortBy: "record_id",
          sortDir: "asc",
        });

        await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
        const table = host.querySelector("table");
        const initialRowCount = table.getAttribute("aria-rowcount");
        const initialTrCount = host.querySelectorAll("tbody tr").length;
        const initialFirstData = host.querySelector("tbody tr.vtable-row")?.getAttribute("aria-rowindex");

        host.scrollTop = 25000;
        host.dispatchEvent(new Event("scroll"));
        await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));

        const scrolledTrCount = host.querySelectorAll("tbody tr").length;
        const scrolledFirstData = host.querySelector("tbody tr.vtable-row")?.getAttribute("aria-rowindex");

        // Check ArrowDown keyboard navigation
        const firstRow = host.querySelector("tbody tr.vtable-row");
        const firstIdx = Number(firstRow?.dataset?.idx);
        firstRow?.focus();
        firstRow?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
        const focusedIdxAfterDown = Number(document.activeElement?.dataset?.idx);

        handle?.destroy();
        host.remove();
        return {
          initialRowCount,
          initialTrCount,
          initialFirstData: Number(initialFirstData),
          scrolledTrCount,
          scrolledFirstData: Number(scrolledFirstData),
          firstIdx,
          focusedIdxAfterDown,
        };
      })()`);

      assert.equal(vt.initialRowCount, "1501", `Expected aria-rowcount=1501, got ${vt.initialRowCount}`);
      assert.ok(vt.initialTrCount > 0 && vt.initialTrCount <= 60, `Initial tr count out of bounds: ${vt.initialTrCount}`);
      assert.equal(vt.initialFirstData, 2, `Expected initial first data aria-rowindex=2, got ${vt.initialFirstData}`);
      assert.ok(vt.scrolledTrCount > 0 && vt.scrolledTrCount <= 60, `Scrolled tr count out of bounds: ${vt.scrolledTrCount}`);
      assert.ok(
        vt.scrolledFirstData > 500,
        `Expected scrolled first data aria-rowindex > 500, got ${vt.scrolledFirstData}`,
      );
      assert.equal(vt.focusedIdxAfterDown, vt.firstIdx + 1, "ArrowDown should move focus to next row");
    });

    // Test 6: WASM Local Mode fold + audit parity in-browser
    await runTest("6. WASM Local Mode fold + audit parity in-browser", async () => {
      const wasmExists = fs.existsSync(WASM_PATH);
      if (!wasmExists && !REQUIRE_WASM) {
        return {
          skip: true,
          reason: "web/vendor/knowgraph_core_bg.wasm not found yet (pass --require-wasm to enforce)",
        };
      }
      assert.ok(wasmExists, `WASM bundle missing at ${WASM_PATH} (--require-wasm specified)`);

      const files = readFixtureFiles(FIXTURE_DIR);
      const draft = {
        target_graph: "alpha_pipeline",
        actor: "user",
        source_chat: "e2e:wasm-parity",
        summary: "WASM parity validation check",
        auto_canonicalize_symmetric: true,
        ops: [
          {
            op: "update_node",
            target_id: "method:hurdle_model",
            reason: "Parity check",
            source: "user:e2e",
            data: { properties: { e2e_parity: "ok" } },
          },
        ],
      };

      const [srvMeta, srvAudit, srvReplay, srvDelta, srvArchive] = await Promise.all([
        fetch(`${baseUrl}/api/v1/meta`).then((r) => r.json()),
        fetch(`${baseUrl}/api/v1/audit?mode=folded`).then((r) => r.json()),
        fetch(`${baseUrl}/api/v1/graphs/alpha_pipeline/replay?up_to_delta=1`).then((r) => r.json()),
        fetch(`${baseUrl}/api/v1/delta-studio/validate`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(draft),
        }).then((r) => r.json()),
        fetch(`${baseUrl}/api/v1/archive/alpha_pipeline__archived_20261226T120000Z.jsonl?diff_with_live=true`).then((r) => r.json()),
      ]);

      const local = await cdp.evalJs(`(async () => {
        const mod = await import("/static/js/local_fs_adapter.js");
        if (typeof mod.compileLocalFilesWithWasm !== "function") {
          throw new Error("compileLocalFilesWithWasm is not exported from /static/js/local_fs_adapter.js");
        }
        const ws = await mod.compileLocalFilesWithWasm(${JSON.stringify(files)});
        const meta = await ws.meta();
        const audit = await ws.audit(null, "folded");
        const replay = await ws.replay("alpha_pipeline", 1);
        const delta = await ws.validateDeltaDraft(${JSON.stringify(draft)});
        const archive = await ws.archiveFile("alpha_pipeline__archived_20261226T120000Z.jsonl", true);
        return { meta, audit, replay, delta, archive };
      })()`);

      assert.deepEqual(
        {
          graph_count: local.meta?.kpis?.graph_count,
          total_nodes: local.meta?.kpis?.total_nodes,
          total_edges: local.meta?.kpis?.total_edges,
          total_conflicts: local.meta?.kpis?.total_conflicts,
        },
        {
          graph_count: srvMeta?.kpis?.graph_count,
          total_nodes: srvMeta?.kpis?.total_nodes,
          total_edges: srvMeta?.kpis?.total_edges,
          total_conflicts: srvMeta?.kpis?.total_conflicts,
        },
        "meta KPI parity mismatch",
      );

      assert.deepEqual(
        {
          overall_status: local.audit?.overall_status,
          fail_count: local.audit?.fail_count,
          warn_count: local.audit?.warn_count,
          info_count: local.audit?.info_count,
          findings_len: (local.audit?.findings || []).length,
        },
        {
          overall_status: srvAudit?.overall_status,
          fail_count: srvAudit?.fail_count,
          warn_count: srvAudit?.warn_count,
          info_count: srvAudit?.info_count,
          findings_len: (srvAudit?.findings || []).length,
        },
        "audit parity mismatch",
      );

      assert.deepEqual(
        {
          node_count: local.replay?.meta?.node_count,
          edge_count: local.replay?.meta?.edge_count,
          conflict_count: local.replay?.meta?.conflict_count,
        },
        {
          node_count: srvReplay?.meta?.node_count,
          edge_count: srvReplay?.meta?.edge_count,
          conflict_count: srvReplay?.meta?.conflict_count,
        },
        "replay parity mismatch",
      );

      assert.deepEqual(
        {
          valid: local.delta?.valid,
          errors_len: (local.delta?.errors || []).length,
          before: local.delta?.dry_run?.before,
          after: local.delta?.dry_run?.after,
        },
        {
          valid: srvDelta?.valid,
          errors_len: (srvDelta?.errors || []).length,
          before: srvDelta?.dry_run?.before,
          after: srvDelta?.dry_run?.after,
        },
        "validateDeltaDraft parity mismatch",
      );

      assert.deepEqual(
        {
          added_nodes: sortedCopy(local.archive?.diff?.added_nodes),
          removed_nodes: sortedCopy(local.archive?.diff?.removed_nodes),
          added_edges: sortedCopy(local.archive?.diff?.added_edges),
          removed_edges: sortedCopy(local.archive?.diff?.removed_edges),
        },
        {
          added_nodes: sortedCopy(srvArchive?.diff?.added_nodes),
          removed_nodes: sortedCopy(srvArchive?.diff?.removed_nodes),
          added_edges: sortedCopy(srvArchive?.diff?.added_edges),
          removed_edges: sortedCopy(srvArchive?.diff?.removed_edges),
        },
        "archiveFile diff parity mismatch",
      );
    });

    // -----------------------------------------------------------------------
    // 7. Single-page responsive, size-adaptive & orientation-flip matrix
    // -----------------------------------------------------------------------
    await runTest("7. Responsive multi-viewport & orientation-flip matrix (zero reload)", async () => {
      await cdp.send("Page.navigate", { url: `${baseUrl}/` });
      await cdp.waitFor(
        `document.querySelectorAll('#graph-selector option').length >= 2 && document.getElementById('cache-telemetry')?.textContent?.includes('Cache:')`,
        { timeoutMs: 15000, label: "app bootstrap for responsive matrix" },
      );

      // Mark page with a sentinel to prove zero reloads happen across all resizes/rotations
      await cdp.evalJs(`window.__kgResponsiveNoReloadSentinel = "alive"`);

      const matrix = [
        { name: "phone-portrait-360", width: 360, height: 800, dpr: 3, mobile: true, drawer: true, shortLandscape: false },
        { name: "phone-portrait-390", width: 390, height: 844, dpr: 3, mobile: true, drawer: true, shortLandscape: false },
        { name: "phone-landscape-844x390", width: 844, height: 390, dpr: 3, mobile: true, drawer: true, shortLandscape: true },
        { name: "tablet-portrait-768", width: 768, height: 1024, dpr: 2, mobile: true, drawer: true, shortLandscape: false },
        { name: "tablet-portrait-820", width: 820, height: 1180, dpr: 2, mobile: true, drawer: true, shortLandscape: false },
        { name: "tablet-landscape-1024", width: 1024, height: 768, dpr: 2, mobile: false, drawer: false, tabletLandscape: true, autoCollapsedInspector: true },
        { name: "tablet-landscape-1180", width: 1180, height: 820, dpr: 2, mobile: false, drawer: false, tabletLandscape: true, autoCollapsedInspector: false },
        { name: "desktop-1280", width: 1280, height: 800, dpr: 1, mobile: false, drawer: false, tabletLandscape: true },
        { name: "desktop-1440", width: 1440, height: 900, dpr: 2, mobile: false, drawer: false, wideDesktop: true },
        { name: "ultrawide-2560", width: 2560, height: 1440, dpr: 2, mobile: false, drawer: false, wideDesktop: true },
      ];

      try {
        for (const vp of matrix) {
          await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: vp.width,
            height: vp.height,
            deviceScaleFactor: vp.dpr,
            mobile: vp.mobile,
          });
          await cdp.evalJs(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);

          const state = await cdp.evalJs(
            `(() => {
              const doc = document.documentElement;
              const topbar = document.querySelector(".topbar");
              const stage = document.getElementById("canvas-stage");
              const ws = document.querySelector(".workspace");
              const sbBtn = document.getElementById("btn-toggle-sidebar");
              const inspBtn = document.getElementById("btn-toggle-inspector");
              const sbBtnVis = sbBtn ? getComputedStyle(sbBtn).display !== "none" : false;
              const inspBtnVis = inspBtn ? getComputedStyle(inspBtn).display !== "none" : false;
              return {
                sentinel: window.__kgResponsiveNoReloadSentinel,
                scrollW: doc.scrollWidth,
                clientW: doc.clientWidth,
                topbarH: topbar ? Math.round(topbar.getBoundingClientRect().height) : 0,
                stageW: stage ? Math.round(stage.getBoundingClientRect().width) : 0,
                stageH: stage ? Math.round(stage.getBoundingClientRect().height) : 0,
                sbBtnVis,
                inspBtnVis,
                sidebarCollapsed: ws ? ws.classList.contains("sidebar-collapsed") : false,
                inspectorCollapsed: ws ? ws.classList.contains("inspector-collapsed") : false,
              };
            })()`,
          );

          assert.equal(state.sentinel, "alive", `${vp.name}: unexpected page reload`);
          assert.ok(
            state.scrollW <= state.clientW + 1,
            `${vp.name}: horizontal page overflow (${state.scrollW} > ${state.clientW})`,
          );
          assert.ok(state.stageW > 200, `${vp.name}: canvas stage width too small (${state.stageW})`);
          assert.ok(state.stageH > 200, `${vp.name}: canvas stage height too small (${state.stageH})`);

          if (vp.shortLandscape) {
            assert.ok(
              state.topbarH <= 52,
              `${vp.name}: topbar too tall in short landscape (${state.topbarH}px)`,
            );
            assert.ok(
              state.stageH >= 260,
              `${vp.name}: canvas stage height starved in short landscape (${state.stageH}px)`,
            );
          }
          if (vp.drawer || vp.tabletLandscape) {
            assert.equal(state.sbBtnVis, true, `${vp.name}: Controls toggle should be visible`);
            assert.equal(state.inspBtnVis, true, `${vp.name}: Inspector toggle should be visible`);
          }
          if (vp.autoCollapsedInspector) {
            assert.equal(
              state.inspectorCollapsed,
              true,
              `${vp.name}: inspector should auto-collapse on 1024px tablet landscape`,
            );
          }
          if (vp.wideDesktop) {
            assert.equal(state.sidebarCollapsed, false, `${vp.name}: sidebar should be docked on wide desktop`);
            assert.equal(state.inspectorCollapsed, false, `${vp.name}: inspector should be docked on wide desktop`);
          }
        }

        // Verify drawer open/close & all views + modals on phone portrait (390x844) and short landscape (844x390)
        for (const vp of [
          { name: "phone-portrait-390", width: 390, height: 844, dpr: 3, mobile: true },
          { name: "phone-landscape-844x390", width: 844, height: 390, dpr: 3, mobile: true },
        ]) {
          await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: vp.width,
            height: vp.height,
            deviceScaleFactor: vp.dpr,
            mobile: vp.mobile,
          });
          await cdp.evalJs(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);

          // Drawer open & Escape close
          const drawerRes = await cdp.evalJs(
            `(() => {
              document.getElementById("btn-toggle-sidebar").click();
              const sb = document.getElementById("left-sidebar");
              const open = sb.classList.contains("drawer-open");
              const rect = sb.getBoundingClientRect();
              return { open, width: Math.round(rect.width), height: Math.round(rect.height) };
            })()`,
          );
          assert.equal(drawerRes.open, true, `${vp.name}: controls drawer did not open`);
          assert.ok(drawerRes.width <= vp.width, `${vp.name}: drawer wider than viewport`);
          await cdp.send("Input.dispatchKeyEvent", {
            type: "keyDown",
            key: "Escape",
            code: "Escape",
            windowsVirtualKeyCode: 27,
          });
          await cdp.waitFor(
            `!document.getElementById("left-sidebar").classList.contains("drawer-open")`,
            { timeoutMs: 5000, label: `${vp.name} drawer Escape close` },
          );

          // Audit every view/sub-tab for zero horizontal page overflow
          const navSteps = [
            { label: "overview", click: `document.getElementById('nav-graph-workspace-btn')?.click(); document.getElementById('graph-mode-overview-btn')?.click();` },
            { label: "table", click: `document.getElementById('nav-data-btn')?.click(); document.getElementById('data-subtab-table-btn')?.click();` },
            { label: "audit", click: `document.getElementById('nav-data-btn')?.click(); document.getElementById('data-subtab-audit-btn')?.click();` },
            { label: "schema", click: `document.getElementById('nav-data-btn')?.click(); document.getElementById('data-subtab-schema-btn')?.click();` },
            { label: "delta-studio", click: `document.querySelector('#main-nav .nav-btn[data-view="delta-studio"]')?.click();` },
            { label: "archive", click: `document.getElementById('ds-tab-archive')?.click();` },
          ];
          for (const step of navSteps) {
            await cdp.evalJs(`(() => { ${step.click} })()`);
            await cdp.evalJs(`new Promise((r) => setTimeout(r, 140))`);
            const ov = await cdp.evalJs(
              `({ scrollW: document.documentElement.scrollWidth, clientW: document.documentElement.clientWidth })`,
            );
            assert.ok(
              ov.scrollW <= ov.clientW + 1,
              `${vp.name} view=${step.label}: horizontal overflow (${ov.scrollW} > ${ov.clientW})`,
            );
          }

          // Search modal bounds check
          const searchRect = await cdp.evalJs(
            `(() => {
              document.getElementById("open-search-btn").click();
              const card = document.querySelector("#search-modal .modal-card");
              const r = card.getBoundingClientRect();
              document.getElementById("close-search-btn").click();
              return { w: Math.round(r.width), h: Math.round(r.height), bottom: Math.round(r.bottom) };
            })()`,
          );
          assert.ok(searchRect.w <= vp.width + 1, `${vp.name}: search modal wider than viewport`);
          assert.ok(searchRect.bottom <= vp.height + 2, `${vp.name}: search modal clipped vertically`);

          // Google Drive modal bounds check
          const gdRect = await cdp.evalJs(
            `(() => {
              document.getElementById("gdrive-btn").click();
              const dlg = document.getElementById("gdrive-dialog");
              const r = dlg.getBoundingClientRect();
              document.getElementById("gdrive-close-btn").click();
              return { w: Math.round(r.width), h: Math.round(r.height), bottom: Math.round(r.bottom) };
            })()`,
          );
          assert.ok(gdRect.w <= vp.width + 1, `${vp.name}: gdrive modal wider than viewport`);
          assert.ok(gdRect.bottom <= vp.height + 2, `${vp.name}: gdrive modal clipped vertically`);
        }
      } finally {
        await cdp.send("Emulation.clearDeviceMetricsOverride").catch(() => {});
      }

      // Verify delta clutter removal and collapsible tab-info-details on every view/sub-tab
      const clutter = await cdp.evalJs(`({
        deltasTab: document.querySelector('.nav-btn[data-view="deltas"]') !== null,
        archiveTab: document.querySelector('.nav-btn[data-view="archive"]') !== null,
        driftBanner: document.getElementById("drift-banner") !== null,
      })`);
      assert.equal(clutter.deltasTab, false, "Legacy deltas nav button should be removed");
      assert.equal(clutter.archiveTab, false, "Legacy standalone archive nav button should be removed");
      assert.equal(clutter.driftBanner, false, "Global #drift-banner should be removed");

      const infoTargets = [
        { tab: "meta", open: `document.getElementById('nav-graph-workspace-btn')?.click(); document.getElementById('graph-mode-meta-btn')?.click();` },
        { tab: "overview", open: `document.getElementById('nav-graph-workspace-btn')?.click(); document.getElementById('graph-mode-overview-btn')?.click();` },
        { tab: "table", open: `document.getElementById('nav-data-btn')?.click(); document.getElementById('data-subtab-table-btn')?.click();` },
        { tab: "audit", open: `document.getElementById('nav-data-btn')?.click(); document.getElementById('data-subtab-audit-btn')?.click();` },
        { tab: "schema", open: `document.getElementById('nav-data-btn')?.click(); document.getElementById('data-subtab-schema-btn')?.click();` },
        { tab: "delta-studio", open: `document.querySelector('#main-nav .nav-btn[data-view="delta-studio"]')?.click(); document.getElementById('ds-tab-draft')?.click();` },
        { tab: "archive", open: `document.querySelector('#main-nav .nav-btn[data-view="delta-studio"]')?.click(); document.getElementById('ds-tab-archive')?.click();` },
      ];
      for (const { tab, open } of infoTargets) {
        await cdp.evalJs(`(() => { ${open} })()`);
        await cdp.waitFor(
          `Boolean(document.querySelector('.tab-info-details[data-tab-info="${tab}"]'))`,
          { timeoutMs: 5000, label: `tab-info-details rendered for ${tab}` },
        );
        const infoState = await cdp.evalJs(`(() => {
          const d = document.querySelector('.tab-info-details[data-tab-info="${tab}"]');
          const wasOpen = Boolean(d?.open);
          d?.querySelector("summary")?.click();
          const nowOpen = Boolean(d?.open);
          return { wasOpen, nowOpen };
        })()`);
        assert.equal(infoState.wasOpen, false, `${tab}: tab-info-details should be collapsed by default`);
        assert.equal(infoState.nowOpen, true, `${tab}: tab-info-details should open when summary is clicked`);
      }
    });

    // Test 8: Client state persistence across page reload (localStorage)
    await runTest("8. Client state persistence across page reload (localStorage)", async () => {
      await cdp.evalJs(`(() => {
        document.getElementById("nav-data-btn").click();
        document.getElementById("data-subtab-table-btn").click();
        document.querySelector('#layout-toggle .seg-btn[data-layout="concentric"]').click();
        const chk = document.getElementById("flt-hide-inactive");
        if (!chk.checked) chk.click();
      })()`);
      await cdp.waitFor(
        `(() => {
          const raw = localStorage.getItem("knowgraph_client_state_v1");
          if (!raw) return false;
          const s = JSON.parse(raw);
          return s.view === "table" && s.dataSubtab === "table" && s.layout === "concentric" && s.hideInactive === true;
        })()`,
        { timeoutMs: 5000, label: "client state persisted to localStorage" },
      );

      // Clear URL hash so reload tests restoring view + layout + filter from localStorage
      await cdp.evalJs(`window.history.replaceState(null, "", "/")`);
      await cdp.send("Page.reload");
      await cdp.waitFor(
        `document.querySelectorAll('#graph-selector option').length >= 2 && document.getElementById('nav-data-btn')?.classList.contains('active') && document.getElementById('data-subtab-table-btn')?.classList.contains('active')`,
        { timeoutMs: 15000, label: "persisted view restored after reload" },
      );

      const restored = await cdp.evalJs(`({
        dataActive: document.getElementById("nav-data-btn")?.classList.contains("active"),
        tableActive: document.getElementById("data-subtab-table-btn")?.classList.contains("active"),
        concentricActive: document.querySelector('#layout-toggle .seg-btn[data-layout="concentric"]')?.classList.contains('active'),
        hideInactiveChecked: Boolean(document.getElementById("flt-hide-inactive")?.checked),
      })`);
      assert.equal(restored.dataActive, true, "Saved Data workspace should restore after reload");
      assert.equal(restored.tableActive, true, "Saved Table sub-tab should restore after reload");
      assert.equal(restored.concentricActive, true, "Saved layout should restore after reload");
      assert.equal(restored.hideInactiveChecked, true, "Saved filter checkbox should restore after reload");

      // Click Reset Saved State and verify localStorage & UI controls reset
      await cdp.evalJs(`document.getElementById("btn-reset-client-state").click()`);
      await cdp.waitFor(`localStorage.getItem("knowgraph_client_state_v1") === null`, {
        timeoutMs: 5000,
        label: "localStorage cleared by Reset Saved State",
      });

      const resetState = await cdp.evalJs(`({
        storage: localStorage.getItem("knowgraph_client_state_v1"),
        forceActive: document.querySelector('#layout-toggle .seg-btn[data-layout="force"]')?.classList.contains('active'),
        hideInactiveChecked: Boolean(document.getElementById("flt-hide-inactive")?.checked),
      })`);
      assert.equal(resetState.storage, null, "localStorage should be cleared");
      assert.equal(resetState.forceActive, true, "Layout should reset to force");
      assert.equal(resetState.hideInactiveChecked, false, "Filter checkbox should reset to unchecked");
    });

    // Test 9: Multi-Source Graph Loader (Sources modal + ZIP archive & file-map WASM compilation)
    await runTest("9. Multi-Source Graph Loader (Sources modal + ZIP & file-map WASM)", async () => {
      // 1. Open #sources-dialog via #btn-open-sources, check bounds & zero overflow, then close it
      const modalCheck = await cdp.evalJs(`(() => {
        const btn = document.getElementById("btn-open-sources");
        const dlg = document.getElementById("sources-dialog");
        if (!btn || !dlg) return { ok: false, reason: "missing elements" };
        btn.click();
        const isOpen = Boolean(dlg.open);
        const r = dlg.getBoundingClientRect();
        const scrollW = document.documentElement.scrollWidth;
        const clientW = document.documentElement.clientWidth;
        document.getElementById("sources-close-btn")?.click();
        const closedAfter = !dlg.open;
        return {
          ok: true,
          isOpen,
          closedAfter,
          width: Math.round(r.width),
          height: Math.round(r.height),
          scrollW,
          clientW,
        };
      })()`);
      assert.equal(modalCheck.ok, true, `Sources modal elements missing: ${modalCheck.reason || ""}`);
      assert.equal(modalCheck.isOpen, true, "#sources-dialog should open on #btn-open-sources click");
      assert.equal(modalCheck.closedAfter, true, "#sources-dialog should close on #sources-close-btn click");
      assert.ok(
        modalCheck.scrollW <= modalCheck.clientW + 1,
        `Sources modal caused horizontal overflow (${modalCheck.scrollW} > ${modalCheck.clientW})`,
      );

      // 2. Construct a valid uncompressed (STORE) ZIP in-browser, extract via zip_reader.js,
      //    compile via createLocalModeProviderFromFileMap with zero HTTP requests.
      if (!fs.existsSync(WASM_PATH) && !REQUIRE_WASM) {
        return {
          skip: true,
          reason: "knowgraph_core_bg.wasm not vendored (modal check passed; run `just wasm` to test ZIP WASM compile)",
        };
      }

      const zipResult = await cdp.evalJs(`(async () => {
        const enc = new TextEncoder();
        const crcTable = new Uint32Array(256);
        for (let i = 0; i < 256; i++) {
          let c = i;
          for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
          crcTable[i] = c >>> 0;
        }
        const crc32 = (bytes) => {
          let c = 0xffffffff;
          for (let i = 0; i < bytes.length; i++) c = crcTable[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
          return (c ^ 0xffffffff) >>> 0;
        };
        const buildStoreZip = (entries) => {
          const localParts = [];
          const centralParts = [];
          let offset = 0;
          for (const { name, content } of entries) {
            const nameBytes = enc.encode(name);
            const dataBytes = enc.encode(content);
            const crc = crc32(dataBytes);
            const lh = new Uint8Array(30 + nameBytes.length);
            const lv = new DataView(lh.buffer);
            lv.setUint32(0, 0x04034b50, true);
            lv.setUint16(4, 20, true);
            lv.setUint16(6, 0, true);
            lv.setUint16(8, 0, true); // STORE
            lv.setUint32(14, crc, true);
            lv.setUint32(18, dataBytes.length, true);
            lv.setUint32(22, dataBytes.length, true);
            lv.setUint16(26, nameBytes.length, true);
            lh.set(nameBytes, 30);
            localParts.push(lh, dataBytes);

            const ch = new Uint8Array(46 + nameBytes.length);
            const cv = new DataView(ch.buffer);
            cv.setUint32(0, 0x02014b50, true);
            cv.setUint16(4, 20, true);
            cv.setUint16(6, 20, true);
            cv.setUint16(10, 0, true); // STORE
            cv.setUint32(16, crc, true);
            cv.setUint32(20, dataBytes.length, true);
            cv.setUint32(24, dataBytes.length, true);
            cv.setUint16(28, nameBytes.length, true);
            cv.setUint32(42, offset, true);
            ch.set(nameBytes, 46);
            centralParts.push(ch);

            offset += lh.length + dataBytes.length;
          }
          const cdOffset = offset;
          let cdSize = 0;
          for (const c of centralParts) cdSize += c.length;
          const eocd = new Uint8Array(22);
          const ev = new DataView(eocd.buffer);
          ev.setUint32(0, 0x06054b50, true);
          ev.setUint16(8, entries.length, true);
          ev.setUint16(10, entries.length, true);
          ev.setUint32(12, cdSize, true);
          ev.setUint32(16, cdOffset, true);

          const total = cdOffset + cdSize + eocd.length;
          const out = new Uint8Array(total);
          let pos = 0;
          for (const p of [...localParts, ...centralParts, eocd]) {
            out.set(p, pos);
            pos += p.length;
          }
          return out;
        };

        const indexJson = JSON.stringify({
          schema_version: "1.0",
          graphs: [{ slug: "demo", title: "Demo ZIP Graph", file: "graphs/demo.jsonl" }],
        });
        const demoJsonl = [
          JSON.stringify({
            record_type: "node",
            id: "n:demo:1",
            node_type: "concept",
            label: "ZIP Demo Node",
            status: "active",
            properties: {},
          }),
        ].join("\\n") + "\\n";

        const zipBytes = buildStoreZip([
          { name: "index.json", content: indexJson },
          { name: "graphs/demo.jsonl", content: demoJsonl },
        ]);

        const { extractZipTextFiles } = await import("/static/js/zip_reader.js");
        const { createLocalModeProviderFromFileMap } = await import("/static/js/local_fs_adapter.js");

        const origFetch = window.fetch;
        let httpRequests = 0;
        window.fetch = (...args) => {
          const url = String(args[0] || "");
          if (!url.includes("knowgraph_core")) httpRequests += 1;
          return origFetch(...args);
        };
        try {
          const fileMap = await extractZipTextFiles(zipBytes.buffer);
          const provider = await createLocalModeProviderFromFileMap(fileMap, "demo.zip");
          const meta = provider.meta();
          const graphCount = Array.isArray(meta?.graphs)
            ? meta.graphs.length
            : Array.isArray(meta?.hubs)
              ? meta.hubs.length
              : 0;
          const graph = typeof provider.graph === "function"
            ? provider.graph("demo", "folded")
            : provider.skeleton("demo", "folded");
          return {
            extractedCount: fileMap instanceof Map ? fileMap.size : Object.keys(fileMap || {}).length,
            graphCount,
            nodeCount: Array.isArray(graph?.nodes) ? graph.nodes.length : 0,
            httpRequests,
          };
        } finally {
          window.fetch = origFetch;
        }
      })()`);

      assert.equal(zipResult.extractedCount, 2, "Expected 2 files extracted from STORE ZIP");
      assert.equal(zipResult.graphCount, 1, "Expected meta to contain 1 compiled graph");
      assert.ok(zipResult.nodeCount >= 1, `Expected >= 1 node in compiled demo graph, got ${zipResult.nodeCount}`);
      assert.equal(zipResult.httpRequests, 0, "Expected zero HTTP requests during ZIP WASM compilation");
    });

    // Test 10: WS-4.4.1 Inspector header alignment & sizing across desktop, tablet, and phone
    await runTest("10. Inspector header alignment & zero overflow (WS-4.4.1)", async () => {
      const viewports = [
        { name: "desktop-1440", width: 1440, height: 900, dpr: 1, mobile: false, drawer: false },
        { name: "tablet-portrait-768", width: 768, height: 1024, dpr: 2, mobile: true, drawer: true },
        { name: "phone-portrait-390", width: 390, height: 844, dpr: 3, mobile: true, drawer: true },
      ];

      try {
        for (const vp of viewports) {
          await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: vp.width,
            height: vp.height,
            deviceScaleFactor: vp.dpr,
            mobile: vp.mobile,
          });
          await cdp.evalJs(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);

          if (vp.drawer) {
            await cdp.evalJs(`(() => {
              const insp = document.getElementById("right-inspector");
              if (!insp.classList.contains("drawer-open")) {
                document.getElementById("btn-toggle-inspector")?.click();
              }
            })()`);
            await cdp.waitFor(
              `document.getElementById("right-inspector")?.classList.contains("drawer-open")`,
              { timeoutMs: 5000, label: `${vp.name}: inspector drawer opened` },
            );
            await cdp.evalJs(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);
          }

          const metrics = await cdp.evalJs(`(() => {
            const header = document.querySelector("#right-inspector .inspector-header");
            const title = document.getElementById("inspector-title");
            const clearBtn = document.getElementById("inspector-close");
            const closeBtn = document.getElementById("inspector-drawer-close");
            const rectOf = (el) => {
              if (!el) return null;
              const cs = getComputedStyle(el);
              if (cs.display === "none" || cs.visibility === "hidden") return null;
              const r = el.getBoundingClientRect();
              return {
                left: r.left,
                right: r.right,
                top: r.top,
                bottom: r.bottom,
                width: r.width,
                height: r.height,
                midY: r.top + r.height / 2,
              };
            };
            return {
              headerRect: rectOf(header),
              headerScrollW: header ? header.scrollWidth : 0,
              headerClientW: header ? header.clientWidth : 0,
              titleRect: rectOf(title),
              clearRect: rectOf(clearBtn),
              closeRect: rectOf(closeBtn),
            };
          })()`);

          assert.ok(metrics.headerRect, `${vp.name}: .inspector-header not visible`);
          assert.ok(metrics.titleRect, `${vp.name}: #inspector-title not visible`);
          assert.ok(metrics.clearRect, `${vp.name}: #inspector-close (Clear) not visible`);
          assert.ok(
            metrics.headerScrollW <= metrics.headerClientW + 1,
            `${vp.name}: inspector header overflow (${metrics.headerScrollW} > ${metrics.headerClientW})`,
          );
          assert.ok(
            Math.abs(metrics.titleRect.midY - metrics.clearRect.midY) <= 2,
            `${vp.name}: title and Clear button vertical centers misaligned (${metrics.titleRect.midY.toFixed(1)} vs ${metrics.clearRect.midY.toFixed(1)})`,
          );
          assert.ok(
            metrics.clearRect.right <= metrics.headerRect.right + 1,
            `${vp.name}: Clear button clipped on right`,
          );

          if (vp.drawer) {
            assert.ok(metrics.closeRect, `${vp.name}: #inspector-drawer-close (Close) not visible in drawer mode`);
            assert.ok(
              Math.abs(metrics.clearRect.height - metrics.closeRect.height) <= 1,
              `${vp.name}: Clear and Close heights differ (${metrics.clearRect.height.toFixed(1)} vs ${metrics.closeRect.height.toFixed(1)})`,
            );
            assert.ok(
              Math.abs(metrics.clearRect.midY - metrics.closeRect.midY) <= 2,
              `${vp.name}: Clear and Close vertical centers misaligned (${metrics.clearRect.midY.toFixed(1)} vs ${metrics.closeRect.midY.toFixed(1)})`,
            );
            assert.ok(
              metrics.closeRect.right <= metrics.headerRect.right + 1,
              `${vp.name}: Close button clipped on right`,
            );
            await cdp.evalJs(`document.getElementById("inspector-drawer-close")?.click()`);
            await cdp.waitFor(
              `!document.getElementById("right-inspector")?.classList.contains("drawer-open")`,
              { timeoutMs: 5000, label: `${vp.name}: inspector drawer closed` },
            );
          }
        }
      } finally {
        await cdp.send("Emulation.clearDeviceMetricsOverride").catch(() => {});
      }
    });

    // Test 11: WS-4.4.2 Adaptive Light/Dark/System theming & canvas parity
    await runTest("11. Adaptive Light/Dark/System theming & canvas parity (WS-4.4.2)", async () => {
      // Ensure clean default theme state before reload
      await cdp.evalJs(`localStorage.removeItem("knowgraph_theme_v1")`);
      await cdp.send("Page.reload");
      await cdp.waitFor(
        `document.querySelectorAll('#graph-selector option').length >= 2 && Boolean(document.getElementById('theme-toggle'))`,
        { timeoutMs: 15000, label: "app reloaded with default theme" },
      );

      const readThemeState = () =>
        cdp.evalJs(`(() => {
          const btn = document.getElementById("theme-toggle");
          const cs = getComputedStyle(document.documentElement);
          return {
            mode: btn?.dataset?.themeMode || null,
            dataTheme: document.documentElement.dataset.theme ?? null,
            stored: localStorage.getItem("knowgraph_theme_v1"),
            ariaLabel: btn?.getAttribute("aria-label") || "",
            title: btn?.getAttribute("title") || "",
            sysVis: !btn?.querySelector(".theme-icon-system")?.classList.contains("hidden"),
            lightVis: !btn?.querySelector(".theme-icon-light")?.classList.contains("hidden"),
            darkVis: !btn?.querySelector(".theme-icon-dark")?.classList.contains("hidden"),
            bg: cs.getPropertyValue("--bg").trim(),
            canvasBg: cs.getPropertyValue("--canvas-bg").trim(),
          };
        })()`);

      // 1. Default state: system
      const initial = await readThemeState();
      assert.equal(initial.mode, "system", "Default theme mode should be system");
      assert.equal(initial.dataTheme, null, "documentElement.dataset.theme should be unset in system mode");
      assert.equal(initial.stored, null, "knowgraph_theme_v1 should not be set in default system mode");
      assert.equal(initial.sysVis, true, "System icon should be visible by default");
      assert.equal(initial.lightVis, false, "Light icon should be hidden in system mode");
      assert.equal(initial.darkVis, false, "Dark icon should be hidden in system mode");
      assert.ok(initial.ariaLabel.includes("System"), `Expected System in aria-label, got: ${initial.ariaLabel}`);
      assert.ok(initial.title.includes("System"), `Expected System in title, got: ${initial.title}`);

      // 2. Click #theme-toggle -> light
      await cdp.evalJs(`document.getElementById("theme-toggle").click()`);
      const light = await readThemeState();
      assert.equal(light.mode, "light", "First click should switch to light");
      assert.equal(light.dataTheme, "light", "dataset.theme should be light");
      assert.equal(light.stored, "light", "localStorage should persist light");
      assert.equal(light.lightVis, true, "Light icon should be visible");
      assert.equal(light.sysVis, false, "System icon should be hidden in light mode");
      assert.equal(light.darkVis, false, "Dark icon should be hidden in light mode");
      assert.ok(light.ariaLabel.includes("Light"), `Expected Light in aria-label, got: ${light.ariaLabel}`);

      // 3. Reload and verify light theme persists
      await cdp.send("Page.reload");
      await cdp.waitFor(
        `document.querySelectorAll('#graph-selector option').length >= 2 && document.documentElement.dataset.theme === "light"`,
        { timeoutMs: 15000, label: "light theme persisted after reload" },
      );
      const afterReload = await readThemeState();
      assert.equal(afterReload.mode, "light", "Reloaded mode should remain light");
      assert.equal(afterReload.dataTheme, "light", "Reloaded dataset.theme should remain light");
      assert.equal(afterReload.stored, "light", "Reloaded localStorage should remain light");

      // 4. Click #theme-toggle -> dark
      await cdp.evalJs(`document.getElementById("theme-toggle").click()`);
      const dark = await readThemeState();
      assert.equal(dark.mode, "dark", "Second click should switch to dark");
      assert.equal(dark.dataTheme, "dark", "dataset.theme should be dark");
      assert.equal(dark.stored, "dark", "localStorage should persist dark");
      assert.equal(dark.darkVis, true, "Dark icon should be visible");
      assert.equal(dark.lightVis, false, "Light icon should be hidden in dark mode");
      assert.ok(dark.ariaLabel.includes("Dark"), `Expected Dark in aria-label, got: ${dark.ariaLabel}`);
      assert.notEqual(dark.bg, light.bg, "Computed --bg should differ between light and dark themes");
      assert.notEqual(dark.canvasBg, light.canvasBg, "Computed --canvas-bg should differ between light and dark themes");

      // 5. Live canvas theme updates in Cytoscape & WebGL without errors
      await cdp.evalJs(`(() => {
        const sel = document.getElementById("graph-selector");
        sel.value = "alpha_pipeline";
        sel.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
      await cdp.waitFor(
        `document.getElementById('nav-graph-workspace-btn')?.classList.contains('active') && document.getElementById('graph-mode-subgraph-btn')?.classList.contains('active') && Boolean(document.querySelector('#cy canvas'))`,
        { timeoutMs: 8000, label: "Subgraph canvas rendered for theme parity" },
      );
      await cdp.evalJs(`document.querySelector('#renderer-toggle button[data-renderer="webgl"]').click()`);
      await cdp.waitFor(
        `document.getElementById('renderer-status')?.textContent?.includes('WebGL') && Boolean(document.querySelector('#cy canvas.webgl-label-overlay'))`,
        { timeoutMs: 8000, label: "WebGL renderer active for theme parity" },
      );

      // Cycle dark -> system while WebGL is active
      await cdp.evalJs(`document.getElementById("theme-toggle").click()`); // -> system
      await cdp.evalJs(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);
      const backToSys = await readThemeState();
      assert.equal(backToSys.mode, "system", "Third click should cycle back to system");
      assert.equal(backToSys.dataTheme, null, "dataset.theme should be cleared in system mode");
      assert.equal(backToSys.stored, null, "localStorage should be cleared in system mode");
      assert.equal(backToSys.sysVis, true, "System icon should be visible after cycling back");

      await cdp.evalJs(`document.querySelector('#renderer-toggle button[data-renderer="auto"]').click()`);
    });

    // Test 12: WS-4.5 3-tab topbar & zero overflow across desktop, tablet, and phone
    await runTest("12. WS-4.5 3-tab topbar & zero overflow across viewports", async () => {
      const navInfo = await cdp.evalJs(`(() => {
        const btns = Array.from(document.querySelectorAll("#main-nav .nav-btn"));
        return {
          count: btns.length,
          views: btns.map((b) => b.dataset.view),
          labels: btns.map((b) => b.textContent.trim()),
        };
      })()`);
      assert.equal(navInfo.count, 3, `Expected exact 3 primary topbar tabs, got ${navInfo.count}`);
      assert.deepEqual(navInfo.views, ["graph-view", "data", "delta-studio"]);
      assert.deepEqual(navInfo.labels, ["Graph", "Data", "Delta Studio"]);

      const viewports = [
        { name: "desktop-1440", width: 1440, height: 900, dpr: 1, mobile: false },
        { name: "tablet-768", width: 768, height: 1024, dpr: 2, mobile: true },
        { name: "phone-390", width: 390, height: 844, dpr: 3, mobile: true },
      ];
      try {
        for (const vp of viewports) {
          await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: vp.width,
            height: vp.height,
            deviceScaleFactor: vp.dpr,
            mobile: vp.mobile,
          });
          await cdp.evalJs(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);
          const ov = await cdp.evalJs(`(() => {
            const doc = document.documentElement;
            const nav = document.getElementById("main-nav");
            const topbar = document.querySelector(".topbar");
            return {
              docScrollW: doc.scrollWidth,
              docClientW: doc.clientWidth,
              navScrollW: nav ? nav.scrollWidth : 0,
              navClientW: nav ? nav.clientWidth : 0,
              topbarScrollW: topbar ? topbar.scrollWidth : 0,
              topbarClientW: topbar ? topbar.clientWidth : 0,
            };
          })()`);
          assert.ok(
            ov.docScrollW <= ov.docClientW + 1,
            `${vp.name}: document horizontal overflow (${ov.docScrollW} > ${ov.docClientW})`,
          );
          assert.ok(
            ov.navScrollW <= ov.navClientW + 1,
            `${vp.name}: #main-nav horizontal overflow (${ov.navScrollW} > ${ov.navClientW})`,
          );
          assert.ok(
            ov.topbarScrollW <= ov.topbarClientW + 1,
            `${vp.name}: .topbar horizontal overflow (${ov.topbarScrollW} > ${ov.topbarClientW})`,
          );
        }
      } finally {
        await cdp.send("Emulation.clearDeviceMetricsOverride").catch(() => {});
      }
    });

    // Test 13: WS-4.5.0 Unified Graph Workspace (#canvas-mode-switcher, HUD non-overlap, persistence)
    await runTest("13. WS-4.5.0 Unified Graph Workspace, HUD non-overlap & persistence", async () => {
      await cdp.evalJs(`localStorage.removeItem("knowgraph_client_state_v1")`);
      await cdp.send("Page.navigate", { url: `${baseUrl}/?ws450=1` });
      await cdp.waitFor(
        `document.querySelectorAll('#graph-selector option').length >= 2 && document.getElementById('graph-mode-meta-btn')?.classList.contains('active')`,
        { timeoutMs: 15000, label: "fresh bootstrap on Meta-Graph" },
      );

      // Subgraph segment starts disabled without .has-subgraph
      const initSubgraph = await cdp.evalJs(`(() => {
        const btn = document.getElementById("graph-mode-subgraph-btn");
        return {
          disabled: Boolean(btn?.disabled),
          hasSubgraph: Boolean(btn?.classList.contains("has-subgraph")),
        };
      })()`);
      assert.equal(initSubgraph.disabled, true, "#graph-mode-subgraph-btn should start disabled");
      assert.equal(initSubgraph.hasSubgraph, false, "#graph-mode-subgraph-btn should not have .has-subgraph initially");

      // Keyboard ArrowRight / ArrowLeft on #canvas-mode-switcher (with subgraph disabled -> cycles meta <-> overview)
      await cdp.evalJs(`document.getElementById("graph-mode-meta-btn").focus()`);
      await cdp.dispatchKey({ key: "ArrowRight", code: "ArrowRight", keyCode: 39 });
      assert.equal(await cdp.evalJs(`document.activeElement?.id`), "graph-mode-overview-btn");
      await cdp.dispatchKey({ key: "ArrowLeft", code: "ArrowLeft", keyCode: 37 });
      assert.equal(await cdp.evalJs(`document.activeElement?.id`), "graph-mode-meta-btn");

      // Open a subgraph and verify #graph-mode-subgraph-btn enables with indicator
      await cdp.evalJs(`(() => {
        const sel = document.getElementById("graph-selector");
        sel.value = "alpha_pipeline";
        sel.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
      await cdp.waitFor(
        `!document.getElementById('graph-mode-subgraph-btn')?.disabled && document.getElementById('graph-mode-subgraph-btn')?.classList.contains('active') && document.getElementById('graph-mode-subgraph-btn')?.classList.contains('has-subgraph')`,
        { timeoutMs: 8000, label: "Subgraph segment enabled and active" },
      );

      // Keyboard ArrowRight / ArrowLeft now cycles all 3 modes
      await cdp.evalJs(`document.getElementById("graph-mode-meta-btn").focus()`);
      await cdp.dispatchKey({ key: "ArrowRight", code: "ArrowRight", keyCode: 39 });
      assert.equal(await cdp.evalJs(`document.activeElement?.id`), "graph-mode-overview-btn");
      await cdp.dispatchKey({ key: "ArrowRight", code: "ArrowRight", keyCode: 39 });
      assert.equal(await cdp.evalJs(`document.activeElement?.id`), "graph-mode-subgraph-btn");
      await cdp.dispatchKey({ key: "ArrowLeft", code: "ArrowLeft", keyCode: 37 });
      assert.equal(await cdp.evalJs(`document.activeElement?.id`), "graph-mode-overview-btn");

      // Zero bounding-box overlap between #canvas-mode-switcher, #canvas-tab-info, #canvas-truncation-hud, #canvas-hud
      await cdp.waitFor(`Boolean(document.querySelector('#cy canvas'))`, {
        timeoutMs: 8000,
        label: "Subgraph canvas ready before HUD overlap check",
      });
      await cdp.evalJs(`new Promise((r) => setTimeout(r, 150))`);
      const viewports = [
        { name: "desktop-1440", width: 1440, height: 900, dpr: 1, mobile: false },
        { name: "tablet-768", width: 768, height: 1024, dpr: 2, mobile: true },
        { name: "phone-390", width: 390, height: 844, dpr: 3, mobile: true },
      ];
      try {
        await cdp.evalJs(`(() => {
          const hud = document.getElementById("canvas-truncation-hud");
          const txt = document.getElementById("canvas-truncation-text");
          if (txt) txt.textContent = "Showing top 200 of 1,500 hubs";
          hud?.classList.remove("hidden");
        })()`);

        for (const vp of viewports) {
          await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: vp.width,
            height: vp.height,
            deviceScaleFactor: vp.dpr,
            mobile: vp.mobile,
          });
          await cdp.evalJs(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);
          const overlaps = await cdp.evalJs(`(() => {
            const ids = ["canvas-mode-switcher", "canvas-tab-info", "canvas-truncation-hud", "canvas-hud"];
            const rects = [];
            for (const id of ids) {
              const el = document.getElementById(id);
              if (!el || el.classList.contains("hidden")) continue;
              const cs = getComputedStyle(el);
              if (cs.display === "none" || cs.visibility === "hidden") continue;
              const r = el.getBoundingClientRect();
              if (r.width <= 0 || r.height <= 0) continue;
              rects.push({ id, left: r.left, right: r.right, top: r.top, bottom: r.bottom });
            }
            const collisions = [];
            for (let i = 0; i < rects.length; i++) {
              for (let j = i + 1; j < rects.length; j++) {
                const a = rects[i];
                const b = rects[j];
                const overlapX = Math.min(a.right, b.right) - Math.max(a.left, b.left);
                const overlapY = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
                if (overlapX > 1 && overlapY > 1) {
                  collisions.push({ a: a.id, b: b.id, overlapX: Math.round(overlapX), overlapY: Math.round(overlapY) });
                }
              }
            }
            return { checked: rects.map((r) => r.id), collisions };
          })()`);
          assert.ok(
            overlaps.checked.includes("canvas-mode-switcher") && overlaps.checked.includes("canvas-truncation-hud"),
            `${vp.name}: expected canvas-mode-switcher and canvas-truncation-hud to be visible (checked=${JSON.stringify(overlaps.checked)})`,
          );
          assert.deepEqual(
            overlaps.collisions,
            [],
            `${vp.name}: HUD bounding-box overlap detected: ${JSON.stringify(overlaps.collisions)}`,
          );
        }
      } finally {
        await cdp.evalJs(`document.getElementById("canvas-truncation-hud")?.classList.add("hidden")`).catch(() => {});
        await cdp.send("Emulation.clearDeviceMetricsOverride").catch(() => {});
      }

      // Switch to Big Image -> switch away to Data -> switch back to Graph -> restores Big Image
      await cdp.evalJs(`document.getElementById("graph-mode-overview-btn").click()`);
      await cdp.waitFor(`document.getElementById('graph-mode-overview-btn')?.classList.contains('active')`, {
        timeoutMs: 5000,
        label: "Big Image active",
      });
      await cdp.evalJs(`document.getElementById("nav-data-btn").click()`);
      await cdp.waitFor(`document.getElementById('nav-data-btn')?.classList.contains('active')`, {
        timeoutMs: 5000,
        label: "Switched away to Data",
      });
      await cdp.evalJs(`document.getElementById("nav-graph-workspace-btn").click()`);
      await cdp.waitFor(
        `document.getElementById('nav-graph-workspace-btn')?.classList.contains('active') && document.getElementById('graph-mode-overview-btn')?.classList.contains('active')`,
        { timeoutMs: 5000, label: "Returned to Graph restoring Big Image" },
      );

      // Reload without hash -> persists graphMode ("overview")
      await cdp.evalJs(`window.history.replaceState(null, "", "/")`);
      await cdp.send("Page.reload");
      await cdp.waitFor(
        `document.querySelectorAll('#graph-selector option').length >= 2 && document.getElementById('nav-graph-workspace-btn')?.classList.contains('active') && document.getElementById('graph-mode-overview-btn')?.classList.contains('active')`,
        { timeoutMs: 15000, label: "graphMode persisted across reload" },
      );

      // #brand-home jumps directly to Meta-Graph
      await cdp.evalJs(`document.getElementById("brand-home").click()`);
      await cdp.waitFor(
        `document.getElementById('nav-graph-workspace-btn')?.classList.contains('active') && document.getElementById('graph-mode-meta-btn')?.classList.contains('active')`,
        { timeoutMs: 5000, label: "#brand-home jumped to Meta-Graph" },
      );
    });

    // Test 14: WS-4.5.1 Unified Data Workspace (#nav-data-btn + #data-subtab-bar)
    await runTest("14. WS-4.5.1 Unified Data Workspace, badges, virtualized table & persistence", async () => {
      const srvAudit = await fetch(`${baseUrl}/api/v1/audit?mode=folded`).then((r) => r.json());
      const expectedAuditIssues = Number(srvAudit.fail_count ?? 0) + Number(srvAudit.warn_count ?? 0);

      await cdp.evalJs(`document.getElementById("nav-data-btn").click()`);
      await cdp.waitFor(
        `!document.getElementById('data-subtab-bar')?.classList.contains('hidden') && document.getElementById('data-subtab-table-btn')?.classList.contains('active') && Boolean(document.querySelector('#tbl-host table thead'))`,
        { timeoutMs: 8000, label: "Data workspace opened on Table sub-tab" },
      );

      // Wait for live badges to populate
      await cdp.waitFor(
        `!document.getElementById('data-subtab-table-badge')?.classList.contains('hidden') && !document.getElementById('data-subtab-audit-badge')?.classList.contains('hidden')`,
        { timeoutMs: 8000, label: "Table and Audit sub-tab badges populated" },
      );

      const dataMetrics = await cdp.evalJs(`(() => {
        const bar = document.getElementById("data-subtab-bar");
        const secondary = document.getElementById("secondary-view");
        const thead = document.querySelector("#tbl-host table thead");
        const tblBadge = document.getElementById("data-subtab-table-badge")?.textContent?.trim() || "";
        const auditBadge = document.getElementById("data-subtab-audit-badge")?.textContent?.trim() || "";
        const barRect = bar.getBoundingClientRect();
        const theadRect = thead.getBoundingClientRect();
        const secCs = getComputedStyle(secondary);
        return {
          barBottom: barRect.bottom,
          theadTop: theadRect.top,
          secondaryOverflowY: secCs.overflowY,
          tblBadgeNum: Number(tblBadge.replace(/,/g, "")),
          auditBadgeNum: Number(auditBadge.replace(/,/g, "")),
        };
      })()`);

      assert.ok(
        dataMetrics.theadTop >= dataMetrics.barBottom - 1,
        `Table header clipped by #data-subtab-bar (theadTop=${dataMetrics.theadTop} < barBottom=${dataMetrics.barBottom})`,
      );
      assert.equal(
        dataMetrics.secondaryOverflowY,
        "hidden",
        `Expected .secondary-view overflowY=hidden in table mode to prevent double scrollbars, got ${dataMetrics.secondaryOverflowY}`,
      );
      assert.ok(dataMetrics.tblBadgeNum > 0, `Expected Table badge > 0, got ${dataMetrics.tblBadgeNum}`);
      assert.equal(
        dataMetrics.auditBadgeNum,
        expectedAuditIssues,
        `Expected Audit badge=${expectedAuditIssues}, got ${dataMetrics.auditBadgeNum}`,
      );

      // Keyboard nav on #data-subtab-bar
      await cdp.evalJs(`document.getElementById("data-subtab-table-btn").focus()`);
      await cdp.dispatchKey({ key: "ArrowRight", code: "ArrowRight", keyCode: 39 });
      assert.equal(await cdp.evalJs(`document.activeElement?.id`), "data-subtab-audit-btn");
      await cdp.dispatchKey({ key: "ArrowRight", code: "ArrowRight", keyCode: 39 });
      assert.equal(await cdp.evalJs(`document.activeElement?.id`), "data-subtab-schema-btn");
      await cdp.dispatchKey({ key: "ArrowLeft", code: "ArrowLeft", keyCode: 37 });
      assert.equal(await cdp.evalJs(`document.activeElement?.id`), "data-subtab-audit-btn");

      // Click Audit then Schema
      await cdp.evalJs(`document.getElementById("data-subtab-audit-btn").click()`);
      await cdp.waitFor(
        `document.getElementById('data-subtab-audit-btn')?.classList.contains('active') && Boolean(document.querySelector('.tab-info-details[data-tab-info="audit"]'))`,
        { timeoutMs: 5000, label: "Audit sub-tab rendered" },
      );
      await cdp.evalJs(`document.getElementById("data-subtab-schema-btn").click()`);
      await cdp.waitFor(
        `document.getElementById('data-subtab-schema-btn')?.classList.contains('active') && Boolean(document.querySelector('.tab-info-details[data-tab-info="schema"]'))`,
        { timeoutMs: 5000, label: "Schema sub-tab rendered" },
      );

      // Switch away to Graph and back to Data -> restores Schema
      await cdp.evalJs(`document.getElementById("nav-graph-workspace-btn").click()`);
      await cdp.waitFor(`document.getElementById('data-subtab-bar')?.classList.contains('hidden')`, {
        timeoutMs: 5000,
        label: "Data sub-tab bar hidden in Graph workspace",
      });
      await cdp.evalJs(`document.getElementById("nav-data-btn").click()`);
      await cdp.waitFor(
        `document.getElementById('nav-data-btn')?.classList.contains('active') && document.getElementById('data-subtab-schema-btn')?.classList.contains('active')`,
        { timeoutMs: 5000, label: "Returning to Data restores Schema sub-tab" },
      );

      // Reload without hash -> persists dataSubtab ("schema")
      await cdp.evalJs(`window.history.replaceState(null, "", "/")`);
      await cdp.send("Page.reload");
      await cdp.waitFor(
        `document.querySelectorAll('#graph-selector option').length >= 2 && document.getElementById('nav-data-btn')?.classList.contains('active') && document.getElementById('data-subtab-schema-btn')?.classList.contains('active')`,
        { timeoutMs: 15000, label: "dataSubtab persisted across reload" },
      );
    });

    // Test 15: WS-4.5.2 Delta Studio + Archive Consolidation & Legacy #view=* Hash Aliases
    await runTest("15. WS-4.5.2 Delta Studio Archive consolidation & legacy #view=* aliases", async () => {
      await cdp.evalJs(`document.querySelector('#main-nav .nav-btn[data-view="delta-studio"]').click()`);
      await cdp.waitFor(
        `Boolean(document.getElementById('ds-subtab-bar') && document.getElementById('ds-tab-draft') && document.getElementById('ds-tab-archive'))`,
        { timeoutMs: 5000, label: "Delta Studio sub-tab bar rendered" },
      );

      // Archive panel starts hidden and empty (lazy load)
      const beforeArchive = await cdp.evalJs(`({
        draftActive: document.getElementById("ds-tab-draft")?.classList.contains("active"),
        archiveHidden: Boolean(document.getElementById("ds-panel-archive")?.hidden),
        archiveChildren: document.getElementById("ds-panel-archive")?.childElementCount ?? -1,
      })`);
      assert.equal(beforeArchive.draftActive, true, "Draft tab should be active by default");
      assert.equal(beforeArchive.archiveHidden, true, "Archive panel should be hidden initially");
      assert.equal(beforeArchive.archiveChildren, 0, "Archive panel should load lazily (empty before activation)");

      // Edit unsaved draft op and add a second op
      await cdp.evalJs(`(() => {
        const ta = document.querySelector(".ds-op-json");
        ta.value = JSON.stringify({
          op: "update_node",
          target_id: "method:hurdle_model",
          reason: "WS452_UNSAVED_DRAFT_MARKER",
          source: "user:e2e",
          data: { properties: { preserved: true } }
        }, null, 2);
        ta.dispatchEvent(new Event("input", { bubbles: true }));
        document.getElementById("ds-add-op-btn")?.click();
      })()`);

      const opCountBefore = await cdp.evalJs(`document.querySelectorAll(".ds-op-json").length`);
      assert.equal(opCountBefore, 2, "Expected 2 draft op editors before switching to Archive");

      // Switch to Archive sub-tab -> lazily loads archive entries
      await cdp.evalJs(`document.getElementById("ds-tab-archive").click()`);
      await cdp.waitFor(
        `!document.getElementById('ds-panel-archive')?.hidden && document.getElementById('ds-panel-archive')?.textContent?.includes('alpha_pipeline__archived_20261226T120000Z.jsonl')`,
        { timeoutMs: 8000, label: "Archive sub-tab lazily loaded archive entries" },
      );
      assert.equal(
        await cdp.evalJs(`Boolean(document.getElementById("ds-panel-draft")?.hidden)`),
        true,
        "Draft panel should be hidden while Archive is active",
      );

      // Switch back to Draft -> unsaved draft ops preserved intact
      await cdp.evalJs(`document.getElementById("ds-tab-draft").click()`);
      await cdp.waitFor(`!document.getElementById('ds-panel-draft')?.hidden`, {
        timeoutMs: 5000,
        label: "Draft panel restored",
      });
      const preserved = await cdp.evalJs(`(() => {
        const tas = Array.from(document.querySelectorAll(".ds-op-json"));
        return {
          count: tas.length,
          firstValue: tas[0]?.value || "",
        };
      })()`);
      assert.equal(preserved.count, 2, "Draft op count should be preserved across Archive toggle");
      assert.ok(
        preserved.firstValue.includes("WS452_UNSAVED_DRAFT_MARKER"),
        "Unsaved draft op text should be preserved across Archive toggle",
      );

      // Verify all legacy #view=* hash aliases (plus #/archive)
      const aliasCases = [
        {
          hash: "#view=meta",
          check: `document.getElementById('nav-graph-workspace-btn')?.classList.contains('active') && document.getElementById('graph-mode-meta-btn')?.classList.contains('active')`,
        },
        {
          hash: "#view=overview",
          check: `document.getElementById('nav-graph-workspace-btn')?.classList.contains('active') && document.getElementById('graph-mode-overview-btn')?.classList.contains('active')`,
        },
        {
          hash: "#view=graph&slug=alpha_pipeline",
          check: `document.getElementById('nav-graph-workspace-btn')?.classList.contains('active') && document.getElementById('graph-mode-subgraph-btn')?.classList.contains('active')`,
        },
        {
          hash: "#view=table",
          check: `document.getElementById('nav-data-btn')?.classList.contains('active') && document.getElementById('data-subtab-table-btn')?.classList.contains('active')`,
        },
        {
          hash: "#view=audit",
          check: `document.getElementById('nav-data-btn')?.classList.contains('active') && document.getElementById('data-subtab-audit-btn')?.classList.contains('active')`,
        },
        {
          hash: "#view=schema",
          check: `document.getElementById('nav-data-btn')?.classList.contains('active') && document.getElementById('data-subtab-schema-btn')?.classList.contains('active')`,
        },
        {
          hash: "#view=archive",
          check: `document.querySelector('#main-nav .nav-btn[data-view="delta-studio"]')?.classList.contains('active') && document.getElementById('ds-tab-archive')?.classList.contains('active') && !document.getElementById('ds-panel-archive')?.hidden`,
        },
        {
          hash: "#/archive",
          check: `document.querySelector('#main-nav .nav-btn[data-view="delta-studio"]')?.classList.contains('active') && document.getElementById('ds-tab-archive')?.classList.contains('active') && !document.getElementById('ds-panel-archive')?.hidden`,
        },
      ];

      for (let i = 0; i < aliasCases.length; i++) {
        const { hash, check } = aliasCases[i];
        await cdp.send("Page.navigate", { url: `${baseUrl}/?alias=${i}${hash}` });
        await cdp.waitFor(
          `document.querySelectorAll('#graph-selector option').length >= 2 && (${check})`,
          { timeoutMs: 12000, label: `Legacy hash alias ${hash}` },
        );
      }
    });

    // Test 16: WS-4.5.3 Segmented Tab Visual Polish & Dynamic Rolling Selection Indicator
    await runTest("16. WS-4.5.3 Segmented Tab Polish & Dynamic Rolling Selection Indicator", async () => {
      const waitForIndicatorAligned = async (containerId, label) => {
        await cdp.waitFor(
          `(() => {
            const c = document.getElementById(${JSON.stringify(containerId)});
            if (!c || c.hidden || c.classList.contains("hidden")) return false;
            const ind = c.querySelector(":scope > .tab-roll-indicator");
            const active = c.querySelector('[role="tab"][aria-selected="true"]');
            if (!ind || !active) return false;
            const cs = getComputedStyle(ind);
            if (parseFloat(cs.opacity) < 0.95) return false;
            const ir = ind.getBoundingClientRect();
            const ar = active.getBoundingClientRect();
            if (ar.width <= 0 || ar.height <= 0) return false;
            return (
              Math.abs(ir.left - ar.left) <= 1.5 &&
              Math.abs(ir.top - ar.top) <= 1.5 &&
              Math.abs(ir.width - ar.width) <= 1.5 &&
              Math.abs(ir.height - ar.height) <= 1.5
            );
          })()`,
          { timeoutMs: 5000, label },
        );
      };

      const viewports = [
        { name: "desktop-1440x900", width: 1440, height: 900, mobile: false },
        { name: "tablet-768x1024", width: 768, height: 1024, mobile: true },
        { name: "phone-390x844", width: 390, height: 844, mobile: true },
      ];
      const themes = ["dark", "light"];

      try {
        await cdp.send("Page.navigate", { url: `${baseUrl}/#view=meta` });
        await cdp.waitFor(
          `document.querySelectorAll('#graph-selector option').length >= 2 && document.getElementById('graph-mode-meta-btn')?.classList.contains('active')`,
          { timeoutMs: 12000, label: "Meta-Graph ready for WS-4.5.3" },
        );

        for (const theme of themes) {
          await cdp.evalJs(`document.documentElement.setAttribute("data-theme", ${JSON.stringify(theme)})`);

          for (const vp of viewports) {
            await cdp.send("Emulation.setDeviceMetricsOverride", {
              width: vp.width,
              height: vp.height,
              deviceScaleFactor: vp.mobile ? 2 : 1,
              mobile: vp.mobile,
            });
            await new Promise((r) => setTimeout(r, 80));

            // 1) Graph workspace: #main-nav + #canvas-mode-switcher
            await cdp.evalJs(`document.getElementById("nav-graph-workspace-btn").click()`);
            await cdp.evalJs(`document.getElementById("graph-mode-meta-btn").click()`);
            await waitForIndicatorAligned("main-nav", `${theme}/${vp.name} #main-nav Graph`);
            await waitForIndicatorAligned("canvas-mode-switcher", `${theme}/${vp.name} #canvas-mode-switcher Meta`);

            // Check border-radius & zero ::after underline on #canvas-mode-switcher + #main-nav
            const graphStyleCheck = await cdp.evalJs(`(() => {
              const switcher = document.getElementById("canvas-mode-switcher");
              const modeBtn = document.getElementById("graph-mode-meta-btn");
              const navBtn = document.getElementById("nav-graph-workspace-btn");
              const ind = switcher?.querySelector(":scope > .tab-roll-indicator");
              return {
                switcherRadius: switcher ? getComputedStyle(switcher).borderRadius : null,
                modeBtnRadius: modeBtn ? getComputedStyle(modeBtn).borderRadius : null,
                modeBtnAfter: modeBtn ? getComputedStyle(modeBtn, "::after").content : null,
                navBtnRadius: navBtn ? getComputedStyle(navBtn).borderRadius : null,
                indRadius: ind ? getComputedStyle(ind).borderRadius : null,
              };
            })()`);
            assert.equal(
              graphStyleCheck.switcherRadius,
              "8px",
              `${theme}/${vp.name}: .canvas-mode-switcher border-radius must be 8px (got ${graphStyleCheck.switcherRadius})`,
            );
            assert.equal(
              graphStyleCheck.modeBtnRadius,
              "6px",
              `${theme}/${vp.name}: .canvas-mode-btn border-radius must be 6px (got ${graphStyleCheck.modeBtnRadius})`,
            );
            assert.equal(
              graphStyleCheck.modeBtnAfter,
              "none",
              `${theme}/${vp.name}: active .canvas-mode-btn must have zero ::after underline (got ${graphStyleCheck.modeBtnAfter})`,
            );
            assert.equal(
              graphStyleCheck.navBtnRadius,
              "6px",
              `${theme}/${vp.name}: .nav-btn border-radius must be 6px (got ${graphStyleCheck.navBtnRadius})`,
            );
            assert.equal(
              graphStyleCheck.indRadius,
              "6px",
              `${theme}/${vp.name}: .tab-roll-indicator border-radius must be 6px (got ${graphStyleCheck.indRadius})`,
            );

            // Switch canvas mode: Meta-Graph -> Big Image
            await cdp.evalJs(`document.getElementById("graph-mode-overview-btn").click()`);
            await waitForIndicatorAligned("canvas-mode-switcher", `${theme}/${vp.name} #canvas-mode-switcher Big Image`);

            // 2) Data workspace: #main-nav -> Data, #data-subtab-bar Table -> Audit -> Schema
            await cdp.evalJs(`document.getElementById("nav-data-btn").click()`);
            await cdp.waitFor(`!document.getElementById("data-subtab-bar")?.hidden`, {
              timeoutMs: 5000,
              label: `${theme}/${vp.name} data subtab bar visible`,
            });
            await waitForIndicatorAligned("main-nav", `${theme}/${vp.name} #main-nav Data`);
            await cdp.evalJs(`document.getElementById("data-subtab-table-btn").click()`);
            await waitForIndicatorAligned("data-subtab-bar", `${theme}/${vp.name} #data-subtab-bar Table`);

            const dataStyleCheck = await cdp.evalJs(`(() => {
              const activeBtn = document.getElementById("data-subtab-table-btn");
              const inactiveBtn = document.getElementById("data-subtab-schema-btn");
              return {
                radius: activeBtn ? getComputedStyle(activeBtn).borderRadius : null,
                after: activeBtn ? getComputedStyle(activeBtn, "::after").content : null,
                activeWeight: activeBtn ? getComputedStyle(activeBtn).fontWeight : null,
                inactiveWeight: inactiveBtn ? getComputedStyle(inactiveBtn).fontWeight : null,
              };
            })()`);
            assert.equal(
              dataStyleCheck.radius,
              "6px",
              `${theme}/${vp.name}: .workspace-subtab-btn border-radius must be 6px (got ${dataStyleCheck.radius})`,
            );
            assert.equal(
              dataStyleCheck.after,
              "none",
              `${theme}/${vp.name}: active .workspace-subtab-btn must have zero ::after underline (got ${dataStyleCheck.after})`,
            );
            assert.equal(
              dataStyleCheck.activeWeight,
              "500",
              `${theme}/${vp.name}: active .workspace-subtab-btn font-weight must stay 500 (got ${dataStyleCheck.activeWeight})`,
            );
            assert.equal(
              dataStyleCheck.inactiveWeight,
              "500",
              `${theme}/${vp.name}: inactive .workspace-subtab-btn font-weight must be 500 (got ${dataStyleCheck.inactiveWeight})`,
            );

            await cdp.evalJs(`document.getElementById("data-subtab-audit-btn").click()`);
            await waitForIndicatorAligned("data-subtab-bar", `${theme}/${vp.name} #data-subtab-bar Audit`);
            await cdp.evalJs(`document.getElementById("data-subtab-schema-btn").click()`);
            await waitForIndicatorAligned("data-subtab-bar", `${theme}/${vp.name} #data-subtab-bar Schema`);

            // 3) Delta Studio workspace: #main-nav -> Delta Studio, #ds-subtab-bar Draft -> Archive
            await cdp.evalJs(`document.querySelector('#main-nav .nav-btn[data-view="delta-studio"]').click()`);
            await cdp.waitFor(
              `Boolean(document.getElementById("ds-subtab-bar") && document.getElementById("ds-tab-draft") && document.getElementById("ds-tab-archive"))`,
              { timeoutMs: 6000, label: `${theme}/${vp.name} Delta Studio subtabs mounted` },
            );
            await waitForIndicatorAligned("main-nav", `${theme}/${vp.name} #main-nav Delta Studio`);
            await cdp.evalJs(`document.getElementById("ds-tab-draft").click()`);
            await waitForIndicatorAligned("ds-subtab-bar", `${theme}/${vp.name} #ds-subtab-bar Draft`);

            const dsAfter = await cdp.evalJs(
              `getComputedStyle(document.getElementById("ds-tab-draft"), "::after").content`,
            );
            assert.equal(
              dsAfter,
              "none",
              `${theme}/${vp.name}: active #ds-tab-draft must have zero ::after underline (got ${dsAfter})`,
            );

            await cdp.evalJs(`document.getElementById("ds-tab-archive").click()`);
            await waitForIndicatorAligned("ds-subtab-bar", `${theme}/${vp.name} #ds-subtab-bar Archive`);
          }
        }
      } finally {
        await cdp.evalJs(`document.documentElement.removeAttribute("data-theme")`);
        await cdp.send("Emulation.clearDeviceMetricsOverride");
      }
    });

    // Test 17: Canvas background click/tap unselects & clears dimmed ego highlight to restore full subgraph
    await runTest("17. Canvas background tap/click unselects node & restores full subgraph", async () => {
      await cdp.send("Page.navigate", { url: `${baseUrl}/#view=graph&slug=alpha_pipeline` });
      await cdp.waitFor(
        `Boolean(document.querySelector('#cy canvas')) && document.getElementById('graph-mode-subgraph-btn')?.classList.contains('active')`,
        { timeoutMs: 12000, label: "Subgraph ready for background tap test" },
      );

      // Select & highlight a single node via dbltap on the first node in Cytoscape
      const before = await cdp.evalJs(`(async () => {
        const mod = await import("/static/js/canvas.js");
        const cy = mod.getCy();
        if (!cy || cy.nodes().length < 2) return null;
        const first = cy.nodes().first();
        first.select();
        first.emit("dbltap");
        return { nodeId: first.id(), totalNodes: cy.nodes().length };
      })()`);
      assert.ok(before && before.totalNodes >= 2, "Expected at least 2 nodes in alpha_pipeline subgraph");

      // Wait for dbltap /ego expansion to apply .highlighted (and/or .dimmed)
      await cdp.waitFor(
        `(async () => {
          const mod = await import("/static/js/canvas.js");
          const cy = mod.getCy();
          return Boolean(cy && cy.elements(".highlighted").length > 0);
        })()`,
        { timeoutMs: 6000, label: "Node dbltap applied ego highlight" },
      );

      // Tap empty canvas background (outside any node or edge)
      const after = await cdp.evalJs(`(async () => {
        const mod = await import("/static/js/canvas.js");
        const cy = mod.getCy();
        cy.emit({ type: "tap", target: cy });
        return {
          dimmed: cy.elements(".dimmed").length,
          highlighted: cy.elements(".highlighted").length,
          pathHl: cy.elements(".path-hl").length,
          selected: cy.elements(":selected").length,
          chipHidden: document.getElementById("canvas-selection-chip")?.classList.contains("hidden"),
        };
      })()`);
      assert.equal(after.dimmed, 0, "Background tap should clear all .dimmed elements");
      assert.equal(after.highlighted, 0, "Background tap should clear all .highlighted elements");
      assert.equal(after.pathHl, 0, "Background tap should clear all .path-hl elements");
      assert.equal(after.selected, 0, "Background tap should unselect all elements");
      assert.equal(after.chipHidden, true, "Background tap should hide selection chip");
    });

    const passed = results.filter((r) => r.status === "PASS").length;
    const skipped = results.filter((r) => r.status === "SKIP").length;
    const failed = results.filter((r) => r.status === "FAIL").length;
    const elapsed = ((Date.now() - startedAt) / 1000).toFixed(2);
    console.log(`\nE2E Summary: ${passed} passed, ${skipped} skipped, ${failed} failed in ${elapsed}s`);

    if (failed > 0) {
      process.exitCode = 1;
    }
  } finally {
    if (cdp) cdp.close();
    if (chromeProc && !chromeProc.killed) {
      chromeProc.kill("SIGTERM");
      await new Promise((r) => setTimeout(r, 150));
      if (!chromeProc.killed) chromeProc.kill("SIGKILL");
    }
    if (serverProc && !serverProc.killed) {
      serverProc.kill("SIGTERM");
      await new Promise((r) => setTimeout(r, 150));
      if (!serverProc.killed) serverProc.kill("SIGKILL");
    }
    try {
      fs.rmSync(tmpProfile, { recursive: true, force: true });
    } catch {
      // ignore cleanup failures
    }
  }
}

runSuite().catch((err) => {
  console.error("E2E harness error:", err);
  process.exit(1);
});
