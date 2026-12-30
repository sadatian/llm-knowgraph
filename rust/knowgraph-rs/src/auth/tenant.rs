//! Strictly isolated per-user, per-folder in-memory TenantManager.

use async_trait::async_trait;
use parking_lot::RwLock;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::auth::session::{SessionManager, UserSession};
use crate::config::AppConfig;
use crate::storage::gdrive::{validate_drive_id, AccessTokenProvider, GDriveBackend};
use crate::storage::{StorageBackend, StorageError};
use crate::store::workspace_store::{BuildReport, StoreHandle};

pub fn hash_tenant_component(prefix: &str, value: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("{prefix}:{value}").as_bytes());
    hex::encode(h.finalize())[..32].to_string()
}

pub struct TenantContext {
    pub tenant_key: String,
    pub storage: Arc<dyn StorageBackend>,
    pub store_handle: Arc<StoreHandle>,
    pub is_private: bool,
    pub owner_sub: Option<String>,
    pub folder_id: Option<String>,
    pub folder_name: Option<String>,
}

struct SessionTokenProvider {
    binding: RwLock<(Arc<UserSession>, Arc<SessionManager>)>,
}

impl SessionTokenProvider {
    fn new(session: Arc<UserSession>, session_manager: Arc<SessionManager>) -> Self {
        Self {
            binding: RwLock::new((session, session_manager)),
        }
    }

    fn rebind(&self, session: Arc<UserSession>, session_manager: Arc<SessionManager>) {
        *self.binding.write() = (session, session_manager);
    }
}

#[async_trait]
impl AccessTokenProvider for SessionTokenProvider {
    async fn access_token(&self) -> Result<String, StorageError> {
        let (session, session_manager) = {
            let guard = self.binding.read();
            (Arc::clone(&guard.0), Arc::clone(&guard.1))
        };
        session_manager
            .get_valid_access_token(&session)
            .await
            .map_err(|e| StorageError(e.0))
    }
}

struct TenantEntry {
    ctx: Arc<TenantContext>,
    token_provider: Option<Arc<SessionTokenProvider>>,
    last_accessed: Instant,
}

pub struct TenantManager {
    default_context: arc_swap::ArcSwapOption<TenantContext>,
    http_client: reqwest::Client,
    precompress: bool,
    max_tenants: usize,
    idle_ttl: Duration,
    entries: RwLock<HashMap<(String, String), TenantEntry>>,
}

impl TenantManager {
    pub fn new(
        config: &AppConfig,
        default_context: Option<Arc<TenantContext>>,
        http_client: reqwest::Client,
    ) -> Self {
        Self {
            default_context: arc_swap::ArcSwapOption::new(default_context),
            http_client,
            precompress: config.precompress_gzip,
            max_tenants: config.max_tenants.max(1),
            idle_ttl: Duration::from_secs(config.tenant_idle_ttl_seconds),
            entries: RwLock::new(HashMap::new()),
        }
    }

    pub fn default_context(&self) -> Option<Arc<TenantContext>> {
        self.default_context.load_full()
    }

    pub fn has_default_context(&self) -> bool {
        self.default_context.load().is_some()
    }

    pub fn clear_default_context(&self) {
        self.default_context.store(None);
    }

    fn reap_idle_locked(
        map: &mut HashMap<(String, String), TenantEntry>,
        now: Instant,
        idle_ttl: Duration,
    ) -> usize {
        let before = map.len();
        map.retain(|_, entry| now.saturating_duration_since(entry.last_accessed) <= idle_ttl);
        let removed = before - map.len();
        if removed > 0 {
            crate::metrics::global().inc_tenant_evictions(removed as u64);
        }
        removed
    }

    fn evict_lru_locked(map: &mut HashMap<(String, String), TenantEntry>, max_tenants: usize) {
        while map.len() > max_tenants {
            if let Some(lru_key) = map
                .iter()
                .min_by_key(|(_, entry)| entry.last_accessed)
                .map(|(k, _)| k.clone())
            {
                if map.remove(&lru_key).is_some() {
                    crate::metrics::global().inc_tenant_evictions(1);
                }
            } else {
                break;
            }
        }
    }

