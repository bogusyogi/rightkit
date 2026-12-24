//! How an owner app shows the engine that the owner agreed to a change: with the PIN, or with a
//! challenge the owner's device signed.

use serde::Deserialize;
use serde_json::{Value, json};

/// What the owner's page sent along with a change.
#[derive(Clone, Default, Deserialize)]
pub struct OwnerProof {
    pub pin: Option<String>,
    pub challenge: Option<String>,
    pub sig: Option<Value>,
}

/// An empty PIN is none.
pub fn given_pin(pin: Option<String>) -> Option<String> {
    pin.filter(|p| !p.is_empty())
}

impl OwnerProof {
    /// Nothing was sent, so this computer's own owner-check key may be asked.
    pub fn is_empty(&self) -> bool {
        self.pin.as_deref().is_none_or(str::is_empty)
            && self.challenge.is_none()
            && self.sig.is_none()
    }

    /// Whether this computer's own owner-check key signs the change: nothing was sent and the app
    /// is attached to its engine (`resident`), which issues the challenge.
    pub fn asks_this_computer(&self, resident: bool) -> bool {
        resident && self.is_empty()
    }

    /// The parameters of the change: the proof (`signed` when this computer's key gave one), then
    /// `change`, which wins, then the pairing it is about.
    pub fn params(self, signed: Option<Value>, change: &Value, pairing_id: Option<&str>) -> Value {
        let mut params = signed.unwrap_or_else(
            || json!({ "pin": given_pin(self.pin), "challenge": self.challenge, "sig": self.sig }),
        );
        if let (Some(into), Some(from)) = (params.as_object_mut(), change.as_object()) {
            for (key, value) in from {
                into.insert(key.clone(), value.clone());
            }
        }
        if let Some(id) = pairing_id {
            params["pairingId"] = json!(id);
        }
        params
    }
}

/// [`OwnerProof::asks_this_computer`] for a change that carries a PIN or nothing.
pub fn pin_asks_this_computer(pin: Option<&str>, resident: bool) -> bool {
    resident && pin.is_none_or(str::is_empty)
}

/// The parameters of `remote.settings.set`, with the PIN or the signed challenge that confirms it.
pub fn setting_params(key: &str, value: &Value, pin: Option<&str>, signed: Option<Value>) -> Value {
    let mut params = json!({ "key": key, "value": value });
    if let Some(pin) = pin.filter(|p| !p.is_empty()) {
        params["pin"] = json!(pin);
    }
    if let Some(mut proof) = signed {
        params["challenge"] = proof["challenge"].take();
        params["sig"] = proof["sig"].take();
    }
    params
}

/// One owner-checked change: when nothing was sent and the app is attached to its engine, `sign`
/// asks this computer's key (`None` when it cannot or will not), then `send` carries the proof with
/// `change` and the pairing it is about ([`OwnerProof::params`]).
pub async fn send_change<Signed, Sent>(
    proof: OwnerProof,
    resident: bool,
    change: &Value,
    pairing_id: Option<&str>,
    sign: impl FnOnce() -> Signed,
    send: impl FnOnce(Value) -> Sent,
) -> Sent::Output
where
    Signed: Future<Output = Option<Value>>,
    Sent: Future,
{
    let signed = if proof.asks_this_computer(resident) {
        sign().await
    } else {
        None
    };
    send(proof.params(signed, change, pairing_id)).await
}

