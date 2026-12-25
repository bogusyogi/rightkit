//! What waits for the owner besides unlocks: approvals, alerts and needs, polled in that order and
//! shown one at a time. A card leaves after a while, one already seen is not shown again, a host
//! that lacks a method is not asked again, and an approval is signed or else confirmed by PIN.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::unlock::{CallFailure, PinStep};
use crate::worker::{CardKind, CardRef, Choice, PinAsk, Shell, first, locked, spawn};

const POLL_EVERY: Duration = Duration::from_secs(2);
const SHOW_FOR: Duration = Duration::from_secs(45);
const SNOOZE_SECONDS: i64 = 3600;
const MUTED_MAX: usize = 64;
const UNKNOWN_METHOD: &str = "unknown_method";

pub enum InboxCard<'a> {
    /// `narrow`: allowed once or denied, never for longer.
    Approval {
        summary: &'a str,
        narrow: bool,
    },
    /// `private`: its answer is never typed into the card.
    Need {
        kind: &'a str,
        purpose: &'a str,
        private: bool,
    },
    Alert {
        title: &'a str,
        urgent: bool,
    },
}

/// How long an approval card can allow for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    Once,
    Conversation,
    AlwaysHere,
    Deny,
}

impl Grant {
    /// The press that answers with this grant.
    pub fn choice(self) -> Choice {
        match self {
            Self::Once => Choice::Accept,
            Self::Conversation => Choice::Retry,
            Self::AlwaysHere => Choice::Always,
            Self::Deny => Choice::Decline,
        }
    }
}

