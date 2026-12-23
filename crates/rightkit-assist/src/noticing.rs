//! The host's noticing loop around [`crate::poll`]: one pass, a replay of one signal, the periodic
//! recheck of the stored facts and the thread that runs the passes.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rightkit_agent_engine_attention::inbox::NewInboxItem;

use crate::calendar_poll;
use crate::checks;
use crate::poll::{self, Counts, Outcome, Pass, PollHost};
use crate::state::AssistStore;

/// How a pass ended.
#[derive(Debug)]
pub struct PassEnd {
    pub calendar_error: Option<String>,
    pub save_error: Option<String>,
}

/// One mail pass and then one calendar pass. `Ok(None)` while the poll is paused. `mailed` is told
/// how the mail pass ended before the calendar is read; `sign_in` is the code that pauses the poll.
/// `Err` when the poll's state could not be read.
pub fn run_pass<H: PollHost, S: AssistStore>(
    host: &H,
    store: &S,
    dir: &Path,
    now: i64,
    sign_in: &str,
    mailed: impl FnOnce(&Result<Counts, String>),
) -> Result<Option<PassEnd>, String> {
    let state = poll::poll_read(dir)?;
    if state.pause_until > now {
        return Ok(None);
    }
    let mut pass = Pass::new(dir, state);
    pass.poll.last_poll_at = now;
    pass.poll.last_error = None;
    let mail = poll::poll_pass(host, store, &mut pass, now);
    mailed(&mail);
    match mail {
        Ok(counts) if !counts.incomplete => pass.poll.last_ok_at = now,
        Ok(_) => {}
        Err(code) => {
            if code == sign_in {
                poll::pause_for_sign_in(&mut pass, now);
            }
            pass.poll.last_error = Some(code);
        }
    }
    let mut calendar_error = None;
    if pass.poll.last_error.as_deref() != Some(sign_in) {
        if let Err(code) = calendar_poll::calendar_pass(host, store, &mut pass, now) {
            calendar_error = Some(code.clone());
            if pass.poll.last_error.is_none() {
                pass.poll.last_error = Some(code);
            }
        }
    }
    Ok(Some(PassEnd {
        calendar_error,
        save_error: poll::poll_save(dir, &pass.poll).err(),
    }))
}

#[derive(Debug)]
pub enum ReplayError {
    NotFound,
    /// The mail source's code for why the message could not be read again.
    Fetch(String),
    Storage(String),
}

pub struct Replayed {
    pub outcome: Outcome,
    pub save_error: Option<String>,
}

/// Reads one signal's message again and processes it under the current rules.
pub fn replay<H: PollHost, S: AssistStore>(
    host: &H,
    store: &S,
    dir: &Path,
    signal_id: &str,
    now: i64,
) -> Result<Replayed, ReplayError> {
    let signal = store
        .snapshot()
        .map_err(ReplayError::Storage)?
        .signals
        .get(signal_id)
        .cloned()
        .ok_or(ReplayError::NotFound)?;
    let mail = host.fetch(&signal.message_id).map_err(ReplayError::Fetch)?;
    let state = poll::poll_read(dir).map_err(ReplayError::Storage)?;
    let mut pass = Pass::new(dir, state);
    let outcome = poll::process(host, store, &mut pass, signal_id, &mail, now)
        .map_err(ReplayError::Storage)?;
    Ok(Replayed {
        outcome,
        save_error: poll::poll_save(dir, &pass.poll).err(),
    })
}

/// The recheck of every stored fact: once after each start, then every `every` seconds. The time of
/// the last one is kept in `<dir>/safety-recheck-at.txt`.
pub struct Recheck {
    done: AtomicBool,
    every: i64,
}

#[derive(Debug)]
pub struct Rechecked {
    pub facts: usize,
    pub findings: usize,
    pub mark_error: Option<String>,
}

impl Recheck {
    pub const fn new(every: i64) -> Recheck {
        Recheck {
            done: AtomicBool::new(false),
            every,
        }
    }

    pub fn due(&self, dir: &Path, now: i64) -> bool {
        if !self.done.load(Ordering::Relaxed) {
            return true;
        }
        std::fs::read_to_string(dir.join(MARK))
            .ok()
            .and_then(|text| text.trim().parse::<i64>().ok())
            .is_none_or(|last| now.saturating_sub(last) >= self.every)
    }

    /// Runs every check over the stored facts and hands each finding to `raise`.
    pub fn run<S: AssistStore>(
        &self,
        store: &S,
        dir: &Path,
        now: i64,
        raise: impl FnMut(NewInboxItem),
    ) -> Result<Rechecked, String> {
        let facts: Vec<_> = store.snapshot()?.facts.into_values().collect();
        let findings = checks::run_all(now, &facts);
        let count = findings.len();
        findings.into_iter().for_each(raise);
        self.done.store(true, Ordering::Relaxed);
        let mark_error =
            rightkit_fs::atomic_write_private(&dir.join(MARK), now.to_string().as_bytes())
                .err()
                .map(|e| e.to_string());
        Ok(Rechecked {
            facts: facts.len(),
            findings: count,
            mark_error,
        })
    }
}

const MARK: &str = "safety-recheck-at.txt";

fn sleep_for(span: Duration, stop: &AtomicBool) {
    let end = Instant::now() + span;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        rightkit_wait::named("assist noticing pause").settle(Duration::from_secs(1));
    }
}

/// Starts the pass thread: `delay`, then `pass` and `every` in turn until `stop` is set. A panic in
/// `pass` calls `panicked` and the loop goes on.
pub fn spawn(
    name: &str,
    stop: &'static AtomicBool,
    delay: Duration,
    every: Duration,
    pass: impl Fn() + Send + 'static,
    panicked: fn(),
) -> std::io::Result<()> {
    stop.store(false, Ordering::Relaxed);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            sleep_for(delay, stop);
            while !stop.load(Ordering::Relaxed) {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(&pass)).is_err() {
                    panicked();
                }
                sleep_for(every, stop);
            }
        })
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll::tests::{dir, state, FakeMail};
    use crate::state::MemoryAssistStore;

    #[test]
    fn an_incomplete_pass_does_not_move_the_last_good_time() {
        let held_back = FakeMail {
            stale: false,
            listed: 1,
            reconcile_error: None,
            fetch_error: "google_unavailable",
        };
        let from_baseline = FakeMail {
            stale: true,
            listed: 0,
            reconcile_error: Some(poll::RECONCILE_UNSUPPORTED),
            fetch_error: "google_unavailable",
        };
        for (name, host) in [("held", held_back), ("baseline", from_baseline)] {
            let dir = dir(name);
            assert!(poll::poll_save(&dir, &state()).is_ok());
            let store = MemoryAssistStore::default();
            let end = run_pass(&host, &store, &dir, 2000, "google_sign_in_again", |_| {});
            assert!(end.is_ok());
            assert!(matches!(poll::poll_read(&dir), Ok(poll) if poll.last_ok_at == 1000));
        }
    }
}
