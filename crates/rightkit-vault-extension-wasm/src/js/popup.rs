//! The popup's side of the background controller: it asks for the state of the active tab and carries the person's choice
//! back. One click sends one request. TypeScript draws the views; a password, a card number and a security code are
//! never part of any of them.

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Promise};
use serde_json::json;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use super::{call, call_async, get, js, set, value, Fail, Res};
use crate::rules::popup;
use crate::rules::routing::types;

/// One fill at a time and one answer to the capture at a time; a fill still goes out while a save waits for the app.
#[derive(Default)]
struct Running {
    fill: bool,
    capture: bool,
}

#[derive(Clone, Copy)]
enum Kind {
    Fill,
    Capture,
}

fn remove(object: &JsValue, name: &str) {
    // Only fails on a value that is not an object.
    let _ =
        js_sys::Reflect::delete_property(object.unchecked_ref::<js_sys::Object>(), &name.into());
}

struct Popup {
    api: JsValue,
    options: JsValue,
    running: RefCell<Running>,
}

/// What follows a sent message.
#[derive(Clone, Copy)]
enum After {
    Close,
    Sent,
    Render,
    /// Render whether or not the message was taken.
    RenderAlways,
}

impl Popup {
    fn show(&self, view: &JsValue) {
        let _ = call(&self.options, "onView", &[view]);
    }

    async fn send(&self, message: &JsValue) -> Res<serde_json::Value> {
        let reply = call_async(&get(&self.api, "runtime"), "sendMessage", &[message]).await?;
        popup::reply(&value(&reply)).map_err(Fail::Refused)
    }

    /// A refusal is shown with a way back to the list.
    fn refuse(self: &Rc<Self>, error: Fail, tab: JsValue) {
        let code = match error {
            Fail::Refused(code) => code,
            Fail::Thrown(e) => get(&e, "message")
                .as_string()
                .unwrap_or_else(|| "failed".into()),
        };
        let view = js(&json!({ "kind": "refused", "code": code }));
        set(&view, "back", &self.rerender(tab));
        self.show(&view);
    }

    fn rerender(self: &Rc<Self>, tab: JsValue) -> JsValue {
        let popup = self.clone();
        Closure::<dyn FnMut()>::new(move || popup.render(tab.clone())).into_js_value()
    }

    fn start(self: &Rc<Self>, kind: Kind, tab: JsValue, message: JsValue, after: After) {
        {
            let mut running = self.running.borrow_mut();
            let flag = match kind {
                Kind::Fill => &mut running.fill,
                Kind::Capture => &mut running.capture,
            };
            if *flag {
                return;
            }
            *flag = true;
        }
        // While the background works (a card waits for the owner in the app) the page says so.
        if matches!(after, After::Close) {
            self.show(&js(&json!({ "kind": "waiting" })));
        }
        let popup = self.clone();
        spawn_local(async move {
            match (popup.send(&message).await, after) {
                (_, After::RenderAlways) => popup.render(tab),
                (Err(error), _) => popup.refuse(error, tab),
                (Ok(_), After::Close) => drop(call(&popup.options, "close", &[])),
                (Ok(_), After::Sent) => popup.show(&js(&json!({ "kind": "sent" }))),
                (Ok(_), After::Render) => popup.render(tab),
            }
            let mut running = popup.running.borrow_mut();
            match kind {
                Kind::Fill => running.fill = false,
                Kind::Capture => running.capture = false,
            }
        });
    }

    /// `object[name]` becomes a function that sends the message held in `object[from]`.
    fn choice(
        self: &Rc<Self>,
        object: &JsValue,
        name: &str,
        from: &str,
        kind: Kind,
        tab: &JsValue,
        after: After,
    ) {
        let message = get(object, from);
        remove(object, from);
        if message.is_null() || message.is_undefined() {
            remove(object, name);
            return;
        }
        let (popup, tab) = (self.clone(), tab.clone());
        let press = Closure::<dyn FnMut()>::new(move || {
            popup.start(kind, tab.clone(), message.clone(), after)
        });
        set(object, name, &press.into_js_value());
    }

    fn bind(self: &Rc<Self>, view: &JsValue, tab: &JsValue) {
        for name in ["logins", "addresses"] {
            for item in Array::from(&get(view, name)).iter() {
                self.choice(&item, "fill", "send", Kind::Fill, tab, After::Close);
            }
        }
        for card in Array::from(&get(view, "cards")).iter() {
            let (plain, with_code) = (get(&card, "send"), get(&card, "sendWithCode"));
            remove(&card, "send");
            remove(&card, "sendWithCode");
            let (popup, tab) = (self.clone(), tab.clone());
            let press = Closure::<dyn FnMut(JsValue)>::new(move |code: JsValue| {
                let message = if code.is_truthy() { &with_code } else { &plain };
                popup.start(Kind::Fill, tab.clone(), message.clone(), After::Close);
            });
            set(&card, "fill", &press.into_js_value());
        }
        let pending = get(view, "pending");
        if pending.is_object() {
            let choices = get(&pending, "choices");
            if choices.is_object() {
                for choice in Array::from(&choices).iter() {
                    self.choice(&choice, "save", "send", Kind::Capture, tab, After::Sent);
                }
            }
            // Each entry is renamed to `<name>Message` first, as the choice takes the message from another member.
            for (name, after) in [
                ("save", After::Sent),
                ("never", After::Render),
                ("dismiss", After::RenderAlways),
            ] {
                let held = format!("{name}Message");
                set(&pending, &held, &get(&pending, name));
                self.choice(&pending, name, &held, Kind::Capture, tab, after);
            }
        }
    }

    fn render(self: &Rc<Self>, tab: JsValue) {
        let popup = self.clone();
        spawn_local(async move {
            let ask = super::object(&[("type", &types::STATE.into()), ("tabId", &tab)]);
            let state = match popup.send(&ask).await {
                Ok(state) => state,
                Err(error) => return popup.refuse(error, tab),
            };
            let view = js(&popup::view(&state, &value(&tab)));
            match get(&view, "kind").as_string().as_deref() {
                Some("unpaired") => set(&view, "retry", &popup.rerender(tab.clone())),
                Some("ready") => popup.bind(&view, &tab),
                _ => {}
            }
            popup.show(&view);
        });
    }
}

#[wasm_bindgen]
pub fn start_popup(api: JsValue, options: JsValue) -> Promise {
    let popup = Rc::new(Popup {
        api,
        options,
        running: RefCell::default(),
    });
    future_to_promise(async move {
        let query = js(&json!({ "active": true, "currentWindow": true }));
        let tabs = call_async(&get(&popup.api, "tabs"), "query", &[&query]).await?;
        let id = get(&Array::from(&tabs).get(0), "id");
        if id.as_f64().is_some() {
            popup.render(id);
        } else {
            popup.show(&js(&json!({ "kind": "noPage" })));
        }
        Ok(JsValue::UNDEFINED)
    })
}

/// A background reply: its result, or an error whose message is the refusal code.
#[wasm_bindgen]
pub fn popup_reply(reply: JsValue) -> Result<JsValue, JsValue> {
    popup::reply(&value(&reply))
        .map(|result| js(&result))
        .map_err(|code| js_sys::Error::new(&code).into())
}
