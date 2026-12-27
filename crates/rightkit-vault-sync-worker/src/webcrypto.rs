//! Cloudflare Workers WebCrypto (`SubtleCrypto`) Ed25519 verifier with strict canonical pre-check.
//!
//! Runs `check_strict_ed25519_inputs` in pure Rust before delegating the curve verification to
//! Cloudflare's native BoringSSL `globalThis.crypto.subtle` Ed25519 implementation, caching imported
//! `CryptoKey` objects per public key within a single request. Fails closed (`503 ed25519_unavailable`)
//! if WebCrypto Ed25519 is unavailable or rejects.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;

use async_trait::async_trait;
use js_sys::futures::JsFuture;
use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use rightkit_vault_sync_server::{
    check_strict_ed25519_inputs, der_to_raw_p256, Ed25519Verifier, Result, ServerError, WebAuthnAlg,
};
use wasm_bindgen::{JsCast, JsValue};

fn subtle_unavailable() -> ServerError {
    ServerError::Refused {
        status: 503,
        code: "ed25519_unavailable",
        message: "WebCrypto Ed25519 verification is unavailable",
    }
}

fn get_subtle() -> Result<JsValue> {
    let global: JsValue = js_sys::global().into();
    let crypto =
        Reflect::get(&global, &JsValue::from_str("crypto")).map_err(|_| subtle_unavailable())?;
    if crypto.is_null() || crypto.is_undefined() {
        return Err(subtle_unavailable());
    }
    let subtle =
        Reflect::get(&crypto, &JsValue::from_str("subtle")).map_err(|_| subtle_unavailable())?;
    if subtle.is_null() || subtle.is_undefined() {
        return Err(subtle_unavailable());
    }
    Ok(subtle)
}

fn ed25519_algorithm() -> Result<JsValue> {
    let obj: JsValue = Object::new().into();
    let ok = Reflect::set(
        &obj,
        &JsValue::from_str("name"),
        &JsValue::from_str("Ed25519"),
    )
    .map_err(|_| subtle_unavailable())?;
    if !ok {
        return Err(subtle_unavailable());
    }
    Ok(obj)
}

async fn call_subtle(subtle: &JsValue, method: &str, args: &Array) -> Result<JsValue> {
    let fn_val =
        Reflect::get(subtle, &JsValue::from_str(method)).map_err(|_| subtle_unavailable())?;
    let func: Function = fn_val.dyn_into().map_err(|_| subtle_unavailable())?;
    let promise_val = Reflect::apply(&func, subtle, args).map_err(|_| subtle_unavailable())?;
    let promise: Promise = promise_val.dyn_into().map_err(|_| subtle_unavailable())?;
    JsFuture::from(promise)
        .await
        .map_err(|_| subtle_unavailable())
}

/// Per-request Cloudflare Workers WebCrypto Ed25519 verifier.
#[derive(Default)]
pub struct WebCryptoEd25519Verifier {
    key_cache: RefCell<BTreeMap<[u8; 32], JsValue>>,
}

impl WebCryptoEd25519Verifier {
    pub fn new() -> Self {
        Self::default()
    }

    async fn get_or_import_key(&self, subtle: &JsValue, pub_key: &[u8; 32]) -> Result<JsValue> {
        if let Some(cached) = self.key_cache.borrow().get(pub_key).cloned() {
            return Ok(cached);
        }
        let usages: Array = Array::new();
        usages.push(&JsValue::from_str("verify"));
        let usages_val: JsValue = usages.into();

        let args: Array = Array::new();
        args.push(&JsValue::from_str("raw"));
        args.push(&JsValue::from(Uint8Array::from(pub_key.as_slice())));
        args.push(&ed25519_algorithm()?);
        args.push(&JsValue::from_bool(false));
        args.push(&usages_val);

        let key = call_subtle(subtle, "importKey", &args).await?;
        self.key_cache.borrow_mut().insert(*pub_key, key.clone());
        Ok(key)
    }
}

