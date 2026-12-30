//! The native-messaging request client: one port, one request per call, each reply matched by its own id. A request with
//! no reply in time, a reply of another protocol version, or a closed port is a refusal, never a guess.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use js_sys::{Function, Promise, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};

use super::{
    call, call_async, fire, get, global, object, refusal, set, set_timeout, Fail, Res, Turn,
};

/// The two requests the host takes unsigned: the one that names it, and the one that asks to be paired.
const UNSIGNED: [&str; 2] = ["hello", "pair"];
/// Where the session token is kept in the browser's session storage, which is emptied when the browser closes.
const SESSION_KEY: &str = "vaultSession";
/// The alarm that tells the app the browser is still there.
pub(crate) const SESSION_ALARM: &str = "vault-session";

/// The extension's session with the app: what every signed request carries once the app has given it one.
#[derive(Default)]
struct Session {
    /// The browser API, when this client keeps a session.
    api: RefCell<Option<JsValue>>,
    token: RefCell<Option<String>>,
    read: Cell<bool>,
}

struct Waiting {
    resolve: Function,
    reject: Function,
    timer: JsValue,
    _on_time: Closure<dyn FnMut()>,
}

impl Waiting {
    fn cancel(&self) {
        let _ = call(&js_sys::global(), "clearTimeout", &[&self.timer]);
    }

    fn refuse(self, code: &str) {
        self.cancel();
        let _ = self.reject.call1(&JsValue::NULL, &refusal(code));
    }
}

#[derive(Default)]
struct State {
    port: Option<JsValue>,
    // In the order the requests were made, for a port that closes.
    order: Vec<String>,
    waiting: HashMap<String, Waiting>,
}

impl State {
    fn remove(&mut self, id: &str) -> Option<Waiting> {
        self.order.retain(|o| o != id);
        self.waiting.remove(id)
    }
}

pub(crate) struct Client {
    pub connect: Box<dyn Fn() -> Res<JsValue>>,
    pub protocol: f64,
    pub timeout_ms: f64,
    pub on_lost: Box<dyn Fn()>,
    /// A `RequestSigner`: every request but the unsigned two is signed by it.
    pub signer: Option<JsValue>,
    state: RefCell<State>,
    /// Requests are signed and posted one after another, so the host sees their counters rise.
    posting: Rc<Turn>,
    session: Session,
}

/// A random 128-bit request id, as lowercase hex.
fn request_id() -> Res<String> {
    let bytes = Uint8Array::new_with_length(16);
    call(&global("crypto"), "getRandomValues", &[&bytes])?;
    Ok(bytes.to_vec().iter().map(|b| format!("{b:02x}")).collect())
}

impl Client {
    pub(crate) fn new(
        connect: Box<dyn Fn() -> Res<JsValue>>,
        protocol: f64,
        timeout_ms: f64,
        on_lost: Box<dyn Fn()>,
        signer: Option<JsValue>,
    ) -> Rc<Client> {
        Rc::new(Client {
            connect,
            protocol,
            timeout_ms,
            on_lost,
            signer,
            state: RefCell::default(),
            posting: Turn::new(),
            session: Session::default(),
        })
    }

    pub(crate) fn keep_session(&self, api: JsValue) {
        *self.session.api.borrow_mut() = Some(api);
    }

    fn storage(&self) -> Option<JsValue> {
        let api = self.session.api.borrow().clone()?;
        let area = get(&get(&api, "storage"), "session");
        area.is_object().then_some(area)
    }

    /// The token, read from the browser once: a worker that slept starts without it.
    pub(crate) async fn token(&self) -> Option<String> {
        if !self.session.read.get() {
            if let Some(area) = self.storage() {
                if let Ok(found) = call_async(&area, "get", &[&SESSION_KEY.into()]).await {
                    let token = get(&found, SESSION_KEY).as_string();
                    // One that arrived while this waited is the newer.
                    if !self.session.read.replace(true) {
                        *self.session.token.borrow_mut() = token;
                    }
                }
            }
        }
        self.session.token.borrow().clone()
    }

