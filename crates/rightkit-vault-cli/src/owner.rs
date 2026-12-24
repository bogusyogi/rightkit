//! Owner approval over an engine. The crate sends one request, polls its result and
//! returns the approved values. The owner approves in the app window, never here.

use crate::reference::Reference;
use serde_json::{json, Value};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use zeroize::Zeroizing;

/// Pause between result polls.
pub const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// The call surface of the vault engine. The engine answers each method with JSON.
pub trait Engine {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineError>;
}

/// An engine call's failure: its code, and the exit code the caller's program ends with for it. Codes name a failure and
/// never carry a secret. The [`Engine`] sets both; this crate only carries them back in [`OwnerError::Engine`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineError {
    pub code: String,
    pub exit_code: u8,
}

/// What the owner is asked to allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Read,
    Run,
    Inject,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Run => "run",
            Self::Inject => "inject",
        }
    }
}

/// One owner request: the action, the references it needs, and for `run` the program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub action: Action,
    pub refs: Vec<Reference>,
    pub program: Option<String>,
    pub args: Vec<String>,
}

/// Why an owner request ended without values, or why the run could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnerError {
    Engine(EngineError),
    Malformed,
    Denied,
    Expired,
    Cancelled,
    CountMismatch,
    ProgramNotFound,
    Spawn(std::io::ErrorKind),
}

impl fmt::Display for OwnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(error) => write!(f, "engine call failed: {}", error.code),
            Self::Malformed => f.write_str("owner answer was malformed"),
            Self::Denied => f.write_str("the owner denied the request"),
            Self::Expired => f.write_str("the owner request expired"),
            Self::Cancelled => f.write_str("the request was cancelled"),
            Self::CountMismatch => f.write_str("owner returned a different number of values"),
            Self::ProgramNotFound => f.write_str("program was not found"),
            Self::Spawn(kind) => write!(f, "child process could not start: {kind:?}"),
        }
    }
}

impl std::error::Error for OwnerError {}

/// Asks the owner for `request` and returns the approved values, in the order of `refs`.
///
/// Polls every [`POLL_INTERVAL`] through `wait`. Sends a cancel when `cancel` is set, or
/// when more than the request's `expires_in` has been waited. The cancel call is best
/// effort: the engine also expires the request on its own.
pub fn ask(
    engine: &dyn Engine,
    request: Request,
    cancel: &AtomicBool,
    wait: &dyn Fn(Duration),
) -> Result<Vec<Zeroizing<String>>, OwnerError> {
    ask_naming(engine, request, None, cancel, wait)
}

/// [`ask`] for an inject that writes a file: the approval names `target`, the absolute path, and says whether what is
/// there is overwritten. An engine that does not answer that it shows them is refused, and its request cancelled.
pub fn ask_to_write(
    engine: &dyn Engine,
    request: Request,
    target: &str,
    overwrite: bool,
    cancel: &AtomicBool,
    wait: &dyn Fn(Duration),
) -> Result<Vec<Zeroizing<String>>, OwnerError> {
    ask_naming(engine, request, Some((target, overwrite)), cancel, wait)
}

fn ask_naming(
    engine: &dyn Engine,
    request: Request,
    target: Option<(&str, bool)>,
    cancel: &AtomicBool,
    wait: &dyn Fn(Duration),
) -> Result<Vec<Zeroizing<String>>, OwnerError> {
    let expected = request.refs.len();
    let refs: Vec<Value> = request
        .refs
        .iter()
        .map(|reference| {
            json!({
                "collection": reference.collection,
                "item": reference.item,
                "field": reference.field,
            })
        })
        .collect();
    let mut params = json!({
        "action": request.action.as_str(),
        "refs": refs,
        "program": request.program,
        "args": request.args,
    });
    // An inject always says where it writes; null is "printed".
    if let (Action::Inject, Some(map)) = (request.action, params.as_object_mut()) {
        map.insert("target".to_owned(), json!(target.map(|(path, _)| path)));
        map.insert(
            "overwrite".to_owned(),
            json!(target.map(|(_, overwrite)| overwrite)),
        );
    }
    let response = engine
        .call("vault.owner.request", params)
        .map_err(OwnerError::Engine)?;
    let id = response
        .get("request")
        .and_then(Value::as_str)
        .ok_or(OwnerError::Malformed)?
        .to_owned();
    if target.is_some() && response.get("names_target").and_then(Value::as_bool) != Some(true) {
        cancel_request(engine, &id);
        return Err(OwnerError::Malformed);
    }
    let expires_secs = response
        .get("expires_in")
        .and_then(Value::as_u64)
        .ok_or(OwnerError::Malformed)?;
    let expires = Duration::from_secs(expires_secs);
    let mut waited = Duration::ZERO;
    loop {
        if cancel.load(Ordering::SeqCst) {
            cancel_request(engine, &id);
            return Err(OwnerError::Cancelled);
        }
        let answer = engine
            .call("vault.owner.result", json!({ "request": id }))
            .map_err(OwnerError::Engine)?;
        let state = answer
            .get("state")
            .and_then(Value::as_str)
            .ok_or(OwnerError::Malformed)?
            .to_owned();
        match state.as_str() {
            "pending" => {}
            "denied" => return Err(OwnerError::Denied),
            "expired" => return Err(OwnerError::Expired),
            "approved" => return take_values(answer, expected),
            _ => return Err(OwnerError::Malformed),
        }
        if waited >= expires {
            cancel_request(engine, &id);
            return Err(OwnerError::Expired);
        }
        wait(POLL_INTERVAL);
        waited += POLL_INTERVAL;
    }
}

