//! Strictly read-only GitHub repository storage backend using Git Trees + Blobs API.
//! Fingerprints files by Git blob SHA so unchanged commits require zero blob reads.

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::config::AppConfig;
use crate::storage::{FileStat, StorageBackend, StorageError};

#[derive(Clone, Debug)]
struct CachedTree {
    commit_sha: String,
    files: Vec<FileStat>,
    blob_shas: HashMap<String, String>,
}

/// Read-only `StorageBackend` backed by a GitHub repository's `knowledge-graphs/` directory.
pub struct GitHubStorageBackend {
    client: reqwest::Client,
    owner: String,
    repo: String,
    git_ref: String,
    root_prefix: String,
    api_base: String,
    token: Option<String>,
    tree_cache: Arc<RwLock<Option<CachedTree>>>,
}

fn percent_encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn infer_mime_type(relpath: &str) -> &'static str {
    let lower = relpath.to_ascii_lowercase();
    if lower.ends_with(".jsonl") {
        "application/x-ndjson"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".md") {
        "text/markdown"
    } else {
        "application/octet-stream"
    }
}

impl GitHubStorageBackend {
    pub fn new(
        client: reqwest::Client,
        owner: impl Into<String>,
        repo: impl Into<String>,
        git_ref: impl Into<String>,
        root_prefix: impl Into<String>,
        token: Option<String>,
    ) -> Self {
        let prefix = root_prefix
            .into()
            .trim_matches('/')
            .to_string();
        Self {
            client,
            owner: owner.into(),
            repo: repo.into(),
            git_ref: git_ref.into(),
            root_prefix: prefix,
            api_base: "https://api.github.com".to_string(),
            token,
            tree_cache: Arc::new(RwLock::new(None)),
        }
    }

    pub fn from_config(config: &AppConfig, client: reqwest::Client) -> Result<Self, StorageError> {
        let owner = config
            .github_owner
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                StorageError(
                    "GitHub backend requires KNOWGRAPH_GITHUB_OWNER to be configured".to_string(),
                )
            })?
            .to_string();
        let repo = config
            .github_repo
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                StorageError(
                    "GitHub backend requires KNOWGRAPH_GITHUB_REPO to be configured".to_string(),
                )
            })?
            .to_string();
        let git_ref = if config.github_ref.trim().is_empty() {
            "main".to_string()
        } else {
            config.github_ref.trim().to_string()
        };
        let mut backend = Self::new(
            client,
            owner,
            repo,
            git_ref,
            config.github_prefix.clone(),
            config.github_token.clone(),
        );
        if let Some(api_base) = config
            .github_api_base
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            backend = backend.with_api_base(api_base);
        }
        Ok(backend)
    }

    pub fn with_api_base(mut self, api_base: impl Into<String>) -> Self {
        self.api_base = api_base.into().trim_end_matches('/').to_string();
        self
    }

    fn apply_headers(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let req = req
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", concat!("knowgraph-rs/", env!("CARGO_PKG_VERSION")))
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(ref tok) = self.token {
            req.bearer_auth(tok)
        } else {
            req
        }
    }

    async fn fetch_commit_sha(&self) -> Result<String, StorageError> {
        let url = format!(
            "{}/repos/{}/{}/commits/{}",
            self.api_base,
            percent_encode_segment(&self.owner),
            percent_encode_segment(&self.repo),
            percent_encode_segment(&self.git_ref),
        );
        let resp = self
            .apply_headers(self.client.get(&url))
            .send()
            .await
            .map_err(|e| StorageError(format!("GitHub commit lookup failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(StorageError(format!(
                "GitHub commit lookup HTTP {}",
                resp.status()
            )));
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| StorageError(format!("GitHub commit JSON error: {e}")))?;
        body.get("sha")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| StorageError("GitHub commit response missing sha".to_string()))
    }

    async fn ensure_tree(&self) -> Result<CachedTree, StorageError> {
        let sha = self.fetch_commit_sha().await?;
        if let Some(cached) = self.tree_cache.read().await.as_ref() {
            if cached.commit_sha == sha {
                return Ok(cached.clone());
            }
        }
        let url = format!(
            "{}/repos/{}/{}/git/trees/{}?recursive=1",
            self.api_base,
            percent_encode_segment(&self.owner),
            percent_encode_segment(&self.repo),
            percent_encode_segment(&sha),
        );
        let resp = self
            .apply_headers(self.client.get(&url))
            .send()
            .await
            .map_err(|e| StorageError(format!("GitHub tree fetch failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(StorageError(format!(
                "GitHub tree fetch HTTP {}",
                resp.status()
            )));
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| StorageError(format!("GitHub tree JSON error: {e}")))?;
        if body.get("truncated").and_then(Value::as_bool) == Some(true) {
            return Err(StorageError(format!(
                "GitHub recursive tree response for {}/{}@{} was truncated; repository exceeds GitHub tree API limits",
                self.owner, self.repo, self.git_ref
            )));
        }
        let prefix_with_slash = if self.root_prefix.is_empty() {
            String::new()
        } else {
            format!("{}/", self.root_prefix)
        };
        let mut files = Vec::new();
        let mut blob_shas = HashMap::new();
        if let Some(items) = body.get("tree").and_then(|v| v.as_array()) {
            for item in items {
                if item.get("type").and_then(|v| v.as_str()) != Some("blob") {
                    continue;
                }
                let Some(path) = item.get("path").and_then(|v| v.as_str()) else {
                    continue;
                };
                let relpath = if prefix_with_slash.is_empty() {
                    path.to_string()
                } else if let Some(stripped) = path.strip_prefix(&prefix_with_slash) {
                    stripped.to_string()
                } else {
                    continue;
                };
                let blob_sha = item
                    .get("sha")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let size_bytes = item.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                let mime_type = infer_mime_type(&relpath).to_string();
                blob_shas.insert(relpath.clone(), blob_sha.clone());
                files.push(FileStat {
                    relpath,
                    size_bytes,
                    mtime_ns: 0,
                    checksum: Some(blob_sha),
                    mime_type,
                    file_id: None,
                    duplicate_count: 1,
                });
            }
        }
        files.sort_by(|a, b| a.relpath.cmp(&b.relpath));
        let cached = CachedTree {
            commit_sha: sha,
            files,
            blob_shas,
        };
        *self.tree_cache.write().await = Some(cached.clone());
        Ok(cached)
    }
}

