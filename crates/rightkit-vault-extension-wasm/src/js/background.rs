//! The background controller: the only part of the extension that talks to the native host.
//!
//! * Origin, tab, frame and document come from the browser (webNavigation, sender), never from a page or a message body.
//! * A fill starts only from the extension's own popup (a user gesture), never by a page or on load.
//! * Every fill, reveal, list, capture and save first asks the engine, through the host, whether an agent session is
//!   active (the lockdown). Nothing is cached across operations.
//! * Navigation, frame, focus and lockdown are re-verified after the host answers and before anything is delivered.
//! * Secrets live only in one call's locals, plus one pending captured login in memory. Nothing is written to storage.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use js_sys::{Function, Promise};
use serde_json::{json, Map, Value};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use super::fill::{
    require_open, transaction, until_approved, Ports, Spec, APPROVAL_POLL_MS, APPROVAL_WAIT_MS,
};
use super::host::{Client, SESSION_ALARM};
use super::{call, call_async, fire, get, js, now, object, set_timeout, settled, value, Fail, Res};
use crate::rules::frames::{self, FillTarget, FrameSnapshot};
use crate::rules::holds::{self, Captured, Offer, PendingStore, PENDING_TTL_MS};
use crate::rules::lockdown::{self, Event, LockState};
use crate::rules::login::{self, PageReport};
use crate::rules::plan::{self, CardSelection, FillPlan};
use crate::rules::routing::{self, types, Action, Mode, Relay, Sender};
use crate::rules::{page, wire};

/// How long the popup waits while the person answers Touch ID or Hello.
const UNLOCK_TIMEOUT_MS: f64 = 90_000.0;
/// The wire version rightkit-vault-native-host answers.
const HOST_PROTOCOL: f64 = 1.0;

const REQUEST_TIMEOUT_MS: f64 = 15000.0;
const POLL_MINUTES: f64 = 0.5;
const MAX_MATCHES: usize = 50;
const MAX_CHOICES: usize = 50;
const MAX_ITEM_ID_CHARS: usize = 128;

/// The limits an app may override.
#[wasm_bindgen]
pub fn background_defaults() -> JsValue {
    js(
        &json!({ "requestTimeoutMs": REQUEST_TIMEOUT_MS as u32, "pollMinutes": POLL_MINUTES,
        "maxMatches": MAX_MATCHES, "maxChoices": MAX_CHOICES, "maxItemIdChars": MAX_ITEM_ID_CHARS }),
    )
}

struct Options {
    popup_page: String,
    poll_minutes: f64,
    max_matches: usize,
    max_choices: usize,
    max_item_id_chars: usize,
    signer: Option<JsValue>,
    offers_badge: Option<String>,
    gesture_script: Option<String>,
    poll_alarm: String,
    badge: Value,
    card_labels: Value,
    address_labels: Value,
}

#[derive(Default)]
struct Shared {
    pending: PendingStore,
    /// The number of the last capture held.
    last_capture: u64,
    lock: Option<LockState>,
    /// The state this worker has put on the toolbar and the pages. None until it has announced one: they may still show
    /// what an earlier worker left, so the first answer is announced even when it equals the initial state.
    announced: Option<&'static str>,
}

impl Shared {
    fn lock(&self) -> LockState {
        self.lock.clone().unwrap_or_else(lockdown::initial)
    }
}

struct Core {
    api: JsValue,
    /// `(tabId, documentId, script)`: loads the packaged page script into exactly that document.
    inject: Function,
    options: Options,
    shared: RefCell<Shared>,
}

struct Bg {
    core: Rc<Core>,
    host: Rc<Client>,
}

impl Core {
    fn mode(&self) -> Mode {
        let gesture = self.options.gesture_script.is_some();
        Mode {
            gesture,
            offers: gesture && self.options.offers_badge.is_some(),
        }
    }

    fn badge(&self, tab: Option<&JsValue>, text: &str) {
        let details = object(&[("text", &text.into())]);
        if let Some(tab) = tab {
            super::set(&details, "tabId", tab);
        }
        fire(&get(&self.api, "action"), "setBadgeText", &[&details]);
    }

    fn clear_badge(&self, tab: &JsValue) {
        self.badge(Some(tab), "");
    }

    fn drop_all_pending(&self) {
        let tabs = self.shared.borrow_mut().pending.clear();
        for tab in tabs {
            self.clear_badge(&(tab as f64).into());
        }
    }

    fn drop_pending(&self, tab: &JsValue) {
        let dropped = tab_number(tab).is_some_and(|t| self.shared.borrow_mut().pending.drop_tab(t));
        if dropped {
            self.clear_badge(tab);
        }
    }

    fn next_capture(&self) -> u64 {
        let mut shared = self.shared.borrow_mut();
        shared.last_capture = holds::next_capture(shared.last_capture, js_sys::Date::now());
        shared.last_capture
    }

    /// Whether a sign-in nobody touched the page for must leave the unanswered capture of the tab alone.
    fn held_back(&self, tab: &JsValue, activated: bool) -> bool {
        let number = tab_number(tab).unwrap_or_default();
        !activated && self.shared.borrow().pending.waiting(number, now())
    }

    /// Whether an answer naming `id` is about what the tab holds.
    fn answers(&self, tab: &JsValue, id: Option<u64>) -> Result<(), &'static str> {
        let number = tab_number(tab).unwrap_or_default();
        self.shared.borrow().pending.answers(number, id)
    }

    /// The capture an answer was about is dropped, unless the person can try again. A newer one stays.
    fn settle(&self, tab: &JsValue, id: Option<u64>, answered: &Res<()>, keeps: fn(&str) -> bool) {
        let again = answered
            .as_ref()
            .err()
            .is_some_and(|fail| keeps(fail.code()));
        if !again && self.answers(tab, id).is_ok() {
            self.drop_pending(tab);
        }
    }

    fn apply_lock(self: &Rc<Self>, event: Event) -> LockState {
        let state = {
            let mut shared = self.shared.borrow_mut();
            let state = lockdown::next(&shared.lock(), event);
            shared.lock = Some(state.clone());
            state
        };
        // An agent at work, an app that cannot say there is none, or a lost host: no held password outlives it.
        if self.mode().offers && lockdown::must_purge(&state) {
            self.drop_all_pending();
        }
        if !self.mode().gesture {
            if lockdown::must_purge(&state) {
                self.drop_all_pending();
            }
            let kind = state.kind();
            if self.shared.borrow().announced != Some(kind) {
                self.shared.borrow_mut().announced = Some(kind);
                let text = self
                    .options
                    .badge
                    .get(kind)
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.badge(None, text);
                let core = self.clone();
                spawn_local(async move { core.broadcast_lock(kind).await });
            }
        }
        state
    }

    async fn broadcast_lock(&self, state: &str) {
        let tabs_api = get(&self.api, "tabs");
        let Ok(tabs) = call_async(&tabs_api, "query", &[&js(&json!({}))]).await else {
            return;
        };
        let message = js(&json!({ "type": types::LOCK, "state": state }));
        for tab in js_sys::Array::from(&tabs).iter() {
            let id = get(&tab, "id");
            if !id.is_undefined() {
                fire(
                    &tabs_api,
                    "sendMessage",
                    &[&id, &message, &js(&json!({ "frameId": 0 }))],
                );
            }
        }
    }
}

