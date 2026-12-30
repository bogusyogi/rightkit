//! The encrypted backup file, the same on a desktop and in a browser: the vault file's sealed bytes and its public header.
//! It opens only with the password, which is not in it. Attached files are not in it either.
//!
//! ```text
//! {"format": "<app>-backup/1", "account", "created_at", "generation",
//!  "header": {HeaderWire}, "vault": base64(Vault::to_bytes)}
//! ```

use serde_json::{json, Value};

use crate::header::Header;
use crate::wire::{base64_decode, base64_encode};

pub const EXTENSION: &str = ".rkbackup";

/// A backup file as read back. Nothing in it is trusted until its vault has opened and its header matches.
pub struct Backup {
    pub account: String,
    pub created_at: u64,
    pub generation: u64,
    pub header: Value,
    /// The sealed vault file.
    pub file: Vec<u8>,
}

impl Backup {
    /// Whether `opened` (the vault's file once it has opened) is the vault this file's header names.
    pub fn header_matches(&self, opened: &[u8]) -> bool {
        // A backup of a locked vault has no integrity value, and one made without a code no wrap for it. Neither says
        // which vault this is; everything else must be there and equal.
        let Some(mut named) = self.header.as_object().cloned() else {
            return false;
        };
        named.remove("integrity");
        named.remove("recoveryWrap");
        Header::from_file(opened).is_some_and(|held| {
            held.vault_id == self.account && Value::Object(named) == held.stable_value()
        })
    }
}

/// The format name of the app `prefix`.
pub fn format(prefix: &str) -> String {
    format!("{prefix}-backup/1")
}

/// The file's bytes. `None` if it cannot be encoded.
pub fn encode(
    format: &str,
    account: &str,
    created_at: u64,
    generation: u64,
    header: &Header,
    file: &[u8],
) -> Option<Vec<u8>> {
    serde_json::to_vec(&json!({
        "format": format,
        "account": account,
        "created_at": created_at,
        "generation": generation,
        "header": header.to_value(),
        "vault": base64_encode(file),
    }))
    .ok()
}

/// `None` for anything that is not a backup of this format.
pub fn parse(bytes: &[u8], format: &str) -> Option<Backup> {
    let doc: Value = serde_json::from_slice(bytes).ok()?;
    let map = doc.as_object()?;
    (map.get("format")?.as_str()? == format).then_some(())?;
    Some(Backup {
        account: map.get("account")?.as_str()?.to_string(),
        created_at: map.get("created_at").and_then(Value::as_u64).unwrap_or(0),
        generation: map.get("generation")?.as_u64()?,
        header: map.get("header")?.clone(),
        file: base64_decode(map.get("vault")?.as_str()?)?,
    })
}
