use crate::util::{err, Error, Result};
use rightkit_control::pass::{self, MachineFacts};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const KEY_NAME: &str = "rightkit-owner-pass-dell-v1";
pub const PROVIDER_NAME: &str = "Microsoft Platform Crypto Provider";
pub const FALLBACK: &str = "the software-key-store fallback: a non-exportable P-256 key in the Microsoft Software Key Storage Provider, with its public half added to OWNER_KEYS (not implemented)";
pub const MAX_DAYS: u32 = 90;
const RECORD_FILE: &str = "pass.json";
const SIGNATURE_FILE: &str = "pass.sig";

#[derive(Debug, Clone)]
pub struct MintRequest {
    pub apps: Vec<String>,
    pub days: u32,
}

#[derive(Debug, Clone)]
pub struct Minted {
    pub dir: PathBuf,
    pub record: String,
    pub apps: Vec<String>,
    pub not_after: String,
}

fn app_ok(app: &str) -> bool {
    !app.is_empty()
        && app.len() <= 48
        && app
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn sid_ok(sid: &str) -> bool {
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        return !sid.is_empty() && sid.bytes().all(|b| b.is_ascii_digit());
    }
    sid.starts_with("S-")
        && sid
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

pub fn format_utc(at: SystemTime) -> Result<String> {
    let secs = at
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error("time is before 1970".into()))?
        .as_secs() as i64;
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    ))
}

pub fn canonical_record(apps: &[String], facts: &MachineFacts, not_after: &str) -> Result<String> {
    if apps.is_empty() {
        return err("a pass names at least one app");
    }
    if let Some(bad) = apps.iter().find(|a| !app_ok(a)) {
        return err(format!(
            "app name `{bad}` must be lowercase letters, digits and dashes"
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    if let Some(dup) = apps.iter().find(|a| !seen.insert(a.as_str())) {
        return err(format!("app `{dup}` is listed twice"));
    }
    if !sid_ok(&facts.os_account_sid) {
        return err("the OS account id is not valid for this platform");
    }
    let list = apps
        .iter()
        .map(|a| format!("\"{a}\""))
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!(
        "{{\"apps\":[{list}],\"machine_id_sha256\":\"{}\",\"not_after\":\"{not_after}\",\"os_account_sid\":\"{}\",\"schema\":\"{}\"}}",
        rightkit_fs::digest::hex(&facts.machine_id_sha256),
        facts.os_account_sid,
        pass::SCHEMA
    ))
}

#[cfg(not(target_os = "macos"))]
fn digest(record: &[u8]) -> [u8; 32] {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    hasher.update(record);
    hasher.finalize_bytes()
}

#[cfg(windows)]
mod chip {
    use super::{digest, FALLBACK, KEY_NAME, PROVIDER_NAME};
    use crate::util::{err, Error, Result};
    use windows_061::core::{w, PCWSTR};
    use windows_061::Win32::Security::Cryptography::{
        NCryptFreeObject, NCryptOpenKey, NCryptOpenStorageProvider, NCryptSignHash, CERT_KEY_SPEC,
        NCRYPT_FLAGS, NCRYPT_HANDLE, NCRYPT_KEY_HANDLE, NCRYPT_PROV_HANDLE,
    };

    struct Handle(usize);

    impl Drop for Handle {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: the handle came from NCryptOpenStorageProvider or NCryptOpenKey, is owned by this guard and is freed once.
                let _ = unsafe { NCryptFreeObject(NCRYPT_HANDLE(self.0)) };
            }
        }
    }

    fn refused(step: &str, e: windows_061::core::Error) -> Error {
        Error(format!(
            "the {PROVIDER_NAME} refused {step} for key {KEY_NAME}: {e}. Fallback: {FALLBACK}"
        ))
    }

    pub fn sign(record: &[u8]) -> Result<Vec<u8>> {
        let hash = digest(record);
        let provider_name: PCWSTR = w!("Microsoft Platform Crypto Provider");
        let key_name: PCWSTR = w!("rightkit-owner-pass-dell-v1");
        let mut provider = NCRYPT_PROV_HANDLE::default();
        // SAFETY: provider is a valid out-pointer and provider_name is a static NUL-terminated wide string.
        unsafe { NCryptOpenStorageProvider(&mut provider, provider_name, 0) }
            .map_err(|e| refused("opening the provider", e))?;
        let provider_guard = Handle(provider.0);
        let mut key = NCRYPT_KEY_HANDLE::default();
        // SAFETY: provider is open, key is a valid out-pointer and key_name is a static NUL-terminated wide string.
        unsafe {
            NCryptOpenKey(
                provider,
                &mut key,
                key_name,
                CERT_KEY_SPEC(0),
                NCRYPT_FLAGS(0),
            )
        }
        .map_err(|e| refused("opening the key", e))?;
        let key_guard = Handle(key.0);
        let mut needed = 0u32;
        // SAFETY: key is open, hash is a live 32-byte digest and needed is a valid out-pointer; no signature buffer asks only for the size.
        unsafe { NCryptSignHash(key, None, &hash, None, &mut needed, NCRYPT_FLAGS(0)) }
            .map_err(|e| refused("sizing the signature", e))?;
        let mut signature = vec![0u8; needed as usize];
        let mut written = 0u32;
        // SAFETY: key is open, hash is a live 32-byte digest, signature holds `needed` bytes and written is a valid out-pointer.
        unsafe {
            NCryptSignHash(
                key,
                None,
                &hash,
                Some(&mut signature),
                &mut written,
                NCRYPT_FLAGS(0),
            )
        }
        .map_err(|e| refused("signing", e))?;
        drop(key_guard);
        drop(provider_guard);
        signature.truncate(written as usize);
        if signature.len() != 64 {
            return err(format!(
                "the chip returned a {}-byte signature, not 64 (raw r||s)",
                signature.len()
            ));
        }
        Ok(signature)
    }
}

