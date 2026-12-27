#!/usr/bin/env bash
set -euo pipefail

# Turnkey WSL2 / Linux launcher for knowgraph-app v2.0
# Usage:
#   ./scripts/run-wsl.sh /mnt/g/My\ Drive/knowledge-graphs
#   ./scripts/run-wsl.sh --root /mnt/g/My\ Drive/knowledge-graphs
#   ./scripts/run-wsl.sh --backend gdrive --gdrive-folder-id 1pGOousmGfANqp567b9-Jmko6dln2_jp8

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${APP_DIR}"

BACKEND="${KNOWGRAPH_BACKEND:-local}"
ROOT="${KNOWGRAPH_ROOT:-./tests/fixtures/sample_kg}"
CACHE_DIR="${KNOWGRAPH_CACHE_DIR:-.knowgraph_cache}"
PORT="${KNOWGRAPH_PORT:-8420}"
HOST="${KNOWGRAPH_HOST:-127.0.0.1}"
GDRIVE_FOLDER_ID="${KNOWGRAPH_GDRIVE_FOLDER_ID:-}"
WATCH_FLAG="--watch"
EXTRA_ARGS=()
ROOT_SET=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --backend) BACKEND="$2"; shift 2 ;;
    --root) ROOT="$2"; ROOT_SET=1; shift 2 ;;
    --cache-dir) CACHE_DIR="$2"; shift 2 ;;
    --port) PORT="$2"; shift 2 ;;
    --host) HOST="$2"; shift 2 ;;
    --gdrive-folder-id) GDRIVE_FOLDER_ID="$2"; shift 2 ;;
    --no-watch) WATCH_FLAG=""; shift ;;
    -*) EXTRA_ARGS+=("$1"); shift ;;
    *)
      if [[ "${ROOT_SET}" -eq 0 ]]; then
        ROOT="$1"
        ROOT_SET=1
      else
        EXTRA_ARGS+=("$1")
      fi
      shift
      ;;
  esac
done

CMD_ARGS=(serve --backend "${BACKEND}" --root "${ROOT}" --cache-dir "${CACHE_DIR}" --host "${HOST}" --port "${PORT}")
if [[ -n "${WATCH_FLAG}" && "${BACKEND}" == "local" ]]; then
  CMD_ARGS+=("${WATCH_FLAG}")
fi
if [[ -n "${GDRIVE_FOLDER_ID}" ]]; then
  CMD_ARGS+=(--gdrive-folder-id "${GDRIVE_FOLDER_ID}")
fi
if [[ ${#EXTRA_ARGS[@]} -gt 0 ]]; then
  CMD_ARGS+=("${EXTRA_ARGS[@]}")
fi

if command -v uv >/dev/null 2>&1; then
  if [[ "${BACKEND}" == "gdrive" ]]; then
    uv sync --extra gdrive --quiet
  else
    uv sync --quiet
  fi
  echo "[knowgraph-app] Launching via uv at http://${HOST}:${PORT}"
  exec uv run knowgraph "${CMD_ARGS[@]}"
else
  echo "[knowgraph-app] uv not found; falling back to python3 -m knowgraph_app.cli"
  export PYTHONPATH="${APP_DIR}/src:${PYTHONPATH:-}"
  exec python3 -m knowgraph_app.cli "${CMD_ARGS[@]}"
fi
