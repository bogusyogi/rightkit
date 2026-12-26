//! A circuit breaker over run starts: too many starts in a minute or an hour trip it, and it stays
//! tripped, across restarts, until the host resets it.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::{now_ms, TaskError};

const BURST_WINDOW_MS: i64 = 60 * 1000;
const HOUR_MS: i64 = 60 * BURST_WINDOW_MS;

#[derive(Default, Deserialize, Serialize)]
struct State {
    starts: Vec<i64>,
    tripped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Admitted,
    Tripped,
}

/// The host names the state file at each call.
pub struct RunBreaker {
    gate: Mutex<()>,
    burst_runs: usize,
    hourly_runs: usize,
}

impl RunBreaker {
    pub const fn new(burst_runs: usize, hourly_runs: usize) -> RunBreaker {
        RunBreaker {
            gate: Mutex::new(()),
            burst_runs,
            hourly_runs,
        }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records a start at `now_ms` unless the breaker is or becomes tripped. An unreadable or
    /// unwritable state file is an error, never an admission.
    pub fn admit(&self, path: &Path, now_ms: i64) -> Result<Admission, String> {
        let _guard = self.lock();
        let _file = lock_file(path)?;
        let mut state = load(path)?;
        state
            .starts
            .retain(|at| now_ms.saturating_sub(*at) < HOUR_MS);
        let burst = state
            .starts
            .iter()
            .filter(|at| now_ms.saturating_sub(**at) < BURST_WINDOW_MS)
            .count();
        state.tripped |= burst >= self.burst_runs || state.starts.len() >= self.hourly_runs;
        if !state.tripped {
            state.starts.push(now_ms);
        }
        save(path, &state)?;
        Ok(if state.tripped {
            Admission::Tripped
        } else {
            Admission::Admitted
        })
    }

    /// [`RunBreaker::admit`] for a run that starts now; `paused` tells the owner that runs are paused.
    pub fn admit_run(&self, path: &Path, paused: &str) -> Result<(), TaskError> {
        match self.admit(path, now_ms()) {
            Ok(Admission::Admitted) => Ok(()),
            Ok(Admission::Tripped) => Err(TaskError::new("breaker_open", paused)),
            Err(message) => Err(TaskError::new("breaker_unavailable", message)),
        }
    }

    /// An unreadable state file reads as tripped.
    pub fn tripped(&self, path: &Path) -> bool {
        let _guard = self.lock();
        load(path).map_or(true, |state| state.tripped)
    }

    pub fn reset(&self, path: &Path) -> Result<(), String> {
        let _guard = self.lock();
        let _file = lock_file(path)?;
        save(path, &State::default())
    }
}

/// An inter-process lock on a file that stays beside the state file, so two processes cannot both admit.
fn lock_file(path: &Path) -> Result<std::fs::File, String> {
    if let Some(dir) = path.parent() {
        rightkit_fs::ensure_private_dir(dir).map_err(|e| e.to_string())?;
    }
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(std::path::PathBuf::from(name))
        .map_err(|e| e.to_string())?;
    file.lock().map_err(|e| e.to_string())?;
    Ok(file)
}

fn load(path: &Path) -> Result<State, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(error) => Err(error.to_string()),
    }
}

fn save(path: &Path, state: &State) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        rightkit_fs::ensure_private_dir(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
    rightkit_fs::atomic_write_private(path, &bytes).map_err(|e| e.to_string())
}
