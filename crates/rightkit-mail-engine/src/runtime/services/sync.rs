// `services/sync.rs` — typed owner of the background sync scheduler.
//
// `SyncService` is the canonical owner of the background sync scheduler.
// The polling loop starts from `lib.rs::setup`; the service owns cadence,
// burst mode, repository access, and the runtime events emitted after sync.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::runtime::events::{EventSink, RuntimeEvent};
use crate::runtime::health::ServiceHealth;
use crate::runtime::repos::SqliteRepos;
use crate::runtime::service::{RuntimeService, ServicePhase};

/// Delay before the first pass, so start-up work goes first.
const FIRST_PASS_DELAY: Duration = Duration::from_secs(15);
/// Poll interval while the window is focused, and during a burst.
const FAST_INTERVAL: Duration = Duration::from_secs(15);
/// Focus returning polls at once, but never sooner than this after the last pass.
const MIN_PASS_GAP: Duration = Duration::from_secs(5);
/// Retries, queued label changes and backfill stay on a one-minute pace however often mail is
/// polled: attempts are counted per try, and backfill spends quota per pass. Under 60 s so the
/// fourth 15 s tick is due.
const SLOW_WORK_INTERVAL: Duration = Duration::from_secs(50);
/// One download-all page per account per interval (`sync::run_download_all_step`).
const DOWNLOAD_INTERVAL: Duration = Duration::from_secs(20);

/// Accounts synced side by side in one pass.
const ACCOUNTS_AT_ONCE: usize = 4;
/// Messages an earlier pass missed that one pass asks for again.
const MISSING_PER_PASS: usize = 25;

/// Per account, the time before which it is left alone.
type Holds = std::sync::Mutex<HashMap<String, tokio::time::Instant>>;

/// The wait for the download after a rate-limited sync.
const THROTTLED_DOWNLOAD_WAIT: Duration = Duration::from_secs(60);

/// Leave `account_id` alone for `wait`; a longer hold already set stays.
fn hold(holds: &Holds, account_id: &str, wait: Duration) {
    if wait.is_zero() {
        return;
    }
    let Some(until) = tokio::time::Instant::now().checked_add(wait) else {
        return;
    };
    if let Ok(mut holds) = holds.lock() {
        let held = holds.entry(account_id.to_string()).or_insert(until);
        *held = (*held).max(until);
    }
}

fn is_held(holds: &Holds, account_id: &str) -> bool {
    holds.lock().is_ok_and(|holds| {
        holds
            .get(account_id)
            .is_some_and(|until| tokio::time::Instant::now() < *until)
    })
}

/// The service the process runs (set by the core, which alone runs sync).
static INSTALLED: std::sync::OnceLock<Arc<SyncService>> = std::sync::OnceLock::new();

/// Per-service state for the sync scheduler. Constructed once at host
/// start; the host owns it via `Arc<SyncService>`. The polling loop lives
/// in `start`; `stop` cancels it cleanly.
pub struct SyncService {
    phase: std::sync::Mutex<ServicePhase>,
    events: std::sync::Mutex<Option<Arc<dyn EventSink>>>,
    /// Runtime-owned background poll cadence.
    poll_interval_ms: Arc<AtomicU64>,
    /// Burst-mode pass counter (replaces `burst_passes_remaining`).
    burst_passes_remaining: Arc<AtomicU64>,
    /// The shell's window has focus.
    focused: AtomicBool,
    /// Wakes the loop when focus returns.
    wake: tokio::sync::Notify,
    /// When the one-minute work last ran.
    slow_work_at: std::sync::Mutex<Option<tokio::time::Instant>>,
    /// Accounts Gmail named a Retry-After for: neither loop asks before then.
    not_before: Holds,
    /// Accounts whose download-all waits; normal sync goes on.
    download_not_before: Holds,
    /// Repositories for the apply + lease paths.
    repos: Option<SqliteRepos>,
    /// Last successful sync wall-clock (ms since epoch). Fed into
    /// `ServiceHealth.last_success_ms` so the runtime surface can
    /// report "last sync" without re-querying the DB.
    last_success_ms: Arc<AtomicU64>,
    /// Last failure detail. Stored alongside the timestamp so the
    /// health snapshot can show the error string without a DB read.
    last_error: Arc<std::sync::Mutex<Option<String>>>,
    /// Last failure wall-clock (ms since epoch).
    last_error_ms: Arc<AtomicI64>,
    /// L13: whether the LAST pass observed foreground writer-lock contention
    /// over budget. Used only to emit `ServiceDegraded` on the RISING edge
    /// (contended -> not-contended -> contended again re-emits) instead of
    /// once per pass while contention persists.
    lock_budget_degraded: Arc<std::sync::atomic::AtomicBool>,
}

