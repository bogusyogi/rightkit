//! Shared single-flight MCP initialization pool (FM-100).
//!
//! Absorbed from jcode's `SharedMcpPool`
//! (`crates/jcode-base/src/mcp/pool.rs`, ~lines 28-423). Concurrent
//! initializations of the same MCP server key share ONE in-flight build: the
//! leader runs the builder, waiters block on a `Notify` and then read the
//! completed transport. This prevents N concurrent loads from spawning N
//! duplicate server processes / handshakes.
//!
//! jcode stored `McpClient`/`McpHandle`; here the value is the host app's
//! `Arc<dyn McpTransport>` so the pool plugs into the existing
//! `McpTransportPool` leasing layer without changing the host app's MCP
//! architecture. `ConnectAttempt`, `begin_connect`, and `finish_connect` are
//! lifted verbatim from the donor.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_agent_engine_runtime_resources::ServiceKey;
use tokio::sync::watch;

use crate::agent_mcp::pool::McpTransportPool;
use crate::agent_mcp::transport::McpTransport;

/// Retained completion state for an in-flight connection attempt.
#[derive(Clone)]
enum FlightOutcome {
    InProgress,
    Completed(Result<Arc<dyn McpTransport>, String>),
    Cancelled,
}

/// Outcome of beginning a connection attempt for a given key.
enum ConnectAttempt {
    Connected,
    Leader(Arc<watch::Sender<FlightOutcome>>),
    Wait(watch::Receiver<FlightOutcome>),
}

/// Ensures an in-flight entry is removed and waiters are woken if the leader
/// future is cancelled or panics before `finish_connect` runs.
struct LeaderFlightGuard<'a> {
    pool: &'a SharedMcpPool,
    key: String,
    tx: Arc<watch::Sender<FlightOutcome>>,
    finished: bool,
}

impl Drop for LeaderFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            {
                let mut connecting = self
                    .pool
                    .connecting
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if connecting
                    .get(&self.key)
                    .is_some_and(|current| Arc::ptr_eq(current, &self.tx))
                {
                    connecting.remove(&self.key);
                }
            }
            let _ = self.tx.send(FlightOutcome::Cancelled);
        }
    }
}

/// A successfully built shared transport plus the bookkeeping needed to detect
/// that it has drifted out from under the lower leasing layer
/// (`McpTransportPool`).
///
/// - `epoch` is the lower lease `generation()` captured at build time (or at the
///   next `record_epoch` call). A value of `0` means "unknown" until the lower
///   pool stamps it.
/// - `last_validated` is the instant we last confirmed the entry against the
///   lower pool; entries older than `cache_lifetime` are force-rebuilt.
struct BuiltEntry {
    transport: Arc<dyn McpTransport>,
    service_key: Option<ServiceKey>,
    epoch: u64,
    last_validated: Instant,
}

/// A recorded connection failure, used to space out reconnect attempts.
struct ConnectionFailure {
    error: String,
    cooldown_until: Instant,
}

/// Single-flight pool: for a given key, only one in-flight `build` future runs
/// at a time; concurrent callers await the same result.
///
/// Mirrors jcode's `SharedMcpPool` (which stored `McpClient`/`McpHandle`) but
/// is value-generic over the host app's `Arc<dyn McpTransport>`.
///
/// Correctness (FM-100): the strong `Arc` held in `built` can otherwise outlive
/// the lower `McpTransportPool` lease that sourced it. To keep the two layers
/// consistent this pool (a) enforces a reconnect `cooldown`, (b) revalidates
/// against the lower pool's lease `epoch` on every `Connected` read, and (c)
/// expires entries after `cache_lifetime` so a dead transport is never served.
pub struct SharedMcpPool {
    built: Mutex<HashMap<String, BuiltEntry>>,
    connecting: Mutex<HashMap<String, Arc<watch::Sender<FlightOutcome>>>>,
    last_errors: Mutex<HashMap<String, ConnectionFailure>>,
    cooldown: Duration,
    cache_lifetime: Duration,
}

impl Default for SharedMcpPool {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedMcpPool {
    pub fn new() -> Self {
        Self {
            built: Mutex::new(HashMap::new()),
            connecting: Mutex::new(HashMap::new()),
            last_errors: Mutex::new(HashMap::new()),
            cooldown: Duration::from_secs(30),
            cache_lifetime: Duration::from_secs(300),
        }
    }

