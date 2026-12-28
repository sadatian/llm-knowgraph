//! Strictly read-only storage backends (LocalFS, async HTTP/2 Google Drive, and GitHub Trees/Blobs).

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
pub struct StorageError(pub String);

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StorageError {}

/// Metadata for a single file in knowledge-graphs/.
#[derive(Debug, Clone)]
pub struct FileStat {
    pub relpath: String,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub checksum: Option<String>,
    pub mime_type: String,
    pub file_id: Option<String>,
    pub duplicate_count: usize,
}

impl FileStat {
    pub fn fingerprint_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            self.relpath,
            self.size_bytes,
            self.mtime_ns,
            self.checksum.as_deref().unwrap_or(""),
            self.mime_type,
            self.duplicate_count
        )
    }
}

/// Slice 1-indexed lines from raw UTF-8 bytes matching Python's StorageBackend.read_lines.
pub fn slice_lines(
    raw: &[u8],
    line_start: usize,
    line_end: Option<usize>,
) -> (Vec<(usize, String)>, usize) {
    let text = String::from_utf8_lossy(raw);
    let all_lines: Vec<&str> = text.lines().collect();
    let total = all_lines.len();
    if total == 0 {
        return (Vec::new(), 0);
    }
    let start = line_start.max(1);
    let end = match line_end {
        Some(e) => total.min(start.max(e)),
        None => total,
    };
    if start > total {
        return (Vec::new(), total);
    }
    let sliced = (start..=end)
        .map(|idx| (idx, all_lines[idx - 1].to_string()))
        .collect();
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
