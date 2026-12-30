//! Strictly read-only storage backends (LocalFS, async HTTP/2 Google Drive, and concurrent GitHub Trees/Raw API).

pub mod gdrive;
pub mod github;
pub mod local_fs;

use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::config::{AppConfig, BackendType};

#[derive(Debug, Clone)]
pub enum StorageErrorKind {
    NotFound,
    Upstream,
    Forbidden,
    InvalidPath,
}

#[derive(Debug, Clone)]
pub struct StorageError(pub String);

impl StorageError {
    pub fn is_not_found(&self) -> bool {
        let low = self.0.to_ascii_lowercase();
        low.contains("not found") || low.contains("http 404")
    }

    pub fn is_forbidden(&self) -> bool {
        let low = self.0.to_ascii_lowercase();
        low.contains("traversal") || low.contains("escapes root") || low.contains("http 403")
    }
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StorageError {}

pub use knowgraph_core::schema::FileStat;

/// Shared MIME inference across LocalFS and GitHub backends.
pub fn mime_for_path(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".jsonl") || lower.ends_with(".ndjson") {
        "application/x-ndjson"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".txt") {
        "text/plain"
    } else if lower.ends_with(".md") {
        "text/markdown"
    } else {
        "application/octet-stream"
    }
}

/// Slice 1-indexed lines from raw UTF-8 bytes without collecting the entire file unnecessarily.
pub fn slice_lines(
    raw: &[u8],
    line_start: usize,
    line_end: Option<usize>,
) -> (Vec<(usize, String)>, usize) {
    let text = String::from_utf8_lossy(raw);
    let start = line_start.max(1);
    let max_end = line_end.map(|e| start.max(e));
    let mut sliced = Vec::new();
    let mut total = 0usize;
    for line in text.lines() {
        total += 1;
        if total >= start && max_end.is_none_or(|e| total <= e) {
            sliced.push((total, line.to_string()));
        }
    }
    (sliced, total)
}

#[async_trait]
pub trait StorageBackend: Send + Sync {
    fn backend_name(&self) -> &'static str;
    async fn list_files(&self) -> Result<Vec<FileStat>, StorageError>;
    async fn read_bytes(&self, relpath: &str) -> Result<Vec<u8>, StorageError>;

    async fn read_bytes_batch(
        &self,
        relpaths: &[String],
    ) -> Result<HashMap<String, Vec<u8>>, StorageError> {
        let mut out = HashMap::with_capacity(relpaths.len());
        for rp in relpaths {
            out.insert(rp.clone(), self.read_bytes(rp).await?);
        }
        Ok(out)
    }

    async fn read_lines(
        &self,
        relpath: &str,
        line_start: usize,
        line_end: Option<usize>,
    ) -> Result<(Vec<(usize, String)>, usize), StorageError> {
        let raw = self.read_bytes(relpath).await?;
        Ok(slice_lines(&raw, line_start, line_end))
    }

    fn describe(&self) -> Value;
}

pub fn create_storage_backend(
    config: &AppConfig,
    http_client: reqwest::Client,
) -> Result<Arc<dyn StorageBackend>, StorageError> {
    match config.backend {
        BackendType::Local => {
            let backend = local_fs::LocalFSBackend::new(config.resolved_root())?;
            Ok(Arc::new(backend))
        }
        BackendType::GDrive => {
            let backend = gdrive::GDriveBackend::from_config(config, http_client)?;
            Ok(Arc::new(backend))
        }
        BackendType::GitHub => {
            let backend = github::GitHubStorageBackend::from_config(config, http_client)?;
            Ok(Arc::new(backend))
        }
    }
}
