//! The calls that answer an unlock request: allow with a Windows Hello signature or a PIN, deny,
//! rebuild untrusted security settings, and reset the PIN. A decision counts only when the engine
//! confirms it. The host supplies the engine connection, the dialogs and the wording.

use serde_json::{Value, json};

use crate::pending::decision_confirmed;

const DECIDE: &str = "remote.unlock.decide";
const PIN_STATUS: &str = "remote.unlock.pin.status";
const RECOVER: &str = "remote.security.recover";
const RECOVER_CHALLENGE: &str = "remote.security.recover.challenge";

/// Why a call to the engine failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallFailure {
    Refused {
        code: String,
        message: String,
    },
    /// The call never reached the engine.
    Unreachable(String),
    /// It may have reached the engine; no answer can be relied on.
    Unknown(String),
}

impl CallFailure {
    fn code(&self) -> Option<&str> {
        match self {
            Self::Refused { code, .. } => Some(code),
            Self::Unreachable(_) | Self::Unknown(_) => None,
        }
    }

    /// The failure as a log line.
    pub fn reason(&self) -> String {
        match self {
            Self::Unreachable(text) | Self::Unknown(text) => text.clone(),
            Self::Refused { code, message } => format!("{code}: {message}"),
        }
    }
}

/// Why an unlock step did not take effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    Call(CallFailure),
    /// The engine answered without confirming.
    Unconfirmed,
    /// Signing failed; the text is the signer's.
    Signing(String),
}

impl Why {
    /// What to tell the owner; `unconfirmed` is the host's line for no usable answer.
    pub fn text(self, unconfirmed: impl FnOnce() -> String) -> String {
        match self {
            Why::Call(CallFailure::Refused { message, .. }) if !message.is_empty() => message,
            Why::Call(CallFailure::Refused { code, .. }) => code,
            Why::Signing(text) => text,
            Why::Call(CallFailure::Unreachable(_) | CallFailure::Unknown(_)) | Why::Unconfirmed => {
                unconfirmed()
            }
        }
    }
}

/// What a PIN window shows after an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinStep {
    Done,
    Retry(String),
    Stop(String),
}

/// What a PIN window does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinAnswer {
    Done,
    Retry(Why),
    Stop(Why),
}

pub trait Engine {
    fn call(&self, method: &str, params: Value) -> Result<Value, CallFailure>;

    /// A repeated read; a host may serve it on a kept connection with a deadline.
    fn poll(&self, method: &str, params: Value) -> Result<Value, CallFailure> {
        self.call(method, params)
    }
}

pub fn pin_is_set(engine: &impl Engine) -> bool {
    engine
        .call(PIN_STATUS, json!({}))
        .ok()
        .and_then(|reply| reply.get("set").and_then(Value::as_bool))
        .unwrap_or(false)
}

fn decided(reply: Result<Value, CallFailure>, id: &str, approve: bool) -> Result<(), Why> {
    match reply {
        Ok(reply) if decision_confirmed(&reply, id, approve) => Ok(()),
        Ok(_) => Err(Why::Unconfirmed),
        Err(failure) => Err(Why::Call(failure)),
    }
}

pub fn deny(engine: &impl Engine, id: &str, digest: &str) -> Result<(), Why> {
    let params = json!({"id": id, "approve": false, "digest": digest});
    decided(engine.call(DECIDE, params), id, false)
}

pub fn approve_signed(
    engine: &impl Engine,
    id: &str,
    digest: &str,
    signature: &Value,
) -> Result<(), Why> {
    let params = json!({
        "id": id, "approve": true, "digest": digest, "method": "sig", "sig": signature
    });
    decided(engine.call(DECIDE, params), id, true)
}

/// Allows with `pin`. When the engine cannot trust its stored settings, `confirm_repair` asks the
/// owner whether to rebuild them; after a rebuild the PIN is tried once more.
pub fn approve_with_pin(
    engine: &impl Engine,
    id: &str,
    digest: &str,
    pin: &str,
    confirm_repair: impl FnOnce() -> bool,
) -> PinAnswer {
    let approve = || {
        engine.call(
            DECIDE,
            json!({"id": id, "approve": true, "digest": digest, "method": "pin", "pin": pin}),
        )
    };
    let mut answer = approve();
    let untrusted = answer
        .as_ref()
        .err()
        .and_then(CallFailure::code)
        .is_some_and(|code| code == "settings_unavailable");
    if untrusted
        && confirm_repair()
        && engine
            .call(RECOVER, json!({"repair": true, "currentPin": pin}))
            .is_ok()
    {
        answer = approve();
    }
    match decided(answer, id, true) {
        Ok(()) => PinAnswer::Done,
        Err(why) => {
            let stops = matches!(
                &why,
                Why::Call(failure)
                    if !matches!(failure.code(), None | Some("pin_wrong" | "pin_invalid"))
            );
            if stops {
                PinAnswer::Stop(why)
            } else {
                PinAnswer::Retry(why)
            }
        }
    }
}

/// Sets `pin` without the old one, proved by `sign` over the engine's challenge and client.
pub fn reset_pin(
    engine: &impl Engine,
    pin: &str,
    sign: impl FnOnce(&str, &str) -> Result<Value, String>,
) -> PinAnswer {
    let issued = match engine.call(RECOVER_CHALLENGE, json!({})) {
        Ok(reply) => reply,
        Err(failure) => return PinAnswer::Stop(Why::Call(failure)),
    };
    let (Some(challenge), Some(client)) = (
        issued.get("challenge").and_then(Value::as_str),
        issued.get("client").and_then(Value::as_str),
    ) else {
        return PinAnswer::Retry(Why::Unconfirmed);
    };
    let signature = match sign(challenge, client) {
        Ok(signature) => signature,
        Err(text) => return PinAnswer::Retry(Why::Signing(text)),
    };
    let params = json!({
        "repair": false, "pin": pin, "challenge": challenge, "sig": signature
    });
    match engine.call(RECOVER, params) {
        Ok(_) => PinAnswer::Done,
        Err(failure) if failure.code() == Some("pin_invalid") => {
            PinAnswer::Retry(Why::Call(failure))
        }
        Err(failure) => PinAnswer::Stop(Why::Call(failure)),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Script(RefCell<Vec<Result<Value, CallFailure>>>);

    impl Engine for Script {
        fn call(&self, _: &str, _: Value) -> Result<Value, CallFailure> {
            self.0.borrow_mut().remove(0)
        }
    }

    fn refused(code: &str) -> Result<Value, CallFailure> {
        Err(CallFailure::Refused {
            code: code.to_string(),
            message: String::new(),
        })
    }

    #[test]
    fn a_wrong_pin_retries_and_any_other_refusal_stops() {
        let wrong = Script(RefCell::new(vec![refused("pin_wrong")]));
        let answer = approve_with_pin(&wrong, "a", "d", "1", || false);
        assert!(matches!(answer, PinAnswer::Retry(_)));
        let locked = Script(RefCell::new(vec![refused("locked")]));
        let answer = approve_with_pin(&locked, "a", "d", "1", || false);
        assert!(matches!(answer, PinAnswer::Stop(_)));
    }

    #[test]
    fn an_unconfirmed_reply_is_not_an_approval() {
        let engine = Script(RefCell::new(vec![Ok(json!({}))]));
        assert_eq!(deny(&engine, "a", "d"), Err(Why::Unconfirmed));
    }
}
