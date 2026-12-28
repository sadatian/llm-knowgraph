//! knowgraph-rs: High-performance read-only AOT explorer, auditor, and Delta Draft Studio.

pub mod api;
pub mod auth;
pub mod cli;
pub mod compiler;
pub mod config;
pub mod engine;
pub mod mcp;
pub mod metrics;
pub mod models;
pub mod storage;
pub mod store;

pub const VERSION: &str = "3.0.0";
pub const COMPILER_VERSION: &str = "3.0.0";
pub const SUPPORTED_SCHEMA_PREFIX: &str = "1.1";
