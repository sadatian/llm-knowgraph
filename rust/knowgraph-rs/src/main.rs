//! CLI entrypoint for knowgraph-rs (`serve`, `audit`, `build`, `validate-delta`, `mcp`).

use clap::{Parser, Subcommand};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tracing::info;

use knowgraph_rs::api::{build_http_client, create_router, init_app_state};
use knowgraph_rs::cli::audit::{format_audit_report, should_fail, AuditFormat, FailOn};
use knowgraph_rs::compiler::loader::parse_delta_jsonl;
use knowgraph_rs::config::{AppConfig, BackendType};
use knowgraph_rs::engine::delta_studio::validate_and_preview_delta;
use knowgraph_rs::mcp::McpArgs;
use knowgraph_rs::models::{DeltaActor, DeltaDraftRequest};
use knowgraph_rs::storage::create_storage_backend;
use knowgraph_rs::store::compiled::StoreHandle;

#[derive(Parser)]
#[command(name = "knowgraph-rs", version = knowgraph_rs::VERSION, about = "High-performance read-only AOT explorer & auditor for knowledge-graphs/")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the HTTP server (default when invoked without subcommand)
    Serve {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        static_dir: Option<PathBuf>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        watch: bool,
        #[arg(long)]
        lazy_build: bool,
    },
    /// Run AOT compilation and print build telemetry
    Build {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        force: bool,
    },
    /// Run Section 7 hygiene audit and print text, JSON, or SARIF 2.1.0 output
    Audit {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long, default_value = "folded")]
        mode: String,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        ci: bool,
        #[arg(long, value_enum, default_value_t = AuditFormat::Json)]
        format: AuditFormat,
        #[arg(long, value_enum)]
        fail_on: Option<FailOn>,
        #[arg(long)]
        force: bool,
    },
    /// Run the read-only MCP server (`stdio` or Streamable HTTP transport)
    Mcp {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long, default_value = "stdio")]
        transport: String,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8421)]
        port: u16,
    },
    /// Validate a local delta JSONL file against a compiled graph without starting HTTP
    ValidateDelta {
        /// Optional positional path to the delta JSONL file (alternative to --file / --delta)
        file_pos: Option<PathBuf>,
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long, alias = "delta")]
        file: Option<PathBuf>,
        /// Exit non-zero on validation warnings as well as errors
        #[arg(long, default_value_t = false)]
        strict: bool,
    },
}

fn init_tracing(cfg: &AppConfig, to_stderr: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(cfg.log_level.clone()));
    let log_format = std::env::var("KNOWGRAPH_LOG_FORMAT")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            if cfg.headless {
                "json".to_string()
            } else {
                "pretty".to_string()
            }
        });
    if log_format == "json" {
        if to_stderr {
            tracing_subscriber::fmt()
                .json()
                .with_writer(std::io::stderr)
                .with_env_filter(filter)
                .init();
        } else {
            tracing_subscriber::fmt()
                .json()
                .with_env_filter(filter)
                .init();
        }
    } else if to_stderr {
        tracing_subscriber::fmt()
            .pretty()
            .with_writer(std::io::stderr)
            .with_env_filter(filter)
            .init();
    } else {
        tracing_subscriber::fmt()
            .pretty()
            .with_env_filter(filter)
            .init();
    }
}

