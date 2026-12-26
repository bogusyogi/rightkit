//! Browser sign-ins waiting on paired devices: each device's requests and sessions are polled,
//! expired and answered ones dropped, one card chosen, and an approval signed for exactly the
//! request on it. The card callbacks run with the queue locked, so they only publish.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use crate::pending::text;
use crate::worker::{CardKind, CardRef, Choice, Shell, first, locked, spawn};

const EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone)]
pub struct SignInRequest {
    pub id: String,
    pub device: Device,
    pub sites: Vec<String>,
    pub chat: String,
    pub reason: String,
}

#[derive(Clone)]
pub struct SignInSession {
    pub id: String,
    pub device: Device,
    pub sites: Vec<String>,
    pub chat: String,
}

#[derive(Clone)]
pub enum BrowserCard {
    Session(SignInSession),
    Request(SignInRequest),
}

/// An answer a browser card offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// Open the live view of a session.
    Open,
    Approve,
    Deny,
}

impl Offer {
    pub fn choice(self) -> Choice {
        match self {
            Self::Open | Self::Approve => Choice::Accept,
            Self::Deny => Choice::Decline,
        }
    }
}

impl BrowserCard {
    /// The answers the card offers. A computer that cannot sign offers no approval.
    pub fn offers(&self, signing: bool) -> &'static [Offer] {
        match self {
            Self::Session(_) => &[Offer::Open],
            Self::Request(_) if signing => &[Offer::Approve, Offer::Deny],
            Self::Request(_) => &[Offer::Deny],
        }
    }

    /// Only a session's card can be closed without answering it.
    pub fn closable(&self) -> bool {
        matches!(self, Self::Session(_))
    }

    fn key(&self, error: bool) -> String {
        match self {
            Self::Session(session) => format!("session:{}", session.id),
            Self::Request(request) => format!("request:{}:{error}", request.id),
        }
    }
}

pub trait BrowserHost: Shell {
    /// Whether the owner switched the feature on.
    fn enabled(&self) -> bool;
    /// Whether another card holds the one place.
    fn slot_taken(&self) -> bool;
    fn sign(&self, request: &str, action: &str, nonce: &str) -> Result<Value, String>;
    /// `signing`: this computer can approve; `error`: why the last approval of it failed.
    fn show(&self, of: &CardRef, card: &BrowserCard, signing: bool, error: Option<&str>);
    /// Takes down a browser card; another queue's card stays.
    fn close(&self);
    fn open_live_view(&self);
}

struct State {
    requests: Vec<SignInRequest>,
    sessions: Vec<SignInSession>,
    busy: BTreeSet<String>,
    answered: BTreeSet<String>,
    errors: BTreeMap<String, String>,
    signing: bool,
    shown: Option<(String, BrowserCard)>,
}

pub struct BrowserQueue {
    state: Mutex<State>,
    busy: AtomicBool,
    started: AtomicBool,
}

