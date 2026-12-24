//! The worker behind phone message asks: polls, announces each new one once, yields the card to
//! other cards and returns an ask to the queue when its answer fails. The card callbacks run with
//! the queue locked, so they only publish.

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::json;

use crate::pending::{Ask, asks_of};
use crate::pending_queue::{AskQueue, PresentAsk};
use crate::worker::{CardKind, CardRef, Choice, Shell, first, locked, spawn};

const ASKS: &str = "device.phone.asks";
const ANSWER: &str = "device.phone.answer";
const EVERY: Duration = Duration::from_millis(1500);

pub trait PhoneHost: Shell {
    /// Whether new asks are announced outside the card.
    fn notifications(&self) -> bool;
    fn announce(&self, ask: &Ask);
    /// Whether another card holds the one place.
    fn slot_taken(&self) -> bool;
    fn show(&self, of: &CardRef, ask: &Ask, more: usize);
    /// Takes down a phone ask card; another queue's card stays.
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
            PresentAsk::Show { ask, more } => {
                host.show(&CardRef::new(CardKind::Phone, &*ask.id), &ask, more);
            }
        }
    }

    /// `id` is the drawn card's; nothing happens unless that ask is still shown.
    pub fn choose(&'static self, host: &'static impl PhoneHost, id: &str, choice: Option<Choice>) {
        if locked(&self.state).shown() != Some(id) {
            return;
        }
        let id = id.to_string();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::scripted::Scripted;

    impl PhoneHost for Scripted {
        fn notifications(&self) -> bool {
            false
        }
        fn announce(&self, _: &Ask) {}
        fn slot_taken(&self) -> bool {
            false
        }
        fn show(&self, of: &CardRef, _: &Ask, _: usize) {
            self.draw(of);
        }
        fn close(&self) {
            self.take_down(&[CardKind::Phone]);
        }
    }

    #[test]
    fn a_press_on_a_replaced_ask_does_not_answer_the_current_one() {
        let queue: &'static PhoneQueue = Box::leak(Box::default());
        let host = Scripted::new();
        host.reply(ASKS, json!({"asks": [{"askId": "a"}]}));
        queue.refresh(host);
        host.reply(ASKS, json!({"asks": [{"askId": "b"}]}));
        queue.refresh(host);
        queue.choose(host, "a", Some(Choice::Accept));
        assert!(!host.called(ANSWER));
        assert_eq!(host.drawn(), Some(CardRef::new(CardKind::Phone, "b")));
        assert_eq!(locked(&queue.state).shown(), Some("b"));
    }
}
