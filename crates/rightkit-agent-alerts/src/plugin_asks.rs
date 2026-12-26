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

/// Allows or declines the plugin for `harness` through the host's command line and returns the
/// state it answers with.
pub fn run_answer(host: &dyn PluginHost, harness: &str, allow: bool) -> Option<String> {
    let flag = if allow { "--allow" } else { "--decline" };
    answer_state(
        &host.run(&["chat", "plugins", flag, harness, "--json"])?,
        harness,
    )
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

    /// Waits `first_delay`, then runs a pass every `interval` until the sender of `wake` is gone;
    /// a wake after the switch changed runs one at once. Switching on forgets what was closed and
    /// declined.
    pub fn watch(
        &self,
        host: &dyn PluginHost,
        wake: &Receiver<()>,
        first_delay: Duration,
        interval: Duration,
    ) {
        rightkit_wait::named("chat plugins first pass").settle(first_delay);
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
    use std::collections::VecDeque;
    use std::sync::mpsc::{self, Sender};

    const FAR: Duration = Duration::from_secs(600);

    #[derive(Default)]
    struct Host {
        switch: Mutex<VecDeque<bool>>,
        replies: Mutex<VecDeque<Option<&'static str>>>,
        events: Mutex<Vec<String>>,
        ran_at: Mutex<Vec<Instant>>,
        hang_up: Mutex<Option<(usize, Sender<()>)>>,
    }

    fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
        value.lock().unwrap_or_else(PoisonError::into_inner)
    }

    impl Host {
        fn replying(replies: &[Option<&'static str>]) -> Self {
            let host = Self::default();
            lock(&host.switch).push_back(true);
            lock(&host.replies).extend(replies.iter().copied());
            host
        }

        fn switching(self, reads: &[bool]) -> Self {
            *lock(&self.switch) = reads.iter().copied().collect();
            self
        }

        fn record(&self, event: String) {
            lock(&self.events).push(event);
        }

        fn taken(&self) -> Vec<String> {
            std::mem::take(&mut *lock(&self.events))
        }
    }

    impl PluginHost for Host {
        fn enabled(&self) -> bool {
            let mut reads = lock(&self.switch);
            if reads.len() > 1 {
                reads.pop_front() == Some(true)
            } else {
                reads.front() == Some(&true)
            }
        }
        fn run(&self, args: &[&str]) -> Option<Vec<u8>> {
            self.record(format!("run {}", args.join(" ")));
            let runs = {
                let mut ran_at = lock(&self.ran_at);
                ran_at.push(Instant::now());
                ran_at.len()
            };
            let mut hang_up = lock(&self.hang_up);
            if hang_up.as_ref().is_some_and(|(after, _)| runs >= *after) {
                *hang_up = None;
            }
            let mut replies = lock(&self.replies);
            let reply = if replies.len() > 1 {
                replies.pop_front().flatten()
            } else {
                replies.front().copied().flatten()
            };
            reply.map(|text| text.as_bytes().to_vec())
        }
        fn ask(&self, harness: Option<&str>) {
            self.record(format!("ask {}", harness.unwrap_or("-")));
        }
        fn pass_failed(&self, unreadable: bool) {
            self.record(format!("pass_failed {unreadable}"));
        }
        fn installed(&self, harness: &str, state: &str) {
            self.record(format!("installed {harness} {state}"));
        }
        fn install_failed(&self, harness: &str, note: &str) {
            self.record(format!("install_failed {harness} {note}"));
        }
    }

    const PASS: &str = "run chat plugins --json";
    const ONE: &str = r#"{"approvalPending":["muse"]}"#;
    const TWO: &str = r#"{"approvalPending":["muse","other"]}"#;
    const NONE: &str = r#"{"approvalPending":[]}"#;

    fn woken_once() -> Receiver<()> {
        let (tx, rx) = mpsc::channel();
        assert!(tx.send(()).is_ok());
        rx
    }

    #[test]
    fn one_question_is_up_at_a_time_and_comes_down_when_nothing_waits() {
        let host = Host::replying(&[
            Some(ONE),
            Some(r#"{"approvalPending":["other"]}"#),
            Some(NONE),
            Some(NONE),
        ]);
        let asks = PluginAsks::new();
        asks.pass(&host);
        assert_eq!(host.taken(), [PASS, "ask muse"]);
        asks.pass(&host);
        assert_eq!(host.taken(), [PASS]);
        assert_eq!(asks.asking().as_deref(), Some("muse"));
        asks.pass(&host);
        assert_eq!(host.taken(), [PASS, "ask -"]);
        asks.pass(&host);
        assert_eq!(host.taken(), [PASS]);
    }

    #[test]
    fn a_closed_question_is_not_asked_again_and_the_next_one_is() {
        let host = Host::replying(&[Some(TWO)]);
        let asks = PluginAsks::new();
        asks.close(&host);
        assert_eq!(host.taken(), [""; 0]);
        asks.pass(&host);
        asks.close(&host);
        assert_eq!(host.taken(), [PASS, "ask muse", "ask -"]);
        asks.pass(&host);
        assert_eq!(host.taken(), [PASS, "ask other"]);
    }

    #[test]
    fn an_answer_takes_the_question_down_before_its_command_runs() {
        let host = Host::replying(&[
            Some(ONE),
            Some(r#"{"harnesses":[{"harness":"muse","state":"installed"}]}"#),
        ]);
        let asks = PluginAsks::new();
        assert_eq!(asks.answered(&host), None);
        asks.pass(&host);
        assert_eq!(asks.answered(&host).as_deref(), Some("muse"));
        assert_eq!(asks.answered(&host), None);
        assert_eq!(
            run_answer(&host, "muse", true).as_deref(),
            Some("installed")
        );
        assert_eq!(run_answer(&host, "other", false), None);
        assert_eq!(
            host.taken(),
            [
                PASS,
                "ask muse",
                "ask -",
                "run chat plugins --allow muse --json",
                "run chat plugins --decline other --json",
            ]
        );
    }

    #[test]
    fn an_answer_with_no_readable_state_gives_none() {
        for reply in [None, Some("no"), Some("{}"), Some(r#"{"harnesses":[]}"#)] {
            let host = Host::replying(&[reply]);
            assert_eq!(run_answer(&host, "muse", true), None);
        }
    }

    #[test]
    fn a_failed_pass_is_reported_and_leaves_the_question_up() {
        let host = Host::replying(&[Some(ONE), None, Some("not json")]);
        let asks = PluginAsks::new();
        asks.pass(&host);
        host.taken();
        asks.pass(&host);
        asks.pass(&host);
        assert_eq!(
            host.taken(),
            [PASS, "pass_failed false", PASS, "pass_failed true"]
        );
        assert_eq!(asks.asking().as_deref(), Some("muse"));
    }

    #[test]
    fn changed_and_failed_rows_are_reported() {
        let host = Host::replying(&[Some(
            r#"{"harnesses":[
                {"harness":"claude","state":"installed","action":"changed"},
                {"harness":"codex","state":"failed","note":"denied"},
                {"harness":"muse","state":"installed"}]}"#,
        )]);
        PluginAsks::new().pass(&host);
        assert_eq!(
            host.taken(),
            [
                PASS,
                "installed claude installed",
                "install_failed codex denied"
            ]
        );
    }

    #[test]
    fn the_first_pass_waits_for_the_first_delay() {
        let host = Host::replying(&[Some(NONE)]);
        let (_, rx) = mpsc::channel();
        let delay = Duration::from_millis(50);
        let started = Instant::now();
        PluginAsks::new().watch(&host, &rx, delay, FAR);
        assert!(lock(&host.ran_at).iter().all(|at| *at - started >= delay));
        assert_eq!(host.taken(), [PASS]);
    }

    #[test]
    fn the_pass_repeats_after_the_interval() {
        let host = Host::replying(&[Some(NONE)]);
        let (tx, rx) = mpsc::channel();
        *lock(&host.hang_up) = Some((2, tx));
        let interval = Duration::from_millis(20);
        PluginAsks::new().watch(&host, &rx, Duration::ZERO, interval);
        let ran_at = lock(&host.ran_at).clone();
        assert_eq!(ran_at.len(), 2);
        assert!(ran_at[1] - ran_at[0] >= interval);
    }

    #[test]
    fn a_wake_with_the_switch_unchanged_runs_nothing() {
        let host = Host::replying(&[Some(NONE)]);
        PluginAsks::new().watch(&host, &woken_once(), Duration::ZERO, FAR);
        assert_eq!(host.taken(), [PASS]);
    }

    #[test]
    fn switching_off_takes_the_question_down_at_once() {
        let host = Host::replying(&[Some(ONE)]).switching(&[true, true, false]);
        let asks = PluginAsks::new();
        asks.watch(&host, &woken_once(), Duration::ZERO, FAR);
        assert_eq!(host.taken(), [PASS, "ask muse", "ask -"]);
        assert_eq!(asks.asking(), None);
    }

    #[test]
    fn switching_on_forgets_what_was_closed_and_declined_then_asks_at_once() {
        let host = Host::replying(&[Some(ONE)]);
        let asks = PluginAsks::new();
        asks.pass(&host);
        asks.close(&host);
        host.taken();
        let host = host.switching(&[false, false, true]);
        asks.watch(&host, &woken_once(), Duration::ZERO, FAR);
        assert_eq!(
            host.taken(),
            [
                "run chat plugins --reset-declined --status --json",
                PASS,
                "ask muse",
            ]
        );
    }
}
