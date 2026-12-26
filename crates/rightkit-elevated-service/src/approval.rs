use std::path::PathBuf;

use rightkit_crypto::{EcdsaEncoding, ecdsa_p256_verify, hex_encode, sha256};
use rightkit_fs::digest::unhex;
use serde_json::{Value, json};

use crate::config;
use crate::policy;
use crate::protocol::{approval_message, same};
use crate::service::{data_dir, is_elevated, log, now_ms};

const EXPIRY_AHEAD_MAX_MS: u64 = 90_000;

pub type Refused = (&'static str, String);

fn path() -> PathBuf {
    data_dir().join("phones.json")
}

fn key_id(public: &[u8]) -> String {
    hex_encode(&sha256(public)[..16])
}

/// `Ok(None)`: nothing is enrolled yet. A file that is there and cannot be read is an error, so that it is never
/// written over: it holds the other phones' keys.
fn parse(read: std::io::Result<Vec<u8>>) -> Result<Option<Value>, &'static str> {
    let bytes = match read {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("the phone-key file cannot be read"),
        Ok(bytes) => bytes,
    };
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|file| file.is_object() && file.get("keys").is_none_or(Value::is_array))
        .map(Some)
        .ok_or("the phone-key file is damaged")
}

fn stored() -> Result<Option<Value>, &'static str> {
    if !policy::locked_down(&data_dir(), true) {
        return Err("the service's data folder can be changed by non-administrators");
    }
    parse(std::fs::read(path()))
}

/// For what only reads: an unreadable or unprotected file enrols nobody.
fn load() -> Option<Value> {
    stored().ok().flatten()
}

fn field<'a>(request: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    request
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
}

pub fn verify(request: &Value, id: &str, hash: &str, now: u64) -> Result<String, Refused> {
    let missing = || {
        (
            "sig_invalid",
            "the phone's signed approval is missing".to_string(),
        )
    };
    let (Some(sig), Some(key), Some(nonce), Some(phone), Some(computer), Some(expires)) = (
        field(request, "sig", 160),
        field(request, "keyId", 64),
        field(request, "nonce", 64),
        field(request, "phoneId", 128),
        field(request, "computerId", 128),
        request.get("expiresMs").and_then(Value::as_u64),
    ) else {
        return Err(missing());
    };
    if nonce.len() != 64 || unhex(nonce).is_none() {
        return Err(missing());
    }
    if now > expires {
        return Err((
            "sig_expired",
            "the phone's approval expired (60 seconds); approve again".to_string(),
        ));
    }
    if expires > now.saturating_add(EXPIRY_AHEAD_MAX_MS) {
        return Err((
            "sig_invalid",
            format!(
                "the approval's expiry is not one {} issued",
                config().app_name
            ),
        ));
    }
    let Some(file) = load() else {
        return Err((
            "not_enrolled",
            "no phone key is enrolled in the service".to_string(),
        ));
    };
    let enrolled_computer = file.get("computerId").and_then(Value::as_str).unwrap_or("");
    if enrolled_computer.is_empty() || !same(enrolled_computer.as_bytes(), computer.as_bytes()) {
        return Err((
            "sig_invalid",
            "the approval names another computer".to_string(),
        ));
    }
    let entry = file
        .get("keys")
        .and_then(Value::as_array)
        .and_then(|keys| {
            keys.iter().find(|k| {
                k.get("keyId").and_then(Value::as_str) == Some(key)
                    && k.get("deviceId").and_then(Value::as_str) == Some(phone)
                    && k.get("revoked").and_then(Value::as_bool) != Some(true)
            })
        })
        .ok_or_else(|| {
            (
                "not_enrolled",
                format!(
                    "this phone's key is not enrolled in the service (or was revoked); run `{}`",
                    config().enrol_command
                ),
            )
        })?;
    let public = entry
        .get("publicKey")
        .and_then(Value::as_str)
        .and_then(unhex)
        .filter(|p| p.len() == 65 && p[0] == 4 && key_id(p) == key)
        .ok_or_else(|| {
            (
                "not_enrolled",
                "the enrolled key is damaged; enrol again".to_string(),
            )
        })?;
    let message = approval_message(computer, phone, id, hash, nonce, expires);
    let der = unhex(sig).ok_or_else(missing)?;
    if !ecdsa_p256_verify(&public, &message, &der, EcdsaEncoding::Asn1) {
        return Err((
            "sig_invalid",
            "the phone's signature does not match this approval; nothing ran".to_string(),
        ));
    }
    Ok(nonce.to_string())
}

