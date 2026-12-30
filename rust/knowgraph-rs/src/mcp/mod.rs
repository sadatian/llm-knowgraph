//! Strictly read-only Model Context Protocol (MCP) server for `knowgraph-rs`.
//!
//! Exposes 7 in-memory read-only tools over either stdio (default) or Streamable HTTP
//! transports, sharing a single JSON-RPC 2.0 dispatcher with zero write-back.

pub mod http;
pub mod stdio;
pub mod tools;

use std::path::PathBuf;
use std::sync::Arc;

use crate::config::{AppConfig, BackendType};
use crate::storage::create_storage_backend;
use crate::store::workspace_store::StoreHandle;

pub use tools::{handle_jsonrpc_message, tool_definitions, MCP_PROTOCOL_VERSION};

/// CLI/runtime arguments for `knowgraph-rs mcp`.
#[derive(Debug, Clone)]
pub struct McpArgs {
    pub root: PathBuf,
    pub backend: BackendType,
    pub transport: String, // "stdio" | "http"
    pub host: String,      // default "127.0.0.1"
    pub port: u16,         // default 8421
}

impl Default for McpArgs {
    fn default() -> Self {
        Self {
            root: PathBuf::from("./knowledge-graphs"),
            backend: BackendType::Local,
            transport: "stdio".to_string(),
            host: "127.0.0.1".to_string(),
            port: 8421,
        }
    }
}

/// Compile the read-only knowledge graph store and run the selected MCP transport.
pub async fn run(args: McpArgs) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = AppConfig {
        root: args.root.clone(),
        backend: args.backend,
        headless: true,
        precompress_gzip: false,
        ..AppConfig::from_env()
    };

    let http_client = reqwest::Client::builder().build()?;
    let storage = create_storage_backend(&cfg, http_client)?;
    let store_handle = StoreHandle::new(storage, false);
    let report = store_handle.build(true).await?;
    tracing::info!(
        total_partitions = report.total_partitions,
        elapsed_ms = report.elapsed_ms,
        backend = cfg.backend.as_str(),
        "Compiled read-only workspace for MCP server"
    );

    let workspace: Arc<_> = store_handle
        .load()
        .ok_or("Store compilation succeeded without producing a snapshot")?;

    match args.transport.trim().to_ascii_lowercase().as_str() {
        "stdio" => stdio::serve_stdio(workspace).await,
        "http" => http::serve_http(workspace, &args.host, args.port, &cfg).await,
        other => Err(format!(
            "Unsupported MCP transport '{other}': expected 'stdio' or 'http'"
        )
        .into()),
    }
}
