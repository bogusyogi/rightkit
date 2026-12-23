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

fn load() -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path()).ok()?).ok()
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
    let mut file = load().unwrap_or_else(|| json!({}));
    let mut keys: Vec<Value> = file
        .get("keys")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    keys.retain(|k| k.get("keyId").and_then(Value::as_str) != Some(id.as_str()));
    keys.push(json!({
        "keyId": id, "deviceId": device, "publicKey": hex_encode(&public),
        "enrolledMs": now_ms(), "revoked": false,
    }));
    file["version"] = json!(1);
    file["computerId"] = json!(computer);
    file["keys"] = Value::Array(keys);
    write(&file)?;
    log("enrolled", &format!("key={id} device={device}"));
    Ok(())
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
