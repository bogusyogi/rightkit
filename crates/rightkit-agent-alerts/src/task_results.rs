//! Follows the task journal's events for the tasks one origin started: which acting task is
//! running, and how each finished one ended. The host reaches the engine, words the outcomes and
//! draws the cards.

use rightkit_daemon::event_follow::{EventFollow, Retry};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

const TOPICS: [&str; 6] = [
    "task.succeeded",
    "task.failed",
    "task.cancelled",
    "task.uncertain",
    "task.running",
    "task.waiting-user",
];

#[derive(Clone, Copy, Debug)]
pub struct FollowConfig {
    pub thread: &'static str,
    pub stop_thread: &'static str,
    /// What the follow thread's sleep is waiting for.
    pub wait: &'static str,
    /// The pause before each subscription and after each failed frame.
    pub poll_every: Duration,
    pub tries: usize,
    /// How many finished task ids are remembered.
    pub seen_max: usize,
    pub origin: &'static str,
    /// The task kinds whose results are told.
    pub kinds: &'static [&'static str],
    /// The kind that shows as running.
    pub acting_kind: &'static str,
    pub not_signed_in: &'static str,
    pub excerpt_chars: usize,
    pub status_method: &'static str,
    pub result_method: &'static str,
    pub stop_method: &'static str,
}

/// Why a call to the engine failed.
pub trait EngineFailure {
    /// The code and message of a request the engine refused; `None` when it may work later.
    fn refusal(&self) -> Option<(&str, &str)>;
    fn reason(&self) -> String;
}

/// How a finished task ended. Texts are one line and may be empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The person stopped it.
    Stopped,
    Succeeded {
        /// It was of the acting kind.
        acted: bool,
        text: String,
    },
    NotSignedIn,
    Failed {
        /// A status other than `failed`, where the result states one.
        status: Option<String>,
        reason: String,
    },
}

