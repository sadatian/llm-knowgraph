# `knowgraph-app` v2.0

Strictly **read-only**, high-performance Ahead-of-Time (AOT) explorer, hygiene auditor, and **Delta Draft Studio** for schema `v1.1.1` JSONL Labeled Property Graphs (`knowledge-graphs/`).

Zero writes or mutations ever touch `knowledge-graphs/`. All compiled caches live inside `.knowgraph_cache/` (gitignored, rebuildable, atomically swapped via `os.replace`).

---

## Key Capabilities

- **AOT Incremental Compiler (`.knowgraph_cache/`):** Fingerprints `(relpath, size, mtime_ns | md5Checksum, mimeType)` across `schema.json`, `index.json`, `graphs/*.jsonl`, `deltas/*.jsonl`, and `archive/*` (never trusting `index.json` alone — `RULE_TRUTH`). Clean cache hits boot in `< 10 ms` with `0` file reads.
- **Pre-Computed Server-Side Layouts:** Computes deterministic `force`, `hierarchical`, and `concentric` `(x, y)` coordinates via `igraph` (with NumPy/SciPy fallback) so Cytoscape renders immediately with `layout: preset` (`< 20 ms`). Dynamic `fCoSE` and `dagre` stay available on demand.
- **Slim Projection + O(1) SQLite Hydration + FTS5 Search:** Serves slim topology skeletons (`~80%` smaller than raw JSONL) with `ETag`/`304`, hydrates full record metadata from WAL+mmap SQLite (`< 1 ms`) with `150 ms` hover-intent prefetch, and searches all graphs via SQLite FTS5 (`< 1 ms`).
- **Full `knowledge-graphs/` Coverage:** Level 0 Meta-Graph, Global "Big Image" Overview Supergraph, Level 1 Subgraph (Folded Live vs. Canonical Base toggle), Delta Timeline & Time-Travel Scrubber (`0..N`), Section 7 Hygiene Audit, Schema Explorer, and Archive Diff Browser.
- **Read-Only Delta Draft Studio:** Compose any of the 7 schema `v1.1.1` delta ops, validate IDs/enums/char caps/forbidden `::` aliases, auto-canonicalize symmetric `src < dst` edges, run an in-memory dry-run fold against the live graph, and download a ready-to-upload `deltas/<slug>__<ts>__<actor>.jsonl` file without mutating the store.

---

## Quickstart (WSL2 / Linux)

```bash
cd knowgraph-app
uv sync --extra dev --extra gdrive

# Local synced Drive folder (e.g. Google Drive for Desktop mounted in WSL2)
./scripts/run-wsl.sh --root "/mnt/g/My Drive/knowledge-graphs"

# Direct Google Drive API (read-only)
./scripts/run-wsl.sh --backend gdrive --gdrive-folder-id "1pGOousmGfANqp567b9-Jmko6dln2_jp8"
```

Open `http://127.0.0.1:8420`.

## Quickstart (Windows 11 PowerShell)

```powershell
cd knowgraph-app
.\scripts\run-windows.ps1 -Root "G:\My Drive\knowledge-graphs" -OpenBrowser

# Or direct Google Drive API:
.\scripts\run-windows.ps1 -Backend gdrive -FolderId "1pGOousmGfANqp567b9-Jmko6dln2_jp8" -OpenBrowser
```

Or double-click `scripts\run-windows.bat` to launch with default fixture data.

## Quickstart (Docker / BuildKit)

```bash
# Local folder mounted strictly read-only (:ro)
KNOWGRAPH_ROOT="/mnt/g/My Drive/knowledge-graphs" docker compose up --build

# Direct Google Drive API (place credentials.json & token.json in ./.secrets/)
KNOWGRAPH_BACKEND=gdrive KNOWGRAPH_GDRIVE_FOLDER_ID="1pGOousmGfANqp567b9-Jmko6dln2_jp8" docker compose up --build
```

---

## Google Drive OAuth2 Setup (`--backend gdrive`)

1. Open Google Cloud Console -> **APIs & Services** -> enable **Google Drive API**.
2. Go to **Credentials** -> **Create Credentials** -> **OAuth client ID** -> **Desktop app**.
3. Download the JSON file as `credentials.json` inside `knowgraph-app/` (gitignored).
4. Run the one-time login & verification helper:
   ```bash
   uv run python scripts/gdrive-auth-setup.py --folder-id "1pGOousmGfANqp567b9-Jmko6dln2_jp8"
   # Or via CLI:
   uv run knowgraph gdrive-auth --gdrive-folder-id "1pGOousmGfANqp567b9-Jmko6dln2_jp8"
   ```
   This saves `token.json` scoped strictly to `https://www.googleapis.com/auth/drive.readonly`.

---

## CLI Reference

```bash
knowgraph build --root ./knowledge-graphs [--force]
knowgraph serve --root ./knowledge-graphs --watch --port 8420
knowgraph audit --root ./knowledge-graphs [--slug <slug>] [--mode folded|canonical] [--json] [--strict]
knowgraph validate-delta ./path/to/delta.jsonl
knowgraph gdrive-auth --gdrive-folder-id <id>
```

---

## Tests & Benchmarks

```bash
# Full unit, fold, audit, API, and Delta Draft Studio test suite
uv run pytest -m "not benchmark" -v

# Latency regression benchmarks
uv run pytest tests/test_benchmarks.py --benchmark-only
```