    pub(crate) fn forget_session(&self) {
        self.session.read.set(true);
        *self.session.token.borrow_mut() = None;
        if let Some(area) = self.storage() {
            fire(&area, "remove", &[&SESSION_KEY.into()]);
        }
    }

    /// Takes a new token out of a reply, so nothing but this client sees it.
    fn adopt_session(&self, result: &JsValue) {
        let Some(api) = self.session.api.borrow().clone() else {
            return;
        };
        let Some(token) = get(result, "session").as_string() else {
            return;
        };
        let _ = js_sys::Reflect::delete_property(
            result.unchecked_ref::<js_sys::Object>(),
            &"session".into(),
        );
        self.session.read.set(true);
        *self.session.token.borrow_mut() = Some(token.clone());
        if let Some(area) = self.storage() {
            let kept: JsValue = token.into();
            fire(&area, "set", &[&object(&[(SESSION_KEY, &kept)])]);
        }
        let minute: JsValue = 1.0.into();
        let every = object(&[("periodInMinutes", &minute)]);
        fire(
            &get(&api, "alarms"),
            "create",
            &[&SESSION_ALARM.into(), &every],
        );
    }

    /// `params` with the session token beside them, when there is one.
    async fn with_session(&self, params: JsValue) -> JsValue {
        let Some(token) = self.token().await else {
            return params;
        };
        let copy = js_sys::Object::new();
        if params.is_object() {
            js_sys::Object::assign(&copy, params.unchecked_ref());
        }
        let copy = JsValue::from(copy);
        set(&copy, "session", &token.into());
        copy
    }

    /// Resolves with the host's result object; refuses with the host's error code, "timeout", or "host_unavailable".
    pub(crate) fn request(
        self: &Rc<Self>,
        method: String,
        params: JsValue,
        timeout: Option<f64>,
    ) -> Promise {
        let id = request_id().unwrap_or_default();
        let mut handlers = None;
        let promise = Promise::new(&mut |resolve, reject| handlers = Some((resolve, reject)));
        let Some((resolve, reject)) = handlers else {
            return promise;
        };
        let weak = Rc::downgrade(self);
        let late = id.clone();
        let on_time = Closure::new(move || {
            let Some(client) = weak.upgrade() else { return };
            let entry = client.state.borrow_mut().remove(&late);
            if let Some(entry) = entry {
                let _ = entry.reject.call1(&JsValue::NULL, &refusal("timeout"));
            }
        });
        let timer = set_timeout(on_time.as_ref(), timeout.unwrap_or(self.timeout_ms));
        {
            let mut state = self.state.borrow_mut();
            state.order.push(id.clone());
            state.waiting.insert(
                id.clone(),
                Waiting {
                    resolve,
                    reject,
                    timer,
                    _on_time: on_time,
                },
            );
        }
        match self.signer.clone() {
            None => {
                if self.post(&id, &method, &params).is_err() {
                    self.unavailable(&id);
                }
            }
            Some(signer) => {
                let ticket = self.posting.take();
                let client = self.clone();
                spawn_local(async move {
                    let _turn = ticket.await;
                    let sent = if UNSIGNED.contains(&method.as_str()) {
                        client.post(&id, &method, &params)
                    } else {
                        let params = client.with_session(params).await;
                        match call_async(&signer, "sign", &[&method.as_str().into(), &params]).await
                        {
                            Ok(body) => client.post(&id, "signed", &body),
                            Err(error) => Err(error),
                        }
                    };
                    if sent.is_err() {
                        client.unavailable(&id);
                    }
                });
            }
        }
        promise
    }

    pub(crate) async fn ask(
        self: &Rc<Self>,
        method: &str,
        params: JsValue,
        timeout: Option<f64>,
    ) -> Res<JsValue> {
        Ok(JsFuture::from(self.request(method.to_string(), params, timeout)).await?)
    }

    fn unavailable(&self, id: &str) {
        let entry = self.state.borrow_mut().remove(id);
        if let Some(entry) = entry {
            entry.refuse("host_unavailable");
        }
    }

