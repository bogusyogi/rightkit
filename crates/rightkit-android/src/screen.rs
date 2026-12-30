//! The launcher calls of the JNI surface: they read the arguments' JSON, do the slow work outside the screen state's
//! lock, and hand the outcome to [`crate::launcher`].

use std::path::Path;

use rightkit_password_vault::KdfParams;
use rightkit_vault_provider::{Failure, Layout};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::account::{HttpTransport, Service};
use crate::launcher::{launcher, Device, Event};
use crate::phone::{self, NewVault};

/// Longest event or context text.
const MAX_JSON: usize = 8192;

/// What every call carries: whether the Keystore holds a sealed key, and the epoch the work started in.
#[derive(Deserialize)]
struct Context {
    enrolled: bool,
    #[serde(default)]
    epoch: u64,
}

#[derive(Deserialize)]
struct Form {
    enrolled: bool,
    epoch: u64,
    email: String,
    existing_account: bool,
    totp_code: Option<String>,
}

fn parsed<T: DeserializeOwned>(text: &str) -> Result<T, Failure> {
    if text.len() > MAX_JSON {
        return Err(Failure::malformed("launcher json"));
    }
    serde_json::from_str(text).map_err(|_| Failure::malformed("launcher json"))
}

fn device(vault_path: &Path, enrolled: bool) -> Device {
    Device {
        vault_exists: vault_path.exists(),
        enrolled,
    }
}

/// `{"event": ..., "enrolled": ...}` to the view.
pub fn event(vault_path: &Path, event_json: &str) -> Result<Value, Failure> {
    let context: Context = parsed(event_json)?;
    let event: Event = parsed(event_json)?;
    if matches!(event, Event::RecoveryCodeKept) {
        phone::recovery_code_kept(vault_path)?;
    }
    Ok(launcher().apply(event, device(vault_path, context.enrolled)))
}

pub fn submit(
    vault_path: &Path,
    form_json: &str,
    account_password: &str,
    password: &str,
    confirmation: &str,
) -> Result<Value, Failure> {
    let form: Form = parsed(form_json)?;
    let new = NewVault {
        email: &form.email,
        account_password,
        existing_account: form.existing_account,
        totp_code: form.totp_code.as_deref().filter(|code| !code.is_empty()),
        password,
        confirmation,
    };
    launcher().submitted(new.email, new.existing_account);
    let accounts = Service(HttpTransport::new());
    let made = phone::create(vault_path, &new, KdfParams::recommended(), &accounts);
    Ok(launcher().created(form.epoch, made, device(vault_path, form.enrolled)))
}

pub fn open(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    context_json: &str,
) -> Result<Value, Failure> {
    let context: Context = parsed(context_json)?;
    let device = device(vault_path, context.enrolled);
    // A key that arrives after a lock is not used at all.
    if !launcher().is_current(context.epoch) {
        return Ok(launcher().view(device));
    }
    let listed = phone::list_items(vault_path, layout, root_key);
    if listed.is_ok() {
        let code = phone::pending_recovery_code(vault_path, root_key);
        launcher().pending_code(context.epoch, code);
    }
    Ok(launcher().listed(context.epoch, listed, device))
}

pub fn enrol(
    vault_path: &Path,
    password: &str,
    context_json: &str,
) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let context: Context = parsed(context_json)?;
    let key = phone::root_key(vault_path, password);
    match &key {
        Ok(root) => {
            let code = phone::pending_recovery_code(vault_path, root);
            launcher().pending_code(context.epoch, code);
        }
        Err(failure) => launcher().refused_enrolment(context.epoch, failure),
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    // What Kotlin sends must be what Rust reads.
    #[test]
    fn every_event_kotlin_sends_is_understood() -> Result<(), Box<dyn std::error::Error>> {
        for text in [
            r#"{"event":"show","enrolled":true}"#,
            r#"{"event":"start","enrolled":true}"#,
            r#"{"event":"lock","enrolled":true}"#,
            r#"{"event":"screen_left","covers":true,"enrolled":true}"#,
            r#"{"event":"prompt_started","enrolled":true}"#,
            r#"{"event":"unlock_failed","failure":"not_enrolled","enrolled":true}"#,
            r#"{"event":"seal_requested","epoch":3,"enrolled":true}"#,
            r#"{"event":"sealed","failure":null,"enrolled":true}"#,
            r#"{"event":"recovery_code_kept","enrolled":true}"#,
            r#"{"event":"search","query":"a","enrolled":true}"#,
        ] {
            serde_json::from_str::<Event>(text).map_err(|e| format!("{text}: {e}"))?;
        }
        Ok(())
    }
}
