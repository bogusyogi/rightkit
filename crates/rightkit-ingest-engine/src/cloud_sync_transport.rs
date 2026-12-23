//! `cloud_sync_transport` (#27) — the transport seam between the engine-hosted
//! sync worker and the CloudKit calls that must run in the app process.
//!
//! The worker is a synchronous `rightkit-sync` pass that needs a [`Backend`]
//! and an [`AuthProvider`]. CloudKit needs the signed app (entitlements, the
//! user's iCloud account), so the shell keeps `cloudkit.rs` and serves the
//! engine's calls over the existing engine IPC, which only the shell
//! initiates:
//!
//! * the engine side ([`IpcBackend`], [`IpcAuth`]) turns each backend or auth
//!   call into a [`CloudTransportCall`] waiting in the [`TransportMailbox`];
//! * the shell long-polls `CloudSyncTransportPoll`, makes the CloudKit call, and
//!   answers with `CloudSyncTransportReply`;
//! * the worker thread blocks until the answer arrives (bounded by a timeout,
//!   after which the pass fails transiently and the engine's own backoff takes
//!   over).
//!
//! Records and errors cross as JSON-friendly protocol types; `Bytes` assets ride
//! as base64 (`rightkit_sync::wire::WireRecord`). Every engine IPC frame is capped, so large
//! batches and pages are split: this side saves in size-bounded chunks and
//! reassembles change pages the shell relays in parts.
//!
//! The auth generation rides on every reply, so `generation()` costs no round
//! trip; the account scope is refreshed by each `availability()`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rightkit_ingest_protocol::{
    CloudTransportCall, CloudTransportEnvelope, CloudTransportOk, CloudTransportReply,
};
use rightkit_sync::wire::{WireError, WireRecord};
use rightkit_sync::{
    AuthProvider, Backend, ChangePage, RawRecord, RecordOutcome, SavePolicy, SyncError, SyncResult,
};

use crate::cloud_sync_runtime::Transport;

/// How long the worker waits for the shell to answer one call.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the worker waits for the shell to release the transport.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// Soft cap on the JSON of one `SaveRecords` call, well under the 16 MiB engine
/// frame cap so a batch of long transcripts still fits. A single record larger
/// than this goes alone.
pub const SAVE_CHUNK_BYTES: usize = 4 * 1024 * 1024;
/// Longest a single poll may hold, whatever the shell asks for. Kept under the
/// shell's RPC timeout so a poll never looks like a wedged engine.
pub const MAX_POLL_WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct MailboxState {
    /// Calls the shell has not picked up yet.
    queue: VecDeque<CloudTransportEnvelope>,
    /// Calls awaiting an answer, picked up or not.
    waiting: HashMap<u64, mpsc::Sender<CloudTransportReply>>,
}

/// Calls waiting for the shell, and the answers coming back.
#[derive(Default)]
pub struct TransportMailbox {
    state: Mutex<MailboxState>,
    wake: Condvar,
    next_id: AtomicU64,
}

impl TransportMailbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// Post `call` and wait up to `timeout` for the shell's answer. A call that
    /// times out is withdrawn, so a shell that comes back later cannot pick up
    /// (or answer) a call the worker already gave up on.
    pub fn call(
        &self,
        call: CloudTransportCall,
        timeout: Duration,
    ) -> SyncResult<CloudTransportReply> {
        let call_id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = mpsc::channel();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.waiting.insert(call_id, tx);
            state
                .queue
                .push_back(CloudTransportEnvelope { call_id, call });
        }
        self.wake.notify_all();
        match rx.recv_timeout(timeout) {
            Ok(reply) => Ok(reply),
            Err(_) => {
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                state.waiting.remove(&call_id);
                state.queue.retain(|envelope| envelope.call_id != call_id);
                Err(SyncError::Transient(
                    "iCloud did not answer in time; will retry".to_string(),
                ))
            }
        }
    }

    /// Hand the shell the oldest waiting call, holding up to `wait` for one.
    pub fn poll(&self, wait: Duration) -> Option<CloudTransportEnvelope> {
        let deadline = Instant::now() + wait.min(MAX_POLL_WAIT);
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(envelope) = state.queue.pop_front() {
                return Some(envelope);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            state = self
                .wake
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Deliver the shell's answer to the worker blocked on `call_id`.
    pub fn reply(&self, call_id: u64, reply: CloudTransportReply) -> Result<(), String> {
        let tx = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .waiting
            .remove(&call_id);
        match tx {
            Some(tx) => {
                let _ = tx.send(reply);
                Ok(())
            }
            None => Err(format!(
                "transport call {call_id} is unknown or already timed out"
            )),
        }
    }
}

/// The process-wide mailbox the engine's request handlers and the sync service
/// share.
pub fn shared_mailbox() -> &'static Arc<TransportMailbox> {
    static MAILBOX: OnceLock<Arc<TransportMailbox>> = OnceLock::new();
    MAILBOX.get_or_init(|| Arc::new(TransportMailbox::new()))
}

