//! The timeline and the medication list as the person confirmed it. Both are built only from full replies the
//! person's own surface received: a minimised reply (a model's) is refused, so a model never gets a source,
//! a revision or a confirmation state. Nothing is invented: an entry exists only where a record does, and
//! nothing here interprets a value.

use crate::meta::{Provenance, Scope, Status, Verification};
use crate::port::{Record, Reply};
use crate::record::{
    ClinicianOrder, Medication, MedicationDetail, Presence, PresenceKind, ReportedUse,
};
use crate::text::{redacted_debug, IsoDate, SourceId, Text};
use crate::FlowError;
use serde::{Deserialize, Serialize};

/// One dated line of the timeline: what, when, from which source and how far it was checked.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEntry {
    pub scope: Scope,
    pub presence: PresenceKind,
    pub label: Option<String>,
    pub detail: Option<String>,
    pub on: IsoDate,
    pub source: SourceId,
    pub source_revision: u64,
    pub provenance: Provenance,
    pub verification: Verification,
    pub status: Status,
}

redacted_debug!(TimelineEntry);

/// A timeline: entries in date order. Records entered in error are left out; every other revision stays, so a
/// corrected lab shows its history.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Timeline {
    entries: Vec<TimelineEntry>,
}

redacted_debug!(Timeline);

impl Timeline {
    pub fn new() -> Timeline {
        Timeline::default()
    }

    /// Add one record type's full reply. A minimised reply is [`FlowError::NotFound`].
    pub fn add<R: Record>(&mut self, reply: Reply<R>) -> Result<(), FlowError> {
        let records = reply.into_full().ok_or(FlowError::NotFound)?;
        for record in &records {
            let meta = record.meta();
            if meta.status == Status::EnteredInError {
                continue;
            }
            let fact = record.fact();
            let Some(on) = fact.as_of else {
                continue;
            };
            self.entries.push(TimelineEntry {
                scope: fact.scope,
                presence: fact.presence,
                label: fact.label,
                detail: fact.detail,
                on,
                source: meta.source.clone(),
                source_revision: meta.source_revision,
                provenance: meta.provenance,
                verification: meta.verification,
                status: meta.status,
            });
        }
        self.entries.sort_by(|a, b| {
            a.on.cmp(&b.on)
                .then(a.scope.cmp(&b.scope))
                .then(a.source_revision.cmp(&b.source_revision))
        });
        Ok(())
    }

    pub fn entries(&self) -> &[TimelineEntry] {
        &self.entries
    }
}

/// One medication as the person confirmed it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MedicationLine {
    pub name: Text,
    pub clinician_order: Option<ClinicianOrder>,
    pub reported_use: Option<ReportedUse>,
    pub verification: Verification,
    pub as_of: IsoDate,
    pub source: SourceId,
}

redacted_debug!(MedicationLine);

/// The medication list: active, reported and confirmed by the person or matched to a source. An unconfirmed
/// active medication is counted in `left_out`, never shown as part of the list. A confirmed "none reported"
/// statement sets `declared_none`; "unknown" is not a statement and changes nothing.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MedicationList {
    pub lines: Vec<MedicationLine>,
    pub declared_none: bool,
    pub left_out: u32,
}

redacted_debug!(MedicationList);

fn line_of(medication: &Medication, detail: &MedicationDetail) -> MedicationLine {
    MedicationLine {
        name: detail.name.clone(),
        clinician_order: detail.clinician_order.clone(),
        reported_use: detail.reported_use.clone(),
        verification: medication.meta.verification,
        as_of: medication.as_of.clone(),
        source: medication.meta.source.clone(),
    }
}

/// Build the confirmed medication list from a full reply. A minimised reply is [`FlowError::NotFound`].
pub fn confirmed_medications(reply: Reply<Medication>) -> Result<MedicationList, FlowError> {
    let records = reply.into_full().ok_or(FlowError::NotFound)?;
    let mut list = MedicationList {
        lines: Vec::new(),
        declared_none: false,
        left_out: 0,
    };
    for medication in &records {
        if medication.meta.status != Status::Active {
            continue;
        }
        if medication.meta.verification == Verification::Unverified {
            list.left_out = list.left_out.saturating_add(1);
            continue;
        }
        match &medication.finding {
            Presence::Reported(detail) => list.lines.push(line_of(medication, detail)),
            Presence::NoneReported => list.declared_none = true,
            Presence::Unknown => {}
        }
    }
    list.lines
        .sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    Ok(list)
}
