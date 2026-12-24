//! Remote and privileged requests sharing one card: unlock requests first, what was dismissed
//! stays away, one authentication at a time, and an error only on the request it belongs to. The
//! card callbacks run with the queue locked, so the screen and what an answer acts on never
//! differ; they only publish and never call back.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::pending::{Request, Waiting, requests_of, waiting_of};
use crate::pending_queue::{CardQueue, Present, UnlockWays};
use crate::unlock::{self, PinAnswer, PinStep};
use crate::worker::{CardKind, CardRef, Choice, PinAsk, Shell, first, locked, spawn};

const PENDING: &str = "remote.approvals.pending";
const ADMIN: &str = "admin.pending";
const SETTINGS_TAKE: &str = "remote.settings.take";
const EVERY: Duration = Duration::from_secs(5);

/// The unlock request on the card.
#[derive(Clone)]
pub struct UnlockCard {
    pub id: String,
    pub digest: String,
    pub summary: String,
    pub client: String,
    pub ways: UnlockWays,
    pub error: Option<String>,
}

pub trait OwnerHost: Shell {
    /// Whether requests that are not unlocks, and privileged commands, are offered.
    fn alerts_on(&self) -> bool;
    fn owner_key_enrolled(&self) -> bool;
    fn sign_unlock(&self, id: &str, digest: &str, client: &str) -> Result<Value, String>;
    fn sign_recover(&self, challenge: &str, client: &str, pin: &str) -> Result<Value, String>;
    /// A setting the owner changed elsewhere, to be applied here.
    fn owner_change(&self, key: &str, value: Option<&Value>);
    fn show_unlock(&self, of: &CardRef, card: &UnlockCard);
    /// `open` is not empty; the first is the one described.
    fn show_requests(&self, of: &CardRef, open: &[&Request]);
    /// `open` is not empty; the first is the one described.
    fn show_waiting(&self, of: &CardRef, open: &[&Waiting]);
    /// Takes down an unlock, requests or waiting card; another queue's card stays.
    fn close(&self);
    /// Opens where approvals are listed.
    fn open_approvals(&self);
    /// Asks the owner whether to rebuild untrusted security settings.
    fn confirm_repair(&self) -> bool;
    /// What to say when no usable answer came from the engine.
    fn unconfirmed_text(&self) -> String;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Pin,
    Deny,
    Reset,
}

struct State {
    requests: CardQueue,
    unlock: Option<UnlockCard>,
    capability: Option<(String, bool, bool)>,
    admin: CardQueue,
}

pub struct OwnerQueue {
    state: Mutex<State>,
    busy: AtomicBool,
    started: AtomicBool,
}

