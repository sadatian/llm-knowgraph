# knowgraph-app

[![Python 3.12+](https://img.shields.io/badge/python-3.12%2B-3776ab.svg)](https://www.python.org/downloads/)
[![Schema v1.1.1](https://img.shields.io/badge/schema-v1.1.1-0ea5e9.svg)](#expected-data-store-layout)
[![FastAPI](https://img.shields.io/badge/FastAPI-0.115%2B-009688.svg)](https://fastapi.tiangolo.com/)
[![Mode: Read-Only](https://img.shields.io/badge/mode-read--only-22c55e.svg)](#design-principles--non-goals)
[![License: MIT](https://img.shields.io/badge/license-MIT-yellow.svg)](#license)

A strictly **read-only**, high-performance Ahead-of-Time (AOT) explorer, hygiene auditor, and **Delta Draft Studio** for schema `v1.1.1` JSONL Labeled Property Graphs (`knowledge-graphs/`).

> **Zero-Mutation Guarantee:** `knowgraph-app` never writes to or modifies your `knowledge-graphs/` store. All compiled projections, SQLite indexes, and FTS5 tables live inside a disposable, gitignored `.knowgraph_cache/` directory updated atomically via `os.replace`.

---

## Table of Contents

- [Key Features](#key-features)
- [Architecture & Performance](#architecture--performance)
- [Expected Data Store Layout](#expected-data-store-layout)
- [Quickstart](#quickstart)
  - [Local Installation (Linux / macOS / WSL2)](#local-installation-linux--macos--wsl2)
  - [Windows 11 (PowerShell / Batch)](#windows-11-powershell--batch)
  - [Docker & Docker Compose](#docker--docker-compose)
- [Google Drive Setup (`--backend gdrive`)](#google-drive-setup---backend-gdrive)
- [CLI Reference](#cli-reference)
- [MCP Server (`knowgraph-rs mcp`)](#mcp-server-knowgraph-rs-mcp)
- [CI Audit Gate & GitHub Action (`knowgraph-rs audit --ci`)](#ci-audit-gate--github-action-knowgraph-rs-audit---ci)
- [Configuration (Environment Variables)](#configuration-environment-variables)
- [REST API Reference (`/api/v1`)](#rest-api-reference-apiv1)
- [Web Explorer & Keyboard Shortcuts](#web-explorer--keyboard-shortcuts)
- [Project Structure](#project-structure)
- [Development, Testing & Benchmarks](#development-testing--benchmarks)
- [Deployment](#deployment) (dev · Python · Rust)
- [Design Principles & Non-Goals](#design-principles--non-goals)
- [License](#license)

---

## Key Features

### AOT Incremental Compiler & Caching
- **Hierarchical Fingerprinting (`RULE_TRUTH`):** Scans `(relpath, size_bytes, mtime_ns | md5Checksum, mimeType)` across `schema.json`, `index.json`, `graphs/*.jsonl`, `deltas/*.jsonl`, and `archive/*` without trusting `index.json` timestamps alone.
- **Instant Cache Hits & Partial Rebuilds:** Clean cache hits boot in `< 20 ms` with zero JSONL reads or Drive downloads. When files change, only dirty graph slugs are re-parsed (`orjson`), re-folded, re-laid out, and re-audited (parallelized via `ProcessPoolExecutor` for `>= 4` dirty slugs).
- **Atomic Staging & Swap:** Compiles into isolated staging files and promotes via `os.replace` under an `RLock`, while the read-only `CacheReader` tracks SQLite inode swaps seamlessly.
- **Pre-Computed Server-Side Layouts:** Generates deterministic `(x, y)` coordinates for `force`, `hierarchical`, and `concentric` layouts via `igraph` (with a vectorized/chunked NumPy/SciPy fallback) so Cytoscape.js paints immediately with `layout: preset`.
- **Zero-Re-Serialization Serving:** Emits compact per-layout slim topology skeletons (`~75–85%` smaller than raw JSONL) alongside pre-compressed `.br` (Brotli) and `.gz` (GZip) variants, served directly with RFC-compliant `ETag` / `304 Not Modified` caching.
- **Embedded WAL + mmap SQLite & FTS5:** Provides `< 1 ms` O(1) lazy record hydration (`properties`, `metrics`, `quantifiers`, `source`, `_lineage`) and `< 1 ms` cross-graph full-text + faceted search via SQLite FTS5.

### Full `knowledge-graphs/` Exploration
- **Three-Tier Graph Navigation:**
  1. **Level 0 Meta-Graph:** One hub node per discovered graph + inter-graph `xref` edges, KPIs, and index drift alerts.
  2. **Global "Big Image" Overview (`#/overview`):** All graphs clustered in spatially separated bounding boxes connected by cross-graph `xref` bridges.
  3. **Level 1 Domain Subgraph (`#/graph/<slug>`):** Instant preset layout with `Folded Live` vs. `Canonical Base` toggle, delta-diff highlighting, LOD semantic zoom, 1–2 hop ego extraction, shortest-path search, and on-demand dynamic `fCoSE` / `dagre` layouts.
- **Deterministic Section 6 Delta Fold & Time-Travel Scrubber:** In-memory materialization of all 7 schema `v1.1.1` delta operations (`add_node`, `update_node`, `add_edge`, `supersede_edge`, `retract_edge`, `flag_conflict`, `resolve_conflict`) with `src < dst` symmetric canonicalization, deep-merged `properties`, set-unioned array fields, `delta_collision` detection, and interactive `0..N` SQLite-backed replay.
- **Hygiene Audit, Schema Explorer & Archive Diffs:** Pre-computed Section 7 hygiene checks (canonical, folded, and repo-wide), interactive schema/visual-legend browser, and stem-grouped `archive/` browser with on-demand structural diffs against live graphs.

### Read-Only Delta Draft Studio
- Compose any of the 7 schema `v1.1.1` delta operations in the browser or validate local `.jsonl` files via CLI.
- Enforces ID regexes, enums, confidence bounds (`[0.0, 1.0]`), character caps, and forbidden `::` aliases, with optional auto-canonicalization of symmetric edges.
- Runs an in-memory dry-run fold directly against the cached SQLite graph state (zero storage reads, zero mutations) and exports a ready-to-upload `deltas/<slug>__<timestamp>__<actor>.jsonl` file.

---

## Architecture & Performance

`knowgraph-app` separates **Ahead-of-Time (AOT) compilation** from **runtime serving** to eliminate cold-start JSONL parsing and single-threaded browser layout stalls:

```mermaid
flowchart LR
    Store["knowledge-graphs/ (Read-Only)<br/>LocalFS or Google Drive API"] --> FP["Fingerprint & Diff<br/>(RULE_TRUTH)"]
    FP -- "0 dirty slugs" --> Reader["CacheReader<br/>(Precompressed Bytes + mmap SQLite)"]
    FP -- "k dirty slugs" --> Compiler["AOT Compiler<br/>orjson · Fold · igraph/SciPy · Audit"]
    Compiler -- "Atomic os.replace" --> Cache[".knowgraph_cache/<br/>manifest · slim.json(.br/.gz) · store.sqlite"]
    Cache --> Reader
    Reader --> API["FastAPI /api/v1<br/>ETag/304 · FTS5 · Lazy Hydration"]
    API --> UI["Cytoscape.js SPA<br/>Preset Layout · 150ms Hover Prefetch"]
```

### Compiled Cache Layout (`.knowgraph_cache/`)

```text
.knowgraph_cache/
├── manifest.json                         # Compiler version, schema/index/archive & per-slug hashes
├── meta_graph.json(.gz/.br)              # Level 0 Meta-Graph (hubs, xrefs, drift flags, preset coords)
├── overview_supergraph.slim.json(.gz/.br)# Multi-graph clustered "Big Image" skeleton
├── schema_compiled.json(.gz/.br)         # Parsed schema.json + dynamic Cytoscape style legend
├── projections/
│   ├── <slug>__folded.slim.json(.gz/.br)               # Folded live skeleton (force layout)
│   ├── <slug>__folded__hierarchical.slim.json(.gz/.br) # Folded live skeleton (hierarchical)
│   ├── <slug>__folded__concentric.slim.json(.gz/.br)   # Folded live skeleton (concentric)
│   └── <slug>__canonical[__<layout>].slim.json(.gz/.br)# Canonical base skeletons
└── store.sqlite                          # WAL + mmap SQLite (records, deltas, audits, archive_index, search_fts)
```

---

## Expected Data Store Layout

Point `--root` (or `--gdrive-folder-id`) at a schema `v1.1.1` `knowledge-graphs/` directory:

```text
knowledge-graphs/
├── schema.json                           # Ontology, directionality matrix, char caps, fold rules
├── index.json                            # Catalog summary (cross-checked for drift; never sole source of truth)
├── graphs/
│   └── <slug>.jsonl                      # Canonical base records (_meta, node, edge, conflict)
├── deltas/
│   └── <slug>__<YYYYMMDDTHHMMSSZ>__<actor>.jsonl  # Additive delta logs (_delta_meta + ops)
└── archive/
    └── <stem>__archived_<ts>.jsonl       # Historical snapshots (indexed without upfront download)
```

A self-contained sample dataset is bundled at [`tests/fixtures/sample_kg/`](tests/fixtures/sample_kg/) for immediate local exploration and testing.

---

## Quickstart

### Prerequisites

- **Python 3.12+**
- **[`uv`](https://docs.astral.sh/uv/)** (recommended) or `pip`
- *(Optional)* Docker with BuildKit for containerized deployment
- *(Optional)* Google Cloud OAuth2 Desktop credentials for `--backend gdrive`

### Local Installation (Linux / macOS / WSL2)

```bash
git clone https://github.com/sadatian/llm-knowgraph.git
cd llm-knowgraph

# Install core dependencies (add --extra gdrive for Google Drive API, --extra dev for tests/lint)
uv sync --extra dev --extra gdrive

# Try immediately with the bundled sample knowledge graph:
uv run knowgraph serve --root ./tests/fixtures/sample_kg --watch

# Or use the turnkey WSL2 / Linux launcher against a local folder (e.g., Google Drive for Desktop):
./scripts/run-wsl.sh --root "/mnt/g/My Drive/knowledge-graphs"

# Or connect directly via the read-only Google Drive API:
./scripts/run-wsl.sh --backend gdrive --gdrive-folder-id "<YOUR_GDRIVE_FOLDER_ID>"
```

Open **`http://127.0.0.1:8420`** in your browser (interactive OpenAPI docs at `http://127.0.0.1:8420/docs`).

### Windows 11 (PowerShell / Batch)

```powershell
# Launch against a local synced folder and open the browser automatically
.\scripts\run-windows.ps1 -Root "G:\My Drive\knowledge-graphs" -OpenBrowser

# Or connect directly via Google Drive API
.\scripts\run-windows.ps1 -Backend gdrive -FolderId "<YOUR_GDRIVE_FOLDER_ID>" -OpenBrowser
```

Alternatively, double-click `scripts\run-windows.bat` to launch immediately with the bundled sample fixture.

### Docker & Docker Compose

```bash
# Local folder mounted strictly read-only (:ro)
KNOWGRAPH_ROOT="/path/to/knowledge-graphs" docker compose up --build

# Direct Google Drive API:
# 1. Place credentials.json in ./.secrets/ (mounted read-only at /secrets)
# 2. The refreshed OAuth token is stored in the writable /cache volume (/cache/token.json)
KNOWGRAPH_BACKEND=gdrive \
KNOWGRAPH_GDRIVE_FOLDER_ID="<YOUR_GDRIVE_FOLDER_ID>" \
docker compose up --build
```

---

## Google Drive Setup (`--backend gdrive`)

The Google Drive backend uses minimal metadata-only `files.list` calls to fingerprint the folder tree, transferring zero file payloads on unchanged runs. It requests strictly **`https://www.googleapis.com/auth/drive.readonly`**.

1. Open [Google Cloud Console](https://console.cloud.google.com/) -> **APIs & Services** -> enable **Google Drive API**.
2. Go to **Credentials** -> **Create Credentials** -> **OAuth client ID** -> **Desktop app**.
3. Download the JSON file and save it as `credentials.json` in the repository root (gitignored).
4. Run the one-time interactive authentication and verification helper:
   ```bash
   uv run knowgraph gdrive-auth --gdrive-folder-id "<YOUR_GDRIVE_FOLDER_ID>"
   # Or run the standalone helper script:
   uv run python scripts/gdrive-auth-setup.py --folder-id "<YOUR_GDRIVE_FOLDER_ID>"
   ```
   This saves `token.json` scoped strictly to `drive.readonly`.

---

## CLI Reference

All `build`, `serve`, and `audit` commands accept shared storage/compiler flags (`--root`, `--cache-dir`, `--backend`, `--gdrive-folder-id`, `--gdrive-folder-name`, `--credentials`, `--token`, `--layout-engine {auto,igraph,scipy}`, `--parallel-workers`) and inherit `KNOWGRAPH_*` environment variables for omitted flags.

```bash
# Compile or incrementally update .knowgraph_cache/ (prints JSON telemetry)
knowgraph build --root ./knowledge-graphs [--force]

# Start the FastAPI server and web explorer UI
knowgraph serve --root ./knowledge-graphs --watch --host 127.0.0.1 --port 8420

# Run Section 7 hygiene audit (--strict exits 1 if any fail-severity finding exists)
knowgraph audit --root ./knowledge-graphs [--slug <slug>] [--mode folded|canonical] [--json] [--strict]

# Validate a local delta .jsonl file against schema v1.1.1
knowgraph validate-delta ./path/to/delta.jsonl

# Authenticate and verify read-only Google Drive access
knowgraph gdrive-auth --gdrive-folder-id "<YOUR_GDRIVE_FOLDER_ID>"
```

The canonical Rust runtime (`knowgraph-rs`) supports the same core subcommands, Phase 8 flags, and Phase 9 MCP / CI audit workflows:

```bash
knowgraph-rs build --root ./knowledge-graphs [--force]
knowgraph-rs serve --root ./knowledge-graphs --host 0.0.0.0 --port 8420
knowgraph-rs audit --root ./knowledge-graphs [--slug <slug>] [--mode folded|canonical] [--strict] [--ci] [--format text|json|sarif] [--fail-on error|warning]
knowgraph-rs validate-delta ./path/to/delta.jsonl [--slug <slug>] [--strict]
knowgraph-rs mcp --root ./knowledge-graphs [--transport stdio|http] [--host 127.0.0.1] [--port 8421]
```

---

## MCP Server (`knowgraph-rs mcp`)

`knowgraph-rs mcp` exposes your `knowledge-graphs/` store over the **Model Context Protocol (MCP)** as a strictly **read-only** server (zero mutations, zero write-back).

### Read-Only Tools (6)

| Tool | Description |
|---|---|
| `list_graphs` | List discovered graph slugs, metadata, node/edge counts, and index drift status |
| `search_kg` | Full-text and faceted search across graphs (`q`, `graph`, `record_type`, `node_type`, `status`, etc.) |
| `get_ego` | Extract a 1–2 hop ego neighborhood around a given node ID |
| `get_conflicts` | Return active conflict records (optionally filtered by graph slug or status) |
| `get_audit` | Return pre-computed Section 7 hygiene audit findings (repo-wide or per slug) |
| `validate_delta` | Validate draft delta JSONL lines and dry-run fold in memory (**strictly dry-run — zero write-back**) |

> **Stdio Framing Note:** In the default `stdio` transport, `stdout` is strictly reserved for JSON-RPC 2.0 protocol frames. All server logs and diagnostics are written exclusively to `stderr`.

### Client Configuration (`stdio` transport)

**Claude Desktop / Cursor / Antigravity:**

```json
{
  "mcpServers": {
    "knowgraph": {
      "command": "knowgraph-rs",
      "args": ["mcp", "--root", "/path/to/knowledge-graphs"]
    }
  }
}
```

**Gemini CLI (`~/.gemini/settings.json`):**

```json
{
  "mcpServers": {
    "knowgraph": {
      "command": "knowgraph-rs",
      "args": ["mcp", "--root", "/path/to/knowledge-graphs"],
      "trust": false
    }
  }
}
```

### Optional Streamable HTTP Transport

Start the MCP server over HTTP when connecting remote or browser-based clients:

```bash
knowgraph-rs mcp --root /path/to/knowledge-graphs --transport http --host 127.0.0.1 --port 8421
```

- **MCP endpoint:** `POST http://127.0.0.1:8421/mcp`
- **Health check:** `GET http://127.0.0.1:8421/healthz`

---

## CI Audit Gate & GitHub Action (`knowgraph-rs audit --ci`)

Use `knowgraph-rs audit --ci` to enforce Section 7 hygiene checks in local pre-push hooks and CI pipelines.

### Flags

| Flag | Values | Description |
|---|---|---|
| `--ci` | *(flag)* | Enable CI mode (non-zero exit code when findings meet or exceed `--fail-on`) |
| `--format` | `text` \| `json` \| `sarif` | Output format (`sarif` emits SARIF 2.1.0 for GitHub Code Scanning) |
| `--fail-on` | `error` \| `warning` | Minimum finding severity that triggers a failing exit code |

### Local CLI Examples

```bash
# Fail the local check on any error-severity finding
knowgraph-rs audit --root ./knowledge-graphs --ci --format text --fail-on error

# Fail on warnings as well, emitting machine-readable JSON
knowgraph-rs audit --root ./knowledge-graphs --ci --format json --fail-on warning

# Generate a SARIF 2.1.0 report for code scanning tools
knowgraph-rs audit --root ./knowledge-graphs --ci --format sarif --fail-on error > knowgraph-audit.sarif
```

### GitHub Actions Workflow

Add the reusable composite action to `.github/workflows/knowgraph-audit.yml`:

```yaml
name: Knowledge Graph Audit

on:
  pull_request:
  push:
    branches: [main]

permissions:
  contents: read
  security-events: write

jobs:
  audit:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Run knowgraph hygiene audit
        uses: ./.github/actions/knowgraph-audit
        # Or reference externally: sadatian/llm-knowgraph/.github/actions/knowgraph-audit@main
        with:
          root: ./knowledge-graphs
          format: sarif
          fail-on: error
          upload-sarif: "true"
```

---

## Configuration (Environment Variables)

| Variable | Default | Description |
|---|---|---|
| `KNOWGRAPH_ROOT` | `./knowledge-graphs` | Path to local `knowledge-graphs/` directory |
| `KNOWGRAPH_CACHE_DIR` | `.knowgraph_cache` | Directory for compiled AOT cache and `store.sqlite` (Python runtime only) |
| `KNOWGRAPH_STATIC_DIR` | *(auto)* | Static UI directory override (Rust runtime; fallbacks: `/app/static`, `src/knowgraph_app/static`) |
| `KNOWGRAPH_BACKEND` | `local` | Storage backend: `local` or `gdrive` |
| `KNOWGRAPH_ENV` | *(unset)* | Set to `production` / `prod` / `cloud` to enable headless mode and path redaction |
| `KNOWGRAPH_HEADLESS` | *(auto)* | Disable interactive local flows (`true` in prod, `K_SERVICE`, or when `PORT` is set) |
| `KNOWGRAPH_HIDE_PATHS` | *(auto)* | Redact filesystem paths / folder IDs on `/api/v1/health` (defaults to `true` in prod) |
| `KNOWGRAPH_HOST` | `127.0.0.1` | Server bind address (`0.0.0.0` when `PORT` is set) |
| `KNOWGRAPH_PORT` / `PORT` | `8420` | Server port (`KNOWGRAPH_PORT` takes precedence over `PORT`) |
| `KNOWGRAPH_LOG_LEVEL` | `info` | Server log level |
| `KNOWGRAPH_LOG_FORMAT` | `pretty` | Log output format: `json` (structured logs for cloud collectors) or `pretty` |
| `KNOWGRAPH_LAZY_BUILD` | `false` | Bind port immediately and compile AOT cache in the background (`/readyz` → `200`) |
| `KNOWGRAPH_PRECOMPRESS_GZIP` | `true` | Emit `.gz` / `.br` precompressed cache artifacts |
| `KNOWGRAPH_WATCH` | `false` | Enable background incremental recompilation on file change (`local` backend) |
| `KNOWGRAPH_WATCH_INTERVAL_MS` | `500` | Debounce interval (ms) for filesystem watcher |
| `KNOWGRAPH_LAYOUT_ENGINE` | `auto` | Server-side layout engine: `auto`, `igraph`, or `scipy` (Python runtime) |
| `KNOWGRAPH_PARALLEL_WORKERS` | `0` | Worker count for parallel dirty-slug rebuilds (`0` = auto; Python runtime) |
| `KNOWGRAPH_GDRIVE_FOLDER_ID` | *(unset)* | Google Drive folder ID for `knowledge-graphs/` |
| `KNOWGRAPH_GDRIVE_FOLDER_NAME` | `knowledge-graphs` | Folder name fallback if folder ID is omitted |
| `KNOWGRAPH_GDRIVE_CREDENTIALS` | `credentials.json` | Path to OAuth2 client secrets JSON |
| `KNOWGRAPH_GDRIVE_TOKEN` | `token.json` | Path to saved OAuth2 token JSON (must be writable for refresh) |
| `KNOWGRAPH_GDRIVE_TOKEN_JSON` | *(unset)* | Raw JSON string of `token.json` for headless cloud deployments |
| `KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT` | *(unset)* | Service account JSON string or file path for headless Drive access |
| `KNOWGRAPH_GDRIVE_CLIENT_ID` | *(unset)* | OAuth2 client ID for browser PKCE sign-in |
| `KNOWGRAPH_GDRIVE_CLIENT_SECRET` | *(unset)* | OAuth2 client secret for browser PKCE sign-in |
| `KNOWGRAPH_GDRIVE_REDIRECT_URI` | *(unset)* | OAuth2 callback URL (`<public-url>/api/v1/auth/gdrive/callback`) |
| `KNOWGRAPH_SESSION_SECRET` | *(unset)* | Secret key for signing browser session and OAuth transaction cookies |
| `KNOWGRAPH_SESSION_TTL_SECONDS` | `28800` | Browser session lifetime in seconds (default: 8 hours) |
| `KNOWGRAPH_COOKIE_SECURE` | *(auto)* | Force `Secure` cookie flag (`true`/`false`; defaults to HTTPS check) |
| `KNOWGRAPH_RELOAD_TOKEN` | *(unset)* | Bearer / `X-Knowgraph-Reload-Token` secret protecting `POST /api/v1/reload` |
| `KNOWGRAPH_METRICS_TOKEN` | *(unset)* | Optional Bearer secret protecting `GET /metrics` (when unset, `/metrics` is open) |
| `KNOWGRAPH_CORS_ORIGINS` | *(empty)* | Comma-separated allowed browser origins (empty = same-origin only) |
| `KNOWGRAPH_REQUIRE_AUTH` | `false` | Require an authenticated `knowgraph_sid` session on all `/api/v1/*` data routes (recommended `true` for cloud multi-tenant deploys) |
| `KNOWGRAPH_MAX_TENANTS` | `8` | Maximum concurrent cached `(user_sub, folder_id)` tenant contexts (LRU eviction above cap) |
| `KNOWGRAPH_TENANT_IDLE_TTL_SECONDS` | `1800` | Seconds before an idle tenant context is eligible for eviction (`0` disables idle TTL) |

---

## REST API Reference (`/api/v1`)

Both runtimes expose health/observability probes (`/healthz`, `/readyz`, `/metrics` on `knowgraph-rs`), 18 core `/api/v1` endpoints, and 8 Google Drive OAuth / directory-picker endpoints (26 `/api/v1` endpoints total). All endpoints are strictly read-only (`POST /reload` only refreshes `.knowgraph_cache/`; `POST /delta-studio/validate` runs in memory). Cache-backed endpoints emit `ETag` headers (`304 Not Modified` on match) and negotiate `Content-Encoding: br` / `gzip` from pre-compressed artifacts.

### Health & Observability Probes

| Method & Endpoint | Query / Body | Description |
|---|---|---|
| `GET /healthz` | — | Liveness probe (`{"status": "ok", "version": ...}`) |
| `GET /readyz` | — | Readiness probe (`200` when AOT cache is ready, `503` while warming) |
| `GET /metrics` | — | Prometheus-format runtime metrics (optional Bearer auth via `KNOWGRAPH_METRICS_TOKEN`) |

### Core API (18 endpoints)

| Method & Endpoint | Query / Body | Description |
|---|---|---|
| `GET /api/v1/health` | — | Cache status, build latency, backend info, schema version, discovered slugs |
| `GET /api/v1/schema` | — | Compiled `schema.json` + dynamic Cytoscape visual style legend |
| `GET /api/v1/meta` | — | Level 0 Meta-Graph (hubs, badges, `xref` edges, index drift, KPIs) |
| `GET /api/v1/overview` | — | Pre-compiled multi-graph "Big Image" supergraph with clustered preset coords |
| `GET /api/v1/graphs/{slug}/skeleton` | `mode`, `layout` | Slim topology skeleton + preset `(x, y)` for `force` / `hierarchical` / `concentric` |
| `GET /api/v1/graphs/{slug}/records` | `mode`, `record_type`, filters, `sort_by`, `sort_dir`, `offset`, `limit` | Paginated, sortable, filterable records for Table Explorer & Conflicts |
| `GET /api/v1/graphs/{slug}/records/{record_id}` | `mode` | O(1) SQLite lazy hydration of full record metadata, properties, metrics & `_lineage` |
| `GET /api/v1/graphs/{slug}/replay` | `up_to_delta` | On-demand historical graph state folded through delta `1..k` |
| `GET /api/v1/graphs/{slug}/ego/{node_id}` | `hops=1\|2`, `mode` | Fast 1–2 hop ego neighborhood extraction |
| `GET /api/v1/graphs/{slug}/path` | `src`, `dst`, `mode` | Shortest path between two nodes in the active graph |
| `GET /api/v1/graphs/{slug}/deltas` | — | Ordered `_delta_meta` headers and op logs with fold outcomes |
| `GET /api/v1/graphs/{slug}/raw` | `file`, `line_start`, `line_end` | On-demand raw JSONL line viewer for exact provenance inspection |
| `GET /api/v1/audit` | `slug` (optional), `mode` | Pre-computed Section 7 hygiene audit report with click-to-focus IDs |
| `GET /api/v1/search` | `q`, `graph`, `record_type`, `node_type`, `status`, `polarity`, `evidence_tier`, `min_confidence`, `limit` | Sub-millisecond cross-graph SQLite FTS5 + faceted search |
| `GET /api/v1/archive` | — | Stem-grouped archive inventory (zero raw file reads) |
| `GET /api/v1/archive/{filename}` | `diff_with_live=true` | Lazy-loaded archive snapshot + structural diff against live graph |
| `POST /api/v1/reload` | `force=false` | Triggers incremental fingerprint check & recompile (`force=true` full rebuild) |
| `POST /api/v1/delta-studio/validate` | `DeltaDraftRequest` JSON | Validates draft ops, dry-run folds in memory, and compiles downloadable JSONL |

### Google Drive OAuth2 & Folder Picker API (8 endpoints)

| Method & Endpoint | Query / Body | Description |
|---|---|---|
| `GET /api/v1/auth/gdrive/status` | — | Current caller's Google Drive auth state, active mode, selected folder, and CSRF token |
| `GET /api/v1/auth/gdrive/login` | — | Initiates Google OAuth2 Authorization Code + PKCE (`S256`) flow |
| `GET /api/v1/auth/gdrive/callback` | `code`, `state`, `error` | Completes OAuth2 PKCE callback, mints rotated session cookie, and redirects to picker |
| `POST /api/v1/auth/gdrive/logout` | `clear_cache=true` | Revokes session, clears cookie, and optionally purges caller's tenant cache (CSRF required) |
| `GET /api/v1/gdrive/folders` | `parent_id`, `q`, `shared`, `page_token` | Lists Google Drive folders visible to the authenticated user's token |
| `GET /api/v1/gdrive/folders/{folder_id}/inspect` | — | Checks whether a Drive folder contains `knowledge-graphs/` artifacts |
| `POST /api/v1/gdrive/select` | `SelectFolderRequest` JSON | Binds a Drive folder to the caller's isolated session and compiles its cache (CSRF required) |
| `POST /api/v1/gdrive/use-local` | — | Switches the caller's session back to the local backend without signing out (CSRF required) |

---

## Web Explorer & Keyboard Shortcuts

The single-page UI (`src/knowgraph_app/static/`) uses plain ES modules and pinned CDN bundles (`Cytoscape.js 3.30.2`, `cytoscape-fcose`, `cytoscape-dagre`) with **zero Node/npm build pipeline**.

- **Views:** `Meta-Graph` · `Big Image` · `Subgraph` · `Table` · `Deltas` · `Audit` · `Schema` · `Archive` · `Delta Studio`
- **UX Optimizations:** `150 ms` hover-intent prefetch with client-side LRU cache, LOD label culling on zoom, URL hash deep-linking (`#/graph/<slug>?node=<id>`), and live cache telemetry pill in the top bar.

| Shortcut | Action |
|---|---|
| `Ctrl+K` / `Cmd+K` | Open global cross-graph FTS5 search modal |
| `1` | Highlight 1-hop ego neighborhood around selected node |
| `2` | Highlight 2-hop ego neighborhood around selected node |
| `Esc` | Close search modal / clear active highlights |

---

## Project Structure

```text
llm-knowgraph/
├── pyproject.toml                  # Hatchling/uv package config & CLI entrypoint (`knowgraph`)
├── Dockerfile                      # Multi-stage Python 3.12 + uv container with healthcheck
├── docker-compose.yml              # Read-only mount + persistent cache volume setup
├── implementation-plan-v2.md       # Detailed v2.0 architecture & verification spec
├── scripts/
│   ├── run-wsl.sh                  # Turnkey WSL2 / Linux launcher
│   ├── run-windows.ps1             # Turnkey Windows 11 PowerShell launcher
│   ├── run-windows.bat             # Double-click Windows launcher
│   └── gdrive-auth-setup.py        # Interactive Google Drive OAuth2 setup & check
├── src/knowgraph_app/
│   ├── cli.py                      # `knowgraph` CLI subcommands
│   ├── config.py                   # AppConfig & KNOWGRAPH_* env loader
│   ├── models.py                   # Schema v1.1.1 Pydantic v2 models & regexes
│   ├── storage/                    # LocalFSBackend (os.scandir) & GDriveBackend (drive.readonly)
│   ├── compiler/                   # Fingerprint, orjson loader, Section 6 fold, layout, projection, audit, SQLite, builder
│   ├── engine/                     # CacheReader, analytics (ego/path/replay/archive diff), Delta Studio, watchfiles
│   ├── api/                        # FastAPI app factory & /api/v1 routes
│   └── static/                     # Vanilla ES module Cytoscape.js frontend
└── tests/
    ├── fixtures/sample_kg/         # Bundled v1.1.1 sample knowledge-graphs/ store
    ├── test_compiler_cache.py      # Fingerprinting, zero-read cache hits, incremental rebuilds, atomic swap, GDrive mock
    ├── test_fold.py                # All 7 delta ops, deep-merge, set-union, collisions, SQLite replay
    ├── test_layout_projection.py   # Preset coordinates, compact slim projections, large-graph chunking
    ├── test_audit.py               # Section 7 hygiene checks, enum validation, provenance lines
    ├── test_delta_studio.py        # Draft validation, dry-run fold, zero-write guarantee
    ├── test_api.py                 # REST contracts, precompression, ETag/304, CLI env defaults
    └── test_benchmarks.py          # pytest-benchmark latency regression guards
```

---

## Development, Testing & Benchmarks

```bash
# Run the full test suite (excluding benchmarks)
uv run pytest -m "not benchmark" -v

# Run latency regression benchmarks
uv run pytest tests/test_benchmarks.py --benchmark-only

# Lint & check formatting with Ruff
uv run ruff check src tests
```

---

## Deployment

> **Canonical Production Runtime:** `knowgraph-rs` (`rust/knowgraph-rs`, built via [`Dockerfile.render`](Dockerfile.render)) is the **sole canonical production HTTP server and cloud runtime** (`<20 MB` container image, `<15 MB` RSS, `<20 ms` cold start).
>
> **Python HTTP Server Deprecation:** The Python FastAPI HTTP server (`src/knowgraph_app/api/`) is **deprecated** and frozen for bugfixes only, with a target removal milestone of **v3.2 / post-Phase 9**. Both runtimes currently serve the same 26-endpoint `/api/v1` API and the same static UI (`src/knowgraph_app/static/`), and both are strictly read-only against `knowledge-graphs/`.

### Runtime Consolidation & Migration Path

- **Static Asset Consolidation:** During the transition, `src/knowgraph_app/static/` remains in place as the shared single source of truth so existing Python tests and local fallback continue to work unchanged. Once the Python HTTP server is removed in **v3.2 / post-Phase 9**, the UI assets will move to a top-level `web/` or `static/` directory.
- **Optional Python Library Extraction (`PyO3` / `maturin`):** If Python scripting or notebook users later need native-speed `fold()`, `audit()`, or `validate_delta()` without running the HTTP server, the Rust compiler/validator core can be exposed as an optional Python extension module via `PyO3` and `maturin`.

### Shared configuration

| Variable | Purpose |
| :--- | :--- |
| `KNOWGRAPH_ROOT` | Knowledge-graph folder (default for local backend) |
| `KNOWGRAPH_BACKEND` | `local`, `gdrive`, or `github` |
| `PORT` / `KNOWGRAPH_PORT`, `KNOWGRAPH_HOST` | Bind port/host (host defaults to `0.0.0.0` when `PORT` is set) |
| `KNOWGRAPH_ENV=production` | Implies headless + hidden filesystem paths |
| `KNOWGRAPH_LAZY_BUILD`, `KNOWGRAPH_PRECOMPRESS_GZIP`, `KNOWGRAPH_HIDE_PATHS` | Build/serving behaviour |
| `KNOWGRAPH_COLD_STORE_THRESHOLD` | Record count above which `knowgraph-rs` offloads cold JSON payloads to `ColdRecordStore` while keeping `CsrTopology` in RAM (default: `50000`) |
| `KNOWGRAPH_RELOAD_TOKEN` | Bearer / `X-Knowgraph-Reload-Token` secret for `POST /api/v1/reload` |
| `KNOWGRAPH_GDRIVE_FOLDER_ID`, `KNOWGRAPH_GDRIVE_TOKEN_JSON` / `_SERVICE_ACCOUNT` | Drive access (headless) |
| `KNOWGRAPH_GDRIVE_CLIENT_ID`, `_CLIENT_SECRET`, `_REDIRECT_URI`, `KNOWGRAPH_SESSION_SECRET`, `KNOWGRAPH_COOKIE_SECURE` | Browser OAuth (redirect URI must be `<public-url>/api/v1/auth/gdrive/callback`) |
| `UPSTASH_REDIS_REST_URL`, `UPSTASH_REDIS_REST_TOKEN` | Optional encrypted-at-rest multi-replica session store (unlocks `maxScale > 1`) |

Health probes for both runtimes: `/healthz` (liveness) and `/readyz` (readiness). See [`.env.example`](.env.example) for the full list.

### 1. Dev deployment (local)

```bash
# Python (hot reload of data via --watch)
uv sync --extra dev --extra gdrive
uv run knowgraph serve --root tests/fixtures/sample_kg --watch     # http://127.0.0.1:8420

# Python tests / lint
uv run pytest -m "not benchmark" -v
uv run ruff check src tests

# Rust workspace (from repo root)
cd rust
cargo build -p knowgraph-rs --release          # includes the `watch` feature (add `--features sqlite-cold-store` for 50k+ WAL/FTS5 cold store)
KNOWGRAPH_ROOT=../tests/fixtures/sample_kg \
KNOWGRAPH_STATIC_DIR=../src/knowgraph_app/static \
  ./target/release/knowgraph-rs serve --port 8420 --watch
cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings
cd .. && KNOWGRAPH_REQUIRE_RUST_PARITY=1 uv run pytest tests/test_rust_parity.py

# Containerized dev (read-only mount of a local folder)
KNOWGRAPH_ROOT=./tests/fixtures/sample_kg docker compose up --build
```

> **Browser-Only Read-Only Local Mode:** In Chromium-based browsers, click **Open Local Folder** in the top bar to open a local `knowledge-graphs/` directory directly via the File System Access API (`mode: "read"`) with zero server or OAuth setup.

For Google Drive locally, run `uv run python scripts/gdrive-auth-setup.py` once (see [Google Drive Setup](#google-drive-setup---backend-gdrive)).

### 2. Python deployment *(Deprecated — bugfixes only, removal target: v3.2 / post-Phase 9)*

**Docker** (non-root, honors `$PORT`, healthcheck on `/healthz`):

```bash
docker build -t knowgraph-app .
docker run -p 8080:8080 -e PORT=8080 -e KNOWGRAPH_ENV=production \
  -v /path/to/knowledge-graphs:/data/knowledge-graphs:ro \
  -v knowgraph-cache:/cache knowgraph-app
```

**Docker Compose:** `docker compose up -d` (mounts `${KNOWGRAPH_ROOT}` read-only, cache volume at `/cache`, secrets at `/secrets:ro`).

**Google Cloud Run:** `gcloud builds submit --config deploy/cloudbuild.yaml`, then deploy with `deploy/cloud-run.yaml`. Provide secrets `knowgraph-gdrive-token` and `knowgraph-reload-token` via Secret Manager.

**Render (Python):** in [`render.yaml`](render.yaml) set `dockerfilePath: ./Dockerfile` and add the Python-only vars `KNOWGRAPH_CACHE_DIR=/tmp/knowgraph_cache`, `KNOWGRAPH_LAYOUT_ENGINE=igraph`, `KNOWGRAPH_PARALLEL_WORKERS=1`, `MALLOC_ARENA_MAX=2`.

### 3. Rust deployment (`knowgraph-rs`) *(Canonical)*

The Rust Cargo workspace (`rust/Cargo.toml`) splits pure-Rust, WASM-ready domain logic into `knowgraph-core` (`models`, `compiler/*`, `delta_studio`) and keeps the Axum HTTP/MCP/CLI runtime in `knowgraph-rs`. By default, `knowgraph-rs` keeps the compiled graph in memory (and supports optional embedded SQLite WAL+mmap+FTS5 cold payload offloading via `--features sqlite-cold-store` above `KNOWGRAPH_COLD_STORE_THRESHOLD`). It needs the static UI directory via `KNOWGRAPH_STATIC_DIR` (fallbacks: `/app/static`, `src/knowgraph_app/static`).

**Bare binary:**

```bash
cd rust
cargo build -p knowgraph-rs --release --no-default-features    # pico cloud binary (6.3 MB, zero SQLite/watch deps)
# cargo build -p knowgraph-rs --release                        # with --watch support
# cargo build -p knowgraph-rs --release --features sqlite-cold-store  # with embedded WAL+mmap+FTS5 cold store
KNOWGRAPH_ROOT=/data/kg KNOWGRAPH_STATIC_DIR=/srv/static ./target/release/knowgraph-rs serve --host 0.0.0.0 --port 8080
./target/release/knowgraph-rs build --root /data/kg [--force]                  # compile + print telemetry
./target/release/knowgraph-rs audit --root /data/kg [--slug <slug>] [--strict] # hygiene audit
./target/release/knowgraph-rs validate-delta ./delta.jsonl [--slug <slug>] [--strict] # validate delta
```

**Docker (distroless, non-root):**

```bash
docker build -f Dockerfile.render -t knowgraph-rs:pico .
docker run -p 8080:8080 -e KNOWGRAPH_BACKEND=local \
  -v /path/to/knowledge-graphs:/data/knowledge-graphs:ro knowgraph-rs:pico
```

**Render (default `render.yaml`):** builds `Dockerfile.render` as a free-tier web service with `KNOWGRAPH_BACKEND=gdrive`, `LAZY_BUILD`, `PRECOMPRESS_GZIP`, `HIDE_PATHS`. In the Render dashboard set the secrets `KNOWGRAPH_GDRIVE_FOLDER_ID` and `KNOWGRAPH_GDRIVE_TOKEN_JSON` (`KNOWGRAPH_RELOAD_TOKEN` is auto-generated). For browser OAuth instead, also set the client id/secret/redirect URI and `KNOWGRAPH_SESSION_SECRET`.

Measured on the sample graph (release, `--no-default-features`): 6.3 MB binary, ~9 MB RSS, ~7 ms AOT compile, ~0.5 ms median skeleton response over loopback. (Container image size has not been measured.)

| | Python | Rust |
| :--- | :--- | :--- |
| Store | SQLite cache on disk | In-memory (optional `--features sqlite-cold-store` WAL+FTS5) |
| `--watch` | yes | only with default `watch` feature |
| Image base | `python:3.12-slim` | `distroless/cc-debian12` |
| Default port | 8420 (local) / `$PORT` | 8420 (local) / `$PORT` (8080 in image) |

---

## Design Principles & Non-Goals

- **Strictly Read-Only Data Store:** No endpoint, CLI command, or UI action ever writes to `knowledge-graphs/`. All generated artifacts stay inside `.knowgraph_cache/` or are downloaded by the user from Delta Draft Studio.
- **No External Database Daemon:** Embedded WAL SQLite + pre-serialized slim JSON delivers sub-millisecond reads without operating Neo4j or Postgres.
- **No Frontend Build Toolchain:** Vanilla ES modules + pinned CDN bundles keep `uv run knowgraph serve` a single-command Python workflow.

---

## License

MIT — see [`pyproject.toml`](pyproject.toml).
