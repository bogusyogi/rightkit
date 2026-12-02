use crate::util::{base64_decode, base64_encode, err, sha256_hex, Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(super) const FILE: &str = "keychain.json";
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Item {
    pub service: String,
    pub account: String,
    pub blob: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Snapshot {
    pub prefix: String,
    pub items: Vec<Item>,
}

fn starts_with_prefix(service: &str, prefix: &str) -> bool {
    service.to_lowercase().starts_with(&prefix.to_lowercase())
}

fn key(service: &str, account: &str) -> (String, String) {
    (service.to_lowercase(), account.to_lowercase())
}

fn item_key(item: &Item) -> (String, String) {
    key(&item.service, &item.account)
}

pub(super) fn prefix_ok(prefix: &str) -> bool {
    let p = prefix.trim();
    p == prefix && !p.is_empty() && p.len() <= 128 && !p.contains(['*', '?', '\\', '/', '\0'])
}

fn validate(prefix: &str, snapshot: &Snapshot) -> Result<()> {
    if snapshot.prefix != prefix || !prefix_ok(prefix) {
        return err("the Keychain snapshot names a different prefix than the marker");
    }
    let mut seen = BTreeSet::new();
    for item in &snapshot.items {
        if !starts_with_prefix(&item.service, prefix) {
            return err("the Keychain snapshot holds a service outside the prefix");
        }
        if item.account.is_empty() {
            return err("the Keychain snapshot holds an item with no account");
        }
        if !seen.insert(item_key(item)) {
            return err("the Keychain snapshot repeats a service and account");
        }
        let bytes = base64_decode(&item.blob)
            .ok_or_else(|| Error("a Keychain value is not valid base64".into()))?;
        if bytes.is_empty()
            || base64_encode(&bytes) != item.blob
            || sha256_hex(&bytes) != item.sha256
        {
            return err("a Keychain value is empty, noncanonical or fails its hash");
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn parse_value(rest: &str) -> Result<Option<String>> {
    let rest = rest.trim();
    if rest == "<NULL>" {
        return Ok(None);
    }
    if let Some(hex) = rest.strip_prefix("0x") {
        let digits: String = hex.chars().take_while(char::is_ascii_hexdigit).collect();
        if !digits.len().is_multiple_of(2) {
            return err("a keychain attribute has an odd-length hex value");
        }
        let bytes = (0..digits.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&digits[i..i + 2], 16))
            .collect::<std::result::Result<Vec<u8>, _>>()
            .map_err(|_| Error("a keychain attribute has an invalid hex value".into()))?;
        return String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| Error("a keychain attribute is not valid UTF-8".into()));
    }
    if rest.len() >= 2 && rest.starts_with('"') && rest.ends_with('"') {
        let inner = &rest[1..rest.len() - 1];
        if inner.contains(['\\', '"']) {
            return err("a keychain attribute holds an escape the listing cannot represent");
        }
        return Ok(Some(inner.to_string()));
    }
    err("a keychain attribute has an unreadable value")
}

#[cfg(target_os = "macos")]
fn parse_dump(text: &str, prefix: &str) -> Result<Vec<(String, String)>> {
    let mut found = Vec::new();
    let mut generic = false;
    let mut service: Option<String> = None;
    let mut account: Option<String> = None;
    let mut open = false;
    let mut flush = |generic: bool,
                     open: bool,
                     service: &mut Option<String>,
                     account: &mut Option<String>|
     -> Result<()> {
        let (svc, acct) = (service.take(), account.take());
        if !(open && generic) {
            return Ok(());
        }
        let Some(svc) = svc else { return Ok(()) };
        if !starts_with_prefix(&svc, prefix) {
            return Ok(());
        }
        match acct {
            Some(acct) => {
                found.push((svc, acct));
                Ok(())
            }
            None => err(format!(
                "Keychain item of service {svc} has no account; the snapshot cannot address it"
            )),
        }
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some(class) = line.strip_prefix("class:") {
            flush(generic, open, &mut service, &mut account)?;
            let class = class.trim();
            generic = class == "\"genp\"" || class.to_ascii_lowercase().starts_with("0x67656e70");
            open = true;
        } else if let Some(rest) = line.strip_prefix("\"svce\"<blob>=") {
            service = parse_value(rest)?;
        } else if let Some(rest) = line.strip_prefix("\"acct\"<blob>=") {
            account = parse_value(rest)?;
        }
    }
    flush(generic, open, &mut service, &mut account)?;
    found.sort_by_key(|(s, a)| key(s, a));
    found.dedup_by_key(|(s, a)| key(s, a));
    Ok(found)
}

#[cfg(target_os = "macos")]
mod sys {
    use super::{err, parse_dump, Error, Result};
    use rightkit_credentials::{Config, Namespace, Secret, Store};
    use std::process::Command;
    use std::time::Duration;

    fn cred_err(e: rightkit_credentials::Error) -> Error {
        Error(e.to_string())
    }

    fn store_for(service: &str) -> Result<Store> {
        let ns = Namespace::new(service.to_string()).map_err(cred_err)?;
        Ok(Store::open(Config::new(ns)))
    }

    fn security(args: &[&str]) -> Result<String> {
        let out = crate::process::output_bounded(
            Command::new("/usr/bin/security").args(args),
            Duration::from_secs(60),
        )
        .map_err(|e| Error(format!("`security {}` failed: {e}", args.join(" "))))?
        .ok_or_else(|| {
            Error(format!(
                "`security {}` did not finish within 60s",
                args.join(" ")
            ))
        })?;
        if !out.status.success() {
            return err(format!(
                "`security {}` exited with {}",
                args.join(" "),
                out.status
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn default_keychain() -> Result<String> {
        let text = security(&["default-keychain", "-d", "user"])?;
        let path = text.trim().trim_matches('"').to_string();
        if !path.starts_with('/') || path.contains('\n') {
            return err("the user's default keychain could not be resolved");
        }
        Ok(path)
    }

    pub fn list(prefix: &str) -> Result<Vec<(String, String)>> {
        let keychain = default_keychain()?;
        parse_dump(&security(&["dump-keychain", &keychain])?, prefix)
    }

    pub fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>> {
        let secret = store_for(service)?.get(account).map_err(cred_err)?;
        Ok(secret.map(|s| s.expose_bytes().to_vec()))
    }

    pub fn set(service: &str, account: &str, value: &[u8]) -> Result<()> {
        store_for(service)?
            .set(account, &Secret::from_bytes(value.to_vec()))
            .map_err(|e| {
                Error(format!(
                    "cannot write Keychain item {service}/{account}: {e}"
                ))
            })
    }

    pub fn delete(service: &str, account: &str) -> Result<()> {
        store_for(service)?
            .delete(account)
            .map(|_| ())
            .map_err(|e| {
                Error(format!(
                    "cannot remove Keychain item {service}/{account} the run created: {e}"
                ))
            })
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    use super::{err, Result};

    pub fn list(_prefix: &str) -> Result<Vec<(String, String)>> {
        err("the Keychain exists on macOS only")
    }

    pub fn get(_service: &str, _account: &str) -> Result<Option<Vec<u8>>> {
        err("the Keychain exists on macOS only")
    }

    pub fn set(_service: &str, _account: &str, _value: &[u8]) -> Result<()> {
        err("the Keychain exists on macOS only")
    }

    pub fn delete(_service: &str, _account: &str) -> Result<()> {
        err("the Keychain exists on macOS only")
    }
}

fn read_all(prefix: &str) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    for (service, account) in sys::list(prefix)? {
        let bytes = sys::get(&service, &account)?.ok_or_else(|| {
            Error(format!(
                "Keychain item {service}/{account} was listed but could not be read; nothing was changed"
            ))
        })?;
        items.push(Item {
            service,
            account,
            blob: base64_encode(&bytes),
            sha256: sha256_hex(&bytes),
        });
    }
    items.sort_by_key(item_key);
    Ok(items)
}

pub(super) fn snapshot(snap_dir: &Path, prefix: &str) -> Result<String> {
    if !prefix_ok(prefix) {
        return err(format!(
            "app_identifier {prefix:?} cannot be a Keychain service prefix"
        ));
    }
    let snapshot = Snapshot {
        prefix: prefix.to_string(),
        items: read_all(prefix)?,
    };
    validate(prefix, &snapshot)?;
    let bytes = serde_json::to_vec_pretty(&snapshot)?;
    let path = snap_dir.join(FILE);
    rightkit_fs::private::write_private_file(&path, &bytes)
        .map_err(|e| Error(format!("cannot write {}: {e}", path.display())))?;
    Ok(sha256_hex(&bytes))
}

pub(super) fn load(snap_dir: &Path, prefix: &str, expected: &str) -> Result<Snapshot> {
    let path = snap_dir.join(FILE);
    rightkit_fs::private::verify_owner_only(&path)
        .map_err(|e| Error(format!("{} is not private: {e}", path.display())))?;
    let meta = std::fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return err("the Keychain snapshot must be a regular file within the size limit");
    }
    let bytes = std::fs::read(&path)?;
    if sha256_hex(&bytes) != expected {
        return err(
            "the Keychain snapshot does not match the restore marker; live data was NOT touched",
        );
    }
    let snapshot: Snapshot = serde_json::from_slice(&bytes)
        .map_err(|_| Error("the Keychain snapshot JSON has an invalid shape".into()))?;
    validate(prefix, &snapshot)?;
    Ok(snapshot)
}

pub(super) fn restore(prefix: &str, snapshot: &Snapshot) -> Result<usize> {
    validate(prefix, snapshot)?;
    for item in &snapshot.items {
        let bytes = base64_decode(&item.blob)
            .ok_or_else(|| Error("a Keychain value is not valid base64".into()))?;
        sys::set(&item.service, &item.account, &bytes)?;
    }
    let wanted: BTreeSet<(String, String)> = snapshot.items.iter().map(item_key).collect();
    for (service, account) in sys::list(prefix)? {
        if !wanted.contains(&key(&service, &account)) {
            sys::delete(&service, &account)?;
        }
    }
    let after = read_all(prefix)?;
    let live: BTreeMap<(String, String), &Item> = after.iter().map(|i| (item_key(i), i)).collect();
    if live.len() != snapshot.items.len() {
        return err(format!(
            "{} Keychain item(s) under {prefix} after the restore, {} in the snapshot",
            live.len(),
            snapshot.items.len()
        ));
    }
    for item in &snapshot.items {
        match live.get(&item_key(item)) {
            Some(now) if now.sha256 == item.sha256 => {}
            Some(_) => {
                return err(format!(
                    "Keychain item {}/{} does not match the snapshot after the restore",
                    item.service, item.account
                ))
            }
            None => {
                return err(format!(
                    "Keychain item {}/{} is missing after the restore",
                    item.service, item.account
                ))
            }
        }
    }
    Ok(snapshot.items.len())
}