fn tab_number(tab: &JsValue) -> Option<i64> {
    tab.as_f64().filter(|n| n.fract() == 0.0).map(|n| n as i64)
}

/// A page's description: the report the rules read, and the facts it was judged from.
struct Described {
    report: PageReport,
    raw: Value,
}

impl Bg {
    async fn host_call(&self, method: &str, params: Value) -> Res<Value> {
        Ok(value(&self.host.ask(method, js(&params), None).await?))
    }

    async fn snapshot(&self, tab: &JsValue, frame: i64) -> Res<FrameSnapshot> {
        let query = object(&[("tabId", tab), ("frameId", &(frame as f64).into())]);
        let found =
            call_async(&get(&self.core.api, "webNavigation"), "getFrame", &[&query]).await?;
        if !found.is_object() {
            return Err("no_frame".into());
        }
        Ok(FrameSnapshot {
            tab_id: tab_number(tab).unwrap_or_default(),
            frame_id: frame,
            parent_frame_id: get(&found, "parentFrameId").as_f64().unwrap_or(-1.0) as i64,
            document_id: get(&found, "documentId").as_string(),
            document_lifecycle: get(&found, "documentLifecycle").as_string(),
            url: get(&found, "url").as_string().unwrap_or_default(),
            error_occurred: get(&found, "errorOccurred").as_bool() == Some(true),
        })
    }

    async fn send_page(&self, tab: &JsValue, target: &FillTarget, message: &Value) -> Res<Value> {
        let options = js(&json!({ "documentId": target.document_id }));
        // The message names the document and never a frame id beside it (Chromium refuses both).
        let reply = call_async(
            &get(&self.core.api, "tabs"),
            "sendMessage",
            &[tab, &js(message), &options],
        )
        .await?;
        Ok(value(&reply))
    }

