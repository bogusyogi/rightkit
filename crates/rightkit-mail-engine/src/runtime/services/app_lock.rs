// `services/app_lock.rs` — health mirror for the app-lock DB-open gate.

use rightkit_app_lock::{AppLockState, AppLockStatus};

use crate::runtime::health::ServiceHealth;
use crate::runtime::service::{RuntimeService, ServicePhase};

/// What a lock transition publishes (`app_lock_transition`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppLockMirror {
    Disabled,
    Locked,
    Unlocked,
}

/// Reports the lock status the shell last heard from the core.
pub struct AppLockService {
    status: Box<dyn Fn() -> Option<AppLockStatus> + Send + Sync>,
}

impl AppLockService {
    pub fn new(status: impl Fn() -> Option<AppLockStatus> + Send + Sync + 'static) -> Self {
        Self {
            status: Box::new(status),
        }
    }
}

fn health_of(status: Option<AppLockStatus>) -> ServiceHealth {
    let (phase, last_error) = match status {
        None => (ServicePhase::Unwired, None),
        Some(status) => match status.state {
            AppLockState::Disabled | AppLockState::Unlocked => (ServicePhase::Idle, None),
            AppLockState::Locked => (ServicePhase::Running, None),
            AppLockState::Unavailable => (ServicePhase::Degraded, status.reason),
        },
    };
    ServiceHealth {
        name: "app_lock",
        phase: phase.as_str(),
        last_success_ms: None,
        last_error_ms: None,
        last_error,
        timings: Default::default(),
    }
}

impl RuntimeService for AppLockService {
    fn name(&self) -> &'static str {
        "app_lock"
    }

    fn health_snapshot(&self) -> ServiceHealth {
        health_of((self.status)())
    }
}
