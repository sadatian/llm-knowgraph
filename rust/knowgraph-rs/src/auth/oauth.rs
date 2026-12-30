//! Google OAuth2 Authorization Code + PKCE (S256) client for read-only Drive access.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use url::Url;

use crate::config::{expand_tilde, AppConfig};

pub const GOOGLE_AUTH_URI: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_URI: &str = "https://openidconnect.googleapis.com/v1/userinfo";
pub const GOOGLE_REVOKE_URI: &str = "https://oauth2.googleapis.com/revoke";
pub const GOOGLE_DRIVE_ABOUT_URI: &str =
    "https://www.googleapis.com/drive/v3/about?fields=user(emailAddress,displayName,permissionId,photoLink)";

pub const OAUTH_SCOPES: &str =
    "https://www.googleapis.com/auth/drive.readonly openid email profile";

pub const ALLOWED_GOOGLE_HOSTS: &[&str] = &[
    "accounts.google.com",
    "oauth2.googleapis.com",
    "openidconnect.googleapis.com",
    "www.googleapis.com",
];

#[derive(Debug, Clone)]
pub struct OAuthError(pub String);

impl fmt::Display for OAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OAuthError {}

#[derive(Debug, Clone)]
pub struct GDriveOAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: Option<String>,
    pub auth_uri: String,
    pub token_uri: String,
}

pub fn is_allowed_google_host(url_str: &str) -> bool {
    Url::parse(url_str)
        .ok()
        .filter(|u| u.scheme() == "https")
        .and_then(|u| u.host_str().map(|h| ALLOWED_GOOGLE_HOSTS.contains(&h)))
        .unwrap_or(false)
}

impl GDriveOAuthConfig {
    pub fn resolve(config: &AppConfig) -> Option<Self> {
        if let Some(ref cid) = config.gdrive_client_id {
            let trimmed = cid.trim();
            if !trimmed.is_empty() {
                return Some(Self {
                    client_id: trimmed.to_string(),
                    client_secret: config
                        .gdrive_client_secret
                        .as_deref()
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                    redirect_uri: config.gdrive_redirect_uri.clone(),
                    auth_uri: GOOGLE_AUTH_URI.to_string(),
                    token_uri: GOOGLE_TOKEN_URI.to_string(),
                });
            }
        }

        let cred_path = expand_tilde(&config.gdrive_credentials);
        if !cred_path.is_file() {
            return None;
        }
        let raw_bytes = fs::read(&cred_path).ok()?;
        let raw: Value = serde_json::from_slice(&raw_bytes).ok()?;
        let section = raw.get("web").or_else(|| raw.get("installed"))?.as_object()?;
        let client_id = section.get("client_id")?.as_str()?.trim().to_string();
        if client_id.is_empty() {
            return None;
        }
        let client_secret = section
            .get("client_secret")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        let mut auth_uri = section
            .get("auth_uri")
            .and_then(|v| v.as_str())
            .unwrap_or(GOOGLE_AUTH_URI)
            .to_string();
        if !is_allowed_google_host(&auth_uri) {
            auth_uri = GOOGLE_AUTH_URI.to_string();
        }
        let mut token_uri = section
            .get("token_uri")
            .and_then(|v| v.as_str())
            .unwrap_or(GOOGLE_TOKEN_URI)
            .to_string();
        if !is_allowed_google_host(&token_uri) {
            token_uri = GOOGLE_TOKEN_URI.to_string();
        }

        let mut redirect_uri = config.gdrive_redirect_uri.clone();
        if redirect_uri.is_none() {
            if let Some(uris) = section.get("redirect_uris").and_then(|v| v.as_array()) {
                for u in uris {
                    if let Some(s) = u.as_str() {
                        if s.contains("/api/v1/auth/gdrive/callback") {
                            redirect_uri = Some(s.to_string());
                            break;
                        }
                    }
                }
            }
        }

        Some(Self {
            client_id,
            client_secret,
            redirect_uri,
            auth_uri,
            token_uri,
        })
    }
}

pub fn random_urlsafe_token(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).expect("OS CSPRNG unavailable");
    URL_SAFE_NO_PAD.encode(buf)
}

