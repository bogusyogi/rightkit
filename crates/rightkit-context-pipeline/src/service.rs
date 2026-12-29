pub use rightkit_context_ledger::service::*;
use rightkit_repo_graph::CancellationToken;
use rightkit_repo_graph::NativeService;
use rightkit_repo_graph::ServiceStatus;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::RwLock;
use std::time::Duration;
use std::time::Instant;

use rightkit_repo_graph::Operation;
use rightkit_repo_graph::ServiceConfig;

mod resident_blueprint;
pub use resident_blueprint::lifecycle_control;
pub use resident_blueprint::{drain_resident_repositories, supervisor_stage, wait_for_thread_exit};
pub use resident_blueprint::{
    emit_lifecycle, open_installed_lexical_store, open_installed_store, resident_blueprint_service,
};

pub const RESIDENT_SUPERVISOR_STOP_TIMEOUT: Duration = Duration::from_secs(5);

struct BackgroundCancellationEpoch {
    blueprint: CancellationToken,
    ledger: tokio_util::sync::CancellationToken,
}

impl BackgroundCancellationEpoch {
    fn fresh() -> Self {
        Self {
            blueprint: CancellationToken::new(),
            ledger: tokio_util::sync::CancellationToken::new(),
        }
    }
}

#[derive(Clone)]
pub struct LifecycleControl {
    pub admission_open: Arc<AtomicBool>,
    pub background_authority: Arc<AtomicBool>,
    pub shutdown_requested: Arc<AtomicBool>,
    pub background_cancellation: Arc<Mutex<BackgroundCancellationEpoch>>,
    pub shutdown_cancellation: tokio_util::sync::CancellationToken,
    pub command: Arc<Mutex<Option<String>>>,
    pub failure: Arc<Mutex<Option<String>>>,
    /// Waits that a drain must cut short (see `new_wake`).
    pub wakes: Arc<Mutex<Vec<crate::wake::Wake>>>,
}

