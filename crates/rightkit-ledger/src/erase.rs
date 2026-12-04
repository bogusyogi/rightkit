//! Erasure. The crate decides who may erase and what must go; the Membrane's purge removes it and the
//! tombstone proves it. A corrected record keeps its history only until the person erases it: an erase names
//! every revision of the source record.

use crate::access::AuthContext;
use crate::action::{authorise_action, Action};
use crate::meta::{Book, Meta, Scope};
use crate::text::{EvidenceId, Namespace, PersonId, SourceId};
use crate::FlowError;
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};

/// What an erase removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EraseTarget {
    Record,
    SourceEvidence,
    Projections,
    Timelines,
    Packets,
    Summaries,
    Caches,
}

impl EraseTarget {
    pub const ALL: [EraseTarget; 7] = [
        EraseTarget::Record,
        EraseTarget::SourceEvidence,
        EraseTarget::Projections,
        EraseTarget::Timelines,
        EraseTarget::Packets,
        EraseTarget::Summaries,
        EraseTarget::Caches,
    ];
}

/// What the Membrane's purge is asked to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErasePlan {
    pub namespace: Namespace,
    pub person: PersonId,
    pub scope: Scope,
    pub book: Book,
    /// Every revision of this source record goes, not only the latest.
    pub source: SourceId,
    pub evidence: EvidenceId,
    pub targets: Vec<EraseTarget>,
}

/// The proof an erase left: ids and a time, never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tombstone {
    pub namespace: Namespace,
    pub person: PersonId,
    pub scope: Scope,
    pub book: Book,
    pub source: SourceId,
    pub erased_at_ms: i64,
}

/// The purge did not complete. No tombstone is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PurgeFailed;

/// The Membrane's purge, implemented by the host.
pub trait Purge {
    fn purge(&self, plan: &ErasePlan) -> Result<(), PurgeFailed>;
}

/// Erase `meta`'s record and everything derived from it. The context must be the owner's own (same
/// namespace, subject and a granted book as the record) on a human surface; any other caller gets [`FlowError::NotFound`].
pub fn erase<P: Purge>(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    meta: &Meta,
    purge: &P,
) -> Result<Tombstone, FlowError> {
    authorise_action(ctx, Action::Erase, meta.scope, switches, now_ms)?;
    if meta.namespace != ctx.namespace
        || meta.person != ctx.subject
        || !ctx.books.contains(&meta.book)
    {
        return Err(FlowError::NotFound);
    }
    let plan = ErasePlan {
        namespace: meta.namespace.clone(),
        person: meta.person.clone(),
        scope: meta.scope,
        book: meta.book,
        source: meta.source.clone(),
        evidence: meta.evidence.clone(),
        targets: EraseTarget::ALL.to_vec(),
    };
    purge.purge(&plan).map_err(|_| FlowError::PurgeFailed)?;
    Ok(Tombstone {
        namespace: plan.namespace,
        person: plan.person,
        scope: plan.scope,
        book: plan.book,
        source: plan.source,
        erased_at_ms: now_ms,
    })
}
