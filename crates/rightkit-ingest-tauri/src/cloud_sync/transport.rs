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