impl SyncService {
    pub fn new(repos: SqliteRepos) -> Self {
        Self::with_repos(Some(repos))
    }

    fn with_repos(repos: Option<SqliteRepos>) -> Self {
        Self {
            phase: std::sync::Mutex::new(ServicePhase::Idle),
            events: std::sync::Mutex::new(None),
            poll_interval_ms: Arc::new(AtomicU64::new(60_000)),
            burst_passes_remaining: Arc::new(AtomicU64::new(0)),
            focused: AtomicBool::new(false),
            wake: tokio::sync::Notify::new(),
            slow_work_at: std::sync::Mutex::new(None),
            not_before: Holds::default(),
            download_not_before: Holds::default(),
            repos,
            last_success_ms: Arc::new(AtomicU64::new(0)),
            last_error: Arc::new(std::sync::Mutex::new(None)),
            last_error_ms: Arc::new(AtomicI64::new(0)),
            lock_budget_degraded: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    fn set_phase(&self, phase: ServicePhase) {
        if let Ok(mut current) = self.phase.lock() {
            *current = phase;
        }
    }

    pub fn phase(&self) -> ServicePhase {
        self.phase
            .lock()
            .map(|phase| *phase)
            .unwrap_or(ServicePhase::Degraded)
    }

    /// Current poll cadence for the health snapshot: `"burst"` while the burst
    /// counter is armed (shorter interval after a change is applied), else
    /// `"focused"`. Reads the same atomic the polling loop acts on.
    pub fn cadence_mode(&self) -> &'static str {
        if self.burst_passes_remaining.load(Ordering::Relaxed) > 0 {
            "burst"
        } else {
            "focused"
        }
    }

    pub(crate) fn set_focused(&self, focused: bool) {
        if !self.focused.swap(focused, Ordering::Relaxed) && focused {
            self.wake.notify_one();
        }
    }

    /// True once per [`SLOW_WORK_INTERVAL`].
    fn take_slow_turn(&self) -> bool {
        let now = tokio::time::Instant::now();
        let mut last = self.slow_work_at.lock().unwrap_or_else(|e| e.into_inner());
        let due = last.is_none_or(|at| now.duration_since(at) >= SLOW_WORK_INTERVAL);
        if due {
            *last = Some(now);
        }
        due
    }

    /// Make `service` the one `installed()` returns (the core's health read uses it).
    pub(crate) fn install(service: Arc<SyncService>) {
        if INSTALLED.set(service).is_err() {
            crate::write_perf_diag("sync service already installed; keeping the first");
        }
    }

    /// The installed service, if any.
    pub(crate) fn installed() -> Option<Arc<SyncService>> {
        INSTALLED.get().cloned()
    }

    pub fn set_event_sink(&self, sink: Arc<dyn EventSink>) {
        if let Ok(mut slot) = self.events.lock() {
            *slot = Some(sink);
        }
    }

    /// Record a successful pass.
    pub fn record_success(&self) {
        self.last_success_ms.store(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            Ordering::Relaxed,
        );
        if let Ok(mut e) = self.last_error.lock() {
            *e = None;
        }
        self.last_error_ms.store(0, Ordering::Relaxed);
        self.set_phase(ServicePhase::Running);
    }

    /// Record a failure.
    pub fn record_failure(&self, err: &str) {
        if let Ok(mut e) = self.last_error.lock() {
            *e = Some(err.to_string());
        }
        self.last_error_ms.store(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
            Ordering::Relaxed,
        );
        self.set_phase(ServicePhase::Degraded);
    }

    /// A repository call failed during a pass. A locked database is expected
    /// and is not a failure.
    fn record_repo_error(&self, step: &str, error: &str) {
        if !crate::db_gate::is_locked_error(error) {
            self.record_failure(&format!("{step}: {error}"));
        }
    }

    fn record_apply_failure(&self, account_id: &str, error: &str) {
        if crate::db_gate::is_locked_error(error) {
            return;
        }
        let detail = format!("apply failed: {error}");
        self.record_failure(&detail);
        self.record_failed_event(account_id, &detail);
    }

    /// Spawn the per-pass loop. The cadence is read from
    /// `poll_interval_ms`; the burst counter shortens the interval after a
    /// successful apply that mutated rows.
    ///
    /// The body mirrors `sync::run_pass`: housekeeping + per-account sync
    /// with a brief lease lock per account.
    pub fn start(self: Arc<Self>, app: crate::engine_api::StateRef) {
        self.set_phase(ServicePhase::Running);
        let this = self.clone();
        let app_for_task = app.clone();
        let started = crate::engine_api::spawn(async move {
            tokio::time::sleep_until(tokio::time::Instant::now() + FIRST_PASS_DELAY).await;
            this.run_pass(&app_for_task, false).await;
            loop {
                let ran = tokio::time::Instant::now();
                let burst = this.burst_passes_remaining.load(Ordering::Relaxed);
                if burst > 0 {
                    this.burst_passes_remaining.fetch_sub(1, Ordering::Relaxed);
                }
                let interval = if burst > 0 || this.focused.load(Ordering::Relaxed) {
                    FAST_INTERVAL
                } else {
                    Duration::from_millis(this.poll_interval_ms.load(Ordering::Relaxed))
                };
                tokio::select! {
                    () = tokio::time::sleep_until(ran + interval) => {}
                    () = this.wake.notified() => {
                        tokio::time::sleep_until(ran + MIN_PASS_GAP).await;
                    }
                }
                this.run_pass(&app_for_task, true).await;
            }
        });
        // Its own task, so a long archive never delays new mail.
        let this = self.clone();
        let app_for_task = app.clone();
        let downloading = crate::engine_api::spawn(async move {
            tokio::time::sleep_until(tokio::time::Instant::now() + FIRST_PASS_DELAY).await;
            loop {
                let round = tokio::time::Instant::now();
                this.run_download_round(&app_for_task).await;
                tokio::time::sleep_until(round + DOWNLOAD_INTERVAL).await;
            }
        });
        if let Err(e) = downloading {
            crate::write_perf_diag(&format!("SYNC download_loop_not_started reason={e}"));
        }
        if let Err(e) = started {
            crate::write_perf_diag(&format!("SYNC loop_not_started reason={e}"));
            self.record_failure(&e);
        }
    }

    /// One download-all page for each account that has one running and was not told to wait.
    async fn run_download_round(&self, app: &crate::engine_api::StateRef) {
        let Some(repos) = self.repos.clone() else {
            return;
        };
        let Some((client_id, client_secret)) =
            crate::engine_api::creds::read_creds_from_repos(&repos)
        else {
            return;
        };
        let accounts = match repos.read.list_accounts() {
            Ok(v) => v,
            Err(e) => return self.record_repo_error("list accounts", &e),
        };
        for account in accounts {
            if is_held(&self.not_before, &account.id)
                || is_held(&self.download_not_before, &account.id)
            {
                continue;
            }
            self.wait_for_lock_budget().await;
            // The first sync comes first: both spend the same Gmail quota.
            match repos.service_state.get_history_id(&account.id) {
                Ok(Some(_)) => {}
                Ok(None) => continue,
                Err(e) => {
                    self.record_repo_error("read history cursor", &e);
                    continue;
                }
            }
            let Some(refresh) = repos.credentials.read_refresh_token(&account.id) else {
                continue;
            };
            let mut backoff = None;
            let mut retry_after = Duration::ZERO;
            crate::sync::run_download_all_step(
                app,
                &client_id,
                &client_secret,
                &account.id,
                &refresh,
                &mut backoff,
                &mut retry_after,
            )
            .await;
            hold(&self.not_before, &account.id, retry_after);
            if let Some(wait) = backoff {
                hold(&self.download_not_before, &account.id, wait);
            }
        }
    }

    /// One pass: local housekeeping, due sends and queued changes, then every account's sync.
    /// `start` runs it on its cadence.
    async fn run_pass(&self, app: &crate::engine_api::StateRef, include_maintenance: bool) {
        // Local housekeeping first — runs even with no credentials.
        for due in crate::sync::take_due_snoozes(app) {
            self.emit(RuntimeEvent::SnoozeDue {
                account_id: due.account_id,
                subject: due.subject,
            });
        }

        let Some(repos) = self.repos.clone() else {
            return;
        };
        // Snapshot creds + account ids via the repos. The Google
        // client_id / client_secret read goes through the settings repo;
        // account list goes through the read repo.
        let (client_id, client_secret) =
            match crate::engine_api::creds::read_creds_from_repos(&repos) {
                Some(v) => v,
                None => return,
            };
        let account_ids: Vec<String> = match repos.read.list_accounts() {
            Ok(v) => v.into_iter().map(|a| a.id).collect(),
            Err(e) => {
                self.record_repo_error("list accounts", &e);
                return;
            }
        };

        // Fire scheduled sends, retry failed sends, drain pending ops.
        // Each sub-step reaches `sync::*` helpers that use the repos.
        crate::sync::dispatch_scheduled_sends(app, &client_id, &client_secret).await;
        let slow = self.take_slow_turn();
        if slow {
            crate::sync::retry_failed_sends(app, &client_id, &client_secret).await;
            crate::sync::drain_pending_ops(app, &client_id, &client_secret).await;
        }

        // Side by side, so within a pass a slow account does not hold up the others; the next pass
        // starts when all are done. Quota and leases are per account, and the writes all run on this
        // task, one at a time.
        let slots = &tokio::sync::Semaphore::new(ACCOUNTS_AT_ONCE);
        let repos = &repos;
        let creds = (client_id.as_str(), client_secret.as_str());
        let maintenance = include_maintenance && slow;
        futures::future::join_all(account_ids.iter().map(|account_id| async move {
            let _slot = slots.acquire().await;
            self.sync_account(app, repos, creds, account_id, maintenance)
                .await;
        }))
        .await;
    }

    /// Sync one account and store the result; with `maintenance`, also its one-minute work.
    async fn sync_account(
        &self,
        app: &crate::engine_api::StateRef,
        repos: &SqliteRepos,
        creds: (&str, &str),
        account_id: &str,
        maintenance: bool,
    ) {
        let (client_id, client_secret) = creds;
        // L13: back off between per-account batches while foreground
        // writer-lock waits are running hot — a busy interactive user
        // shouldn't have their writer-lock waits piling up behind a
        // sync loop that keeps hammering the same mutex.
        if is_held(&self.not_before, account_id) {
            return;
        }
        self.wait_for_lock_budget().await;
        // Per-account lease via the service-state repo.
        match repos
            .service_state
            .try_acquire_sync_lease(account_id, "scheduler", 120_000)
        {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                self.record_repo_error("acquire sync lease", &e);
                return;
            }
        }
        // Refresh token via the credentials repo.
        let Some(refresh) = repos.credentials.read_refresh_token(account_id) else {
            if let Err(e) = repos.service_state.release_sync_lease(account_id) {
                self.record_repo_error("release sync lease", &e);
            }
            return;
        };
        // History cursor via the service-state repo.
        // A failed read is not "no cursor": record it and leave the
        // account for the next pass.
        let start = match repos.service_state.get_history_id(account_id) {
            Ok(v) => v,
            Err(e) => {
                self.record_repo_error("read history cursor", &e);
                if let Err(e) = repos.service_state.release_sync_lease(account_id) {
                    self.record_repo_error("release sync lease", &e);
                }
                return;
            }
        };
        // Network fetch — no lock held across the await.
        let started = std::time::Instant::now();
        let (result, stats) = crate::gmail::fetch_sync_reporting(
            client_id,
            client_secret,
            &refresh,
            start.as_deref(),
        )
        .await;
        crate::write_perf_diag(&format!(
            "SYNC pass ok={} full={} ms={} peak_fetch={} rate_limit_replies={} \
             retry_after_ms={} longest_wait_ms={} total_wait_ms={}",
            result.is_ok(),
            matches!(result, Ok(crate::gmail::SyncWork::Full(_))),
            started.elapsed().as_millis(),
            stats.peak_parallel_fetches,
            stats.rate_limit_replies,
            stats.longest_retry_after.as_millis(),
            stats.longest_wait.as_millis(),
            stats.total_wait.as_millis()
        ));
        hold(&self.not_before, account_id, stats.longest_retry_after);
        let refused = result
            .as_ref()
            .is_err_and(|e| e.starts_with("rate limited") || e.contains("ateLimitExceeded"));
        if stats.rate_limit_replies > 0 || stats.longest_wait > Duration::ZERO || refused {
            hold(
                &self.download_not_before,
                account_id,
                THROTTLED_DOWNLOAD_WAIT,
            );
        }
        // Apply + release + checkpoint via the repos.
        match &result {
            Ok(work) => match repos.write.apply_sync_work(account_id, work.clone()) {
                Ok(changed) => {
                    let cleared = repos.write.set_account_error(account_id, None);
                    let released = repos.service_state.release_sync_lease(account_id);
                    repos.write.checkpoint_wal();
                    if changed > 0 {
                        self.burst_passes_remaining.store(4, Ordering::Relaxed);
                    }
                    self.record_success();
                    self.announce_new_mail(repos, account_id);
                    if let Err(e) = cleared {
                        self.record_repo_error("clear account error", &e);
                    }
                    if let Err(e) = released {
                        self.record_repo_error("release sync lease", &e);
                    }
                    // The mail is stored; only the UI notice is missing.
                    if let Err(e) = self.record_completed_event(account_id, changed) {
                        crate::write_perf_diag(&format!("SYNC event_not_sent reason={e}"));
                    }
                }
                Err(e) => {
                    let marked = repos
                        .write
                        .set_account_error(account_id, Some("apply failed"));
                    let released = repos.service_state.release_sync_lease(account_id);
                    if let Err(e) = marked {
                        self.record_repo_error("set account error", &e);
                    }
                    if let Err(e) = released {
                        self.record_repo_error("release sync lease", &e);
                    }
                    self.record_apply_failure(account_id, &e);
                }
            },
            Err(e) => {
                let marked = repos.write.set_account_error(account_id, Some(e));
                let released = repos.service_state.release_sync_lease(account_id);
                if let Err(e) = marked {
                    self.record_repo_error("set account error", &e);
                }
                if let Err(e) = released {
                    self.record_repo_error("release sync lease", &e);
                }
                self.record_failure(e);
                self.record_failed_event(account_id, e);
            }
        }

        if result.is_ok() && !is_held(&self.not_before, account_id) {
            self.fetch_missing(repos, creds, account_id, &refresh).await;
        }
        if maintenance {
            crate::sync::run_backfill_step(app, client_id, client_secret, account_id, &refresh)
                .await;
            crate::sync::run_labels_sync_step(app, client_id, client_secret, account_id, &refresh)
                .await;
            crate::sync::run_contacts_sync_step(
                app,
                client_id,
                client_secret,
                account_id,
                &refresh,
            )
            .await;
        }
    }