    async fn write(&self, tab: &JsValue, target: &FillTarget, message: Value) -> Res<()> {
        let reply = self.send_page(tab, target, &message).await?;
        if reply.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }
        if let Some(reason) = page::judge_write_refusal(&reply, &message) {
            return Err(Fail::Refused(reason.into()));
        }
        let reason = reply
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        Err(Fail::Refused(
            reason.unwrap_or_else(|| "fill_failed".into()),
        ))
    }

    async fn deliver_plan(
        &self,
        tab: &JsValue,
        target: &FillTarget,
        planned: (FillPlan, Value),
    ) -> Res<()> {
        let (plan, raw) = planned;
        if plan
            .steps
            .iter()
            .any(|s| crate::rules::js_len(&s.value) > page::MAX_VALUE_CHARS)
        {
            return Err("bad_message".into());
        }
        let keys: Vec<&str> = plan.steps.iter().map(|s| s.field_key.as_str()).collect();
        let steps: Vec<Value> = plan
            .steps
            .iter()
            .map(|s| json!({ "fieldKey": s.field_key, "value": s.value }))
            .collect();
        let message = json!({ "type": types::WRITE, "origin": target.origin, "formId": plan.binding.form_id,
            "steps": steps, "expect": page::expectations_for_origin(&raw, &plan.binding.form_id, &keys, &target.origin) });
        self.write(tab, target, message).await
    }

    async fn choices(&self, target: &FillTarget, kind: &str) -> Res<Value> {
        let mut params = wire::page_params(target);
        set_member(&mut params, "kind", kind.into());
        let found = self.host_call("profiles", params).await?;
        Ok(serde_json::to_value(wire::profile_choices_of(
            &found,
            self.core.options.max_choices,
        ))
        .unwrap_or_default())
    }

    /// What to show instead of the list while the app's owner has not approved this browser; None once it has.
    async fn pairing_needed(&self) -> Res<Option<Value>> {
        let Some(signer) = &self.core.options.signer else {
            return Ok(None);
        };
        let key = call_async(signer, "publicKey", &[]).await?;
        let answer = self
            .host
            .ask("pair", object(&[("key", &key)]), None)
            .await?;
        if get(&answer, "state").as_string().as_deref() == Some("paired") {
            return Ok(None);
        }
        let code = value(&get(&answer, "code"));
        let code = match code {
            Value::Null => String::new(),
            Value::String(s) => s,
            other => other.to_string(),
        };
        Ok(Some(json!({ "lock": "unpaired", "code": code })))
    }

    async fn popup_state(&self, tab: &JsValue) -> Res<Value> {
        if let Some(unpaired) = self.pairing_needed().await? {
            return Ok(unpaired);
        }
        let state = self.confirm().await?;
        let verdict = lockdown::guard(&state, now());
        let mut out = json!({
            "lock": if verdict.is_ok() { "open" } else { lockdown::banner(&state) },
            "exists": false, "unlocked": false, "origin": null, "matches": [], "cards": [], "addresses": [],
            "pending": null,
        });
        if verdict.is_err() {
            return Ok(out);
        }
        let mut status = self.host_call("status", json!({})).await?;
        // An extension that keeps unlocked gets a new session after its browser restarted.
        if self.core.options.signer.is_some()
            && status.get("exists") == Some(&Value::Bool(true))
            && status.get("unlocked") == Some(&Value::Bool(false))
        {
            let resumed = self.host_call("popup.status", json!({})).await;
            if resumed.is_ok_and(|s| s.get("unlocked") == Some(&Value::Bool(true))) {
                status = self.host_call("status", json!({})).await?;
            }
        }
        let flag = |name: &str| status.get(name) == Some(&Value::Bool(true));
        set_member(&mut out, "exists", flag("exists").into());
        set_member(&mut out, "unlocked", flag("unlocked").into());
        if !flag("unlocked") {
            // Only an app that says so takes the device unlock away; an older one says nothing.
            if status.get("device_unlock_ready") == Some(&Value::Bool(false)) {
                set_member(&mut out, "deviceUnlock", false.into());
            }
            return Ok(out);
        }
        let gesture = self.core.mode().gesture;
        if gesture {
            self.active_tab(tab).await?;
        }
        let target = self.target(tab).await?;
        set_member(&mut out, "origin", target.origin.clone().into());
        if gesture {
            set_member(&mut out, "documentId", target.document_id.clone().into());
        }
        let found = self
            .host_call("matches", wire::page_params(&target))
            .await?;
        let items = wire::summaries_of(&found, self.core.options.max_matches);
        set_member(
            &mut out,
            "matches",
            serde_json::to_value(&items).unwrap_or_default(),
        );
        set_member(&mut out, "cards", self.choices(&target, "card").await?);
        set_member(
            &mut out,
            "addresses",
            self.choices(&target, "identity").await?,
        );
        if gesture && !self.core.mode().offers {
            return Ok(out);
        }
        let number = tab_number(tab).unwrap_or_default();
        let held = self
            .core
            .shared
            .borrow_mut()
            .pending
            .get(number, now(), &target.origin)
            .map(|h| (h.username.clone(), h.offer.clone(), h.id));
        let id = held.as_ref().and_then(|held| held.2);
        let pending = match held.map(|(username, offer, _)| (username, offer)) {
            // The app said what keeping it would do.
            Some((username, Some(offer))) if gesture => {
                let mut pending = json!({ "username": username,
                    "updateId": (offer.kind == "update").then_some("offer"), "updateTitle": offer.title, "never": true });
                if let (false, Some(pending)) =
                    (offer.candidates.is_empty(), pending.as_object_mut())
                {
                    pending.insert("choices".into(), json!(offer.candidates));
                }
                Some(pending)
            }
            Some((username, _)) if !gesture => {
                let update = frames::propose_update(&username, &items);
                Some(
                    json!({ "username": username, "updateId": update.map(|u| &u.id),
                    "updateTitle": update.map(|u| &u.title) }),
                )
            }
            _ => None,
        };
        match pending {
            Some(mut pending) => {
                // Every answer to it names this capture.
                if let Some(map) = pending.as_object_mut() {
                    map.insert("captureId".into(), json!(id));
                }
                set_member(&mut out, "pending", pending)
            }
            None => self.core.clear_badge(tab),
        }
        Ok(out)
    }

    /// The capture the answer names, if it is still the tab's and for the origin the tab shows.
    async fn held_for(&self, tab: &JsValue, id: Option<u64>) -> Res<(FillTarget, Captured)> {
        require_open(self).await?;
        self.active_tab(tab).await?;
        let target = self.target(tab).await?;
        let number = tab_number(tab).unwrap_or_default();
        let held = self
            .core
            .shared
            .borrow_mut()
            .pending
            .get(number, now(), &target.origin)
            .cloned();
        // Saved under the origin it was typed on, or not at all.
        let held = held.ok_or_else(|| Fail::from("nothing_to_save"))?;
        // Read after the last wait, so what is written is what was drawn.
        if id.is_none() || held.id != id {
            return Err("offer_replaced".into());
        }
        Ok((target, held))
    }

    async fn save_captured(&self, tab: &JsValue, update: &Value, id: Option<u64>) -> Res<()> {
        let saved = async {
            let (target, held) = self.held_for(tab, id).await?;
            let params = wire::capture_params(&target, &held.username, &held.password, update);
            self.host_call("capture", params).await.map(drop)
        }
        .await;
        self.core.settle(tab, id, &saved, holds::keeps_after_queue);
        saved
    }

    /// The person's answer to an offer: keep it (as the login picked among the offer's candidates, or as the app
    /// decides), or never ask on this site again. It is dropped here unless the person can try again.
    async fn answer_offer(
        &self,
        tab: &JsValue,
        never: bool,
        choice: Option<String>,
        id: Option<u64>,
    ) -> Res<()> {
        let answered = async {
            let (_, held) = self.held_for(tab, id).await?;
            if never {
                self.host_call("popup.never", json!({ "origin": held.origin })).await.map(drop)
            } else {
                // Only a login the held offer names: a later sign-in may have replaced the one the popup drew.
                let chosen = match &choice {
                    None => None,
                    Some(id) => Some((
                        id,
                        held.offer
                            .as_ref()
                            .filter(|offer| offer.names(id))
                            .ok_or_else(|| Fail::from("not_offered"))?,
                    )),
                };
                let click = json!({ "origin": "popup", "item_id": held.origin });
                let token = self.host_call("gesture", click).await?;
                let mut keep = json!({ "origin": held.origin, "username": held.username, "password": held.password,
                    "token": token.get("token") });
                if let Some(keep) = keep.as_object_mut() {
                    if let Some((id, offer)) = chosen {
                        keep.insert("id".into(), json!(id));
                        keep.insert("offer".into(), json!(offer.offer));
                    } else if let Some(offer) = held.offer.as_ref() {
                        if offer.kind == "new" {
                            // Drawn as "save new": the app must not update anything for it.
                            keep.insert("new".into(), true.into());
                        } else if let Some(shown) = &offer.id {
                            // Drawn as "update": no other login than the one shown.
                            keep.insert("id".into(), json!(shown));
                            keep.insert("offer".into(), json!(offer.offer));
                        }
                    }
                }
                self.host_call("popup.keep", keep).await.map(drop)
            }
        }
        .await;
        self.core.settle(tab, id, &answered, holds::keeps_after);
        answered
    }

    /// A submitted login, offered only if the app says keeping it would change something.
    async fn offer(
        &self,
        tab: JsValue,
        origin: String,
        capture: page::Capture,
        activated: bool,
    ) -> Res<()> {
        require_open(self).await?;
        if self.core.held_back(&tab, activated) {
            return Ok(());
        }
        let params =
            json!({ "origin": origin, "username": capture.username, "password": capture.password });
        let verdict = self.host_call("popup.offer", params).await?;
        let Some(offer) = Offer::read(&verdict) else {
            return Ok(());
        };
        // One may have been held while the app answered.
        if self.core.held_back(&tab, activated) {
            return Ok(());
        }
        let number = tab_number(&tab).unwrap_or_default();
        let id = Some(self.core.next_capture());
        self.core.shared.borrow_mut().pending.set(
            number,
            Captured {
                id,
                origin,
                username: capture.username,
                password: capture.password,
                at: now(),
                offer: Some(offer),
            },
        );
        // No alarm runs here: the offer's own timer drops it. A worker stopped sooner has dropped it already.
        let core = self.core.clone();
        let tab_again = tab.clone();
        let expire = Closure::once_into_js(move || {
            let gone = core.shared.borrow_mut().pending.expire(number, id, now());
            if gone {
                core.clear_badge(&tab_again);
            }
        });
        set_timeout(&expire, PENDING_TTL_MS);
        let text = self.core.options.offers_badge.clone().unwrap_or_default();
        self.core.badge(Some(&tab), &text);
        Ok(())
    }

    async fn captured(&self, message: &Value, sender: &JsValue) -> Res<()> {
        // The origin is the browser's own report of the sender, not a field of the message.
        let url = get(sender, "url").as_string().unwrap_or_default();
        let origin = frames::propose_origin(&url).map_err(Fail::from)?;
        let Some(capture) = page::judge_capture(message).map_err(Fail::from)? else {
            return Ok(());
        };
        if !frames::valid_capture_fields(&capture.username, &capture.password) {
            return Err("bad_message".into());
        }
        let tab = get(&get(sender, "tab"), "id");
        let activated = holds::by_the_person(message);
        if self.core.mode().offers {
            return self.offer(tab, origin, capture, activated).await;
        }
        // Nothing is kept while an agent session is active or the engine cannot say there is none.
        require_open(self).await?;
        if self.core.held_back(&tab, activated) {
            return Ok(());
        }
        let id = Some(self.core.next_capture());
        self.core.shared.borrow_mut().pending.set(
            tab_number(&tab).unwrap_or_default(),
            Captured {
                id,
                origin,
                username: capture.username,
                password: capture.password,
                at: now(),
                offer: None,
            },
        );
        let text = self
            .core
            .options
            .badge
            .get("pending")
            .and_then(Value::as_str)
            .unwrap_or("");
        self.core.badge(Some(&tab), text);
        Ok(())
    }

    /// One popup request about the vault, relayed. The app checks all of it.
    async fn relay(&self, method: &JsValue, raw: &JsValue) -> Res<JsValue> {
        let method = method.as_string().unwrap_or_default();
        let mut params = match value(raw) {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        if let Relay::Clicked { item_id } =
            routing::relay(&method, &Value::Object(params.clone())).map_err(Fail::from)?
        {
            let mut click = json!({ "origin": "popup" });
            if let Some(id) = item_id {
                set_member(&mut click, "item_id", id);
            }
            let made = self.host_call("gesture", click).await?;
            if let Some(token) = made.get("token") {
                params.insert("token".into(), token.clone());
            }
        }
        let timeout = (method == "popup.unlock").then_some(UNLOCK_TIMEOUT_MS);
        let answer = self
            .host
            .ask(&method, js(&Value::Object(params)), timeout)
            .await?;
        if method == "popup.lock" {
            self.host.forget_session();
        }
        Ok(answer)
    }

    /// Tells the app this browser is still here, which keeps its session; drops a session the app no longer knows.
    async fn beat(&self) {
        if self.host.token().await.is_none() {
            return;
        }
        let Ok(status) = self.host_call("popup.status", json!({})).await else {
            return;
        };
        let flag = |name: &str| status.get(name) == Some(&Value::Bool(true));
        // A token still waiting for the app's window is kept.
        if !flag("unlocked") && !flag("waiting") {
            self.host.forget_session();
        }
    }

    fn item_id(&self, raw: &JsValue) -> Res<String> {
        let id = value(raw);
        wire::valid_item_id(&id, self.core.options.max_item_id_chars)
            .map(str::to_string)
            .ok_or_else(|| "bad_item".into())
    }

    /// The fill's ports for a popup choice. With the injected page script, the fill goes only to the document the popup
    /// was opened on.
    fn gesture(&self, document: &JsValue) -> Res<Gesture<'_>> {
        if !self.core.mode().gesture {
            return Ok(Gesture {
                bg: self,
                document: None,
            });
        }
        let document = document
            .as_string()
            .filter(|d| !d.is_empty())
            .ok_or_else(|| Fail::from("navigated"))?;
        Ok(Gesture {
            bg: self,
            document: Some(document),
        })
    }

    async fn fill_login(&self, document: &JsValue, tab: &JsValue, item: &JsValue) -> Res<()> {
        let ports = self.gesture(document)?;
        let item = self.item_id(item)?;
        transaction(
            &ports,
            tab,
            &LoginFill {
                bg: self,
                tab,
                item,
                name_only: Cell::new(false),
            },
        )
        .await
    }

    async fn fill_code(&self, document: &JsValue, tab: &JsValue, item: &JsValue) -> Res<()> {
        let ports = self.gesture(document)?;
        let item = self.item_id(item)?;
        transaction(
            &ports,
            tab,
            &CodeFill {
                ports: &ports,
                bg: self,
                tab,
                item,
            },
        )
        .await
    }

    async fn fill_card(
        &self,
        document: &JsValue,
        tab: &JsValue,
        item: &JsValue,
        with_code: &JsValue,
    ) -> Res<()> {
        let ports = self.gesture(document)?;
        let item = self.item_id(item)?;
        let cvc = with_code
            .as_bool()
            .ok_or_else(|| Fail::from("bad_message"))?;
        transaction(
            &ports,
            tab,
            &CardFill {
                ports: &ports,
                bg: self,
                tab,
                item,
                cvc,
            },
        )
        .await
    }

    async fn fill_address(
        &self,
        document: &JsValue,
        tab: &JsValue,
        item: &JsValue,
        address: &JsValue,
    ) -> Res<()> {
        let ports = self.gesture(document)?;
        let item = self.item_id(item)?;
        let address = if address.is_undefined() || address.is_null() {
            None
        } else {
            Some(self.item_id(address)?)
        };
        transaction(
            &ports,
            tab,
            &AddressFill {
                ports: &ports,
                bg: self,
                tab,
                item,
                address,
            },
        )
        .await
    }

    /// One message, already routed: the reply's result.
    async fn act(&self, action: Action, message: JsValue, sender: JsValue) -> Res<JsValue> {
        let field = |name: &str| get(&message, name);
        let tab = field("tabId");
        let capture_id = field("captureId").as_f64().map(|id| id as u64);
        let empty = || js(&json!({}));
        match action {
            Action::Relay => return self.relay(&field("method"), &field("params")).await,
            Action::State => return Ok(js(&self.popup_state(&tab).await?)),
            Action::Fill => {
                let (document, item) = (field("documentId"), field("itemId"));
                // A page with no sign-in form may be asking for the one-time code. Neither attempt asks for a secret
                // before it has found where it would go.
                match self.fill_login(&document, &tab, &item).await {
                    Err(Fail::Refused(code)) if code == "no_login_form" => {
                        self.fill_code(&document, &tab, &item).await?
                    }
                    other => other?,
                }
            }
            Action::Card => {
                self.fill_card(
                    &field("documentId"),
                    &tab,
                    &field("itemId"),
                    &field("withCode"),
                )
                .await?
            }
            Action::Address => {
                self.fill_address(
                    &field("documentId"),
                    &tab,
                    &field("itemId"),
                    &field("addressId"),
                )
                .await?
            }
            Action::KeepOffer => {
                let choice = field("choiceId").as_string();
                self.answer_offer(&tab, false, choice, capture_id).await?
            }
            Action::Never => self.answer_offer(&tab, true, None, capture_id).await?,
            Action::SaveCaptured => {
                let update = value(&field("updateId"));
                self.save_captured(&tab, &update, capture_id).await?
            }
            Action::Dismiss { holds } => {
                if holds && tab.as_f64().is_some() {
                    self.core.answers(&tab, capture_id).map_err(Fail::from)?;
                    self.core.drop_pending(&tab);
                }
            }
            Action::LockStateOpen => return Ok(js(&json!({ "state": "open" }))),
            Action::LockStateAsk => {
                // A recent confirmation is reused for a page's notice; an operation never is.
                let state = self.core.shared.borrow().lock();
                let state = if lockdown::guard(&state, now()).is_ok() {
                    state
                } else {
                    self.confirm().await?
                };
                return Ok(js(&json!({ "state": state.kind() })));
            }
            Action::Captured => self.captured(&value(&message), &sender).await?,
        }
        Ok(empty())
    }

    fn route(&self, message: &JsValue, sender: &JsValue) -> Res<Action> {
        let kind = get(message, "type")
            .as_string()
            .ok_or_else(|| Fail::from("bad_message"))?;
        let runtime = get(&self.core.api, "runtime");
        let popup = call(
            &runtime,
            "getURL",
            &[&self.core.options.popup_page.as_str().into()],
        )?
        .as_string()
        .unwrap_or_default();
        let tab = get(sender, "tab");
        let url = get(sender, "url").as_string();
        let from = Sender {
            own_extension: get(sender, "id") == get(&runtime, "id"),
            has_tab: !tab.is_undefined(),
            tab_id: tab_number(&get(&tab, "id")),
            frame_id: get(sender, "frameId").as_f64().map(|f| f as i64),
            url: url.as_deref(),
        };
        routing::route(&kind, from, &popup, self.core.mode()).map_err(Fail::from)
    }
}

