//! The browser extension's pairing with this app (contract C7).
//!
//! An extension install makes an ECDSA P-256 key pair once. The owner approves its public half in the app window, and
//! from then on the browser host passes on only requests that key signed, each with a counter higher than the last.
//! A password fill also spends a single-use token made by an earlier `gesture` request, which the extension sends only
//! for a click in its pop-up. That token is for one site, one item and one page load (document id and frame).
//!
//! ```text
//! the browser host, on the sibling service:
//! vault.browser.pair       {key}                   -> {state: "paired" | "pending", code}
//! vault.browser.authorize  {key, body, signature}  -> {} or, for `gesture`, {token, expires_in}
//!
//! the window:
//! vault.browser.pairings                           -> {paired: [{key, code, paired_at}], pending: [{key, code}]}
//! vault.browser.pair_decide {key, approve}         -> {}
//! vault.browser.unpair      {key}                  -> {}
//! vault.browser.never_list                         -> {origins}   the sites never offered a save; unlocked only
//! vault.browser.never_remove {origin}              -> {}          unlocked only
//! ```
//!
//! `body` is the JSON text `{"method": .., "params": .., "counter": ..}` and `signature` is over its exact bytes, so
//! nothing is re-encoded between signing and checking. `key` is the uncompressed SEC1 point and `signature` is `r || s`,
//! both base64. `code` is six digits of the key's SHA-256: the pop-up and the app show it, and the owner compares them.
//! Nothing here says which program is at the other end of the browser host; it says the request came from a holder of
//! a key the owner approved.
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64ct::{Base64, Encoding};
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use rightkit_password_vault::engine::{JobResult, VaultHandle};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::offers::{Asker, Offers};
use crate::popup::{self, PopupVault, POPUP_ORIGIN};
use crate::window::WindowModule;
use crate::{invalid, lock, now_secs, refuse, Slot};

pub const AUTHORIZE: &str = "vault.browser.authorize";
pub const PAIR: &str = "vault.browser.pair";

/// The window's side.
pub const METHODS: &[&str] = &[
    "vault.browser.pairings",
    "vault.browser.pair_decide",
    "vault.browser.unpair",
    "vault.browser.never_list",
    "vault.browser.never_remove",
];

/// How long a click's token may be spent.
pub const TOKEN_LIFE: Duration = Duration::from_secs(15);
/// How long a pairing request waits for the owner.
const PENDING_LIFE: Duration = Duration::from_secs(5 * 60);
// The record is one credential-store entry, and Windows holds 2,560 bytes in one.
const MAX_PAIRED: usize = 8;
const MAX_PENDING: usize = 4;
const MAX_TOKENS: usize = 16;
const MAX_BODY_BYTES: usize = 16 * 1024;

/// Where the paired keys and their counters are kept. It must be a place another program cannot quietly write.
pub trait PairingStore: Send + Sync + 'static {
    fn load(&self) -> Result<Option<Vec<u8>>, String>;
    fn save(&self, bytes: &[u8]) -> Result<(), String>;
}

#[derive(Serialize, Deserialize, Clone)]
struct Paired {
    key: String,
    counter: u64,
    paired_at: u64,
}

struct Pending {
    key: String,
    at: Instant,
}

struct Token {
    value: String,
    key: String,
    origin: String,
    item_id: String,
    /// The page load the click was on: the browser's document id and frame. A pop-up click has none.
    page: Option<(String, u64)>,
    until: Instant,
}

#[derive(Default)]
struct State {
    pending: Vec<Pending>,
    tokens: Vec<Token>,
}

/// The signed text.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    method: String,
    #[serde(default)]
    params: Value,
    counter: u64,
}

