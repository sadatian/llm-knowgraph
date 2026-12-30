//! Cross-platform read-only LocalFSBackend with symlink containment and batched parallel reads.

use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::storage::{mime_for_path, FileStat, StorageBackend, StorageError};

const KNOWN_SUBDIRS: &[&str] = &["graphs", "deltas", "archive"];

pub struct LocalFSBackend {
    root: PathBuf,
}

impl LocalFSBackend {
    pub fn new(root: impl AsRef<Path>) -> Result<Self, StorageError> {
        let p = root.as_ref();
        if !p.exists() || !p.is_dir() {
            return Err(StorageError(format!(
                "knowledge-graphs root directory not found: {}",
                p.display()
            )));
        }
        let canonical = fs::canonicalize(p)
            .map_err(|e| StorageError(format!("Failed resolving root {}: {e}", p.display())))?;
        Ok(Self { root: canonical })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn safe_resolve_from(root: &Path, relpath: &str) -> Result<PathBuf, StorageError> {
        let norm = relpath.replace('\\', "/");
        let trimmed = norm.trim_start_matches('/');
        if trimmed.split('/').any(|part| part == "..") {
            return Err(StorageError(format!("Path traversal blocked: {relpath}")));
        }
        let candidate = root.join(trimmed);
        if candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(StorageError(format!("Path traversal blocked: {relpath}")));
        }
        let resolved = fs::canonicalize(&candidate)
            .map_err(|_| StorageError(format!("File not found: {relpath}")))?;
        if !resolved.starts_with(root) {
            return Err(StorageError(format!(
                "Resolved path escapes root: {relpath}"
            )));
        }
        Ok(resolved)
    }

    fn entry_within_root_of(root: &Path, path: &Path) -> bool {
        match fs::symlink_metadata(path) {
            Ok(meta) if !meta.file_type().is_symlink() => true,
            Ok(_) => fs::canonicalize(path)
                .map(|p| p.starts_with(root))
                .unwrap_or(false),
            Err(_) => false,
        }
    }

    fn scan_dir_from(
        root: &Path,
        dir: &Path,
        prefix: Option<&str>,
        out: &mut Vec<FileStat>,
    ) -> Result<(), StorageError> {
        let entries = fs::read_dir(dir)
            .map_err(|e| StorageError(format!("Failed scanning {}: {e}", dir.display())))?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if !Self::entry_within_root_of(root, &path) {
                continue;
            }
            let meta = match fs::metadata(&path) {
                Ok(m) if m.is_file() => m,
                _ => continue,
            };
            let relpath = match prefix {
                Some(p) => format!("{p}/{name}"),
                None => name.clone(),
            };
            // Cross-platform mtime in nanoseconds (no std::os::unix dependency).
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
                .unwrap_or(0);
            out.push(FileStat {
                relpath,
                size_bytes: meta.len(),
                mtime_ns,
                checksum: None,
                mime_type: mime_for_path(&name).to_string(),
                file_id: None,
                duplicate_count: 1,
            });
        }
        Ok(())
    }
}

#[async_trait]
impl StorageBackend for LocalFSBackend {
    fn backend_name(&self) -> &'static str {
        "local"
    }

    async fn list_files(&self) -> Result<Vec<FileStat>, StorageError> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let mut stats = Vec::new();
            Self::scan_dir_from(&root, &root, None, &mut stats)?;
            for subdir in KNOWN_SUBDIRS {
                let sub_path = root.join(subdir);
                if sub_path.is_dir() {
                    Self::scan_dir_from(&root, &sub_path, Some(subdir), &mut stats)?;
                }
            }
            stats.sort_by(|a, b| a.relpath.cmp(&b.relpath));
            Ok(stats)
        })
        .await
        .map_err(|e| StorageError(format!("LocalFS list_files worker failed: {e}")))?
    }

    async fn read_bytes(&self, relpath: &str) -> Result<Vec<u8>, StorageError> {
        let root = self.root.clone();
        let rel = relpath.to_string();
        tokio::task::spawn_blocking(move || {
            let path = Self::safe_resolve_from(&root, &rel)?;
            if !path.is_file() {
                return Err(StorageError(format!("File not found: {rel}")));
            }
            fs::read(&path).map_err(|e| StorageError(format!("Failed reading {rel}: {e}")))
        })
        .await
        .map_err(|e| StorageError(format!("LocalFS read_bytes worker failed: {e}")))?
    }

    async fn read_bytes_batch(
        &self,
        relpaths: &[String],
    ) -> Result<HashMap<String, Vec<u8>>, StorageError> {
        let root = self.root.clone();
        let paths = relpaths.to_vec();
        tokio::task::spawn_blocking(move || {
            let mut out = HashMap::with_capacity(paths.len());
            for rel in paths {
                let path = Self::safe_resolve_from(&root, &rel)?;
                if !path.is_file() {
                    return Err(StorageError(format!("File not found: {rel}")));
                }
                let bytes = fs::read(&path)
                    .map_err(|e| StorageError(format!("Failed reading {rel}: {e}")))?;
                out.insert(rel, bytes);
            }
            Ok(out)
        })
        .await
        .map_err(|e| StorageError(format!("LocalFS batch read worker failed: {e}")))?
    }

    fn describe(&self) -> Value {
        json!({
            "backend": "local",
            "root": self.root.to_string_lossy(),
            "read_only": true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_local_fs_blocks_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("schema.json"), b"{}").unwrap();
        let backend = LocalFSBackend::new(tmp.path()).unwrap();
        assert!(backend.read_bytes("../etc/passwd").await.is_err());
        assert!(backend.read_bytes("graphs/../../etc/passwd").await.is_err());
        let files = backend.list_files().await.unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].relpath, "schema.json");
        assert_eq!(files[0].mime_type, "application/json");
    }
}