fn record_from_wire(value: serde_json::Value) -> SyncResult<RawRecord> {
    let malformed = |e: String| {
        SyncError::Transient(format!("malformed record from the iCloud transport: {e}"))
    };
    serde_json::from_value::<WireRecord>(value)
        .map_err(|e| malformed(e.to_string()))?
        .into_raw()
        .map_err(malformed)
}

fn record_to_wire(record: &RawRecord) -> SyncResult<serde_json::Value> {
    serde_json::to_value(WireRecord::from(record))
        .map_err(|e| SyncError::Persistence(format!("record could not be encoded: {e}")))
}

/// Group `records` (already wire JSON) into runs whose JSON stays within
/// `budget` bytes, keeping order. Every group holds at least one record.
fn chunk_by_size(records: Vec<serde_json::Value>, budget: usize) -> Vec<Vec<serde_json::Value>> {
    let mut chunks: Vec<Vec<serde_json::Value>> = Vec::new();
    let mut size = 0usize;
    for record in records {
        let len = record.to_string().len();
        match chunks.last_mut() {
            Some(chunk) if size + len <= budget => {
                chunk.push(record);
                size += len;
            }
            _ => {
                chunks.push(vec![record]);
                size = len;
            }
        }
    }
    chunks
}

fn unexpected(call: &str) -> SyncError {
    SyncError::Transient(format!(
        "unexpected reply to {call} from the iCloud transport"
    ))
}

/// State both halves of the transport share: the mailbox plus what replies
/// have told us about the account.
struct Link {
    mailbox: Arc<TransportMailbox>,
    generation: AtomicU64,
    scope: Mutex<Option<String>>,
}

impl Link {
    fn call_within(
        &self,
        call: CloudTransportCall,
        timeout: Duration,
    ) -> SyncResult<CloudTransportOk> {
        let reply = self.mailbox.call(call, timeout)?;
        self.generation.store(reply.generation, Ordering::SeqCst);
        reply.result.map_err(WireError::into_sync_error)
    }

    fn call(&self, call: CloudTransportCall) -> SyncResult<CloudTransportOk> {
        self.call_within(call, CALL_TIMEOUT)
    }
}

/// The zone, served by the shell's CloudKit helper.
pub struct IpcBackend {
    link: Arc<Link>,
}

impl Backend for IpcBackend {
    fn prepare(&self) -> SyncResult<()> {
        match self.link.call(CloudTransportCall::Prepare)? {
            CloudTransportOk::Done => Ok(()),
            _ => Err(unexpected("prepare")),
        }
    }

    fn fetch_changes(&self, since: Option<&[u8]>) -> SyncResult<ChangePage> {
        let call = CloudTransportCall::FetchChanges {
            since: since.map(<[u8]>::to_vec),
        };
        let mut records = Vec::new();
        let mut reply = self.link.call(call)?;
        loop {
            let CloudTransportOk::Page { page } = reply else {
                return Err(unexpected("fetch_changes"));
            };
            for record in page.records {
                records.push(record_from_wire(record)?);
            }
            if !page.partial {
                return Ok(ChangePage {
                    records,
                    deleted_record_names: page.deleted_record_names,
                    new_token: page.new_token,
                    more_coming: page.more_coming,
                });
            }
            // The shell split an oversized page: the rest follows.
            reply = self.link.call(CloudTransportCall::FetchPageMore)?;
        }
    }

