//! One status line for a helper the engine or the hub runs, and a watch that reports only its
//! changes. The host answers the questions and words the states.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// What the status asks of its host.
pub trait HelperStatusHost: Sync {
    fn installed(&self) -> bool;
    /// Whether the host's own engine is the one running the helper.
    fn engine_owns(&self) -> bool;
    /// What the running engine says of the helper.
    fn engine_report(&self) -> Option<String>;
    /// The services the hub runs; `None` when there is no hub.
    fn hub_report(&self) -> Option<String>;
    /// The engine is being held back from starting.
    fn engine_held(&self) -> bool;
    /// Nothing is known of the engine yet.
    fn engine_unknown(&self) -> bool;
    fn log(&self, event: &str, fields: &[(&str, &str)]);
    /// The watched status changed.
    fn changed(&self);
}

/// The status texts.
#[derive(Clone, Copy, Debug)]
pub struct StatusWords {
    pub not_installed: &'static str,
    pub engine: &'static str,
    pub hub: &'static str,
    pub starting: &'static str,
    pub down: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct HelperStatusConfig {
    pub words: StatusWords,
    pub tick: Duration,
    /// How long after watching starts an absent engine still counts as starting.
    pub grace: Duration,
    pub thread_name: &'static str,
    /// What the wait between looks is called.
    pub wait_name: &'static str,
    pub down_event: &'static str,
    pub recovered_event: &'static str,
    pub failed_event: &'static str,
}

pub struct HelperStatus<H: HelperStatusHost + 'static> {
    host: H,
    config: HelperStatusConfig,
    watching: AtomicBool,
    since: OnceLock<Instant>,
    last: Mutex<String>,
}

impl<H: HelperStatusHost + 'static> HelperStatus<H> {
    pub const fn new(host: H, config: HelperStatusConfig) -> Self {
        Self {
            host,
            config,
            watching: AtomicBool::new(false),
            since: OnceLock::new(),
            last: Mutex::new(String::new()),
        }
    }

    pub fn status(&self) -> String {
        let words = self.config.words;
        if !self.host.installed() {
            return words.not_installed.to_string();
        }
        if self.host.engine_owns() {
            return self
                .host
                .engine_report()
                .unwrap_or_else(|| words.engine.to_string());
        }
        if let Some(hub) = self.host.hub_report() {
            return if hub.is_empty() {
                words.hub.to_string()
            } else {
                hub
            };
        }
        let starting = self.host.engine_held()
            || self
                .since
                .get()
                .is_none_or(|at| at.elapsed() < self.config.grace)
            || self.host.engine_unknown();
        if starting {
            words.starting.to_string()
        } else {
            words.down.to_string()
        }
    }

    /// Starts the watch, once for the life of the process.
    pub fn watch(&'static self) {
        if self.watching.swap(true, Ordering::Relaxed) {
            return;
        }
        self.since.get_or_init(Instant::now);
        let spawned = std::thread::Builder::new()
            .name(self.config.thread_name.into())
            .spawn(move || loop {
                self.tick();
                rightkit_wait::named(self.config.wait_name).settle(self.config.tick);
            });
        if let Err(error) = spawned {
            self.host.log(
                self.config.failed_event,
                &[("reason", error.to_string().as_str())],
            );
        }
    }

    fn tick(&self) {
        let now = self.status();
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if *last != now {
            let down = self.config.words.down;
            if now == down {
                self.host.log(self.config.down_event, &[]);
            } else if *last == down {
                self.host.log(self.config.recovered_event, &[]);
            }
            *last = now;
            self.host.changed();
        }
    }
}
