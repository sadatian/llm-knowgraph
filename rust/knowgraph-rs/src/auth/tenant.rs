//! Strictly isolated per-user, per-folder in-memory TenantManager.

use async_trait::async_trait;
use parking_lot::RwLock;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;

use crate::auth::session::{SessionManager, UserSession};
use crate::config::AppConfig;
use crate::storage::gdrive::{validate_drive_id, AccessTokenProvider, GDriveBackend};
use crate::storage::{StorageBackend, StorageError};
use crate::store::compiled::{BuildReport, StoreHandle};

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

pub struct TenantManager {
    pub default_context: Option<Arc<TenantContext>>,
    http_client: reqwest::Client,
    precompress: bool,
    contexts: RwLock<HashMap<(String, String), Arc<TenantContext>>>,
    token_providers: RwLock<HashMap<(String, String), Arc<SessionTokenProvider>>>,
}

impl TenantManager {
    pub fn new(
        config: &AppConfig,
        default_context: Option<Arc<TenantContext>>,
        http_client: reqwest::Client,
    ) -> Self {
        Self {
            default_context,
            http_client,
            precompress: config.precompress_gzip,
            contexts: RwLock::new(HashMap::new()),
            token_providers: RwLock::new(HashMap::new()),
        }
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

        let existing = self.contexts.read().get(&key).cloned();
        let ctx = match existing {
            Some(c) => {
                if let Some(tp) = self.token_providers.read().get(&key).cloned() {
                    tp.rebind(Arc::clone(&session), Arc::clone(&session_manager));
                }
                c
            }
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
                self.contexts.write().insert(key.clone(), Arc::clone(&new_ctx));
                self.token_providers.write().insert(key, tp);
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
        let ctx = self.contexts.read().get(&key).cloned()?;
        if ctx.owner_sub.as_deref() != Some(user_sub) {
            return None;
        }
        Some(ctx)
    }

    pub fn purge_user_caches(&self, user_sub: &str) {
        self.contexts.write().retain(|(sub, _), _| sub != user_sub);
        self.token_providers.write().retain(|(sub, _), _| sub != user_sub);
    }

    /// Insert a pre-built tenant context directly (for deterministic isolation tests).
    pub fn insert_context(&self, user_sub: &str, folder_id: &str, ctx: Arc<TenantContext>) {
        self.contexts
            .write()
            .insert((user_sub.to_string(), folder_id.to_string()), ctx);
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
}
