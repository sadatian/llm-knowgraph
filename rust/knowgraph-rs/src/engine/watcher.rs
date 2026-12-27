//! Optional local filesystem watcher triggering debounced incremental recompiles.

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::store::compiled::StoreHandle;

pub async fn watch_and_recompile(
    root: PathBuf,
    store_handle: Arc<StoreHandle>,
    debounce_ms: u64,
) {
    let (tx, mut rx) = mpsc::channel::<()>(16);
    let mut watcher: RecommendedWatcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if res.is_ok() {
            let _ = tx.try_send(());
        }
    }) {
        Ok(w) => w,
        Err(e) => {
            warn!("Failed creating filesystem watcher: {e}");
            return;
        }
    };

    if let Err(e) = watcher.watch(&root, RecursiveMode::Recursive) {
        warn!("Failed watching {}: {e}", root.display());
        return;
    }

    info!("Watching {} for incremental recompiles", root.display());
    let debounce = Duration::from_millis(debounce_ms.max(100));

    while rx.recv().await.is_some() {
        tokio::time::sleep(debounce).await;
        while rx.try_recv().is_ok() {}
        match store_handle.build(false).await {
            Ok(rep) if !rep.cache_hit => {
                info!(
                    "Watcher recompiled {} dirty slug(s) in {:.2} ms",
                    rep.dirty_slugs.len(),
                    rep.elapsed_ms
                );
            }
            Ok(_) => {}
            Err(e) => warn!("Watcher recompile failed: {e}"),
        }
    }
}
