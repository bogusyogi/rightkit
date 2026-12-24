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

#[cfg(test)]
mod tests {
    use super::*;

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