/// Asks the owner to read one field and returns its value. [`ask`] refuses an answer that does not hold exactly one.
pub fn read_one(
    engine: &dyn Engine,
    reference: Reference,
    cancel: &AtomicBool,
    wait: &dyn Fn(Duration),
) -> Result<Zeroizing<String>, OwnerError> {
    let request = Request {
        action: Action::Read,
        refs: vec![reference],
        program: None,
        args: Vec::new(),
    };
    ask(engine, request, cancel, wait)?
        .into_iter()
        .next()
        .ok_or(OwnerError::CountMismatch)
}

/// Blocks the calling thread for `time`: the wait for a program that has nothing else to do while the owner decides.
pub fn pause(time: Duration) {
    let (_open, closed) = std::sync::mpsc::channel::<()>();
    let _elapsed = closed.recv_timeout(time).is_err();
}

fn cancel_request(engine: &dyn Engine, id: &str) {
    // Best effort: a failed cancel leaves the engine to expire the request itself.
    let _ = engine.call("vault.owner.cancel", json!({ "request": id }));
}

/// Moves each secret string out of the answer, so no second copy stays in the JSON tree.
fn take_values(mut answer: Value, expected: usize) -> Result<Vec<Zeroizing<String>>, OwnerError> {
    let items = match answer.get_mut("values").map(std::mem::take) {
        Some(Value::Array(items)) => items,
        _ => return Err(OwnerError::Malformed),
    };
    if items.len() != expected {
        return Err(OwnerError::CountMismatch);
    }
    items
        .into_iter()
        .map(|item| match item {
            Value::String(text) => Ok(Zeroizing::new(text)),
            _ => Err(OwnerError::Malformed),
        })
        .collect()
}