fn audit_fail_count(report: &serde_json::Value, has_slug: bool) -> u64 {
    if has_slug {
        report["summary"]["fail_count"].as_u64().unwrap_or(0)
    } else {
        report["fail_count"].as_u64().unwrap_or(0)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cfg = AppConfig::from_env();
    let cli = Cli::parse();

    // Reserve stdout strictly for machine-readable outputs (MCP JSON-RPC, SARIF, JSON).
    let to_stderr = !matches!(cli.command, None | Some(Commands::Serve { .. }));
    init_tracing(&cfg, to_stderr);

    match cli.command {
        Some(Commands::Build {
            root,
            backend,
            slug,
            strict,
            force,
        }) => {
            if let Some(r) = root {
                cfg.root = r;
            }
            if let Some(b) = backend {
                cfg.backend = BackendType::parse(&b);
            }
            let storage = create_storage_backend(&cfg, build_http_client())?;
            let handle = StoreHandle::new(storage, cfg.precompress_gzip);
            let rep = handle.build(force).await?;
            let store = handle.load().expect("Store built");
            if let Some(ref s) = slug {
                if !store.slugs.contains_key(s) {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "status": "error",
                            "detail": format!("Slug '{s}' not found in compiled store"),
                        }))?
                    );
                    std::process::exit(1);
                }
            }
            let mut out = serde_json::json!({
                "status": "ok",
                "total_slugs": rep.total_slugs,
                "elapsed_ms": rep.elapsed_ms,
                "global_hash": rep.global_hash,
                "built_at": rep.built_at,
                "slug": slug,
                "force": force,
            });
            let mut fail_count = 0u64;
            if strict {
                let audit = store.get_audit(slug.as_deref(), "folded");
                fail_count = audit_fail_count(&audit, slug.is_some());
                out["strict_fail_count"] = serde_json::json!(fail_count);
                if fail_count > 0 {
                    out["status"] = serde_json::json!("fail");
                }
            }
            println!("{}", serde_json::to_string_pretty(&out)?);
            if strict && fail_count > 0 {
                std::process::exit(1);
            }
        }
        Some(Commands::Audit {
            root,
            backend,
            mode,
            slug,
            strict,
            ci,
            format,
            fail_on,
            force,
        }) => {
            if let Some(r) = root {
                cfg.root = r;
            }
            if let Some(b) = backend {
                cfg.backend = BackendType::parse(&b);
            }
            let storage = create_storage_backend(&cfg, build_http_client())?;
            let handle = StoreHandle::new(storage, false);
            handle.build(force).await?;
            let store = handle.load().expect("Store built");
            let report = store.get_audit(slug.as_deref(), &mode);
            let has_slug = slug.is_some();
            println!("{}", format_audit_report(&report, format, has_slug));
            if has_slug && report["summary"].is_null() {
                std::process::exit(1);
            }
            let enforce = strict || ci || fail_on.is_some();
            let effective_fail_on = fail_on.unwrap_or(FailOn::Error);
            if should_fail(&report, has_slug, effective_fail_on, enforce) {
                std::process::exit(1);
            }
        }
        Some(Commands::Mcp {
            root,
            backend,
            transport,
            host,
            port,
        }) => {
            let args = McpArgs {
                root: root.unwrap_or(cfg.root),
                backend: backend
                    .as_deref()
                    .map(BackendType::parse)
                    .unwrap_or(cfg.backend),
                transport,
                host,
                port,
            };
            knowgraph_rs::mcp::run(args).await?;
        }
        Some(Commands::ValidateDelta {
            file_pos,
            root,
            backend,
            slug,
            file,
            strict,
        }) => {
            let file = file
                .or(file_pos)
                .ok_or("validate-delta requires a delta file path (positional or --file <PATH>)")?;
            if let Some(r) = root {
                cfg.root = r;
            }
            if let Some(b) = backend {
                cfg.backend = BackendType::parse(&b);
            }
            let raw = std::fs::read(&file)?;
            let file_display = file.display().to_string();
            let slug_hint = slug.as_deref().unwrap_or("");
            let parsed = parse_delta_jsonl(slug_hint, &file_display, &raw);

            let storage = create_storage_backend(&cfg, build_http_client())?;
            let handle = StoreHandle::new(storage, false);
            handle.build(false).await?;
            let store = handle.load().expect("Store built");

            let meta = parsed.meta.as_ref().map(|m| &m.data);
            let target_graph = slug
                .clone()
                .or_else(|| {
                    meta.and_then(|m| m.get("target_graph"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or_default();
            let actor = match meta
                .and_then(|m| m.get("actor"))
                .and_then(|v| v.as_str())
                .unwrap_or("user")
            {
                "gemini" => DeltaActor::Gemini,
                "script" => DeltaActor::Script,
                _ => DeltaActor::User,
            };
            let source_chat = meta
                .and_then(|m| m.get("source_chat"))
                .and_then(|v| v.as_str())
                .unwrap_or("knowgraph-rs:cli")
                .to_string();
            let summary = meta
                .and_then(|m| m.get("summary"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let ops: Vec<serde_json::Value> = parsed
                .ops
                .iter()
                .map(|r| serde_json::Value::Object(r.data.clone()))
                .collect();

            let draft = DeltaDraftRequest {
                target_graph: target_graph.clone(),
                actor,
                source_chat,
                summary,
                ops,
                auto_canonicalize_symmetric: false,
            };

            let result = validate_and_preview_delta(&draft, &store);
            let mut errors: Vec<serde_json::Value> = parsed
                .parse_errors
                .iter()
                .map(|e| {
                    serde_json::json!({
                        "index": -1,
                        "line": e.line_no,
                        "field": "jsonl",
                        "message": e.error,
                    })
                })
                .collect();
            if parsed.meta.is_none() {
                errors.push(serde_json::json!({
                    "index": -1,
                    "line": 1,
                    "field": "_delta_meta",
                    "message": "Missing _delta_meta header record",
                }));
            }
            if let Some(arr) = result["errors"].as_array() {
                errors.extend(arr.iter().cloned());
            }
            let warnings = result["warnings"].as_array().cloned().unwrap_or_default();
            let valid = errors.is_empty();

            let output = serde_json::json!({
                "valid": valid,
                "strict": strict,
                "file": file_display,
                "target_graph": target_graph,
                "op_count": parsed.ops.len(),
                "error_count": errors.len(),
                "warning_count": warnings.len(),
                "errors": errors,
                "warnings": warnings,
                "dry_run": result["dry_run"],
                "preview": result["preview"],
            });
            println!("{}", serde_json::to_string_pretty(&output)?);
            if !valid || (strict && !warnings.is_empty()) {
                std::process::exit(1);
            }
        }
        Some(Commands::Serve {
            root,
            static_dir,
            backend,
            host,
            port,
            watch,
            lazy_build,
        }) => {
            if let Some(r) = root {
                cfg.root = r;
            }
            if let Some(s) = static_dir {
                cfg.static_dir = Some(s);
            }
            if let Some(b) = backend {
                cfg.backend = BackendType::parse(&b);
            }
            if let Some(h) = host {
                cfg.host = h;
            }
            if let Some(p) = port {
                cfg.port = p;
            }
            if watch {
                cfg.watch = true;
            }
            if lazy_build {
                cfg.lazy_build = true;
            }
            run_server(cfg).await?;
        }
        None => {
            run_server(cfg).await?;
        }
    }
    Ok(())
}

async fn run_server(cfg: AppConfig) -> Result<(), Box<dyn std::error::Error>> {
    let bind_addr: SocketAddr = format!("{}:{}", cfg.host, cfg.port).parse()?;
    let state = init_app_state(cfg.clone(), true).await;

    // Spawn background lazy initial build if enabled (with Cloud ADC auth_required fallback)
    if cfg.lazy_build && state.tenant_manager.has_default_context() {
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            knowgraph_rs::api::run_lazy_initial_build(st).await;
        });
    }

    // Spawn optional local filesystem watcher
    #[cfg(feature = "watch")]
    if cfg.watch && cfg.backend == BackendType::Local {
        if let Some(def_ctx) = state.tenant_manager.default_context() {
            let root = cfg.resolved_root();
            let handle = Arc::clone(&def_ctx.store_handle);
            let interval = cfg.watch_interval_ms;
            tokio::spawn(async move {
                knowgraph_rs::engine::watcher::watch_and_recompile(root, handle, interval).await;
            });
        }
    }

    // Spawn periodic background session & idle tenant reaper (60s interval), wired to graceful shutdown
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let reaper_state = Arc::clone(&state);
    let reaper_handle = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await; // consume immediate first tick
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    reaper_state.session_manager.prune_expired_sessions();
                    reaper_state.tenant_manager.reap_idle();
                }
                _ = shutdown_rx.changed() => {
                    break;
                }
            }
        }
    });

    let app = create_router(state);
    let listener = TcpListener::bind(bind_addr).await?;
    info!("knowgraph-rs v{} listening on http://{}", knowgraph_rs::VERSION, bind_addr);

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    })
    .await?;
    let _ = reaper_handle.await;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    info!("Shutting down knowgraph-rs cleanly");
}
