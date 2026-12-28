//! Async HTTP/2 strictly read-only Google Drive API v3 backend & folder browser (pure rustls).

use async_trait::async_trait;
use chrono::DateTime;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use parking_lot::RwLock;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use url::Url;

use crate::config::{expand_tilde, AppConfig};
use crate::storage::{FileStat, StorageBackend, StorageError};

pub const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
pub const DRIVE_API_BASE: &str = "https://www.googleapis.com/drive/v3";
pub const GOOGLE_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
pub const DRIVE_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/drive.readonly";
const KNOWN_SUBDIRS: &[&str] = &["graphs", "deltas", "archive"];
const ALLOWED_GOOGLE_HOSTS: &[&str] = &[
    "accounts.google.com",
    "oauth2.googleapis.com",
    "openidconnect.googleapis.com",
    "www.googleapis.com",
];

fn validate_google_endpoint_url(url_str: &str) -> Result<String, StorageError> {
    let parsed = Url::parse(url_str)
        .map_err(|_| StorageError("Blocked untrusted token_uri: invalid URL".to_string()))?;
    if parsed.scheme() != "https" {
        return Err(StorageError(
            "Blocked untrusted token_uri: HTTPS is required".to_string(),
        ));
    }
    let host = parsed.host_str().unwrap_or("");
    if !ALLOWED_GOOGLE_HOSTS.contains(&host) {
        return Err(StorageError(format!(
            "Blocked untrusted token_uri host: {host}"
        )));
    }
    Ok(url_str.to_string())
}

fn drive_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{1,128}$").unwrap())
}

pub fn validate_drive_id(file_id: &str, allow_root: bool) -> Result<String, StorageError> {
    let cleaned = file_id.trim();
    if allow_root && cleaned == "root" {
        return Ok("root".to_string());
    }
    if !drive_id_re().is_match(cleaned) {
        return Err(StorageError(
            "Invalid Google Drive folder or file ID".to_string(),
        ));
    }
    Ok(cleaned.to_string())
}

