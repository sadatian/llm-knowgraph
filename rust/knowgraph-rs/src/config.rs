//! Runtime and compiler configuration for knowgraph-rs.

use std::env;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendType {
    Local,
    GDrive,
    GitHub,
}

impl BackendType {
    pub fn as_str(&self) -> &'static str {
        match self {
            BackendType::Local => "local",
            BackendType::GDrive => "gdrive",
            BackendType::GitHub => "github",
        }
    }

    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("gdrive") {
            BackendType::GDrive
        } else if trimmed.eq_ignore_ascii_case("github") {
            BackendType::GitHub
        } else {
            BackendType::Local
        }
    }
}

/// Default record-count threshold above which a slug's cold record payloads are
/// offloaded to a [`crate::store::cold_store::ColdRecordStore`].
pub const DEFAULT_COLD_STORE_THRESHOLD: usize = 50_000;

/// Parse `KNOWGRAPH_COLD_STORE_THRESHOLD` from the environment, defaulting to
/// [`DEFAULT_COLD_STORE_THRESHOLD`] (`50_000`).
pub fn cold_store_threshold_from_env() -> usize {
    env_non_empty("KNOWGRAPH_COLD_STORE_THRESHOLD")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(DEFAULT_COLD_STORE_THRESHOLD)
}

#[derive(Clone)]
pub struct AppConfig {
    pub root: PathBuf,
    pub static_dir: Option<PathBuf>,
    pub backend: BackendType,
    pub gdrive_folder_id: Option<String>,
    pub gdrive_folder_name: String,
    pub gdrive_credentials: PathBuf,
    pub gdrive_token: PathBuf,
    pub gdrive_client_id: Option<String>,
    pub gdrive_client_secret: Option<String>,
    pub gdrive_redirect_uri: Option<String>,
    pub session_secret: Option<String>,
    pub session_ttl_seconds: u64,
    pub cookie_secure: Option<bool>,
    pub gdrive_token_json: Option<String>,
    pub gdrive_service_account: Option<String>,
    pub github_owner: Option<String>,
    pub github_repo: Option<String>,
    pub github_ref: String,
    pub github_prefix: String,
    pub github_token: Option<String>,
    pub github_api_base: Option<String>,
    pub headless: bool,
    pub watch: bool,
    pub watch_interval_ms: u64,
    pub host: String,
    pub port: u16,
    pub log_level: String,
    pub precompress_gzip: bool,
    pub cors_origins: Vec<String>,
    pub reload_token: Option<String>,
    pub hide_paths: bool,
    pub lazy_build: bool,
    pub require_auth: bool,
    pub max_tenants: usize,
    pub tenant_idle_ttl_seconds: u64,
    pub cold_store_threshold: usize,
    pub trust_proxy: bool,
    pub mcp_token: Option<String>,
    pub metrics_token: Option<String>,
    pub dev_password_gate: bool,
    pub dev_password: Option<String>,
}