    /// Fetch a few messages an earlier pass could not, so one of them never holds up the rest.
    async fn fetch_missing(
        &self,
        repos: &SqliteRepos,
        (client_id, client_secret): (&str, &str),
        account_id: &str,
        refresh: &str,
    ) {
        let ids = match repos
            .service_state
            .missing_messages(account_id, MISSING_PER_PASS)
        {
            Ok(ids) if ids.is_empty() => return,
            Ok(ids) => ids,
            Err(e) => return self.record_repo_error("read missing messages", &e),
        };
        let (result, stats) =
            crate::gmail::refetch_messages(client_id, client_secret, refresh, &ids).await;
        crate::write_perf_diag(&format!(
            "SYNC missing asked={} ok={} rate_limit_replies={}",
            ids.len(),
            result.is_ok(),
            stats.rate_limit_replies
        ));
        hold(&self.not_before, account_id, stats.longest_retry_after);
        // An error leaves them missing: the next pass asks again.
        let Ok(fetched) = result else {
            return;
        };
        match repos.write.apply_refetched(account_id, fetched) {
            Ok(0) => {}
            Ok(stored) => {
                self.announce_new_mail(repos, account_id);
                if let Err(e) = self.record_completed_event(account_id, stored) {
                    crate::write_perf_diag(&format!("SYNC event_not_sent reason={e}"));
                }
            }
            Err(e) => self.record_repo_error("store missing messages", &e),
        }
    }

