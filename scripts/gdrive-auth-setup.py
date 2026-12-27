#!/usr/bin/env python3
"""Interactive read-only Google Drive OAuth2 setup & verification helper."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))

from knowgraph_app.storage.gdrive import GDriveBackend


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Google Drive read-only OAuth2 setup for knowgraph-app")
    parser.add_argument("--credentials", type=Path, default=Path("credentials.json"))
    parser.add_argument("--token", type=Path, default=Path("token.json"))
    parser.add_argument("--folder-id", default=None, help="Drive folder ID for knowledge-graphs")
    parser.add_argument("--folder-name", default="knowledge-graphs")
    args = parser.parse_args()

    if not args.credentials.exists() and not args.token.exists():
        print(
            "Missing credentials.json.\n"
            "Steps:\n"
            "  1. Open Google Cloud Console -> APIs & Services -> Enable Google Drive API.\n"
            "  2. Create OAuth 2.0 Client ID (Application type: Desktop app).\n"
            "  3. Download JSON and save as credentials.json in knowgraph-app/.\n"
            "  4. Re-run this script to generate token.json (scope: drive.readonly).",
            file=sys.stderr,
        )
        return 1

    backend = GDriveBackend(
        folder_id=args.folder_id,
        folder_name=args.folder_name,
        credentials_path=args.credentials,
        token_path=args.token,
    )
    files = backend.list_files()
    print(f"OK: Authenticated drive.readonly -> folder '{backend.folder_name}' (id={backend.folder_id})")
    print(f"Discovered {len(files)} file(s):")
    for f in files:
        print(f"  - {f.relpath} ({f.size_bytes:,} B, mime={f.mime_type})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
