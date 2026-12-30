//! Lock-free in-memory `ServedWorkspace` store and pre-compressed immutable byte artifacts.

pub mod precompressed;
pub mod workspace_store;

pub use workspace_store::{BuildReport, ListRecordsParams, ServedWorkspace, StoreHandle};
