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
    session: Arc<UserSession>,
    session_manager: Arc<SessionManager>,
}

#[async_trait]
impl AccessTokenProvider for SessionTokenProvider {
    async fn access_token(&self) -> Result<String, StorageError> {
        self.session_manager
            .get_valid_access_token(&self.session)
            .await
            .map_err(|e| StorageError(e.0))
    }
}

pub struct TenantManager {
    pub default_context: Option<Arc<TenantContext>>,
    http_client: reqwest::Client,
    precompress: bool,
    contexts: RwLock<HashMap<(String, String), Arc<TenantContext>>>,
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

        let ctx = {
            let existing = self.contexts.read().get(&key).cloned();
            match existing {
                Some(c) => c,
                None => {
                    let user_hash = hash_tenant_component("user", &session.user_sub);
                    let folder_hash = hash_tenant_component("folder", &safe_folder_id);
                    let tenant_key = format!("u_{user_hash}__f_{folder_hash}");
                    let tp = Arc::new(SessionTokenProvider {
                        session: Arc::clone(&session),
                        session_manager,
                    });
                    let fname = if folder_name.is_empty() {
                        safe_folder_id.clone()
                    } else {
                        folder_name.to_string()
                    };
                    let storage: Arc<dyn StorageBackend> = Arc::new(GDriveBackend::new(
                        self.http_client.clone(),
                        tp,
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
                    self.contexts.write().insert(key, Arc::clone(&new_ctx));
                    new_ctx
                }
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
    }
}