fn set_member(object: &mut Value, name: &str, v: Value) {
    if let Some(map) = object.as_object_mut() {
        map.insert(name.into(), v);
    }
}

impl Ports for Bg {
    type Page = Described;

    fn now(&self) -> f64 {
        now()
    }

    /// Ask the engine now. The request's own send time stamps the answer. Any failure is "unconfirmed".
    async fn confirm(&self) -> Res<LockState> {
        let sent_at = now();
        Ok(match self.host_call("lockdown", json!({})).await {
            Ok(raw) => self.core.apply_lock(Event::Reply {
                raw: &raw,
                at: sent_at,
            }),
            Err(error) => self.core.apply_lock(Event::Failure { code: error.code() }),
        })
    }

    async fn active_tab(&self, tab: &JsValue) -> Res<()> {
        let query = js(&json!({ "active": true, "lastFocusedWindow": true }));
        let found = call_async(&get(&self.core.api, "tabs"), "query", &[&query]).await?;
        let active = js_sys::Array::from(&found).get(0);
        if !active.is_object() || get(&active, "id") != *tab {
            return Err("focus_changed".into());
        }
        Ok(())
    }

    /// The top frame of the tab: active, https, with a document id, agreeing with the tab. Only frame 0 is offered.
    async fn target(&self, tab: &JsValue) -> Res<FillTarget> {
        if tab_number(tab).is_none() {
            return Err("bad_tab".into());
        }
        let top = self.snapshot(tab, 0).await?;
        let target = frames::check_fill_frame(&top, &top, &[]).map_err(Fail::from)?;
        let found = call_async(&get(&self.core.api, "tabs"), "get", &[tab]).await?;
        let status = get(&found, "status").as_string();
        let url = get(&found, "url").as_string();
        if !frames::tab_agrees_with_top(status.as_deref(), url.as_deref(), &top) {
            let loading = status.is_some_and(|s| s != "complete");
            return Err(if loading { "page_loading" } else { "navigated" }.into());
        }
        Ok(target)
    }