#[async_trait]
impl StorageBackend for GitHubStorageBackend {
    fn backend_name(&self) -> &'static str {
        "github"
    }

    async fn list_files(&self) -> Result<Vec<FileStat>, StorageError> {
        Ok(self.ensure_tree().await?.files)
    }

    async fn read_bytes(&self, relpath: &str) -> Result<Vec<u8>, StorageError> {
        let cached_opt = self.tree_cache.read().await.clone();
        let tree = match cached_opt {
            Some(t) => t,
            None => self.ensure_tree().await?,
        };
        let Some(blob_sha) = tree.blob_shas.get(relpath) else {
            return Err(StorageError(format!(
                "File '{relpath}' not found in GitHub repo {}/{}",
                self.owner, self.repo
            )));
        };
        let url = format!(
            "{}/repos/{}/{}/git/blobs/{}",
            self.api_base,
            percent_encode_segment(&self.owner),
            percent_encode_segment(&self.repo),
            percent_encode_segment(blob_sha),
        );
        let resp = self
            .apply_headers(self.client.get(&url))
            .send()
            .await
            .map_err(|e| StorageError(format!("GitHub blob fetch failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(StorageError(format!(
                "GitHub blob fetch HTTP {}",
                resp.status()
            )));
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| StorageError(format!("GitHub blob JSON error: {e}")))?;
        let content = body
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| StorageError("GitHub blob response missing content".to_string()))?;
        let cleaned: String = content.chars().filter(|c| !c.is_whitespace()).collect();
        STANDARD
            .decode(cleaned.as_bytes())
            .map_err(|e| StorageError(format!("GitHub blob base64 decode error: {e}")))
    }

    fn describe(&self) -> Value {
        json!({
            "backend": "github",
            "read_only": true,
            "owner": self.owner,
            "repo": self.repo,
            "ref": self.git_ref,
            "root_prefix": self.root_prefix,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_backend_describe_is_read_only() {
        let client = reqwest::Client::new();
        let backend = GitHubStorageBackend::new(
            client,
            "sadatian",
            "llm-knowgraph",
            "main",
            "knowledge-graphs",
            None,
        );
        assert_eq!(backend.backend_name(), "github");
        let desc = backend.describe();
        assert_eq!(desc["backend"], "github");
        assert_eq!(desc["read_only"], true);
        assert_eq!(desc["owner"], "sadatian");
        assert_eq!(desc["repo"], "llm-knowgraph");
        assert_eq!(desc["root_prefix"], "knowledge-graphs");
    }

    #[test]
    fn github_from_config_validates_owner_and_repo() {
        let client = reqwest::Client::new();

        // Missing both owner and repo -> Err
        let mut cfg = AppConfig::default();
        assert!(GitHubStorageBackend::from_config(&cfg, client.clone()).is_err());

        // Missing repo -> Err
        cfg.github_owner = Some("sadatian".to_string());
        assert!(GitHubStorageBackend::from_config(&cfg, client.clone()).is_err());

        // Whitespace-only repo -> Err
        cfg.github_repo = Some("   ".to_string());
        assert!(GitHubStorageBackend::from_config(&cfg, client.clone()).is_err());

        // Valid owner + repo + custom ref/prefix/api_base -> Ok
        cfg.github_repo = Some("llm-knowgraph".to_string());
        cfg.github_ref = "develop".to_string();
        cfg.github_prefix = "/custom/graphs/".to_string();
        cfg.github_api_base = Some("https://ghe.example.com/api/v3/".to_string());
        let backend = GitHubStorageBackend::from_config(&cfg, client).expect("from_config succeeds");
        let desc = backend.describe();
        assert_eq!(desc["backend"], "github");
        assert_eq!(desc["owner"], "sadatian");
        assert_eq!(desc["repo"], "llm-knowgraph");
        assert_eq!(desc["ref"], "develop");
        assert_eq!(desc["root_prefix"], "custom/graphs");
        assert_eq!(backend.api_base, "https://ghe.example.com/api/v3");
    }

    #[test]
    fn backend_type_parses_github() {
        use crate::config::BackendType;

        assert_eq!(BackendType::parse("github"), BackendType::GitHub);
        assert_eq!(BackendType::parse(" GitHub "), BackendType::GitHub);
        assert_eq!(BackendType::GitHub.as_str(), "github");
    }
}