/// What the card of an approval offers: a `narrow` one is never allowed for longer than once.
pub fn approval_grants(narrow: bool) -> &'static [Grant] {
    if narrow {
        &[Grant::Once, Grant::Deny]
    } else {
        &[
            Grant::Once,
            Grant::Conversation,
            Grant::AlwaysHere,
            Grant::Deny,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Needs,
    Inbox,
}

pub trait InboxHost: Shell {
    fn enabled(&self) -> bool;
    /// Whether another card holds the one place.
    fn slot_taken(&self) -> bool;
    fn sign_approval(&self, id: &str, digest: &str, client: &str) -> Result<Value, String>;
    fn log_error(&self, event: &str, fields: &[(&str, &str)]);
    fn show(&self, of: &CardRef, card: &InboxCard<'_>);
    /// Takes down an inbox card; another card in the same place stays.
    fn close(&self);
    fn open(&self, place: Place);
}

enum Shown {
    Alert(String),
    Need(String),
    Approval {
        id: String,
        digest: String,
        key: String,
    },
}

impl Shown {
    /// Names this card in a [`CardRef`].
    fn name(&self) -> String {
        match self {
            Self::Alert(item) => format!("alert:{item}"),
            Self::Need(key) | Self::Approval { key, .. } => key.clone(),
        }
    }
}

pub struct InboxQueue {
    showing: Mutex<Option<(Shown, Instant)>>,
    muted: Mutex<VecDeque<String>>,
    needs_inert: AtomicBool,
    approvals_inert: AtomicBool,
    alerts_inert: AtomicBool,
    started: AtomicBool,
}

impl Default for InboxQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl InboxQueue {
    pub const fn new() -> Self {
        Self {
            showing: Mutex::new(None),
            muted: Mutex::new(VecDeque::new()),
            needs_inert: AtomicBool::new(false),
            approvals_inert: AtomicBool::new(false),
            alerts_inert: AtomicBool::new(false),
            started: AtomicBool::new(false),
        }
    }

    pub fn start(&'static self, host: &'static impl InboxHost) {
        if !first(&self.started) {
            return;
        }
        spawn(
            host,
            "inbox-alert",
            "inbox_alert_thread_failed",
            move || loop {
                rightkit_wait::named("inbox alert poll").settle(POLL_EVERY);
                self.tick(host);
            },
        );
    }

    pub fn card_up(&self) -> bool {
        locked(&self.showing).is_some()
    }

    fn tick(&self, host: &impl InboxHost) {
        if !host.engine_running() {
            self.needs_inert.store(false, Ordering::Relaxed);
            self.approvals_inert.store(false, Ordering::Relaxed);
            self.alerts_inert.store(false, Ordering::Relaxed);
            return;
        }
        let expired = locked(&self.showing)
            .as_ref()
            .is_some_and(|(_, since)| since.elapsed() >= SHOW_FOR);
        if expired {
            let gone = locked(&self.showing).take();
            if let Some((card, _)) = gone {
                match card {
                    Shown::Need(key) | Shown::Approval { key, .. } => self.mute(key),
                    Shown::Alert(_) => {}
                }
            }
            host.close();
            return;
        }
        if self.card_up() || host.slot_taken() || !host.enabled() {
            return;
        }
        if self.poll_approval(host) || self.poll_alert(host) {
            return;
        }
        self.poll_need(host);
    }

    fn mute(&self, key: String) {
        let mut list = locked(&self.muted);
        list.push_back(key);
        while list.len() > MUTED_MAX {
            list.pop_front();
        }
    }

    fn is_muted(&self, key: &str) -> bool {
        locked(&self.muted).iter().any(|seen| seen == key)
    }

    fn put(&self, host: &impl InboxHost, shown: Shown, card: &InboxCard<'_>) {
        let of = CardRef::new(CardKind::Inbox, shown.name());
        *locked(&self.showing) = Some((shown, Instant::now()));
        host.show(&of, card);
    }

    fn poll_alert(&self, host: &impl InboxHost) -> bool {
        if self.alerts_inert.load(Ordering::Relaxed) {
            return false;
        }
        match host.poll("duty.alert_next", json!({})) {
            Ok(reply) => {
                if let Some(alert) = reply.get("alert").filter(|a| a.is_object()) {
                    return self.show_alert(host, alert);
                }
            }
            Err(CallFailure::Refused { code, message }) => {
                if code == UNKNOWN_METHOD {
                    self.alerts_inert.store(true, Ordering::Relaxed);
                    host.log_error(
                        "inbox_alert_poll",
                        &[("reason", message.as_str()), ("code", code.as_str())],
                    );
                }
            }
            Err(failure) => host.log("inbox_alert_poll", &[("reason", failure.reason().as_str())]),
        }
        false
    }

    fn show_alert(&self, host: &impl InboxHost, alert: &Value) -> bool {
        let Some(item) = alert.get("itemId").and_then(Value::as_str) else {
            return false;
        };
        let card = InboxCard::Alert {
            title: alert.get("title").and_then(Value::as_str).unwrap_or(""),
            urgent: alert.get("urgent").and_then(Value::as_bool) == Some(true),
        };
        self.put(host, Shown::Alert(item.to_string()), &card);
        true
    }

    fn poll_inert(&self, host: &impl InboxHost, method: &str, inert: &AtomicBool) -> Option<Value> {
        if inert.load(Ordering::Relaxed) {
            return None;
        }
        match host.poll(method, json!({})) {
            Ok(reply) => Some(reply),
            Err(CallFailure::Refused { code, .. }) => {
                if code == UNKNOWN_METHOD {
                    inert.store(true, Ordering::Relaxed);
                }
                None
            }
            Err(failure) => {
                host.log("needs_poll", &[("reason", failure.reason().as_str())]);
                None
            }
        }
    }

    fn poll_approval(&self, host: &impl InboxHost) -> bool {
        let Some(reply) = self.poll_inert(host, "approval.list", &self.approvals_inert) else {
            return false;
        };
        let Some(rows) = reply.get("approvals").and_then(Value::as_array) else {
            return false;
        };
        for row in rows {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                continue;
            };
            let digest = row.get("digest").and_then(Value::as_str).unwrap_or("");
            let key = format!("approval:{id}:{digest}");
            if digest.is_empty() || self.is_muted(&key) {
                continue;
            }
            let narrow = !row
                .get("answers")
                .and_then(Value::as_array)
                .is_some_and(|answers| answers.iter().any(|a| a.as_str() == Some("conversation")));
            let card = InboxCard::Approval {
                summary: row.get("summary").and_then(Value::as_str).unwrap_or(""),
                narrow,
            };
            let shown = Shown::Approval {
                id: id.to_string(),
                digest: digest.to_string(),
                key,
            };
            self.put(host, shown, &card);
            return true;
        }
        false
    }

    fn poll_need(&self, host: &impl InboxHost) {
        let Some(reply) = self.poll_inert(host, "needs.list", &self.needs_inert) else {
            return;
        };
        let Some(rows) = reply.get("requests").and_then(Value::as_array) else {
            return;
        };
        for row in rows {
            let Some(id) = row.get("request_id").and_then(Value::as_str) else {
                continue;
            };
            let revision = row.get("revision").and_then(Value::as_u64).unwrap_or(0);
            let key = format!("need:{id}:{revision}");
            if self.is_muted(&key) {
                continue;
            }
            let kind = row.get("kind").and_then(Value::as_str).unwrap_or("");
            let card = InboxCard::Need {
                kind,
                purpose: row.get("purpose").and_then(Value::as_str).unwrap_or(""),
                private: matches!(
                    kind,
                    "private-input"
                        | "credential-setup"
                        | "payment-method-setup"
                        | "browser-takeover"
                ),
            };
            self.put(host, Shown::Need(key), &card);
            return;
        }
    }

    /// `id` is the drawn card's; any press takes that card down, and nothing happens when another
    /// is up.
    pub fn choose(&'static self, host: &'static impl InboxHost, id: &str, choice: Option<Choice>) {
        let taken = locked(&self.showing).take_if(|(card, _)| card.name() == id);
        let Some((card, _)) = taken else {
            return;
        };
        host.close();
        match card {
            Shown::Alert(item) => answer_alert(host, item, choice),
            Shown::Need(key) => {
                if choice == Some(Choice::Accept) {
                    host.open(Place::Needs);
                }
                self.mute(key);
            }
            Shown::Approval { id, digest, key } => {
                self.mute(key);
                answer_approval(host, id, digest, choice);
            }
        }
    }
}

fn answer_alert(host: &'static impl InboxHost, item: String, choice: Option<Choice>) {
    let params = match choice {
        Some(Choice::Accept) => json!({"itemId": item, "action": "open"}),
        Some(Choice::Retry) => {
            json!({"itemId": item, "action": "snooze", "forSeconds": SNOOZE_SECONDS})
        }
        Some(Choice::Decline) => json!({"itemId": item, "action": "dismiss"}),
        _ => return,
    };
    if choice == Some(Choice::Accept) {
        host.open(Place::Inbox);
    }
    spawn_call(host, "inbox_alert_answer", "duty.alert_done", params);
}

fn answer_approval(
    host: &'static impl InboxHost,
    id: String,
    digest: String,
    choice: Option<Choice>,
) {
    let word = match choice {
        Some(Choice::Accept) => "once",
        Some(Choice::Retry) => "conversation",
        Some(Choice::Always) => "always_here",
        Some(Choice::Decline) => "deny",
        _ => return,
    };
    if word == "deny" {
        spawn_call(
            host,
            "approval_answer",
            "approval.answer",
            json!({"id": id, "digest": digest, "answer": word}),
        );
        return;
    }
    spawn(
        host,
        "approval-pin",
        "approval_pin_thread_failed",
        move || {
            if host.owner_mode() != "pin" && host.signing_path() {
                match sign_and_answer(host, &id, &digest, word) {
                    Ok(()) => return,
                    Err(text) => {
                        host.log("approval_sign_failed", &[("reason", text.as_str())]);
                        if host.owner_mode() == "hello" {
                            host.open(Place::Inbox);
                            return;
                        }
                    }
                }
            }
            let submit = Box::new(move |pin: String| {
                let result = host.call(
                    "approval.answer",
                    json!({
                        "id": id, "digest": digest, "answer": word,
                        "method": "pin", "pin": pin
                    }),
                );
                match result {
                    Ok(_) => PinStep::Done,
                    Err(CallFailure::Refused { code, message }) => {
                        if code == "pin_wrong" || code == "pin_invalid" {
                            PinStep::Retry(message)
                        } else {
                            PinStep::Stop(message)
                        }
                    }
                    Err(failure) => PinStep::Retry(failure.reason()),
                }
            });
            host.pin_dialog(PinAsk::Approval, submit);
        },
    );
}

fn client_of(host: &impl InboxHost, id: &str) -> Result<String, String> {
    let reply = host
        .call("remote.approvals.pending", json!({}))
        .map_err(|failure| failure.reason())?;
    reply
        .get("items")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
        })
        .map(|row| {
            row.get("client")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        })
        .ok_or_else(|| "That request is gone".to_string())
}