    /// Get (or initialize) the shared transport for `key`, without binding to
    /// the lower leasing layer. Mirrors jcode's `ensure_connected`: the first
    /// caller (leader) runs `build`; any concurrent caller for the same key
    /// waits on a `Notify` and then returns the same built transport (or the
    /// recorded error). Epoch/cache-lifetime revalidation is skipped because no
    /// lower pool is supplied, so this is only for standalone/test use.
    pub async fn get_or_init<F, Fut>(
        &self,
        key: String,
        build: F,
    ) -> Result<Arc<dyn McpTransport>, String>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Arc<dyn McpTransport>, String>>,
    {
        self.ensure_connected(key, None, None, build).await
    }

    /// Pooled variant (FM-100 live path): binds `key` to its lower-layer
    /// `ServiceKey` (`service_key`) and the source `McpTransportPool` (`lower`).
    /// On a `Connected` hit the entry is revalidated against the lower pool's
    /// lease `epoch` and the `cache_lifetime`; a drift or expiry forces a fresh
    /// single-flight rebuild so a dead transport is never served.
    pub async fn get_or_init_pooled<F, Fut>(
        &self,
        key: String,
        service_key: ServiceKey,
        lower: Option<&McpTransportPool>,
        build: F,
    ) -> Result<Arc<dyn McpTransport>, String>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Arc<dyn McpTransport>, String>>,
    {
        self.ensure_connected(key, Some(service_key), lower, build)
            .await
    }

    async fn ensure_connected<F, Fut>(
        &self,
        key: String,
        service_key: Option<ServiceKey>,
        lower: Option<&McpTransportPool>,
        build: F,
    ) -> Result<Arc<dyn McpTransport>, String>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Arc<dyn McpTransport>, String>>,
    {
        // FM-100 cooldown: while a recent failure's cooldown window is active,
        // surface the cached error instead of rebuilding, preventing reconnect
        // storms. After the window lapses, callers fall through to a real retry.
        {
            let errors = self.last_errors.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(failure) = errors.get(&key) {
                if failure.cooldown_until > Instant::now() {
                    return Err(failure.error.clone());
                }
            }
        }
        loop {
            match self.begin_connect(&key) {
                ConnectAttempt::Connected => {
                    // Revalidate against the lower leasing layer before serving
                    // a cached transport: the lower lease may have been evicted
                    // (epoch changed/nonexistent) or the cache lifetime elapsed.
                    let cached = {
                        let mut built = self.built.lock().unwrap_or_else(|p| p.into_inner());
                        let Some(entry) = built.get_mut(&key) else {
                            continue;
                        };
                        let valid = if let (Some(lower), Some(sk)) = (lower, &service_key) {
                            let epoch = lower.current_epoch(sk);
                            let expired = Instant::now().duration_since(entry.last_validated)
                                > self.cache_lifetime;
                            epoch == Some(entry.epoch) && !expired
                        } else {
                            true
                        };
                        if valid {
                            entry.last_validated = Instant::now();
                            Some(Arc::clone(&entry.transport))
                        } else {
                            // Removal shares this lock with insertion, preventing
                            // a stale validator from deleting a newer epoch.
                            built.remove(&key);
                            None
                        }
                    };
                    if let Some(transport) = cached {
                        return Ok(transport);
                    }
                    continue;
                }
                ConnectAttempt::Wait(mut rx) => {
                    let outcome = match rx
                        .wait_for(|state| !matches!(state, FlightOutcome::InProgress))
                        .await
                    {
                        Ok(state) => state.clone(),
                        Err(_) => FlightOutcome::Cancelled,
                    };
                    if let FlightOutcome::Completed(Err(error)) = outcome {
                        return Err(error);
                    }
                    // On success, re-enter through Connected so every caller
                    // validates lower-pool epoch before use; on leader
                    // cancellation, retry or promote this waiter to leader.
                    continue;
                }
                ConnectAttempt::Leader(tx) => {
                    let mut guard = LeaderFlightGuard {
                        pool: self,
                        key: key.clone(),
                        tx: Arc::clone(&tx),
                        finished: false,
                    };
                    let result = build().await;
                    self.finish_connect(&key, service_key, &tx, &result);
                    guard.finished = true;
                    return result;
                }
            }
        }
    }

    fn begin_connect(&self, name: &str) -> ConnectAttempt {
        let mut connecting = self.connecting.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(tx) = connecting.get(name) {
            // Subscribe while holding the map lock so a fast leader completion
            // can never lose a wakeup between lookup and wait.
            return ConnectAttempt::Wait(tx.subscribe());
        }

        if self
            .built
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(name)
        {
            return ConnectAttempt::Connected;
        }

        let (tx, _rx) = watch::channel(FlightOutcome::InProgress);
        let tx = Arc::new(tx);
        connecting.insert(name.to_string(), Arc::clone(&tx));
        ConnectAttempt::Leader(tx)
    }

