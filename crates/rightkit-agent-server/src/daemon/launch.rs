// RIGHTKIT-SERIOUS: rightkit-daemon 0.3.0 is a user-only pipe/socket service with no TCP, token or port record, so the loopback-HTTP daemon that the window, CLI, iOS and SSH clients connect to cannot move onto it (report O-2)
//! Daemon launch description and the per-socket launch coordinator.
//!
//! The coordinator memoizes in-flight launch attempts so concurrent callers (an early-launch kick
//! plus a later blocking await) share one spawn/probe cycle. The spawn-and-poll function, the
//! readiness probe and the discovery record this module once sat beside had no caller and are
//! gone; the live launch path is `lifecycle_backend` / `reload`.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What to spawn and where. The binary path and args are RightKit-specific
/// (`daemon-launch.ts` re-execs the current CLI entrypoint with
/// `--mode daemon --daemon-socket <path>`); callers supply the equivalent.
#[derive(Debug, Clone)]
pub struct DaemonLaunchSpec {
    pub executable: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub socket_path: String,
}

/// Memoizes in-flight launch attempts per socket path so concurrent callers
/// (e.g. an early-launch kick plus a later blocking await) share one
/// spawn/probe cycle, and a failed attempt is forgotten so the next call
/// retries. Ports `ensurePromises` / `ensureInteractiveDaemonRunning`
/// (`daemon-launch.ts:458-479`).
pub struct DaemonLaunchCoordinator {
    inflight: Mutex<HashMap<String, InflightSlot>>,
}

/// One in-flight attempt. Its owner stores a successful result here before it releases the slot,
/// so a caller that queued behind it takes that result instead of running its own attempt.
type InflightSlot =
    std::sync::Arc<tokio::sync::Mutex<Option<std::sync::Arc<dyn Any + Send + Sync>>>>;

impl Default for DaemonLaunchCoordinator {
    fn default() -> Self {
        Self {
            inflight: Mutex::new(HashMap::new()),
        }
    }
}

static COORDINATOR: OnceLock<DaemonLaunchCoordinator> = OnceLock::new();

impl DaemonLaunchCoordinator {
    pub fn global() -> &'static DaemonLaunchCoordinator {
        COORDINATOR.get_or_init(DaemonLaunchCoordinator::default)
    }

    /// Run `attempt` for `socket_path`, coalescing concurrent callers onto
    /// the same underlying lock and clearing the entry once the attempt
    /// settles (success or failure) so a later call retries fresh.
    pub async fn ensure<F, Fut, T, E>(&self, socket_path: &str, attempt: F) -> Result<T, E>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<T, E>>,
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    {
        let slot = {
            let mut guard = self.inflight.lock().unwrap();
            guard
                .entry(socket_path.to_string())
                .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(None)))
                .clone()
        };
        let mut settled = slot.lock().await;
        if let Some(done) = settled
            .as_deref()
            .and_then(|done| done.downcast_ref::<Result<T, E>>())
            .cloned()
        {
            return done;
        }
        let result = attempt().await;
        if result.is_ok() {
            let shared: std::sync::Arc<dyn Any + Send + Sync> = std::sync::Arc::new(result.clone());
            *settled = Some(shared);
        }
        drop(settled);
        let mut guard = self.inflight.lock().unwrap();
        if guard
            .get(socket_path)
            .is_some_and(|current| std::sync::Arc::ptr_eq(current, &slot))
        {
            guard.remove(socket_path);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::DaemonLaunchCoordinator;
    use std::cell::Cell;

    #[tokio::test]
    async fn a_caller_queued_behind_a_success_shares_it_instead_of_attempting_again() {
        let coordinator = DaemonLaunchCoordinator::default();
        let counter = Cell::new(0u32);
        let calls = &counter;
        let attempt = || async move {
            calls.set(calls.get() + 1);
            tokio::task::yield_now().await;
            Ok::<u32, ()>(7)
        };
        let (first, second) = tokio::join!(
            coordinator.ensure("daemon.port", attempt),
            coordinator.ensure("daemon.port", attempt),
        );
        assert_eq!((first, second), (Ok(7), Ok(7)));
        assert_eq!(counter.get(), 1);
    }
}