impl Default for BrowserQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserQueue {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                requests: Vec::new(),
                sessions: Vec::new(),
                busy: BTreeSet::new(),
                answered: BTreeSet::new(),
                errors: BTreeMap::new(),
                signing: false,
                shown: None,
            }),
            busy: AtomicBool::new(false),
            started: AtomicBool::new(false),
        }
    }

    pub fn start(&'static self, host: &'static impl BrowserHost) {
        if !first(&self.started) {
            return;
        }
        spawn(
            host,
            "browser-alerts",
            "browser_alerts_thread_failed",
            move || loop {
                if host.enabled() && host.engine_running() {
                    self.refresh(host);
                } else {
                    self.clear(host);
                }
                rightkit_wait::named("browser alerts refresh").settle(EVERY);
            },
        );
    }

    pub fn holds_card(&self) -> bool {
        locked(&self.state).shown.is_some()
    }

    fn refresh(&self, host: &impl BrowserHost) {
        let Ok(reply) = host.poll("device.list", json!({})) else {
            return;
        };
        let devices = devices_of(&reply);
        let now_ms = rightkit_time::unix_millis_now() as u64;
        let mut requests = Vec::new();
        let mut sessions = Vec::new();
        for device in &devices {
            let Some(pending) = rows(host, "browser.remote.pending", &device.id) else {
                return;
            };
            requests.extend(requests_on(&pending, device, now_ms));
            let Some(listed) = rows(host, "browser.remote.sessions", &device.id) else {
                return;
            };
            sessions.extend(sessions_on(&listed, device));
        }
        let signing = !requests.is_empty() && host.owner_mode() != "pin" && host.signing_path();
        {
            let mut state = locked(&self.state);
            let answered = state.answered.clone();
            state.requests = requests
                .into_iter()
                .filter(|r| !answered.contains(&r.id))
                .collect();
            state.sessions = sessions
                .into_iter()
                .filter(|s| !answered.contains(&s.id))
                .collect();
            state.signing = signing;
            let live: BTreeSet<String> = state.requests.iter().map(|r| r.id.clone()).collect();
            state.errors.retain(|id, _| live.contains(id));
        }
        self.present(host);
    }

    fn present(&self, host: &impl BrowserHost) {
        let taken = host.slot_taken();
        let mut state = locked(&self.state);
        if taken {
            state.shown = None;
            return;
        }
        let Some(card) = next_card(&state) else {
            if state.shown.take().is_some() {
                host.close();
            }
            return;
        };
        let error = match &card {
            BrowserCard::Request(request) => state.errors.get(&request.id).cloned(),
            BrowserCard::Session(_) => None,
        };
        let key = card.key(error.is_some());
        if state.shown.as_ref().is_some_and(|(shown, _)| *shown == key) {
            return;
        }
        let of = CardRef::new(CardKind::Browser, key.as_str());
        host.show(&of, &card, state.signing, error.as_deref());
        state.shown = Some((key, card));
    }

    fn clear(&self, host: &impl BrowserHost) {
        let mut state = locked(&self.state);
        state.requests.clear();
        state.sessions.clear();
        state.errors.clear();
        state.busy.clear();
        if state.shown.take().is_some() {
            host.close();
        }
    }

    /// `id` is the drawn card's; nothing happens unless that card is still shown.
    pub fn choose(
        &'static self,
        host: &'static impl BrowserHost,
        id: &str,
        choice: Option<Choice>,
    ) {
        let card = {
            let mut state = locked(&self.state);
            let shown = state.shown.clone().filter(|(key, _)| key == id);
            let Some((_, card)) = shown else {
                return;
            };
            match (&card, choice) {
                (BrowserCard::Session(session), Some(Choice::Accept | Choice::Close)) => {
                    state.answered.insert(session.id.clone());
                    state.sessions.retain(|s| s.id != session.id);
                    state.shown = None;
                    host.close();
                }
                (BrowserCard::Request(_), Some(Choice::Accept | Choice::Decline)) => {}
                _ => return,
            }
            card
        };
        match card {
            BrowserCard::Session(_) => {
                if choice == Some(Choice::Accept) {
                    host.open_live_view();
                }
                self.present(host);
            }
            BrowserCard::Request(request) => {
                self.answer(host, request, choice == Some(Choice::Accept));
            }
        }
    }

    fn answer(
        &'static self,
        host: &'static impl BrowserHost,
        request: SignInRequest,
        approve: bool,
    ) {
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        {
            let mut state = locked(&self.state);
            state.busy.insert(request.id.clone());
            state.errors.remove(&request.id);
            state.shown = None;
            host.close();
        }
        let id = request.id.clone();
        let spawned = spawn(
            host,
            "browser-answer",
            "browser_answer_thread_failed",
            move || {
                let outcome = decide(host, &request, approve);
                {
                    let mut state = locked(&self.state);
                    state.busy.remove(&request.id);
                    match outcome {
                        Ok(()) => {
                            state.answered.insert(request.id.clone());
                            state.requests.retain(|r| r.id != request.id);
                        }
                        Err(reason) => {
                            state.errors.insert(request.id.clone(), reason);
                        }
                    }
                }
                self.busy.store(false, Ordering::SeqCst);
                self.present(host);
            },
        );
        if !spawned {
            self.busy.store(false, Ordering::SeqCst);
            locked(&self.state).busy.remove(&id);
        }
    }
}

fn next_card(state: &State) -> Option<BrowserCard> {
    if let Some(session) = state.sessions.first() {
        return Some(BrowserCard::Session(session.clone()));
    }
    state
        .requests
        .iter()
        .find(|r| !state.busy.contains(&r.id))
        .map(|r| BrowserCard::Request(r.clone()))
}

fn decide(host: &impl BrowserHost, request: &SignInRequest, approve: bool) -> Result<(), String> {
    let device = request.device.id.as_str();
    let id = request.id.as_str();
    if !approve {
        return host
            .call("browser.remote.deny", json!({"device": device, "id": id}))
            .map(|_| ())
            .map_err(|failure| failure.reason());
    }
    let challenge = host
        .call(
            "browser.remote.challenge",
            json!({"device": device, "id": id}),
        )
        .map_err(|failure| failure.reason())?;
    let nonce = challenge
        .get("nonce")
        .and_then(Value::as_str)
        .filter(|nonce| !nonce.is_empty())
        .ok_or_else(|| "The computer sent no challenge".to_string())?;
    let action = challenge
        .pointer("/sign/action")
        .and_then(Value::as_str)
        .filter(|action| !action.is_empty())
        .ok_or_else(|| "The challenge named nothing to sign".to_string())?;
    let sig = host.sign(id, action, nonce)?;
    host.call(
        "browser.remote.approve",
        json!({"device": device, "id": id, "nonce": nonce, "sig": sig}),
    )
    .map(|_| ())
    .map_err(|failure| failure.reason())
}

