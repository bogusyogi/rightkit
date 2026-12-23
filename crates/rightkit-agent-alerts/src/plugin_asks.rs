//! Keeping the chat plugin installed in the assistants on this computer, and asking the owner once
//! where an assistant needs a yes. The host runs `<app> chat plugins ... --json`, words the card
//! and keeps the records; this module reads the answers, decides when to run and whom to ask.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

/// What the watch asks of its host.
pub trait PluginHost: Sync {
    /// Whether the owner has keeping the plugin installed switched on.
    fn enabled(&self) -> bool;
    /// Runs the host's command line with `args` and returns what it printed.
    fn run(&self, args: &[&str]) -> Option<Vec<u8>>;
    /// Shows the question for `harness`, or takes it down.
    fn ask(&self, harness: Option<&str>);
    /// The command gave nothing, or nothing readable.
    fn pass_failed(&self, unreadable: bool);
    fn installed(&self, harness: &str, state: &str);
    fn install_failed(&self, harness: &str, note: &str);
}

#[derive(Default)]
struct State {
    closed: Vec<String>,
    asking: Option<String>,
}

pub struct PluginAsks {
    state: Mutex<State>,
}

impl Default for PluginAsks {
    fn default() -> Self {
        Self::new()
    }
}

/// The state the answer of an allow or decline gives for `harness`.
pub fn answer_state(output: &[u8], harness: &str) -> Option<String> {
    serde_json::from_slice::<Value>(output)
        .ok()?
        .get("harnesses")?
        .as_array()?
        .iter()
        .find(|row| row["harness"].as_str() == Some(harness))
        .and_then(|row| row["state"].as_str().map(String::from))
}

impl PluginAsks {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                closed: Vec::new(),
                asking: None,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs a pass every `interval` until the sender of `wake` is gone; a wake after the switch
    /// changed runs one at once. Switching on forgets what was closed and declined.
    pub fn watch(&self, host: &dyn PluginHost, wake: &Receiver<()>, interval: Duration) {
        let mut was_on = host.enabled();
        let mut next = Instant::now();
        loop {
            if Instant::now() >= next {
                if host.enabled() {
                    self.pass(host);
                } else {
                    self.withdraw(host);
                }
                next = Instant::now() + interval;
            }
            match wake.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(()) => {
                    let on = host.enabled();
                    if on == was_on {
                        continue;
                    }
                    was_on = on;
                    if on {
                        self.state().closed.clear();
                        let _ = host.run(&[
                            "chat",
                            "plugins",
                            "--reset-declined",
                            "--status",
                            "--json",
                        ]);
                    }
                    next = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn pass(&self, host: &dyn PluginHost) {
        let Some(out) = host.run(&["chat", "plugins", "--json"]) else {
            host.pass_failed(false);
            return;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&out) else {
            host.pass_failed(true);
            return;
        };
        for row in value["harnesses"].as_array().into_iter().flatten() {
            let harness = row["harness"].as_str().unwrap_or("");
            let result = row["state"].as_str().unwrap_or("");
            if row["action"].as_str() == Some("changed") {
                host.installed(harness, result);
            }
            if result == "failed" {
                host.install_failed(harness, row["note"].as_str().unwrap_or(""));
            }
        }
        let pending: Vec<String> = value["approvalPending"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|h| h.as_str().map(String::from))
            .collect();
        self.consider(host, &pending);
    }

    fn consider(&self, host: &dyn PluginHost, pending: &[String]) {
        let mut state = self.state();
        let next = pending.iter().find(|h| !state.closed.contains(h)).cloned();
        match (next, state.asking.is_some()) {
            (Some(harness), false) => {
                state.asking = Some(harness.clone());
                drop(state);
                host.ask(Some(&harness));
            }
            (None, true) => {
                state.asking = None;
                drop(state);
                host.ask(None);
            }
            _ => {}
        }
    }

    fn withdraw(&self, host: &dyn PluginHost) {
        if self.state().asking.take().is_some() {
            host.ask(None);
        }
    }

    /// The assistant whose question is up.
    pub fn asking(&self) -> Option<String> {
        self.state().asking.clone()
    }

    /// Takes the question down without an answer; it is not asked again until the switch is
    /// turned off and on.
    pub fn close(&self, host: &dyn PluginHost) {
        {
            let mut state = self.state();
            let Some(harness) = state.asking.take() else {
                return;
            };
            state.closed.push(harness);
        }
        host.ask(None);
    }

    /// Takes the question down and returns the assistant it was about, for the host to run the
    /// allow or decline command with.
    pub fn answered(&self, host: &dyn PluginHost) -> Option<String> {
        let harness = self.state().asking.take()?;
        host.ask(None);
        Some(harness)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Host(Mutex<Vec<Option<String>>>);

    impl PluginHost for Host {
        fn enabled(&self) -> bool {
            true
        }
        fn run(&self, _args: &[&str]) -> Option<Vec<u8>> {
            Some(br#"{"approvalPending":["muse"]}"#.to_vec())
        }
        fn ask(&self, harness: Option<&str>) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(harness.map(String::from));
        }
        fn pass_failed(&self, _unreadable: bool) {}
        fn installed(&self, _harness: &str, _state: &str) {}
        fn install_failed(&self, _harness: &str, _note: &str) {}
    }

    #[test]
    fn a_closed_question_is_not_asked_again() {
        let host = Host(Mutex::new(Vec::new()));
        let asks = PluginAsks::new();
        asks.pass(&host);
        asks.pass(&host);
        asks.close(&host);
        asks.pass(&host);
        let shown = host.0.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(*shown, [Some("muse".to_string()), None]);
    }

    #[test]
    fn the_answer_names_the_state_of_the_assistant_asked_about() {
        let out = br#"{"harnesses":[{"harness":"muse","state":"installed"}]}"#;
        assert_eq!(answer_state(out, "muse").as_deref(), Some("installed"));
        assert_eq!(answer_state(out, "other"), None);
    }
}
