//! Group 10, lock and key (engine-split Move 4): `ui.set_lock`,
//! `ui.lock_generation`, `ui.set_lock_enabled` and (Move 8) `ui.lock_status`.
//! (`ui.rotate_key` is `maintenance::ROTATE_DB_KEY`.)
//!
//! `ui.lock_status` is the read the shell's `app_lock_status` poll makes. In process mode the
//! shell's own `AppState` never changes after start-up, so the status has to come from the
//! engine that owns the lock runtime. It reads one leaf mutex and touches no database handle,
//! so it answers while locked and while a transition holds the gate.
//!
//! The shell runs the OS verification (it needs the window handle) and tells
//! the engine the outcome. The engine half opens, locks and flips the enabled
//! flag under the transition gate, exactly as `app_lock_transition` always
//! did. Nothing here verifies the user, probes Windows Hello or Touch ID, or
//! names a window-toolkit type: `transition::EngineEnv` has no such hook, and
//! `lock_tests` scans this file for them.
//!
//! Generation: an unlock captures `ui.lock_generation` BEFORE it prompts and
//! passes it back with its outcome. A lock, enable or disable in between has
//! bumped it, so the stale unlock leaves the newer state alone.
//!
//! The key never crosses this surface: the open hook reads it from the
//! credential store itself (`held::open_database`).

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::app_lock_transition::{self as transition, EngineEnv, Opened};
use crate::runtime::events::RuntimeEvent;
use crate::runtime::services::app_lock::AppLockMirror;

pub const SET_LOCK: &str = "ui.set_lock";
pub const LOCK_GENERATION: &str = "ui.lock_generation";
pub const SET_LOCK_ENABLED: &str = "ui.set_lock_enabled";
pub(crate) const LOCK_STATUS: &str = "ui.lock_status";

/// What the shell asks for. `Unlocked` and `Canceled` carry the generation the
/// shell read before it prompted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum LockRequest {
    Locked,
    Unlocked { generation: u64 },
    Canceled { generation: u64 },
}

#[derive(Deserialize)]
struct EnabledParams {
    enabled: bool,
}

type OpenFn = Arc<dyn Fn() -> Result<Opened, String> + Send + Sync>;

/// The effects the engine half needs from outside: the credential-store flag,
/// the database open and the health-service mirror. Defaults are the real ones;
/// tests install fakes so nothing touches real app data.
#[derive(Clone)]
pub struct LockHooks {
    pub(crate) is_enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    pub(crate) set_enabled: Arc<dyn Fn(bool) -> Result<(), String> + Send + Sync>,
    pub(crate) open: OpenFn,
    pub(crate) service_mirror: Arc<dyn Fn(AppLockMirror) + Send + Sync>,
}

impl LockHooks {
    /// Credential store, real data folder, no service mirror (the shell adds one).
    pub fn live() -> Self {
        Self {
            is_enabled: Arc::new(crate::app_lock_transition::is_enabled),
            set_enabled: Arc::new(crate::app_lock_transition::set_enabled_secret),
            open: Arc::new(|| {
                let opened = super::held::open_database()?;
                crate::agent::migrate_grants(&opened.conn);
                let reader = crate::db::open_read_pool(&opened.path);
                Ok(Opened {
                    conn: opened.conn,
                    path: opened.path,
                    reader,
                })
            }),
            service_mirror: Arc::new(|_| {}),
        }
    }
}

pub(super) fn methods() -> Vec<(&'static str, Handler)> {
    vec![
        (SET_LOCK, set_lock as Handler),
        (LOCK_GENERATION, lock_generation as Handler),
        (SET_LOCK_ENABLED, set_lock_enabled as Handler),
        (LOCK_STATUS, lock_status as Handler),
    ]
}

/// Run `f` with the engine-half hooks. A transition publishes to the event hub
/// (id-free: a bool) and to the health-service mirror.
fn with_env<R>(ctx: &EngineCtx, f: impl FnOnce(&EngineEnv<'_>) -> R) -> R {
    let hooks = ctx.lock_hooks();
    let is_enabled = || (hooks.is_enabled)();
    let set_enabled = |v: bool| (hooks.set_enabled)(v);
    let open = || (hooks.open)();
    let mirror = |m: AppLockMirror| {
        ctx.events().emit(RuntimeEvent::LockChanged {
            locked: matches!(m, AppLockMirror::Locked),
        });
        (hooks.service_mirror)(m);
    };
    let env = EngineEnv {
        is_enabled: &is_enabled,
        set_enabled: &set_enabled,
        open: &open,
        mirror: &mirror,
    };
    f(&env)
}

fn set_lock(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let request: LockRequest = parse(SET_LOCK, params)?;
    let state = ctx.state();
    finish(with_env(ctx, |env| match request {
        LockRequest::Locked => Ok(transition::engine_lock(state, env)),
        LockRequest::Unlocked { generation } => transition::complete_unlock(state, env, generation),
        LockRequest::Canceled { generation } => {
            Ok(transition::cancel_unlock(state, env, generation))
        }
    }))
}

fn lock_generation(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(Ok::<_, String>(ctx.state().transitions.current()))
}

/// The lock runtime's current status (enabled, state, available, reason).
fn lock_status(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let status = ctx
        .state()
        .app_lock
        .lock()
        .map(|runtime| runtime.status())
        .map_err(|_| EngineError::Failed("app lock runtime unavailable".into()))?;
    finish(Ok::<_, String>(status))
}

/// Apply an enable or disable the shell has already verified.
fn set_lock_enabled(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: EnabledParams = parse(SET_LOCK_ENABLED, params)?;
    let state = ctx.state();
    finish(with_env(ctx, |env| {
        transition::apply_enabled(state, env, p.enabled)
    }))
}