/// The parameters of `approval.answer` from what the owner's page sent. The method `os` asks this
/// computer to sign (`sign`, given the id and the digest) and is sent as a signature; its failure
/// stops the answer.
pub fn approval_answer_params(
    id: &str,
    digest: &str,
    answer: &str,
    method: Option<String>,
    pin: Option<String>,
    sig: Option<Value>,
    sign: impl FnOnce(&str, &str) -> Result<Value, String>,
) -> Result<Value, String> {
    let mut params = json!({ "id": id, "digest": digest, "answer": answer });
    let (method, sig) = if method.as_deref() == Some("os") {
        (Some("sig".to_string()), Some(sign(id, digest)?))
    } else {
        (method, sig)
    };
    if let Some(method) = method {
        params["method"] = json!(method);
    }
    if let Some(pin) = pin {
        params["pin"] = json!(pin);
    }
    if let Some(sig) = sig {
        params["sig"] = sig;
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    fn ready<F: Future>(future: F) -> F::Output {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("the steps of this test never wait"),
        }
    }

    fn steps(proof: OwnerProof, resident: bool) -> (Vec<&'static str>, Value) {
        let order = RefCell::new(Vec::new());
        let sent = ready(send_change(
            proof,
            resident,
            &json!({ "allowed": true }),
            None,
            || async {
                order.borrow_mut().push("sign");
                Some(json!({ "challenge": "c", "sig": "s" }))
            },
            |params| {
                order.borrow_mut().push("send");
                async move { params }
            },
        ));
        (order.into_inner(), sent)
    }

    #[test]
    fn this_computer_signs_before_the_change_is_sent_only_when_nothing_was_sent() {
        let (order, sent) = steps(OwnerProof::default(), true);
        assert_eq!(order, ["sign", "send"]);
        assert_eq!(
            sent,
            json!({ "challenge": "c", "sig": "s", "allowed": true })
        );
        assert_eq!(steps(OwnerProof::default(), false).0, ["send"]);
        let pin = OwnerProof {
            pin: Some("1234".to_string()),
            ..OwnerProof::default()
        };
        assert_eq!(steps(pin, true).0, ["send"]);
    }

    #[test]
    fn an_os_answer_is_sent_as_this_computer_s_signature() {
        let params = approval_answer_params(
            "i",
            "d",
            "once",
            Some("os".to_string()),
            None,
            Some(json!("page")),
            |id, digest| Ok(json!([id, digest])),
        );
        assert_eq!(
            params,
            Ok(
                json!({ "id": "i", "digest": "d", "answer": "once", "method": "sig", "sig": ["i", "d"] })
            )
        );
        let refused = approval_answer_params(
            "i",
            "d",
            "once",
            Some("os".to_string()),
            None,
            None,
            |_, _| Err("no key".to_string()),
        );
        assert_eq!(refused, Err("no key".to_string()));
    }

    #[test]
    fn a_pin_answer_is_sent_as_given_and_never_signs() {
        let params = approval_answer_params(
            "i",
            "d",
            "deny",
            Some("pin".to_string()),
            Some("1234".to_string()),
            None,
            |_, _| panic!("not asked"),
        );
        assert_eq!(
            params,
            Ok(
                json!({ "id": "i", "digest": "d", "answer": "deny", "method": "pin", "pin": "1234" })
            )
        );
    }

    #[test]
    fn a_setting_never_carries_an_empty_pin() {
        assert_eq!(
            setting_params("a", &json!(1), Some(""), None),
            json!({ "key": "a", "value": 1 })
        );
    }

    #[test]
    fn an_empty_pin_is_no_proof() {
        let proof = OwnerProof {
            pin: Some(String::new()),
            ..OwnerProof::default()
        };
        assert!(proof.is_empty());
        assert_eq!(
            proof.params(None, &json!({ "allowed": true }), Some("p1")),
            json!({ "pin": null, "challenge": null, "sig": null, "allowed": true, "pairingId": "p1" })
        );
    }

    #[test]
    fn a_signed_challenge_replaces_what_the_page_sent() {
        let signed = json!({ "challenge": "c", "sig": { "keyId": "k" } });
        assert_eq!(
            OwnerProof::default().params(Some(signed.clone()), &json!({}), None),
            signed
        );
        assert_eq!(
            setting_params("a", &json!(1), None, Some(signed)),
            json!({ "key": "a", "value": 1, "challenge": "c", "sig": { "keyId": "k" } })
        );
    }
}