/// Spends the click token in `params`, which must have been made with `key` for this origin and item. It is used up
/// whether or not it matches.
fn spend(
    state: &mut State,
    params: &Value,
    key: &str,
    origin: &str,
    item_id: &str,
    page: Option<(String, u64)>,
) -> JobResult<()> {
    let token = text(params, "token")
        .map_err(|_| refuse("no_gesture", "that needs a click in the pop-up"))?;
    let at = state
        .tokens
        .iter()
        .position(|t| t.value == token)
        .ok_or_else(|| refuse("no_gesture", "that click was already used or is old"))?;
    let token = state.tokens.remove(at);
    if token.key != key || token.origin != origin || token.item_id != item_id || token.page != page
    {
        return Err(refuse("no_gesture", "that click was for something else"));
    }
    Ok(())
}

/// The page load named by `params`, which a click on a page must say and a pop-up click has none of.
fn page_of(params: &Value, origin: &str) -> JobResult<Option<(String, u64)>> {
    if origin == POPUP_ORIGIN {
        return Ok(None);
    }
    let document = text(params, "document_id")?;
    let frame = params
        .get("frame_id")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("`frame_id` must be a number"))?;
    if document.is_empty() {
        return Err(invalid("`document_id` must name the page's document"));
    }
    Ok(Some((document.to_string(), frame)))
}

pub struct BrowserPairing {
    store: Box<dyn PairingStore>,
    state: Mutex<State>,
    vault: Slot,
    popup: OnceLock<PopupVault>,
    /// The logins offered to each browser for a captured sign-in.
    offers: Mutex<Offers>,
}

fn text<'a>(params: &'a Value, name: &str) -> JobResult<&'a str> {
    params
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("`{name}` must be text")))
}

fn public_key(encoded: &str) -> JobResult<VerifyingKey> {
    Base64::decode_vec(encoded)
        .ok()
        .filter(|bytes| bytes.len() == 65)
        .and_then(|bytes| VerifyingKey::from_sec1_bytes(&bytes).ok())
        .ok_or_else(|| invalid("`key` is not a P-256 public key"))
}

/// Six digits of the key's SHA-256, for the owner to compare.
fn code_of(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    let number = digest
        .iter()
        .take(4)
        .fold(0u32, |all, byte| (all << 8) | u32::from(*byte));
    format!("{:06}", number % 1_000_000)
}

fn unpaired() -> rightkit_password_vault::engine::JobError {
    refuse("unpaired", "this browser is not paired with the app")
}

fn store_failed(error: String) -> rightkit_password_vault::engine::JobError {
    refuse("key_store", error)
}

impl BrowserPairing {
    pub fn new(store: Box<dyn PairingStore>) -> Arc<BrowserPairing> {
        Arc::new(BrowserPairing {
            store,
            state: Mutex::new(State::default()),
            vault: Slot::default(),
            popup: OnceLock::new(),
            offers: Mutex::default(),
        })
    }

    /// Lets paired extensions use the pop-up's requests. Without it they are refused.
    pub fn serve_popup(&self, vault: PopupVault) {
        // Set once, when the engine is put together.
        self.popup.get_or_init(|| vault);
    }

