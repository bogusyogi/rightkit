//! The broker's view of the owner's revocation list: a file cache, an optional online source, and the freshness the
//! admission rule needs ([`crate::gate`]).
//!
//! * The cache is `<state>/revocations.json`: `{"verified_at": <unix seconds>, "document": <signed list>}`. It is read again
//!   whenever the file changes, so a list applied from the command line takes effect in a running broker.
//! * The online source is one `https://` URL the operator named. The broker fetches it on a call when its last attempt is
//!   older than [`MIN_REFETCH_SECS`], so with the source reachable a revocation takes effect within that many seconds of
//!   the owner publishing it. One fetch is bounded to three seconds and one list to `MAX_LIST_BYTES`.
//! * Every list is verified against the pinned owner key and the owner's device id, and must not be older (by `seq`) than
//!   the one held. A list that fails any of that counts as the source not answering.
//! * Without an online source (`Check::NotConfigured`) there is no staleness rule: the operator applies lists by hand and
//!   the credential's expiry is the bound.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use serde_json::{json, Value};

use super::fetch::Source;
use super::state::{read_optional, write_private};
use crate::gate::Check;
use crate::revocation::List;
use crate::signed::Signed;

/// The shortest gap between two fetches of the online source.
pub const MIN_REFETCH_SECS: u64 = 5;
/// The longest list the source may send.
const MAX_LIST_BYTES: usize = 256 * 1024;

struct State {
    list: Option<List>,
    /// When a list last verified, by fetch or by `apply`.
    verified_at: u64,
    /// The last time the online source was asked, and whether it answered with a valid list.
    last_attempt: u64,
    online: bool,
    /// The cache file's modification time when it was last read.
    file_seen: Option<SystemTime>,
    /// The cache file is there and does not read or verify.
    unreadable: bool,
}

/// The revocation list this machine holds, and how fresh it is.
pub struct Revocations {
    file: PathBuf,
    pinned: [u8; 32],
    issuer_id: String,
    source: Option<Source>,
    state: Mutex<State>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// A cache file's list and the time it verified, or why it is not used.
fn read_cache(file: &Path, pinned: &[u8; 32], issuer_id: &str) -> Option<(List, u64)> {
    let text = read_optional(file).ok().flatten()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let verified_at = value.get("verified_at")?.as_u64()?;
    let signed: Signed = serde_json::from_value(value.get("document")?.clone()).ok()?;
    let list = List::open(&signed, pinned, issuer_id).ok()?;
    Some((list, verified_at))
}

impl Revocations {
    /// `enrolled_at` is when the owner signed the credential: with nothing cached it is the last moment the owner's word
    /// is known to be current.
    pub fn load(
        file: PathBuf,
        pinned: [u8; 32],
        issuer_id: String,
        source: Option<Source>,
        enrolled_at: u64,
    ) -> Revocations {
        let cached = read_cache(&file, &pinned, &issuer_id);
        let unreadable = cached.is_none() && file.symlink_metadata().is_ok();
        let file_seen = modified(&file);
        let (list, verified_at) = match cached {
            Some((list, at)) => (Some(list), at.max(enrolled_at)),
            None => (None, enrolled_at),
        };
        Revocations {
            file,
            pinned,
            issuer_id,
            source,
            state: Mutex::new(State {
                list,
                verified_at,
                last_attempt: 0,
                online: false,
                file_seen,
                unreadable,
            }),
        }
    }

    /// Accepts a list the operator supplied (or the online source sent): verified, not older than the one held, and
    /// written to the cache. `now` becomes the time the broker last knew the list to be current.
    pub fn apply(&self, text: &str, now: u64) -> Result<u64, String> {
        let mut state = lock(&self.state);
        self.accept(&mut state, text, now)
    }

    fn accept(&self, state: &mut State, text: &str, now: u64) -> Result<u64, String> {
        let signed = Signed::parse(text).map_err(str::to_string)?;
        let list = List::open(&signed, &self.pinned, &self.issuer_id).map_err(str::to_string)?;
        if state.list.as_ref().is_some_and(|held| list.seq < held.seq) {
            return Err("the revocation list is older than the one this machine holds".to_string());
        }
        let seq = list.seq;
        let cache = json!({ "verified_at": now, "document": signed });
        write_private(&self.file, cache.to_string().as_bytes())?;
        state.list = Some(list);
        state.verified_at = now;
        state.file_seen = modified(&self.file);
        Ok(seq)
    }

    /// Whether credential `id` is revoked, and how fresh that knowledge is. Called on every agent call.
    pub fn standing(&self, id: &str, grace_secs: u64, now: u64) -> (bool, Check) {
        let mut state = lock(&self.state);
        // A list applied from the command line, by another process.
        let on_disk = modified(&self.file);
        if state.unreadable || on_disk != state.file_seen {
            let read = read_cache(&self.file, &self.pinned, &self.issuer_id);
            state.unreadable = read.is_none() && self.file.symlink_metadata().is_ok();
            if let Some((list, at)) = read {
                let newer = state.list.as_ref().is_none_or(|held| list.seq >= held.seq);
                if newer {
                    state.list = Some(list);
                    state.verified_at = state.verified_at.max(at);
                }
            }
            // While it cannot be read it is looked at again on every call.
            state.file_seen = on_disk;
        }
        let check = match &self.source {
            None => Check::NotConfigured,
            Some(source) => {
                let due = state.last_attempt == 0
                    || now.saturating_sub(state.last_attempt) >= MIN_REFETCH_SECS;
                if due {
                    state.last_attempt = now;
                    state.online = match source.fetch(MAX_LIST_BYTES) {
                        Ok(text) => self.accept(&mut state, &text, now).is_ok(),
                        Err(_) => false,
                    };
                }
                if state.online {
                    Check::Online
                } else {
                    Check::Cached {
                        verified_at: state.verified_at,
                        grace_secs,
                    }
                }
            }
        };
        let revoked = state.list.as_ref().is_some_and(|list| list.is_revoked(id));
        // What the file says is unknown: nothing is handed out, and nothing is erased on a guess.
        if state.unreadable && !revoked {
            return (
                false,
                Check::Cached {
                    verified_at: 0,
                    grace_secs: 0,
                },
            );
        }
        (revoked, check)
    }

    /// The sequence number of the list held, if any.
    pub fn held_seq(&self) -> Option<u64> {
        lock(&self.state).list.as_ref().map(|list| list.seq)
    }
}