pub fn escape_drive_query_literal(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

fn rfc3339_to_ns(ts: Option<&str>) -> i64 {
    let Some(s) = ts else { return 0 };
    DateTime::parse_from_rfc3339(s)
        .ok()
        .and_then(|dt| dt.timestamp_nanos_opt())
        .unwrap_or(0)
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Async token provider trait so GDriveBackend works with service accounts,
/// OAuth refresh tokens, Cloud ADC, or per-user GUI OAuth sessions.
#[async_trait]
pub trait AccessTokenProvider: Send + Sync {
    async fn access_token(&self) -> Result<String, StorageError>;
}

#[derive(Debug, Clone, Deserialize)]
struct AuthorizedUserJson {
    client_id: Option<String>,
    client_secret: Option<String>,
    refresh_token: Option<String>,
    token: Option<String>,
    access_token: Option<String>,
    token_uri: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ServiceAccountJson {
    client_email: String,
    private_key: String,
    token_uri: Option<String>,
}

#[derive(Serialize)]
struct SaJwtClaims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: u64,
    exp: u64,
}

struct CachedToken {
    token: String,
    expires_at: u64,
}

enum ServerCredKind {
    AuthorizedUser(AuthorizedUserJson),
    ServiceAccount(ServiceAccountJson),
    MetadataAdc,
}

pub struct ServerTokenProvider {
    client: reqwest::Client,
    kind: ServerCredKind,
    cache: Mutex<Option<CachedToken>>,
}

impl ServerTokenProvider {
    pub fn from_config(config: &AppConfig, client: reqwest::Client) -> Result<Self, StorageError> {
        // 1. Inline OAuth token JSON
        if let Some(ref raw) = config.gdrive_token_json {
            let info: AuthorizedUserJson = serde_json::from_str(raw)
                .map_err(|e| StorageError(format!("Invalid JSON in KNOWGRAPH_GDRIVE_TOKEN_JSON: {e}")))?;
            return Ok(Self {
                client,
                kind: ServerCredKind::AuthorizedUser(info),
                cache: Mutex::new(None),
            });
        }

        // 2. Service account (inline JSON or file path)
        if let Some(ref sa_raw) = config.gdrive_service_account {
            let trimmed = sa_raw.trim();
            let content = if trimmed.starts_with('{') {
                trimmed.to_string()
            } else {
                let p = expand_tilde(std::path::Path::new(trimmed));
                fs::read_to_string(&p)
                    .map_err(|e| StorageError(format!("Service account file not found {}: {e}", p.display())))?
            };
            let sa: ServiceAccountJson = serde_json::from_str(&content)
                .map_err(|e| StorageError(format!("Invalid JSON in KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT: {e}")))?;
            return Ok(Self {
                client,
                kind: ServerCredKind::ServiceAccount(sa),
                cache: Mutex::new(None),
            });
        }

        // 3. Local token.json file
        let token_path = expand_tilde(&config.gdrive_token);
        if token_path.is_file() {
            let raw = fs::read_to_string(&token_path)
                .map_err(|e| StorageError(format!("Failed reading {}: {e}", token_path.display())))?;
            let info: AuthorizedUserJson = serde_json::from_str(&raw)
                .map_err(|e| StorageError(format!("Invalid token JSON {}: {e}", token_path.display())))?;
            return Ok(Self {
                client,
                kind: ServerCredKind::AuthorizedUser(info),
                cache: Mutex::new(None),
            });
        }

        // 4. Cloud metadata ADC (headless)
        if config.headless {
            return Ok(Self {
                client,
                kind: ServerCredKind::MetadataAdc,
                cache: Mutex::new(None),
            });
        }

        Err(StorageError(
            "No Google Drive credentials configured (provide KNOWGRAPH_GDRIVE_TOKEN_JSON, KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT, token.json, or sign in via the GUI).".to_string(),
        ))
    }
}

#[async_trait]
impl AccessTokenProvider for ServerTokenProvider {
    async fn access_token(&self) -> Result<String, StorageError> {
        let mut guard = self.cache.lock().await;
        let now = now_epoch_secs();
        if let Some(ref cached) = *guard {
            if now + 30 < cached.expires_at {
                return Ok(cached.token.clone());
            }
        }

        match &self.kind {
            ServerCredKind::AuthorizedUser(info) => {
                if let (Some(cid), Some(csec), Some(rtok)) =
                    (&info.client_id, &info.client_secret, &info.refresh_token)
                {
                    let uri = validate_google_endpoint_url(
                        info.token_uri.as_deref().unwrap_or(GOOGLE_TOKEN_URI),
                    )?;
                    let resp = self
                        .client
                        .post(&uri)
                        .form(&[
                            ("grant_type", "refresh_token"),
                            ("refresh_token", rtok.as_str()),
                            ("client_id", cid.as_str()),
                            ("client_secret", csec.as_str()),
                        ])
                        .send()
                        .await
                        .map_err(|e| StorageError(format!("Google token refresh network error: {e}")))?;
                    if !resp.status().is_success() {
                        return Err(StorageError(format!(
                            "Google token refresh failed (HTTP {})",
                            resp.status().as_u16()
                        )));
                    }
                    let data: Value = resp
                        .json()
                        .await
                        .map_err(|e| StorageError(format!("Invalid token refresh JSON: {e}")))?;
                    let tok = data
                        .get("access_token")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| StorageError("Token refresh missing access_token".to_string()))?
                        .to_string();
                    let expires_in = data.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(3600);
                    *guard = Some(CachedToken {
                        token: tok.clone(),
                        expires_at: now + expires_in,
                    });
                    return Ok(tok);
                }
                if let Some(tok) = info.token.as_ref().or(info.access_token.as_ref()) {
                    return Ok(tok.clone());
                }
                Err(StorageError("OAuth token JSON missing access_token/refresh_token".to_string()))
            }
            ServerCredKind::ServiceAccount(sa) => {
                let aud = validate_google_endpoint_url(
                    sa.token_uri.as_deref().unwrap_or(GOOGLE_TOKEN_URI),
                )?;
                let claims = SaJwtClaims {
                    iss: &sa.client_email,
                    scope: DRIVE_READONLY_SCOPE,
                    aud: &aud,
                    iat: now,
                    exp: now + 3600,
                };
                let key = EncodingKey::from_rsa_pem(sa.private_key.as_bytes())
                    .map_err(|e| StorageError(format!("Invalid service account private_key PEM: {e}")))?;
                let assertion = encode(&Header::new(Algorithm::RS256), &claims, &key)
                    .map_err(|e| StorageError(format!("Failed signing service account JWT: {e}")))?;
                let resp = self
                    .client
                    .post(&aud)
                    .form(&[
                        ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                        ("assertion", assertion.as_str()),
                    ])
                    .send()
                    .await
                    .map_err(|e| StorageError(format!("Service account token request failed: {e}")))?;
                if !resp.status().is_success() {
                    return Err(StorageError(format!(
                        "Service account token exchange failed (HTTP {})",
                        resp.status().as_u16()
                    )));
                }
                let data: Value = resp
                    .json()
                    .await
                    .map_err(|e| StorageError(format!("Invalid SA token response: {e}")))?;
                let tok = data
                    .get("access_token")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| StorageError("SA token response missing access_token".to_string()))?
                    .to_string();
                let expires_in = data.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(3600);
                *guard = Some(CachedToken {
                    token: tok.clone(),
                    expires_at: now + expires_in,
                });
                Ok(tok)
            }
            ServerCredKind::MetadataAdc => {
                let resp = self
                    .client
                    .get("http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token")
                    .header("Metadata-Flavor", "Google")
                    .send()
                    .await
                    .map_err(|e| StorageError(format!("Cloud ADC metadata request failed: {e}")))?;
                if !resp.status().is_success() {
                    return Err(StorageError(format!(
                        "Cloud ADC metadata failed (HTTP {})",
                        resp.status().as_u16()
                    )));
                }
                let data: Value = resp
                    .json()
                    .await
                    .map_err(|e| StorageError(format!("Invalid ADC token JSON: {e}")))?;
                let tok = data
                    .get("access_token")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| StorageError("ADC token missing access_token".to_string()))?
                    .to_string();
                let expires_in = data.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(300);
                *guard = Some(CachedToken {
                    token: tok.clone(),
                    expires_at: now + expires_in,
                });
                Ok(tok)
            }
        }
    }
}

