//! knowgraph-rs: KnowGraph v5 high-performance read-only knowledge graph server, CLI diagnostics, and MCP server.

pub mod api;
pub mod auth;
pub mod cli;
pub mod config;
pub mod engine;
pub mod mcp;
pub mod metrics;
pub mod storage;
pub mod store;

pub use knowgraph_core::{COMPILER_VERSION, SCHEMA_VERSION};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
