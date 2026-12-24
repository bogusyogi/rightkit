//! The worker behind phone message asks: polls, announces each new one once, yields the card to
//! other cards and returns an ask to the queue when its answer fails. The card callbacks run with
//! the queue locked, so they only publish.

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::json;

use crate::pending::{Ask, asks_of};
use crate::pending_queue::{AskQueue, PresentAsk};
use crate::worker::{Choice, Shell, first, locked, spawn};

const ASKS: &str = "device.phone.asks";
const ANSWER: &str = "device.phone.answer";
const EVERY: Duration = Duration::from_millis(1500);

pub trait PhoneHost: Shell {
    /// Whether new asks are announced outside the card.
    fn notifications(&self) -> bool;
    fn announce(&self, ask: &Ask);
    /// Whether another card holds the one place.
    fn slot_taken(&self) -> bool;
    fn show(&self, ask: &Ask, more: usize);
    fn close(&self);
}

pub struct PhoneQueue {
    state: Mutex<AskQueue>,
    started: AtomicBool,
}

impl Default for PhoneQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl PhoneQueue {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(AskQueue::new()),
            started: AtomicBool::new(false),
        }
    }

    pub fn start(&'static self, host: &'static impl PhoneHost) {
        if !first(&self.started) {
            return;
        }
        spawn(host, "phone-asks", "phone_ask_thread_failed", move || {
            loop {
                if host.engine_running() {
                    self.refresh(host);
                } else {
                    self.detach(host);
                }
                rightkit_wait::named("phone ask poll").settle(EVERY);
            }
        });
    }

    pub fn holds_card(&self) -> bool {
        locked(&self.state).shown().is_some()
    }

    fn refresh(&self, host: &impl PhoneHost) {
        let Ok(reply) = host.poll(ASKS, json!({})) else {
            return;
        };
        let fresh = locked(&self.state).take_live(asks_of(&reply));
        if host.notifications() {
            for ask in &fresh {
                host.announce(ask);
            }
        }
        self.present(host);
    }

    fn detach(&self, host: &impl PhoneHost) {
        let mut state = locked(&self.state);
        if state.detach() {
            host.close();
        }
    }

    fn present(&self, host: &impl PhoneHost) {
        let taken = host.slot_taken();
        let mut state = locked(&self.state);
        match state.present(taken) {
            PresentAsk::Keep => {}
            PresentAsk::Close => host.close(),
            PresentAsk::Show { ask, more } => host.show(&ask, more),
        }
    }

    pub fn choose(&'static self, host: &'static impl PhoneHost, choice: Option<Choice>) {
        let Some(id) = locked(&self.state).shown().map(str::to_string) else {
            return;
        };
        match choice {
            Some(Choice::Accept) => self.answer(host, id, true),
            Some(Choice::Decline) => self.answer(host, id, false),
            Some(Choice::Close) => {
                locked(&self.state).settle(id);
                self.present(host);
            }
            _ => {}
        }
    }

    fn answer(&'static self, host: &'static impl PhoneHost, id: String, allow: bool) {
        if !locked(&self.state).begin(&id) {
            return;
        }
        self.present(host);
        spawn(
            host,
            "phone-ask-answer",
            "phone_ask_answer_thread_failed",
            move || {
                let answered = host
                    .call(ANSWER, json!({ "askId": id, "allow": allow }))
                    .is_ok();
                locked(&self.state).finish(&id, answered);
                self.present(host);
            },
        );
    }
}
