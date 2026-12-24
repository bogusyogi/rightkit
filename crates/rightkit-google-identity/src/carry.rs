//! Carrying the sign-in kept on one computer to another: the approval is filed with the host's
//! engine, polled until it settles, and its outcome said in one object. Also the status of the
//! sign-in on this computer.

use std::time::Duration;

use rightkit_app_cli::out::error_body;
use rightkit_app_cli::request::{poll_pending, Polled};
use serde_json::{json, Value};

use crate::{Home, KeyState};

/// Why nothing was reported as carried.
pub enum CarryStop<E> {
    /// The engine call itself failed.
    Call(E),
    /// The JSON a refusal prints: `error`, `code` and, after a failed carry, `mayHaveArrived`.
    Refused(Value),
}

fn refused<E>(code: &str, message: &str) -> CarryStop<E> {
    CarryStop::Refused(error_body(message, Some(code)))
}

/// Files the approval to carry the sign-in to `device` and waits up to `wait` for it. `ask` is told
/// the account's email and the computer's name once the approval is filed.
pub fn carry<E>(
    device: &str,
    wait: Duration,
    call: impl Fn(Value) -> Result<Value, E>,
    ask: impl FnOnce(Option<&str>, Option<&str>),
) -> Result<Value, CarryStop<E>> {
    let filed = call(json!({"deviceId": device})).map_err(CarryStop::Call)?;
    let id = match (filed["state"].as_str(), filed["id"].as_str()) {
        (Some("pending"), Some(id)) => id.to_owned(),
        _ => {
            return Err(refused(
                "approval_not_filed",
                "the engine did not file the approval",
            ));
        }
    };
    ask(filed["email"].as_str(), filed["computer"].as_str());
    let polled = poll_pending(wait, Duration::from_secs(3), true, || {
        call(json!({"deviceId": device, "id": id}))
    })
    .map_err(CarryStop::Call)?;
    let Polled::Settled(state, answer) = polled else {
        return Err(refused(
            "approval_timed_out",
            "no approval came in time; nothing was carried",
        ));
    };
    match state.as_deref() {
        Some("carried") => Ok(json!({
            "carried": true,
            "email": answer["email"],
            "forgottenHere": answer["forgottenHere"],
        })),
        Some("failed") => Err(CarryStop::Refused(json!({
                "error": answer["message"],
                "code": answer["code"],
                "mayHaveArrived": answer["mayHaveArrived"],
                "note": "the approval is spent; run carry again for a new one",
        }))),
        Some(state) => Err(CarryStop::Refused(json!({
                "error": "the approval did not go through; nothing was carried",
                "code": answer["code"].as_str().unwrap_or(state),
        }))),
        None => Err(refused(
            "approval_unreadable",
            "the engine's answer could not be read",
        )),
    }
}

impl Home {
    /// Whether there is a client, a sign-in waiting here, a store key and anything sealed; no secret.
    pub fn status(&self) -> Value {
        let pending = match self.pending_email() {
            Ok(email) => json!(email),
            Err(failure) => json!({"unreadable": failure.code}),
        };
        let key = match self.key_state() {
            KeyState::Ready => "ready",
            KeyState::Missing => "missing",
            KeyState::Invalid => "invalid",
            KeyState::BesideData => "beside_data",
        };
        json!({
            "clientConfigured": self.client_credentials().is_ok(),
            "signInWaitingOnThisComputer": pending,
            "storeKeyCredential": key,
            "sealedStoreHasEntries": self.store_has_entries(),
        })
    }
}