/// What went wrong, for the host's log.
#[derive(Clone, Copy, Debug)]
pub enum Problem<'a> {
    ThreadNotStarted(&'a str),
    Events(&'a str),
    Event(&'a str),
    Refused { code: &'a str, reason: &'a str },
    Stop(&'a str),
    StopThreadNotStarted,
}

pub trait TaskHost: Sync {
    type Failure: EngineFailure;

    /// Whether the engine is there to subscribe to.
    fn attached(&self) -> bool;
    fn subscribe(
        &self,
        params: Value,
        on_frame: &mut dyn FnMut(&Value),
    ) -> Result<(), Self::Failure>;
    fn call(&self, method: &str, params: Value) -> Result<Value, Self::Failure>;
    fn notifications(&self) -> bool;
    /// The display text of `text`, cut to `limit` characters, lines kept.
    fn excerpt(&self, text: &str, limit: usize) -> String;
    /// Shows the running card, as stopping or not; `None` takes it down.
    fn run_card(&self, stopping: Option<bool>);
    fn answer(&self, outcome: Outcome);
    fn problem(&self, problem: Problem<'_>);
}

pub struct TaskFollower {
    config: FollowConfig,
    started: AtomicBool,
    running: Mutex<Option<String>>,
}

impl TaskFollower {
    pub const fn new(config: FollowConfig) -> Self {
        Self {
            config,
            started: AtomicBool::new(false),
            running: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<String>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether an acting task is running.
    pub fn running(&self) -> bool {
        self.lock().is_some()
    }

    /// Starts the follow thread, once.
    pub fn start<H: TaskHost>(&'static self, host: &'static H) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name(self.config.thread.into())
            .spawn(move || self.run(host));
        if let Err(error) = spawned {
            host.problem(Problem::ThreadNotStarted(&error.to_string()));
        }
    }

    /// Shows the card as stopping and asks the engine to stop, on a thread of its own.
    pub fn stop<H: TaskHost>(&'static self, host: &'static H) {
        host.run_card(Some(true));
        let method = self.config.stop_method;
        let spawned = std::thread::Builder::new()
            .name(self.config.stop_thread.into())
            .spawn(move || {
                if let Err(failure) = host.call(method, json!({})) {
                    host.problem(Problem::Stop(&failure.reason()));
                }
            });
        if spawned.is_err() {
            host.problem(Problem::StopThreadNotStarted);
        }
    }

    /// Takes the running card down.
    pub fn dismiss<H: TaskHost>(&self, host: &H) {
        *self.lock() = None;
        host.run_card(None);
    }

    fn run<H: TaskHost>(&self, host: &H) {
        let mut follow = EventFollow::default();
        let retry = Retry {
            tries: self.config.tries,
            pause: self.config.poll_every,
        };
        loop {
            rightkit_wait::named(self.config.wait).settle(self.config.poll_every);
            if !host.attached() {
                continue;
            }
            let params = follow.params(&TOPICS);
            let subscribed = host.subscribe(params, &mut |frame| {
                follow.deliver(
                    frame,
                    retry,
                    |row, state| self.handle(host, row, state),
                    |failure: &H::Failure| host.problem(Problem::Event(&failure.reason())),
                );
            });
            if let Err(failure) = subscribed {
                host.problem(Problem::Events(&failure.reason()));
            }
        }
    }

    fn handle<H: TaskHost>(
        &self,
        host: &H,
        row: &Value,
        state: &mut EventFollow,
    ) -> Result<(), H::Failure> {
        if row.get("dropped").and_then(Value::as_bool) == Some(true) {
            return self.after_a_gap(host, state);
        }
        let Some(task) = row.pointer("/payload/task_id").and_then(Value::as_str) else {
            return Ok(());
        };
        if row
            .pointer("/payload/detail/origin_kind")
            .and_then(Value::as_str)
            != Some(self.config.origin)
        {
            return Ok(());
        }
        match row.get("topic").and_then(Value::as_str).unwrap_or("") {
            "task.running" | "task.waiting-user" => return self.note_running(host, task),
            "task.uncertain" => {
                self.end_running(host, task);
                return Ok(());
            }
            "task.succeeded" | "task.failed" | "task.cancelled" => self.end_running(host, task),
            _ => return Ok(()),
        }
        self.finished(host, task, state)
    }

    /// Events were lost: the running task may have ended among them, so its status is asked.
    fn after_a_gap<H: TaskHost>(
        &self,
        host: &H,
        state: &mut EventFollow,
    ) -> Result<(), H::Failure> {
        let Some(task) = self.lock().clone() else {
            return Ok(());
        };
        let status = match host.call(self.config.status_method, json!({"taskId": task})) {
            Ok(status) => status,
            Err(failure) if failure.refusal().is_some() => {
                self.end_running(host, &task);
                return Ok(());
            }
            Err(failure) => return Err(failure),
        };
        match status.get("status").and_then(Value::as_str).unwrap_or("") {
            "succeeded" | "failed" | "cancelled" => {
                self.end_running(host, &task);
                self.finished(host, &task, state)
            }
            "uncertain" => {
                self.end_running(host, &task);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Tells how `task` ended, once.
    fn finished<H: TaskHost>(
        &self,
        host: &H,
        task: &str,
        state: &mut EventFollow,
    ) -> Result<(), H::Failure> {
        if state.has_seen(task) {
            return Ok(());
        }
        if let Err(failure) = self.tell(host, task) {
            match failure.refusal() {
                Some((code, reason)) => host.problem(Problem::Refused { code, reason }),
                None => return Err(failure),
            }
        }
        state.mark_seen(task, self.config.seen_max);
        Ok(())
    }

    fn note_running<H: TaskHost>(&self, host: &H, task: &str) -> Result<(), H::Failure> {
        if self.lock().as_deref() == Some(task) {
            return Ok(());
        }
        let status = match host.call(self.config.status_method, json!({"taskId": task})) {
            Ok(status) => status,
            Err(failure) if failure.refusal().is_some() => return Ok(()),
            Err(failure) => return Err(failure),
        };
        if status.get("kind").and_then(Value::as_str) != Some(self.config.acting_kind) {
            return Ok(());
        }
        *self.lock() = Some(task.to_string());
        host.run_card(Some(false));
        Ok(())
    }

    fn end_running<H: TaskHost>(&self, host: &H, task: &str) {
        let mut guard = self.lock();
        if guard.as_deref() == Some(task) {
            *guard = None;
            drop(guard);
            host.run_card(None);
        }
    }

    fn tell<H: TaskHost>(&self, host: &H, task: &str) -> Result<(), H::Failure> {
        if !host.notifications() {
            return Ok(());
        }
        let status = host.call(self.config.status_method, json!({"taskId": task}))?;
        let kind = status.get("kind").and_then(Value::as_str).unwrap_or("");
        if !self.config.kinds.contains(&kind) {
            return Ok(());
        }
        let stopped = status.get("status").and_then(Value::as_str) == Some("cancelled");
        let result = match host.call(self.config.result_method, json!({"taskId": task})) {
            Ok(result) => result,
            Err(failure) if stopped && failure.refusal().is_some() => {
                json!({"status": "cancelled"})
            }
            Err(failure) => return Err(failure),
        };
        host.answer(self.outcome(host, &result, kind));
        Ok(())
    }

    fn outcome<H: TaskHost>(&self, host: &H, result: &Value, kind: &str) -> Outcome {
        let line = |text: &str| {
            host.excerpt(text, self.config.excerpt_chars)
                .split('\n')
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let status = result.get("status").and_then(Value::as_str).unwrap_or("");
        if status == "cancelled" {
            return Outcome::Stopped;
        }
        if status == "succeeded" {
            let text = result
                .pointer("/result/text")
                .and_then(Value::as_str)
                .unwrap_or("");
            return Outcome::Succeeded {
                acted: kind == self.config.acting_kind,
                text: line(text),
            };
        }
        let code = result
            .pointer("/error/code")
            .and_then(Value::as_str)
            .unwrap_or("");
        if code == self.config.not_signed_in {
            return Outcome::NotSignedIn;
        }
        let message = result
            .pointer("/error/message")
            .or_else(|| result.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("");
        Outcome::Failed {
            status: (status != "failed" && !status.is_empty()).then(|| status.to_string()),
            reason: line(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLLOWER: FollowConfig = FollowConfig {
        thread: "t",
        stop_thread: "s",
        wait: "w",
        poll_every: Duration::ZERO,
        tries: 1,
        seen_max: 8,
        origin: "notch",
        kinds: &["act"],
        acting_kind: "act",
        not_signed_in: "signed_out",
        excerpt_chars: 80,
        status_method: "status",
        result_method: "result",
        stop_method: "stop",
    };

    struct Unreachable;

    impl EngineFailure for Unreachable {
        fn refusal(&self) -> Option<(&str, &str)> {
            None
        }
        fn reason(&self) -> String {
            String::new()
        }
    }

    /// An engine that knows one task, and what was shown and told.
    struct Host {
        status: Mutex<&'static str>,
        seen: Mutex<Vec<String>>,
    }

    impl TaskHost for Host {
        type Failure = Unreachable;

        fn attached(&self) -> bool {
            true
        }
        fn subscribe(&self, _: Value, _: &mut dyn FnMut(&Value)) -> Result<(), Unreachable> {
            Ok(())
        }
        fn call(&self, _: &str, _: Value) -> Result<Value, Unreachable> {
            let status = *self.status.lock().unwrap();
            Ok(json!({"kind": "act", "status": status, "result": {"text": "done"}}))
        }
        fn notifications(&self) -> bool {
            true
        }
        fn excerpt(&self, text: &str, _: usize) -> String {
            text.to_string()
        }
        fn run_card(&self, stopping: Option<bool>) {
            self.seen.lock().unwrap().push(format!("card {stopping:?}"));
        }
        fn answer(&self, outcome: Outcome) {
            self.seen.lock().unwrap().push(format!("{outcome:?}"));
        }
        fn problem(&self, _: Problem<'_>) {}
    }

    #[test]
    fn a_task_that_ended_among_lost_events_loses_its_card_and_is_told_once() {
        let host = Host {
            status: Mutex::new("running"),
            seen: Mutex::new(Vec::new()),
        };
        let (follower, mut state) = (TaskFollower::new(FOLLOWER), EventFollow::default());
        let event = |topic: &str| {
            json!({"topic": topic, "payload":
                {"task_id": "1", "detail": {"origin_kind": "notch"}}})
        };
        let gap = json!({"dropped": true, "next": 9});
        let mut take = |row: &Value| assert!(follower.handle(&host, row, &mut state).is_ok());
        take(&event("task.running"));
        take(&gap);
        assert_eq!(*host.seen.lock().unwrap(), ["card Some(false)"]);
        *host.status.lock().unwrap() = "succeeded";
        take(&gap);
        let told = host.seen.lock().unwrap().clone();
        assert_eq!(told[1..2], ["card None"], "{told:?}");
        assert!(told[2].starts_with("Succeeded"), "{told:?}");
        take(&event("task.succeeded"));
        assert_eq!(*host.seen.lock().unwrap(), told);
    }
}
