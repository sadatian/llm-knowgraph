# Vendored Frontend Dependencies

All third-party browser libraries are vendored locally under `web/vendor/` to eliminate runtime CDN dependencies (`unpkg.com`), pin exact versions, and support strict Content Security Policy (CSP) rules.

- **Eagerly loaded** in `web/index.html`: `cytoscape.min.js`
- **Lazy-loaded on demand** in `web/js/canvas.js` when the user clicks **Dynamic fCoSE** or **Dynamic Dagre**:
  - `fcose`: `layout-base.js` → `cose-base.js` → `cytoscape-fcose.js`
  - `dagre`: `dagre.min.js` → `cytoscape-dagre.js`

| File | Package | Version | License | Size (bytes) | Source URL | SHA-384 Integrity |
| :--- | :--- | :--- | :--- | ---: | :--- | :--- |
| `cytoscape.min.js` | `cytoscape` | `3.30.2` | MIT | 373304 | https://unpkg.com/cytoscape@3.30.2/dist/cytoscape.min.js | `sha384-IWROdLKRsN1UuJywMlWl7/blXQ8GEooN2n7dzTxfEPd7ybYIKCUJ2Ol/1Gpf3YV4` |
| `layout-base.js` | `layout-base` | `2.0.1` | MIT | 147958 | https://unpkg.com/layout-base@2.0.1/layout-base.js | `sha384-5E2lB9AIGE6LRCnOOSTnZRlYZFZ01iMeN2fw97Z1r4Z/kXALxKw2AC+ZzQqoeDsG` |
| `cose-base.js` | `cose-base` | `2.2.0` | MIT | 118906 | https://unpkg.com/cose-base@2.2.0/cose-base.js | `sha384-RswRBkrMsPUYpJLbZ1CVA08zbNzAkykE2oGJTujBwfjWNdfxv2WVjLJNqv1LhAOp` |
| `cytoscape-fcose.js` | `cytoscape-fcose` | `2.2.0` | MIT | 57239 | https://unpkg.com/cytoscape-fcose@2.2.0/cytoscape-fcose.js | `sha384-uk5Wbjq1+KqUdHO30w7N7GrEGdzBhaJeW9o/ANF6v9+yx3M/cBmoX51C000JNCUf` |
| `dagre.min.js` | `dagre` | `0.8.5` | MIT | 283803 | https://unpkg.com/dagre@0.8.5/dist/dagre.min.js | `sha384-2IH3T69EIKYC4c+RXZifZRvaH5SRUdacJW7j6HtE5rQbvLhKKdawxq6vpIzJ7j9M` |
| `cytoscape-dagre.js` | `cytoscape-dagre` | `2.5.0` | MIT | 12665 | https://unpkg.com/cytoscape-dagre@2.5.0/cytoscape-dagre.js | `sha384-u69h9ebXeSjlg6q/rb1zKTRAGu/h8deCl0409xpS/QJctMKnc4M9Fzkm01VOQdeF` |
| `knowgraph_core.js` | `knowgraph-core` (`wasm-bindgen 0.2.131`) | `4.0.0` | MIT | 14831 | local build (`rust/knowgraph-core`, `--features wasm`) | `sha384-h/kSBgBWHVLOhiPs8jp6ebsJfrm8ME0x/71iLz4j74+/orEjacxQc0QHBJKY4BtU` |
| `knowgraph_core_bg.wasm` | `knowgraph-core` (`wasm-bindgen 0.2.131`) | `4.0.0` | MIT | 914686 | local build (`rust/knowgraph-core`, `--features wasm`) | `sha384-ILE8WGSuqK/SDQnOxVyu/+jsTHI/iNtWuEFL1BxEuwXyc+DBzLDXKSAfh7p4BLqa` |

## Auto-Registration Verification

- `cytoscape-fcose.js` (line 1497): auto-registers `fcose` on global `window.cytoscape` when `typeof cytoscape !== 'undefined'`.
- `cytoscape-dagre.js` (line 113): auto-registers `dagre` on global `window.cytoscape` when `typeof cytoscape !== 'undefined'`.
- Both also export globals (`window.cytoscapeFcose`, `window.cytoscapeDagre`) for explicit registration fallback via `window.cytoscape.use(...)`.
- `knowgraph_core.js` + `knowgraph_core_bg.wasm`: lazy-loaded via `import.meta.url` inside `web/js/local_fs_adapter.js` (zero CDN; requires `script-src 'self' 'wasm-unsafe-eval'`).