    fn finish_connect(
        &self,
        name: &str,
        service_key: Option<ServiceKey>,
        tx: &Arc<watch::Sender<FlightOutcome>>,
        result: &Result<Arc<dyn McpTransport>, String>,
    ) {
        match result {
            Ok(transport) => {
                {
                    let mut built = self.built.lock().unwrap_or_else(|p| p.into_inner());
                    built.insert(
                        name.to_string(),
                        BuiltEntry {
                            transport: Arc::clone(transport),
                            service_key,
                            epoch: 0,
                            last_validated: Instant::now(),
                        },
                    );
                }
                {
                    let mut errors = self.last_errors.lock().unwrap_or_else(|p| p.into_inner());
                    errors.remove(name);
                }
            }
            Err(error) => {
                let mut errors = self.last_errors.lock().unwrap_or_else(|p| p.into_inner());
                errors.insert(
                    name.to_string(),
                    ConnectionFailure {
                        error: error.clone(),
                        cooldown_until: Instant::now() + self.cooldown,
                    },
                );
            }
        }

        {
            let mut connecting = self.connecting.lock().unwrap_or_else(|p| p.into_inner());
            if connecting
                .get(name)
                .is_some_and(|current| Arc::ptr_eq(current, tx))
            {
                connecting.remove(name);
            }
        }

        let _ = tx.send(FlightOutcome::Completed(result.clone()));
    }

    /// Stamp the cached entry's lower-lease `epoch`. Called by the live path
    /// right after the lower `McpTransportPool::acquire` returns, so subsequent
    /// reads can detect that the lower lease was evicted or regenerated.
    /// Refreshes `last_validated` to the moment of this successful validation.
    pub async fn record_epoch(&self, key: &str, epoch: u64) {
        let mut built = self.built.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = built.get_mut(key) {
            entry.epoch = epoch;
            entry.last_validated = Instant::now();
        }
    }

    /// Drop the cached entry for `key`. Called by the reaper after the lower
    /// pool evicts the corresponding lease, so a dead transport is not served.
    pub async fn invalidate(&self, key: &str) {
        self.built
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key);
    }

    /// Drop every cached transport tied to an evicted lower-pool service.
    /// This compares the complete stable [`ServiceKey`], never a diagnostic or
    /// debug string, so formatting changes cannot leave a stale transport live.
    pub async fn invalidate_service(&self, service_key: &ServiceKey) {
        self.built
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, entry| entry.service_key.as_ref() != Some(service_key));
    }
}

/// Global pool singleton.
static SHARED_POOL: tokio::sync::OnceCell<Arc<SharedMcpPool>> = tokio::sync::OnceCell::const_new();

/// Initialize the global shared MCP single-flight pool. Call once at daemon
/// startup. Mirrors jcode's `init_shared_pool`.
pub async fn init_shared_pool() -> Arc<SharedMcpPool> {
    SHARED_POOL
        .get_or_init(|| async { Arc::new(SharedMcpPool::new()) })
        .await
        .clone()
}

/// Get the global shared pool, if initialized via [`init_shared_pool`].
/// Mirrors jcode's `get_shared_pool`.
pub fn get_shared_pool() -> Option<Arc<SharedMcpPool>> {
    SHARED_POOL.get().cloned()
}

