//! Sync from a linked clinical source. [`Link::plan_sync`] decides one batch of one record type against a
//! [`Link`] and what the host already holds; the result is a [`SyncPlan`] the host commits in one transaction
//! with [`publish_sync`]. Records, removals, the new cursor and the new sync revision go together or not at all.
//!
//! The plan is bound to one namespace and one subject person. A FHIR patient maps to the subject only through
//! the [`PatientRef`] the person recorded when they linked the source: the issuer and the patient id, compared
//! exactly. No name, birth date or other demographic is read, and this crate has no field for one. A batch
//! with any record for another person, source, scope or patient is refused whole.

use crate::access::AuthContext;
use crate::connect::{ConnectAction, ConnectError, Cursor, ExternalId, Link};
use crate::meta::{Provenance, Scope};
use crate::port::Record;
use crate::text::{redacted_debug, SourceId};
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::fmt;

/// The most records one batch may hold.
pub const MAX_BATCH_RECORDS: usize = 50_000;

/// The source's patient reference: the issuer (the FHIR server's identifier system) and the patient id.
/// The person records it at link time; it is the only way a source's patient maps to a person.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatientRef {
    pub issuer: ExternalId,
    pub patient: ExternalId,
}

redacted_debug!(PatientRef);

/// One record from the source, with the source's own id and the patient reference it came with.
pub struct Incoming<R> {
    pub external: ExternalId,
    pub patient: PatientRef,
    pub record: R,
}

impl<R> fmt::Debug for Incoming<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Incoming(..)")
    }
}

/// A record the source deleted.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Removal {
    pub scope: Scope,
    pub external: ExternalId,
}

redacted_debug!(Removal);

/// One fetched batch of one record type.
pub struct SyncBatch<R> {
    /// The cursor the fetch started from; it must be the one the link holds for this scope.
    pub cursor_before: Option<Cursor>,
    /// The cursor to hold once the batch is committed.
    pub cursor_after: Cursor,
    pub incoming: Vec<Incoming<R>>,
    pub removals: Vec<Removal>,
}

impl<R> fmt::Debug for SyncBatch<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncBatch(..)")
    }
}

/// What the host already holds, read from the health partition for one link.
pub trait HeldRecords {
    /// The source revision held for a record, or `None` when none is.
    fn revision(&self, source: &SourceId, scope: Scope, external: &ExternalId) -> Option<u64>;
}

/// Counts only: never a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCounts {
    pub inserted: u32,
    pub replaced: u32,
    /// Already held at the same revision, or repeated inside the batch.
    pub duplicates: u32,
    /// Held at a higher revision than the one received.
    pub stale: u32,
    pub removed: u32,
}

fn bump(counter: &mut u32) {
    *counter = counter.saturating_add(1);
}

/// A record to write. A replacement keeps the earlier revision's history in the host's store.
pub struct Upsert<R> {
    pub external: ExternalId,
    pub record: R,
    /// The revision this one replaces, if any.
    pub replaces_revision: Option<u64>,
}

/// Everything one sync changes. The host commits all of it in one transaction or none of it.
pub struct SyncCommit<R> {
    /// The link's sync revision when the plan was made. The store commits only if the held link still has
    /// this revision, so two syncs cannot overwrite each other's cursor.
    pub expected_revision: u64,
    /// The link with this scope's cursor and the sync revision advanced.
    pub link: Link,
    pub upserts: Vec<Upsert<R>>,
    /// Applied after the upserts.
    pub removals: Vec<Removal>,
}

impl<R> fmt::Debug for SyncCommit<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncCommit(..)")
    }
}

/// A decided batch.
pub struct SyncPlan<R> {
    pub scope: Scope,
    pub commit: SyncCommit<R>,
    pub counts: SyncCounts,
}

impl<R> fmt::Debug for SyncPlan<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncPlan(..)")
    }
}

/// The store did not commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitFailed;

/// The host's store. [`SyncStore::commit`] must apply the upserts, the removals, the new link (cursor and
/// revision) in one transaction, and only when the held link's sync revision equals the commit's
/// `expected_revision`.
pub trait SyncStore<R> {
    fn commit(&self, commit: SyncCommit<R>) -> Result<(), CommitFailed>;
}