#[cfg(windows)]
fn sign(record: &[u8]) -> Result<Vec<u8>> {
    chip::sign(record)
}

#[cfg(target_os = "macos")]
fn sign(record: &[u8]) -> Result<Vec<u8>> {
    let dir = crate::storage::managed_root(None).join("owner-pass");
    let helper = dir.join("owner-pass-key");
    let handle = dir.join("mac-enclave-key.handle");
    for needed in [&helper, &handle] {
        if !needed.is_file() {
            return err(format!(
                "the Mac owner key needs {}; build the helper from crates/rightkit-qa/macos/owner-pass-key/main.swift, sign it with a Developer ID and run `owner-pass-key make` once",
                needed.display()
            ));
        }
    }
    let stem = format!("mint-{}", std::process::id());
    let record_file = dir.join(format!("{stem}.record"));
    let signature_file = dir.join(format!("{stem}.sig"));
    let run = || -> Result<Vec<u8>> {
        rightkit_fs::private::write_private_file(&record_file, record)
            .map_err(|e| Error(format!("cannot write {}: {e}", record_file.display())))?;
        let output = std::process::Command::new(&helper)
            .arg("sign")
            .arg(&handle)
            .arg(&record_file)
            .arg(&signature_file)
            .output()
            .map_err(|e| Error(format!("cannot run {}: {e}", helper.display())))?;
        if !output.status.success() {
            return err(format!(
                "{} refused to sign: {}",
                helper.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let signature = std::fs::read(&signature_file)
            .map_err(|e| Error(format!("cannot read {}: {e}", signature_file.display())))?;
        if signature.len() != 64 {
            return err(format!(
                "the Mac owner key returned {} signature bytes, expected 64",
                signature.len()
            ));
        }
        Ok(signature)
    };
    let result = run();
    let _ = std::fs::remove_file(&record_file);
    let _ = std::fs::remove_file(&signature_file);
    result
}

/// The variable that holds the Linux owner key: a P-256 private key, PKCS#8 DER, standard
/// base64. Only the runner reads it; a launched app never receives it.
pub const OWNER_KEY_ENV: &str = "RIGHTKIT_OWNER_KEY";

/// How long a pass the Linux runner mints for itself lasts.
pub const LINUX_RUN_DAYS: u32 = 1;

#[cfg(target_os = "linux")]
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let body = clean
        .strip_suffix(b"==")
        .or_else(|| clean.strip_suffix(b"="))
        .unwrap_or(&clean);
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in body {
        acc = (acc << 6) | value(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(target_os = "linux")]
fn sign(record: &[u8]) -> Result<Vec<u8>> {
    use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
    let _ = digest;
    let text = std::env::var(OWNER_KEY_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| {
            Error(format!(
                "{OWNER_KEY_ENV} is not set: without the owner key no pass is minted and the owner door stays shut"
            ))
        })?;
    let der =
        base64_decode(&text).ok_or_else(|| Error(format!("{OWNER_KEY_ENV} is not base64")))?;
    let rng = ring::rand::SystemRandom::new();
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng)
        .map_err(|_| Error(format!("{OWNER_KEY_ENV} is not a P-256 PKCS#8 key")))?;
    let signature = pair
        .sign(&rng, record)
        .map_err(|_| Error("signing the pass failed".into()))?;
    Ok(signature.as_ref().to_vec())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn sign(record: &[u8]) -> Result<Vec<u8>> {
    let _ = digest(record);
    err(
        "minting needs a Windows TPM key, a Mac Secure Enclave key or the Linux owner key; this platform has none"
            .to_string(),
    )
}

/// The pass a Linux run needs: the one on disk when it still verifies for `app`, otherwise a fresh
/// one-day pass minted with the owner key in [`OWNER_KEY_ENV`].
#[cfg(target_os = "linux")]
pub fn ensure_linux_pass(app: &str) -> Result<()> {
    let dir = pass::pass_path()
        .ok_or_else(|| Error("this platform has no owner pass location".into()))?;
    let facts = pass::machine_facts()
        .map_err(|e| Error(format!("cannot read this machine's identity: {e:?}")))?;
    if let (Ok(record), Ok(signature)) = (
        std::fs::read(dir.join(RECORD_FILE)),
        std::fs::read(dir.join(SIGNATURE_FILE)),
    ) {
        if pass::verify(&record, &signature, &facts, app, SystemTime::now()).is_ok() {
            return Ok(());
        }
    }
    mint(&MintRequest {
        apps: vec![app.to_string()],
        days: LINUX_RUN_DAYS,
    })
    .map(|_| ())
}

fn self_check(
    record: &[u8],
    signature: &[u8],
    facts: &MachineFacts,
    apps: &[String],
    now: SystemTime,
) -> Result<()> {
    for app in apps {
        pass::verify(record, signature, facts, app, now).map_err(|e| {
            Error(format!(
                "the fresh pass does not verify for {app} ({e:?}); the chip key's public half is not in OWNER_KEYS, so nothing was written"
            ))
        })?;
    }
    Ok(())
}

pub fn mint(request: &MintRequest) -> Result<Minted> {
    if request.days == 0 || request.days > MAX_DAYS {
        return err(format!("--days must be 1 to {MAX_DAYS}"));
    }
    let facts = pass::machine_facts()
        .map_err(|e| Error(format!("cannot read this machine's identity: {e:?}")))?;
    let dir = pass::pass_path()
        .ok_or_else(|| Error("this platform has no owner pass location".into()))?;
    let now = SystemTime::now();
    let not_after = format_utc(now + Duration::from_secs(u64::from(request.days) * 86_400))?;
    let record = canonical_record(&request.apps, &facts, &not_after)?;
    let signature = sign(record.as_bytes())?;
    self_check(record.as_bytes(), &signature, &facts, &request.apps, now)?;
    rightkit_fs::private::ensure_private_dir(&dir)
        .map_err(|e| Error(format!("cannot create {}: {e}", dir.display())))?;
    for (name, bytes) in [
        (RECORD_FILE, record.as_bytes()),
        (SIGNATURE_FILE, signature.as_slice()),
    ] {
        let path = dir.join(name);
        rightkit_fs::private::write_private_file(&path, bytes)
            .map_err(|e| Error(format!("cannot write {}: {e}", path.display())))?;
    }
    Ok(Minted {
        dir,
        record,
        apps: request.apps.clone(),
        not_after,
    })
}
