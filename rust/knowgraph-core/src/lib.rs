//! Pure-Rust, WASM-friendly core surface for KnowGraph client-side local mode.
//!
//! Contains zero runtime/network dependencies (`axum`, `tokio`, `reqwest`) so it
//! can be compiled cleanly for `wasm32-unknown-unknown`.

pub mod compiler;
pub mod delta_studio;
pub mod models;
pub mod record_ext;
#[cfg(feature = "wasm")]
pub mod wasm;

pub use record_ext::RecordExt;

/// Crate name exposed to host environments.
pub const CORE_NAME: &str = "knowgraph-core";

/// Crate semantic version from `Cargo.toml`.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Deterministic AOT compiler schema/fingerprint version shared with `knowgraph-rs`.
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Lightweight metadata describing the local-mode core engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreMetadata {
    pub name: &'static str,
    pub version: &'static str,
    pub local_mode: bool,
}

/// Returns metadata for the `knowgraph-core` engine.
pub fn metadata() -> CoreMetadata {
    CoreMetadata {
        name: CORE_NAME,
        version: CORE_VERSION,
        local_mode: true,
    }
}

/// Minimal graph node projection used by client-side local mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeProjection {
    pub id: String,
    pub label: String,
    pub path: String,
}

impl NodeProjection {
    /// Constructs a new `NodeProjection`.
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        path: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            path: path.into(),
        }
    }
}

/// Projects a relative file path inside `knowledge-graphs/` into a `NodeProjection`.
pub fn project_graph_file(relative_path: &str) -> Option<NodeProjection> {
    let trimmed = relative_path.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }

    let file_name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let label = file_name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(file_name);

    if label.is_empty() {
        return None;
    }

    Some(NodeProjection::new(trimmed, label, trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_reports_local_mode() {
        let meta = metadata();
        assert_eq!(meta.name, CORE_NAME);
        assert_eq!(meta.version, CORE_VERSION);
        assert!(meta.local_mode);
    }

    #[test]
    fn project_graph_file_extracts_label_and_normalizes_path() {
        let node = project_graph_file("/knowledge-graphs/sample.json").expect("valid path");
        assert_eq!(node.id, "knowledge-graphs/sample.json");
        assert_eq!(node.label, "sample");
        assert_eq!(node.path, "knowledge-graphs/sample.json");
    }

    #[test]
    fn project_graph_file_rejects_empty_paths() {
        assert!(project_graph_file("").is_none());
        assert!(project_graph_file("   ").is_none());
        assert!(project_graph_file("/").is_none());
    }
}