pub async fn drive_http_get(
    client: &reqwest::Client,
    url: &str,
    access_token: &str,
) -> Result<Vec<u8>, StorageError> {
    if !url.starts_with("https://www.googleapis.com/drive/v3/") {
        return Err(StorageError("Blocked non-Drive API URL".to_string()));
    }
    let m = crate::metrics::global();
    m.inc_gdrive_request();
    let resp = client
        .get(url)
        .bearer_auth(access_token)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| {
            m.inc_gdrive_error();
            StorageError(format!("Google Drive network request failed: {e}"))
        })?;
    let status = resp.status();
    if status.as_u16() == 429 {
        m.inc_gdrive_rate_limit();
        m.inc_gdrive_error();
        return Err(StorageError(
            "Google Drive API rate limit exceeded (HTTP 429)".to_string(),
        ));
    }
    if status.as_u16() == 401 || status.as_u16() == 403 {
        m.inc_gdrive_error();
        return Err(StorageError(
            "Google Drive authorization failed or access denied".to_string(),
        ));
    }
    if status.as_u16() == 404 {
        m.inc_gdrive_error();
        return Err(StorageError(
            "Google Drive resource not found".to_string(),
        ));
    }
    if !status.is_success() {
        m.inc_gdrive_error();
        return Err(StorageError(format!(
            "Google Drive API error (HTTP {})",
            status.as_u16()
        )));
    }
    resp.bytes().await.map(|b| b.to_vec()).map_err(|e| {
        m.inc_gdrive_error();
        StorageError(format!("Failed reading Drive response body: {e}"))
    })
}

#[derive(Debug, Clone)]
struct DriveFileMeta {
    file_id: String,
    mime_type: String,
}

