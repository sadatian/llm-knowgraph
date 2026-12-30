//! Thread-safe server-side session manager with HMAC-SHA256 signed cookies, CSRF tokens, and PKCE state binding.

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use hmac::{Hmac, Mac};
use parking_lot::RwLock;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

use crate::auth::oauth::{generate_pkce_pair, random_urlsafe_token, GDriveOAuthClient, OAuthError};

pub const SESSION_COOKIE: &str = "knowgraph_sid";
pub const OAUTH_TX_COOKIE: &str = "knowgraph_oauth_tx";
const OAUTH_STATE_TTL_S: u64 = 600;
const MAX_SESSIONS: usize = 512;
const MAX_PENDING_STATES: usize = 512;
const DEFAULT_LOCAL_CACHE_REVALIDATE_TTL: Duration = Duration::from_secs(5);
const ENVELOPE_AAD_PREFIX: &[u8] = b"knowgraph:aead:v5:";

type HmacSha256 = Hmac<Sha256>;

/// Derive a 32-byte domain-separated subkey from `master` using `SHA-256(domain || ":" || master)`.
pub fn derive_subkey(master: &[u8], domain: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(domain);
    h.update(b":");
    h.update(master);
    h.finalize().into()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PendingOAuthState {
    pub state: String,
    pub code_verifier: String,
    pub browser_nonce: String,
    pub created_at: u64,
}

#[derive(Debug)]
pub struct UserSessionInner {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: u64,
    pub selected_folder_id: Option<String>,
    pub selected_folder_name: Option<String>,
    pub active_mode: String, // "local" | "gdrive"
    pub last_seen_at: u64,
}

#[derive(Debug)]
pub struct UserSession {
    pub session_id: String,
    pub csrf_token: String,
    pub user_sub: String,
    pub email: String,
    pub name: String,
    pub picture: Option<String>,
    pub created_at: u64,
    pub inner: Mutex<UserSessionInner>,
}

pub type UserExpiredCallback = Arc<dyn Fn(&str) + Send + Sync>;

pub struct SessionManager {
    secret_bytes: [u8; 32],
    cookie_mac_key: [u8; 32],
    pub ttl_seconds: u64,
    oauth_client: GDriveOAuthClient,
    sessions: RwLock<HashMap<String, (Arc<UserSession>, Instant)>>,
    pending: RwLock<HashMap<String, PendingOAuthState>>,
    on_user_expired: RwLock<Option<UserExpiredCallback>>,
    external_store: RwLock<Option<Arc<dyn SessionStore>>>,
    local_cache_ttl: RwLock<Duration>,
}

fn snapshot_session(s: &UserSession, inner: &UserSessionInner) -> SessionRecord {
    SessionRecord {
        session_id: s.session_id.clone(),
        csrf_token: s.csrf_token.clone(),
        user_sub: s.user_sub.clone(),
        email: s.email.clone(),
        name: s.name.clone(),
        picture: s.picture.clone(),
        created_at: s.created_at,
        access_token: inner.access_token.clone(),
        refresh_token: inner.refresh_token.clone(),
        expires_at: inner.expires_at,
        selected_folder_id: inner.selected_folder_id.clone(),
        selected_folder_name: inner.selected_folder_name.clone(),
        active_mode: inner.active_mode.clone(),
        last_seen_at: inner.last_seen_at,
    }
}

fn restore_session(rec: SessionRecord) -> Arc<UserSession> {
    Arc::new(UserSession {
        session_id: rec.session_id,
        csrf_token: rec.csrf_token,
        user_sub: rec.user_sub,
        email: rec.email,
        name: rec.name,
        picture: rec.picture,
        created_at: rec.created_at,
        inner: Mutex::new(UserSessionInner {
            access_token: rec.access_token,
            refresh_token: rec.refresh_token,
            expires_at: rec.expires_at,
            selected_folder_id: rec.selected_folder_id,
            selected_folder_name: rec.selected_folder_name,
            active_mode: rec.active_mode,
            last_seen_at: rec.last_seen_at,
        }),
    })
}

impl SessionManager {
    pub fn new(
        secret: Option<&str>,
        ttl_seconds: u64,
        oauth_client: GDriveOAuthClient,
    ) -> Self {
        let mut secret_bytes = [0u8; 32];
        if let Some(s) = secret.filter(|v| !v.is_empty()) {
            let digest = Sha256::digest(s.as_bytes());
            secret_bytes.copy_from_slice(&digest);
        } else {
            getrandom::fill(&mut secret_bytes).expect("OS CSPRNG unavailable");
        }
        let cookie_mac_key = derive_subkey(&secret_bytes, b"knowgraph:cookie-mac:v1");
        Self {
            secret_bytes,
            cookie_mac_key,
            ttl_seconds: ttl_seconds.max(300),
            oauth_client,
            sessions: RwLock::new(HashMap::new()),
            pending: RwLock::new(HashMap::new()),
            on_user_expired: RwLock::new(None),
            external_store: RwLock::new(None),
            local_cache_ttl: RwLock::new(DEFAULT_LOCAL_CACHE_REVALIDATE_TTL),
        }
    }

    pub fn with_external_store(self, store: Arc<dyn SessionStore>) -> Self {
        *self.external_store.write() = Some(store);
        self
    }

    pub fn set_external_store(&self, store: Arc<dyn SessionStore>) {
        *self.external_store.write() = Some(store);
    }

    pub fn with_local_cache_ttl(self, ttl: Duration) -> Self {
        *self.local_cache_ttl.write() = ttl;
        self
    }

    pub fn set_local_cache_ttl(&self, ttl: Duration) {
        *self.local_cache_ttl.write() = ttl;
    }

    pub fn secret_bytes(&self) -> &[u8; 32] {
        &self.secret_bytes
    }

    pub fn set_on_user_expired(&self, cb: UserExpiredCallback) {
        *self.on_user_expired.write() = Some(cb);
    }

    pub async fn persist_session(&self, session: &UserSession) {
        let store = self.external_store.read().clone();
        let Some(store) = store else {
            return;
        };
        let rec = {
            let inner = session.inner.lock().await;
            snapshot_session(session, &inner)
        };
        if let Err(e) = store.put(&rec.session_id, &rec, self.ttl_seconds).await {
            tracing::warn!("Failed to persist session to external store: {e}");
        }
    }

    fn spawn_persist_session(&self, session: Arc<UserSession>) {
        let Some(store) = self.external_store.read().clone() else {
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let ttl = self.ttl_seconds;
        handle.spawn(async move {
            let rec = {
                let inner = session.inner.lock().await;
                snapshot_session(&session, &inner)
            };
            if let Err(e) = store.put(&rec.session_id, &rec, ttl).await {
                tracing::warn!("Failed to persist session to external store: {e}");
            }
        });
    }

    fn prune_expired_locked(
        &self,
        guard: &mut HashMap<String, (Arc<UserSession>, Instant)>,
        now: u64,
    ) -> Vec<String> {
        let mut expired_subs = std::collections::HashSet::new();
        guard.retain(|_, (s, _)| {
            let keep = match s.inner.try_lock() {
                Ok(inner) => now.saturating_sub(inner.last_seen_at) <= self.ttl_seconds,
                Err(_) => true,
            };
            if !keep {
                expired_subs.insert(s.user_sub.clone());
            }
            keep
        });
        if expired_subs.is_empty() {
            return Vec::new();
        }
        expired_subs
            .into_iter()
            .filter(|sub| !guard.values().any(|(s, _)| s.user_sub == *sub))
            .collect()
    }

    fn notify_expired_users(&self, user_subs: Vec<String>) {
        if user_subs.is_empty() {
            return;
        }
        let cb = self.on_user_expired.read().clone();
        if let Some(cb) = cb {
            for sub in user_subs {
                cb(&sub);
            }
        }
    }

    pub fn prune_expired_sessions(&self) -> Vec<String> {
        let now = now_secs();
        let orphaned = {
            let mut guard = self.sessions.write();
            self.prune_expired_locked(&mut guard, now)
        };
        self.notify_expired_users(orphaned.clone());
        orphaned
    }

    fn sign(&self, value: &str) -> String {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.cookie_mac_key).unwrap();
        mac.update(value.as_bytes());
        let sig = hex::encode(mac.finalize().into_bytes());
        format!("{value}.{sig}")
    }

    pub fn unsign(&self, signed: Option<&str>) -> Option<String> {
        let s = signed?;
        let (val, mac_hex) = s.rsplit_once('.')?;
        if val.is_empty() || mac_hex.is_empty() {
            return None;
        }
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.cookie_mac_key).unwrap();
        mac.update(val.as_bytes());
        let expected = hex::encode(mac.finalize().into_bytes());
        if expected.as_bytes().ct_eq(mac_hex.as_bytes()).into() {
            Some(val.to_string())
        } else {
            None
        }
    }

    pub async fn create_oauth_transaction(&self) -> (String, String, String) {
        let now = now_secs();
        let state = random_urlsafe_token(32);
        let browser_nonce = random_urlsafe_token(32);
        let (code_verifier, code_challenge) = generate_pkce_pair();
        let pending_rec = PendingOAuthState {
            state: state.clone(),
            code_verifier,
            browser_nonce: browser_nonce.clone(),
            created_at: now,
        };
        {
            let mut guard = self.pending.write();
            guard.retain(|_, v| now.saturating_sub(v.created_at) <= OAUTH_STATE_TTL_S);
            if guard.len() >= MAX_PENDING_STATES {
                if let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, v)| v.created_at)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_key);
                }
            }
            guard.insert(state.clone(), pending_rec.clone());
        }
        let external = self.external_store.read().clone();
        if let Some(store) = external {
            if let Err(e) = store
                .put_oauth_state(&state, &pending_rec, OAUTH_STATE_TTL_S)
                .await
            {
                tracing::warn!("Failed to persist OAuth PKCE state to external store: {e}");
            }
        }
        (state, code_challenge, self.sign(&browser_nonce))
    }

    pub async fn consume_oauth_transaction(
        &self,
        state: &str,
        signed_tx_cookie: Option<&str>,
    ) -> Result<PendingOAuthState, OAuthError> {
        let now = now_secs();
        let cookie_nonce = self
            .unsign(signed_tx_cookie)
            .ok_or_else(|| OAuthError("Missing or invalid OAuth state/transaction cookie".to_string()))?;
        if state.is_empty() {
            return Err(OAuthError(
                "Missing or invalid OAuth state/transaction cookie".to_string(),
            ));
        }
        let local_tx = {
            let mut guard = self.pending.write();
            guard.retain(|_, v| now.saturating_sub(v.created_at) <= OAUTH_STATE_TTL_S);
            guard.remove(state)
        };

        let external = self.external_store.read().clone();
        let tx = if let Some(store) = external {
            // External store is authoritative for cluster-wide single-use PKCE consumption
            match store.take_oauth_state(state).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("External OAuth PKCE state lookup failed: {e}");
                    None
                }
            }
        } else {
            local_tx
        }
        .filter(|t| now.saturating_sub(t.created_at) <= OAUTH_STATE_TTL_S)
        .ok_or_else(|| OAuthError("OAuth state expired or already used".to_string()))?;

        if !bool::from(tx.browser_nonce.as_bytes().ct_eq(cookie_nonce.as_bytes())) {
            return Err(OAuthError("OAuth transaction cookie mismatch".to_string()));
        }
        Ok(tx)
    }

    fn insert_session_local(&self, sess: Arc<UserSession>, now: u64) -> String {
        let session_id = sess.session_id.clone();
        let orphaned = {
            let mut guard = self.sessions.write();
            let mut expired = self.prune_expired_locked(&mut guard, now);
            if guard.len() >= MAX_SESSIONS {
                if let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, (s, _))| s.created_at)
                    .map(|(k, _)| k.clone())
                {
                    if let Some((removed, _)) = guard.remove(&oldest_key) {
                        if !guard.values().any(|(s, _)| s.user_sub == removed.user_sub)
                            && !expired.contains(&removed.user_sub)
                        {
                            expired.push(removed.user_sub.clone());
                        }
                    }
                }
            }
            guard.insert(session_id.clone(), (sess, Instant::now()));
            expired
        };
        self.notify_expired_users(orphaned);
        self.sign(&session_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_session(
        user_sub: String,
        email: String,
        name: String,
        picture: Option<String>,
        access_token: String,
        refresh_token: Option<String>,
        expires_in: u64,
        now: u64,
    ) -> Arc<UserSession> {
        let session_id = random_urlsafe_token(32);
        let csrf_token = random_urlsafe_token(32);
        Arc::new(UserSession {
            session_id,
            csrf_token,
            user_sub,
            email,
            name,
            picture,
            created_at: now,
            inner: Mutex::new(UserSessionInner {
                access_token,
                refresh_token,
                expires_at: now + expires_in.max(60).saturating_sub(30),
                selected_folder_id: None,
                selected_folder_name: None,
                active_mode: "local".to_string(),
                last_seen_at: now,
            }),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_session(
        &self,
        user_sub: String,
        email: String,
        name: String,
        picture: Option<String>,
        access_token: String,
        refresh_token: Option<String>,
        expires_in: u64,
    ) -> (Arc<UserSession>, String) {
        let now = now_secs();
        let sess = Self::build_session(
            user_sub,
            email,
            name,
            picture,
            access_token,
            refresh_token,
            expires_in,
            now,
        );
        self.spawn_persist_session(Arc::clone(&sess));
        let signed = self.insert_session_local(Arc::clone(&sess), now);
        (sess, signed)
    }

    /// Create a session and await persistence to the external store (if configured)
    /// so subsequent requests routed to another replica immediately see the session.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_session_async(
        &self,
        user_sub: String,
        email: String,
        name: String,
        picture: Option<String>,
        access_token: String,
        refresh_token: Option<String>,
        expires_in: u64,
    ) -> (Arc<UserSession>, String) {
        let now = now_secs();
        let sess = Self::build_session(
            user_sub,
            email,
            name,
            picture,
            access_token,
            refresh_token,
            expires_in,
            now,
        );
        let signed = self.insert_session_local(Arc::clone(&sess), now);
        self.persist_session(&sess).await;
        (sess, signed)
    }

    pub async fn get_session(&self, signed_cookie: Option<&str>) -> Option<Arc<UserSession>> {
        let sid = self.unsign(signed_cookie)?;
        let now = now_secs();
        let external = self.external_store.read().clone();
        let cache_ttl = *self.local_cache_ttl.read();

        let local_entry = self.sessions.read().get(&sid).cloned();
        let need_remote = match (&local_entry, &external) {
            (None, Some(_)) => true,
            (Some((_, cached_at)), Some(_)) => cached_at.elapsed() >= cache_ttl,
            _ => false,
        };

        let sess = if need_remote {
            let store = external.as_ref()?;
            match store.get(&sid).await {
                Ok(Some(rec)) => {
                    if now.saturating_sub(rec.last_seen_at) > self.ttl_seconds {
                        let _ = store.delete(&sid).await;
                        self.sessions.write().remove(&sid);
                        return None;
                    }
                    let restored = restore_session(rec);
                    let orphaned = {
                        let mut guard = self.sessions.write();
                        let mut expired = self.prune_expired_locked(&mut guard, now);
                        if guard.len() >= MAX_SESSIONS && !guard.contains_key(&sid) {
                            if let Some(oldest_key) = guard
                                .iter()
                                .min_by_key(|(_, (s, _))| s.created_at)
                                .map(|(k, _)| k.clone())
                            {
                                if let Some((removed, _)) = guard.remove(&oldest_key) {
                                    if !guard.values().any(|(s, _)| s.user_sub == removed.user_sub)
                                        && !expired.contains(&removed.user_sub)
                                    {
                                        expired.push(removed.user_sub.clone());
                                    }
                                }
                            }
                        }
                        guard.insert(sid.clone(), (Arc::clone(&restored), Instant::now()));
                        expired
                    };
                    self.notify_expired_users(orphaned);
                    restored
                }
                Ok(None) => {
                    // Session was deleted/logged out on another replica — invalidate local cache
                    let removed_opt = self.sessions.write().remove(&sid);
                    if let Some((removed, _)) = removed_opt {
                        let still_active = self
                            .sessions
                            .read()
                            .values()
                            .any(|(s, _)| s.user_sub == removed.user_sub);
                        if !still_active {
                            self.notify_expired_users(vec![removed.user_sub.clone()]);
                        }
                    }
                    return None;
                }
                Err(e) => {
                    tracing::warn!("External session store lookup failed: {e}");
                    return None;
                }
            }
        } else {
            local_entry?.0
        };

        let mut inner = sess.inner.lock().await;
        if now.saturating_sub(inner.last_seen_at) > self.ttl_seconds {
            drop(inner);
            let orphaned = {
                let mut guard = self.sessions.write();
                guard.remove(&sid);
                let mut expired = self.prune_expired_locked(&mut guard, now);
                if !guard.values().any(|(s, _)| s.user_sub == sess.user_sub)
                    && !expired.contains(&sess.user_sub)
                {
                    expired.push(sess.user_sub.clone());
                }
                expired
            };
            if let Some(store) = external {
                if let Err(e) = store.delete(&sid).await {
                    tracing::warn!("External session store delete failed: {e}");
                }
            }
            self.notify_expired_users(orphaned);
            return None;
        }
        inner.last_seen_at = now;
        drop(inner);
        Some(sess)
    }

    pub async fn set_selected_folder(
        &self,
        session: &UserSession,
        folder_id: Option<String>,
        folder_name: Option<String>,
    ) {
        {
            let mut inner = session.inner.lock().await;
            if folder_id.is_some() {
                inner.active_mode = "gdrive".to_string();
            }
            inner.selected_folder_id = folder_id;
            inner.selected_folder_name = folder_name;
            inner.last_seen_at = now_secs();
        }
        self.persist_session(session).await;
    }

    pub async fn set_active_mode(&self, session: &UserSession, mode: impl Into<String>) {
        {
            let mut inner = session.inner.lock().await;
            inner.active_mode = mode.into();
            inner.last_seen_at = now_secs();
        }
        self.persist_session(session).await;
    }

    pub fn verify_csrf(&self, session: &UserSession, provided: Option<&str>) -> bool {
        let Some(p) = provided else { return false };
        session.csrf_token.as_bytes().ct_eq(p.as_bytes()).into()
    }

    pub async fn get_valid_access_token(&self, session: &UserSession) -> Result<String, OAuthError> {
        let mut inner = session.inner.lock().await;
        let now = now_secs();
        if now < inner.expires_at && !inner.access_token.is_empty() {
            return Ok(inner.access_token.clone());
        }
        let refresh = inner
            .refresh_token
            .clone()
            .ok_or_else(|| OAuthError("Google Drive session expired; please sign in again".to_string()))?;
        let refreshed = self.oauth_client.refresh_token(&refresh).await?;
        let new_access = refreshed
            .get("access_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| OAuthError("Refresh response missing access_token".to_string()))?
            .to_string();
        inner.access_token = new_access.clone();
        if let Some(new_ref) = refreshed.get("refresh_token").and_then(|v| v.as_str()) {
            inner.refresh_token = Some(new_ref.to_string());
        }
        let expires_in = refreshed
            .get("expires_in")
            .and_then(|v| v.as_u64())
            .unwrap_or(3600);
        inner.expires_at = now + expires_in.max(60).saturating_sub(30);
        drop(inner);
        self.persist_session(session).await;
        Ok(new_access)
    }

    pub async fn delete_session(&self, signed_cookie: Option<&str>) -> Option<Arc<UserSession>> {
        let sid = self.unsign(signed_cookie)?;
        let local_sess = self.sessions.write().remove(&sid).map(|(s, _)| s);
        let external = self.external_store.read().clone();
        let sess = match (local_sess, external) {
            (Some(s), Some(store)) => {
                if let Err(e) = store.delete(&sid).await {
                    tracing::warn!("External session store delete failed: {e}");
                }
                s
            }
            (Some(s), None) => s,
            (None, Some(store)) => {
                // Fetch from external store before deleting so Google OAuth token revocation runs
                let fetched = match store.get(&sid).await {
                    Ok(Some(rec)) => Some(restore_session(rec)),
                    Ok(None) => None,
                    Err(e) => {
                        tracing::warn!("External session store fetch-before-delete failed: {e}");
                        None
                    }
                };
                if let Err(e) = store.delete(&sid).await {
                    tracing::warn!("External session store delete failed: {e}");
                }
                fetched?
            }
            (None, None) => return None,
        };
        let token_to_revoke = {
            let inner = sess.inner.lock().await;
            inner
                .refresh_token
                .clone()
                .or_else(|| Some(inner.access_token.clone()))
        };
        if let Some(tok) = token_to_revoke {
            self.oauth_client.revoke_token(&tok).await;
        }
        Some(sess)
    }

    pub fn has_active_sessions_for_user(&self, user_sub: &str) -> bool {
        let now = now_secs();
        let (has_active, orphaned) = {
            let mut guard = self.sessions.write();
            let expired = self.prune_expired_locked(&mut guard, now);
            let active = guard.values().any(|(s, _)| s.user_sub == user_sub);
            (active, expired)
        };
        self.notify_expired_users(orphaned);
        has_active
    }
}

/// Serializable snapshot of a user session stored encrypted-at-rest in external SessionStore backends.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SessionRecord {
    pub session_id: String,
    pub csrf_token: String,
    pub user_sub: String,
    pub email: String,
    pub name: String,
    pub picture: Option<String>,
    pub created_at: u64,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: u64,
    pub selected_folder_id: Option<String>,
    pub selected_folder_name: Option<String>,
    pub active_mode: String,
    pub last_seen_at: u64,
}

/// Pluggable session storage trait enabling multi-replica deployments (`maxScale > 1`).
/// OAuth access/refresh tokens MUST be encrypted at rest before leaving server memory.
#[async_trait::async_trait]
pub trait SessionStore: Send + Sync {
    async fn put(&self, sid: &str, record: &SessionRecord, ttl_seconds: u64) -> Result<(), String>;
    async fn get(&self, sid: &str) -> Result<Option<SessionRecord>, String>;
    async fn delete(&self, sid: &str) -> Result<(), String>;
    async fn put_oauth_state(
        &self,
        _state: &str,
        _pending: &PendingOAuthState,
        _ttl_seconds: u64,
    ) -> Result<(), String> {
        Ok(())
    }
    async fn take_oauth_state(&self, _state: &str) -> Result<Option<PendingOAuthState>, String> {
        Ok(None)
    }
}

fn build_aead_aad(aad_key: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(ENVELOPE_AAD_PREFIX.len() + aad_key.len());
    aad.extend_from_slice(ENVELOPE_AAD_PREFIX);
    aad.extend_from_slice(aad_key.as_bytes());
    aad
}

/// ChaCha20-Poly1305 AEAD envelope with domain-separated `k_enc` and AAD binding (`aad_key`):
/// `base64url(nonce[12] || ciphertext_and_poly1305_tag)`.
pub fn seal_session_json(
    k_enc: &[u8; 32],
    aad_key: &str,
    plaintext: &[u8],
) -> Result<String, String> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;

    let cipher = ChaCha20Poly1305::new(k_enc.into());
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes).map_err(|e| format!("CSPRNG error: {e}"))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let aad = build_aead_aad(aad_key);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|e| format!("AEAD seal error: {e}"))?;

    let mut blob = Vec::with_capacity(12 + ciphertext.len());
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);
    Ok(URL_SAFE_NO_PAD.encode(blob))
}

