"""CLI entrypoints: knowgraph build | serve | audit | validate-delta | gdrive-auth."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

from knowgraph_app import __version__
from knowgraph_app._json import dumps_str, loads
from knowgraph_app.api.app import create_app
from knowgraph_app.compiler.builder import CompilerBuilder
from knowgraph_app.config import AppConfig
from knowgraph_app.engine.delta_studio import validate_and_preview_delta
from knowgraph_app.engine.reader import CacheReader
from knowgraph_app.models import DeltaDraftRequest
from knowgraph_app.storage import create_storage_backend


def _add_common_args(p: argparse.ArgumentParser) -> None:
    p.add_argument("--root", type=Path, default=None, help="Path to knowledge-graphs/ directory")
    p.add_argument("--cache-dir", type=Path, default=None, help="Path to compiled AOT cache dir")
    p.add_argument("--backend", choices=["local", "gdrive"], default=None, help="Read-only storage backend")
    p.add_argument("--gdrive-folder-id", default=None, help="Google Drive folder ID for knowledge-graphs")
    p.add_argument("--gdrive-folder-name", default=None, help="Google Drive folder name")
    p.add_argument("--credentials", type=Path, default=None, help="OAuth2 client secrets JSON")
    p.add_argument("--token", type=Path, default=None, help="OAuth2 saved token JSON")
    p.add_argument("--layout-engine", choices=["auto", "igraph", "scipy"], default=None)
    p.add_argument("--parallel-workers", type=int, default=None, help="Max worker processes for compilation")


def _config_from_args(args: argparse.Namespace) -> AppConfig:
    """Build AppConfig inheriting KNOWGRAPH_* and cloud env defaults for omitted CLI flags."""
    env_cfg = AppConfig.from_env()
    return AppConfig(
        root=args.root if args.root is not None else env_cfg.root,
        cache_dir=args.cache_dir if args.cache_dir is not None else env_cfg.cache_dir,
        backend=args.backend if args.backend is not None else env_cfg.backend,
        gdrive_folder_id=(
            args.gdrive_folder_id if args.gdrive_folder_id is not None else env_cfg.gdrive_folder_id
        ),
        gdrive_folder_name=(
            args.gdrive_folder_name if args.gdrive_folder_name is not None else env_cfg.gdrive_folder_name
        ),
        gdrive_credentials=args.credentials if args.credentials is not None else env_cfg.gdrive_credentials,
        gdrive_token=args.token if args.token is not None else env_cfg.gdrive_token,
        gdrive_token_json=env_cfg.gdrive_token_json,
        gdrive_service_account=env_cfg.gdrive_service_account,
        headless=env_cfg.headless,
        layout_engine=args.layout_engine if args.layout_engine is not None else env_cfg.layout_engine,
        parallel_workers=(
            args.parallel_workers if args.parallel_workers is not None else env_cfg.parallel_workers
        ),
        watch=bool(getattr(args, "watch", False) or env_cfg.watch),
        watch_interval_ms=env_cfg.watch_interval_ms,
        host=getattr(args, "host", None) or env_cfg.host,
        port=getattr(args, "port", None) or env_cfg.port,
        log_level=getattr(args, "log_level", None) or env_cfg.log_level,
        precompress_gzip=env_cfg.precompress_gzip,
        cors_origins=env_cfg.cors_origins,
        reload_token=env_cfg.reload_token,
        hide_paths=env_cfg.hide_paths,
        lazy_build=env_cfg.lazy_build,
    )


def _cmd_build(args: argparse.Namespace) -> int:
    cfg = _config_from_args(args)
    storage = create_storage_backend(cfg)
    builder = CompilerBuilder(
        storage,
        cfg.resolved_cache_dir(),
        layout_engine=cfg.layout_engine,
        parallel_workers=cfg.parallel_workers,
        precompress_gzip=cfg.precompress_gzip,
    )
    report = builder.build(force=args.force)
    print(
        dumps_str(
            {
                "status": "ok",
                "cache_hit": report.cache_hit,
                "full_rebuild": report.full_rebuild,
                "dirty_slugs": report.dirty_slugs,
                "deleted_slugs": report.deleted_slugs,
                "total_slugs": report.total_slugs,
                "elapsed_ms": report.elapsed_ms,
                "global_hash": report.global_hash,
            },
            indent=True,
        )
    )
    return 0


def _cmd_serve(args: argparse.Namespace) -> int:
    import uvicorn

    cfg = _config_from_args(args)
    app = create_app(cfg, auto_build=True)
    report = app.state.last_build_report
    status_label = (
        "LAZY BUILD"
        if cfg.lazy_build and report is None
        else ("CACHE HIT" if (report and report.cache_hit) else "COMPILED")
    )
    ms = report.elapsed_ms if report else 0.0
    print(
        f"[knowgraph-app v{__version__}] {status_label} in {ms:.2f} ms "
        f"| backend={cfg.backend} | http://{cfg.host}:{cfg.port}",
        flush=True,
    )
    uvicorn.run(
        app,
        host=cfg.host,
        port=cfg.port,
        log_level=cfg.log_level,
        proxy_headers=True,
        forwarded_allow_ips="*",
    )
    return 0


def _cmd_audit(args: argparse.Namespace) -> int:
    cfg = _config_from_args(args)
    storage = create_storage_backend(cfg)
    builder = CompilerBuilder(
        storage,
        cfg.resolved_cache_dir(),
        layout_engine=cfg.layout_engine,
        parallel_workers=cfg.parallel_workers,
        precompress_gzip=cfg.precompress_gzip,
    )
    builder.build(force=False)
    reader = CacheReader(cfg.resolved_cache_dir())
    result = reader.get_audit(slug=args.slug, mode=args.mode)
    if args.json:
        print(dumps_str(result, indent=True))
    else:
        if args.slug:
            s = result.get("summary") or {}
            print(
                f"Graph: {args.slug} ({args.mode}) | status={s.get('status')} "
                f"| fail={s.get('fail_count', 0)} warn={s.get('warn_count', 0)} info={s.get('info_count', 0)}"
            )
        else:
            print(
                f"Overall ({args.mode}): status={result['overall_status']} "
                f"| fail={result['fail_count']} warn={result['warn_count']} info={result['info_count']}"
            )
        for f in result.get("findings") or []:
            loc = f"{f.get('origin_file')}:{f.get('origin_line')}" if f.get("origin_file") else f.get("graph_id")
            print(f"  [{f['severity'].upper():4s}] {f['code']} ({loc}) — {f['message']}")
    fail_count = (result.get("summary") or {}).get("fail_count", 0) if args.slug else result.get("fail_count", 0)
    return 1 if (args.strict and fail_count > 0) else 0


def _cmd_validate_delta(args: argparse.Namespace) -> int:
    delta_path: Path = args.delta_file
    if not delta_path.is_file():
        print(f"Error: file not found: {delta_path}", file=sys.stderr)
        return 2
    lines = [loads(ln) for ln in delta_path.read_text(encoding="utf-8").splitlines() if ln.strip()]
    if not lines or lines[0].get("record_type") != "_delta_meta":
        print("Error: line 1 must be a _delta_meta JSON object", file=sys.stderr)
        return 2
    meta = lines[0]
    ops = lines[1:]
    draft = DeltaDraftRequest(
        target_graph=str(meta.get("target_graph") or ""),
        actor=meta.get("actor") if meta.get("actor") in {"user", "gemini", "script"} else "user",
        source_chat=str(meta.get("source_chat") or "cli"),
        summary=str(meta.get("summary") or ""),
        ops=ops,
        auto_canonicalize_symmetric=False,
    )
    res = validate_and_preview_delta(draft)
    print(dumps_str({"valid": res["valid"], "errors": res["errors"], "warnings": res["warnings"]}, indent=True))
    return 0 if res["valid"] else 1


def _cmd_gdrive_auth(args: argparse.Namespace) -> int:
    from knowgraph_app.storage.gdrive import GDriveBackend

    env_cfg = AppConfig.from_env()
    backend = GDriveBackend(
        folder_id=args.gdrive_folder_id if args.gdrive_folder_id is not None else env_cfg.gdrive_folder_id,
        folder_name=args.gdrive_folder_name if args.gdrive_folder_name is not None else env_cfg.gdrive_folder_name,
        credentials_path=args.credentials if args.credentials is not None else env_cfg.gdrive_credentials,
        token_path=args.token if args.token is not None else env_cfg.gdrive_token,
    )
    files = backend.list_files()
    print(
        f"Authenticated read-only Drive access OK. Discovered {len(files)} files "
        f"in '{backend.folder_name}' (folder_id={backend.folder_id})."
    )
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="knowgraph", description="knowgraph-app v2.0 read-only AOT explorer & auditor")
    parser.add_argument("--version", action="version", version=f"knowgraph-app {__version__}")
    sub = parser.add_subparsers(dest="command", required=True)

    p_build = sub.add_parser("build", help="Compile or incrementally update .knowgraph_cache/")
    _add_common_args(p_build)
    p_build.add_argument("--force", action="store_true", help="Wipe and rebuild cache from scratch")
    p_build.set_defaults(func=_cmd_build)

    p_serve = sub.add_parser("serve", help="Start FastAPI server and web explorer UI")
    _add_common_args(p_serve)
    p_serve.add_argument("--host", default=None)
    p_serve.add_argument("--port", type=int, default=None)
    p_serve.add_argument("--watch", action="store_true", help="Watch local root and incrementally recompile")
    p_serve.add_argument("--log-level", default="info")
    p_serve.set_defaults(func=_cmd_serve)

    p_audit = sub.add_parser("audit", help="Run Section 7 hygiene audit and print report")
    _add_common_args(p_audit)
    p_audit.add_argument("--slug", default=None, help="Audit a single graph slug")
    p_audit.add_argument("--mode", choices=["folded", "canonical"], default="folded")
    p_audit.add_argument("--json", action="store_true", help="Output raw JSON report")
    p_audit.add_argument("--strict", action="store_true", help="Exit 1 if any fail-severity finding exists")
    p_audit.set_defaults(func=_cmd_audit)

    p_val = sub.add_parser("validate-delta", help="Validate a local delta .jsonl file against schema v1.1.1")
    p_val.add_argument("delta_file", type=Path, help="Path to delta .jsonl file")
    p_val.set_defaults(func=_cmd_validate_delta)

    p_auth = sub.add_parser("gdrive-auth", help="Run OAuth2 desktop login for read-only Google Drive access")
    p_auth.add_argument("--gdrive-folder-id", default=None)
    p_auth.add_argument("--gdrive-folder-name", default=None)
    p_auth.add_argument("--credentials", type=Path, default=None)
    p_auth.add_argument("--token", type=Path, default=None)
    p_auth.set_defaults(func=_cmd_gdrive_auth)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
