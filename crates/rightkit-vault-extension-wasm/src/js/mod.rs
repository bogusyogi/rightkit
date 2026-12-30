//! The binding to the browser: values cross as JSON, browser objects are called by name, and a refusal is an instance of
//! TypeScript's `Refusal`, made by the factory the loader hands over.

mod background;
mod exports;
mod fill;
mod host;
mod popup;
mod signer;

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Function, Promise, Reflect, JSON};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

struct Errors {
    make: Function,
    code_of: Function,
}

thread_local! {
    static ERRORS: RefCell<Option<Errors>> = const { RefCell::new(None) };
}

/// The loader's `(code) => new Refusal(code)` and `(error) => error instanceof Refusal ? error.code : undefined`.
#[wasm_bindgen]
pub fn set_errors(make: Function, code_of: Function) {
    ERRORS.with(|e| *e.borrow_mut() = Some(Errors { make, code_of }));
}

pub(crate) fn refusal(code: &str) -> JsValue {
    ERRORS
        .with(|e| {
            let e = e.borrow();
            e.as_ref()?.make.call1(&JsValue::NULL, &code.into()).ok()
        })
        .unwrap_or_else(|| js_sys::Error::new(code).into())
}

fn code_of(error: &JsValue) -> Option<String> {
    ERRORS.with(|e| {
        let e = e.borrow();
        e.as_ref()?
            .code_of
            .call1(&JsValue::NULL, error)
            .ok()?
            .as_string()
    })
}

/// A refusal with a code, or anything else that was thrown.
pub(crate) enum Fail {
    Refused(String),
    Thrown(JsValue),
}

impl Fail {
    pub(crate) fn code(&self) -> &str {
        match self {
            Fail::Refused(code) => code,
            Fail::Thrown(_) => "failed",
        }
    }
}

impl From<JsValue> for Fail {
    fn from(error: JsValue) -> Self {
        match code_of(&error) {
            Some(code) => Fail::Refused(code),
            None => Fail::Thrown(error),
        }
    }
}

impl From<Fail> for JsValue {
    fn from(fail: Fail) -> Self {
        match fail {
            Fail::Refused(code) => refusal(&code),
            Fail::Thrown(error) => error,
        }
    }
}

impl From<&str> for Fail {
    fn from(code: &str) -> Self {
        Fail::Refused(code.to_string())
    }
}

pub(crate) type Res<T> = Result<T, Fail>;

/// The value as JSON. What has no JSON form (undefined, a function) is null.
pub(crate) fn value(v: &JsValue) -> Value {
    JSON::stringify(v)
        .ok()
        .and_then(|s| s.as_string())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

pub(crate) fn read<T: DeserializeOwned>(v: &JsValue) -> Res<T> {
    serde_json::from_value(value(v)).map_err(|_| "bad_message".into())
}

pub(crate) fn js<T: Serialize + ?Sized>(v: &T) -> JsValue {
    serde_json::to_string(v)
        .ok()
        .and_then(|s| JSON::parse(&s).ok())
        .unwrap_or(JsValue::NULL)
}

/// `object[name]`, or undefined.
pub(crate) fn get(object: &JsValue, name: &str) -> JsValue {
    Reflect::get(object, &name.into()).unwrap_or(JsValue::UNDEFINED)
}

pub(crate) fn set(object: &JsValue, name: &str, value: &JsValue) {
    // Only fails on a value that is not an object, which none of these are.
    let _ = Reflect::set(object, &name.into(), value);
}

/// An object with these members, taken as they are (no JSON round trip).
pub(crate) fn object(members: &[(&str, &JsValue)]) -> JsValue {
    let out = js_sys::Object::new();
    for (name, v) in members {
        set(&out, name, v);
    }
    out.into()
}

pub(crate) fn global(name: &str) -> JsValue {
    get(&js_sys::global(), name)
}

/// `object.name(...args)`.
pub(crate) fn call(object: &JsValue, name: &str, args: &[&JsValue]) -> Res<JsValue> {
    let function: Function = get(object, name)
        .dyn_into()
        .map_err(|_| Fail::Thrown(js_sys::Error::new("not a function").into()))?;
    let list = Array::new();
    for arg in args {
        list.push(arg);
    }
    Ok(Reflect::apply(&function, object, &list)?)
}

pub(crate) async fn settled(v: JsValue) -> Res<JsValue> {
    Ok(JsFuture::from(Promise::resolve(&v)).await?)
}

pub(crate) async fn call_async(object: &JsValue, name: &str, args: &[&JsValue]) -> Res<JsValue> {
    settled(call(object, name, args)?).await
}

/// Calls and lets the answer, or its failure, go.
pub(crate) fn fire(object: &JsValue, name: &str, args: &[&JsValue]) {
    if let Ok(v) = call(object, name, args) {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = settled(v).await;
        });
    }
}

/// A monotonic clock in milliseconds, read from the global each time.
pub(crate) fn now() -> f64 {
    call(&global("performance"), "now", &[])
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(f64::NAN)
}

pub(crate) fn set_timeout(callback: &JsValue, ms: f64) -> JsValue {
    call(&js_sys::global(), "setTimeout", &[callback, &ms.into()]).unwrap_or(JsValue::UNDEFINED)
}

pub(crate) async fn sleep(ms: f64) {
    let promise = Promise::new(&mut |resolve, _| {
        set_timeout(&resolve, ms);
    });
    let _ = JsFuture::from(promise).await;
}

/// One holder at a time, in the order the tickets were taken.
pub(crate) struct Turn(RefCell<Promise>);

pub(crate) struct Release(Option<Function>);

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(resolve) = self.0.take() {
            let _ = resolve.call0(&JsValue::NULL);
        }
    }
}

impl Turn {
    pub(crate) fn new() -> Rc<Turn> {
        Rc::new(Turn(RefCell::new(Promise::resolve(&JsValue::NULL))))
    }

    /// The place in the queue is taken now; the future resolves when it is this holder's turn.
    pub(crate) fn take(&self) -> impl std::future::Future<Output = Release> {
        let mut release = None;
        let next = Promise::new(&mut |resolve, _| release = Some(resolve));
        let previous = self.0.replace(next);
        async move {
            let _ = JsFuture::from(previous).await;
            Release(release)
        }
    }
}