pub struct GDriveBackend {
    client: reqwest::Client,
    token_provider: Arc<dyn AccessTokenProvider>,
    folder_id: RwLock<Option<String>>,
    folder_name: RwLock<String>,
    file_index: RwLock<HashMap<String, DriveFileMeta>>,
}

impl GDriveBackend {
    pub fn from_config(config: &AppConfig, client: reqwest::Client) -> Result<Self, StorageError> {
        let provider = Arc::new(ServerTokenProvider::from_config(config, client.clone())?);
        Self::new(
            client,
            provider,
            config.gdrive_folder_id.clone(),
            config.gdrive_folder_name.clone(),
        )
    }

    pub fn new(
        client: reqwest::Client,
        token_provider: Arc<dyn AccessTokenProvider>,
        folder_id: Option<String>,
        folder_name: String,
    ) -> Result<Self, StorageError> {
        let safe_fid = match folder_id {
            Some(ref id) if !id.trim().is_empty() => Some(validate_drive_id(id, false)?),
            _ => None,
        };
        Ok(Self {
            client,
            token_provider,
            folder_id: RwLock::new(safe_fid),
            folder_name: RwLock::new(folder_name),
            file_index: RwLock::new(HashMap::new()),
        })
    }

    fn build_resolve_root_url(name: &str) -> Url {
        let safe_name = escape_drive_query_literal(name);
        let q = format!("name = '{safe_name}' and mimeType = '{FOLDER_MIME}' and trashed = false");
        let mut url = Url::parse(&format!("{DRIVE_API_BASE}/files")).unwrap();
        url.query_pairs_mut()
            .append_pair("q", &q)
            .append_pair("fields", "files(id,name)")
            .append_pair("pageSize", "10")
            .append_pair("spaces", "drive")
            .append_pair("includeItemsFromAllDrives", "true")
            .append_pair("supportsAllDrives", "true");
        url
    }

    async fn resolve_root_folder_id(&self) -> Result<String, StorageError> {
        if let Some(ref fid) = *self.folder_id.read() {
            return Ok(fid.clone());
        }
        let name = self.folder_name.read().clone();
        let url = Self::build_resolve_root_url(&name);
        let tok = self.token_provider.access_token().await?;
        let raw = drive_http_get(&self.client, url.as_str(), &tok).await?;
        let parsed: Value = serde_json::from_slice(&raw)
            .map_err(|e| StorageError(format!("Invalid Drive files.list JSON: {e}")))?;
        let fid = parsed
            .get("files")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|item| item.get("id"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| StorageError(format!("Drive folder not found: {name}")))?;
        let safe_id = validate_drive_id(fid, false)?;
        *self.folder_id.write() = Some(safe_id.clone());
        Ok(safe_id)
    }

    async fn list_children_batch(&self, parent_ids: &[String]) -> Result<Vec<Value>, StorageError> {
        if parent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut safe_parents = Vec::with_capacity(parent_ids.len());
        for pid in parent_ids {
            safe_parents.push(validate_drive_id(pid, false)?);
        }
        let parent_clause = safe_parents
            .iter()
            .map(|pid| format!("'{pid}' in parents"))
            .collect::<Vec<_>>()
            .join(" or ");
        let query = format!("({parent_clause}) and trashed = false");
        let fields = "nextPageToken, files(id,name,parents,size,modifiedTime,md5Checksum,mimeType)";

        let mut results = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut url = Url::parse(&format!("{DRIVE_API_BASE}/files")).unwrap();
            {
                let mut qp = url.query_pairs_mut();
                qp.append_pair("q", &query)
                    .append_pair("fields", fields)
                    .append_pair("pageSize", "1000")
                    .append_pair("spaces", "drive")
                    .append_pair("includeItemsFromAllDrives", "true")
                    .append_pair("supportsAllDrives", "true");
                if let Some(ref pt) = page_token {
                    qp.append_pair("pageToken", pt);
                }
            }
            let tok = self.token_provider.access_token().await?;
            let raw = drive_http_get(&self.client, url.as_str(), &tok).await?;
            let parsed: Value = serde_json::from_slice(&raw)
                .map_err(|e| StorageError(format!("Invalid Drive list JSON: {e}")))?;
            if let Some(files) = parsed.get("files").and_then(|v| v.as_array()) {
                results.extend(files.iter().cloned());
            }
            page_token = parsed
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if page_token.is_none() {
                break;
            }
        }
        Ok(results)
    }

    async fn download_by_meta(&self, meta: &DriveFileMeta) -> Result<Vec<u8>, StorageError> {
        let safe_id = validate_drive_id(&meta.file_id, false)?;
        let url = if meta.mime_type.starts_with("application/vnd.google-apps.") {
            format!("{DRIVE_API_BASE}/files/{safe_id}/export?mimeType=text%2Fplain")
        } else {
            format!("{DRIVE_API_BASE}/files/{safe_id}?alt=media&supportsAllDrives=true")
        };
        let tok = self.token_provider.access_token().await?;
        drive_http_get(&self.client, &url, &tok).await
    }
}

