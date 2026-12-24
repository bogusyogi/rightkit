//! The Windows Hello owner-check key of an owner app that runs beside its engine: enrol it, bind it
//! to the device, and sign the engine's challenges with it. Every engine call and the enrolment go
//! through the host's `call`.

use crate::approval_sig::{
    HELLO_DEVICE, bind_action, enroll_action, fresh_nonce, key_id_of, message,
};
use rightkit_credentials::protected_key::{
    ProtectedKey, ProtectedKeyError, Protection, PublicKey, hello_supported, rsa_pkcs1_from_spki,
};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

const LIFETIME: u64 = 100;

pub struct HelloOwnerKey {
    /// The key credential that holds the owner-check key.
    pub credential: &'static str,
    /// What the system's prompt says the check is for.
    pub reason: &'static str,
    /// Calls the engine.
    pub call: fn(&str, Value) -> Result<Value, String>,
    /// Hears why an enrolled key could not be bound to the device before it signed.
    pub bind_failed: fn(&str),
}

fn err(e: ProtectedKeyError) -> String {
    format!("Windows Hello: {e}")
}

fn pkcs1(public: PublicKey) -> Result<Vec<u8>, String> {
    rsa_pkcs1_from_spki(&public.bytes)
        .ok_or_else(|| "Windows Hello gave a public key in an unexpected form".to_string())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn nonce() -> Result<String, String> {
    fresh_nonce().ok_or_else(|| "no random nonce".to_string())
}

fn public_key(credential: &ProtectedKey) -> Result<Vec<u8>, String> {
    let public = credential
        .public_key()
        .map_err(err)?
        .ok_or_else(|| "no Windows Hello key".to_string())?;
    pkcs1(public)
}

impl HelloOwnerKey {
    fn key(&self) -> Result<ProtectedKey, String> {
        ProtectedKey::existing(self.credential).map_err(err)
    }

    fn sign(
        &self,
        credential: &ProtectedKey,
        public: &[u8],
        kind: &str,
        request: &str,
        action: &str,
        client: &str,
    ) -> Result<Value, String> {
        let key_id = key_id_of(public);
        let nonce = nonce()?;
        let issued = now();
        let expires = issued + LIFETIME;
        let text = message(
            kind,
            request,
            action,
            client,
            HELLO_DEVICE,
            &key_id,
            &nonce,
            issued,
            expires,
        );
        let signature = credential
            .sign(&text, self.reason)
            .map_err(|_| "Windows Hello did not confirm".to_string())?;
        Ok(json!({
            "keyId": key_id, "nonce": nonce, "issued": issued, "expires": expires,
            "signature": rightkit_fs::digest::hex(&signature),
        }))
    }

    /// The enrolled Hello key and whether it is bound. A status that cannot be read is an error, never
    /// "none enrolled": enrolling deletes the key this computer holds.
    fn enrolled_key(&self) -> Result<Option<(String, bool)>, String> {
        let status = (self.call)("remote.owner.key.status", json!({}))?;
        let keys = status["keys"]
            .as_array()
            .ok_or("The engine did not list its owner keys")?;
        Ok(keys.iter().find_map(|k| {
            (k["device"] == HELLO_DEVICE)
                .then(|| {
                    k["keyId"]
                        .as_str()
                        .map(|id| (id.to_string(), k["bound"] == true))
                })
                .flatten()
        }))
    }

    fn binding(&self, credential: &ProtectedKey, public: &[u8]) -> Result<Option<Value>, String> {
        let Ok(identity) = (self.call)("device.identity", json!({})) else {
            return Ok(None);
        };
        let (Some(device_id), Some(device_key)) = (
            identity["deviceId"].as_str(),
            identity["endpointId"].as_str(),
        ) else {
            return Ok(None);
        };
        let action = bind_action(
            device_id,
            device_key,
            HELLO_DEVICE,
            &rightkit_fs::digest::hex(public),
        );
        let mut signed = self.sign(credential, public, "bind", "bind", &action, "")?;
        signed["deviceId"] = json!(device_id);
        signed["deviceKey"] = json!(device_key);
        Ok(Some(signed))
    }

    fn enrol(&self) -> Result<ProtectedKey, String> {
        let credential = self.key()?;
        credential.delete().map_err(err)?;
        let created = credential
            .create(Protection::UserPresence)
            .map_err(|_| "Windows Hello did not create the key".to_string())?;
        let public = pkcs1(created)?;
        let action = enroll_action(&public);
        let proof = self.sign(&credential, &public, "enroll", "enroll", &action, "")?;
        (self.call)(
            "remote.owner.key.enrol.local",
            json!({
                "publicKey": rightkit_fs::digest::hex(&public),
                "device": HELLO_DEVICE,
                "proof": proof,
                "binding": self.binding(&credential, &public)?,
            }),
        )?;
        Ok(credential)
    }

    pub fn bind_key(&self) -> Result<Value, String> {
        if !hello_supported() {
            return Err("Windows Hello is not set up on this computer".to_string());
        }
        let Some((id, bound)) = self.enrolled_key()? else {
            return Ok(json!({ "bound": false, "reason": "no_key" }));
        };
        if bound {
            return Ok(json!({ "bound": true }));
        }
        let credential = self.key()?;
        let public = public_key(&credential)?;
        if key_id_of(&public) != id {
            return Err("The enrolled key is not this computer's Hello key".to_string());
        }
        let params = json!({
            "publicKey": rightkit_fs::digest::hex(&public),
            "device": HELLO_DEVICE,
            "binding": self.binding(&credential, &public)?
                .ok_or("The engine cannot say which device this is".to_string())?,
        });
        (self.call)("remote.owner.key.bind.local", params)?;
        Ok(json!({ "bound": true }))
    }

    fn ready(&self) -> Result<(ProtectedKey, Vec<u8>, bool), String> {
        if !hello_supported() {
            return Err("Windows Hello is not set up on this computer".to_string());
        }
        let enrolled = self.enrolled_key()?;
        let existing = match &enrolled {
            Some((id, _)) => {
                let credential = self.key()?;
                match credential.public_key().map_err(err)? {
                    Some(public) => (key_id_of(&pkcs1(public)?) == *id).then_some(credential),
                    None => None,
                }
            }
            None => None,
        };
        let bound = enrolled.as_ref().is_some_and(|(_, bound)| *bound);
        let fresh = existing.is_none();
        let credential = match existing {
            Some(c) => c,
            None => self.enrol()?,
        };
        let public = public_key(&credential)?;
        if !bound
            && !fresh
            && let Ok(Some(binding)) = self.binding(&credential, &public)
            && let Err(error) = (self.call)(
                "remote.owner.key.bind.local",
                json!({
                    "publicKey": rightkit_fs::digest::hex(&public),
                    "device": HELLO_DEVICE,
                    "binding": binding,
                }),
            )
        {
            (self.bind_failed)(&error);
        }
        Ok((credential, public, fresh))
    }

    pub fn proof(&self, op: &str, pairing_id: Option<&str>, scope: Value) -> Result<Value, String> {
        let (credential, public, _) = self.ready()?;
        let issued = (self.call)(
            "device.owner.challenge",
            json!({ "op": op, "pairingId": pairing_id, "guest": scope["guest"], "leaseMs": scope["leaseMs"], "digest": scope["digest"] }),
        )?;
        let text = |k: &str| {
            issued[k]
                .as_str()
                .map(str::to_string)
                .ok_or("bad challenge")
        };
        let (challenge, action, client) = (text("challenge")?, text("action")?, text("client")?);
        let sig = self.sign(&credential, &public, "device", &challenge, &action, &client)?;
        Ok(json!({ "challenge": challenge, "sig": sig }))
    }

    pub fn settings_proof(&self, key: &str, value: &Value) -> Result<Option<Value>, String> {
        let params = json!({ "key": key, "value": value });
        let mut issued = (self.call)("remote.settings.challenge", params.clone())?;
        if issued["needed"] != true {
            return Ok(None);
        }
        let (credential, public, fresh) = self.ready()?;
        if fresh {
            issued = (self.call)("remote.settings.challenge", params)?;
        }
        let text = |k: &str| {
            issued[k]
                .as_str()
                .map(str::to_string)
                .ok_or("bad challenge")
        };
        let (challenge, action, client) = (text("challenge")?, text("action")?, text("client")?);
        let sig = self.sign(
            &credential,
            &public,
            "settings",
            &challenge,
            &action,
            &client,
        )?;
        Ok(Some(json!({ "challenge": challenge, "sig": sig })))
    }

    fn approval_client(&self, id: &str) -> Result<String, String> {
        let reply = (self.call)("remote.approvals.pending", json!({}))?;
        reply["items"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == id))
            .map(|row| row["client"].as_str().unwrap_or("").to_string())
            .ok_or_else(|| "That request is gone, answered or expired".to_string())
    }

    pub fn approval_proof(&self, id: &str, digest: &str) -> Result<Value, String> {
        let client = self.approval_client(id)?;
        let (credential, public, _) = self.ready()?;
        self.sign(&credential, &public, "approve", id, digest, &client)
    }

    /// Starts a recovery and signs it: the parameters `challenge` and `sig`. `action` is what the
    /// signature commits to (the gateway's `unlock::recovery_action`), `unavailable` the refusal when
    /// the engine gave no challenge.
    pub fn recovery_proof(&self, action: &str, unavailable: &str) -> Result<Value, String> {
        let issued = (self.call)("remote.security.recover.challenge", json!({}))?;
        let (Some(challenge), Some(client)) =
            (issued["challenge"].as_str(), issued["client"].as_str())
        else {
            return Err(unavailable.to_string());
        };
        if !hello_supported() {
            return Err("Windows Hello is not set up on this computer".to_string());
        }
        let credential = self.key()?;
        let public = public_key(&credential)?;
        let enrolled = self
            .enrolled_key()?
            .is_some_and(|(id, _)| id == key_id_of(&public));
        if !enrolled {
            return Err(
                "The enrolled owner-check key is not this computer's Hello key".to_string(),
            );
        }
        let sig = self.sign(&credential, &public, "recover", challenge, action, client)?;
        Ok(json!({ "challenge": challenge, "sig": sig }))
    }
    /// The parameters of `remote.security.recover` that set the new `pin`: the signed challenge of
    /// [`Self::recovery_proof`] and the PIN, with nothing repaired.
    pub fn pin_recovery_params(
        &self,
        action: &str,
        pin: &str,
        unavailable: &str,
    ) -> Result<Value, String> {
        let mut params = self.recovery_proof(action, unavailable)?;
        params["repair"] = json!(false);
        params["pin"] = json!(pin);
        Ok(params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(call: fn(&str, Value) -> Result<Value, String>) -> HelloOwnerKey {
        HelloOwnerKey {
            credential: "test-owner-key",
            reason: "test",
            call,
            bind_failed: |_| {},
        }
    }

    #[test]
    fn a_status_that_cannot_be_read_is_not_an_empty_one() {
        assert!(owner(|_, _| Err("busy".into())).enrolled_key().is_err());
        assert!(owner(|_, _| Ok(json!({}))).enrolled_key().is_err());
        assert_eq!(
            owner(|_, _| Ok(json!({ "keys": [] }))).enrolled_key(),
            Ok(None)
        );
    }
}
