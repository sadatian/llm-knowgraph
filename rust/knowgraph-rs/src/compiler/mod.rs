//! Pure-Rust AOT compiler pipeline: fingerprint -> parse -> fold -> layout -> audit -> projection.
//! Re-exported from `knowgraph-core`.

pub use knowgraph_core::compiler::{audit, fingerprint, fold, layout, loader, projection};