/// Get the global shared pool, initializing it lazily if a startup call to
/// [`init_shared_pool`] has not happened. Use this from call sites that may run
/// before daemon startup (e.g. tests) without forcing an explicit init.
pub async fn get_or_init_shared_pool() -> Arc<SharedMcpPool> {
    if let Some(pool) = get_shared_pool() {
        return pool;
    }
    init_shared_pool().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_mcp::transport::StubTransport;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_concurrent_inits_resolve_to_one_build() {
        let pool = Arc::new(SharedMcpPool::new());
        let builds = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..8 {
            let pool = Arc::clone(&pool);
            let builds = Arc::clone(&builds);
            handles.push(tokio::spawn(async move {
                pool.get_or_init("same-server".to_string(), || {
                    let builds = Arc::clone(&builds);
                    async move {
                        builds.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        Ok::<Arc<dyn McpTransport>, String>(Arc::new(StubTransport::new(vec![])))
                    }
                })
                .await
            }));
        }

        for handle in handles {
            let transport = handle.await.expect("join").expect("build");
            assert!(transport.list_tools().await.is_ok());
        }

        assert_eq!(
            builds.load(Ordering::SeqCst),
            1,
            "concurrent inits for the same key must build once"
        );
    }

    #[tokio::test]
    async fn cooldown_returns_cached_error_without_rebuilding() {
        let pool = Arc::new(SharedMcpPool::new());

        // First attempt fails; the failure is recorded with a 30s cooldown.
        let first = pool
            .get_or_init("flaky".to_string(), || async {
                Err::<Arc<dyn McpTransport>, String>("dial refused".to_string())
            })
            .await;
        assert_eq!(first.err(), Some("dial refused".to_string()));

        // A second attempt inside the cooldown window must return the SAME
        // cached error and must NEVER invoke the builder again (FM-100).
        let second = pool
            .get_or_init("flaky".to_string(), || async {
                panic!("must not rebuild during cooldown window")
            })
            .await;
        assert_eq!(second.err(), Some("dial refused".to_string()));
    }

    #[tokio::test]
    async fn failed_build_is_surfaced_to_waiters() {
        let pool = Arc::new(SharedMcpPool::new());
        let leader = {
            let pool = Arc::clone(&pool);
            tokio::spawn(async move {
                pool.get_or_init("bad".to_string(), || async {
                    // Still building when the waiter arrives.
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    Err::<Arc<dyn McpTransport>, String>("boom".to_string())
                })
                .await
            })
        };
        // Give the leader time to become the in-flight leader.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let waiter = pool
            .get_or_init("bad".to_string(), || async {
                panic!("waiter must not rebuild")
            })
            .await;
        let leader_result = leader.await.expect("join");
        assert!(leader_result.is_err());
        assert_eq!(waiter.err(), Some("boom".to_string()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn follower_completes_when_leader_finishes_between_lookup_and_wait() {
        let pool = Arc::new(SharedMcpPool::new());
        let leader_tx = match pool.begin_connect("race-server") {
            ConnectAttempt::Leader(tx) => tx,
            _ => panic!("first caller must be leader"),
        };
        let mut follower_rx = match pool.begin_connect("race-server") {
            ConnectAttempt::Wait(rx) => rx,
            _ => panic!("second caller must wait on in-flight attempt"),
        };

        // Barrier forces the leader to remove the connecting entry and publish
        // completion strictly AFTER the follower looked up the flight and
        // strictly BEFORE the follower awaits the receiver.
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let leader_task = {
            let pool = Arc::clone(&pool);
            let barrier = Arc::clone(&barrier);
            tokio::spawn(async move {
                let transport: Arc<dyn McpTransport> = Arc::new(StubTransport::new(vec![]));
                pool.finish_connect("race-server", None, &leader_tx, &Ok(transport));
                barrier.wait().await;
            })
        };

        barrier.wait().await;
        leader_task.await.expect("leader join");

        let outcome = tokio::time::timeout(
            Duration::from_secs(30),
            follower_rx.wait_for(|state| !matches!(state, FlightOutcome::InProgress)),
        )
        .await
        .expect("follower must observe retained completion without hanging")
        .expect("watch sender must remain readable")
        .clone();
        assert!(matches!(outcome, FlightOutcome::Completed(Ok(_))));

        // Subsequent call reuses the built transport immediately.
        let cached = pool
            .get_or_init("race-server".to_string(), || async {
                panic!("cached transport must be reused")
            })
            .await
            .expect("cached transport");
        assert!(cached.list_tools().await.is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_leader_wakes_follower_and_allows_recovery() {
        let pool = Arc::new(SharedMcpPool::new());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();

        let leader = {
            let pool = Arc::clone(&pool);
            tokio::spawn(async move {
                pool.get_or_init("cancel-server".to_string(), || async move {
                    let _ = started_tx.send(());
                    std::future::pending::<Result<Arc<dyn McpTransport>, String>>().await
                })
                .await
            })
        };

        started_rx.await.expect("leader entered build");

        let follower = {
            let pool = Arc::clone(&pool);
            tokio::spawn(async move {
                pool.get_or_init("cancel-server".to_string(), || async {
                    Ok::<Arc<dyn McpTransport>, String>(Arc::new(StubTransport::new(vec![])))
                })
                .await
            })
        };

        // Give follower a moment to register on the in-flight watch receiver, then cancel leader.
        tokio::time::sleep(Duration::from_millis(15)).await;
        leader.abort();
        let _ = leader.await;

        let transport = tokio::time::timeout(Duration::from_secs(30), follower)
            .await
            .expect("follower must not hang after leader cancellation")
            .expect("follower join")
            .expect("follower should promote to leader and succeed");
        assert!(transport.list_tools().await.is_ok());
    }
}
