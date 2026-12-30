//! Android account sign-in, Contracts 1.2 recovery, and sync (ISS-12, R2, R9, P4.5).
//!
//! Delegates 100% of protocol, cryptography, Contracts 1.2 recovery, R9 code rotation, and Mirror sync to
//! `rightkit_vault_provider::{signin, phone}` so iOS and Android share one verified Rust implementation.

use std::path::{Path, PathBuf};

use rightkit_vault_provider::net::{Http, Https};
use rightkit_vault_provider::{phone, signin, Failure};
use rightkit_vault_sync::wire::base64_encode;
use rightkit_vault_sync::SyncServer;
use serde::Deserialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

const MAX_JSON: usize = 8192;

/// Sync state file path stored beside the vault file.
pub fn state_path(vault_path: &Path) -> PathBuf {
    let mut name = vault_path.as_os_str().to_os_string();
    name.push(".sync");
    name.into()
}

#[derive(Deserialize)]
struct SignInRequest {
    email: String,
    #[serde(default)]
    totp: Option<String>,
}

#[derive(Deserialize)]
struct Proof {
    oauth_code: String,
    code_verifier: String,
    redirect_uri: String,
}

#[derive(Deserialize)]
struct RecoverRequest {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    totp: Option<String>,
    proof: Proof,
}

#[derive(Deserialize)]
struct SyncRequest {
    account_id: String,
    worker_origin: String,
    #[serde(default)]
    manual: bool,
    now_ms: u64,
    #[serde(default)]
    recovery: Option<phone::Recovery>,
}

fn parsed<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Failure> {
    if text.len() > MAX_JSON {
        return Err(Failure::malformed("sync request"));
    }
    serde_json::from_str(text).map_err(|_| Failure::malformed("sync request"))
}

fn enrolled_json(enrolled: &signin::Enrolled) -> Value {
    let (sign, enc) = enrolled.device_seeds.split_at(32);
    let mut out = json!({
        "account_id": enrolled.account_id,
        "worker_origin": enrolled.worker_origin,
        "root_key_b64": base64_encode(&enrolled.root_key),
        "sign_seed_b64": base64_encode(sign),
        "enc_seed_b64": base64_encode(enc),
    });
    if let (Some(code), Some(map)) = (&enrolled.new_recovery_code, out.as_object_mut()) {
        map.insert("new_recovery_code".to_string(), json!(code.as_str()));
    }
    out
}

/// Level 1 + Level 2 sign-in to an existing synced account on Android (R2, P4.5).
pub fn sign_in(
    vault_path: &Path,
    request_json: &str,
    account_password: &str,
    master_password: &str,
) -> Result<Value, Failure> {
    sign_in_with(
        &Https,
        vault_path,
        request_json,
        account_password,
        master_password,
    )
}

pub fn sign_in_with(
    http: &dyn Http,
    vault_path: &Path,
    request_json: &str,
    account_password: &str,
    master_password: &str,
) -> Result<Value, Failure> {
    let req: SignInRequest = parsed(request_json)?;
    let account = signin::log_in(
        http,
        &signin::Login {
            email: &req.email,
            account_password,
            totp: req.totp.as_deref().filter(|s| !s.is_empty()),
        },
        Some(master_password),
    )?;
    let state = state_path(vault_path);
    let files = signin::Files {
        vault: vault_path,
        state: &state,
    };
    let enrolled = signin::sign_in(http, &account, master_password, &files)?;
    Ok(enrolled_json(&enrolled))
}

/// Contracts 1.2 + R9 recovery on Android: Cloudflare proof + recovery code -> password reset,
/// code rotation, device enrolment, and updated header publication.
pub fn recover(
    vault_path: &Path,
    request_json: &str,
    account_password: &str,
    recovery_code: &str,
    new_password: &str,
) -> Result<Value, Failure> {
    recover_with(
        &Https,
        vault_path,
        request_json,
        account_password,
        recovery_code,
        new_password,
    )
}