fn two_field_algorithm(name: &str, k2: &str, v2: &str) -> Result<JsValue> {
    let obj: JsValue = Object::new().into();
    let ok1 = Reflect::set(&obj, &JsValue::from_str("name"), &JsValue::from_str(name))
        .map_err(|_| subtle_unavailable())?;
    let ok2 = Reflect::set(&obj, &JsValue::from_str(k2), &JsValue::from_str(v2))
        .map_err(|_| subtle_unavailable())?;
    if !ok1 || !ok2 {
        return Err(subtle_unavailable());
    }
    Ok(obj)
}

fn webauthn_import_algorithm(alg: WebAuthnAlg) -> Result<JsValue> {
    match alg {
        WebAuthnAlg::Es256 => two_field_algorithm("ECDSA", "namedCurve", "P-256"),
        WebAuthnAlg::Rs256 => two_field_algorithm("RSASSA-PKCS1-v1_5", "hash", "SHA-256"),
    }
}

fn webauthn_verify_algorithm(alg: WebAuthnAlg) -> Result<JsValue> {
    match alg {
        WebAuthnAlg::Es256 => two_field_algorithm("ECDSA", "hash", "SHA-256"),
        WebAuthnAlg::Rs256 => Ok(JsValue::from_str("RSASSA-PKCS1-v1_5")),
    }
}

async fn import_webauthn_spki(
    subtle: &JsValue,
    alg: WebAuthnAlg,
    spki: &[u8],
) -> core::result::Result<JsValue, ()> {
    let Ok(alg_obj) = webauthn_import_algorithm(alg) else {
        return Err(());
    };
    let usages: Array = Array::new();
    usages.push(&JsValue::from_str("verify"));
    let usages_val: JsValue = usages.into();

    let args: Array = Array::new();
    args.push(&JsValue::from_str("spki"));
    args.push(&JsValue::from(Uint8Array::from(spki)));
    args.push(&alg_obj);
    args.push(&JsValue::from_bool(false));
    args.push(&usages_val);

    call_subtle(subtle, "importKey", &args)
        .await
        .map_err(|_| ())
}

#[async_trait(?Send)]
impl Ed25519Verifier for WebCryptoEd25519Verifier {
    async fn verify_strict(&self, pub_key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> Result<bool> {
        // Strict canonical + small-order pre-check in pure Rust before touching JS/WebCrypto.
        if !check_strict_ed25519_inputs(pub_key, sig) {
            return Ok(false);
        }
        let subtle = get_subtle()?;
        let key = self.get_or_import_key(&subtle, pub_key).await?;

        let args = Array::new();
        args.push(&ed25519_algorithm()?);
        args.push(&key);
        args.push(&JsValue::from(Uint8Array::from(sig.as_slice())));
        args.push(&JsValue::from(Uint8Array::from(msg)));

        let verified = call_subtle(&subtle, "verify", &args).await?;
        verified.as_bool().ok_or_else(subtle_unavailable)
    }

    async fn webauthn_spki_importable(&self, alg: WebAuthnAlg, spki: &[u8]) -> Result<bool> {
        let subtle = get_subtle()?;
        Ok(import_webauthn_spki(&subtle, alg, spki).await.is_ok())
    }

    async fn verify_webauthn_spki(
        &self,
        alg: WebAuthnAlg,
        spki: &[u8],
        msg: &[u8],
        sig: &[u8],
    ) -> Result<bool> {
        let subtle = get_subtle()?;
        let sig_bytes: Vec<u8> = match alg {
            WebAuthnAlg::Es256 => {
                let Some(raw) = der_to_raw_p256(sig) else {
                    return Ok(false);
                };
                raw.to_vec()
            }
            WebAuthnAlg::Rs256 => sig.to_vec(),
        };
        let Ok(key) = import_webauthn_spki(&subtle, alg, spki).await else {
            return Ok(false);
        };
        let args: Array = Array::new();
        args.push(&webauthn_verify_algorithm(alg)?);
        args.push(&key);
        args.push(&JsValue::from(Uint8Array::from(sig_bytes.as_slice())));
        args.push(&JsValue::from(Uint8Array::from(msg)));

        let verified = call_subtle(&subtle, "verify", &args).await?;
        verified.as_bool().ok_or_else(subtle_unavailable)
    }
}
