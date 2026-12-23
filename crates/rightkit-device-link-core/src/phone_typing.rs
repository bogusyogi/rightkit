use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

pub const CLAIM_WAIT: Duration = Duration::from_secs(8);
pub const RUN_WAIT: Duration = Duration::from_secs(25);
pub const QUEUE_WAIT: Duration = Duration::from_secs(33);
pub const DRAFT_WAIT: Duration = Duration::from_secs(60);
const HELD_RETRY: Duration = Duration::from_secs(10);
pub const NOTCH_FRESH: Duration = Duration::from_secs(10);
const JOBS_MAX: usize = 4;
const REASON_MAX: usize = 300;

#[derive(Clone, Debug)]
pub struct Job {
    pub app: String,
    pub url: String,
    pub name: String,
    pub record_file: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Typed,
    Fallback(String),
    Unknown(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Queued,
    Claimed,
    Done,
}

struct Slot {
    id: String,
    job: Job,
    stage: Stage,
    state: String,
    reason: String,
    created_ms: u64,
    claimed_at: Option<Instant>,
    held: bool,
    not_before: Option<Instant>,
}

pub struct Typing {
    helper: String,
    slots: Mutex<Vec<Slot>>,
    wake: Condvar,
    counter: AtomicU64,
    seen_ms: AtomicU64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Typing {
    /// `helper` names the process that types, as it reads in the middle of a sentence.
    pub fn new(helper: impl Into<String>) -> Self {
        Self {
            helper: helper.into(),
            slots: Mutex::default(),
            wake: Condvar::new(),
            counter: AtomicU64::new(0),
            seen_ms: AtomicU64::new(0),
        }
    }

    pub fn notch_present(&self) -> bool {
        let seen = self.seen_ms.load(Ordering::Relaxed);
        seen != 0 && now_ms().saturating_sub(seen) < NOTCH_FRESH.as_millis() as u64
    }

    pub fn run(&self, job: Job) -> Outcome {
        if !self.notch_present() {
            return Outcome::Fallback(format!(
                "the {} is not answering on this computer, so it could not type the message",
                self.helper
            ));
        }
        let id = format!(
            "type-{}-{}",
            now_ms(),
            self.counter.fetch_add(1, Ordering::Relaxed)
        );
        {
            let mut slots = lock(&self.slots);
            if slots.len() >= JOBS_MAX {
                return Outcome::Fallback(
                    "too many phone messages are waiting to be typed".to_string(),
                );
            }
            slots.push(Slot {
                id: id.clone(),
                job,
                stage: Stage::Queued,
                state: String::new(),
                reason: String::new(),
                created_ms: now_ms(),
                claimed_at: None,
                held: false,
                not_before: None,
            });
        }
        let started = Instant::now();
        let mut free_since: Option<Instant> = None;
        let mut slots = lock(&self.slots);
        let outcome = loop {
            let Some(slot) = slots.iter().find(|s| s.id == id) else {
                break Outcome::Unknown("the typing request was lost".to_string());
            };
            match slot.stage {
                Stage::Done => {
                    let reason = slot.reason.clone();
                    break match slot.state.as_str() {
                        "typed" => Outcome::Typed,
                        "fallback" => Outcome::Fallback(reason),
                        _ => Outcome::Unknown(reason),
                    };
                }
                Stage::Queued if slot.held => {
                    if !self.notch_present() {
                        break Outcome::Fallback(format!(
                            "the {} stopped answering while the chat held a draft",
                            self.helper
                        ));
                    }
                    if started.elapsed() >= DRAFT_WAIT {
                        break Outcome::Fallback(
                            "the chat's composer still held a draft after 60 seconds, so the message was not typed"
                                .to_string(),
                        );
                    }
                }
                Stage::Queued => {
                    if slots.iter().any(|s| s.stage == Stage::Claimed) {
                        free_since = None;
                    } else {
                        free_since.get_or_insert_with(Instant::now);
                    }
                    if free_since.is_some_and(|since| since.elapsed() >= CLAIM_WAIT) {
                        break Outcome::Fallback(format!(
                            "the {} did not pick the message up in time",
                            self.helper
                        ));
                    }
                    if started.elapsed() >= QUEUE_WAIT {
                        break Outcome::Fallback(format!(
                            "the {} was still busy with an earlier phone message",
                            self.helper
                        ));
                    }
                }
                Stage::Claimed => {
                    if slot.claimed_at.is_some_and(|at| at.elapsed() >= RUN_WAIT) {
                        break Outcome::Unknown(
                            "the notch started typing the message and did not say how it ended"
                                .to_string(),
                        );
                    }
                }
            }
            slots = self
                .wake
                .wait_timeout(slots, Duration::from_secs(1))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        };
        slots.retain(|s| s.id != id);
        outcome
    }

    pub fn next(&self) -> Value {
        self.seen_ms.store(now_ms(), Ordering::Relaxed);
        let mut slots = lock(&self.slots);
        if slots.iter().any(|s| s.stage == Stage::Claimed) {
            return json!({ "request": null });
        }
        let now = Instant::now();
        let mut held_chats: Vec<String> = Vec::new();
        let mut due = None;
        for slot in slots.iter_mut().filter(|slot| slot.stage == Stage::Queued) {
            if held_chats.contains(&slot.job.url) {
                slot.held = true;
            } else if slot.not_before.is_some_and(|at| at > now) {
                held_chats.push(slot.job.url.clone());
            } else {
                due = Some(slot);
                break;
            }
        }
        let Some(slot) = due else {
            return json!({ "request": null });
        };
        slot.stage = Stage::Claimed;
        slot.claimed_at = Some(Instant::now());
        json!({
            "request": {
                "requestId": slot.id,
                "app": slot.job.app,
                "url": slot.job.url,
                "name": slot.job.name,
                "recordFile": slot.job.record_file,
                "text": slot.job.text,
                "createdAtMs": slot.created_ms,
            }
        })
    }

    pub fn done(&self, id: &str, state: &str, reason: &str) -> bool {
        let state = match state {
            "typed" | "fallback" | "waiting" | "busy" => state,
            _ => "unknown",
        };
        let reason: String = reason
            .chars()
            .filter(|c| !c.is_control())
            .take(REASON_MAX)
            .collect();
        let found = {
            let mut slots = lock(&self.slots);
            match slots
                .iter_mut()
                .find(|s| s.id == id && s.stage == Stage::Claimed)
            {
                Some(slot) if state == "waiting" || (state == "busy" && slot.held) => {
                    slot.stage = Stage::Queued;
                    slot.claimed_at = None;
                    slot.held = true;
                    slot.not_before = Some(Instant::now() + HELD_RETRY);
                    true
                }
                Some(slot) => {
                    slot.stage = Stage::Done;
                    slot.state = if state == "busy" { "fallback" } else { state }.to_string();
                    slot.reason = reason;
                    true
                }
                None => false,
            }
        };
        if found {
            self.wake.notify_all();
        }
        found
    }
}
