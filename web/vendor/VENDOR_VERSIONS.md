# Vendored Frontend Dependencies

All browser dependencies are vendored locally under `web/vendor/` to guarantee zero runtime CDN dependencies, pin exact versions, and satisfy strict Content Security Policy (CSP) rules (`script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'`).

## Active Vendored Artifacts (v5.0.0)

| File | Package | Version | License | Size (bytes) | Source | SHA-384 Integrity |
| :--- | :--- | :--- | :--- | ---: | :--- | :--- |
| `knowgraph_core.js` | `knowgraph-core` (`wasm-bindgen 0.2.131`) | `5.0.0` | MIT | 26800 | local build (`rust/knowgraph-core`, `--no-default-features --features wasm`) | `sha384-OnZ5J69ha1ZN4xzUbQoIivYxxPjrDe0hW5fB8fycQT2SfoF2b8Luxs0yLZczqduC` |
| `knowgraph_core_bg.wasm` | `knowgraph-core` (`wasm-bindgen 0.2.131`) | `5.0.0` | MIT | 1480172 | local build (`rust/knowgraph-core`, `--no-default-features --features wasm`, ~281 KiB gzipped) | `sha384-c8MA/n5qZce/BSfI9AgJBGhZmeZZbwiLRgj0fHi+Dd9sy+Xi/rcH1kx6xbl++tyh` |

## Loading Architecture

- `knowgraph_core.js` and `knowgraph_core_bg.wasm` are loaded strictly inside the same-origin ES module Web Worker (`web/js/graph_worker.js`) via `import.meta.url` when the user opens a Browser Local Mode source (folder, ZIP, JSONL/JSON upload, or GitHub repository).
- Server mode renders directly from zero-copy `KGB1` binary payloads without loading the WASM bundle.

## Removed in v5.0.0

All third-party Cytoscape bundles (`cytoscape.min.js`, `layout-base.js`, `cose-base.js`, `cytoscape-fcose.js`, `dagre.min.js`, `cytoscape-dagre.js`) were removed and replaced by the built-in zero-dependency GPU-instanced WebGL2 SDF renderer (`web/js/renderer_webgl2.js`) with HiDPI Canvas2D fallback (`web/js/renderer_2d.js`).
