//! The Windows Hello side of an owner approval: confirm a change with the person, and sign the
//! [`crate::approval_sig`] message with this computer's enrolled Hello key.

use crate::approval_sig::{key_id_of, message, HELLO_DEVICE};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::HSTRING;
use windows::Security::Credentials::{KeyCredentialManager, KeyCredentialStatus};
use windows::Security::Cryptography::Core::CryptographicPublicKeyBlobType;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Storage::Streams::IBuffer;

const LIFETIME: u64 = 100;

fn err(error: windows::core::Error) -> String {
    format!("Windows Hello: {}", error.message())
}

/// What the host supplies to the Windows Hello signer.
pub struct HelloHost {
    /// The `KeyCredentialManager` credential that holds the owner-check key.
    pub credential: &'static str,
    /// The product's name, as the refusals state it.
    pub product: &'static str,
    /// The engine's owner-check key status (`ownerCheck.enrolled` and `keys`).
    pub status: fn() -> Option<Value>,
    /// An event name with its fields.
    pub log: fn(&str, &[(&str, &str)]),
}

pub fn owner_key_enrolled(host: &HelloHost) -> bool {
    (host.status)().is_some_and(|s| s["ownerCheck"]["enrolled"].as_bool() == Some(true))
}

fn buffer(bytes: &[u8]) -> Result<IBuffer, String> {
    CryptographicBuffer::CreateFromByteArray(bytes).map_err(err)
}

fn bytes(buffer: &IBuffer) -> Result<Vec<u8>, String> {
    let mut out = windows::core::Array::<u8>::new();
    CryptographicBuffer::CopyToByteArray(buffer, &mut out).map_err(err)?;
    Ok(out.to_vec())
}

pub fn sign_unlock(
    host: &HelloHost,
    id: &str,
    digest: &str,
    client: &str,
) -> Result<Value, String> {
    sign(host, "unlock", id, digest, client, None)
}

pub fn sign_recover(
    host: &HelloHost,
    challenge: &str,
    client: &str,
    new_pin: &str,
) -> Result<Value, String> {
    let pin = rightkit_crypto::hex_encode(&rightkit_crypto::sha256(new_pin.as_bytes()));
    let text = format!(
        "pulse.recover.v1
repair:false
pin:{pin}"
    );
    let action = rightkit_crypto::hex_encode(&rightkit_crypto::sha256(text.as_bytes()));
    sign(host, "recover", challenge, &action, client, None)
}

pub fn confirm(host: &HelloHost, change: &str) -> Result<(), &'static str> {
    use windows::Security::Credentials::UI::{
        UserConsentVerificationResult, UserConsentVerifier,
    };
    match UserConsentVerifier::RequestVerificationAsync(&HSTRING::from(change))
        .and_then(|asked| asked.join())
    {
        Ok(UserConsentVerificationResult::Verified) => Ok(()),
        Ok(
            UserConsentVerificationResult::Canceled
            | UserConsentVerificationResult::RetriesExhausted
            | UserConsentVerificationResult::DeviceBusy,
        ) => Err("owner_check_declined"),
        Ok(_) => Err("owner_check_unavailable"),
        Err(error) => {
            (host.log)("owner_check_failed", &[("reason", err(error).as_str())]);
            Err("owner_check_unavailable")
        }
    }
}

pub fn signing_path(host: &HelloHost) -> bool {
    let Some(status) = (host.status)() else {
        return false;
    };
    status["ownerCheck"]["enrolled"].as_bool() == Some(true)
        && status["keys"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|k| k["device"] == HELLO_DEVICE))
}

pub fn sign_approval(
    host: &HelloHost,
    request: &str,
    digest: &str,
    client: &str,
) -> Result<Value, String> {
    sign(host, "approve", request, digest, client, None)
}

pub fn sign_device(
    host: &HelloHost,
    challenge: &str,
    action: &str,
    client: &str,
) -> Result<Value, String> {
    sign(host, "device", challenge, action, client, None)
}

pub fn sign_browser(
    host: &HelloHost,
    request: &str,
    action: &str,
    nonce: &str,
) -> Result<Value, String> {
    sign(host, "browser", request, action, "", Some(nonce))
}

fn sign(
    host: &HelloHost,
    kind: &str,
    request: &str,
    action: &str,
    client: &str,
    nonce: Option<&str>,
) -> Result<Value, String> {
    if !KeyCredentialManager::IsSupportedAsync()
        .and_then(|a| a.join())
        .unwrap_or(false)
    {
        return Err("Windows Hello is not set up on this computer".to_string());
    }
    let opened = KeyCredentialManager::OpenAsync(&HSTRING::from(host.credential))
        .map_err(err)?
        .join()
        .map_err(err)?;
    if opened.Status().map_err(err)? != KeyCredentialStatus::Success {
        return Err(format!(
            "No Windows Hello key for {0}; enrol it in {0} settings",
            host.product
        ));
    }
    let credential = opened.Credential().map_err(err)?;
    let public = bytes(
        &credential
            .RetrievePublicKeyWithBlobType(CryptographicPublicKeyBlobType::Pkcs1RsaPublicKey)
            .map_err(err)?,
    )?;
    let key_id = key_id_of(&public);
    let enrolled = (host.status)()
        .and_then(|s| s["keys"].as_array().cloned())
        .unwrap_or_default();
    if !enrolled
        .iter()
        .any(|k| k["keyId"] == key_id.as_str() && k["device"] == HELLO_DEVICE)
    {
        return Err(
            "The enrolled owner-check key is not this computer's Hello key".to_string(),
        );
    }
    let nonce = match nonce {
        Some(given) => given.to_ascii_lowercase(),
        None => {
            let mut raw = windows::core::Array::<u8>::new();
            CryptographicBuffer::CopyToByteArray(
                &CryptographicBuffer::GenerateRandom(16).map_err(err)?,
                &mut raw,
            )
            .map_err(err)?;
            rightkit_crypto::hex_encode(&raw)
        }
    };
    let issued = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| "no clock".to_string())?;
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
    let signed = credential
        .RequestSignAsync(&buffer(&text)?)
        .map_err(err)?
        .join()
        .map_err(err)?;
    if signed.Status().map_err(err)? != KeyCredentialStatus::Success {
        return Err("Windows Hello did not confirm".to_string());
    }
    let signature = bytes(&signed.Result().map_err(err)?)?;
    Ok(json!({
        "keyId": key_id, "nonce": nonce, "issued": issued, "expires": expires,
        "signature": rightkit_crypto::hex_encode(&signature),
    }))
}
