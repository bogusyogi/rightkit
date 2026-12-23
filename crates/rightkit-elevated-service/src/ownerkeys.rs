use std::path::PathBuf;

use rightkit_crypto::{hex_encode, sha256};
use rightkit_fs::digest::unhex;
use serde_json::{Value, json};

use crate::policy;
use crate::protocol::refusal;
use crate::service::{data_dir, is_elevated, log, now_ms};

const MAC_DEVICE: &str = "mac-owner-check";
const HELLO_DEVICE: &str = "windows-hello";

fn path() -> PathBuf {
    data_dir().join("owner-keys.json")
}

fn key_id(public: &[u8]) -> String {
    hex_encode(&sha256(public)[..16])
}

fn is_p256(public: &[u8]) -> bool {
    public.len() == 65 && public[0] == 4
}

fn is_hello_rsa(public: &[u8]) -> bool {
    public.len() == 270
        && public.starts_with(&[0x30, 0x82, 0x01, 0x0a, 0x02, 0x82, 0x01, 0x01, 0x00])
        && public[9] & 0x80 != 0
        && public.ends_with(&[0x02, 0x03, 0x01, 0x00, 0x01])
}

fn alg_of(device: &str, public: &[u8]) -> Option<&'static str> {
    match device {
        MAC_DEVICE if is_p256(public) => Some("p256"),
        HELLO_DEVICE if is_hello_rsa(public) => Some("rsa2048"),
        _ => None,
    }
}

fn load() -> Result<Vec<Value>, &'static str> {
    if !policy::locked_down(&data_dir(), true) {
        return Err("the service's data folder can be changed by non-administrators");
    }
    let bytes = match std::fs::read(path()) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("the owner-key file cannot be read"),
    };
    let file: Value =
        serde_json::from_slice(&bytes).map_err(|_| "the owner-key file is damaged")?;
    let keys = file
        .get("keys")
        .and_then(Value::as_array)
        .ok_or("the owner-key file is damaged")?;
    for k in keys {
        let public = k
            .get("publicKey")
            .and_then(Value::as_str)
            .and_then(unhex)
            .ok_or("the owner-key file is damaged")?;
        let device = k.get("device").and_then(Value::as_str).unwrap_or("");
        if alg_of(device, &public).is_none()
            || k.get("keyId").and_then(Value::as_str) != Some(key_id(&public).as_str())
        {
            return Err("the owner-key file is damaged");
        }
    }
    Ok(keys.clone())
}

pub fn list() -> Value {
    match load() {
        Ok(keys) => json!({ "ok": true, "keys": keys }),
        Err(why) => refusal("owner_keys_damaged", why),
    }
}

fn write(keys: &[Value]) -> Result<(), String> {
    let data = data_dir();
    if !policy::locked_down(&data, true) {
        return Err(format!(
            "{} can be changed by non-administrators; reinstall the service",
            data.display()
        ));
    }
    let bytes = serde_json::to_vec_pretty(&json!({ "version": 1, "keys": keys }))
        .map_err(|e| e.to_string())?;
    rightkit_fs::atomic_write(&path(), &bytes).map_err(|e| e.to_string())
}

pub fn enrol(device: &str, public_hex: &str) -> Result<(), String> {
    if !is_elevated() {
        return Err("owner-enrol must run elevated".to_string());
    }
    let public = unhex(public_hex).ok_or("the key is not hex")?;
    let alg = alg_of(device, &public).ok_or("the key is not an owner-check key of that device")?;
    let mut keys = load().map_err(str::to_string)?;
    let id = key_id(&public);
    keys.retain(|k| k.get("device").and_then(Value::as_str) != Some(device));
    keys.push(json!({
        "keyId": id, "device": device, "alg": alg, "publicKey": hex_encode(&public),
        "enrolledMs": now_ms(),
    }));
    write(&keys)?;
    log("owner-enrolled", &format!("key={id} device={device}"));
    Ok(())
}

pub fn revoke(target: &str) -> Result<(), String> {
    if !is_elevated() {
        return Err("owner-revoke must run elevated".to_string());
    }
    let mut keys = load().map_err(str::to_string)?;
    let before = keys.len();
    if target == "all" {
        keys.clear();
    } else {
        keys.retain(|k| k.get("keyId").and_then(Value::as_str) != Some(target));
    }
    if keys.len() == before && target != "all" {
        return Err("no enrolled owner-check key has that id".to_string());
    }
    write(&keys)?;
    log("owner-revoked", &format!("key={target}"));
    Ok(())
}