/// Authenticate and decrypt a ChaCha20-Poly1305 sealed envelope using `k_enc` and `aad_key`.
pub fn open_session_json(k_enc: &[u8; 32], aad_key: &str, encoded: &str) -> Option<Vec<u8>> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;

    let blob = URL_SAFE_NO_PAD.decode(encoded.as_bytes()).ok()?;
    if blob.len() < 12 + 16 {
        return None;
    }
    let (nonce_bytes, ciphertext) = blob.split_at(12);
    let cipher = ChaCha20Poly1305::new(k_enc.into());
    let nonce = Nonce::from_slice(nonce_bytes);
    let aad = build_aead_aad(aad_key);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .ok()
}

/// Upstash Redis REST API `SessionStore` implementation with AEAD-encrypted OAuth tokens.
/// Configured via `UPSTASH_REDIS_REST_URL` and `UPSTASH_REDIS_REST_TOKEN`.
pub struct UpstashRedisSessionStore {
    client: reqwest::Client,
    base_url: String,
    token: String,
    enc_key: [u8; 32],
    key_prefix: String,
    oauth_key_prefix: String,
}

impl UpstashRedisSessionStore {
    pub fn new(
        client: reqwest::Client,
        base_url: String,
        token: String,
        secret: &[u8; 32],
    ) -> Self {
        let enc_key = derive_subkey(secret, b"knowgraph:session-aead:v5");
        Self {
            client,
            base_url: base_url.trim_end_matches('/').to_string(),
            token,
            enc_key,
            key_prefix: "kg:sid:".to_string(),
            oauth_key_prefix: "kg:oauth:".to_string(),
        }
    }

