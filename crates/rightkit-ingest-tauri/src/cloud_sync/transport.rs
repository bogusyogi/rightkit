//! `cloud_sync::transport` — the app-process half of the transport seam (#27).
//!
//! The sync worker runs in the engine, but CloudKit needs the signed app. The
//! engine posts each backend or auth call it needs (`CloudTransportCall`); the
//! shell's pump (`CloudSyncHandle`) fetches them over engine IPC, runs them here
//! against [`LocalTransport`] (the CloudKit helper on macOS, or an honest
//! "unavailable"), and answers with a `CloudTransportReply`.
//!
//! Records and errors cross in `rightkit_sync::wire` form: `SyncError` becomes a
//! `WireError` here and is decoded by the engine's `cloud_sync_transport`
//! (`WireError::into_sync_error`); records are `WireRecord` JSON (assets as
//! base64). Every engine IPC frame is capped, so a change page too big for one
//! frame is relayed in parts (`CloudChangePage::partial` + `FetchPageMore`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use rightkit_ingest_protocol::{
    CloudChangePage, CloudRecordOutcome, CloudTransportCall, CloudTransportOk, CloudTransportReply,
};
use rightkit_sync::wire::{WireError, WireRecord};
use rightkit_sync::{AuthProvider, Backend, RawRecord, SavePolicy, SyncError, SyncResult};

/// Soft cap on the JSON of one relayed page part, well under the 16 MiB engine
/// frame cap. A single record larger than this is a part of its own.
const PAGE_PART_BYTES: usize = 4 * 1024 * 1024;

/// The rest of a change page that did not fit one reply.
pub struct PendingPage {
    records: VecDeque<serde_json::Value>,
    deleted_record_names: Vec<String>,
    new_token: Option<Vec<u8>>,
    more_coming: bool,
}

impl PendingPage {
    /// The next part: records up to the size cap (at least one). The last part
    /// carries the deletions, the token and `more_coming`.
    fn next_part(&mut self) -> CloudChangePage {
        let mut records = Vec::new();
        let mut size = 0usize;
        while let Some(record) = self.records.front() {
            let len = record.to_string().len();
            if !records.is_empty() && size + len > PAGE_PART_BYTES {
                break;
            }
            size += len;
            records.extend(self.records.pop_front());
        }
        if self.records.is_empty() {
            CloudChangePage {
                partial: false,
                records,
                deleted_record_names: std::mem::take(&mut self.deleted_record_names),
                new_token: self.new_token.take(),
                more_coming: self.more_coming,
            }
        } else {
            CloudChangePage {
                partial: true,
                records,
                ..CloudChangePage::default()
            }
        }
    }
}

/// What this build can reach: CloudKit through a backend and an account, or
/// nothing at all with the reason the user is shown.
pub enum LocalTransport {
    Unavailable(String),
    Live {
        backend: Arc<dyn Backend>,
        auth: Arc<dyn AuthProvider>,
        /// Releases the transport (kills the helper process).
        stop: Arc<dyn Fn() + Send + Sync>,
        /// What is left of the change page being relayed in parts.
        pending: Mutex<Option<PendingPage>>,
    },
}