#[async_trait]
impl StorageBackend for GDriveBackend {
    fn backend_name(&self) -> &'static str {
        "gdrive"
    }

    async fn list_files(&self) -> Result<Vec<FileStat>, StorageError> {
        let root_id = self.resolve_root_folder_id().await?;
        let root_items = self.list_children_batch(&[root_id]).await?;

        let mut subdir_id_to_name: HashMap<String, String> = HashMap::new();
        let mut raw_entries: Vec<(String, Value)> = Vec::new();

        for item in root_items {
            let mime = item.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
                continue;
            }
            if mime == FOLDER_MIME && KNOWN_SUBDIRS.contains(&name) {
                if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                    subdir_id_to_name.insert(id.to_string(), name.to_string());
                }
            } else if mime != FOLDER_MIME {
                raw_entries.push((name.to_string(), item));
            }
        }

        if !subdir_id_to_name.is_empty() {
            let sub_ids: Vec<String> = subdir_id_to_name.keys().cloned().collect();
            let sub_items = self.list_children_batch(&sub_ids).await?;
            for item in sub_items {
                if item.get("mimeType").and_then(|v| v.as_str()) == Some(FOLDER_MIME) {
                    continue;
                }
                let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
                    continue;
                }
                let subdir = item
                    .get("parents")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| {
                        arr.iter()
                            .filter_map(|p| p.as_str())
                            .find_map(|pid| subdir_id_to_name.get(pid))
                    });
                if let Some(sub) = subdir {
                    raw_entries.push((format!("{sub}/{name}"), item));
                }
            }
        }

        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut best_by_relpath: HashMap<String, Value> = HashMap::new();
        for (rel, item) in raw_entries {
            *counts.entry(rel.clone()).or_insert(0) += 1;
            let new_mtime = item.get("modifiedTime").and_then(|v| v.as_str()).unwrap_or("");
            let replace = match best_by_relpath.get(&rel) {
                None => true,
                Some(prev) => {
                    let prev_mtime = prev.get("modifiedTime").and_then(|v| v.as_str()).unwrap_or("");
                    new_mtime > prev_mtime
                }
            };
            if replace {
                best_by_relpath.insert(rel, item);
            }
        }

        let mut sorted_rels: Vec<String> = best_by_relpath.keys().cloned().collect();
        sorted_rels.sort();

        let mut new_index = HashMap::with_capacity(sorted_rels.len());
        let mut stats = Vec::with_capacity(sorted_rels.len());
        for rel in sorted_rels {
            let item = &best_by_relpath[&rel];
            let fid_raw = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let fid = validate_drive_id(fid_raw, false)?;
            let mime = item
                .get("mimeType")
                .and_then(|v| v.as_str())
                .unwrap_or("application/octet-stream")
                .to_string();
            let size_bytes = item
                .get("size")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                })
                .unwrap_or(0);
            let mtime_ns = rfc3339_to_ns(item.get("modifiedTime").and_then(|v| v.as_str()));
            let checksum = item
                .get("md5Checksum")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            new_index.insert(
                rel.clone(),
                DriveFileMeta {
                    file_id: fid.clone(),
                    mime_type: mime.clone(),
                },
            );
            stats.push(FileStat {
                relpath: rel.clone(),
                size_bytes,
                mtime_ns,
                checksum,
                mime_type: mime,
                file_id: Some(fid),
                duplicate_count: counts[&rel],
            });
        }
        *self.file_index.write() = new_index;
        Ok(stats)
    }

    async fn read_bytes(&self, relpath: &str) -> Result<Vec<u8>, StorageError> {
        let norm = relpath.replace('\\', "/");
        let norm = norm.trim_start_matches('/');
        if norm.split('/').any(|p| p == "..") {
            return Err(StorageError(format!("Path traversal blocked: {relpath}")));
        }
        let meta = {
            let guard = self.file_index.read();
            guard.get(norm).cloned()
        };
        let meta = match meta {
            Some(m) => m,
            None => {
                self.list_files().await?;
                self.file_index
                    .read()
                    .get(norm)
                    .cloned()
                    .ok_or_else(|| StorageError(format!("Drive file not found: {norm}")))?
            }
        };
        self.download_by_meta(&meta).await
    }

    async fn read_bytes_batch(
        &self,
        relpaths: &[String],
    ) -> Result<HashMap<String, Vec<u8>>, StorageError> {
        if relpaths.len() <= 1 {
            let mut out = HashMap::new();
            for rp in relpaths {
                out.insert(rp.clone(), self.read_bytes(rp).await?);
            }
            return Ok(out);
        }
        let mut set: JoinSet<Result<(String, Vec<u8>), StorageError>> = JoinSet::new();
        let sem = Arc::new(tokio::sync::Semaphore::new(6));
        for rp in relpaths {
            let norm = rp.replace('\\', "/").trim_start_matches('/').to_string();
            let meta = self
                .file_index
                .read()
                .get(&norm)
                .cloned()
                .ok_or_else(|| StorageError(format!("Drive file not found: {norm}")))?;
            let client = self.client.clone();
            let tp = self.token_provider.clone();
            let rp_owned = rp.clone();
            let permit = sem.clone();
            set.spawn(async move {
                let _p = permit.acquire_owned().await.map_err(|_| StorageError("Semaphore closed".into()))?;
                let safe_id = validate_drive_id(&meta.file_id, false)?;
                let url = if meta.mime_type.starts_with("application/vnd.google-apps.") {
                    format!("{DRIVE_API_BASE}/files/{safe_id}/export?mimeType=text%2Fplain")
                } else {
                    format!("{DRIVE_API_BASE}/files/{safe_id}?alt=media&supportsAllDrives=true")
                };
                let tok = tp.access_token().await?;
                let bytes = drive_http_get(&client, &url, &tok).await?;
                Ok((rp_owned, bytes))
            });
        }
        let mut out = HashMap::with_capacity(relpaths.len());
        while let Some(res) = set.join_next().await {
            let (rp, bytes) = res.map_err(|e| StorageError(format!("Download task failed: {e}")))??;
            out.insert(rp, bytes);
        }
        Ok(out)
    }

    fn describe(&self) -> Value {
        json!({
            "backend": "gdrive",
            "folder_id": self.folder_id.read().clone(),
            "folder_name": self.folder_name.read().clone(),
            "read_only": true,
        })
    }
}

