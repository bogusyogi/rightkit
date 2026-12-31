//! What a website tells the system about passkeys (WebAuthn signals), applied to the vault.
//!
//! The system hands a signal to the AutoFill extension with no user interface, so the extension cannot open the vault: it
//! only writes the signal down ([`queue`]; relying party, credential ids and user handle, none of it secret). The app
//! applies the queue the next time it holds the root key ([`apply`]).
//!
//! A rename is applied before anything is trashed. A signal never destroys anything. A passkey a website no longer accepts is moved to the trash, where the person can
//! restore it until the vault's retention ends.

use std::io::Write;
use std::path::{Path, PathBuf};

use base64ct::{Base64UrlUnpadded, Encoding};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::Failure;
use crate::filelock;
use crate::layout::Layout;
use crate::session::{root_key_from, Session};
use crate::store;

/// The most signals kept waiting. Past it the oldest is dropped: a website repeats its signals.
const MAX_QUEUED: usize = 256;
const MAX_SIGNAL_BYTES: usize = 64 * 1024;
const MAX_QUEUE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Signal {
    /// The website does not know this credential id.
    Unknown {
        rp_id: String,
        credential_id: String,
    },
    /// The complete list of credential ids the website accepts for one user.
    AllAccepted {
        rp_id: String,
        user_handle: String,
        credential_ids: Vec<String>,
    },
    /// The name the website now gives one user's account.
    Renamed {
        rp_id: String,
        user_handle: String,
        name: String,
    },
}

fn queue_path(vault_path: &Path) -> PathBuf {
    let mut name = vault_path.as_os_str().to_owned();
    name.push(".signals");
    PathBuf::from(name)
}

fn read(path: &Path) -> Vec<Signal> {
    let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= MAX_QUEUE_BYTES);
    if !small {
        return Vec::new();
    }
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write(path: &Path, signals: &[Signal]) -> Result<(), Failure> {
    let failed = |_| Failure::internal("the signal queue could not be written");
    let bytes = serde_json::to_vec(signals).map_err(|_| Failure::internal("signal json"))?;
    let staged = path.with_extension("signals-new");
    let mut file = std::fs::File::create(&staged).map_err(failed)?;
    file.write_all(&bytes).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    std::fs::rename(&staged, path).map_err(failed)
}

/// Writes one signal down. Needs no key. With no vault there is nothing it could apply to, and nothing is written.
pub fn queue(vault_path: &Path, signal_json: &str) -> Result<(), Failure> {
    if signal_json.len() > MAX_SIGNAL_BYTES {
        return Err(Failure::malformed("signal"));
    }
    let signal: Signal =
        serde_json::from_str(signal_json).map_err(|_| Failure::malformed("signal"))?;
    let _lock = filelock::hold(vault_path)?;
    // Asked under the lock: a sign-out removes the vault under it.
    if !vault_path.exists() {
        return Ok(());
    }
    let path = queue_path(vault_path);
    let mut signals = read(&path);
    if !signals.contains(&signal) {
        signals.push(signal);
    }
    let excess = signals.len().saturating_sub(MAX_QUEUED);
    signals.drain(..excess);
    write(&path, &signals)
}

/// Applies the queued signals in the order they came and empties the queue. Returns how many passkeys moved to the
/// trash.
pub fn apply(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    now: u64,
) -> Result<usize, Failure> {
    layout.validate()?;
    let _checked = root_key_from(root_key)?;
    let path = queue_path(vault_path);
    if !path.exists() {
        return Ok(0);
    }
    let _lock = filelock::hold(vault_path)?;
    let signals = read(&path);
    let root = Zeroizing::new(root_key.to_vec());
    let mut session = Session::open(vault_path, layout, &root)?;
    let mut passkeys = store::load_passkeys(&session.vault, layout)?;
    for stored in &mut passkeys {
        let handle = Base64UrlUnpadded::encode_string(stored.credential.user_handle());
        // The latest name the website gave is the one that stands.
        let latest = signals.iter().rev().find_map(|signal| match signal {
            Signal::Renamed {
                rp_id,
                user_handle,
                name,
            } if rp_id == stored.credential.rp_id() && *user_handle == handle => Some(name),
            _ => None,
        });
        let Some(name) = latest.filter(|name| !name.is_empty()) else {
            continue;
        };
        let display = stored.credential.user_display_name().to_string();
        if stored.credential.rename(name, &display)? {
            stored.item.username = Some(name.clone());
            store::store_update(
                &mut session.vault,
                layout,
                &stored.item,
                &stored.credential,
                now,
            )?;
        }
    }
    let mut doomed = Vec::new();
    for stored in &passkeys {
        let id = Base64UrlUnpadded::encode_string(stored.credential.credential_id());
        let handle = Base64UrlUnpadded::encode_string(stored.credential.user_handle());
        let refused = signals.iter().any(|signal| match signal {
            Signal::Renamed { .. } => false,
            Signal::Unknown {
                rp_id,
                credential_id,
            } => rp_id == stored.credential.rp_id() && *credential_id == id,
            Signal::AllAccepted {
                rp_id,
                user_handle,
                credential_ids,
            } => {
                rp_id == stored.credential.rp_id()
                    && *user_handle == handle
                    && !credential_ids.contains(&id)
            }
        });
        if refused {
            doomed.push(stored.item.id.clone());
        }
    }
    for item in &doomed {
        session.vault.trash(item, now)?;
    }
    std::fs::remove_file(&path)
        .map_err(|_| Failure::internal("the signal queue could not be emptied"))?;
    Ok(doomed.len())
}