impl LocalTransport {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self::Unavailable(reason.into())
    }

    pub fn live(
        backend: Arc<dyn Backend>,
        auth: Arc<dyn AuthProvider>,
        stop: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self::Live {
            backend,
            auth,
            stop,
            pending: Mutex::new(None),
        }
    }

    /// Release the transport. Idempotent.
    pub fn stop(&self) {
        if let Self::Live { stop, .. } = self {
            stop();
        }
    }

    /// Make one call for the engine. Never panics and never touches the network
    /// for an unavailable transport.
    pub fn execute(&self, call: CloudTransportCall) -> CloudTransportReply {
        let (backend, auth, stop, pending) = match self {
            Self::Unavailable(reason) => {
                return CloudTransportReply {
                    generation: 0,
                    result: match call {
                        CloudTransportCall::Stop => Ok(CloudTransportOk::Done),
                        _ => Err(WireError::from_sync_error(&SyncError::Unavailable(
                            reason.clone(),
                        ))),
                    },
                };
            }
            Self::Live {
                backend,
                auth,
                stop,
                pending,
            } => (backend, auth, stop, pending),
        };
        let result = match call {
            CloudTransportCall::Availability => {
                auth.availability().map(|()| CloudTransportOk::Available {
                    account_scope: auth.account_scope(),
                })
            }
            CloudTransportCall::Prepare => backend.prepare().map(|()| CloudTransportOk::Done),
            CloudTransportCall::FetchChanges { since } => {
                backend.fetch_changes(since.as_deref()).and_then(|page| {
                    let mut rest = PendingPage {
                        records: encode_records(&page.records)?.into(),
                        deleted_record_names: page.deleted_record_names,
                        new_token: page.new_token,
                        more_coming: page.more_coming,
                    };
                    let part = rest.next_part();
                    // A new fetch always replaces a page the engine abandoned.
                    *pending.lock().unwrap_or_else(|p| p.into_inner()) =
                        part.partial.then_some(rest);
                    Ok(CloudTransportOk::Page { page: part })
                })
            }
            CloudTransportCall::FetchPageMore => {
                let mut slot = pending.lock().unwrap_or_else(|p| p.into_inner());
                match slot.as_mut() {
                    Some(rest) => {
                        let part = rest.next_part();
                        if !part.partial {
                            *slot = None;
                        }
                        Ok(CloudTransportOk::Page { page: part })
                    }
                    None => Err(SyncError::Transient(
                        "no change page is waiting to be continued".to_string(),
                    )),
                }
            }
            CloudTransportCall::FetchRecord { record_name } => {
                backend.fetch_record(&record_name).and_then(|record| {
                    Ok(CloudTransportOk::Record {
                        record: record.as_ref().map(encode_record).transpose()?,
                    })
                })
            }
            CloudTransportCall::SaveRecords { records, overwrite } => decode_records(records)
                .and_then(|records| {
                    let policy = if overwrite {
                        SavePolicy::Overwrite
                    } else {
                        SavePolicy::IfServerUnchanged
                    };
                    backend.save_records(&records, policy)
                })
                .and_then(|outcomes| {
                    let outcomes = outcomes
                        .into_iter()
                        .map(|outcome| {
                            Ok(CloudRecordOutcome {
                                record_name: outcome.record_name,
                                error: outcome
                                    .result
                                    .err()
                                    .map(|error| WireError::from_sync_error(&error)),
                                server_record: outcome
                                    .server_record
                                    .as_ref()
                                    .map(encode_record)
                                    .transpose()?,
                            })
                        })
                        .collect::<SyncResult<Vec<_>>>()?;
                    Ok(CloudTransportOk::Saved { outcomes })
                }),
            CloudTransportCall::Stop => {
                stop();
                Ok(CloudTransportOk::Done)
            }
        };
        CloudTransportReply {
            generation: auth.generation(),
            result: result.map_err(|error| WireError::from_sync_error(&error)),
        }
    }
}

fn encode_record(record: &RawRecord) -> SyncResult<serde_json::Value> {
    serde_json::to_value(WireRecord::from(record))
        .map_err(|e| SyncError::Persistence(format!("record could not be encoded: {e}")))
}

fn encode_records(records: &[RawRecord]) -> SyncResult<Vec<serde_json::Value>> {
    records.iter().map(encode_record).collect()
}

