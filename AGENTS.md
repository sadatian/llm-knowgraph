# Agent Boot-Up & CodeGraph Instructions

This repository uses **CodeGraph** (`colbymchenry/codegraph`) for fast, local semantic code intelligence (call graphs, symbol search, impact analysis, and affected-test discovery).

## 1. Session Boot-Up (Run Once Per Fresh VM / Session)

Before exploring or editing code in a new session, ensure `codegraph` is installed and the repository index is up to date:

```bash
export PATH="$HOME/.local/bin:$PATH"
if ! command -v codegraph >/dev/null 2>&1; then
  curl -fsSL https://raw.githubusercontent.com/colbymchenry/codegraph/main/install.sh | sh
fi
if [ ! -d .codegraph ]; then
  codegraph init --yes --local-only
else
  codegraph sync
fi
```

- Always use `--local-only` so `.codegraph/` stays untracked and never pollutes `git status`.
- In remote/cloud VM sessions, invoke the `codegraph` CLI directly (every CodeGraph MCP tool has a 1-to-1 CLI command). On local desktop IDEs that support MCP config, you may optionally run `codegraph install --yes`.

## 2. Everyday CodeGraph Workflow

Prefer CodeGraph CLI commands over brute-force grepping when navigating, planning edits, or verifying changes:

| Goal | Command |
| :--- | :--- |
| Map repository structure | `codegraph files --max-depth 3` |
| Explore a topic / flow (symbols + call paths) | `codegraph explore "<query>"` |
| Gather full task context | `codegraph context "<task description>"` |
| Inspect a symbol's source & callers | `codegraph node <symbol>` |
| Search symbols by name/kind | `codegraph query "<search>"` |
| Find callers / callees | `codegraph callers <symbol>` / `codegraph callees <symbol>` |
| Check blast radius before refactoring | `codegraph impact <symbol>` |
| Find circular imports | `codegraph cycles` |
| Find tests affected by your edits | `git diff --name-only \| codegraph affected --stdin` |
| Refresh index after edits | `codegraph sync` |

## 3. Maintenance

- Run `codegraph sync` after making code edits so subsequent `impact`, `callers`, and `affected` queries reflect your changes.
- If `codegraph status` reports an outdated index version or stale lock, run `codegraph unlock` and/or `codegraph index`.