    pub fn reap_idle(&self) -> usize {
        let now = Instant::now();
        let mut guard = self.entries.write();
        let removed = Self::reap_idle_locked(&mut guard, now, self.idle_ttl);
        crate::metrics::global().set_active_tenants(guard.len());
        removed
    }

    pub fn active_count(&self) -> usize {
        self.entries.read().len()
    }

    pub async fn get_or_build_gdrive_context(
        &self,
        session: Arc<UserSession>,
        session_manager: Arc<SessionManager>,
        folder_id: &str,
        folder_name: &str,
        force_rebuild: bool,
    ) -> Result<(Arc<TenantContext>, BuildReport), StorageError> {
        let safe_folder_id = validate_drive_id(folder_id, false)?;
        let key = (session.user_sub.clone(), safe_folder_id.clone());
        let now = Instant::now();

        let existing = {
            let mut guard = self.entries.write();
            Self::reap_idle_locked(&mut guard, now, self.idle_ttl);
            let res = if let Some(entry) = guard.get_mut(&key) {
                entry.last_accessed = now;
                if let Some(tp) = entry.token_provider.as_ref() {
                    tp.rebind(Arc::clone(&session), Arc::clone(&session_manager));
                }
                Some(Arc::clone(&entry.ctx))
            } else {
                None
            };
            crate::metrics::global().set_active_tenants(guard.len());
            res
        };

        let ctx = match existing {
            Some(c) => c,
            None => {
                let user_hash = hash_tenant_component("user", &session.user_sub);
                let folder_hash = hash_tenant_component("folder", &safe_folder_id);
                let tenant_key = format!("u_{user_hash}__f_{folder_hash}");
                let tp = Arc::new(SessionTokenProvider::new(
                    Arc::clone(&session),
                    Arc::clone(&session_manager),
                ));
                let fname = if folder_name.is_empty() {
                    safe_folder_id.clone()
                } else {
                    folder_name.to_string()
                };
                let storage: Arc<dyn StorageBackend> = Arc::new(GDriveBackend::new(
                    self.http_client.clone(),
                    Arc::clone(&tp) as Arc<dyn AccessTokenProvider>,
                    Some(safe_folder_id.clone()),
                    fname.clone(),
                )?);
                let store_handle = Arc::new(StoreHandle::new(Arc::clone(&storage), self.precompress));
                let new_ctx = Arc::new(TenantContext {
                    tenant_key,
                    storage,
                    store_handle,
                    is_private: true,
                    owner_sub: Some(session.user_sub.clone()),
                    folder_id: Some(safe_folder_id),
                    folder_name: Some(fname),
                });
                let mut guard = self.entries.write();
                let insert_now = Instant::now();
                Self::reap_idle_locked(&mut guard, insert_now, self.idle_ttl);
                guard.insert(
                    key,
                    TenantEntry {
                        ctx: Arc::clone(&new_ctx),
                        token_provider: Some(tp),
                        last_accessed: insert_now,
                    },
                );
                Self::evict_lru_locked(&mut guard, self.max_tenants);
                crate::metrics::global().set_active_tenants(guard.len());
                new_ctx
            }
        };

        let report = ctx.store_handle.build(force_rebuild).await?;
        Ok((ctx, report))
    }

    pub fn get_existing_gdrive_context(
        &self,
        user_sub: &str,
        folder_id: &str,
    ) -> Option<Arc<TenantContext>> {
        let key = (user_sub.to_string(), folder_id.to_string());
        let now = Instant::now();
        let mut guard = self.entries.write();
        let entry = guard.get_mut(&key)?;
        if now.saturating_duration_since(entry.last_accessed) > self.idle_ttl {
            guard.remove(&key);
            crate::metrics::global().inc_tenant_evictions(1);
            crate::metrics::global().set_active_tenants(guard.len());
            return None;
        }
        if entry.ctx.owner_sub.as_deref() != Some(user_sub) {
            return None;
        }
        entry.last_accessed = now;
        Some(Arc::clone(&entry.ctx))
    }