impl Default for LifecycleControl {
    fn default() -> Self {
        Self {
            admission_open: Arc::new(AtomicBool::new(true)),
            background_authority: Arc::new(AtomicBool::new(false)),
            shutdown_requested: Arc::new(AtomicBool::new(false)),
            background_cancellation: Arc::new(Mutex::new(BackgroundCancellationEpoch::fresh())),
            shutdown_cancellation: tokio_util::sync::CancellationToken::new(),
            command: Arc::new(Mutex::new(None)),
            failure: Arc::new(Mutex::new(None)),
            wakes: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl LifecycleControl {
    /// A wait that `request_drain` closes, so a loop blocked on it stops at once instead of
    /// waiting out its backstop. Already closed when the drain has begun.
    pub fn new_wake(&self) -> crate::wake::Wake {
        let wake = crate::wake::Wake::new();
        if let Ok(mut wakes) = self.wakes.lock() {
            // Drop wakes whose loop has ended (only this list still holds them).
            wakes.retain(|held| held.is_shared());
            wakes.push(wake.clone());
        }
        if self.shutdown_requested() {
            wake.close();
        }
        wake
    }

    pub fn admission_open(&self) -> bool {
        self.admission_open.load(Ordering::Acquire)
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::Acquire)
    }

    /// Descendant work observes engine drain without owning engine lifetime.
    pub fn cancellation_token(&self) -> tokio_util::sync::CancellationToken {
        self.shutdown_cancellation.child_token()
    }

    /// Background work (watcher, refresh, indexers) is authorized for the
    /// whole life of the resident and drains only with the engine.
    pub fn background_authority_open(&self) -> bool {
        if self.background_cancellation.is_poisoned() {
            self.background_authority.store(false, Ordering::Release);
            return false;
        }
        self.background_authority.load(Ordering::Acquire)
    }

    pub fn background_cancellation_token(&self) -> tokio_util::sync::CancellationToken {
        self.background_cancellation
            .lock()
            .map(|epoch| epoch.ledger.child_token())
            .unwrap_or_else(|_| {
                let token = tokio_util::sync::CancellationToken::new();
                token.cancel();
                token
            })
    }

    pub fn background_blueprint_cancellation_token(&self) -> CancellationToken {
        self.background_cancellation
            .lock()
            .map(|epoch| epoch.blueprint.clone())
            .unwrap_or_else(|_| {
                let token = CancellationToken::new();
                token.cancel();
                token
            })
    }

    pub fn grant_background(&self, reason: &str) {
        if self.shutdown_requested() {
            return;
        }
        let Ok(mut token) = self.background_cancellation.lock() else {
            self.background_authority.store(false, Ordering::Release);
            return;
        };
        if self.shutdown_requested() {
            return;
        }
        let was_open = self.background_authority.load(Ordering::Acquire);
        if !was_open {
            *token = BackgroundCancellationEpoch::fresh();
            self.background_authority.store(true, Ordering::Release);
            emit_lifecycle("background_authority_granted", Some(reason));
            drop(token);
            self.notify_wakes();
        }
    }

    pub fn drain_background(&self, reason: &str) {
        let Ok(token) = self.background_cancellation.lock() else {
            self.background_authority.store(false, Ordering::Release);
            return;
        };
        let was_open = self.background_authority.swap(false, Ordering::AcqRel);
        if was_open {
            token.blueprint.cancel();
            token.ledger.cancel();
            emit_lifecycle("background_authority_drained", Some(reason));
            drop(token);
            self.notify_wakes();
        }
    }

    /// Signals every registered wait that authority changed, so it re-evaluates now.
    pub fn notify_wakes(&self) {
        if let Ok(wakes) = self.wakes.lock() {
            for wake in wakes.iter() {
                wake.notify();
            }
        }
    }

    pub fn request_drain(&self, command: Option<&str>) {
        if let Some(command) = command {
            if let Ok(mut current) = self.command.lock() {
                if current.is_none() {
                    *current = Some(command.to_string());
                }
            }
        }
        self.admission_open.store(false, Ordering::Release);
        let first_drain = !self.shutdown_requested.swap(true, Ordering::AcqRel);
        match self.background_cancellation.lock() {
            Ok(token) => {
                self.background_authority.store(false, Ordering::Release);
                token.blueprint.cancel();
                token.ledger.cancel();
            }
            Err(_) => self.background_authority.store(false, Ordering::Release),
        }
        self.shutdown_cancellation.cancel();
        if let Ok(wakes) = self.wakes.lock() {
            for wake in wakes.iter() {
                wake.close();
            }
        }
        if first_drain {
            let reason = self
                .command()
                .or_else(|| self.failure())
                .unwrap_or_else(|| "unspecified".to_string());
            emit_lifecycle("drain_requested", Some(&reason));
        }
    }

    pub fn fail(&self, reason: impl Into<String>) {
        if let Ok(mut failure) = self.failure.lock() {
            if failure.is_none() {
                *failure = Some(reason.into());
            }
        }
        self.request_drain(None);
    }

    pub fn failure(&self) -> Option<String> {
        self.failure.lock().ok().and_then(|value| value.clone())
    }

    pub fn command(&self) -> Option<String> {
        self.command.lock().ok().and_then(|value| value.clone())
    }
}

pub static LIFECYCLE_CONTROL: OnceLock<RwLock<LifecycleControl>> = OnceLock::new();

pub struct ResidentRepo {
    pub root: String,
    pub service: Arc<NativeService>,
    pub generation_id: String,
    pub generation_complete: bool,
    pub rebuild_due: bool,
}

impl ResidentRepo {
    pub fn watched(&self) -> bool {
        !self.rebuild_due && self.service.status() == ServiceStatus::Running
    }
}

pub struct ResidentBlueprintState {
    pub repos: Vec<ResidentRepo>,
    pub enrolled_repo_count: u64,
    pub registry_error: Option<String>,
    pub cancellation: CancellationToken,
    pub build_failures: std::collections::HashMap<String, (u32, Instant)>,
    pub build_failure_reasons: std::collections::HashMap<String, String>,
    pub oversized: std::collections::HashMap<String, (u64, String)>,
    pub skipped_roots: std::collections::BTreeMap<String, String>,
    pub initialization_completed: bool,
    pub supervisor_stage: Arc<Mutex<String>>,
    pub watcher_panics: u64,
    pub last_watcher_panic: Option<String>,
}

pub struct ResidentBlueprint {
    pub state: Arc<Mutex<ResidentBlueprintState>>,
    pub lifecycle: LifecycleControl,
    pub supervisor: Option<std::thread::JoinHandle<()>>,
    pub ledger_supervisor: Option<std::thread::JoinHandle<()>>,
}

pub static RESIDENT_BLUEPRINT: OnceLock<Mutex<Option<ResidentBlueprint>>> = OnceLock::new();

impl Drop for ResidentBlueprint {
    fn drop(&mut self) {
        if let Err(error) = self.stop_bounded(RESIDENT_SUPERVISOR_STOP_TIMEOUT) {
            stderr_line!("resident Blueprint stop failed: {error}");
        }
    }
}

impl ResidentBlueprint {
    pub fn stop_bounded(&mut self, timeout: Duration) -> Result<(), String> {
        if let Ok(state) = self.state.lock() {
            state.cancellation.cancel();
        }
        self.lifecycle.request_drain(Some("resident_runtime_exit"));
        if let Some(supervisor) = self.supervisor.as_ref() {
            if !wait_for_thread_exit(supervisor, timeout) {
                let stage = match self.state.lock() {
                    Ok(state) => supervisor_stage(&state.supervisor_stage),
                    Err(_) => "state_unavailable".to_owned(),
                };
                crate::lifecycle_log::emit(serde_json::json!({
                    "event": "resident_blueprint_supervisor_stop_timeout",
                    "stage": stage,
                    "timeoutMs": timeout.as_millis() as u64,
                }));
                return Err(format!(
                    "resident Blueprint supervisor drain timeout; singleton retained (supervisor stage at timeout: {stage})"
                ));
            }
        }
        if let Some(supervisor) = self.supervisor.take() {
            supervisor
                .join()
                .map_err(|_| "resident Blueprint supervisor panicked while draining".to_string())?;
        }
        if let Some(ledger) = self.ledger_supervisor.as_ref() {
            if !wait_for_thread_exit(ledger, timeout) {
                crate::lifecycle_log::emit(serde_json::json!({
                    "event": "resident_ledger_maintenance_stop_timeout",
                    "timeoutMs": timeout.as_millis() as u64,
                }));
                return Err(
                    "resident Ledger maintenance drain timeout; singleton retained".to_owned(),
                );
            }
        }
        if let Some(ledger) = self.ledger_supervisor.take() {
            ledger
                .join()
                .map_err(|_| "resident Ledger maintenance panicked while draining".to_string())?;
        }
        drain_resident_repositories(&self.state);
        Ok(())
    }
}
