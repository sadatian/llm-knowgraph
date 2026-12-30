//! On-demand archive diff analytics backed by `ServedWorkspace`.

use serde_json::{json, Value};
use std::sync::Arc;

use crate::storage::{StorageBackend, StorageError};
use crate::store::workspace_store::ServedWorkspace;

/// Read an archived file from storage and optionally compute its structural diff
/// against the live compiled partition inside `spawn_blocking`.
pub async fn compute_archive_diff(
    storage: &dyn StorageBackend,
    workspace: Arc<ServedWorkspace>,
    filename: &str,
    diff_with_live: bool,
) -> Result<Value, StorageError> {
    let relpath = format!("archive/{filename}");
    let raw_bytes = storage.read_bytes(&relpath).await?;
    let fname = filename.to_string();

    tokio::task::spawn_blocking(move || {
        let text = String::from_utf8_lossy(&raw_bytes);
        let line_count = text.lines().count();
        let preview: String = text.chars().take(12_000).collect();
        let truncated = text.chars().count() > 12_000;
        let diff_val = if diff_with_live && fname.ends_with(".jsonl") {
            workspace.index.diff_archive_bytes(&fname, &raw_bytes)
        } else {
            Value::Null
        };

        json!({
            "filename": fname,
            "size_bytes": raw_bytes.len(),
            "line_count": line_count,
            "preview": preview,
            "truncated": truncated,
            "diff": diff_val,
        })
    })
    .await
    .map_err(|e| StorageError(format!("Archive diff task failed: {e}")))
}