impl std::fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redact = |opt: &Option<String>| opt.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("AppConfig")
            .field("root", &self.root)
            .field("static_dir", &self.static_dir)
            .field("backend", &self.backend)
            .field("gdrive_folder_id", &self.gdrive_folder_id)
            .field("gdrive_folder_name", &self.gdrive_folder_name)
            .field("gdrive_credentials", &self.gdrive_credentials)
            .field("gdrive_token", &self.gdrive_token)
            .field("gdrive_client_id", &self.gdrive_client_id)
            .field("gdrive_client_secret", &redact(&self.gdrive_client_secret))
            .field("gdrive_redirect_uri", &self.gdrive_redirect_uri)
            .field("session_secret", &redact(&self.session_secret))
            .field("session_ttl_seconds", &self.session_ttl_seconds)
            .field("cookie_secure", &self.cookie_secure)
            .field("gdrive_token_json", &redact(&self.gdrive_token_json))
            .field("gdrive_service_account", &redact(&self.gdrive_service_account))
            .field("github_owner", &self.github_owner)
            .field("github_repo", &self.github_repo)
            .field("github_ref", &self.github_ref)
            .field("github_prefix", &self.github_prefix)
            .field("github_token", &redact(&self.github_token))
            .field("github_api_base", &self.github_api_base)
            .field("headless", &self.headless)
            .field("watch", &self.watch)
            .field("watch_interval_ms", &self.watch_interval_ms)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("log_level", &self.log_level)
            .field("precompress_gzip", &self.precompress_gzip)
            .field("cors_origins", &self.cors_origins)
            .field("reload_token", &redact(&self.reload_token))
            .field("hide_paths", &self.hide_paths)
            .field("lazy_build", &self.lazy_build)
            .field("require_auth", &self.require_auth)
            .field("max_tenants", &self.max_tenants)
            .field("tenant_idle_ttl_seconds", &self.tenant_idle_ttl_seconds)
            .field("cold_store_threshold", &self.cold_store_threshold)
            .field("trust_proxy", &self.trust_proxy)
            .field("mcp_token", &redact(&self.mcp_token))
            .field("metrics_token", &redact(&self.metrics_token))
            .field("dev_password_gate", &self.dev_password_gate)
            .field("dev_password", &redact(&self.dev_password))
            .finish()
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            root: PathBuf::from("./knowledge-graphs"),
            static_dir: None,
            backend: BackendType::Local,
            gdrive_folder_id: None,
            gdrive_folder_name: "knowledge-graphs".to_string(),
            gdrive_credentials: PathBuf::from("credentials.json"),
            gdrive_token: PathBuf::from("token.json"),
            gdrive_client_id: None,
            gdrive_client_secret: None,
            gdrive_redirect_uri: None,
            session_secret: None,
            session_ttl_seconds: 8 * 3600,
            cookie_secure: None,
            gdrive_token_json: None,
            gdrive_service_account: None,
            github_owner: None,
            github_repo: None,
            github_ref: "main".to_string(),
            github_prefix: "knowledge-graphs".to_string(),
            github_token: None,
            github_api_base: None,
            headless: false,
            watch: false,
            watch_interval_ms: 500,
            host: "127.0.0.1".to_string(),
            port: 8420,
            log_level: "info".to_string(),
            precompress_gzip: true,
            cors_origins: Vec::new(),
            reload_token: None,
            hide_paths: false,
            lazy_build: false,
            require_auth: false,
            max_tenants: 8,
            tenant_idle_ttl_seconds: 1800,
            cold_store_threshold: DEFAULT_COLD_STORE_THRESHOLD,
            trust_proxy: false,
            mcp_token: None,
            metrics_token: None,
            dev_password_gate: false,
            dev_password: None,
        }
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_bool_str(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Some(true),
        "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

impl AppConfig {
    /// Build configuration from KNOWGRAPH_* and standard cloud (PORT) environment variables.
    pub fn from_env() -> Self {
        let root = env_non_empty("KNOWGRAPH_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("./knowledge-graphs"));
        let static_dir = env_non_empty("KNOWGRAPH_STATIC_DIR").map(PathBuf::from);
        let backend = env_non_empty("KNOWGRAPH_BACKEND")
            .map(|v| BackendType::parse(&v))
            .unwrap_or(BackendType::Local);

        let cookie_secure = env_non_empty("KNOWGRAPH_COOKIE_SECURE")
            .and_then(|v| parse_bool_str(&v));

        let cloud_port = env_non_empty("PORT");
        let port = env_non_empty("KNOWGRAPH_PORT")
            .or_else(|| cloud_port.clone())
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(8420);

        let default_host = if cloud_port.is_some() {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        let host = env_non_empty("KNOWGRAPH_HOST").unwrap_or_else(|| default_host.to_string());

        let cors_origins = env_non_empty("KNOWGRAPH_CORS_ORIGINS")
            .map(|raw| {
                raw.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let is_prod = env_non_empty("KNOWGRAPH_ENV")
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "prod" | "production" | "cloud"))
            .unwrap_or(false);

        let headless = env_non_empty("KNOWGRAPH_HEADLESS")
            .and_then(|v| parse_bool_str(&v))
            .unwrap_or_else(|| {
                is_prod || env_non_empty("K_SERVICE").is_some() || cloud_port.is_some()
            });

        let hide_paths = env_non_empty("KNOWGRAPH_HIDE_PATHS")
            .and_then(|v| parse_bool_str(&v))
            .unwrap_or(is_prod);

        let session_ttl_seconds = env_non_empty("KNOWGRAPH_SESSION_TTL_SECONDS")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(8 * 3600);

        let watch = env_non_empty("KNOWGRAPH_WATCH")
            .and_then(|v| parse_bool_str(&v))
            .unwrap_or(false);

        let watch_interval_ms = env_non_empty("KNOWGRAPH_WATCH_INTERVAL_MS")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(500);

        let log_level = env_non_empty("KNOWGRAPH_LOG_LEVEL")
            .unwrap_or_else(|| "info".to_string());

        let precompress_gzip = env_non_empty("KNOWGRAPH_PRECOMPRESS_GZIP")
            .and_then(|v| parse_bool_str(&v))
            .unwrap_or(true);

        let lazy_build = env_non_empty("KNOWGRAPH_LAZY_BUILD")
            .and_then(|v| parse_bool_str(&v))
            .unwrap_or(false);

        let require_auth = env_non_empty("KNOWGRAPH_REQUIRE_AUTH")
            .and_then(|v| parse_bool_str(&v))
            .unwrap_or(false);

        let max_tenants = env_non_empty("KNOWGRAPH_MAX_TENANTS")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(8)
            .max(1);

        let tenant_idle_ttl_seconds = env_non_empty("KNOWGRAPH_TENANT_IDLE_TTL_SECONDS")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(1800);

        let cold_store_threshold = cold_store_threshold_from_env();

        let trust_proxy = env_non_empty("KNOWGRAPH_TRUST_PROXY")
            .and_then(|v| parse_bool_str(&v))
            .unwrap_or(false);

        let mcp_token = env_non_empty("KNOWGRAPH_MCP_TOKEN");
        let metrics_token = env_non_empty("KNOWGRAPH_METRICS_TOKEN");
        let dev_password_gate = env_non_empty("KNOWGRAPH_DEV_PASSWORD_GATE")
            .and_then(|v| parse_bool_str(&v))
            .unwrap_or(false);
        let dev_password = env_non_empty("KNOWGRAPH_PASS");

        Self {
            root,
            static_dir,
            backend,
            gdrive_folder_id: env_non_empty("KNOWGRAPH_GDRIVE_FOLDER_ID"),
            gdrive_folder_name: env_non_empty("KNOWGRAPH_GDRIVE_FOLDER_NAME")
                .unwrap_or_else(|| "knowledge-graphs".to_string()),
            gdrive_credentials: env_non_empty("KNOWGRAPH_GDRIVE_CREDENTIALS")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("credentials.json")),
            gdrive_token: env_non_empty("KNOWGRAPH_GDRIVE_TOKEN")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("token.json")),
            gdrive_client_id: env_non_empty("KNOWGRAPH_GDRIVE_CLIENT_ID"),
            gdrive_client_secret: env_non_empty("KNOWGRAPH_GDRIVE_CLIENT_SECRET"),
            gdrive_redirect_uri: env_non_empty("KNOWGRAPH_GDRIVE_REDIRECT_URI"),
            session_secret: env_non_empty("KNOWGRAPH_SESSION_SECRET"),
            session_ttl_seconds,
            cookie_secure,
            gdrive_token_json: env_non_empty("KNOWGRAPH_GDRIVE_TOKEN_JSON"),
            gdrive_service_account: env_non_empty("KNOWGRAPH_GDRIVE_SERVICE_ACCOUNT"),
            github_owner: env_non_empty("KNOWGRAPH_GITHUB_OWNER"),
            github_repo: env_non_empty("KNOWGRAPH_GITHUB_REPO"),
            github_ref: env_non_empty("KNOWGRAPH_GITHUB_REF")
                .unwrap_or_else(|| "main".to_string()),
            github_prefix: env_non_empty("KNOWGRAPH_GITHUB_PREFIX")
                .unwrap_or_else(|| "knowledge-graphs".to_string()),
            github_token: env_non_empty("KNOWGRAPH_GITHUB_TOKEN")
                .or_else(|| env_non_empty("GITHUB_TOKEN")),
            github_api_base: env_non_empty("KNOWGRAPH_GITHUB_API_BASE"),
            headless,
            watch,
            watch_interval_ms,
            host,
            port,
            log_level,
            precompress_gzip,
            cors_origins,
            reload_token: env_non_empty("KNOWGRAPH_RELOAD_TOKEN"),
            hide_paths,
            lazy_build,
            require_auth,
            max_tenants,
            tenant_idle_ttl_seconds,
            cold_store_threshold,
            trust_proxy,
            mcp_token,
            metrics_token,
            dev_password_gate,
            dev_password,
        }
    }

    pub fn resolved_root(&self) -> PathBuf {
        expand_tilde(&self.root)
    }

    pub fn resolved_static_dir(&self) -> Option<PathBuf> {
        if let Some(ref p) = self.static_dir {
            let expanded = expand_tilde(p);
            if expanded.is_dir() {
                return Some(expanded);
            }
        }
        // Standard fallback locations: Docker /app/static, repo root, or crate dir
        for candidate in [
            Path::new("/app/static"),
            Path::new("web"),
            Path::new("../../web"),
        ] {
            if candidate.is_dir() {
                return Some(candidate.to_path_buf());
            }
        }
        None
    }
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    path.to_path_buf()
}