    /// The reply is data: every field is checked by type and size before any rule sees it.
    async fn describe(&self, tab: &JsValue, document: &str) -> Res<Described> {
        let message = js(&json!({ "type": types::DESCRIBE }));
        let options = js(&json!({ "documentId": document }));
        let reply = call_async(
            &get(&self.core.api, "tabs"),
            "sendMessage",
            &[tab, &message, &options],
        )
        .await?;
        let failed = || Fail::from("describe_failed");
        if !reply.is_object() || get(&reply, "ok").as_bool() != Some(true) {
            return Err(failed());
        }
        let raw = value(&get(&reply, "result"));
        let report = page::judge_report(&raw)
            .and_then(|r| login::parse_page_report(&r))
            .ok_or_else(failed)?;
        Ok(Described { report, raw })
    }
}

struct Gesture<'a> {
    bg: &'a Bg,
    document: Option<String>,
}

impl Ports for Gesture<'_> {
    type Page = Described;

    fn now(&self) -> f64 {
        now()
    }
    async fn confirm(&self) -> Res<LockState> {
        self.bg.confirm().await
    }
    async fn active_tab(&self, tab: &JsValue) -> Res<()> {
        self.bg.active_tab(tab).await
    }
    async fn target(&self, tab: &JsValue) -> Res<FillTarget> {
        self.bg.target(tab).await
    }
    async fn describe(&self, tab: &JsValue, document: &str) -> Res<Described> {
        self.bg.describe(tab, document).await
    }

    async fn prepare(&self, target: &FillTarget) -> Res<()> {
        let Some(shown) = &self.document else {
            return Ok(());
        };
        if target.document_id != *shown {
            return Err("navigated".into());
        }
        let script = self
            .bg
            .core
            .options
            .gesture_script
            .clone()
            .unwrap_or_default();
        let failed = |_| Fail::from("describe_failed");
        let tab = JsValue::from(target.tab_id as f64);
        let promised = self
            .bg
            .core
            .inject
            .call3(
                &JsValue::NULL,
                &tab,
                &target.document_id.as_str().into(),
                &script.into(),
            )
            .map_err(|_| Fail::from("describe_failed"))?;
        let results = settled(promised).await.map_err(failed)?;
        if !js_sys::Array::is_array(&results) {
            return Err("describe_failed".into());
        }
        let results = js_sys::Array::from(&results);
        let first = results.get(0);
        if results.length() != 1
            || get(&first, "frameId").as_f64() != Some(0.0)
            || get(&first, "documentId").as_string().as_deref() != Some(&target.document_id)
        {
            return Err("navigated".into());
        }
        Ok(())
    }
}

