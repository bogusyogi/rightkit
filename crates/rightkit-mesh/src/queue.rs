//! The host side of the offline mailbox: queue an item for one device, collect what waits for this
//! one, and answer each with a receipt.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_fs::digest::{hex, unhex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Inbound, KeyStore, Mailbox, MeshError, PeerInfo, PeerTrust, SyncMesh};

const DEPOSIT_WAIT: Duration = Duration::from_secs(15);
const PULL_WAIT: Duration = Duration::from_secs(60);
const EXCHANGE_WAIT: Duration = Duration::from_secs(12);
const EXCHANGE_LIVE_GAP: Duration = Duration::from_secs(60);
const EXCHANGE_GAP: Duration = Duration::from_secs(10 * 60);
const LATER_GAP: Duration = Duration::from_secs(10 * 60);
const SEEN_MAX: usize = 4096;

/// What became of a collected item.
pub enum Taken {
    Done,
    /// Done, and the sender is owed this verdict.
    Answer(u8),
    /// Leave it in the mailbox and try again later.
    Later,
}

#[derive(Clone, Copy)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

/// Reads one item's bytes and returns its kind (for the log) and what became of it.
pub type Handle<'a> = dyn Fn(&PeerInfo, &[u8]) -> (&'static str, Taken) + 'a;

