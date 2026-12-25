//! Process-wide playback state: one session at a time, and the rebuild that replaces it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use rightkit_compose::native::OutputSpec;
use serde_json::Value;

use crate::error::{bad, internal, PreviewError};
use crate::session::Session;

#[derive(Default)]
pub struct Playback {
    session: Mutex<Option<Session>>,
    /// Counts every open as it starts and every close, so a slow open can tell it is out of date.
    asked: AtomicU64,
    /// The number of the open that made the current session.
    installed: AtomicU64,
    /// Serialises [`Playback::refresh`] rebuilds.
    refreshing: Mutex<()>,
}

impl Playback {
    fn lock(&self) -> Result<MutexGuard<'_, Option<Session>>, PreviewError> {
        self.session.lock().map_err(internal)
    }

    fn with<R>(&self, f: impl FnOnce(&mut Session) -> R) -> Result<R, PreviewError> {
        let mut guard = self.lock()?;
        let session = guard
            .as_mut()
            .ok_or_else(|| bad("no playback session is open"))?;
        Ok(f(session))
    }

    /// Numbers an open as it starts; hand the number to [`Playback::open`].
    pub fn ticket(&self) -> u64 {
        self.asked.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Whether no open or close came after `ticket`.
    fn is_latest(&self, ticket: u64) -> bool {
        self.asked.load(Ordering::SeqCst) == ticket
    }

    /// Makes `session` the open one and returns its status. An open overtaken by a later open or
    /// close drops its session and is refused.
    pub fn open(&self, ticket: u64, session: Session) -> Result<Value, PreviewError> {
        let meta = session.status(Instant::now());
        let mut guard = self.lock()?;
        if !self.is_latest(ticket) {
            return Err(bad("a later open or close replaced this playback_open"));
        }
        *guard = Some(session);
        self.installed.store(ticket, Ordering::SeqCst);
        Ok(meta)
    }

    pub fn close(&self) -> Result<(), PreviewError> {
        let mut guard = self.lock()?;
        self.asked.fetch_add(1, Ordering::SeqCst);
        *guard = None;
        Ok(())
    }

    pub fn status(&self) -> Result<Value, PreviewError> {
        self.with(|s| s.status(Instant::now()))
    }

    pub fn control(&self, cmd: &str, value: f64, value2: f64) -> Result<Value, PreviewError> {
        self.with(|s| s.control(cmd, value, value2))?
    }

    /// [`Session::due_frame`] of the open session.
    pub fn frame(&self) -> Result<Vec<u8>, PreviewError> {
        self.with(Session::due_frame)?
    }

    /// Replaces the open timeline session with the one `rebuild` makes at the same output size,
    /// and puts the playhead, loop, speed and play state back. For changes that do not move the
    /// timeline revision, such as a grade. Returns the new status, or `null` when no timeline
    /// session is open (or it was closed meanwhile): there is nothing to refresh.
    pub fn refresh(
        &self,
        rebuild: impl FnOnce(OutputSpec) -> Result<Session, PreviewError>,
    ) -> Result<Value, PreviewError> {
        // Refreshes run one at a time in call order, so the last change always wins:
        // an earlier, slower rebuild can never replace a newer one.
        let _serial = self.refreshing.lock().map_err(internal)?;
        // Read under one lock: which session is being rebuilt, and where it stands.
        let (seen, resume) = {
            let guard = self.lock()?;
            let resume = guard.as_ref().and_then(Session::resume);
            (self.installed.load(Ordering::SeqCst), resume)
        };
        let Some(resume) = resume else {
            return Ok(Value::Null);
        };
        let mut session = rebuild(resume.output)?;
        session.control("seek", resume.position_ms, 0.0)?;
        if let Some((start, end)) = resume.loop_ms {
            session.control("loop", start, end)?;
        }
        if (resume.speed - 1.0).abs() > f64::EPSILON {
            session.control("speed", resume.speed, 0.0)?;
        }
        let mut guard = self.lock()?;
        if guard.is_none() || self.installed.load(Ordering::SeqCst) != seen {
            // Closed, or another session opened, while the replacement was building.
            return Ok(Value::Null);
        }
        // Replacing drops the old session (and its audio) before the new one starts playing.
        *guard = Some(session);
        let Some(session) = guard.as_mut() else {
            return Ok(Value::Null);
        };
        if resume.playing {
            session.control("play", 0.0, 0.0)?;
        }
        Ok(session.status(Instant::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::Playback;

    #[test]
    fn a_later_open_or_close_overtakes_an_open() {
        let playback = Playback::default();
        let first = playback.ticket();
        assert!(playback.is_latest(first));
        let second = playback.ticket();
        assert!(!playback.is_latest(first));
        assert!(playback.is_latest(second));
        playback.close().unwrap();
        assert!(!playback.is_latest(second));
    }
}
