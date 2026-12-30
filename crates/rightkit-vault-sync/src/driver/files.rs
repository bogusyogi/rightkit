//! Sealed attachments between this device and the server, after a pass that finished.
//!
//! What opens a file is in its item, which travels as every item does; the sealed bytes go beside it, named by the
//! attachment's random id and checked against the SHA-256 the item holds. An item can therefore arrive before its file:
//! `vault.attachments` lists it with `stored: false` until a later round.
//!
//! The server's copy is deleted only by a device that once saw an item refer to it, and only after nothing has for
//! [`GRACE`]: a device that was away that long and still refers to it holds the bytes and sends them again. An id this
//! device never saw is left alone; it may belong to something this device cannot read.
use std::collections::{BTreeMap, BTreeSet};

use super::*;
use rightkit_password_vault::engine::attachment_dir;

/// How long nothing must have referred to a file before the server's copy goes.
const GRACE: Duration = Duration::from_secs(30 * 24 * 3600);
/// Sealed bytes one round carries before the actor looks at its other work.
const ROUND_BYTES: u64 = 64 * 1024 * 1024;
/// The same while a person waits for the answer. A larger file goes in the round after it.
const MANUAL_BYTES: u64 = 4 * 1024 * 1024;
const RETRY: Duration = Duration::from_secs(5 * 60);
const RECHECK: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub(super) struct Files {
    /// The log position the last complete round saw.
    seen: Option<u64>,
    next: Option<Instant>,
    /// Files an item names that are not where they should be yet.
    waiting: usize,
    problem: Option<String>,
}

/// Every id an item has referred to, and since when none does (Unix seconds).
type Known = BTreeMap<String, Option<u64>>;

/// Where the ids of the files here that the server was seen to have are kept.
pub(super) fn stored_path(vault_path: &Path) -> PathBuf {
    vault_path.with_extension("rkpv.files-stored")
}

struct Round {
    waiting: usize,
    /// The round stopped at its byte budget.
    more: bool,
    /// The last file that could not be carried.
    problem: Option<String>,
}

/// Why one file was not carried.
struct Failed {
    message: String,
    /// The server does not answer: trying the others would only wait for each of them.
    offline: bool,
}

impl Failed {
    fn here(message: String) -> Failed {
        Failed {
            message,
            offline: false,
        }
    }

    fn there(what: &str, error: TransportError) -> Failed {
        Failed {
            offline: matches!(error, TransportError::Unavailable { .. }),
            message: format!("{what}: {error}"),
        }
    }
}

impl Files {
    pub(super) fn status(&self) -> Value {
        json!({ "waiting": self.waiting, "problem": self.problem })
    }

    /// One round, when there is a reason for one. `true` when another should follow soon.
    pub(super) fn pass(
        &mut self,
        host: &SyncHost,
        handle: &VaultHandle,
        store: &dyn FileStore,
        position: u64,
        manual: bool,
        stop: &AtomicBool,
    ) -> bool {
        let now = Instant::now();
        let due = self.next.is_none_or(|at| now >= at);
        if !manual && !due && self.seen == Some(position) {
            return false;
        }
        let state = host.vault_path.with_extension("rkpv.files");
        let (wait, more) = match round(&host.vault_path, &state, handle, store, manual, stop) {
            Ok(done) => {
                self.waiting = done.waiting;
                self.problem = done.problem;
                let wait = if done.waiting == 0 { RECHECK } else { RETRY };
                (wait, done.more)
            }
            Err(message) => {
                self.problem = Some(message);
                (RETRY, false)
            }
        };
        self.seen = (!more).then_some(position);
        self.next = Some(now + wait);
        more
    }
}

fn is_id(name: &str) -> bool {
    name.len() == 32
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn local_ids(dir: &Path) -> Result<BTreeSet<String>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(format!("the attached files could not be read: {e}")),
    };
    let mut found = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("the attached files could not be read: {e}"))?;
        if let Some(name) = entry.file_name().to_str().filter(|name| is_id(name)) {
            found.insert(name.to_string());
        }
    }
    Ok(found)
}

