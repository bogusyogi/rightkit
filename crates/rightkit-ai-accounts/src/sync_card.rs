//! The running chat sync behind a card: one press at a time, the number of files the command says
//! it changed, and a result shown for a while and then cleared. The host runs the command.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rightkit_launcher::json::{self, Value};

/// What the card shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Running,
    Synced(u64),
    Nothing,
    Failed,
}

/// What the sync asks of its host.
pub trait SyncHost: Sync {
    /// Runs the host's command line with `args` and returns what it printed.
    fn run(&self, args: &[&str]) -> Option<Vec<u8>>;
    /// The card changed.
    fn changed(&self);
    /// A run ended in `result`.
    fn ended(&self, result: &Phase);
}

/// The host's command and limits.
#[derive(Clone, Copy, Debug)]
pub struct SyncConfig {
    /// The command line that syncs and prints `{"result":{"files_changed":n}}`.
    pub args: &'static [&'static str],
    pub output_max_bytes: usize,
    pub result_shown: Duration,
    pub thread_name: &'static str,
}

pub struct SyncCard<H: SyncHost + 'static> {
    host: H,
    config: SyncConfig,
    /// The phase and the number of the run it belongs to.
    state: Mutex<(Phase, u64)>,
}

impl<H: SyncHost + 'static> SyncCard<H> {
    pub const fn new(host: H, config: SyncConfig) -> Self {
        Self {
            host,
            config,
            state: Mutex::new((Phase::Idle, 0)),
        }
    }

    fn state(&self) -> MutexGuard<'_, (Phase, u64)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn phase(&self) -> Phase {
        self.state().0
    }

    fn set(&self, phase: Phase) {
        self.state().0 = phase;
        self.host.changed();
    }

    /// Syncs in the background; ignored while a run is going.
    pub fn start(&'static self) {
        let run = {
            let mut state = self.state();
            if state.0 == Phase::Running {
                return;
            }
            *state = (Phase::Running, state.1 + 1);
            state.1
        };
        self.host.changed();
        let spawned = std::thread::Builder::new()
            .name(self.config.thread_name.into())
            .spawn(move || {
                let result = match self.copied() {
                    Some(0) => Phase::Nothing,
                    Some(count) => Phase::Synced(count),
                    None => Phase::Failed,
                };
                self.host.ended(&result);
                self.set(result);
                rightkit_wait::named("claude sync result shown").settle(self.config.result_shown);
                let mut state = self.state();
                if *state == (result, run) {
                    state.0 = Phase::Idle;
                    drop(state);
                    self.host.changed();
                }
            });
        if spawned.is_err() {
            self.set(Phase::Failed);
        }
    }

    fn copied(&self) -> Option<u64> {
        let printed = self.host.run(self.config.args)?;
        json::parse(&printed, self.config.output_max_bytes)?
            .get("result")?
            .get("files_changed")
            .and_then(Value::as_f64)
            .filter(|count| *count >= 0.0)
            .map(|count| count as u64)
    }
}
