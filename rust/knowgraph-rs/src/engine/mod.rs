//! On-demand archive diff analytics and optional local filesystem watcher.

pub mod analytics;
#[cfg(feature = "watch")]
pub mod watcher;