/// What only the host knows.
#[derive(Clone, Copy)]
pub struct QueueHost {
    /// Whether this peer may be sent to and is offered pair keys.
    pub eligible: fn(&PeerInfo) -> bool,
    /// The kind and bytes of a receipt for `(seq, verdict)`.
    pub receipt: fn(u64, u8) -> (&'static str, Vec<u8>),
    pub error_code: fn(&MeshError) -> &'static str,
    pub log: fn(LogLevel, &'static str, Value),
    /// How long the mailbox keeps an item; an older receipt is no longer owed.
    pub kept_ms: u64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn key32(text: &str) -> Option<[u8; 32]> {
    unhex(text)?.try_into().ok()
}

#[derive(Default, Serialize, Deserialize)]
struct Seen {
    floor: u64,
    items: BTreeSet<u64>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Owed {
    to: String,
    seq: u64,
    verdict: u8,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    sent: BTreeMap<String, u64>,
    seen: BTreeMap<String, Seen>,
    owed: Vec<Owed>,
}

/// The queue over the mailbox: per-device sequence numbers, what was already taken, the receipts
/// still owed, and pair-key exchange. Who is trusted and who may be sent to are the host's.
pub struct MailQueue {
    mesh: Arc<SyncMesh>,
    trust: Arc<dyn PeerTrust>,
    keys: Arc<dyn KeyStore>,
    host: QueueHost,
    path: PathBuf,
    state: Mutex<State>,
    later: Mutex<HashMap<[u8; 16], Instant>>,
    tried: Mutex<HashMap<[u8; 32], Instant>>,
    allowed: Mutex<Option<BTreeSet<[u8; 32]>>>,
    trouble: Mutex<Option<&'static str>>,
}

impl MailQueue {
    /// `path` is the queue's state file.
    pub fn new(
        mesh: Arc<SyncMesh>,
        trust: Arc<dyn PeerTrust>,
        keys: Arc<dyn KeyStore>,
        path: PathBuf,
        host: QueueHost,
    ) -> MailQueue {
        let state = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| e.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(error) => Err(error.to_string()),
        };
        let state = state.unwrap_or_else(|error| {
            (host.log)(
                LogLevel::Error,
                "device.mailbox.state_unreadable",
                json!({ "error": error }),
            );
            State::default()
        });
        MailQueue {
            mesh,
            trust,
            keys,
            host,
            path,
            state: Mutex::new(state),
            later: Mutex::new(HashMap::new()),
            tried: Mutex::new(HashMap::new()),
            allowed: Mutex::new(None),
            trouble: Mutex::new(None),
        }
    }

    /// Whether this mesh has a mailbox configured.
    pub fn ready(&self) -> bool {
        self.mailbox().is_ok()
    }

    /// Drops a peer's pair keys, so the next round exchanges them afresh.
    pub fn forget(&self, peer: &[u8; 32]) {
        lock(&self.tried).remove(peer);
        if let Err(error) = self.keys.forget(peer) {
            (self.host.log)(
                LogLevel::Warn,
                "device.mailbox.keys_kept",
                json!({ "reason": (self.host.error_code)(&error) }),
            );
        }
    }

    fn mailbox(&self) -> Result<&Mailbox, MeshError> {
        self.mesh.mesh().mailbox().ok_or(MeshError::Disabled)
    }

    fn wait<T>(
        &self,
        limit: Duration,
        future: impl std::future::Future<Output = Result<T, MeshError>>,
    ) -> Result<T, MeshError> {
        self.mesh
            .block_on(async { tokio::time::timeout(limit, future).await })
            .unwrap_or_else(|_| Err(MeshError::Connect("no answer in time".to_string())))
    }

    fn save(&self, state: &State) -> Result<(), MeshError> {
        let raw = serde_json::to_vec(state).map_err(|e| MeshError::Store(e.to_string()))?;
        rightkit_fs::atomic_write_private(&self.path, &raw)
            .map_err(|e| MeshError::Store(e.to_string()))
    }

    fn next_seq(&self, to: &[u8; 32]) -> Result<u64, MeshError> {
        let mut state = lock(&self.state);
        let last = state.sent.entry(hex(to)).or_default();
        *last = last.saturating_add(1).max(now_ms());
        let seq = *last;
        self.save(&state)?;
        Ok(seq)
    }

    fn prepare(&self, to: &[u8; 32]) -> Result<(&Mailbox, u64), MeshError> {
        if !self
            .trust
            .peer(to)?
            .is_some_and(|peer| (self.host.eligible)(&peer))
        {
            return Err(MeshError::NotPaired);
        }
        Ok((self.mailbox()?, self.next_seq(to)?))
    }

    pub fn deposit(&self, to: &[u8; 32], kind: &str, body: &[u8]) -> Result<u64, MeshError> {
        self.deposit_unless(to, kind, body, || false)?
            .ok_or(MeshError::Cancelled)
    }

    pub fn deposit_unless(
        &self,
        to: &[u8; 32],
        kind: &str,
        body: &[u8],
        done: impl FnOnce() -> bool,
    ) -> Result<Option<u64>, MeshError> {
        let sent = match self.prepare(to) {
            Ok((mailbox, seq)) => {
                let mut sending = std::pin::pin!(mailbox.deposit(to, seq, body));
                let sealed = self.mesh.block_on(async {
                    tokio::time::timeout(Duration::ZERO, sending.as_mut()).await
                });
                if done() {
                    return Ok(None);
                }
                match sealed {
                    Ok(sent) => sent,
                    Err(_) => self.wait(DEPOSIT_WAIT, sending.as_mut()),
                }
                .map(|_| seq)
            }
            Err(error) => {
                if done() {
                    return Ok(None);
                }
                Err(error)
            }
        };
        let peer = hex(&to[..4]);
        match &sent {
            Ok(_) => (self.host.log)(
                LogLevel::Info,
                "device.mailbox.queued",
                json!({ "peer": peer, "kind": kind }),
            ),
            Err(error) => (self.host.log)(
                LogLevel::Warn,
                "device.mailbox.not_queued",
                json!({ "peer": peer, "kind": kind, "reason": (self.host.error_code)(error) }),
            ),
        }
        sent.map(Some)
    }

    pub fn woke(&self) {
        lock(&self.later).clear();
        lock(&self.tried).clear();
    }

    /// Collects what waits, pays owed receipts and exchanges missing keys with the paired devices.
    /// `handle` returns the item's kind and what became of it. When the paired devices cannot be read
    /// the round does nothing and is `false`.
    pub fn round(&self, handle: &Handle<'_>) -> bool {
        let members = match self.trust.members() {
            Ok(members) => members,
            Err(error) => {
                self.note(Some(&error));
                return false;
            }
        };
        let went = self
            .allow(&members)
            .and_then(|()| self.collect(handle))
            .and_then(|()| self.answer_owed());
        self.note(went.as_ref().err());
        self.exchange(&members);
        went.is_ok()
    }

    fn note(&self, error: Option<&MeshError>) {
        let reason = error.map(self.host.error_code);
        let before = std::mem::replace(&mut *lock(&self.trouble), reason);
        match (reason, before) {
            (Some(reason), before) if before != Some(reason) => {
                (self.host.log)(
                    LogLevel::Warn,
                    "device.mailbox.unreachable",
                    json!({ "reason": reason }),
                );
            }
            (None, Some(_)) => (self.host.log)(LogLevel::Info, "device.mailbox.reached", json!({})),
            _ => {}
        }
    }

    fn allow(&self, members: &[PeerInfo]) -> Result<(), MeshError> {
        let wanted: BTreeSet<[u8; 32]> = members.iter().map(|m| m.endpoint).collect();
        if lock(&self.allowed).as_ref() == Some(&wanted) {
            return Ok(());
        }
        self.wait(DEPOSIT_WAIT, self.mailbox()?.sync_allow())?;
        *lock(&self.allowed) = Some(wanted);
        Ok(())
    }

    fn exchange(&self, members: &[PeerInfo]) {
        for peer in members
            .iter()
            .filter(|m| (self.host.eligible)(m) && self.keys.keys(&m.endpoint).is_empty())
        {
            let live = self
                .mesh
                .peer_path(&peer.endpoint)
                .is_some_and(|path| path.live);
            let gap = if live {
                EXCHANGE_LIVE_GAP
            } else {
                EXCHANGE_GAP
            };
            {
                let mut tried = lock(&self.tried);
                if tried
                    .get(&peer.endpoint)
                    .is_some_and(|at| at.elapsed() < gap)
                {
                    continue;
                }
                tried.insert(peer.endpoint, Instant::now());
            }
            let done = self.wait(
                EXCHANGE_WAIT,
                self.mesh.mesh().exchange_keys(&peer.endpoint),
            );
            match done {
                Ok(keys) => (self.host.log)(
                    LogLevel::Info,
                    "device.mailbox.keys_exchanged",
                    json!({ "device": peer.device_id, "epoch": keys.epoch }),
                ),
                Err(error) => (self.host.log)(
                    LogLevel::Info,
                    "device.mailbox.keys_pending",
                    json!({ "device": peer.device_id, "reason": (self.host.error_code)(&error) }),
                ),
            }
        }
    }

    fn is_seen(&self, item: &Inbound) -> bool {
        lock(&self.state)
            .seen
            .get(&hex(&item.from.endpoint))
            .is_some_and(|seen| item.seq <= seen.floor || seen.items.contains(&item.seq))
    }

    fn put_off(&self, item: &Inbound) -> bool {
        lock(&self.later)
            .get(&item.record_id)
            .is_some_and(|at| at.elapsed() < LATER_GAP)
    }

    fn collect(&self, handle: &Handle<'_>) -> Result<(), MeshError> {
        let mailbox = self.mailbox()?;
        let mut found: Vec<Inbound> = Vec::new();
        let pulled = self.wait(
            PULL_WAIT,
            mailbox.pull(|item| {
                if self.is_seen(&item) {
                    return Ok(());
                }
                if !self.put_off(&item) {
                    found.push(item);
                }
                Err(MeshError::Cancelled)
            }),
        );
        let mut settled = false;
        for item in found {
            settled |= self.take(item, handle)?;
        }
        let report = pulled?;
        if report.dropped > 0 {
            (self.host.log)(
                LogLevel::Warn,
                "device.mailbox.dropped",
                json!({ "items": report.dropped }),
            );
        }
        if settled {
            self.wait(
                PULL_WAIT,
                mailbox.pull(|item| {
                    if self.is_seen(&item) {
                        Ok(())
                    } else {
                        Err(MeshError::Cancelled)
                    }
                }),
            )?;
        }
        Ok(())
    }

    /// Whether the item is finished and may leave the mailbox.
    fn take(&self, item: Inbound, handle: &Handle<'_>) -> Result<bool, MeshError> {
        let from = &item.from;
        if self.trust.peer(&from.endpoint)?.is_none() {
            return self.trust.is_revoked(&from.endpoint);
        }
        let (kind, taken) = handle(from, &item.plaintext);
        let answer = match taken {
            Taken::Done => None,
            Taken::Answer(verdict) => Some(verdict),
            Taken::Later => {
                let mut later = lock(&self.later);
                later.retain(|_, at| at.elapsed() < LATER_GAP);
                later.insert(item.record_id, Instant::now());
                return Ok(false);
            }
        };
        (self.host.log)(
            LogLevel::Info,
            "device.mailbox.collected",
            json!({ "device": from.device_id, "kind": kind, "verdict": answer }),
        );
        let key = hex(&from.endpoint);
        let mut state = lock(&self.state);
        let seen = state.seen.entry(key.clone()).or_default();
        seen.items.insert(item.seq);
        while seen.items.len() > SEEN_MAX {
            if let Some(oldest) = seen.items.pop_first() {
                seen.floor = seen.floor.max(oldest);
            }
        }
        if let Some(verdict) = answer {
            state.owed.push(Owed {
                to: key,
                seq: item.seq,
                verdict,
            });
        }
        if let Err(error) = self.save(&state) {
            (self.host.log)(
                LogLevel::Error,
                "device.mailbox.state_not_saved",
                json!({ "reason": (self.host.error_code)(&error) }),
            );
        }
        Ok(true)
    }

    fn answer_owed(&self) -> Result<(), MeshError> {
        let owed = lock(&self.state).owed.clone();
        for answer in owed {
            let late = answer.seq.saturating_add(self.host.kept_ms) < now_ms();
            if let Some(to) = key32(&answer.to).filter(|_| !late) {
                let (kind, body) = (self.host.receipt)(answer.seq, answer.verdict);
                match self.deposit(&to, kind, &body) {
                    Ok(_) | Err(MeshError::NotPaired | MeshError::NoKeys) => {}
                    // The registry or the queue's own state cannot be read or written now.
                    Err(error @ MeshError::Store(_)) => return Err(error),
                    Err(_) => continue,
                }
            }
            let mut state = lock(&self.state);
            state.owed.retain(|o| *o != answer);
            self.save(&state)?;
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "devicelink"))]
mod tests {
    use super::*;
    use crate::registry_trust::RegistryTrust;
    use crate::registry_trust::faults::{FAULTS, PAIRED, REVOKED, UNKNOWN, damage, registry};
    use crate::{MemoryKeyStore, MeshInit, MeshSettings, PairKeys};

    fn queue(registry: &std::path::Path) -> MailQueue {
        let trust = Arc::new(RegistryTrust::new(registry.to_path_buf()));
        let keys = Arc::new(MemoryKeyStore::new());
        // Held keys, so no round dials for them.
        keys.save(PairKeys {
            peer: PAIRED,
            epoch: 1,
            send: [8; 32],
            recv: [7; 32],
        })
        .unwrap();
        let mesh = SyncMesh::start(MeshInit {
            seed: [9; 32],
            settings: MeshSettings::for_device_link(None, false, false),
            trust: trust.clone(),
            keys: keys.clone(),
            budget_path: registry.with_file_name("budget.json"),
            records: None,
            bulk: None,
            services: Vec::new(),
            open_alpns: Vec::new(),
            guest_alpns: Vec::new(),
        })
        .unwrap();
        let host = QueueHost {
            eligible: |_| true,
            receipt: |_, verdict| ("receipt", vec![verdict]),
            error_code: |error| match error {
                MeshError::Store(_) => "store",
                MeshError::Disabled => "disabled",
                _ => "other",
            },
            log: |_, _, _| {},
            kept_ms: 60 * 60 * 1000,
        };
        let state = registry.with_file_name("queue.json");
        MailQueue::new(Arc::new(mesh), trust, keys, state, host)
    }

    fn inbound(endpoint: [u8; 32]) -> Inbound {
        Inbound {
            from: PeerInfo {
                endpoint,
                device_id: "dev".to_string(),
                platform: "linux".to_string(),
                display_name: None,
                guest: false,
            },
            record_id: [1; 16],
            seq: 1,
            plaintext: b"hello".to_vec(),
        }
    }

    fn owe(queue: &MailQueue, to: [u8; 32]) {
        lock(&queue.state).owed.push(Owed {
            to: hex(&to),
            seq: now_ms(),
            verdict: 1,
        });
    }

    #[test]
    fn an_unreadable_registry_ends_the_round_before_the_allow_list() {
        for fault in FAULTS {
            let path = registry();
            let queue = queue(&path);
            assert!(!queue.round(&|_, _| panic!("collected")));
            assert_eq!(*lock(&queue.trouble), Some("disabled"), "{fault}");
            damage(&path, fault);
            assert!(!queue.round(&|_, _| panic!("collected")), "{fault}");
            assert_eq!(*lock(&queue.trouble), Some("store"), "{fault}");
        }
    }

    #[test]
    fn a_dial_under_an_unreadable_registry_is_a_store_error_not_an_unpaired_device() {
        for fault in FAULTS {
            let path = registry();
            let queue = queue(&path);
            let dial = |peer: [u8; 32]| {
                let mesh = queue.mesh.mesh();
                queue.mesh.block_on(async {
                    (
                        mesh.connect(&peer, crate::sync::ALPN_SYNC).await,
                        mesh.connect_shared(&peer, crate::sync::ALPN_SYNC, false)
                            .await,
                    )
                })
            };
            let (alone, shared) = dial(UNKNOWN);
            assert!(matches!(alone, Err(MeshError::NotPaired)), "{fault}");
            assert!(matches!(shared, Err(MeshError::NotPaired)), "{fault}");
            damage(&path, fault);
            let (alone, shared) = dial(PAIRED);
            assert!(matches!(alone, Err(MeshError::Store(_))), "{fault}");
            assert!(matches!(shared, Err(MeshError::Store(_))), "{fault}");
        }
    }

    #[test]
    fn an_unreadable_registry_finishes_no_item() {
        for fault in FAULTS {
            let path = registry();
            let queue = queue(&path);
            damage(&path, fault);
            let taken = queue.take(inbound(PAIRED), &|_, _| panic!("handed over"));
            assert!(matches!(taken, Err(MeshError::Store(_))), "{fault}");
            assert!(lock(&queue.state).seen.is_empty(), "{fault}");
        }
    }

    #[test]
    fn a_revoked_senders_item_is_finished_and_an_unknown_ones_is_left() {
        let queue = queue(&registry());
        let never: &Handle<'_> = &|_, _| panic!("handed over");
        assert!(queue.take(inbound(REVOKED), never).unwrap());
        assert!(!queue.take(inbound(UNKNOWN), never).unwrap());
        assert!(
            queue
                .take(inbound(PAIRED), &|_, _| ("small", Taken::Answer(1)))
                .unwrap()
        );
        assert_eq!(lock(&queue.state).owed.len(), 1);
    }

    #[test]
    fn an_owed_receipt_stays_owed_while_the_registry_is_unreadable() {
        for fault in FAULTS {
            let path = registry();
            let queue = queue(&path);
            owe(&queue, PAIRED);
            damage(&path, fault);
            assert!(
                matches!(queue.answer_owed(), Err(MeshError::Store(_))),
                "{fault}"
            );
            assert_eq!(lock(&queue.state).owed.len(), 1, "{fault}");
        }
    }

    #[test]
    fn a_receipt_to_a_device_that_is_no_longer_paired_is_not_owed() {
        let queue = queue(&registry());
        owe(&queue, REVOKED);
        queue.answer_owed().unwrap();
        assert!(lock(&queue.state).owed.is_empty());
    }
}