/// What a committed sync leaves for the journey record: ids and counts only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReceipt {
    pub source: SourceId,
    pub scope: Scope,
    pub sync_revision: u64,
    pub counts: SyncCounts,
}

/// Commit a plan through the host's store, once. On failure nothing advanced: the cursor and the revision
/// are inside the commit.
pub fn publish_sync<R, S: SyncStore<R>>(
    store: &S,
    plan: SyncPlan<R>,
) -> Result<SyncReceipt, ConnectError> {
    let SyncPlan {
        scope,
        commit,
        counts,
    } = plan;
    let source = commit.link.source().clone();
    let sync_revision = commit.link.sync_revision();
    store
        .commit(commit)
        .map_err(|_| ConnectError::CommitFailed)?;
    Ok(SyncReceipt {
        source,
        scope,
        sync_revision,
        counts,
    })
}

impl Link {
    fn check_incoming<R: Record>(&self, item: &Incoming<R>) -> Result<(), ConnectError> {
        let meta = item.record.meta();
        let bound = meta.namespace == self.namespace
            && meta.person == self.person
            && meta.source == self.source
            && meta.scope == R::SCOPE
            && item.patient == self.patient
            && matches!(
                meta.provenance,
                Provenance::ClinicalSource | Provenance::DeviceOrLab
            )
            && meta.validate().is_ok();
        if bound {
            Ok(())
        } else {
            Err(ConnectError::Mismatch)
        }
    }

    /// Decide one batch of `R` records. Authorised as a sync for this link's own subject (any other subject
    /// gets [`ConnectError::NotFound`]); the batch must continue from the held cursor; every record and
    /// removal must belong to this link. Within a batch, the highest revision of an id wins; against what is
    /// held, a higher revision replaces, an equal one is a duplicate and a lower one is stale.
    pub fn plan_sync<R: Record, H: HeldRecords>(
        &self,
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        held: &H,
        batch: SyncBatch<R>,
    ) -> Result<SyncPlan<R>, ConnectError> {
        self.authorise(ctx, ConnectAction::Sync, switches, now_ms)?;
        if !self.scopes.contains(&R::SCOPE) {
            return Err(ConnectError::NotFound);
        }
        if batch.cursor_before.as_ref() != self.cursor(R::SCOPE) {
            return Err(ConnectError::StaleCursor);
        }
        if batch.incoming.len() > MAX_BATCH_RECORDS || batch.removals.len() > MAX_BATCH_RECORDS {
            return Err(ConnectError::TooLarge);
        }
        if batch
            .removals
            .iter()
            .any(|removal| removal.scope != R::SCOPE)
        {
            return Err(ConnectError::Mismatch);
        }
        let mut counts = SyncCounts::default();
        let mut kept: BTreeMap<ExternalId, Incoming<R>> = BTreeMap::new();
        for item in batch.incoming {
            self.check_incoming(&item)?;
            match kept.entry(item.external.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(item);
                }
                Entry::Occupied(mut slot) => {
                    bump(&mut counts.duplicates);
                    if item.record.meta().source_revision > slot.get().record.meta().source_revision
                    {
                        let _ = slot.insert(item);
                    }
                }
            }
        }
        let mut upserts = Vec::new();
        for (external, item) in kept {
            let revision = item.record.meta().source_revision;
            match held.revision(&self.source, R::SCOPE, &external) {
                None => {
                    bump(&mut counts.inserted);
                    upserts.push(Upsert {
                        external,
                        record: item.record,
                        replaces_revision: None,
                    });
                }
                Some(have) if revision > have => {
                    bump(&mut counts.replaced);
                    upserts.push(Upsert {
                        external,
                        record: item.record,
                        replaces_revision: Some(have),
                    });
                }
                Some(have) if revision == have => bump(&mut counts.duplicates),
                Some(_) => bump(&mut counts.stale),
            }
        }
        counts.removed = u32::try_from(batch.removals.len()).unwrap_or(u32::MAX);
        let mut link = self.clone();
        link.sync_revision = self
            .sync_revision
            .checked_add(1)
            .ok_or(ConnectError::Overflow)?;
        link.set_cursor(R::SCOPE, batch.cursor_after);
        Ok(SyncPlan {
            scope: R::SCOPE,
            commit: SyncCommit {
                expected_revision: self.sync_revision,
                link,
                upserts,
                removals: batch.removals,
            },
            counts,
        })
    }
}
