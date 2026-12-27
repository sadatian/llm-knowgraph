//! Fast LocalFSBackend with strict read-only path-traversal and symlink containment protection.

use async_trait::async_trait;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::storage::{FileStat, StorageBackend, StorageError};

const KNOWN_SUBDIRS: &[&str] = &["graphs", "deltas", "archive"];

fn infer_mime(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".jsonl") || lower.ends_with(".ndjson") {
        return "application/jsonl".to_string();
    }
    if lower.ends_with(".json") {
        return "application/json".to_string();
    }
    if lower.ends_with(".txt") {
        return "text/plain".to_string();
    }
    if lower.ends_with(".md") {
        return "text/markdown".to_string();
    }
    "application/octet-stream".to_string()
}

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

    fn safe_resolve(&self, relpath: &str) -> Result<PathBuf, StorageError> {
        let norm = relpath.replace('\\', "/");
        let trimmed = norm.trim_start_matches('/');
        if trimmed.split('/').any(|part| part == "..") {
            return Err(StorageError(format!("Path traversal blocked: {relpath}")));
        }
        let candidate = self.root.join(trimmed);
        // Reject parent traversal components before canonicalize
        if candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(StorageError(format!("Path traversal blocked: {relpath}")));
        }
        let resolved = fs::canonicalize(&candidate)
            .map_err(|_| StorageError(format!("File not found: {relpath}")))?;
        if !resolved.starts_with(&self.root) {
            return Err(StorageError(format!(
                "Resolved path escapes root: {relpath}"
            )));
        }
        Ok(resolved)
    }

    fn entry_within_root(&self, path: &Path) -> bool {
        match fs::symlink_metadata(path) {
            Ok(meta) if !meta.file_type().is_symlink() => true,
            Ok(_) => fs::canonicalize(path)
                .map(|p| p.starts_with(&self.root))
                .unwrap_or(false),
            Err(_) => false,
        }
    }

    fn scan_dir(&self, dir: &Path, prefix: Option<&str>, out: &mut Vec<FileStat>) -> Result<(), StorageError> {
        let entries = fs::read_dir(dir)
            .map_err(|e| StorageError(format!("Failed scanning {}: {e}", dir.display())))?;
        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if !self.entry_within_root(&path) {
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
            let mtime_ns = meta.mtime().saturating_mul(1_000_000_000) + meta.mtime_nsec();
            out.push(FileStat {
                relpath,
                size_bytes: meta.len(),
                mtime_ns,
                checksum: None,
                mime_type: infer_mime(&name),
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
        let mut stats = Vec::new();
        self.scan_dir(&self.root, None, &mut stats)?;
        for subdir in KNOWN_SUBDIRS {
            let sub_path = self.root.join(subdir);
            if sub_path.is_dir() {
                self.scan_dir(&sub_path, Some(subdir), &mut stats)?;
            }
        }
        stats.sort_by(|a, b| a.relpath.cmp(&b.relpath));
        Ok(stats)
    }

    async fn read_bytes(&self, relpath: &str) -> Result<Vec<u8>, StorageError> {
        let path = self.safe_resolve(relpath)?;
        if !path.is_file() {
            return Err(StorageError(format!("File not found: {relpath}")));
        }
        fs::read(&path).map_err(|e| StorageError(format!("Failed reading {relpath}: {e}")))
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