    fn fetch_record(&self, record_name: &str) -> SyncResult<Option<RawRecord>> {
        let call = CloudTransportCall::FetchRecord {
            record_name: record_name.to_string(),
        };
        match self.link.call(call)? {
            CloudTransportOk::Record { record } => record.map(record_from_wire).transpose(),
            _ => Err(unexpected("fetch_record")),
        }
    }

    fn save_records(
        &self,
        records: &[RawRecord],
        policy: SavePolicy,
    ) -> SyncResult<Vec<RecordOutcome>> {
        let wire = records
            .iter()
            .map(record_to_wire)
            .collect::<SyncResult<Vec<_>>>()?;
        let mut outcomes = Vec::with_capacity(records.len());
        let mut failure: Option<SyncError> = None;
        for chunk in chunk_by_size(wire, SAVE_CHUNK_BYTES) {
            if let Some(error) = &failure {
                // An earlier chunk's records are already saved: report each
                // later record as failed instead of discarding the whole batch.
                outcomes.extend(chunk.iter().map(|record| failed_outcome(record, error)));
                continue;
            }
            let names: Vec<serde_json::Value> =
                chunk.iter().map(|record| record["name"].clone()).collect();
            let call = CloudTransportCall::SaveRecords {
                records: chunk,
                overwrite: policy == SavePolicy::Overwrite,
            };
            match self.link.call(call) {
                Ok(CloudTransportOk::Saved { outcomes: saved }) => {
                    for outcome in saved {
                        outcomes.push(RecordOutcome {
                            record_name: outcome.record_name,
                            result: match outcome.error {
                                None => Ok(()),
                                Some(error) => Err(error.into_sync_error()),
                            },
                            server_record: outcome
                                .server_record
                                .map(record_from_wire)
                                .transpose()?,
                        });
                    }
                }
                Ok(_) => return Err(unexpected("save_records")),
                // Nothing was saved yet: the whole call failed.
                Err(error) if outcomes.is_empty() => return Err(error),
                Err(error) => {
                    outcomes.extend(names.iter().map(|name| RecordOutcome {
                        record_name: name.as_str().unwrap_or_default().to_string(),
                        result: Err(error.clone()),
                        server_record: None,
                    }));
                    failure = Some(error);
                }
            }
        }
        Ok(outcomes)
    }
}

fn failed_outcome(record: &serde_json::Value, error: &SyncError) -> RecordOutcome {
    RecordOutcome {
        record_name: record["name"].as_str().unwrap_or_default().to_string(),
        result: Err(error.clone()),
        server_record: None,
    }
}

/// The account, as the shell's CloudKit helper reports it.
pub struct IpcAuth {
    link: Arc<Link>,
}

impl AuthProvider for IpcAuth {
    fn availability(&self) -> SyncResult<()> {
        match self.link.call(CloudTransportCall::Availability)? {
            CloudTransportOk::Available { account_scope } => {
                *self.link.scope.lock().unwrap_or_else(|p| p.into_inner()) = account_scope;
                Ok(())
            }
            _ => Err(unexpected("availability")),
        }
    }

    fn generation(&self) -> u64 {
        self.link.generation.load(Ordering::SeqCst)
    }

    fn account_scope(&self) -> Option<String> {
        self.link
            .scope
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

/// A [`Transport`] whose zone and account live in the shell's app process.
/// Stopping it asks the shell to release CloudKit (kill the helper); a shell
/// that does not answer within [`STOP_TIMEOUT`] is left alone.
pub fn ipc_transport(mailbox: Arc<TransportMailbox>) -> Transport {
    let link = Arc::new(Link {
        mailbox,
        generation: AtomicU64::new(0),
        scope: Mutex::new(None),
    });
    let stopper = link.clone();
    Transport::new(
        Arc::new(IpcBackend { link: link.clone() }),
        Arc::new(IpcAuth { link }),
        Arc::new(move || {
            let _ = stopper.call_within(CloudTransportCall::Stop, STOP_TIMEOUT);
        }),
    )
}
