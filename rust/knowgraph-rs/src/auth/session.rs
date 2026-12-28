//! Thread-safe server-side session manager with HMAC-SHA256 signed cookies, CSRF tokens, and PKCE state binding.

use hmac::{Hmac, Mac};
use parking_lot::RwLock;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

use crate::auth::oauth::{generate_pkce_pair, random_urlsafe_token, GDriveOAuthClient, OAuthError};

pub const SESSION_COOKIE: &str = "knowgraph_sid";
pub const OAUTH_TX_COOKIE: &str = "knowgraph_oauth_tx";
const OAUTH_STATE_TTL_S: u64 = 600;
const MAX_SESSIONS: usize = 512;
const MAX_PENDING_STATES: usize = 512;

type HmacSha256 = Hmac<Sha256>;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Clone)]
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
    pub ttl_seconds: u64,
    oauth_client: GDriveOAuthClient,
    sessions: RwLock<HashMap<String, Arc<UserSession>>>,
    pending: RwLock<HashMap<String, PendingOAuthState>>,
    on_user_expired: RwLock<Option<UserExpiredCallback>>,
    external_store: RwLock<Option<Arc<dyn SessionStore>>>,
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
        Self {
            secret_bytes,
            ttl_seconds: ttl_seconds.max(300),
            oauth_client,
            sessions: RwLock::new(HashMap::new()),
            pending: RwLock::new(HashMap::new()),
            on_user_expired: RwLock::new(None),
            external_store: RwLock::new(None),
        }
    }

    pub fn with_external_store(self, store: Arc<dyn SessionStore>) -> Self {
        *self.external_store.write() = Some(store);
        self
    }

    pub fn set_external_store(&self, store: Arc<dyn SessionStore>) {
        *self.external_store.write() = Some(store);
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

    fn spawn_persist_record(&self, rec: SessionRecord) {
        let Some(store) = self.external_store.read().clone() else {
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let ttl = self.ttl_seconds;
        handle.spawn(async move {
            if let Err(e) = store.put(&rec.session_id, &rec, ttl).await {
                tracing::warn!("Failed to persist session to external store: {e}");
            }
        });
    }

    fn prune_expired_locked(
        &self,
        guard: &mut HashMap<String, Arc<UserSession>>,
        now: u64,
    ) -> Vec<String> {
        let mut expired_subs = std::collections::HashSet::new();
        guard.retain(|_, s| {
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
            .filter(|sub| !guard.values().any(|s| s.user_sub == *sub))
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
        let mut mac = HmacSha256::new_from_slice(&self.secret_bytes).unwrap();
        mac.update(value.as_bytes());
        let sig = hex::encode(mac.finalize().into_bytes());
        format!("{value}.{sig}")
    }

    fn unsign(&self, signed: Option<&str>) -> Option<String> {
        let s = signed?;
        let (val, mac_hex) = s.rsplit_once('.')?;
        if val.is_empty() || mac_hex.is_empty() {
            return None;
        }
        let mut mac = HmacSha256::new_from_slice(&self.secret_bytes).unwrap();
        mac.update(val.as_bytes());
        let expected = hex::encode(mac.finalize().into_bytes());
        if expected.as_bytes().ct_eq(mac_hex.as_bytes()).into() {
            Some(val.to_string())
        } else {
            None
        }
    }

    pub fn create_oauth_transaction(&self) -> (String, String, String) {
        let now = now_secs();
        let state = random_urlsafe_token(32);
        let browser_nonce = random_urlsafe_token(32);
        let (code_verifier, code_challenge) = generate_pkce_pair();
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
        guard.insert(
            state.clone(),
            PendingOAuthState {
                state: state.clone(),
                code_verifier,
                browser_nonce: browser_nonce.clone(),
                created_at: now,
            },
        );
        (state, code_challenge, self.sign(&browser_nonce))
    }

    pub fn consume_oauth_transaction(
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
        let tx = {
            let mut guard = self.pending.write();
            guard.retain(|_, v| now.saturating_sub(v.created_at) <= OAUTH_STATE_TTL_S);
            guard.remove(state)
        }
        .ok_or_else(|| OAuthError("OAuth state expired or already used".to_string()))?;

        if !bool::from(tx.browser_nonce.as_bytes().ct_eq(cookie_nonce.as_bytes())) {
            return Err(OAuthError("OAuth transaction cookie mismatch".to_string()));
        }
        Ok(tx)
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
        let session_id = random_urlsafe_token(32);
        let csrf_token = random_urlsafe_token(32);
        let sess = Arc::new(UserSession {
            session_id: session_id.clone(),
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
        });
        if let Ok(inner) = sess.inner.try_lock() {
            let rec = snapshot_session(&sess, &inner);
            drop(inner);
            self.spawn_persist_record(rec);
        }
        let orphaned = {
            let mut guard = self.sessions.write();
            let mut expired = self.prune_expired_locked(&mut guard, now);
            if guard.len() >= MAX_SESSIONS {
                if let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, s)| s.created_at)
                    .map(|(k, _)| k.clone())
                {
                    if let Some(removed) = guard.remove(&oldest_key) {
                        if !guard.values().any(|s| s.user_sub == removed.user_sub)
                            && !expired.contains(&removed.user_sub)
                        {
                            expired.push(removed.user_sub.clone());
                        }
                    }
                }
            }
            guard.insert(session_id.clone(), Arc::clone(&sess));
            expired
        };
        self.notify_expired_users(orphaned);
        (sess, self.sign(&session_id))
    }

    pub async fn get_session(&self, signed_cookie: Option<&str>) -> Option<Arc<UserSession>> {
        let sid = self.unsign(signed_cookie)?;
        let now = now_secs();
        let local = self.sessions.read().get(&sid).cloned();
        let sess = if let Some(local) = local {
            local
        } else {
            let store = self.external_store.read().clone()?;
            match store.get(&sid).await {
                Ok(Some(rec)) => {
                    if now.saturating_sub(rec.last_seen_at) > self.ttl_seconds {
                        let _ = store.delete(&sid).await;
                        return None;
                    }
                    let restored = restore_session(rec);
                    let orphaned = {
                        let mut guard = self.sessions.write();
                        let mut expired = self.prune_expired_locked(&mut guard, now);
                        if guard.len() >= MAX_SESSIONS {
                            if let Some(oldest_key) = guard
                                .iter()
                                .min_by_key(|(_, s)| s.created_at)
                                .map(|(k, _)| k.clone())
                            {
                                if let Some(removed) = guard.remove(&oldest_key) {
                                    if !guard.values().any(|s| s.user_sub == removed.user_sub)
                                        && !expired.contains(&removed.user_sub)
                                    {
                                        expired.push(removed.user_sub.clone());
                                    }
                                }
                            }
                        }
                        guard.insert(sid.clone(), Arc::clone(&restored));
                        expired
                    };
                    self.notify_expired_users(orphaned);
                    restored
                }
                Ok(None) => return None,
                Err(e) => {
                    tracing::warn!("External session store lookup failed: {e}");
                    return None;
                }
            }
        };

        let mut inner = sess.inner.lock().await;
        if now.saturating_sub(inner.last_seen_at) > self.ttl_seconds {
            drop(inner);
            let orphaned = {
                let mut guard = self.sessions.write();
                guard.remove(&sid);
                let mut expired = self.prune_expired_locked(&mut guard, now);
                if !guard.values().any(|s| s.user_sub == sess.user_sub)
                    && !expired.contains(&sess.user_sub)
                {
                    expired.push(sess.user_sub.clone());
                }
                expired
            };
            let external = self.external_store.read().clone();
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
        let rec = snapshot_session(session, &inner);
        drop(inner);
        self.spawn_persist_record(rec);
        Ok(new_access)
    }

    pub async fn delete_session(&self, signed_cookie: Option<&str>) -> Option<Arc<UserSession>> {
        let sid = self.unsign(signed_cookie)?;
        let local_sess = self.sessions.write().remove(&sid);
        let external = self.external_store.read().clone();
        if let Some(store) = external {
            if let Err(e) = store.delete(&sid).await {
                tracing::warn!("External session store delete failed: {e}");
            }
        }
        let sess = local_sess?;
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
            let active = guard.values().any(|s| s.user_sub == user_sub);
            (active, expired)
        };
        self.notify_expired_users(orphaned);
        has_active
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
    fn session_envelope_roundtrip_and_tamper_rejection() {
        let key = [0x42u8; 32];
        let payload = br#"{"session_id":"sid-1","access_token":"secret-oauth-tok"}"#;
        let sealed = seal_session_json(&key, payload).expect("seal succeeds");
        assert!(!sealed.contains("secret-oauth-tok"));

        let opened = open_session_json(&key, &sealed).expect("open succeeds");
        assert_eq!(opened, payload);

        // Wrong key fails
        let bad_key = [0x99u8; 32];
        assert!(open_session_json(&bad_key, &sealed).is_none());

        // Tampered ciphertext fails MAC check
        let mut tampered = sealed.clone();
        let last = if tampered.ends_with('a') { 'b' } else { 'a' };
        tampered.pop();
        tampered.push(last);
        assert!(open_session_json(&key, &tampered).is_none());
    }

    struct InMemorySessionStore {
        records: RwLock<HashMap<String, SessionRecord>>,
    }

    impl InMemorySessionStore {
        fn new() -> Self {
            Self {
                records: RwLock::new(HashMap::new()),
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
    }

    #[tokio::test]
    async fn multi_replica_session_handoff_and_deletion_via_external_store() {
        let shared_store = Arc::new(InMemorySessionStore::new());
        let client = reqwest::Client::new();
        let oauth_a = GDriveOAuthClient::new(None, client.clone());
        let oauth_b = GDriveOAuthClient::new(None, client);

        let sm_a = SessionManager::new(Some("shared-cluster-secret"), 600, oauth_a)
            .with_external_store(shared_store.clone());
        let sm_b = SessionManager::new(Some("shared-cluster-secret"), 600, oauth_b)
            .with_external_store(shared_store.clone());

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
        sm_a.set_active_mode(&sess_a, "gdrive").await;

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

        // Deleting on replica B removes from local RAM AND external store
        let deleted = sm_b.delete_session(Some(&cookie)).await;
        assert!(deleted.is_some());
        assert!(shared_store
            .get(&sess_a.session_id)
            .await
            .unwrap()
            .is_none());
        assert!(sm_b.get_session(Some(&cookie)).await.is_none());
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
}

fn keystream_xor(key: &[u8; 32], nonce: &[u8; 16], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    for (counter, chunk) in (0_u64..).zip(input.chunks(32)) {
        let mut hasher = Sha256::new();
        hasher.update(key);
        hasher.update(nonce);
        hasher.update(counter.to_le_bytes());
        let block = hasher.finalize();
        for (b, k) in chunk.iter().zip(block.iter()) {
            out.push(b ^ k);
        }
    }
    out
}

/// Encrypt-then-MAC envelope: `base64url(nonce[16] || ciphertext || hmac_sha256[32])`.
pub fn seal_session_json(key: &[u8; 32], plaintext: &[u8]) -> Result<String, String> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;

    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|e| format!("CSPRNG error: {e}"))?;
    let ciphertext = keystream_xor(key, &nonce, plaintext);
    let mut mac = HmacSha256::new_from_slice(key).map_err(|e| e.to_string())?;
    mac.update(&nonce);
    mac.update(&ciphertext);
    let tag = mac.finalize().into_bytes();

    let mut blob = Vec::with_capacity(16 + ciphertext.len() + 32);
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&ciphertext);
    blob.extend_from_slice(&tag);
    Ok(URL_SAFE_NO_PAD.encode(blob))
}

/// Verify HMAC-SHA256 in constant time and decrypt a sealed session envelope.
pub fn open_session_json(key: &[u8; 32], encoded: &str) -> Option<Vec<u8>> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;

    let blob = URL_SAFE_NO_PAD.decode(encoded.as_bytes()).ok()?;
    if blob.len() < 16 + 32 {
        return None;
    }
    let (nonce_bytes, rest) = blob.split_at(16);
    let (ciphertext, tag) = rest.split_at(rest.len() - 32);
    let mut mac = HmacSha256::new_from_slice(key).ok()?;
    mac.update(nonce_bytes);
    mac.update(ciphertext);
    let expected = mac.finalize().into_bytes();
    if expected.as_slice().ct_eq(tag).unwrap_u8() != 1 {
        return None;
    }
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(nonce_bytes);
    Some(keystream_xor(key, &nonce, ciphertext))
}

/// Upstash Redis REST API `SessionStore` implementation with encrypted-at-rest OAuth tokens.
/// Configured via `UPSTASH_REDIS_REST_URL` and `UPSTASH_REDIS_REST_TOKEN`.
pub struct UpstashRedisSessionStore {
    client: reqwest::Client,
    base_url: String,
    token: String,
    enc_key: [u8; 32],
    key_prefix: String,
}

impl UpstashRedisSessionStore {
    pub fn new(
        client: reqwest::Client,
        base_url: String,
        token: String,
        secret: &[u8; 32],
    ) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"knowgraph-session-enc-v1:");
        hasher.update(secret);
        let mut enc_key = [0u8; 32];
        enc_key.copy_from_slice(&hasher.finalize());
        Self {
            client,
            base_url: base_url.trim_end_matches('/').to_string(),
            token,
            enc_key,
            key_prefix: "kg:sid:".to_string(),
        }
    }

    pub fn from_env(client: reqwest::Client, secret: &[u8; 32]) -> Option<Self> {
        let url = std::env::var("UPSTASH_REDIS_REST_URL").ok()?;
        let token = std::env::var("UPSTASH_REDIS_REST_TOKEN").ok()?;
        let url = url.trim().to_string();
        let token = token.trim().to_string();
        if url.is_empty() || token.is_empty() {
            return None;
        }
        Some(Self::new(client, url, token, secret))
    }

    fn redis_key(&self, sid: &str) -> String {
        let digest = Sha256::digest(sid.as_bytes());
        format!("{}{}", self.key_prefix, hex::encode(&digest[..16]))
    }
}

#[async_trait::async_trait]
impl SessionStore for UpstashRedisSessionStore {
    async fn put(&self, sid: &str, record: &SessionRecord, ttl_seconds: u64) -> Result<(), String> {
        let plaintext = serde_json::to_vec(record).map_err(|e| e.to_string())?;
        let sealed = seal_session_json(&self.enc_key, &plaintext)?;
        let key = self.redis_key(sid);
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
        let Some(plaintext) = open_session_json(&self.enc_key, encoded) else {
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
}

