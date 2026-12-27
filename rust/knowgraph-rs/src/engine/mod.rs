//! On-demand graph analytics, Delta Draft Studio, and optional local filesystem watcher.

pub mod analytics;
pub mod delta_studio;
#[cfg(feature = "watch")]
pub mod watcher;