const MESSAGE_MAX: usize = 2048;

pub fn verify_message(request: &Value) -> Value {
    let bad =
        |message: &'static str| json!({ "ok": false, "code": "sig_invalid", "message": message });
    let (Some(sig), Some(key), Some(phone), Some(computer), Some(message)) = (
        field(request, "sig", 160),
        field(request, "keyId", 64),
        field(request, "deviceId", 128),
        field(request, "computerId", 128),
        field(request, "message", MESSAGE_MAX * 2),
    ) else {
        return bad("the signed answer is incomplete");
    };
    let (Some(der), Some(bytes)) = (unhex(sig), unhex(message)) else {
        return bad("the signed answer is not hex");
    };
    let Some(file) = load() else {
        return json!({ "ok": false, "code": "not_enrolled", "message": "no phone key is enrolled in the service" });
    };
    let enrolled_computer = file.get("computerId").and_then(Value::as_str).unwrap_or("");
    if enrolled_computer.is_empty() || !same(enrolled_computer.as_bytes(), computer.as_bytes()) {
        return bad("the answer names another computer");
    }
    let public = file
        .get("keys")
        .and_then(Value::as_array)
        .and_then(|keys| {
            keys.iter().find(|k| {
                k.get("keyId").and_then(Value::as_str) == Some(key)
                    && k.get("deviceId").and_then(Value::as_str) == Some(phone)
                    && k.get("revoked").and_then(Value::as_bool) != Some(true)
            })
        })
        .and_then(|k| k.get("publicKey").and_then(Value::as_str))
        .and_then(unhex)
        .filter(|p| p.len() == 65 && p[0] == 4 && key_id(p) == key);
    let Some(public) = public else {
        return json!({ "ok": false, "code": "not_enrolled", "message": format!("this phone's key is not enrolled in the service (or was revoked); run `{}`", config().enrol_command) });
    };
    if ecdsa_p256_verify(&public, &bytes, &der, EcdsaEncoding::Asn1) {
        json!({ "ok": true })
    } else {
        log("denied", &format!("verify sig_invalid key={key}"));
        bad("the phone's signature does not match this answer; nothing was approved")
    }
}