fn sign_and_answer(
    host: &impl InboxHost,
    id: &str,
    digest: &str,
    word: &str,
) -> Result<(), String> {
    let client = client_of(host, id)?;
    let sig = host.sign_approval(id, digest, &client)?;
    host.call(
        "approval.answer",
        json!({
            "id": id, "digest": digest, "answer": word,
            "method": "sig", "sig": sig
        }),
    )
    .map(|_| ())
    .map_err(|failure| failure.reason())
}

fn spawn_call(
    host: &'static impl InboxHost,
    name: &'static str,
    method: &'static str,
    params: Value,
) {
    spawn(host, name, &format!("{name}_thread_failed"), move || {
        if let Err(failure) = host.call(method, params) {
            host.log(
                &format!("{name}_failed"),
                &[("reason", failure.reason().as_str())],
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::scripted::Scripted;
    use std::cell::Cell;

    thread_local! {
        /// The `narrow` of the approval card this test's thread was last shown.
        static NARROW: Cell<Option<bool>> = const { Cell::new(None) };
    }

    impl InboxHost for Scripted {
        fn enabled(&self) -> bool {
            true
        }
        fn slot_taken(&self) -> bool {
            false
        }
        fn sign_approval(&self, _: &str, _: &str, _: &str) -> Result<Value, String> {
            Err("no key".to_string())
        }
        fn log_error(&self, _: &str, _: &[(&str, &str)]) {}
        fn show(&self, of: &CardRef, card: &InboxCard<'_>) {
            if let InboxCard::Approval { narrow, .. } = *card {
                NARROW.set(Some(narrow));
            }
            self.draw(of);
        }
        fn close(&self) {
            self.take_down(&[CardKind::Inbox]);
        }
        fn open(&self, _: Place) {}
    }

    #[test]
    fn a_narrow_approval_is_once_or_not_at_all() {
        assert_eq!(approval_grants(true), [Grant::Once, Grant::Deny]);
        assert_eq!(
            approval_grants(false),
            [
                Grant::Once,
                Grant::Conversation,
                Grant::AlwaysHere,
                Grant::Deny,
            ]
        );
    }

    #[test]
    fn a_request_without_a_lasting_answer_never_offers_a_lasting_choice() {
        for (answers, lasting) in [
            (Value::Null, false),
            (json!([]), false),
            (json!(["once", "deny"]), false),
            (json!(["once", "conversation", "deny"]), true),
        ] {
            let queue: &'static InboxQueue = Box::leak(Box::default());
            let host = Scripted::new();
            let row = json!({"approvals": [{"id": "a", "digest": "d", "answers": answers}]});
            host.reply("approval.list", row);
            assert!(queue.poll_approval(host));
            let narrow = NARROW.take().expect("an approval card");
            let offered = approval_grants(narrow)
                .iter()
                .any(|grant| matches!(grant, Grant::Conversation | Grant::AlwaysHere));
            assert_eq!(offered, lasting, "{answers}");
        }
    }

    #[test]
    fn a_press_on_a_replaced_card_leaves_the_current_one() {
        let queue: &'static InboxQueue = Box::leak(Box::default());
        let host = Scripted::new();
        let row = json!({"approvals": [{"id": "b", "digest": "d"}]});
        host.reply("approval.list", row);
        assert!(queue.poll_approval(host));
        queue.choose(host, "approval:a:d", Some(Choice::Decline));
        assert!(queue.card_up());
        assert!(!host.called("approval.answer"));
    }

    #[test]
    fn each_grant_answers_with_its_own_press() {
        assert_eq!(Grant::Once.choice(), Choice::Accept);
        assert_eq!(Grant::Conversation.choice(), Choice::Retry);
        assert_eq!(Grant::AlwaysHere.choice(), Choice::Always);
        assert_eq!(Grant::Deny.choice(), Choice::Decline);
    }
}