/// The password form of the page, or else its user name step.
fn login_or_refuse(page: &Described, target: &FillTarget) -> Res<login::Chosen> {
    login::choose_fill(&page.report, &page.raw, target).map_err(Fail::from)
}

struct LoginFill<'a> {
    bg: &'a Bg,
    tab: &'a JsValue,
    item: String,
    /// The page asks for the user name alone, so no password is asked for.
    name_only: Cell<bool>,
}

impl Spec<Described> for LoginFill<'_> {
    type Answer = Value;
    type Step = (login::Chosen, Value, Value);

    /// Refuses before any secret is asked for when the page has no login form accepted here.
    fn precheck(&self, page: &Described, target: &FillTarget) -> Res<()> {
        let chosen = login_or_refuse(page, target)?;
        self.name_only
            .set(matches!(chosen, login::Chosen::UserName(_)));
        Ok(())
    }
    async fn ask(&self, target: &FillTarget) -> Res<Value> {
        // The host's `matches` already gives the user name, for this page's logins only. `fill` would reveal the
        // password, so it is not called, and no click token is made: only `fill` would spend it.
        if self.name_only.get() {
            let found = self
                .bg
                .host_call("matches", wire::page_params(target))
                .await?;
            let max = self.bg.core.options.max_matches;
            return wire::username_of(&found, &self.item, max).map_err(Fail::from);
        }
        // With pairing the fill spends the single-use token of this click, bound to this page load.
        let token = if self.bg.core.options.signer.is_some() {
            let made = self
                .bg
                .host_call("gesture", wire::gesture_params(target, &self.item))
                .await?;
            Some(made.get("token").cloned().unwrap_or_default())
        } else {
            None
        };
        self.bg
            .host_call(
                "fill",
                wire::fill_params(target, &self.item, token.as_ref()),
            )
            .await
    }
    fn check(&self, secret: &Value) -> Res<()> {
        let wanted = if self.name_only.get() {
            "username"
        } else {
            "password"
        };
        match secret.get(wanted).and_then(Value::as_str) {
            Some(value) if !value.is_empty() => Ok(()),
            _ => Err("no_secret".into()),
        }
    }
    fn plan(
        &self,
        before: &Described,
        after: &Described,
        target: &FillTarget,
        secret: &Value,
    ) -> Res<Self::Step> {
        let chosen = login_or_refuse(after, target)?;
        login::same_step(&login_or_refuse(before, target)?, &chosen).map_err(Fail::from)?;
        Ok((chosen, after.raw.clone(), secret.clone()))
    }
    async fn deliver(&self, target: &FillTarget, (chosen, raw, secret): Self::Step) -> Res<()> {
        let username = match secret.get("username") {
            Some(Value::String(s)) => s.clone(),
            None | Some(Value::Null) => String::new(),
            Some(other) => other.to_string(),
        };
        let login = match chosen {
            login::Chosen::Password(login) => login,
            login::Chosen::UserName(step) => {
                if crate::rules::js_len(&username) > page::MAX_VALUE_CHARS {
                    return Err("bad_message".into());
                }
                let message = page::user_name_write(&step, &raw, &target.origin, &username);
                return self.bg.write(self.tab, target, message).await;
            }
        };
        let password = wire::text_of(secret.get("password"));
        let mut steps = Vec::new();
        let mut keys = Vec::new();
        if let Some(user_key) = login
            .username_key
            .as_deref()
            .filter(|_| !username.is_empty())
        {
            keys.push(user_key);
            steps.push(json!({ "fieldKey": user_key, "value": username }));
        }
        keys.push(login.password_key.as_str());
        steps.push(json!({ "fieldKey": login.password_key, "value": password }));
        let message = json!({
            "type": types::FILL_PAGE,
            "origin": target.origin,
            "formId": login.form_id,
            "passwordKey": login.password_key,
            "usernameKey": login.username_key,
            "username": username,
            "password": password,
            "steps": steps,
            "expect": page::expectations_for_origin(&raw, &login.form_id, &keys, &target.origin),
        });
        let reply = self.bg.send_page(self.tab, target, &message).await?;
        if reply.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }
        // When only the optional username field changed, Rust decides to retry with the password step alone.
        if page::login_password_only_fallback(&reply, &message) {
            let pw_only = json!({
                "type": types::FILL_PAGE,
                "origin": target.origin,
                "formId": login.form_id,
                "passwordKey": login.password_key,
                "usernameKey": Value::Null,
                "username": "",
                "password": password,
                "steps": [{ "fieldKey": login.password_key, "value": password }],
                "expect": page::expectations_for_origin(&raw, &login.form_id, &[login.password_key.as_str()], &target.origin),
            });
            return self.bg.write(self.tab, target, pw_only).await;
        }
        if let Some(reason) = page::judge_write_refusal(&reply, &message) {
            return Err(Fail::Refused(reason.into()));
        }
        let reason = reply
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        Err(Fail::Refused(
            reason.unwrap_or_else(|| "fill_failed".into()),
        ))
    }
}

