//! A circuit breaker over run starts: too many starts in a minute or an hour trip it, and it stays
//! tripped, across restarts, until the host resets it.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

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

    /// An unreadable state file reads as tripped.
    pub fn tripped(&self, path: &Path) -> bool {
        let _guard = self.lock();
        load(path).map_or(true, |state| state.tripped)
    }

    pub fn reset(&self, path: &Path) -> Result<(), String> {
        let _guard = self.lock();
        save(path, &State::default())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn state_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("breaker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("breaker.json")
    }

    #[test]
    fn a_burst_trips_until_reset() {
        let path = state_file("burst");
        let breaker = RunBreaker::new(2, 10);
        assert_eq!(breaker.admit(&path, 1_000), Ok(Admission::Admitted));
        assert_eq!(breaker.admit(&path, 1_001), Ok(Admission::Admitted));
        assert_eq!(breaker.admit(&path, 1_002), Ok(Admission::Tripped));
        assert_eq!(
            breaker.admit(&path, 1_000 + 2 * HOUR_MS),
            Ok(Admission::Tripped)
        );
        assert!(breaker.tripped(&path));
        assert_eq!(breaker.reset(&path), Ok(()));
        assert!(!breaker.tripped(&path));
    }

    #[test]
    fn the_hourly_limit_counts_spaced_starts() {
        let path = state_file("hour");
        let breaker = RunBreaker::new(5, 2);
        assert_eq!(breaker.admit(&path, 0), Ok(Admission::Admitted));
        assert_eq!(
            breaker.admit(&path, 2 * BURST_WINDOW_MS),
            Ok(Admission::Admitted)
        );
        assert_eq!(
            breaker.admit(&path, 4 * BURST_WINDOW_MS),
            Ok(Admission::Tripped)
        );
    }

    #[test]
    fn an_unreadable_state_file_admits_nothing() {
        let path = state_file("bad");
        assert!(rightkit_fs::ensure_private_dir(path.parent().unwrap_or(&path)).is_ok());
        assert!(std::fs::write(&path, b"not json").is_ok());
        let breaker = RunBreaker::new(5, 5);
        assert!(breaker.admit(&path, 0).is_err());
        assert!(breaker.tripped(&path));
    }
}
