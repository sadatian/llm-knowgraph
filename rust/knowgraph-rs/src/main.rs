//! CLI entrypoint for knowgraph-rs (`serve`, `audit`, `build`).

use clap::{Parser, Subcommand};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::net::TcpListener;
use tracing::{error, info};

use knowgraph_rs::api::{build_http_client, create_router, init_app_state};
use knowgraph_rs::config::{AppConfig, BackendType};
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
    },
    /// Run Section 7 hygiene audit and print JSON summary
    Audit {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long, default_value = "folded")]
        mode: String,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cfg = AppConfig::from_env();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(cfg.log_level.clone()));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let cli = Cli::parse();
    match cli.command {
        Some(Commands::Build { root, backend }) => {
            if let Some(r) = root {
                cfg.root = r;
            }
            if let Some(b) = backend {
                cfg.backend = BackendType::parse(&b);
            }
            let storage = create_storage_backend(&cfg, build_http_client())?;
            let handle = StoreHandle::new(storage, cfg.precompress_gzip);
            let rep = handle.build(true).await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "status": "ok",
                    "total_slugs": rep.total_slugs,
                    "elapsed_ms": rep.elapsed_ms,
                    "global_hash": rep.global_hash,
                    "built_at": rep.built_at,
                }))?
            );
        }
        Some(Commands::Audit {
            root,
            backend,
            mode,
        }) => {
            if let Some(r) = root {
                cfg.root = r;
            }
            if let Some(b) = backend {
                cfg.backend = BackendType::parse(&b);
            }
            let storage = create_storage_backend(&cfg, build_http_client())?;
            let handle = StoreHandle::new(storage, false);
            handle.build(true).await?;
            let store = handle.load().expect("Store built");
            let report = store.get_audit(None, &mode);
            println!("{}", serde_json::to_string_pretty(&report)?);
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

    // Spawn background lazy initial build if enabled
    if cfg.lazy_build {
        if let Some(ref def_ctx) = state.tenant_manager.default_context {
            let st = Arc::clone(&state);
            let handle = Arc::clone(&def_ctx.store_handle);
            tokio::spawn(async move {
                match handle.build(false).await {
                    Ok(rep) => {
                        info!(
                            "Background AOT build ready: {} slug(s) in {:.2} ms",
                            rep.total_slugs, rep.elapsed_ms
                        );
                        st.ready.store(true, Ordering::Relaxed);
                    }
                    Err(e) => {
                        error!("Background initial AOT build failed: {e}");
                        *st.build_error.write() = Some(e.0);
                    }
                }
            });
        }
    }

    // Spawn optional local filesystem watcher
    #[cfg(feature = "watch")]
    if cfg.watch && cfg.backend == BackendType::Local {
        if let Some(ref def_ctx) = state.tenant_manager.default_context {
            let root = cfg.resolved_root();
            let handle = Arc::clone(&def_ctx.store_handle);
            let interval = cfg.watch_interval_ms;
            tokio::spawn(async move {
                knowgraph_rs::engine::watcher::watch_and_recompile(root, handle, interval).await;
            });
        }
    }

    let app = create_router(state);
    let listener = TcpListener::bind(bind_addr).await?;
    info!("knowgraph-rs v{} listening on http://{}", knowgraph_rs::VERSION, bind_addr);

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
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