/// Generate RFC 7636 PKCE (code_verifier, S256 code_challenge).
pub fn generate_pkce_pair() -> (String, String) {
    let verifier = random_urlsafe_token(64);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

#[derive(Debug, Clone)]
pub struct UserProfile {
    pub sub: String,
    pub email: String,
    pub name: String,
    pub picture: Option<String>,
}

#[derive(Clone)]
pub struct GDriveOAuthClient {
    pub oauth_config: Option<GDriveOAuthConfig>,
    client: reqwest::Client,
}

impl GDriveOAuthClient {
    pub fn new(oauth_config: Option<GDriveOAuthConfig>, client: reqwest::Client) -> Self {
        Self {
            oauth_config,
            client,
        }
    }

    pub fn is_configured(&self) -> bool {
        self.oauth_config
            .as_ref()
            .map(|c| !c.client_id.is_empty())
            .unwrap_or(false)
    }

    pub fn resolve_redirect_uri(&self, app_config: &AppConfig) -> String {
        if let Some(uri) = self
            .oauth_config
            .as_ref()
            .and_then(|c| c.redirect_uri.as_ref())
        {
            return uri.clone();
        }
        let host = match app_config.host.as_str() {
            "0.0.0.0" | "::" | "" => "127.0.0.1",
            h => h,
        };
        let scheme = if app_config.cookie_secure == Some(true) {
            "https"
        } else {
            "http"
        };
        format!("{scheme}://{host}:{}/api/v1/auth/gdrive/callback", app_config.port)
    }

    pub fn build_authorization_url(
        &self,
        redirect_uri: &str,
        state: &str,
        code_challenge: &str,
    ) -> Result<String, OAuthError> {
        let cfg = self
            .oauth_config
            .as_ref()
            .ok_or_else(|| OAuthError("Google Drive OAuth is not configured".to_string()))?;
        let mut url = Url::parse(&cfg.auth_uri)
            .map_err(|e| OAuthError(format!("Invalid auth_uri: {e}")))?;
        url.query_pairs_mut()
            .append_pair("client_id", &cfg.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", OAUTH_SCOPES)
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent select_account")
            .append_pair("include_granted_scopes", "false")
            .append_pair("state", state)
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256");
        Ok(url.to_string())
    }

    pub async fn exchange_code(
        &self,
        code: &str,
        code_verifier: &str,
        redirect_uri: &str,
    ) -> Result<Value, OAuthError> {
        let cfg = self
            .oauth_config
            .as_ref()
            .ok_or_else(|| OAuthError("Google Drive OAuth is not configured".to_string()))?;
        if !is_allowed_google_host(&cfg.token_uri) {
            return Err(OAuthError("Blocked non-Google OAuth endpoint URL".to_string()));
        }
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", code_verifier),
            ("redirect_uri", redirect_uri),
            ("client_id", cfg.client_id.as_str()),
        ];
        if !cfg.client_secret.is_empty() {
            form.push(("client_secret", cfg.client_secret.as_str()));
        }
        let resp = self
            .client
            .post(&cfg.token_uri)
            .form(&form)
            .send()
            .await
            .map_err(|e| OAuthError(format!("Network error communicating with Google OAuth: {e}")))?;
        if !resp.status().is_success() {
            return Err(OAuthError(format!(
                "Google OAuth token exchange failed (HTTP {})",
                resp.status().as_u16()
            )));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|e| OAuthError(format!("Invalid Google OAuth token JSON: {e}")))?;
        if data.get("access_token").and_then(|v| v.as_str()).is_none() {
            return Err(OAuthError(
                "Google OAuth token response missing access_token".to_string(),
            ));
        }
        Ok(data)
    }

    pub async fn refresh_token(&self, refresh_token: &str) -> Result<Value, OAuthError> {
        let cfg = self
            .oauth_config
            .as_ref()
            .ok_or_else(|| OAuthError("Google Drive OAuth is not configured".to_string()))?;
        if !is_allowed_google_host(&cfg.token_uri) {
            return Err(OAuthError("Blocked non-Google OAuth endpoint URL".to_string()));
        }
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", cfg.client_id.as_str()),
        ];
        if !cfg.client_secret.is_empty() {
            form.push(("client_secret", cfg.client_secret.as_str()));
        }
        let resp = self
            .client
            .post(&cfg.token_uri)
            .form(&form)
            .send()
            .await
            .map_err(|e| OAuthError(format!("Network error refreshing Google OAuth token: {e}")))?;
        if !resp.status().is_success() {
            return Err(OAuthError(format!(
                "Google OAuth token refresh failed (HTTP {})",
                resp.status().as_u16()
            )));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|e| OAuthError(format!("Invalid Google OAuth refresh JSON: {e}")))?;
        if data.get("access_token").and_then(|v| v.as_str()).is_none() {
            return Err(OAuthError(
                "Google OAuth refresh response missing access_token".to_string(),
            ));
        }
        Ok(data)
    }

    pub async fn fetch_user_profile(&self, access_token: &str) -> Result<UserProfile, OAuthError> {
        if let Ok(resp) = self
            .client
            .get(GOOGLE_USERINFO_URI)
            .bearer_auth(access_token)
            .header("Accept", "application/json")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(data) = resp.json::<Value>().await {
                    if let Some(sub) = data.get("sub").and_then(|v| v.as_str()) {
                        let email = data.get("email").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let name = data
                            .get("name")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| {
                                if !email.is_empty() {
                                    email.clone()
                                } else {
                                    "Google User".to_string()
                                }
                            });
                        let picture = data
                            .get("picture")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        return Ok(UserProfile {
                            sub: sub.to_string(),
                            email,
                            name,
                            picture,
                        });
                    }
                }
            }
        }

        if let Ok(resp) = self
            .client
            .get(GOOGLE_DRIVE_ABOUT_URI)
            .bearer_auth(access_token)
            .header("Accept", "application/json")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(data) = resp.json::<Value>().await {
                    if let Some(user) = data.get("user").and_then(|v| v.as_object()) {
                        let sub = user
                            .get("permissionId")
                            .or_else(|| user.get("emailAddress"))
                            .and_then(|v| v.as_str());
                        if let Some(sub_s) = sub {
                            let email = user
                                .get("emailAddress")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = user
                                .get("displayName")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| {
                                    if !email.is_empty() {
                                        email.clone()
                                    } else {
                                        "Google User".to_string()
                                    }
                                });
                            let picture = user
                                .get("photoLink")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            return Ok(UserProfile {
                                sub: sub_s.to_string(),
                                email,
                                name,
                                picture,
                            });
                        }
                    }
                }
            }
        }

        Err(OAuthError(
            "Failed to retrieve authenticated Google user identity".to_string(),
        ))
    }

    pub async fn revoke_token(&self, token: &str) {
        if token.is_empty() {
            return;
        }
        let _ = self
            .client
            .post(GOOGLE_REVOKE_URI)
            .form(&[("token", token)])
            .send()
            .await;
    }
}