/// Damaged or absent is empty: the ids are learned again, and nothing is deleted on the strength of a guess.
fn load_known(state: &Path) -> Known {
    std::fs::read(state)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Whether an attached file is here that the server is not known to have. Needs no vault.
pub(super) fn unsent(vault_path: &Path) -> bool {
    let stored: BTreeSet<String> = std::fs::read(stored_path(vault_path))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    !local_ids(&attachment_dir(vault_path)).is_ok_and(|here| here.is_subset(&stored))
}

fn round(
    vault_path: &Path,
    state: &Path,
    handle: &VaultHandle,
    store: &dyn FileStore,
    manual: bool,
    stop: &AtomicBool,
) -> Result<Round, String> {
    let wanted = with_vault(handle, |vault| Ok(vault.attachment_seals()?))
        .map_err(|fail| fail.into_job().message)?;
    let before = load_known(state);
    if wanted.is_empty() && before.is_empty() {
        return Ok(Round {
            waiting: 0,
            more: false,
            problem: None,
        });
    }
    let dir = attachment_dir(vault_path);
    let mut local = local_ids(&dir)?;
    let failed = |e: TransportError| format!("an attached file was not carried: {e}");
    let mut remote: BTreeSet<String> = store
        .list()
        .map_err(failed)?
        .into_iter()
        .map(|file| file.id)
        .collect();

    let mut carried = 0u64;
    let mut more = false;
    let mut problem = None;
    for (id, (sha256_hex, size)) in &wanted {
        let (here, there) = (local.contains(id), remote.contains(id));
        if here == there {
            continue;
        }
        let budget = if manual { MANUAL_BYTES } else { ROUND_BYTES };
        if stop.load(Ordering::SeqCst) {
            more = true;
            break;
        }
        if (manual || carried > 0) && carried.saturating_add(*size) > budget {
            more = true;
            break;
        }
        // One file that fails does not keep the others back.
        let done = if here {
            send(&dir, id, sha256_hex, store)
        } else {
            fetch(&dir, id, sha256_hex, *size, store)
        };
        match done {
            Ok(()) => {
                carried = carried.saturating_add(*size);
                if here { &mut remote } else { &mut local }.insert(id.clone());
            }
            Err(failed) => {
                problem = Some(failed.message);
                if failed.offline {
                    break;
                }
            }
        }
    }

    let now = now_secs();
    let mut known: Known = wanted.keys().map(|id| (id.clone(), None)).collect();
    let mut ended = Vec::new();
    for (id, since) in before {
        if known.contains_key(&id) || !is_id(&id) {
            continue;
        }
        let since = since.unwrap_or(now);
        if now.saturating_sub(since) >= GRACE.as_secs() {
            ended.push(id);
        } else {
            known.insert(id, Some(since));
        }
    }
    if !ended.is_empty() {
        store.delete(&ended).map_err(failed)?;
        for id in &ended {
            std::fs::remove_file(dir.join(id)).ok();
        }
    }
    let bytes = serde_json::to_vec(&known).map_err(|e| e.to_string())?;
    rightkit_fs::atomic::atomic_write_private(state, &bytes)
        .map_err(|e| format!("the list of attached files could not be written: {e}"))?;
    let stored: BTreeSet<&String> = local
        .intersection(&remote)
        .filter(|id| !ended.contains(*id))
        .collect();
    let stored = serde_json::to_vec(&stored).map_err(|e| e.to_string())?;
    rightkit_fs::atomic::atomic_write_private(&stored_path(vault_path), &stored)
        .map_err(|e| format!("the list of sent files could not be written: {e}"))?;
    let waiting = wanted
        .keys()
        .filter(|id| !local.contains(*id) || !remote.contains(*id))
        .count();
    Ok(Round {
        waiting,
        more,
        problem,
    })
}

fn send(dir: &Path, id: &str, sha256_hex: &str, store: &dyn FileStore) -> Result<(), Failed> {
    let sealed = std::fs::read(dir.join(id))
        .map_err(|e| Failed::here(format!("an attached file could not be read: {e}")))?;
    // A damaged copy must not become everyone's copy.
    if hex_encode(&sha256(&sealed)) != sha256_hex {
        return Err(Failed::here(
            "an attached file on this device is damaged".to_string(),
        ));
    }
    store
        .put(id, sha256_hex, sealed)
        .map_err(|e| Failed::there("an attached file was not sent", e))
}

fn fetch(
    dir: &Path,
    id: &str,
    sha256_hex: &str,
    size: u64,
    store: &dyn FileStore,
) -> Result<(), Failed> {
    let sealed = store
        .get(id, size)
        .map_err(|e| Failed::there("an attached file was not received", e))?;
    if hex_encode(&sha256(&sealed)) != sha256_hex {
        return Err(Failed::here(
            "the server's copy of an attached file is damaged".to_string(),
        ));
    }
    rightkit_fs::ensure_private_dir(dir)
        .map_err(|e| Failed::here(format!("the folder of attached files: {e}")))?;
    rightkit_fs::atomic::atomic_write_private(&dir.join(id), &sealed)
        .map_err(|e| Failed::here(format!("an attached file could not be written: {e}")))
}