/// An answer the owner approves in the app: asked again while it is pending.
async fn approved<P: Ports>(
    bg: &Bg,
    ports: &P,
    tab: &JsValue,
    target: &FillTarget,
    method: &str,
    params: Value,
) -> Res<Value> {
    until_approved(
        ports,
        tab,
        target,
        || bg.host_call(method, params.clone()),
        APPROVAL_WAIT_MS,
        APPROVAL_POLL_MS,
    )
    .await
}

struct CodeFill<'a> {
    ports: &'a Gesture<'a>,
    bg: &'a Bg,
    tab: &'a JsValue,
    item: String,
}

impl Spec<Described> for CodeFill<'_> {
    type Answer = Value;
    type Step = (wire::CodeField, Value, String);

    fn precheck(&self, page: &Described, target: &FillTarget) -> Res<()> {
        wire::code_field(&page.report, target)
            .map(drop)
            .map_err(Fail::from)
    }
    async fn ask(&self, target: &FillTarget) -> Res<Value> {
        let mut params = wire::page_params(target);
        set_member(&mut params, "item_id", self.item.clone().into());
        approved(self.bg, self.ports, self.tab, target, "totp", params).await
    }
    fn check(&self, answer: &Value) -> Res<()> {
        match answer.get("code").and_then(Value::as_str) {
            Some(c) if !c.is_empty() => Ok(()),
            _ => Err("no_secret".into()),
        }
    }
    fn plan(
        &self,
        _: &Described,
        after: &Described,
        target: &FillTarget,
        answer: &Value,
    ) -> Res<Self::Step> {
        let field = wire::code_field(&after.report, target).map_err(Fail::from)?;
        Ok((field, after.raw.clone(), wire::text_of(answer.get("code"))))
    }
    async fn deliver(&self, target: &FillTarget, (field, raw, code): Self::Step) -> Res<()> {
        let message = json!({ "type": types::WRITE, "origin": target.origin, "formId": field.form_id,
            "steps": [{ "fieldKey": field.field_key, "value": code }],
            "expect": page::expectations_for_origin(&raw, &field.form_id, &[&field.field_key], &target.origin) });
        self.bg.write(self.tab, target, message).await
    }
}

/// Refuses before any secret is asked for when no form on the page is of a kind this fill takes. Without it the owner
/// would be asked for a card or an identity the page could never take.
fn require_form(page: &Described, target: &FillTarget, kinds: &[&str], refusal: &str) -> Res<()> {
    let kinds: Vec<String> = kinds.iter().map(|k| k.to_string()).collect();
    login::form_of_kind(&page.report, target, &kinds)
        .map(drop)
        .ok_or_else(|| refusal.into())
}

fn planned(
    before: &Described,
    after: &Described,
    target: &FillTarget,
    plan: impl Fn(&plan::FillInput) -> Result<FillPlan, &'static str>,
) -> Res<(FillPlan, Value)> {
    login::plan_on_page(&before.report, &after.report, target, |input| {
        plan(input).map_err(str::to_string)
    })
    .map(|made| (made, after.raw.clone()))
    .map_err(Fail::Refused)
}

struct CardFill<'a> {
    ports: &'a Gesture<'a>,
    bg: &'a Bg,
    tab: &'a JsValue,
    item: String,
    cvc: bool,
}

impl Spec<Described> for CardFill<'_> {
    type Answer = Value;
    type Step = (FillPlan, Value);

    fn precheck(&self, page: &Described, target: &FillTarget) -> Res<()> {
        require_form(page, target, &["card"], "not_card_form")
    }
    async fn ask(&self, target: &FillTarget) -> Res<Value> {
        let mut params = wire::page_params(target);
        for (name, v) in [
            ("kind", "card".into()),
            ("item_id", self.item.clone().into()),
            ("cvc", self.cvc.into()),
        ] {
            set_member(&mut params, name, v);
        }
        approved(
            self.bg,
            self.ports,
            self.tab,
            target,
            "profile_fill",
            params,
        )
        .await
    }
    fn check(&self, _: &Value) -> Res<()> {
        Ok(())
    }
    fn plan(
        &self,
        before: &Described,
        after: &Described,
        target: &FillTarget,
        card: &Value,
    ) -> Res<Self::Step> {
        let text = |name: &str| wire::text_of(card.get(name));
        let selection = CardSelection {
            id: self.item.clone(),
            holder: text("holder"),
            number: text("number"),
            expiry_month: text("expiry_month"),
            expiry_year: text("expiry_year"),
            cvc: text("cvc"),
            cvc_selected: self.cvc,
        };
        let labels = &self.bg.core.options.card_labels;
        planned(before, after, target, |input| {
            plan::plan_card(input, &selection, labels)
        })
    }
    async fn deliver(&self, target: &FillTarget, step: Self::Step) -> Res<()> {
        self.bg.deliver_plan(self.tab, target, step).await
    }
}

struct AddressFill<'a> {
    ports: &'a Gesture<'a>,
    bg: &'a Bg,
    tab: &'a JsValue,
    item: String,
    address: Option<String>,
}

