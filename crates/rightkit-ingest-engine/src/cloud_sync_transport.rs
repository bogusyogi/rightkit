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

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_ingest_protocol::{CloudChangePage, CloudRecordOutcome};
    use rightkit_sync::FieldValue;
    use std::sync::atomic::AtomicBool;

    /// A stand-in for the shell's pump: answers every polled call with `answer`.
    struct Pump {
        stop: Arc<AtomicBool>,
        join: Option<std::thread::JoinHandle<Vec<CloudTransportCall>>>,
    }

    impl Pump {
        fn start(
            mailbox: &Arc<TransportMailbox>,
            answer: impl Fn(&CloudTransportCall) -> CloudTransportReply + Send + 'static,
        ) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let (mailbox, flag) = (mailbox.clone(), stop.clone());
            let join = std::thread::spawn(move || {
                let mut seen = Vec::new();
                while !flag.load(Ordering::SeqCst) {
                    if let Some(envelope) = mailbox.poll(Duration::from_millis(20)) {
                        let reply = answer(&envelope.call);
                        seen.push(envelope.call);
                        mailbox.reply(envelope.call_id, reply).unwrap();
                    }
                }
                seen
            });
            Self {
                stop,
                join: Some(join),
            }
        }

        fn finish(mut self) -> Vec<CloudTransportCall> {
            self.stop.store(true, Ordering::SeqCst);
            self.join.take().unwrap().join().unwrap()
        }
    }

    fn ok(result: CloudTransportOk) -> CloudTransportReply {
        CloudTransportReply {
            generation: 0,
            result: Ok(result),
        }
    }

    fn err(error: WireError) -> CloudTransportReply {
        CloudTransportReply {
            generation: 0,
            result: Err(error),
        }
    }

    fn record(name: &str) -> RawRecord {
        let mut record = RawRecord::new("Transcript", name);
        record.set("id", FieldValue::Text(name.to_string()));
        record
    }

    #[test]
    fn every_wire_error_maps_to_its_sync_error() {
        let w = |kind: &str| WireError::new(kind, "d", None);
        assert_eq!(
            w("unavailable").into_sync_error(),
            SyncError::Unavailable("d".into())
        );
        assert_eq!(
            WireError::new("retry_after", "d", Some(3.0)).into_sync_error(),
            SyncError::RetryAfter {
                secs: 3.0,
                detail: "d".into()
            }
        );
        assert_eq!(
            w("transient").into_sync_error(),
            SyncError::Transient("d".into())
        );
        assert_eq!(
            w("token_expired").into_sync_error(),
            SyncError::TokenExpired
        );
        assert_eq!(w("zone_missing").into_sync_error(), SyncError::ZoneMissing);
        assert_eq!(w("conflict").into_sync_error(), SyncError::Conflict);
        assert_eq!(w("scope_changed").into_sync_error(), SyncError::Cancelled);
    }

    #[test]
    fn a_call_without_a_shell_times_out_and_is_withdrawn() {
        let mailbox = TransportMailbox::new();
        let result = mailbox.call(CloudTransportCall::Prepare, Duration::from_millis(40));
        assert!(matches!(result, Err(SyncError::Transient(_))));
        assert!(
            mailbox.poll(Duration::from_millis(10)).is_none(),
            "a shell arriving late must not pick up an abandoned call"
        );
    }

    #[test]
    fn a_reply_to_an_unknown_call_is_refused() {
        let mailbox = TransportMailbox::new();
        let reply = ok(CloudTransportOk::Done);
        assert!(mailbox.reply(99, reply).is_err());
    }

    #[test]
    fn calls_are_handed_out_oldest_first_with_distinct_ids() {
        // Each post is confirmed queued before the next one starts, so the order is
        // defined by the mailbox, not by thread timing.
        fn queued_len(mailbox: &TransportMailbox) -> usize {
            mailbox
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .queue
                .len()
        }
        fn wait_for_queue(mailbox: &TransportMailbox, want: usize) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while queued_len(mailbox) < want {
                assert!(Instant::now() < deadline, "queue never reached {want}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        let mailbox = Arc::new(TransportMailbox::new());
        let mut posters = Vec::new();
        for (index, name) in ["a", "b"].into_iter().enumerate() {
            let poster_mailbox = mailbox.clone();
            posters.push(std::thread::spawn(move || {
                poster_mailbox.call(
                    CloudTransportCall::FetchRecord {
                        record_name: name.into(),
                    },
                    Duration::from_secs(60),
                )
            }));
            wait_for_queue(&mailbox, index + 1);
        }
        let first = mailbox.poll(Duration::from_secs(5)).expect("first call");
        let second = mailbox.poll(Duration::from_secs(5)).expect("second call");
        assert_ne!(first.call_id, second.call_id);
        assert_eq!(
            first.call,
            CloudTransportCall::FetchRecord {
                record_name: "a".into()
            }
        );
        assert_eq!(
            second.call,
            CloudTransportCall::FetchRecord {
                record_name: "b".into()
            }
        );
        mailbox
            .reply(first.call_id, ok(CloudTransportOk::Done))
            .expect("first caller waits");
        mailbox
            .reply(second.call_id, ok(CloudTransportOk::Done))
            .expect("second caller waits");
        for poster in posters {
            assert!(poster.join().unwrap().is_ok(), "a caller was not answered");
        }
    }

    #[test]
    fn availability_carries_the_scope_and_every_reply_carries_the_generation() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |call| match call {
            CloudTransportCall::Availability => CloudTransportReply {
                generation: 7,
                result: Ok(CloudTransportOk::Available {
                    account_scope: Some("scope-a".into()),
                }),
            },
            _ => CloudTransportReply {
                generation: 8,
                result: Ok(CloudTransportOk::Done),
            },
        });
        assert_eq!(transport.auth.generation(), 0, "nothing heard yet");
        transport.auth.availability().unwrap();
        assert_eq!(transport.auth.account_scope().as_deref(), Some("scope-a"));
        assert_eq!(transport.auth.generation(), 7);
        transport.backend.prepare().unwrap();
        assert_eq!(transport.auth.generation(), 8);
        pump.finish();
    }

    #[test]
    fn availability_errors_surface_as_the_users_reason() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| {
            err(WireError::new("unavailable", "Sign in to iCloud", None))
        });
        assert_eq!(
            transport.auth.availability(),
            Err(SyncError::Unavailable("Sign in to iCloud".into()))
        );
        pump.finish();
    }

    #[test]
    fn fetch_changes_forwards_the_token_and_decodes_records() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| {
            ok(CloudTransportOk::Page {
                page: CloudChangePage {
                    records: vec![serde_json::to_value(WireRecord::from(&record("t1"))).unwrap()],
                    deleted_record_names: vec!["gone".into()],
                    new_token: Some(vec![9, 9]),
                    more_coming: true,
                    ..CloudChangePage::default()
                },
            })
        });
        let page = transport.backend.fetch_changes(Some(&[1, 2, 3])).unwrap();
        assert_eq!(page.records, vec![record("t1")]);
        assert_eq!(page.deleted_record_names, vec!["gone".to_string()]);
        assert_eq!(page.new_token, Some(vec![9, 9]));
        assert!(page.more_coming);
        let seen = pump.finish();
        assert_eq!(
            seen,
            vec![CloudTransportCall::FetchChanges {
                since: Some(vec![1, 2, 3])
            }]
        );
    }

    #[test]
    fn a_malformed_record_fails_the_call_instead_of_being_skipped() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| {
            ok(CloudTransportOk::Record {
                record: Some(serde_json::json!({"nope": 1})),
            })
        });
        assert!(matches!(
            transport.backend.fetch_record("x"),
            Err(SyncError::Transient(_))
        ));
        pump.finish();
    }

    #[test]
    fn fetch_record_none_is_a_missing_record() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| ok(CloudTransportOk::Record { record: None }));
        assert_eq!(transport.backend.fetch_record("x"), Ok(None));
        pump.finish();
    }

    #[test]
    fn save_records_maps_policy_and_per_record_outcomes() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let server = record("t1");
        let server_json = serde_json::to_value(WireRecord::from(&server)).unwrap();
        let pump = Pump::start(&mailbox, move |_| {
            ok(CloudTransportOk::Saved {
                outcomes: vec![
                    CloudRecordOutcome {
                        record_name: "t0".into(),
                        error: None,
                        server_record: None,
                    },
                    CloudRecordOutcome {
                        record_name: "t1".into(),
                        error: Some(WireError::new("conflict", "server record changed", None)),
                        server_record: Some(server_json.clone()),
                    },
                ],
            })
        });
        let outcomes = transport
            .backend
            .save_records(&[record("t0"), record("t1")], SavePolicy::IfServerUnchanged)
            .unwrap();
        assert_eq!(outcomes.len(), 2);
        assert_eq!(outcomes[0].result, Ok(()));
        assert_eq!(outcomes[1].result, Err(SyncError::Conflict));
        assert_eq!(outcomes[1].server_record, Some(server));
        let seen = pump.finish();
        match &seen[0] {
            CloudTransportCall::SaveRecords { records, overwrite } => {
                assert_eq!(records.len(), 2);
                assert!(!overwrite, "conditional saves must stay conditional");
            }
            other => panic!("unexpected call {other:?}"),
        }
    }

    #[test]
    fn overwrite_policy_is_marked_overwrite() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| {
            ok(CloudTransportOk::Saved { outcomes: vec![] })
        });
        transport
            .backend
            .save_records(&[record("t0")], SavePolicy::Overwrite)
            .unwrap();
        let seen = pump.finish();
        assert!(matches!(
            &seen[0],
            CloudTransportCall::SaveRecords {
                overwrite: true,
                ..
            }
        ));
    }

    fn big_record(name: &str, bytes: usize) -> RawRecord {
        let mut record = RawRecord::new("Transcript", name);
        record.set("textAsset", FieldValue::Bytes(vec![b'a'; bytes]));
        record
    }

    #[test]
    fn chunking_keeps_order_and_gives_an_oversized_record_its_own_chunk() {
        let json = |name: &str, filler: usize| serde_json::json!({"record_name": name, "pad": "x".repeat(filler)});
        let chunks = chunk_by_size(
            vec![
                json("a", 100),
                json("b", 100),
                json("c", 5_000),
                json("d", 100),
            ],
            1_000,
        );
        let names: Vec<Vec<String>> = chunks
            .iter()
            .map(|chunk| {
                chunk
                    .iter()
                    .map(|r| r["record_name"].as_str().unwrap().to_string())
                    .collect()
            })
            .collect();
        assert_eq!(names, vec![vec!["a", "b"], vec!["c"], vec!["d"]]);
        assert!(chunk_by_size(vec![], 10).is_empty());
    }

    #[test]
    fn a_large_batch_is_saved_in_bounded_calls_with_outcomes_in_order() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |call| match call {
            CloudTransportCall::SaveRecords { records, .. } => ok(CloudTransportOk::Saved {
                outcomes: records
                    .iter()
                    .map(|r| CloudRecordOutcome {
                        record_name: r["name"].as_str().unwrap().to_string(),
                        error: None,
                        server_record: None,
                    })
                    .collect(),
            }),
            other => panic!("unexpected call {other:?}"),
        });
        // Three records of about 2 MB each (as base64): two fit one call, the third needs another.
        let records = [
            big_record("r1", 1_500_000),
            big_record("r2", 1_500_000),
            big_record("r3", 1_500_000),
        ];
        let outcomes = transport
            .backend
            .save_records(&records, SavePolicy::Overwrite)
            .unwrap();
        assert_eq!(
            outcomes
                .iter()
                .map(|o| o.record_name.as_str())
                .collect::<Vec<_>>(),
            ["r1", "r2", "r3"]
        );
        assert!(outcomes.iter().all(|o| o.result.is_ok()));
        let seen = pump.finish();
        assert_eq!(seen.len(), 2, "split into two calls under the frame cap");
        for call in &seen {
            let CloudTransportCall::SaveRecords { records, .. } = call else {
                panic!("{call:?}")
            };
            let size: usize = records.iter().map(|r| r.to_string().len()).sum();
            assert!(size <= SAVE_CHUNK_BYTES, "chunk of {size} bytes");
            assert!(
                records
                    .iter()
                    .all(|r| r["fields"]["textAsset"]["t"] == "bytes"
                        && r["fields"]["textAsset"]["v"].is_string()),
                "assets ride as base64"
            );
        }
    }

    #[test]
    fn a_failure_after_the_first_chunk_reports_per_record_not_a_lost_batch() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let calls = Arc::new(AtomicU64::new(0));
        let counter = calls.clone();
        let pump = Pump::start(&mailbox, move |call| {
            let CloudTransportCall::SaveRecords { records, .. } = call else {
                panic!("{call:?}")
            };
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                ok(CloudTransportOk::Saved {
                    outcomes: records
                        .iter()
                        .map(|r| CloudRecordOutcome {
                            record_name: r["name"].as_str().unwrap().to_string(),
                            error: None,
                            server_record: None,
                        })
                        .collect(),
                })
            } else {
                err(WireError::new("transient", "offline", None))
            }
        });
        let records = [
            big_record("r1", 1_500_000),
            big_record("r2", 1_500_000),
            big_record("r3", 1_500_000),
        ];
        let outcomes = transport
            .backend
            .save_records(&records, SavePolicy::Overwrite)
            .unwrap();
        assert_eq!(outcomes.len(), 3);
        assert!(
            outcomes[0].result.is_ok() && outcomes[1].result.is_ok(),
            "the first chunk was saved"
        );
        assert_eq!(
            outcomes[2].result,
            Err(SyncError::Transient("offline".into()))
        );
        assert_eq!(outcomes[2].record_name, "r3");
        pump.finish();
    }

    #[test]
    fn a_failure_of_the_first_chunk_fails_the_whole_call() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| {
            err(WireError::new("transient", "offline", None))
        });
        let result = transport
            .backend
            .save_records(&[big_record("r1", 10)], SavePolicy::Overwrite);
        assert_eq!(result.err(), Some(SyncError::Transient("offline".into())));
        pump.finish();
    }

    #[test]
    fn a_page_the_shell_relays_in_parts_is_reassembled() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let part = |names: &[&str], partial: bool| {
            let mut page = CloudChangePage {
                partial,
                records: names
                    .iter()
                    .map(|n| serde_json::to_value(WireRecord::from(&record(n))).unwrap())
                    .collect(),
                ..CloudChangePage::default()
            };
            if !partial {
                page.deleted_record_names = vec!["gone".into()];
                page.new_token = Some(vec![7]);
                page.more_coming = true;
            }
            ok(CloudTransportOk::Page { page })
        };
        let pump = Pump::start(&mailbox, move |call| match call {
            CloudTransportCall::FetchChanges { .. } => part(&["a", "b"], true),
            CloudTransportCall::FetchPageMore => {
                static NEXT: AtomicU64 = AtomicU64::new(0);
                if NEXT.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
                    part(&["c"], true)
                } else {
                    part(&["d"], false)
                }
            }
            other => panic!("unexpected call {other:?}"),
        });
        let page = transport.backend.fetch_changes(None).unwrap();
        assert_eq!(
            page.records
                .iter()
                .map(|r| r.record_name.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c", "d"]
        );
        assert_eq!(page.deleted_record_names, vec!["gone".to_string()]);
        assert_eq!(page.new_token, Some(vec![7]));
        assert!(page.more_coming);
        assert_eq!(pump.finish().len(), 3);
    }

    #[test]
    fn a_base64_asset_in_a_fetched_record_is_restored_to_bytes() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| {
            let value = serde_json::to_value(WireRecord::from(&big_record("t1", 3000))).unwrap();
            assert!(value["fields"]["textAsset"]["v"].is_string());
            ok(CloudTransportOk::Record {
                record: Some(value),
            })
        });
        let fetched = transport.backend.fetch_record("t1").unwrap().unwrap();
        assert_eq!(
            fetched.get("textAsset"),
            Some(&FieldValue::Bytes(vec![b'a'; 3000]))
        );
        pump.finish();
    }

    #[test]
    fn a_wrong_reply_shape_is_a_transient_failure() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| ok(CloudTransportOk::Done));
        assert!(matches!(
            transport.backend.fetch_changes(None),
            Err(SyncError::Transient(_))
        ));
        pump.finish();
    }

    #[test]
    fn stopping_the_transport_sends_stop_to_the_shell() {
        let mailbox = Arc::new(TransportMailbox::new());
        let transport = ipc_transport(mailbox.clone());
        let pump = Pump::start(&mailbox, |_| ok(CloudTransportOk::Done));
        (transport.stop)();
        assert_eq!(pump.finish(), vec![CloudTransportCall::Stop]);
    }

    #[test]
    fn an_ipc_transport_drives_a_real_sync_engine_against_the_zone() {
        use crate::cloud_sync_runtime::SyncRuntime;
        use crate::cloud_sync_settings::SyncSettings;
        use crate::test_bridge::FakeBridge;
        use crate::test_host::install_test_host;
        use crate::test_zone::TestZone;
        use rightkit_sync::PassOutcome;

        // The shell answers every call from the zone, round-tripping records through JSON as
        // the shell does, so the whole seam (mailbox, conversions, engine) is exercised.
        install_test_host();
        let zone = TestZone::default();
        let mailbox = Arc::new(TransportMailbox::new());
        let pump_zone = zone.clone();
        let pump = Pump::start(&mailbox, move |call| match call {
            CloudTransportCall::Availability => ok(CloudTransportOk::Available {
                account_scope: None,
            }),
            CloudTransportCall::Prepare => {
                pump_zone.prepare().unwrap();
                ok(CloudTransportOk::Done)
            }
            CloudTransportCall::FetchChanges { since } => {
                let page = pump_zone.fetch_changes(since.as_deref()).unwrap();
                ok(CloudTransportOk::Page {
                    page: CloudChangePage {
                        records: page
                            .records
                            .iter()
                            .map(|r| serde_json::to_value(WireRecord::from(r)).unwrap())
                            .collect(),
                        deleted_record_names: page.deleted_record_names,
                        new_token: page.new_token,
                        more_coming: page.more_coming,
                        ..CloudChangePage::default()
                    },
                })
            }
            CloudTransportCall::FetchRecord { record_name } => ok(CloudTransportOk::Record {
                record: pump_zone
                    .fetch_record(record_name)
                    .unwrap()
                    .map(|r| serde_json::to_value(WireRecord::from(&r)).unwrap()),
            }),
            CloudTransportCall::SaveRecords { records, overwrite } => {
                let records: Vec<RawRecord> = records
                    .iter()
                    .map(|v| {
                        serde_json::from_value::<WireRecord>(v.clone())
                            .unwrap()
                            .into_raw()
                            .unwrap()
                    })
                    .collect();
                let policy = if *overwrite {
                    SavePolicy::Overwrite
                } else {
                    SavePolicy::IfServerUnchanged
                };
                let outcomes = pump_zone.save_records(&records, policy).unwrap();
                ok(CloudTransportOk::Saved {
                    outcomes: outcomes
                        .into_iter()
                        .map(|o| CloudRecordOutcome {
                            record_name: o.record_name,
                            error: o
                                .result
                                .err()
                                .map(|_| WireError::new("conflict", "server record changed", None)),
                            server_record: o
                                .server_record
                                .map(|r| serde_json::to_value(WireRecord::from(&r)).unwrap()),
                        })
                        .collect(),
                })
            }
            // Every page in this test fits one IPC frame.
            CloudTransportCall::FetchPageMore => unreachable!("no partial pages in this test"),
            CloudTransportCall::Stop => ok(CloudTransportOk::Done),
        });

        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("r1", "hello from the Mac");
        let dir = tempfile::tempdir().unwrap();
        let settings = SyncSettings {
            enabled: true,
            device_id: "mac-1".into(),
            device_name: "Test Mac".into(),
        };
        let transport = ipc_transport(mailbox.clone());
        let mut runtime =
            SyncRuntime::new(dir.path(), bridge.clone(), &transport, &settings).unwrap();
        let report = runtime.run_pass();
        assert_eq!(
            report.outcome,
            PassOutcome::Synced,
            "pass outcome through the IPC seam: {report:?}"
        );
        assert!(
            zone.record("mac-r1").is_some(),
            "the Mac row is published through the seam"
        );
        assert!(
            zone.record("device-mac-1").is_some(),
            "the device record is announced"
        );
        pump.finish();
    }
}