    pub fn purge_user_caches(&self, user_sub: &str) {
        let mut guard = self.entries.write();
        guard.retain(|(sub, _), _| sub != user_sub);
        crate::metrics::global().set_active_tenants(guard.len());
    }

    /// Insert a pre-built tenant context directly (for deterministic isolation tests).
    pub fn insert_context(&self, user_sub: &str, folder_id: &str, ctx: Arc<TenantContext>) {
        let now = Instant::now();
        let mut guard = self.entries.write();
        Self::reap_idle_locked(&mut guard, now, self.idle_ttl);
        guard.insert(
            (user_sub.to_string(), folder_id.to_string()),
            TenantEntry {
                ctx,
                token_provider: None,
                last_accessed: now,
            },
        );
        Self::evict_lru_locked(&mut guard, self.max_tenants);
        crate::metrics::global().set_active_tenants(guard.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::oauth::GDriveOAuthClient;

    #[tokio::test]
    async fn session_token_provider_rebinds_to_new_session() {
        let client = reqwest::Client::new();
        let oauth = GDriveOAuthClient::new(None, client);
        let sm = Arc::new(SessionManager::new(Some("test-secret"), 3600, oauth));

        // Session A creates the token provider
        let (sess_a, cookie_a) = sm.create_session(
            "user-123".to_string(),
            "u@example.com".to_string(),
            "User".to_string(),
            None,
            "token-session-a".to_string(),
            None,
            3600,
        );
        let tp = Arc::new(SessionTokenProvider::new(Arc::clone(&sess_a), Arc::clone(&sm)));
        assert_eq!(tp.access_token().await.unwrap(), "token-session-a");

        // Session A expires and is deleted
        {
            let mut inner = sess_a.inner.lock().await;
            inner.expires_at = 0;
        }
        sm.delete_session(Some(&cookie_a)).await;
        assert!(tp.access_token().await.is_err());

        // Session B (same user_sub) re-authenticates and rebinds the existing provider
        let (sess_b, _cookie_b) = sm.create_session(
            "user-123".to_string(),
            "u@example.com".to_string(),
            "User".to_string(),
            None,
            "token-session-b".to_string(),
            None,
            3600,
        );
        tp.rebind(Arc::clone(&sess_b), Arc::clone(&sm));
        assert_eq!(tp.access_token().await.unwrap(), "token-session-b");
    }

    #[test]
    fn tenant_manager_enforces_max_tenants_lru_and_idle_ttl() {
        let cfg = AppConfig {
            max_tenants: 4,
            tenant_idle_ttl_seconds: 60,
            ..AppConfig::default()
        };
        let tm = TenantManager::new(&cfg, None, reqwest::Client::new());

        for i in 0..30 {
            let user = format!("user-{i}");
            let folder = "shared-folder";
            let storage: Arc<dyn StorageBackend> = Arc::new(
                crate::storage::local_fs::LocalFSBackend::new("/tmp").expect("local fs backend"),
            );
            let store_handle = Arc::new(StoreHandle::new(Arc::clone(&storage), false));
            let ctx = Arc::new(TenantContext {
                tenant_key: format!("t-{i}"),
                storage,
                store_handle,
                is_private: true,
                owner_sub: Some(user.clone()),
                folder_id: Some(folder.to_string()),
                folder_name: Some("Shared".to_string()),
            });
            tm.insert_context(&user, folder, ctx);
            assert!(tm.active_count() <= 4);
        }
        assert_eq!(tm.active_count(), 4);
        assert!(tm.get_existing_gdrive_context("user-29", "shared-folder").is_some());
        assert!(tm.get_existing_gdrive_context("user-0", "shared-folder").is_none());

        // Simulate idle expiry for user-26
        {
            let mut guard = tm.entries.write();
            if let Some(entry) = guard.get_mut(&("user-26".to_string(), "shared-folder".to_string()))
            {
                entry.last_accessed = Instant::now() - Duration::from_secs(120);
            }
        }
        assert_eq!(tm.reap_idle(), 1);
        assert_eq!(tm.active_count(), 3);
        assert!(tm.get_existing_gdrive_context("user-26", "shared-folder").is_none());
    }
}