impl Spec<Described> for AddressFill<'_> {
    type Answer = Value;
    type Step = (FillPlan, Value);

    fn precheck(&self, page: &Described, target: &FillTarget) -> Res<()> {
        require_form(page, target, &["address", "card"], "not_address_form")
    }
    async fn ask(&self, target: &FillTarget) -> Res<Value> {
        let mut params = wire::page_params(target);
        for (name, v) in [
            ("kind", "identity".into()),
            ("item_id", self.item.clone().into()),
            ("cvc", false.into()),
        ] {
            set_member(&mut params, name, v);
        }
        if let Some(address) = &self.address {
            set_member(&mut params, "address", address.clone().into());
        }
        approved(
            self.bg,
            self.ports,
            self.tab,
            target,
            "profile_fill",
            params,
        )
        .await
    }
    fn check(&self, _: &Value) -> Res<()> {
        Ok(())
    }
    fn plan(
        &self,
        before: &Described,
        after: &Described,
        target: &FillTarget,
        who: &Value,
    ) -> Res<Self::Step> {
        let text = |name: &str| wire::text_of(who.get(name));
        let selection = json!({
            "id": self.address.as_ref().unwrap_or(&self.item),
            "values": {
                "fullName": text("full_name"), "givenName": "", "familyName": "", "organization": "",
                "line1": text("line1"), "line2": text("line2"), "city": text("city"), "region": text("region"),
                "postalCode": text("postal_code"), "country": text("country"), "email": text("email"),
                "phone": text("phone"),
            },
        });
        let labels = &self.bg.core.options.address_labels;
        planned(before, after, target, |input| {
            plan::plan_address(input, &selection, labels)
        })
    }
    async fn deliver(&self, target: &FillTarget, step: Self::Step) -> Res<()> {
        self.bg.deliver_plan(self.tab, target, step).await
    }
}

/// The controller. TypeScript registers the browser's listeners and hands each event here.
#[wasm_bindgen]
pub struct Background {
    bg: Rc<Bg>,
}

fn options(given: &JsValue) -> Options {
    let text = |name: &str| get(given, name).as_string();
    let number = |name: &str| get(given, name).as_f64();
    let limit = |name: &str, default: usize| number(name).map_or(default, |n| n as usize);
    let signer = get(given, "signer");
    let offers = get(given, "offers");
    Options {
        popup_page: text("popupPage").unwrap_or_default(),
        poll_minutes: number("pollMinutes").unwrap_or(POLL_MINUTES),
        max_matches: limit("maxMatches", MAX_MATCHES),
        max_choices: limit("maxChoices", MAX_CHOICES),
        max_item_id_chars: limit("maxItemIdChars", MAX_ITEM_ID_CHARS),
        signer: signer.is_object().then_some(signer),
        offers_badge: offers
            .is_object()
            .then(|| get(&offers, "badge").as_string().unwrap_or_default()),
        gesture_script: text("gesturePageScript"),
        poll_alarm: text("pollAlarm").unwrap_or_default(),
        badge: value(&get(given, "badge")),
        card_labels: value(&get(given, "cardLabels")),
        address_labels: value(&get(given, "addressLabels")),
    }
}

#[wasm_bindgen]
impl Background {
    #[wasm_bindgen(constructor)]
    pub fn new(api: JsValue, given: JsValue, inject: Function) -> Background {
        let host_name = get(&given, "hostName").as_string().unwrap_or_default();
        let timeout = get(&given, "requestTimeoutMs")
            .as_f64()
            .unwrap_or(REQUEST_TIMEOUT_MS);
        let core = Rc::new(Core {
            api: api.clone(),
            inject,
            options: options(&given),
            shared: RefCell::default(),
        });
        let (runtime, lost) = (get(&api, "runtime"), Rc::downgrade(&core));
        let host = Client::new(
            Box::new(move || call(&runtime, "connectNative", &[&host_name.as_str().into()])),
            HOST_PROTOCOL,
            timeout,
            Box::new(move || {
                if let Some(core) = lost.upgrade() {
                    core.apply_lock(Event::HostLost);
                }
            }),
            core.options.signer.clone(),
        );
        host.keep_session(api.clone());
        // Keep the toolbar and the pages honest while nobody clicks. A gesture-only consumer polls nothing.
        if !core.mode().gesture {
            let info = js(&json!({ "periodInMinutes": core.options.poll_minutes }));
            fire(
                &get(&api, "alarms"),
                "create",
                &[&core.options.poll_alarm.as_str().into(), &info],
            );
        }
        Background {
            bg: Rc::new(Bg { core, host }),
        }
    }

    /// The reply to one runtime message: `{ok: true, result}` or `{ok: false, code}`. It never rejects.
    pub fn message(&self, message: JsValue, sender: JsValue) -> Promise {
        let bg = self.bg.clone();
        future_to_promise(async move {
            let result = async {
                if !message.is_object() {
                    return Err(Fail::from("bad_message"));
                }
                let action = bg.route(&message, &sender)?;
                bg.act(action, message, sender).await
            }
            .await;
            Ok(match result {
                Ok(result) => object(&[("ok", &true.into()), ("result", &result)]),
                Err(error) => object(&[("ok", &false.into()), ("code", &error.code().into())]),
            })
        })
    }

    /// A gesture-only consumer observes no navigation, unless it holds offered logins.
    fn holds(&self) -> bool {
        let mode = self.bg.core.mode();
        !mode.gesture || mode.offers
    }

    /// A captured password never follows the person to another origin.
    pub fn committed(&self, details: JsValue) {
        if !self.holds() || get(&details, "frameId").as_f64() != Some(0.0) {
            return;
        }
        let url = get(&details, "url").as_string().unwrap_or_default();
        let origin = frames::propose_origin(&url).ok();
        let tab = get(&details, "tabId");
        let Some(number) = tab_number(&tab) else {
            return;
        };
        let dropped = self
            .bg
            .core
            .shared
            .borrow_mut()
            .pending
            .navigated(number, origin.as_deref());
        if dropped {
            self.bg.core.clear_badge(&tab);
        }
    }

    /// Nor does it outlive its tab.
    pub fn removed(&self, tab: f64) {
        if self.holds() {
            self.bg
                .core
                .shared
                .borrow_mut()
                .pending
                .drop_tab(tab as i64);
        }
    }

    /// Drops expired captures and asks the engine. An operation never relies on this: it asks for itself.
    pub fn alarm(&self, name: &str) {
        if name == SESSION_ALARM {
            let bg = self.bg.clone();
            spawn_local(async move { bg.beat().await });
            return;
        }
        if self.bg.core.mode().gesture || name != self.bg.core.options.poll_alarm {
            return;
        }
        let expired = self.bg.core.shared.borrow().pending.expired(now());
        for tab in expired {
            self.bg.core.drop_pending(&(tab as f64).into());
        }
        let bg = self.bg.clone();
        spawn_local(async move {
            let _ = bg.confirm().await;
        });
    }
}