/// Standalone Drive folder lister for the GUI directory picker.
pub async fn list_drive_folders(
    client: &reqwest::Client,
    access_token: &str,
    parent_id: &str,
    query_text: Option<&str>,
    shared_with_me: bool,
    page_token: Option<&str>,
    page_size: usize,
) -> Result<Value, StorageError> {
    let safe_size = page_size.clamp(1, 100);
    let mut clauses = vec![
        format!("mimeType = '{FOLDER_MIME}'"),
        "trashed = false".to_string(),
    ];
    let mut current_folder = json!({ "id": "root", "name": "My Drive", "parents": [] });

    if shared_with_me {
        clauses.push("sharedWithMe = true".to_string());
        current_folder = json!({ "id": "shared", "name": "Shared with me", "parents": [] });
    } else if let Some(q) = query_text.map(str::trim).filter(|s| !s.is_empty()) {
        let trunc: String = q.chars().take(120).collect();
        let safe_q = escape_drive_query_literal(&trunc);
        clauses.push(format!("name contains '{safe_q}'"));
        let label: String = q.chars().take(60).collect();
        current_folder = json!({ "id": "search", "name": format!("Search: {label}"), "parents": [] });
    } else {
        let safe_parent = validate_drive_id(parent_id, true)?;
        clauses.push(format!("'{safe_parent}' in parents"));
        if safe_parent != "root" {
            let meta_url = format!(
                "{DRIVE_API_BASE}/files/{safe_parent}?fields=id%2Cname%2CmimeType%2Cparents%2Ctrashed&supportsAllDrives=true"
            );
            let raw = drive_http_get(client, &meta_url, access_token).await?;
            let meta: Value = serde_json::from_slice(&raw)
                .map_err(|e| StorageError(format!("Invalid Drive folder metadata: {e}")))?;
            if meta.get("mimeType").and_then(|v| v.as_str()) != Some(FOLDER_MIME)
                || meta.get("trashed").and_then(|v| v.as_bool()).unwrap_or(false)
            {
                return Err(StorageError("Target Drive item is not an active folder".to_string()));
            }
            current_folder = json!({
                "id": meta.get("id").and_then(|v| v.as_str()).unwrap_or(&safe_parent),
                "name": meta.get("name").and_then(|v| v.as_str()).unwrap_or("Folder"),
                "parents": meta.get("parents").cloned().unwrap_or_else(|| json!([])),
            });
        }
    }

    let mut url = Url::parse(&format!("{DRIVE_API_BASE}/files")).unwrap();
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("q", &clauses.join(" and "))
            .append_pair("fields", "nextPageToken, files(id,name,parents,modifiedTime,shared)")
            .append_pair("pageSize", &safe_size.to_string())
            .append_pair("orderBy", "folder,name")
            .append_pair("includeItemsFromAllDrives", "true")
            .append_pair("supportsAllDrives", "true");
        if let Some(pt) = page_token {
            qp.append_pair("pageToken", pt);
        }
    }
    let raw = drive_http_get(client, url.as_str(), access_token).await?;
    let resp: Value = serde_json::from_slice(&raw)
        .map_err(|e| StorageError(format!("Invalid Drive folders response: {e}")))?;

    let folders: Vec<Value> = resp
        .get("files")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?;
                    Some(json!({
                        "id": id,
                        "name": item.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                        "modified_time": item.get("modifiedTime").and_then(|v| v.as_str()).unwrap_or(""),
                        "shared": item.get("shared").and_then(|v| v.as_bool()).unwrap_or(false),
                        "parents": item.get("parents").cloned().unwrap_or_else(|| json!([])),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(json!({
        "current": current_folder,
        "folders": folders,
        "next_page_token": resp.get("nextPageToken").cloned().unwrap_or(Value::Null),
    }))
}

/// Verify the user can read a Drive folder and inspect its knowledge-graph markers.
pub async fn inspect_drive_folder(
    client: &reqwest::Client,
    access_token: &str,
    folder_id: &str,
) -> Result<Value, StorageError> {
    let safe_id = validate_drive_id(folder_id, false)?;
    let meta_url = format!(
        "{DRIVE_API_BASE}/files/{safe_id}?fields=id%2Cname%2CmimeType%2Cparents%2Ctrashed&supportsAllDrives=true"
    );
    let raw = drive_http_get(client, &meta_url, access_token).await?;
    let meta: Value = serde_json::from_slice(&raw)
        .map_err(|e| StorageError(format!("Invalid Drive folder metadata: {e}")))?;
    if meta.get("mimeType").and_then(|v| v.as_str()) != Some(FOLDER_MIME)
        || meta.get("trashed").and_then(|v| v.as_bool()).unwrap_or(false)
    {
        return Err(StorageError("Selected Drive item is not an active folder".to_string()));
    }

    let mut url = Url::parse(&format!("{DRIVE_API_BASE}/files")).unwrap();
    url.query_pairs_mut()
        .append_pair("q", &format!("'{safe_id}' in parents and trashed = false"))
        .append_pair("fields", "files(id,name,mimeType)")
        .append_pair("pageSize", "200")
        .append_pair("includeItemsFromAllDrives", "true")
        .append_pair("supportsAllDrives", "true");
    let raw_children = drive_http_get(client, url.as_str(), access_token).await?;
    let children_resp: Value = serde_json::from_slice(&raw_children)
        .map_err(|e| StorageError(format!("Invalid Drive children JSON: {e}")))?;
    let mut names = HashSet::new();
    let mut subdirs = HashSet::new();
    if let Some(arr) = children_resp.get("files").and_then(|v| v.as_array()) {
        for c in arr {
            if let Some(name) = c.get("name").and_then(|v| v.as_str()) {
                names.insert(name.to_string());
                if c.get("mimeType").and_then(|v| v.as_str()) == Some(FOLDER_MIME) {
                    subdirs.insert(name.to_string());
                }
            }
        }
    }
    let has_schema = names.contains("schema.json");
    let has_index = names.contains("index.json");
    let has_graphs = subdirs.contains("graphs");
    let has_deltas = subdirs.contains("deltas");

    Ok(json!({
        "id": meta.get("id").and_then(|v| v.as_str()).unwrap_or(&safe_id),
        "name": meta.get("name").and_then(|v| v.as_str()).unwrap_or(""),
        "has_schema": has_schema,
        "has_index": has_index,
        "has_graphs": has_graphs,
        "has_deltas": has_deltas,
        "looks_like_kg": has_schema || has_graphs || has_index,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_root_folder_url_includes_shared_drive_params() {
        let url = GDriveBackend::build_resolve_root_url("knowledge-graphs");
        let params: HashMap<String, String> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(params.get("includeItemsFromAllDrives").map(String::as_str), Some("true"));
        assert_eq!(params.get("supportsAllDrives").map(String::as_str), Some("true"));
        assert_eq!(params.get("spaces").map(String::as_str), Some("drive"));
    }

    #[test]
    fn validate_google_endpoint_url_rejects_untrusted_hosts_and_http() {
        assert!(validate_google_endpoint_url(GOOGLE_TOKEN_URI).is_ok());
        assert!(validate_google_endpoint_url("https://accounts.google.com/o/oauth2/token").is_ok());

        let err = validate_google_endpoint_url("https://evil.example.com/token").unwrap_err();
        assert!(err.0.contains("Blocked untrusted token_uri"));

        let err_http = validate_google_endpoint_url("http://oauth2.googleapis.com/token").unwrap_err();
        assert!(err_http.0.contains("HTTPS"));

        let err_bad = validate_google_endpoint_url("not-a-url").unwrap_err();
        assert!(err_bad.0.contains("invalid URL"));
    }

    #[tokio::test]
    async fn server_token_provider_rejects_evil_token_uri() {
        let client = reqwest::Client::new();

        let provider_user = ServerTokenProvider {
            client: client.clone(),
            kind: ServerCredKind::AuthorizedUser(AuthorizedUserJson {
                client_id: Some("cid".to_string()),
                client_secret: Some("csec".to_string()),
                refresh_token: Some("rtok".to_string()),
                token: None,
                access_token: None,
                token_uri: Some("https://evil.example.com/token".to_string()),
            }),
            cache: Mutex::new(None),
        };
        let err = provider_user.access_token().await.unwrap_err();
        assert!(err.0.contains("Blocked untrusted token_uri"));

        let provider_sa = ServerTokenProvider {
            client,
            kind: ServerCredKind::ServiceAccount(ServiceAccountJson {
                client_email: "svc@example.iam.gserviceaccount.com".to_string(),
                private_key: "unused".to_string(),
                token_uri: Some("https://evil.example.com/token".to_string()),
            }),
            cache: Mutex::new(None),
        };
        let err_sa = provider_sa.access_token().await.unwrap_err();
        assert!(err_sa.0.contains("Blocked untrusted token_uri"));
    }
}
