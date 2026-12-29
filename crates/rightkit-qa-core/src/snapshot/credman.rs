use crate::util::{base64_decode, base64_encode, err, sha256_hex, Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

pub(super) const FILE: &str = "credman.json";
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Item {
    pub target: String,
    pub kind: u32,
    pub persist: u32,
    pub user_name: Option<String>,
    pub comment: Option<String>,
    pub blob: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Snapshot {
    pub prefix: String,
    pub items: Vec<Item>,
}

const SEPARATORS: [char; 4] = ['.', '/', ':', '-'];

/// A target matches when the prefix is all of it, ends in a separator or is followed by one, so
/// `dev.app` never matches `dev.application`.
pub(super) fn starts_with_prefix(target: &str, prefix: &str) -> bool {
    match target.to_lowercase().strip_prefix(&prefix.to_lowercase()) {
        Some(rest) => {
            rest.is_empty() || prefix.ends_with(SEPARATORS) || rest.starts_with(SEPARATORS)
        }
        None => false,
    }
}

fn key(item: &Item) -> (String, u32) {
    (item.target.to_lowercase(), item.kind)
}

pub(super) fn prefix_ok(prefix: &str) -> bool {
    let p = prefix.trim();
    p == prefix
        && p.len() >= 8
        && p.len() <= 128
        && p.contains(SEPARATORS)
        && !p.contains(['*', '?', '\\', '/', '\0'])
}

fn validate(prefix: &str, snapshot: &Snapshot) -> Result<()> {
    if snapshot.prefix != prefix || !prefix_ok(prefix) {
        return err("the Credential Manager snapshot names a different prefix than the marker");
    }
    let mut seen = BTreeSet::new();
    for item in &snapshot.items {
        if !starts_with_prefix(&item.target, prefix) {
            return err("the Credential Manager snapshot holds a target outside the prefix");
        }
        if !seen.insert(key(item)) {
            return err("the Credential Manager snapshot repeats a target");
        }
        let bytes = base64_decode(&item.blob)
            .ok_or_else(|| Error("a Credential Manager value is not valid base64".into()))?;
        if base64_encode(&bytes) != item.blob || sha256_hex(&bytes) != item.sha256 {
            return err("a Credential Manager value is noncanonical or fails its hash");
        }
    }
    Ok(())
}

#[cfg(windows)]
mod sys {
    use super::{base64_encode, err, sha256_hex, starts_with_prefix, Item, Result};
    use crate::util::{base64_decode, Error};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND, FILETIME};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredEnumerateW, CredFree, CredWriteW, CREDENTIALW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn text_of(ptr: *const u16) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        // SAFETY: ptr is a NUL-terminated wide string owned by the buffer CredEnumerateW returned, which is alive for this read.
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: the loop above proved `len` initialised u16 units precede the terminator.
        let units = unsafe { std::slice::from_raw_parts(ptr, len) };
        Some(String::from_utf16_lossy(units))
    }

    pub fn read_all(prefix: &str) -> Result<Vec<Item>> {
        let filter = wide(&format!("{prefix}*"));
        let mut count = 0u32;
        let mut list: *mut *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: filter is NUL-terminated and outlives the call; count and list are valid out-pointers.
        let ok = unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut list) };
        if ok == 0 {
            // SAFETY: reads the calling thread's last-error value, set by the failed call above.
            let code = unsafe { GetLastError() };
            if code == ERROR_NOT_FOUND {
                return Ok(Vec::new());
            }
            return err(format!(
                "cannot enumerate Credential Manager items for the snapshot (error {code})"
            ));
        }
        let mut items = Vec::new();
        for index in 0..count as usize {
            // SAFETY: CredEnumerateW returned `count` valid credential pointers in `list`; the buffer is freed only after this loop.
            let cred = unsafe { &**list.add(index) };
            let Some(target) = text_of(cred.TargetName) else {
                continue;
            };
            if !starts_with_prefix(&target, prefix) {
                continue;
            }
            let size = cred.CredentialBlobSize as usize;
            let blob = if size == 0 || cred.CredentialBlob.is_null() {
                Vec::new()
            } else {
                // SAFETY: the credential's blob pointer addresses `size` bytes owned by the enumeration buffer, alive for this copy.
                unsafe { std::slice::from_raw_parts(cred.CredentialBlob, size) }.to_vec()
            };
            items.push(Item {
                target,
                kind: cred.Type,
                persist: cred.Persist,
                user_name: text_of(cred.UserName),
                comment: text_of(cred.Comment),
                blob: base64_encode(&blob),
                sha256: sha256_hex(&blob),
            });
        }
        // SAFETY: list was allocated by CredEnumerateW and is released exactly once, after every read of it.
        unsafe { CredFree(list as *const std::ffi::c_void) };
        items.sort_by(|a, b| {
            (a.target.to_lowercase(), a.kind).cmp(&(b.target.to_lowercase(), b.kind))
        });
        Ok(items)
    }

    pub fn write(item: &Item) -> Result<()> {
        let blob = base64_decode(&item.blob)
            .ok_or_else(|| Error("a Credential Manager value is not valid base64".into()))?;
        let mut target = wide(&item.target);
        let mut user = item.user_name.as_deref().map(wide);
        let mut comment = item.comment.as_deref().map(wide);
        let credential = CREDENTIALW {
            Flags: 0,
            Type: item.kind,
            TargetName: target.as_mut_ptr(),
            Comment: comment
                .as_mut()
                .map_or(std::ptr::null_mut(), |c| c.as_mut_ptr()),
            LastWritten: FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_ptr() as *mut u8,
            Persist: item.persist,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: user
                .as_mut()
                .map_or(std::ptr::null_mut(), |u| u.as_mut_ptr()),
        };
        // SAFETY: credential points at buffers (target, comment, user, blob) that live until the call returns, and CredWriteW only reads them.
        let ok = unsafe { CredWriteW(&credential, 0) };
        if ok == 0 {
            // SAFETY: reads the calling thread's last-error value, set by the failed call above.
            let code = unsafe { GetLastError() };
            return err(format!(
                "cannot write Credential Manager item {} (error {code})",
                item.target
            ));
        }
        Ok(())
    }

    pub fn delete(item: &Item) -> Result<()> {
        let target = wide(&item.target);
        // SAFETY: target is NUL-terminated and outlives the call.
        let ok = unsafe { CredDeleteW(target.as_ptr(), item.kind, 0) };
        if ok == 0 {
            // SAFETY: reads the calling thread's last-error value, set by the failed call above.
            let code = unsafe { GetLastError() };
            if code != ERROR_NOT_FOUND {
                return err(format!(
                    "cannot remove Credential Manager item {} the run created (error {code})",
                    item.target
                ));
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod sys {
    use super::{err, Item, Result};

    pub fn read_all(_prefix: &str) -> Result<Vec<Item>> {
        err("the Credential Manager exists on Windows only")
    }

    pub fn write(_item: &Item) -> Result<()> {
        err("the Credential Manager exists on Windows only")
    }

    pub fn delete(_item: &Item) -> Result<()> {
        err("the Credential Manager exists on Windows only")
    }
}

pub(super) fn snapshot(snap_dir: &Path, prefix: &str) -> Result<String> {
    if !prefix_ok(prefix) {
        return err(format!(
            "app_identifier {prefix:?} cannot be a Credential Manager prefix"
        ));
    }
    let snapshot = Snapshot {
        prefix: prefix.to_string(),
        items: sys::read_all(prefix)?,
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
        return err("the Credential Manager snapshot must be a regular file within the size limit");
    }
    let bytes = std::fs::read(&path)?;
    if sha256_hex(&bytes) != expected {
        return err(
            "the Credential Manager snapshot does not match the restore marker; live data was NOT touched",
        );
    }
    let snapshot: Snapshot = serde_json::from_slice(&bytes)
        .map_err(|_| Error("the Credential Manager snapshot JSON has an invalid shape".into()))?;
    validate(prefix, &snapshot)?;
    Ok(snapshot)
}

pub(super) fn restore(prefix: &str, snapshot: &Snapshot) -> Result<usize> {
    validate(prefix, snapshot)?;
    for item in &snapshot.items {
        sys::write(item)?;
    }
    let wanted: BTreeSet<(String, u32)> = snapshot.items.iter().map(key).collect();
    for live in sys::read_all(prefix)? {
        if !wanted.contains(&key(&live)) {
            sys::delete(&live)?;
        }
    }
    let after = sys::read_all(prefix)?;
    let live: std::collections::BTreeMap<(String, u32), &Item> =
        after.iter().map(|i| (key(i), i)).collect();
    if live.len() != snapshot.items.len() {
        return err(format!(
            "{} Credential Manager item(s) under {prefix} after the restore, {} in the snapshot",
            live.len(),
            snapshot.items.len()
        ));
    }
    for item in &snapshot.items {
        match live.get(&key(item)) {
            Some(now)
                if now.sha256 == item.sha256
                    && now.persist == item.persist
                    && now.user_name == item.user_name
                    && now.comment == item.comment => {}
            Some(_) => {
                return err(format!(
                    "Credential Manager item {} does not match the snapshot after the restore",
                    item.target
                ))
            }
            None => {
                return err(format!(
                    "Credential Manager item {} is missing after the restore",
                    item.target
                ))
            }
        }
    }
    Ok(snapshot.items.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_matches_its_own_target_and_only_across_a_separator() {
        assert!(starts_with_prefix("dev.rightkit.app", "dev.rightkit.app"));
        assert!(starts_with_prefix(
            "Dev.RightKit.App:token",
            "dev.rightkit.app"
        ));
        assert!(starts_with_prefix(
            "dev.rightkit.app-token",
            "dev.rightkit.app"
        ));
        assert!(!starts_with_prefix(
            "dev.rightkit.application",
            "dev.rightkit.app"
        ));
        assert!(!starts_with_prefix("dev.rightkit.app2", "dev.rightkit.app"));
        assert!(starts_with_prefix(
            "dev.rightkit.app-token",
            "dev.rightkit.app-"
        ));
    }

    #[test]
    fn a_short_or_separatorless_prefix_is_refused() {
        assert!(prefix_ok("dev.rightkit.app"));
        assert!(!prefix_ok("a.b"));
        assert!(!prefix_ok("rightkitapp"));
        assert!(!prefix_ok(" dev.rightkit.app"));
    }
}