pub fn list() -> Value {
    let file = load().unwrap_or_else(|| json!({}));
    let keys: Vec<Value> = file
        .get("keys")
        .and_then(Value::as_array)
        .map(|keys| {
            keys.iter()
                .map(|k| {
                    json!({
                        "keyId": k.get("keyId"),
                        "deviceId": k.get("deviceId"),
                        "revoked": k.get("revoked").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "ok": true, "computerId": file.get("computerId"), "keys": keys })
}

fn plain_id(text: &str) -> bool {
    text.starts_with(config().device_id_prefix)
        && text.len() <= 64
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn write(file: &Value) -> Result<(), String> {
    let data = data_dir();
    if !policy::locked_down(&data, true) {
        return Err(format!(
            "{} can be changed by non-administrators; reinstall the service",
            data.display()
        ));
    }
    let bytes = serde_json::to_vec_pretty(file).map_err(|e| e.to_string())?;
    rightkit_fs::atomic_write(&path(), &bytes).map_err(|e| e.to_string())
}

pub fn enrol(computer: &str, device: &str, public_hex: &str) -> Result<(), String> {
    if !is_elevated() {
        return Err("enrol must run elevated".to_string());
    }
    if !plain_id(computer) || !plain_id(device) {
        return Err(format!(
            "the device ids are not {} device ids",
            config().app_name
        ));
    }
    let public = unhex(public_hex)
        .filter(|p| p.len() == 65 && p[0] == 4)
        .ok_or("the key is not a P-256 public key")?;
    let id = key_id(&public);
    let mut file = stored()?.unwrap_or_else(|| json!({}));
    let keys: Vec<Value> = file
        .get("keys")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let keys = with_enrolled(keys, &id, device, &hex_encode(&public), now_ms());
    file["version"] = json!(1);
    file["computerId"] = json!(computer);
    file["keys"] = Value::Array(keys);
    write(&file)?;
    log("enrolled", &format!("key={id} device={device}"));
    Ok(())
}

/// The key list after a device enrols: its new key replaces every earlier key of that device,
/// as `ownerkeys::enrol` does, so a phone that enrols again leaves no older key that still approves.
fn with_enrolled(
    mut keys: Vec<Value>,
    id: &str,
    device: &str,
    public_hex: &str,
    enrolled_ms: u64,
) -> Vec<Value> {
    keys.retain(|k| {
        k.get("keyId").and_then(Value::as_str) != Some(id)
            && k.get("deviceId").and_then(Value::as_str) != Some(device)
    });
    keys.push(json!({
        "keyId": id, "deviceId": device, "publicKey": public_hex,
        "enrolledMs": enrolled_ms, "revoked": false,
    }));
    keys
}

pub fn revoke(target: &str) -> Result<(), String> {
    let key = target;
    if !is_elevated() {
        return Err("revoke must run elevated".to_string());
    }
    let mut file = load().ok_or("no phone key is enrolled")?;
    let mut found = false;
    if let Some(keys) = file.get_mut("keys").and_then(Value::as_array_mut) {
        for k in keys.iter_mut().filter(|k| {
            k.get("keyId").and_then(Value::as_str) == Some(key)
                || k.get("deviceId").and_then(Value::as_str) == Some(key)
        }) {
            k["revoked"] = json!(true);
            found = true;
        }
    }
    if !found {
        return Err("no enrolled key has that id".to_string());
    }
    write(&file)?;
    log("revoked", &format!("key={key}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_key_file_is_not_read_as_an_empty_one() {
        use std::io::{Error, ErrorKind};
        assert_eq!(parse(Err(Error::from(ErrorKind::NotFound))), Ok(None));
        assert!(parse(Err(Error::from(ErrorKind::PermissionDenied))).is_err());
        for damaged in ["", "{", "[]", r#"{"keys":1}"#] {
            assert!(parse(Ok(damaged.into())).is_err(), "{damaged}");
        }
        assert!(parse(Ok(r#"{"keys":[]}"#.into())).is_ok_and(|file| file.is_some()));
    }

    #[test]
    fn a_device_that_enrols_again_leaves_no_earlier_key() {
        let key = |id: &str, device: &str| json!({ "keyId": id, "deviceId": device, "publicKey": "04aa", "enrolledMs": 1, "revoked": false });
        let before = vec![key("old", "dev_phone"), key("other", "dev_tablet")];
        let after = with_enrolled(before, "new", "dev_phone", "04bb", 2);
        let ids: Vec<&str> = after
            .iter()
            .filter_map(|k| k.get("keyId").and_then(Value::as_str))
            .collect();
        assert_eq!(
            ids,
            ["other", "new"],
            "the phone's old key is gone, another device's key stays"
        );
        assert!(
            !after
                .iter()
                .any(|k| k.get("keyId").and_then(Value::as_str) == Some("old"))
        );
        // Meant: enrol runs elevated, so an administrator who enrols a device whose key was revoked trusts it anew.
        // The revoked entry goes with the device's other keys; only the key enrolled now approves.
        let mut revoked = key("gone", "dev_watch");
        revoked["revoked"] = json!(true);
        let trusted_anew = with_enrolled(vec![revoked], "fresh", "dev_watch", "04cc", 4);
        assert_eq!(trusted_anew.len(), 1);
        assert_eq!(trusted_anew[0]["keyId"], "fresh");
        assert_eq!(trusted_anew[0]["revoked"], false);
        // The same key enrolled again is kept once, under its new time.
        let again = with_enrolled(after, "new", "dev_phone", "04bb", 3);
        assert_eq!(
            again
                .iter()
                .filter(|k| k.get("keyId").and_then(Value::as_str) == Some("new"))
                .count(),
            1
        );
        assert_eq!(
            again
                .last()
                .and_then(|k| k.get("enrolledMs"))
                .and_then(Value::as_u64),
            Some(3)
        );
    }

    fn nonce() -> String {
        "ab".repeat(32)
    }

    fn approval_request(nonce: &str, expires: u64) -> Value {
        json!({
            "sig": "3044",
            "keyId": "k1",
            "nonce": nonce,
            "phoneId": "dev_phone",
            "computerId": "computer-1",
            "expiresMs": expires,
        })
    }

    #[test]
    fn field_takes_only_non_empty_bounded_text_without_control_characters() {
        let request = json!({ "ok": "abc", "empty": "", "num": 7, "ctl": "a\nb" });
        assert_eq!(field(&request, "ok", 3), Some("abc"));
        assert_eq!(field(&request, "ok", 2), None);
        assert_eq!(field(&request, "empty", 3), None);
        assert_eq!(field(&request, "num", 3), None);
        assert_eq!(field(&request, "ctl", 3), None);
        assert_eq!(field(&request, "missing", 3), None);
    }

    #[test]
    fn plain_id_needs_the_device_prefix_and_plain_characters() {
        crate::install_test_config();
        assert!(plain_id("dev_phone1"));
        assert!(!plain_id("phone1"));
        assert!(!plain_id("dev_phone 1"));
        assert!(!plain_id("dev_phone-1"));
        assert!(!plain_id("dev_phone/../x"));
        assert!(plain_id(&format!("dev_{}", "a".repeat(60))));
        assert!(!plain_id(&format!("dev_{}", "a".repeat(61))));
    }

    #[test]
    fn key_id_is_a_hex_digest_of_the_public_key() {
        let key_a = [4u8; 65];
        let key_b = [5u8; 65];
        assert_eq!(key_id(&key_a).len(), 32);
        assert!(key_id(&key_a).bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(key_id(&key_a), key_id(&key_b));
    }

    #[test]
    fn verify_needs_every_signed_field() {
        crate::install_test_config();
        let mut request = approval_request(&nonce(), 10_000);
        request.as_object_mut().unwrap().remove("sig");
        let (code, message) = verify(&request, "req-1", "hash", 1_000).unwrap_err();
        assert_eq!(code, "sig_invalid");
        assert_eq!(message, "the phone's signed approval is missing");
    }

    #[test]
    fn verify_refuses_a_nonce_that_is_not_64_hex_digits() {
        crate::install_test_config();
        let short = approval_request("abcd", 10_000);
        let not_hex = approval_request(&"zz".repeat(32), 10_000);
        for request in [short, not_hex] {
            let (code, message) = verify(&request, "req-1", "hash", 1_000).unwrap_err();
            assert_eq!(code, "sig_invalid");
            assert_eq!(message, "the phone's signed approval is missing");
        }
    }

    #[test]
    fn verify_refuses_an_expired_approval() {
        crate::install_test_config();
        let (code, _) =
            verify(&approval_request(&nonce(), 999), "req-1", "hash", 1_000).unwrap_err();
        assert_eq!(code, "sig_expired");
    }

    #[test]
    fn verify_refuses_an_expiry_further_ahead_than_the_limit() {
        crate::install_test_config();
        let far = 1_000 + EXPIRY_AHEAD_MAX_MS + 1;
        let (code, _) =
            verify(&approval_request(&nonce(), far), "req-1", "hash", 1_000).unwrap_err();
        assert_eq!(code, "sig_invalid");
    }

    #[test]
    fn verify_message_refuses_an_incomplete_answer() {
        crate::install_test_config();
        let reply = verify_message(&json!({}));
        assert_eq!(reply["code"], "sig_invalid");
        assert_eq!(reply["message"], "the signed answer is incomplete");
    }

    #[test]
    fn verify_message_refuses_a_signature_or_message_that_is_not_hex() {
        crate::install_test_config();
        let reply = verify_message(&json!({
            "sig": "zz",
            "keyId": "k1",
            "deviceId": "dev_phone",
            "computerId": "computer-1",
            "message": "00",
        }));
        assert_eq!(reply["message"], "the signed answer is not hex");
    }

    #[test]
    fn verify_message_refuses_an_answer_over_its_size_bound() {
        crate::install_test_config();
        let reply = verify_message(&json!({
            "sig": "3044",
            "keyId": "k1",
            "deviceId": "dev_phone",
            "computerId": "computer-1",
            "message": "a".repeat(MESSAGE_MAX * 2 + 1),
        }));
        assert_eq!(reply["message"], "the signed answer is incomplete");
    }
}
