//! knowgraph-rs: High-performance read-only AOT explorer, auditor, and Delta Draft Studio.

pub mod api;
pub mod auth;
pub mod cli;
pub mod compiler;
pub mod config;
pub mod engine;
pub mod mcp;
pub mod metrics;
pub mod storage;
pub mod store;

pub use knowgraph_core::models;
pub use knowgraph_core::COMPILER_VERSION;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SUPPORTED_SCHEMA_PREFIX: &str = "1.1";
