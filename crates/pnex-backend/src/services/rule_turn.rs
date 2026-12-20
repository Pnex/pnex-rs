//! The work of the detection rules of an org (detection-rules.md §3.4): one processor per
//! org, so that the rules of one never slow the others down.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;

/// How long to wait for a turn.
pub const WAIT_MAX: Duration = Duration::from_secs(5);

/// Waits for the turn of the org; `None` when its rules are still busy.
pub async fn take(org_id: i64) -> Option<OwnedMutexGuard<()>> {
    type Turn = Arc<tokio::sync::Mutex<()>>;
    static ORGS: LazyLock<Mutex<HashMap<i64, Turn>>> = LazyLock::new(Default::default);
    let turn = {
        let mut orgs = ORGS.lock().unwrap_or_else(PoisonError::into_inner);
        // An org whose turn nobody holds nor waits for is forgotten.
        orgs.retain(|id, t| *id == org_id || Arc::strong_count(t) > 1);
        orgs.entry(org_id).or_default().clone()
    };
    tokio::time::timeout(WAIT_MAX, turn.lock_owned()).await.ok()
}

/// Runs `work` in its turn, away from the threads that answer requests. A caller that hangs
/// up does not give the turn to the next while the work goes on. `None`: busy, or it stopped.
pub async fn run<T: Send + 'static>(
    org_id: i64,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let turn = take(org_id).await?;
    let work = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        work()
    });
    work.await
        .inspect_err(|e| tracing::error!(error = %e, "the work of detection rules stopped"))
        .ok()
}