impl Default for OwnerQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl OwnerQueue {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                requests: CardQueue::new(),
                unlock: None,
                capability: None,
                admin: CardQueue::new(),
            }),
            busy: AtomicBool::new(false),
            started: AtomicBool::new(false),
        }
    }

    pub fn start(&'static self, host: &'static impl OwnerHost) {
        if !first(&self.started) {
            return;
        }
        spawn(
            host,
            "remote-alerts",
            "remote_alerts_thread_failed",
            move || loop {
                if host.engine_running() {
                    self.refresh(host);
                } else {
                    self.clear(host);
                }
                rightkit_wait::named("remote alerts poll").settle(EVERY);
            },
        );
    }

    pub fn holds_card(&self) -> bool {
        let state = locked(&self.state);
        state.requests.is_shown() || state.admin.is_shown()
    }

    /// Answers the drawn card `of`; nothing happens unless this queue still shows it.
    pub fn choose(
        &'static self,
        host: &'static impl OwnerHost,
        of: &CardRef,
        choice: Option<Choice>,
    ) {
        match of.kind {
            CardKind::Unlock => {
                let unlock = locked(&self.state).unlock.clone();
                let Some(unlock) = unlock.filter(|unlock| unlock.id == of.id) else {
                    return;
                };
                match choice {
                    Some(Choice::Accept) => self.authenticate(host, unlock, Way::Pin),
                    Some(Choice::Decline) => self.authenticate(host, unlock, Way::Deny),
                    Some(Choice::Retry) => self.authenticate(host, unlock, Way::Reset),
                    _ => {}
                }
            }
            CardKind::Waiting => self.choose_admin(host, &of.id, choice),
            CardKind::Requests => {
                if !matches!(choice, Some(Choice::Accept | Choice::Close)) {
                    return;
                }
                {
                    let mut state = locked(&self.state);
                    if !state.requests.shows(&of.id) {
                        return;
                    }
                    state.requests.dismiss_shown();
                    host.close();
                }
                if choice == Some(Choice::Accept) {
                    host.open_approvals();
                }
            }
            _ => {}
        }
    }

    fn refresh(&self, host: &impl OwnerHost) {
        let alerts_on = host.alerts_on();
        take_owner_settings(host);
        if let Ok(reply) = host.poll(PENDING, json!({})) {
            let mut requests = requests_of(&reply, now_seconds());
            if !alerts_on {
                requests.retain(|request| request.unlock);
            }
            self.apply(host, &requests);
        }
        self.show_admin(host, alerts_on);
    }

    fn show_admin(&self, host: &impl OwnerHost, alerts_on: bool) {
        let waiting: Vec<Waiting> = if alerts_on {
            match host.poll(ADMIN, json!({})) {
                Ok(reply) => waiting_of(&reply),
                Err(_) => return,
            }
        } else {
            Vec::new()
        };
        let mut state = locked(&self.state);
        state.admin.retain(|id| waiting.iter().any(|w| w.id == id));
        if state.requests.is_shown() {
            state.admin.yield_slot();
            return;
        }
        let open: Vec<&Waiting> = waiting
            .iter()
            .filter(|w| !state.admin.is_dismissed(&w.id))
            .collect();
        let ids: Vec<String> = open.iter().map(|w| w.id.clone()).collect();
        match state.admin.present(&ids) {
            Present::Keep => {}
            Present::Close => host.close(),
            Present::Show => {
                let of = CardRef::new(CardKind::Waiting, CardQueue::listing(&ids));
                host.show_waiting(&of, &open);
            }
        }
    }

    fn choose_admin(&self, host: &'static impl OwnerHost, listing: &str, choice: Option<Choice>) {
        let ids = {
            let mut state = locked(&self.state);
            if !state.admin.shows(listing) {
                return;
            }
            let ids = state.admin.dismiss_shown();
            if ids.is_some() {
                host.close();
            }
            ids
        };
        let Some(ids) = ids else {
            return;
        };
        if choice != Some(Choice::Decline) {
            return;
        }
        spawn(
            host,
            "admin-cancel",
            "admin_cancel_thread_failed",
            move || {
                for id in ids {
                    if let Err(failure) = host.call(ADMIN, json!({"op": "cancel", "id": id})) {
                        host.log(
                            "admin_cancel_failed",
                            &[("reason", failure.reason().as_str())],
                        );
                    }
                }
            },
        );
    }

    fn apply(&self, host: &impl OwnerHost, requests: &[Request]) {
        if let Some(first) = requests.iter().find(|request| request.unlock) {
            let known = locked(&self.state)
                .capability
                .as_ref()
                .is_some_and(|(id, _, _)| id == &first.id);
            if !known {
                let pin_set = unlock::pin_is_set(host);
                let owner_key = host.owner_key_enrolled();
                locked(&self.state).capability = Some((first.id.clone(), pin_set, owner_key));
            }
        }
        let mode = host.owner_mode();
        let mut state = locked(&self.state);
        state
            .requests
            .retain(|id| requests.iter().any(|request| request.id == id));
        let mut open: Vec<&Request> = requests
            .iter()
            .filter(|request| !state.requests.is_dismissed(&request.id))
            .collect();
        open.sort_by_key(|request| !request.unlock);
        if open.is_empty() {
            state.unlock = None;
        }
        let ids: Vec<String> = open.iter().map(|request| request.id.clone()).collect();
        match state.requests.present(&ids) {
            Present::Keep => return,
            Present::Close => {
                host.close();
                return;
            }
            Present::Show => {}
        }
        let first = open[0];
        if first.unlock {
            let (pin_set, owner_key) = state
                .capability
                .as_ref()
                .filter(|(id, _, _)| id == &first.id)
                .map_or((false, false), |(_, pin_set, owner_key)| {
                    (*pin_set, *owner_key)
                });
            let unlock = UnlockCard {
                id: first.id.clone(),
                digest: first.digest.clone(),
                summary: first.summary.clone(),
                client: first.client.clone(),
                ways: UnlockWays {
                    pin_set,
                    owner_key,
                    mode,
                },
                error: None,
            };
            host.show_unlock(&CardRef::new(CardKind::Unlock, &*unlock.id), &unlock);
            state.unlock = Some(unlock);
        } else {
            state.unlock = None;
            let of = CardRef::new(CardKind::Requests, CardQueue::listing(&ids));
            host.show_requests(&of, &open);
        }
    }

    fn clear(&self, host: &impl OwnerHost) {
        let mut state = locked(&self.state);
        state.unlock = None;
        state.capability = None;
        let requests = state.requests.clear();
        let admin = state.admin.clear();
        if requests || admin {
            host.close();
        }
    }

    fn authenticate(&'static self, host: &'static impl OwnerHost, unlock: UnlockCard, way: Way) {
        if way == Way::Pin && !unlock.ways.can_unlock() {
            return;
        }
        if way == Way::Reset && !unlock.ways.offers_reset() {
            return;
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let spawned = spawn(host, "unlock", "remote_unlock_thread_failed", move || {
            self.run_way(host, &unlock, way);
            self.busy.store(false, Ordering::SeqCst);
            self.refresh(host);
        });
        if !spawned {
            self.busy.store(false, Ordering::SeqCst);
        }
    }

    fn run_way(&'static self, host: &'static impl OwnerHost, unlock: &UnlockCard, way: Way) {
        let (id, digest) = (&unlock.id, &unlock.digest);
        match way {
            Way::Deny => match unlock::deny(host, id, digest) {
                Ok(()) => self.answered(host, id),
                Err(why) => self.show_error(host, unlock, why.text(|| host.unconfirmed_text())),
            },
            Way::Reset => {
                let submit = Box::new(move |pin: String| {
                    let answer = unlock::reset_pin(host, &pin, |challenge, client| {
                        host.sign_recover(challenge, client, &pin)
                    });
                    step(host, answer)
                });
                host.pin_dialog(PinAsk::Reset, submit);
            }
            Way::Pin if unlock.ways.uses_hello() => {
                match host.sign_unlock(id, digest, &unlock.client) {
                    Ok(sig) => match unlock::approve_signed(host, id, digest, &sig) {
                        Ok(()) => self.answered(host, id),
                        Err(why) => {
                            self.show_error(host, unlock, why.text(|| host.unconfirmed_text()))
                        }
                    },
                    Err(text) => self.show_error(host, unlock, text),
                }
            }
            Way::Pin => {
                let id = unlock.id.clone();
                let digest = unlock.digest.clone();
                let submit = Box::new(move |pin: String| {
                    let repair = || host.confirm_repair();
                    let answer = unlock::approve_with_pin(host, &id, &digest, &pin, repair);
                    if answer == PinAnswer::Done {
                        self.answered(host, &id);
                    }
                    step(host, answer)
                });
                let ask = PinAsk::Unlock {
                    summary: &unlock.summary,
                };
                host.pin_dialog(ask, submit);
            }
        }
    }

    fn answered(&self, host: &impl OwnerHost, id: &str) {
        let mut state = locked(&self.state);
        state.unlock = None;
        if state.requests.answered(id) {
            host.close();
        }
    }

    fn show_error(&self, host: &impl OwnerHost, unlock: &UnlockCard, text: String) {
        let mut state = locked(&self.state);
        if state
            .unlock
            .as_ref()
            .is_none_or(|current| current.id != unlock.id)
        {
            return;
        }
        let mut updated = unlock.clone();
        updated.error = Some(text);
        host.show_unlock(&CardRef::new(CardKind::Unlock, &*updated.id), &updated);
        state.unlock = Some(updated);
    }
}