    /// Report the account's new mail. A locked database keeps the mark, so the next pass reports it.
    fn announce_new_mail(&self, repos: &SqliteRepos, account_id: &str) {
        match repos.write.take_new_mail(account_id) {
            Ok(new) if new.count > 0 => self.emit(RuntimeEvent::NewMail {
                account_id: account_id.to_string(),
                count: new.count,
                from: new.from,
                subject: new.subject,
            }),
            Ok(_) => {}
            Err(e) => self.record_repo_error("read new mail", &e),
        }
    }

    /// Emit runtime sync events through the installed bridge.
    fn record_completed_event(&self, account_id: &str, changed: usize) -> Result<(), String> {
        let sink = self
            .events
            .lock()
            .map_err(|_| "sync event sink poisoned".to_string())?
            .clone()
            .ok_or_else(|| "sync event sink not installed".to_string())?;
        if changed > 0 {
            sink.emit(RuntimeEvent::ThreadsInvalidated);
        }
        sink.emit(RuntimeEvent::SyncCompleted {
            account_id: account_id.to_string(),
            changed,
        });
        Ok(())
    }

    fn emit(&self, event: RuntimeEvent) {
        if let Ok(slot) = self.events.lock() {
            if let Some(sink) = slot.as_ref() {
                sink.emit(event);
            }
        }
    }