pub fn recover_with(
    http: &dyn Http,
    vault_path: &Path,
    request_json: &str,
    account_password: &str,
    recovery_code: &str,
    new_password: &str,
) -> Result<Value, Failure> {
    let req: RecoverRequest = parsed(request_json)?;
    let cf = signin::cloudflare_proof(
        http,
        &req.proof.oauth_code,
        &req.proof.code_verifier,
        &req.proof.redirect_uri,
    )?;
    let ticket = cf
        .recovery_ticket
        .ok_or_else(|| Failure::new("not_found", "this account has no vault yet"))?;
    let email = req
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let account = match email {
        Some(email) if !account_password.is_empty() => signin::log_in(
            http,
            &signin::Login {
                email,
                account_password,
                totp: req.totp.as_deref().filter(|s| !s.is_empty()),
            },
            Some(new_password),
        )?,
        _ => signin::Account {
            account_id: cf.account_id,
            worker_origin: cf.worker_origin,
            ticket: cf
                .access_ticket
                .ok_or_else(|| Failure::new("not_found", "this account has no vault yet"))?,
        },
    };
    let state = state_path(vault_path);
    let files = signin::Files {
        vault: vault_path,
        state: &state,
    };
    let enrolled = signin::recover(http, &account, &ticket, recovery_code, new_password, &files)?;
    Ok(enrolled_json(&enrolled))
}

/// Run one Mirror sync pass on Android against the user's sync Worker.
pub fn sync_pass(
    vault_path: &Path,
    root_key: &[u8],
    device_seeds: &[u8],
    request_json: &str,
) -> Result<Value, Failure> {
    let req: SyncRequest = parsed(request_json)?;
    let seeds = Zeroizing::new(
        <[u8; 64]>::try_from(device_seeds).map_err(|_| Failure::malformed("device seeds"))?,
    );
    let server = phone::server_for(&req.worker_origin, &req.account_id, &seeds)?;
    sync_pass_with(&server, vault_path, root_key, &seeds, &req)
}

fn sync_pass_with(
    server: &dyn SyncServer,
    vault_path: &Path,
    root_key: &[u8],
    seeds: &[u8; 64],
    req: &SyncRequest,
) -> Result<Value, Failure> {
    let state = state_path(vault_path);
    phone::sync(
        vault_path,
        &state,
        &phone::Pass {
            account: &req.account_id,
            manual: req.manual,
            now_ms: req.now_ms,
            recovery: req.recovery.as_ref().map(|r| phone::Recovery {
                old_code: r.old_code.clone(),
                new_code: r.new_code.clone(),
            }),
        },
        root_key,
        seeds,
        server,
    )
}

/// Remove the vault and sync state files on sign-out.
pub fn wipe(vault_path: &Path) -> Result<Value, Failure> {
    phone::wipe(vault_path, &state_path(vault_path))?;
    Ok(json!({ "wiped": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_path_sits_beside_vault_and_wipe_is_idempotent(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("rk-android-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let vault = dir.join("vault.rkpv");
        let state = state_path(&vault);
        assert_eq!(state, dir.join("vault.rkpv.sync"));
        std::fs::write(&vault, b"x")?;
        std::fs::write(&state, b"y")?;
        let out = wipe(&vault).map_err(|f| f.code)?;
        assert_eq!(out.get("wiped"), Some(&json!(true)));
        assert!(!vault.exists() && !state.exists());
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn sync_pass_rejects_short_device_seeds() {
        let dir = std::env::temp_dir().join("rk-android-bad-seeds.rkpv");
        let err = sync_pass(
            &dir,
            &[1u8; 32],
            &[2u8; 16],
            r#"{"account_id":"a","worker_origin":"https://w.example.test","now_ms":1}"#,
        );
        assert_eq!(err.err().map(|f| f.code), Some("malformed"));
    }
}