fn decode_records(values: Vec<serde_json::Value>) -> SyncResult<Vec<RawRecord>> {
    values
        .into_iter()
        .map(|value| {
            let malformed = |e: String| {
                SyncError::Persistence(format!("record from the engine is malformed: {e}"))
            };
            serde_json::from_value::<WireRecord>(value)
                .map_err(|e| malformed(e.to_string()))?
                .into_raw()
                .map_err(malformed)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_sync::{AlwaysAvailable, ChangePage, FieldValue, RecordOutcome};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// An in-memory zone stand-in for the CloudKit backend. It keeps what is saved,
    /// records the save policy of each save, and fails every call once told to.
    /// The conflict rules of a real zone belong to rightkit-sync and are not modelled here.
    #[derive(Default)]
    struct Zone {
        records: Mutex<BTreeMap<String, RawRecord>>,
        policies: Mutex<Vec<SavePolicy>>,
        failure: Mutex<Option<SyncError>>,
    }

    impl Zone {
        fn fail_with(&self, error: SyncError) {
            *self.failure.lock().unwrap() = Some(error);
        }

        fn check(&self) -> SyncResult<()> {
            match self.failure.lock().unwrap().clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }

        fn put(&self, record: RawRecord) {
            self.records
                .lock()
                .unwrap()
                .insert(record.record_name.clone(), record);
        }

        fn record(&self, name: &str) -> Option<RawRecord> {
            self.records.lock().unwrap().get(name).cloned()
        }

        fn record_count(&self) -> usize {
            self.records.lock().unwrap().len()
        }

        fn policies(&self) -> Vec<SavePolicy> {
            self.policies.lock().unwrap().clone()
        }
    }

    impl Backend for Zone {
        fn prepare(&self) -> SyncResult<()> {
            self.check()
        }

        fn fetch_changes(&self, _since: Option<&[u8]>) -> SyncResult<ChangePage> {
            self.check()?;
            Ok(ChangePage {
                records: self.records.lock().unwrap().values().cloned().collect(),
                deleted_record_names: Vec::new(),
                new_token: Some(b"token-1".to_vec()),
                more_coming: false,
            })
        }

        fn fetch_record(&self, record_name: &str) -> SyncResult<Option<RawRecord>> {
            self.check()?;
            Ok(self.record(record_name))
        }

        fn save_records(
            &self,
            records: &[RawRecord],
            policy: SavePolicy,
        ) -> SyncResult<Vec<RecordOutcome>> {
            self.check()?;
            self.policies.lock().unwrap().push(policy);
            let mut stored = self.records.lock().unwrap();
            Ok(records
                .iter()
                .map(|record| {
                    stored.insert(record.record_name.clone(), record.clone());
                    RecordOutcome {
                        record_name: record.record_name.clone(),
                        result: Ok(()),
                        server_record: None,
                    }
                })
                .collect())
        }
    }

    /// Fails availability and carries a fixed scope + generation.
    struct ScopedAuth {
        available: bool,
    }

    impl AuthProvider for ScopedAuth {
        fn availability(&self) -> SyncResult<()> {
            if self.available {
                Ok(())
            } else {
                Err(SyncError::Unavailable("Sign in to iCloud".into()))
            }
        }

        fn generation(&self) -> u64 {
            3
        }

        fn account_scope(&self) -> Option<String> {
            Some("scope-a".into())
        }
    }

    fn record(name: &str) -> RawRecord {
        let mut record = RawRecord::new("Transcript", name);
        record.set("id", FieldValue::Text(name.to_string()));
        record
    }

    fn big_record(name: &str, bytes: usize) -> RawRecord {
        let mut record = RawRecord::new("Transcript", name);
        record.set("textAsset", FieldValue::Bytes(vec![b'a'; bytes]));
        record
    }

    fn live(zone: &Arc<Zone>) -> (LocalTransport, Arc<AtomicUsize>) {
        let stops = Arc::new(AtomicUsize::new(0));
        let counter = stops.clone();
        let transport = LocalTransport::live(
            zone.clone(),
            Arc::new(AlwaysAvailable),
            Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        );
        (transport, stops)
    }

    /// The error the engine decodes for one the shell raised.
    fn engine_sees(error: SyncError) -> SyncError {
        WireError::from_sync_error(&error).into_sync_error()
    }

    fn error_of(reply: CloudTransportReply) -> SyncError {
        reply.result.expect_err("an error reply").into_sync_error()
    }

    fn page_of(call: CloudTransportCall, transport: &LocalTransport) -> CloudChangePage {
        match transport.execute(call).result {
            Ok(CloudTransportOk::Page { page }) => page,
            other => panic!("unexpected reply {other:?}"),
        }
    }

    #[test]
    fn every_sync_error_reaches_the_engine_as_the_same_class() {
        assert_eq!(
            engine_sees(SyncError::Unavailable("d".into())),
            SyncError::Unavailable("d".into())
        );
        assert_eq!(
            engine_sees(SyncError::RetryAfter {
                secs: 2.5,
                detail: "d".into()
            }),
            SyncError::RetryAfter {
                secs: 2.5,
                detail: "d".into()
            }
        );
        assert_eq!(
            engine_sees(SyncError::Transient("d".into())),
            SyncError::Transient("d".into())
        );
        assert_eq!(
            engine_sees(SyncError::TokenExpired),
            SyncError::TokenExpired
        );
        assert_eq!(engine_sees(SyncError::ZoneMissing), SyncError::ZoneMissing);
        assert_eq!(engine_sees(SyncError::Conflict), SyncError::Conflict);
        assert_eq!(engine_sees(SyncError::Cancelled), SyncError::Cancelled);
    }

    /// Adapted: the shared wire has a persistence kind now (rightkit#751), so a durable-state
    /// failure keeps its class instead of degrading to a retryable transient one.
    #[test]
    fn a_persistence_error_keeps_its_class_across_the_shared_wire() {
        assert_eq!(
            engine_sees(SyncError::Persistence("d".into())),
            SyncError::Persistence("d".into())
        );
    }

    #[test]
    fn an_unavailable_transport_refuses_every_call_but_lets_the_engine_release_it() {
        let transport = LocalTransport::unavailable("needs a CloudKit build");
        for call in [
            CloudTransportCall::Availability,
            CloudTransportCall::Prepare,
            CloudTransportCall::FetchChanges { since: None },
            CloudTransportCall::FetchRecord {
                record_name: "x".into(),
            },
            CloudTransportCall::SaveRecords {
                records: vec![],
                overwrite: true,
            },
        ] {
            assert_eq!(
                error_of(transport.execute(call)),
                SyncError::Unavailable("needs a CloudKit build".into())
            );
        }
        assert!(matches!(
            transport.execute(CloudTransportCall::Stop).result.unwrap(),
            CloudTransportOk::Done
        ));
        transport.stop();
    }

    #[test]
    fn availability_reports_the_scope_and_every_reply_the_generation() {
        let transport = LocalTransport::live(
            Arc::new(Zone::default()),
            Arc::new(ScopedAuth { available: true }),
            Arc::new(|| {}),
        );
        let reply = transport.execute(CloudTransportCall::Availability);
        assert_eq!(reply.generation, 3);
        assert!(matches!(
            reply.result.unwrap(),
            CloudTransportOk::Available { account_scope: Some(ref s) } if s == "scope-a"
        ));
        assert_eq!(transport.execute(CloudTransportCall::Prepare).generation, 3);
    }

    #[test]
    fn an_unavailable_account_is_the_users_reason() {
        let transport = LocalTransport::live(
            Arc::new(Zone::default()),
            Arc::new(ScopedAuth { available: false }),
            Arc::new(|| {}),
        );
        let reply = transport.execute(CloudTransportCall::Availability);
        assert_eq!(
            error_of(reply),
            SyncError::Unavailable("Sign in to iCloud".into())
        );
    }

    #[test]
    fn records_round_trip_through_save_fetch_and_changes() {
        let zone = Arc::new(Zone::default());
        let (transport, _) = live(&zone);
        let saved = transport.execute(CloudTransportCall::SaveRecords {
            records: vec![serde_json::to_value(WireRecord::from(&record("t1"))).unwrap()],
            overwrite: true,
        });
        match saved.result {
            Ok(CloudTransportOk::Saved { outcomes }) => {
                assert_eq!(outcomes.len(), 1);
                assert_eq!(outcomes[0].record_name, "t1");
                assert!(outcomes[0].error.is_none());
            }
            other => panic!("unexpected save reply {other:?}"),
        }
        assert!(zone.record("t1").is_some());

        match transport
            .execute(CloudTransportCall::FetchRecord {
                record_name: "t1".into(),
            })
            .result
        {
            Ok(CloudTransportOk::Record {
                record: Some(value),
            }) => {
                let fetched = serde_json::from_value::<WireRecord>(value)
                    .unwrap()
                    .into_raw()
                    .unwrap();
                assert_eq!(fetched.record_name, "t1");
            }
            other => panic!("unexpected fetch reply {other:?}"),
        }
        assert!(matches!(
            transport
                .execute(CloudTransportCall::FetchRecord {
                    record_name: "missing".into()
                })
                .result
                .unwrap(),
            CloudTransportOk::Record { record: None }
        ));

        match transport
            .execute(CloudTransportCall::FetchChanges { since: None })
            .result
        {
            Ok(CloudTransportOk::Page { page }) => {
                assert_eq!(page.records.len(), 1);
                assert!(page.new_token.is_some());
            }
            other => panic!("unexpected changes reply {other:?}"),
        }
    }

    #[test]
    fn the_save_policy_follows_the_overwrite_flag() {
        let zone = Arc::new(Zone::default());
        let (transport, _) = live(&zone);
        let call = |overwrite| CloudTransportCall::SaveRecords {
            records: vec![serde_json::to_value(WireRecord::from(&record("t1"))).unwrap()],
            overwrite,
        };
        // Without overwrite the save is conditional on the server record; with it, not.
        assert!(matches!(
            transport.execute(call(false)).result,
            Ok(CloudTransportOk::Saved { .. })
        ));
        assert!(matches!(
            transport.execute(call(true)).result,
            Ok(CloudTransportOk::Saved { .. })
        ));
        assert_eq!(
            zone.policies(),
            vec![SavePolicy::IfServerUnchanged, SavePolicy::Overwrite]
        );
    }

    /// Adapted: the malformed record is refused before the zone sees it. The refusal reaches the
    /// engine as a persistence error, the class the shared wire has now.
    #[test]
    fn a_malformed_record_from_the_engine_is_refused_not_saved() {
        let zone = Arc::new(Zone::default());
        let (transport, _) = live(&zone);
        let reply = transport.execute(CloudTransportCall::SaveRecords {
            records: vec![serde_json::json!({"nope": 1})],
            overwrite: true,
        });
        assert!(matches!(error_of(reply), SyncError::Persistence(_)));
        assert_eq!(zone.record_count(), 0);
    }

    #[test]
    fn backend_failures_become_wire_errors() {
        let zone = Arc::new(Zone::default());
        zone.fail_with(SyncError::RetryAfter {
            secs: 30.0,
            detail: "offline".into(),
        });
        let (transport, _) = live(&zone);
        assert!(matches!(
            error_of(transport.execute(CloudTransportCall::Prepare)),
            SyncError::RetryAfter { .. }
        ));
    }

    #[test]
    fn a_small_page_is_one_whole_part() {
        let zone = Arc::new(Zone::default());
        zone.put(record("t1"));
        let (transport, _) = live(&zone);
        let page = page_of(CloudTransportCall::FetchChanges { since: None }, &transport);
        assert!(!page.partial);
        assert_eq!(page.records.len(), 1);
        assert!(page.new_token.is_some());
        assert!(
            matches!(
                error_of(transport.execute(CloudTransportCall::FetchPageMore)),
                SyncError::Transient(_)
            ),
            "nothing is left to continue"
        );
    }

    #[test]
    fn an_oversized_page_is_relayed_in_parts_that_add_up_to_the_page() {
        let zone = Arc::new(Zone::default());
        // Three records of about 2.7 MB as base64: two parts' worth under the 4 MiB cap.
        for name in ["r1", "r2", "r3"] {
            zone.put(big_record(name, 2_000_000));
        }
        let (transport, _) = live(&zone);
        let mut parts = vec![page_of(
            CloudTransportCall::FetchChanges { since: None },
            &transport,
        )];
        while parts.last().unwrap().partial {
            parts.push(page_of(CloudTransportCall::FetchPageMore, &transport));
        }
        assert!(parts.len() >= 2, "split across frames");
        let names: Vec<String> = parts
            .iter()
            .flat_map(|part| part.records.iter())
            .map(|r| r["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names.len(), 3);
        for part in &parts {
            let size: usize = part.records.iter().map(|r| r.to_string().len()).sum();
            assert!(
                size <= PAGE_PART_BYTES || part.records.len() == 1,
                "part of {size} bytes"
            );
            for record in &part.records {
                assert!(
                    record["fields"]["textAsset"]["v"].is_string(),
                    "assets ride as base64"
                );
            }
        }
        let (last, earlier) = parts.split_last().unwrap();
        assert!(
            last.new_token.is_some(),
            "the token arrives with the last part"
        );
        assert!(earlier
            .iter()
            .all(|part| part.new_token.is_none() && part.deleted_record_names.is_empty()));
        assert!(
            matches!(
                error_of(transport.execute(CloudTransportCall::FetchPageMore)),
                SyncError::Transient(_)
            ),
            "the finished page is not continued twice"
        );
    }

    #[test]
    fn a_new_fetch_replaces_a_page_the_engine_abandoned() {
        let zone = Arc::new(Zone::default());
        for name in ["r1", "r2", "r3"] {
            zone.put(big_record(name, 2_000_000));
        }
        let (transport, _) = live(&zone);
        assert!(page_of(CloudTransportCall::FetchChanges { since: None }, &transport).partial);
        // The engine gives up and starts over: it must get the first part again.
        let again = page_of(CloudTransportCall::FetchChanges { since: None }, &transport);
        assert!(again.partial);
        assert_eq!(again.records[0]["name"], "r1");
    }

    #[test]
    fn assets_in_records_from_the_engine_are_restored_before_saving() {
        let zone = Arc::new(Zone::default());
        let (transport, _) = live(&zone);
        let wire = serde_json::to_value(WireRecord::from(&big_record("t1", 4000))).unwrap();
        let reply = transport.execute(CloudTransportCall::SaveRecords {
            records: vec![wire],
            overwrite: true,
        });
        assert!(matches!(reply.result, Ok(CloudTransportOk::Saved { .. })));
        assert_eq!(
            zone.record("t1").unwrap().get("textAsset"),
            Some(&FieldValue::Bytes(vec![b'a'; 4000]))
        );
    }

    #[test]
    fn stop_releases_the_transport_exactly_when_asked() {
        let (transport, stops) = live(&Arc::new(Zone::default()));
        assert!(matches!(
            transport.execute(CloudTransportCall::Stop).result.unwrap(),
            CloudTransportOk::Done
        ));
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        transport.stop();
        assert_eq!(stops.load(Ordering::SeqCst), 2);
    }
}