    fn post(self: &Rc<Self>, id: &str, method: &str, params: &JsValue) -> Res<()> {
        // Timed out or refused while it waited its turn: not sent.
        if !self.state.borrow().waiting.contains_key(id) {
            return Ok(());
        }
        let port = self.port()?;
        let message = object(&[
            ("v", &self.protocol.into()),
            ("id", &id.into()),
            ("method", &method.into()),
            ("params", params),
        ]);
        call(&port, "postMessage", &[&message])?;
        Ok(())
    }

    fn port(self: &Rc<Self>) -> Res<JsValue> {
        if let Some(port) = self.state.borrow().port.clone() {
            return Ok(port);
        }
        let port = (self.connect)()?;
        let weak = Rc::downgrade(self);
        let on_message = Closure::<dyn FnMut(JsValue)>::new(move |message: JsValue| {
            if let Some(client) = weak.upgrade() {
                client.received(&message);
            }
        })
        .into_js_value();
        call(&get(&port, "onMessage"), "addListener", &[&on_message])?;
        let weak = Rc::downgrade(self);
        let this_port = port.clone();
        let on_disconnect = Closure::<dyn FnMut()>::new(move || {
            let Some(client) = weak.upgrade() else { return };
            {
                let mut state = client.state.borrow_mut();
                if state.port.as_ref() == Some(&this_port) {
                    state.port = None;
                }
            }
            client.fail_all("host_unavailable");
            (client.on_lost)();
        })
        .into_js_value();
        call(
            &get(&port, "onDisconnect"),
            "addListener",
            &[&on_disconnect],
        )?;
        self.state.borrow_mut().port = Some(port.clone());
        Ok(port)
    }

    fn received(&self, message: &JsValue) {
        if !message.is_object() || get(message, "v").as_f64() != Some(self.protocol) {
            return;
        }
        let Some(id) = get(message, "id").as_string() else {
            return;
        };
        // A stale or unsolicited reply is ignored.
        let Some(entry) = self.state.borrow_mut().remove(&id) else {
            return;
        };
        entry.cancel();
        let result = get(message, "result");
        if get(message, "ok").as_bool() == Some(true) && result.is_object() {
            self.adopt_session(&result);
            let _ = entry.resolve.call1(&JsValue::NULL, &result);
        } else {
            let code = get(&get(message, "error"), "code").as_string();
            let _ = entry.reject.call1(
                &JsValue::NULL,
                &refusal(code.as_deref().unwrap_or("host_error")),
            );
        }
    }

    fn fail_all(&self, code: &str) {
        let waiting: Vec<Waiting> = {
            let mut state = self.state.borrow_mut();
            let order = std::mem::take(&mut state.order);
            order
                .iter()
                .filter_map(|id| state.waiting.remove(id))
                .collect()
        };
        for entry in waiting {
            entry.refuse(code);
        }
    }
}

/// `HostClient` for TypeScript: `{connect, protocol, timeoutMs, onLost, signer?}`.
#[wasm_bindgen]
pub struct Host {
    client: Rc<Client>,
}

#[wasm_bindgen]
impl Host {
    #[wasm_bindgen(constructor)]
    pub fn new(options: JsValue) -> Host {
        let number = |name: &str| get(&options, name).as_f64().unwrap_or(0.0);
        let (opening, lost) = (options.clone(), options.clone());
        let signer = get(&options, "signer");
        Host {
            client: Client::new(
                Box::new(move || {
                    call(&opening, "connect", &[]).map_err(|_| Fail::from("host_unavailable"))
                }),
                number("protocol"),
                number("timeoutMs"),
                Box::new(move || {
                    let _ = call(&lost, "onLost", &[]);
                }),
                signer.is_object().then(|| signer.unchecked_into()),
            ),
        }
    }

    pub fn call(&self, method: String, params: JsValue, timeout_ms: Option<f64>) -> Promise {
        self.client.request(method, params, timeout_ms)
    }
}
