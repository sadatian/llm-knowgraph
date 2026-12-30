//! CLI entrypoint for knowgraph-rs v5 (`serve`, `build`, `audit`, `mcp`).

use clap::{Parser, Subcommand};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tracing::info;

use knowgraph_rs::api::{build_http_client, create_router, init_app_state};
use knowgraph_rs::cli::audit::{
    count_failures, format_audit_report, should_fail, AuditFormat, FailOn,
};
use knowgraph_rs::config::{AppConfig, BackendType};
use knowgraph_rs::mcp::McpArgs;
use knowgraph_rs::storage::create_storage_backend;
use knowgraph_rs::store::workspace_store::StoreHandle;

#[derive(Parser)]
#[command(
    name = "knowgraph-rs",
    version = knowgraph_rs::VERSION,
    about = "KnowGraph v5 — high-performance read-only knowledge graph server, diagnostics CLI, and MCP server"
)]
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
    /// Compile the workspace and print build telemetry
    Build {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long, alias = "graph")]
        slug: Option<String>,
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        force: bool,
    },
    /// Run workspace diagnostics and print text, JSON, or SARIF 2.1.0 output
    Audit {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long, alias = "graph")]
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
}

fn init_tracing(cfg: &AppConfig, to_stderr: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(cfg.log_level.clone()));
    let log_format = cfg
        .log_format
        .as_deref()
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
            let ws = handle.load().expect("Workspace built");
            if let Some(ref s) = slug {
                if !ws.index.partitions.contains_key(s) {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "status": "error",
                            "detail": format!("Graph '{s}' not found in compiled workspace"),
                        }))?
                    );
                    std::process::exit(1);
                }
            }
            let mut out = serde_json::json!({
                "status": "ok",
                "total_partitions": rep.total_partitions,
                "elapsed_ms": rep.elapsed_ms,
                "global_hash": rep.global_hash,
                "built_at": rep.built_at,
                "graph_id": slug,
                "force": force,
            });
            let mut fail_count = 0u64;
            if strict {
                if let Some(diag) = ws.index.diagnostics_for(slug.as_deref()) {
                    fail_count = count_failures(&diag);
                    out["strict_fail_count"] = serde_json::json!(fail_count);
                    if fail_count > 0 {
                        out["status"] = serde_json::json!("fail");
                    }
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
            let ws = handle.load().expect("Workspace built");
            let Some(report) = ws.index.diagnostics_for(slug.as_deref()) else {
                eprintln!(
                    "Graph '{}' not found in workspace",
                    slug.as_deref().unwrap_or("")
                );
                std::process::exit(1);
            };
            println!("{}", format_audit_report(&report, format));
            let enforce = strict || ci || fail_on.is_some();
            let effective_fail_on = fail_on.unwrap_or(FailOn::Error);
            if should_fail(&report, effective_fail_on, enforce) {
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

    if cfg.lazy_build && state.tenant_manager.has_default_context() {
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            knowgraph_rs::api::run_lazy_initial_build(st).await;
        });
    }

    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);

    #[cfg(feature = "watch")]
    let watcher_handle = if cfg.watch && cfg.backend == BackendType::Local {
        state.tenant_manager.default_context().map(|def_ctx| {
            let root = cfg.resolved_root();
            let handle = Arc::clone(&def_ctx.store_handle);
            let interval = cfg.watch_interval_ms;
            let wrx = shutdown_rx.clone();
            tokio::spawn(async move {
                knowgraph_rs::engine::watcher::watch_and_recompile(root, handle, interval, wrx)
                    .await;
            })
        })
    } else {
        None
    };

    let reaper_state = Arc::clone(&state);
    let reaper_handle = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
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
    #[cfg(feature = "watch")]
    if let Some(wh) = watcher_handle {
        let _ = wh.await;
    }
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