    pub fn from_config(
        client: reqwest::Client,
        url: Option<&str>,
        token: Option<&str>,
        secret: &[u8; 32],
    ) -> Option<Self> {
        let url = url?.trim();
        let token = token?.trim();
        if url.is_empty() || token.is_empty() {
            return None;
        }
        Some(Self::new(client, url.to_string(), token.to_string(), secret))
    }

    pub fn from_env(client: reqwest::Client, secret: &[u8; 32]) -> Option<Self> {
        let url = std::env::var("UPSTASH_REDIS_REST_URL").ok()?;
        let token = std::env::var("UPSTASH_REDIS_REST_TOKEN").ok()?;
        Self::from_config(client, Some(&url), Some(&token), secret)
    }

    fn redis_key(&self, sid: &str) -> String {
        let digest = Sha256::digest(sid.as_bytes());
        format!("{}{}", self.key_prefix, hex::encode(&digest[..16]))
    }

    fn oauth_redis_key(&self, state: &str) -> String {
        let digest = Sha256::digest(state.as_bytes());
        format!("{}{}", self.oauth_key_prefix, hex::encode(&digest[..16]))
    }
}

#[async_trait::async_trait]
impl SessionStore for UpstashRedisSessionStore {
    async fn put(&self, sid: &str, record: &SessionRecord, ttl_seconds: u64) -> Result<(), String> {
        let plaintext = serde_json::to_vec(record).map_err(|e| e.to_string())?;
        let key = self.redis_key(sid);
        let sealed = seal_session_json(&self.enc_key, &key, &plaintext)?;
        let url = format!("{}/set/{key}?EX={ttl_seconds}", self.base_url);
        let resp = self
            .client
            .post(&url)
            .bearer_auth(&self.token)
            .body(sealed)
            .send()
            .await
            .map_err(|e| format!("Redis SET error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Redis SET failed with HTTP {}", resp.status()));
        }
        Ok(())
    }

    async fn get(&self, sid: &str) -> Result<Option<SessionRecord>, String> {
        let key = self.redis_key(sid);
        let url = format!("{}/get/{key}", self.base_url);
        let resp = self
            .client
            .get(&url)
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| format!("Redis GET error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Redis GET failed with HTTP {}", resp.status()));
        }
        let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        let Some(encoded) = body.get("result").and_then(|v| v.as_str()) else {
            return Ok(None);
        };
        let Some(plaintext) = open_session_json(&self.enc_key, &key, encoded) else {
            return Err("Failed to decrypt or authenticate session record".to_string());
        };
        let rec: SessionRecord = serde_json::from_slice(&plaintext).map_err(|e| e.to_string())?;
        Ok(Some(rec))
    }

    async fn delete(&self, sid: &str) -> Result<(), String> {
        let key = self.redis_key(sid);
        let url = format!("{}/del/{key}", self.base_url);
        let resp = self
            .client
            .post(&url)
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| format!("Redis DEL error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Redis DEL failed with HTTP {}", resp.status()));
        }
        Ok(())
    }

    async fn put_oauth_state(
        &self,
        state: &str,
        pending: &PendingOAuthState,
        ttl_seconds: u64,
    ) -> Result<(), String> {
        let plaintext = serde_json::to_vec(pending).map_err(|e| e.to_string())?;
        let key = self.oauth_redis_key(state);
        let sealed = seal_session_json(&self.enc_key, &key, &plaintext)?;
        let url = format!("{}/set/{key}?EX={ttl_seconds}", self.base_url);
        let resp = self
            .client
            .post(&url)
            .bearer_auth(&self.token)
            .body(sealed)
            .send()
            .await
            .map_err(|e| format!("Redis SET oauth error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "Redis SET oauth failed with HTTP {}",
                resp.status()
            ));
        }
        Ok(())
    }

    async fn take_oauth_state(&self, state: &str) -> Result<Option<PendingOAuthState>, String> {
        let key = self.oauth_redis_key(state);
        let get_url = format!("{}/get/{key}", self.base_url);
        let resp = self
            .client
            .get(&get_url)
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| format!("Redis GET oauth error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "Redis GET oauth failed with HTTP {}",
                resp.status()
            ));
        }
        let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        let Some(encoded) = body.get("result").and_then(|v| v.as_str()) else {
            return Ok(None);
        };
        let del_url = format!("{}/del/{key}", self.base_url);
        let del_resp = self
            .client
            .post(&del_url)
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| format!("Redis DEL oauth error: {e}"))?;
        if !del_resp.status().is_success() {
            return Err(format!(
                "Redis DEL oauth failed with HTTP {}",
                del_resp.status()
            ));
        }
        // Only treat the state as consumed if DEL actually removed it (single-use guard)
        let del_body: serde_json::Value = del_resp.json().await.map_err(|e| e.to_string())?;
        if del_body.get("result").and_then(|v| v.as_u64()) != Some(1) {
            return Ok(None);
        }
        let Some(plaintext) = open_session_json(&self.enc_key, &key, encoded) else {
            return Err("Failed to decrypt or authenticate OAuth state record".to_string());
        };
        let pending: PendingOAuthState =
            serde_json::from_slice(&plaintext).map_err(|e| e.to_string())?;
        Ok(Some(pending))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn has_active_sessions_for_user_prunes_expired_sessions() {
        let client = reqwest::Client::new();
        let oauth = GDriveOAuthClient::new(None, client);
        let sm = SessionManager::new(Some("test-secret"), 300, oauth);

        let (sess, _cookie) = sm.create_session(
            "zombie-user".to_string(),
            "z@example.com".to_string(),
            "Zombie".to_string(),
            None,
            "tok".to_string(),
            None,
            3600,
        );
        assert!(sm.has_active_sessions_for_user("zombie-user"));

        // Force session to be expired beyond ttl_seconds
        {
            let mut inner = sess.inner.lock().await;
            inner.last_seen_at = now_secs().saturating_sub(sm.ttl_seconds + 10);
        }

        assert!(!sm.has_active_sessions_for_user("zombie-user"));
        assert!(sm.sessions.read().is_empty());
    }

    #[tokio::test]
    async fn expired_last_session_triggers_on_user_expired_callback() {
        let client = reqwest::Client::new();
        let oauth = GDriveOAuthClient::new(None, client);
        let sm = SessionManager::new(Some("test-secret"), 300, oauth);
        let purged = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
        let purged_clone = Arc::clone(&purged);
        sm.set_on_user_expired(Arc::new(move |sub| {
            purged_clone.lock().push(sub.to_string());
        }));

        let (sess_a, _cookie_a) = sm.create_session(
            "user-multi".to_string(),
            "m@example.com".to_string(),
            "Multi".to_string(),
            None,
            "tok1".to_string(),
            None,
            3600,
        );
        let (sess_b, _cookie_b) = sm.create_session(
            "user-multi".to_string(),
            "m@example.com".to_string(),
            "Multi".to_string(),
            None,
            "tok2".to_string(),
            None,
            3600,
        );

        // Expire only session A: user still has session B, so callback must NOT fire
        {
            let mut inner = sess_a.inner.lock().await;
            inner.last_seen_at = now_secs().saturating_sub(sm.ttl_seconds + 10);
        }
        assert!(sm.has_active_sessions_for_user("user-multi"));
        assert!(purged.lock().is_empty());

        // Expire session B: now user has no active sessions, callback MUST fire
        {
            let mut inner = sess_b.inner.lock().await;
            inner.last_seen_at = now_secs().saturating_sub(sm.ttl_seconds + 10);
        }
        assert!(!sm.has_active_sessions_for_user("user-multi"));
        assert_eq!(purged.lock().as_slice(), &["user-multi".to_string()]);
    }

    #[test]
    fn session_envelope_roundtrip_tamper_and_aad_swap_rejection() {
        let master = [0x42u8; 32];
        let k_aead = derive_subkey(&master, b"knowgraph:session-aead:v5");
        let k_cookie = derive_subkey(&master, b"knowgraph:cookie-mac:v1");
        assert_ne!(k_aead, k_cookie);

        let payload = br#"{"session_id":"sid-1","access_token":"secret-oauth-tok"}"#;
        let sealed = seal_session_json(&k_aead, "kg:sid:A", payload).expect("seal succeeds");
        assert!(!sealed.contains("secret-oauth-tok"));

        let opened = open_session_json(&k_aead, "kg:sid:A", &sealed).expect("open succeeds");
        assert_eq!(opened, payload);

        // Moving a valid ciphertext blob from kg:sid:A to kg:sid:B MUST fail AAD authentication
        assert!(open_session_json(&k_aead, "kg:sid:B", &sealed).is_none());

        // Wrong key MUST fail Poly1305 authentication
        let bad_key = [0x99u8; 32];
        assert!(open_session_json(&bad_key, "kg:sid:A", &sealed).is_none());

        // Tampered ciphertext/tag MUST fail authentication
        let mut tampered = sealed.clone();
        let last = if tampered.ends_with('a') { 'b' } else { 'a' };
        tampered.pop();
        tampered.push(last);
        assert!(open_session_json(&k_aead, "kg:sid:A", &tampered).is_none());
    }

    struct InMemorySessionStore {
        records: RwLock<HashMap<String, SessionRecord>>,
        oauth_states: RwLock<HashMap<String, PendingOAuthState>>,
    }

    impl InMemorySessionStore {
        fn new() -> Self {
            Self {
                records: RwLock::new(HashMap::new()),
                oauth_states: RwLock::new(HashMap::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl SessionStore for InMemorySessionStore {
        async fn put(
            &self,
            sid: &str,
            record: &SessionRecord,
            _ttl_seconds: u64,
        ) -> Result<(), String> {
            self.records.write().insert(sid.to_string(), record.clone());
            Ok(())
        }

        async fn get(&self, sid: &str) -> Result<Option<SessionRecord>, String> {
            Ok(self.records.read().get(sid).cloned())
        }

        async fn delete(&self, sid: &str) -> Result<(), String> {
            self.records.write().remove(sid);
            Ok(())
        }

        async fn put_oauth_state(
            &self,
            state: &str,
            pending: &PendingOAuthState,
            _ttl_seconds: u64,
        ) -> Result<(), String> {
            self.oauth_states
                .write()
                .insert(state.to_string(), pending.clone());
            Ok(())
        }

        async fn take_oauth_state(&self, state: &str) -> Result<Option<PendingOAuthState>, String> {
            Ok(self.oauth_states.write().remove(state))
        }
    }

    #[tokio::test]
    async fn multi_replica_session_handoff_and_deletion_via_external_store() {
        let shared_store = Arc::new(InMemorySessionStore::new());
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(150))
            .build()
            .unwrap();
        let oauth_a = GDriveOAuthClient::new(None, client.clone());
        let oauth_b = GDriveOAuthClient::new(None, client);

        let sm_a = SessionManager::new(Some("shared-cluster-secret"), 600, oauth_a)
            .with_external_store(shared_store.clone())
            .with_local_cache_ttl(Duration::ZERO);
        let sm_b = SessionManager::new(Some("shared-cluster-secret"), 600, oauth_b)
            .with_external_store(shared_store.clone())
            .with_local_cache_ttl(Duration::ZERO);

        // OAuth PKCE transaction created on Replica A must be consumable on Replica B
        let (oauth_state, _challenge, tx_cookie) = sm_a.create_oauth_transaction().await;
        let consumed = sm_b
            .consume_oauth_transaction(&oauth_state, Some(&tx_cookie))
            .await
            .expect("replica B should consume PKCE state created on replica A");
        assert_eq!(consumed.state, oauth_state);
        // Second consumption on Replica A must fail (single-use across cluster)
        assert!(sm_a
            .consume_oauth_transaction(&oauth_state, Some(&tx_cookie))
            .await
            .is_err());

        let (sess_a, cookie) = sm_a.create_session(
            "user-42".to_string(),
            "u42@example.com".to_string(),
            "Replica User".to_string(),
            Some("https://example.com/pic.png".to_string()),
            "access-tok-1".to_string(),
            Some("refresh-tok-1".to_string()),
            3600,
        );
        // Allow create_session's background persist task to complete
        tokio::task::yield_now().await;
        assert!(shared_store
            .get(&sess_a.session_id)
            .await
            .unwrap()
            .is_some());

        sm_a.set_selected_folder(
            &sess_a,
            Some("folder-123".to_string()),
            Some("My Graphs".to_string()),
        )
        .await;

        // Replica B has empty local RAM, must restore from shared external store
        assert!(sm_b.sessions.read().is_empty());
        let restored_b = sm_b
            .get_session(Some(&cookie))
            .await
            .expect("replica B should restore session from external store");
        assert_eq!(restored_b.session_id, sess_a.session_id);
        assert_eq!(restored_b.user_sub, "user-42");
        assert_eq!(restored_b.email, "u42@example.com");
        assert_eq!(restored_b.csrf_token, sess_a.csrf_token);
        {
            let inner = restored_b.inner.lock().await;
            assert_eq!(inner.access_token, "access-tok-1");
            assert_eq!(inner.refresh_token.as_deref(), Some("refresh-tok-1"));
            assert_eq!(inner.selected_folder_id.as_deref(), Some("folder-123"));
            assert_eq!(inner.selected_folder_name.as_deref(), Some("My Graphs"));
            assert_eq!(inner.active_mode, "gdrive");
        }

        // Deleting on replica B removes from local RAM AND external store AND invalidates replica A
        let deleted = sm_b.delete_session(Some(&cookie)).await;
        assert!(deleted.is_some());
        assert!(shared_store
            .get(&sess_a.session_id)
            .await
            .unwrap()
            .is_none());
        assert!(sm_b.get_session(Some(&cookie)).await.is_none());
        assert!(sm_a.get_session(Some(&cookie)).await.is_none());
    }
}