fn step(host: &impl OwnerHost, answer: PinAnswer) -> PinStep {
    match answer {
        PinAnswer::Done => PinStep::Done,
        PinAnswer::Retry(why) => PinStep::Retry(why.text(|| host.unconfirmed_text())),
        PinAnswer::Stop(why) => PinStep::Stop(why.text(|| host.unconfirmed_text())),
    }
}

fn take_owner_settings(host: &impl OwnerHost) {
    let Ok(reply) = host.poll(SETTINGS_TAKE, json!({})) else {
        return;
    };
    let Some(changes) = reply.get("changes").and_then(Value::as_array) else {
        return;
    };
    for change in changes {
        let Some(key) = change.get("key").and_then(Value::as_str) else {
            continue;
        };
        host.owner_change(key, change.get("value"));
    }
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::scripted::Scripted;

    impl OwnerHost for Scripted {
        fn alerts_on(&self) -> bool {
            true
        }
        fn owner_key_enrolled(&self) -> bool {
            false
        }
        fn sign_unlock(&self, _: &str, _: &str, _: &str) -> Result<Value, String> {
            Err("no key".to_string())
        }
        fn sign_recover(&self, _: &str, _: &str, _: &str) -> Result<Value, String> {
            Err("no key".to_string())
        }
        fn owner_change(&self, _: &str, _: Option<&Value>) {}
        fn show_unlock(&self, of: &CardRef, _: &UnlockCard) {
            self.draw(of);
        }
        fn show_requests(&self, of: &CardRef, _: &[&Request]) {
            self.draw(of);
        }
        fn show_waiting(&self, of: &CardRef, _: &[&Waiting]) {
            self.draw(of);
        }
        fn close(&self) {
            self.take_down(&[CardKind::Unlock, CardKind::Requests, CardKind::Waiting]);
        }
        fn open_approvals(&self) {}
        fn confirm_repair(&self) -> bool {
            false
        }
        fn unconfirmed_text(&self) -> String {
            String::new()
        }
    }

    fn unlock_request(id: &str) -> Request {
        Request {
            id: id.to_string(),
            origin: String::new(),
            summary: String::new(),
            client: String::new(),
            digest: "d".to_string(),
            unlock: true,
            payment: None,
        }
    }

    #[test]
    fn a_press_answers_only_the_card_it_was_drawn_on() {
        let queue: &'static OwnerQueue = Box::leak(Box::default());
        let host = Scripted::new();
        queue.apply(host, &[unlock_request("a")]);
        let old = CardRef::new(CardKind::Unlock, "a");
        assert_eq!(host.drawn(), Some(old.clone()));
        queue.apply(host, &[unlock_request("b")]);
        queue.choose(host, &old, Some(Choice::Decline));
        let other = CardRef::new(CardKind::Browser, "b");
        queue.choose(host, &other, Some(Choice::Accept));
        assert!(!queue.busy.load(Ordering::SeqCst));
        assert!(!host.called("remote.unlock.decide"));
        assert_eq!(host.drawn(), Some(CardRef::new(CardKind::Unlock, "b")));
    }
}