    fn paired(&self) -> JobResult<Vec<Paired>> {
        match self.store.load().map_err(store_failed)? {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| refuse("key_store", "the pairing record cannot be read")),
            None => Ok(Vec::new()),
        }
    }

    fn keep(&self, paired: &[Paired]) -> JobResult<()> {
        let bytes = serde_json::to_vec(paired)
            .map_err(|_| refuse("error", "the pairing record could not be written"))?;
        self.store.save(&bytes).map_err(store_failed)
    }

    /// An extension asks to be paired. Writes nothing: the owner decides in the window.
    pub fn pair(&self, params: &Value, now: Instant) -> JobResult<Value> {
        let key = text(params, "key")?;
        public_key(key)?;
        let code = code_of(key);
        let mut state = lock(&self.state);
        if self.paired()?.iter().any(|p| p.key == key) {
            return Ok(json!({ "state": "paired", "code": code }));
        }
        state.pending.retain(|p| now < p.at + PENDING_LIFE);
        if !state.pending.iter().any(|p| p.key == key) {
            if state.pending.len() >= MAX_PENDING {
                state.pending.remove(0);
            }
            state.pending.push(Pending {
                key: key.to_string(),
                at: now,
            });
        }
        Ok(json!({ "state": "pending", "code": code }))
    }

    /// Checks one signed request: a paired key, its signature over these bytes, a counter not seen before, and for a
    /// fill the token of a click on the same page and item.
    pub fn authorize(&self, params: &Value, now: Instant) -> JobResult<Value> {
        let key = text(params, "key")?;
        let body = text(params, "body")?;
        if body.len() > MAX_BODY_BYTES {
            return Err(invalid("the request is too large"));
        }
        let signature = Base64::decode_vec(text(params, "signature")?)
            .ok()
            .and_then(|bytes| Signature::from_slice(&bytes).ok())
            .ok_or_else(|| invalid("`signature` is not a P-256 signature"))?;
        // The state lock spans the read and the write of the counter.
        let mut state = lock(&self.state);
        let mut paired = self.paired()?;
        let entry = paired
            .iter_mut()
            .find(|p| p.key == key)
            .ok_or_else(unpaired)?;
        public_key(key)?
            .verify(body.as_bytes(), &signature)
            .map_err(|_| refuse("bad_signature", "the request's signature does not match"))?;
        let body: Body =
            serde_json::from_str(body).map_err(|_| invalid("the signed request is not valid"))?;
        if body.counter <= entry.counter {
            return Err(refuse("replayed", "that request was already made"));
        }
        entry.counter = body.counter;
        self.keep(&paired)?;
        state.tokens.retain(|t| now < t.until);
        // A session belongs to the browser it was given to.
        let session = body.params.get("session").and_then(Value::as_str);
        if let Some(session) = session {
            if self.vault.get()?.session_is_anothers(key, session) {
                return Err(crate::locked());
            }
        }
        match body.method.as_str() {
            "gesture" => {
                let origin = text(&body.params, "origin")?.to_string();
                let item_id = text(&body.params, "item_id")?.to_string();
                let page = page_of(&body.params, &origin)?;
                let mut random = [0u8; 16];
                getrandom::fill(&mut random)
                    .map_err(|_| refuse("error", "no random numbers are available"))?;
                let value = Base64::encode_string(&random);
                if state.tokens.len() >= MAX_TOKENS {
                    state.tokens.remove(0);
                }
                state.tokens.push(Token {
                    value: value.clone(),
                    key: key.to_string(),
                    origin,
                    item_id,
                    page,
                    until: now + TOKEN_LIFE,
                });
                Ok(json!({ "token": value, "expires_in": TOKEN_LIFE.as_secs() }))
            }
            "fill" => {
                let origin = text(&body.params, "origin")?;
                let item_id = text(&body.params, "item_id")?;
                if body.params.get("token").is_none() {
                    return Err(refuse("no_gesture", "a fill needs a click in the pop-up"));
                }
                let page = page_of(&body.params, origin)?;
                spend(&mut state, &body.params, key, origin, item_id, page)?;
                if let Some(popup) = self.popup.get() {
                    popup.used(item_id);
                }
                Ok(json!({}))
            }
            name => {
                let Some(call) = popup::lookup(name) else {
                    return Ok(json!({}));
                };
                if let Some(bound) = call.click {
                    let item_id = match bound {
                        popup::Click::Named(name) => text(&body.params, name)?,
                        popup::Click::Fixed(id) => id,
                    };
                    spend(&mut state, &body.params, key, POPUP_ORIGIN, item_id, None)?;
                }
                // A device unlock waits on the person: nothing is held while the command runs.
                drop(state);
                let popup = self.served()?;
                let handle = self.vault.get()?;
                // Who the native host says it is; not part of what the extension signed.
                let said = |name: &str| params.get(name).and_then(Value::as_str).unwrap_or("-");
                let host = format!("{} {}", said("browser"), said("extension"));
                // The window and the pop-up both show the code, so the person can tell two browsers apart.
                let code = code_of(key);
                let result = handle.as_extension(key, &host, &code, session, || {
                    let asker = Asker {
                        key,
                        offers: &self.offers,
                    };
                    popup.run(&handle, call, &body.params, &asker)
                })?;
                Ok(json!({ "result": result }))
            }
        }
    }

    fn unlocked(&self) -> JobResult<()> {
        let handle = self.vault.get()?;
        handle.access().with(|vault| {
            if vault.is_unlocked() {
                Ok(())
            } else {
                Err(crate::locked())
            }
        })
    }

    fn served(&self) -> JobResult<&PopupVault> {
        self.popup
            .get()
            .ok_or_else(|| refuse("unknown_method", "this app serves no pop-up"))
    }

    fn decide(&self, params: &Value, now: Instant) -> JobResult<Value> {
        let key = text(params, "key")?;
        let approve = params
            .get("approve")
            .and_then(Value::as_bool)
            .ok_or_else(|| invalid("`approve` must be true or false"))?;
        if approve {
            self.unlocked()?;
        }
        let mut state = lock(&self.state);
        state.pending.retain(|p| now < p.at + PENDING_LIFE);
        let at = state
            .pending
            .iter()
            .position(|p| p.key == key)
            .ok_or_else(|| refuse("unknown", "that request is gone"))?;
        if approve {
            let mut paired = self.paired()?;
            if paired.len() >= MAX_PAIRED {
                return Err(refuse("full", "remove a paired browser first"));
            }
            paired.push(Paired {
                key: key.to_string(),
                counter: 0,
                paired_at: now_secs(),
            });
            self.keep(&paired)?;
        }
        state.pending.remove(at);
        Ok(json!({}))
    }

    fn pairings(&self, now: Instant) -> JobResult<Value> {
        let mut state = lock(&self.state);
        state.pending.retain(|p| now < p.at + PENDING_LIFE);
        let paired: Vec<Value> = self
            .paired()?
            .iter()
            .map(|p| json!({ "key": p.key, "code": code_of(&p.key), "paired_at": p.paired_at }))
            .collect();
        let pending: Vec<Value> = state
            .pending
            .iter()
            .map(|p| json!({ "key": p.key, "code": code_of(&p.key) }))
            .collect();
        Ok(json!({ "paired": paired, "pending": pending }))
    }

    fn unpair(&self, params: &Value) -> JobResult<Value> {
        let key = text(params, "key")?;
        let mut state = lock(&self.state);
        let mut paired = self.paired()?;
        paired.retain(|p| p.key != key);
        self.keep(&paired)?;
        state.tokens.retain(|t| t.key != key);
        lock(&self.offers).drop_key(key);
        if let Ok(handle) = self.vault.get() {
            handle.end_browser(key);
        }
        Ok(json!({}))
    }
}

impl WindowModule for BrowserPairing {
    fn methods(&self) -> &'static [&'static str] {
        METHODS
    }

    fn attach(&self, handle: VaultHandle) {
        self.vault.set(handle);
    }

    fn call(&self, method: &str, params: &Value) -> JobResult<Value> {
        match method {
            "vault.browser.pairings" => self.pairings(Instant::now()),
            "vault.browser.pair_decide" => self.decide(params, Instant::now()),
            "vault.browser.unpair" => self.unpair(params),
            // Unlocked only: which sites the owner visits is shown to nobody else through the window.
            "vault.browser.never_list" => {
                self.unlocked()?;
                self.served()?.never_sites()
            }
            "vault.browser.never_remove" => {
                self.unlocked()?;
                self.served()?.never_remove(params)
            }
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        }
    }

    fn on_lock(&self) {
        lock(&self.state).tokens.clear();
        lock(&self.offers).clear();
        if let Some(popup) = self.popup.get() {
            if let Some(queue) = &popup.fill_queue {
                queue.clear();
            }
        }
    }
}

#[cfg(test)]
#[path = "pairing_tests.rs"]
mod tests;