/// A scripted engine for tests in this crate.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// Answers each call with the next scripted reply and records every call.
    pub(crate) struct Script {
        replies: Mutex<VecDeque<Result<Value, EngineError>>>,
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl Script {
        pub(crate) fn new(replies: Vec<Result<Value, EngineError>>) -> Self {
            Self {
                replies: Mutex::new(replies.into()),
                calls: Mutex::new(Vec::new()),
            }
        }

        pub(crate) fn methods(&self) -> Vec<String> {
            self.calls
                .lock()
                .map(|calls| {
                    calls
                        .iter()
                        .map(|(method, _)| method.clone())
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default()
        }

        pub(crate) fn params(&self, index: usize) -> Option<Value> {
            let calls = self.calls.lock().ok()?;
            calls.get(index).map(|(_, params)| params.clone())
        }
    }

    impl Engine for Script {
        fn call(&self, method: &str, params: Value) -> Result<Value, EngineError> {
            let mut calls = self.calls.lock().map_err(|_| poisoned())?;
            calls.push((method.to_owned(), params));
            drop(calls);
            let mut replies = self.replies.lock().map_err(|_| poisoned())?;
            replies.pop_front().unwrap_or_else(|| {
                Err(EngineError {
                    code: "script-exhausted".to_owned(),
                    exit_code: 1,
                })
            })
        }
    }

    fn poisoned() -> EngineError {
        EngineError {
            code: "script-poisoned".to_owned(),
            exit_code: 1,
        }
    }

    pub(crate) fn reply(value: Value) -> Result<Value, EngineError> {
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{reply, Script};
    use super::*;
    use std::cell::Cell;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn two_refs() -> Vec<Reference> {
        vec![
            Reference {
                collection: None,
                item: "one".to_owned(),
                field: "password".to_owned(),
            },
            Reference {
                collection: Some("vault".to_owned()),
                item: "two".to_owned(),
                field: "totp".to_owned(),
            },
        ]
    }

    fn read_request(refs: Vec<Reference>) -> Request {
        Request {
            action: Action::Read,
            refs,
            program: None,
            args: Vec::new(),
        }
    }

    #[test]
    fn pending_then_approved_returns_values_in_order() -> TestResult {
        let script = Script::new(vec![
            reply(json!({"request": "req-1", "expires_in": 30})),
            reply(json!({"state": "pending"})),
            reply(json!({"state": "approved", "values": ["synthetic-one", "synthetic-two"]})),
        ]);
        let waits = Cell::new(0_u32);
        let wait = |_: Duration| waits.set(waits.get() + 1);
        let cancel = AtomicBool::new(false);
        let values = ask(&script, read_request(two_refs()), &cancel, &wait)?;
        let texts: Vec<&str> = values.iter().map(|value| value.as_str()).collect();
        assert_eq!(texts, ["synthetic-one", "synthetic-two"]);
        assert_eq!(waits.get(), 1);
        assert_eq!(
            script.params(0).and_then(|p| p.get("action").cloned()),
            Some(json!("read"))
        );
        Ok(())
    }

    #[test]
    fn read_one_asks_to_read_one_field_and_returns_it() -> TestResult {
        let script = Script::new(vec![
            reply(json!({"request": "req-6", "expires_in": 30})),
            reply(json!({"state": "approved", "values": ["synthetic-one"]})),
        ]);
        let reference = two_refs().into_iter().next().ok_or("no reference")?;
        let cancel = AtomicBool::new(false);
        let value = read_one(&script, reference, &cancel, &pause)?;
        assert_eq!(value.as_str(), "synthetic-one");
        let sent = script.params(0).ok_or("no request sent")?;
        assert_eq!(sent.get("action"), Some(&json!("read")));
        assert_eq!(
            sent.get("refs"),
            Some(&json!([{"collection": null, "item": "one", "field": "password"}]))
        );
        Ok(())
    }

    #[test]
    fn denied_is_an_error() {
        let script = Script::new(vec![
            reply(json!({"request": "req-2", "expires_in": 30})),
            reply(json!({"state": "denied"})),
        ]);
        let cancel = AtomicBool::new(false);
        let result = ask(
            &script,
            read_request(two_refs()),
            &cancel,
            &|_: Duration| {},
        );
        assert_eq!(result.err(), Some(OwnerError::Denied));
    }

    #[test]
    fn cancel_flag_sends_cancel() {
        let script = Script::new(vec![
            reply(json!({"request": "req-3", "expires_in": 30})),
            reply(json!({"state": "pending"})),
            reply(json!({})),
        ]);
        let cancel = AtomicBool::new(false);
        let wait = |_: Duration| cancel.store(true, Ordering::SeqCst);
        let result = ask(&script, read_request(two_refs()), &cancel, &wait);
        assert_eq!(result.err(), Some(OwnerError::Cancelled));
        assert_eq!(
            script.methods(),
            [
                "vault.owner.request",
                "vault.owner.result",
                "vault.owner.cancel"
            ]
        );
        assert_eq!(
            script.params(2).and_then(|p| p.get("request").cloned()),
            Some(json!("req-3"))
        );
    }

    #[test]
    fn waiting_past_expiry_sends_cancel_and_fails() {
        let script = Script::new(vec![
            reply(json!({"request": "req-4", "expires_in": 0})),
            reply(json!({"state": "pending"})),
            reply(json!({})),
        ]);
        let cancel = AtomicBool::new(false);
        let result = ask(
            &script,
            read_request(two_refs()),
            &cancel,
            &|_: Duration| {},
        );
        assert_eq!(result.err(), Some(OwnerError::Expired));
        assert_eq!(
            script.methods().last().map(String::as_str),
            Some("vault.owner.cancel")
        );
    }

    #[test]
    fn wrong_value_count_is_refused() {
        let script = Script::new(vec![
            reply(json!({"request": "req-5", "expires_in": 30})),
            reply(json!({"state": "approved", "values": ["synthetic-one"]})),
        ]);
        let cancel = AtomicBool::new(false);
        let result = ask(
            &script,
            read_request(two_refs()),
            &cancel,
            &|_: Duration| {},
        );
        assert_eq!(result.err(), Some(OwnerError::CountMismatch));
    }
}
