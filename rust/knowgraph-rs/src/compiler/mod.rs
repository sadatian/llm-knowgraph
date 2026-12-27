//! Pure-Rust AOT compiler pipeline: fingerprint -> parse -> fold -> layout -> audit -> projection.

pub mod audit;
pub mod fingerprint;
pub mod fold;
pub mod layout;
pub mod loader;
pub mod projection;