fn sites_of(row: &Value) -> Vec<String> {
    row.get("sites")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|site| site.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn devices_of(reply: &Value) -> Vec<Device> {
    let Some(list) = reply.get("devices").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter(|row| text(row, "state").as_deref() != Some("revoked"))
        .filter_map(|row| {
            let id = text(row, "deviceId").filter(|id| !id.is_empty())?;
            let name = text(row, "name")
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.clone());
            Some(Device { id, name })
        })
        .collect()
}

/// Requests naming a site that have not expired at `now_ms`.
fn requests_on(pending: &[Value], device: &Device, now_ms: u64) -> Vec<SignInRequest> {
    pending
        .iter()
        .filter_map(|row| {
            let id = text(row, "id").filter(|id| !id.is_empty())?;
            let sites = sites_of(row);
            let expired = row
                .get("expires_ms")
                .and_then(Value::as_u64)
                .is_some_and(|expires| expires > 0 && expires <= now_ms);
            if sites.is_empty() || expired {
                return None;
            }
            Some(SignInRequest {
                id,
                device: device.clone(),
                sites,
                chat: text(row, "chat").unwrap_or_default(),
                reason: text(row, "reason").unwrap_or_default(),
            })
        })
        .collect()
}

fn sessions_on(listed: &[Value], device: &Device) -> Vec<SignInSession> {
    listed
        .iter()
        .filter(|row| text(row, "state").as_deref() == Some("needs-owner"))
        .filter_map(|row| {
            Some(SignInSession {
                id: text(row, "session").filter(|id| !id.is_empty())?,
                device: device.clone(),
                sites: sites_of(row),
                chat: text(row, "chat").unwrap_or_default(),
            })
        })
        .collect()
}

fn rows(host: &impl BrowserHost, method: &str, device: &str) -> Option<Vec<Value>> {
    let reply = host.poll(method, json!({"device": device})).ok()?;
    reply.as_array().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::scripted::Scripted;

    impl BrowserHost for Scripted {
        fn enabled(&self) -> bool {
            false
        }
        fn slot_taken(&self) -> bool {
            false
        }
        fn sign(&self, _: &str, _: &str, _: &str) -> Result<Value, String> {
            Err("no key".to_string())
        }
        fn show(&self, of: &CardRef, _: &BrowserCard, _: bool, _: Option<&str>) {
            self.draw(of);
        }
        fn close(&self) {
            self.take_down(&[CardKind::Browser]);
        }
        fn open_live_view(&self) {}
    }

    #[test]
    fn only_a_computer_that_can_sign_offers_approval() {
        let card = BrowserCard::Request(SignInRequest {
            id: "r".to_string(),
            device: Device {
                id: "m".to_string(),
                name: "m".to_string(),
            },
            sites: vec!["a.test".to_string()],
            chat: String::new(),
            reason: String::new(),
        });
        assert_eq!(card.offers(true), [Offer::Approve, Offer::Deny]);
        assert_eq!(card.offers(false), [Offer::Deny]);
        assert!(!card.closable());
    }

    #[test]
    fn a_session_offers_only_its_live_view_and_can_be_closed() {
        let card = BrowserCard::Session(SignInSession {
            id: "s".to_string(),
            device: Device {
                id: "m".to_string(),
                name: "m".to_string(),
            },
            sites: vec!["a.test".to_string()],
            chat: String::new(),
        });
        assert_eq!(card.offers(true), [Offer::Open]);
        assert_eq!(card.offers(false), [Offer::Open]);
        assert!(card.closable());
    }

    #[test]
    fn switching_the_feature_off_leaves_another_queues_card() {
        let queue: &'static BrowserQueue = Box::leak(Box::default());
        let host = Scripted::new();
        host.reply("device.list", json!({"devices": [{"deviceId": "m"}]}));
        host.reply(
            "browser.remote.pending",
            json!([{"id": "r", "sites": ["a.test"]}]),
        );
        host.reply("browser.remote.sessions", json!([]));
        queue.refresh(host);
        assert!(queue.holds_card());
        let unlock = CardRef::new(CardKind::Unlock, "u");
        host.draw(&unlock);
        queue.clear(host);
        assert!(!queue.holds_card());
        assert_eq!(host.drawn(), Some(unlock));
    }

    #[test]
    fn only_deny_declines() {
        assert_eq!(Offer::Open.choice(), Choice::Accept);
        assert_eq!(Offer::Approve.choice(), Choice::Accept);
        assert_eq!(Offer::Deny.choice(), Choice::Decline);
    }
}