    /// L13: pause between per-account batches while foreground writer-lock
    /// waits are over budget (`lock_budget::should_pause`). Polls the
    /// tracker every `RECHECK_MS` instead of a single fixed sleep so a
    /// contention episode that clears early doesn't cost the full pause.
    /// Caps total wait at `MAX_PAUSE_MS` — this is backpressure, not a
    /// deadlock; the pass still runs even if contention never clears.
    async fn wait_for_lock_budget(&self) {
        const RECHECK_MS: u64 = 250;
        const MAX_PAUSE_MS: u64 = 5_000;
        if !crate::runtime::lock_budget::should_pause() {
            self.clear_lock_budget_degraded();
            return;
        }
        self.emit_lock_budget_degraded();
        let mut waited_ms = 0u64;
        while crate::runtime::lock_budget::should_pause() && waited_ms < MAX_PAUSE_MS {
            let recheck = tokio::time::Instant::now() + Duration::from_millis(RECHECK_MS);
            tokio::time::sleep_until(recheck).await;
            waited_ms += RECHECK_MS;
        }
        if !crate::runtime::lock_budget::should_pause() {
            self.clear_lock_budget_degraded();
        }
    }

    /// Emit `ServiceDegraded` on the rising edge only (see
    /// `lock_budget_degraded` doc comment) so a sustained contention episode
    /// doesn't spam one event per per-account batch.
    fn emit_lock_budget_degraded(&self) {
        let was_degraded = self.lock_budget_degraded.swap(true, Ordering::Relaxed);
        if was_degraded {
            return;
        }
        if let Ok(slot) = self.events.lock() {
            if let Some(sink) = slot.as_ref() {
                sink.emit(RuntimeEvent::ServiceDegraded {
                    service: "sync",
                    error: format!(
                        "foreground writer-lock p95 exceeded {}ms budget over the last {}ms — syncing slowly",
                        crate::runtime::lock_budget::LOCK_WAIT_BUDGET_MS,
                        crate::runtime::lock_budget::LOCK_WAIT_WINDOW_MS,
                    ),
                });
            }
        }
    }

    fn clear_lock_budget_degraded(&self) {
        self.lock_budget_degraded.store(false, Ordering::Relaxed);
    }

    fn record_failed_event(&self, account_id: &str, error: &str) {
        if let Ok(slot) = self.events.lock() {
            if let Some(sink) = slot.as_ref() {
                sink.emit(RuntimeEvent::SyncFailed {
                    account_id: account_id.to_string(),
                    error: error.to_string(),
                });
            }
        }
    }
}

impl RuntimeService for SyncService {
    fn name(&self) -> &'static str {
        "sync"
    }

    fn health_snapshot(&self) -> ServiceHealth {
        let last_success_ms = self.last_success_ms.load(Ordering::Relaxed).try_into().ok();
        let last_error = self.last_error.lock().ok().and_then(|e| e.clone());
        let last_error_ms = match self.last_error_ms.load(Ordering::Relaxed) {
            0 => None,
            ms => Some(ms),
        };
        ServiceHealth {
            name: self.name(),
            phase: self.phase().as_str(),
            last_success_ms,
            last_error_ms,
            last_error,
            timings: Default::default(),
        }
    }
}

#[cfg(test)]
mod tests;
