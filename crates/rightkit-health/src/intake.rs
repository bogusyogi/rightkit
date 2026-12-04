//! Intake: a medication the person enters, and lab text read from a file the person supplied.
//!
//! Lab text extraction is plain string work on text already on the device: no network, no model. It yields
//! candidates only. A candidate becomes a record only when the person selects it (the review) and the host
//! supplies the source binding; unselected and unparsable lines are never turned into records, so nothing is
//! invented. The source file itself is not held here: [`SourceDisposition`] tells the host whether to keep it
//! encrypted in the health partition or delete it after binding.

use crate::access::AuthContext;
use crate::action::{authorise_action, Action};
use crate::meta::{Interval, Meta, Provenance, Retention, Scope, Status, Verification};
use crate::record::{
    ClinicianOrder, LabResult, Medication, MedicationDetail, Presence, ReportedUse,
};
use crate::text::{redacted_debug, EvidenceId, IsoDate, Quantity, SourceId, Text, MAX_SCALE};
use crate::FlowError;
use rightkit_profile::Switches;

/// The largest text accepted for extraction, in bytes.
pub const MAX_IMPORT_BYTES: usize = 1_000_000;
/// The most candidates one extraction returns.
pub const MAX_CANDIDATES: usize = 2_000;

/// A test, a value and a unit read from a line of lab text, not yet a record.
#[derive(Clone, PartialEq, Eq)]
pub struct LabCandidate {
    pub test: Text,
    pub value: Quantity,
    pub unit: Text,
    pub reference_range: Option<Text>,
}

redacted_debug!(LabCandidate);

/// What extraction found.
#[derive(Clone, PartialEq, Eq)]
pub struct Extraction {
    pub candidates: Vec<LabCandidate>,
    /// Non-empty lines that did not read as test, value and unit. They are dropped, not guessed at.
    pub skipped_lines: u32,
}

redacted_debug!(Extraction);

fn cells(line: &str) -> Vec<&str> {
    line.split(['\t', '|'])
        .flat_map(|piece| piece.split("  "))
        .map(str::trim)
        .filter(|cell| !cell.is_empty())
        .collect()
}

fn decimal(text: &str) -> Option<Quantity> {
    let (negative, body) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, fraction) = body.split_once('.').unwrap_or((body, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty()
        || !digits(whole)
        || !digits(fraction)
        || fraction.len() > usize::from(MAX_SCALE)
    {
        return None;
    }
    let mantissa: i64 = format!("{whole}{fraction}").parse().ok()?;
    let scale = u8::try_from(fraction.len()).ok()?;
    Quantity::new(if negative { -mantissa } else { mantissa }, scale).ok()
}

fn candidate(line: &str) -> Option<LabCandidate> {
    let cells = cells(line);
    let name = *cells.first()?;
    let second = *cells.get(1)?;
    let (value_text, unit_text, range_at) = match second.split_once(' ') {
        Some((value, unit)) => (value, unit.trim(), 2),
        None => (second, *cells.get(2)?, 3),
    };
    Some(LabCandidate {
        test: Text::new(name).ok()?,
        value: decimal(value_text)?,
        unit: Text::new(unit_text).ok()?,
        reference_range: cells.get(range_at).and_then(|range| Text::new(*range).ok()),
    })
}

/// Read lab text into candidates. A line reads as `test`, `value`, `unit` and an optional range, separated
/// by tabs, pipes or two or more spaces (the value and unit may share a cell). Anything else is skipped.
pub fn extract_lab_text(text: &str) -> Result<Extraction, FlowError> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err(FlowError::TooLarge);
    }
    let mut candidates = Vec::new();
    let mut skipped_lines: u32 = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        match candidate(line) {
            Some(found) => candidates.push(found),
            None => skipped_lines = skipped_lines.saturating_add(1),
        }
        if candidates.len() > MAX_CANDIDATES {
            return Err(FlowError::TooLarge);
        }
    }
    Ok(Extraction {
        candidates,
        skipped_lines,
    })
}

/// What happens to the file the text came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceDisposition {
    /// Keep it, encrypted, in the health partition.
    StoreEncryptedInPartition,
    /// Delete it once the records are bound.
    DeleteAfterBinding,
}

/// The source a record is bound to. The host mints the ids; this crate never derives them from content.
#[derive(Clone, PartialEq, Eq)]
pub struct Binding {
    pub source: SourceId,
    pub source_revision: u64,
    pub evidence: EvidenceId,
    pub as_of: IsoDate,
    pub retention: Retention,
}

redacted_debug!(Binding);

fn meta(
    ctx: &AuthContext,
    scope: Scope,
    provenance: Provenance,
    binding: &Binding,
) -> Result<Meta, FlowError> {
    binding.retention.validate()?;
    Ok(Meta {
        namespace: ctx.namespace.clone(),
        person: ctx.subject.clone(),
        scope,
        source: binding.source.clone(),
        source_revision: binding.source_revision,
        evidence: binding.evidence.clone(),
        effective: Interval {
            from: Some(binding.as_of.clone()),
            to: None,
        },
        status: Status::Active,
        provenance,
        verification: Verification::PersonConfirmed,
        retention: binding.retention.clone(),
    })
}

/// How the lab records are bound to their source.
#[derive(Clone, PartialEq, Eq)]
pub struct LabBinding {
    pub binding: Binding,
    /// How the values were obtained, for example the lab's method as the document states it.
    pub method: Text,
    pub source_file: SourceDisposition,
}

redacted_debug!(LabBinding);

/// Records bound from reviewed candidates, and what to do with the source file.
#[derive(Clone, PartialEq, Eq)]
pub struct Bound {
    pub labs: Vec<LabResult>,
    pub source_file: SourceDisposition,
}

redacted_debug!(Bound);

/// Bind the candidates the person selected (by index) to their source as lab results. Human-only. Candidates
/// not selected are not bound. An empty selection is [`FlowError::NothingConfirmed`] and an index outside the
/// candidates is [`FlowError::BadSelection`]; a repeated index binds once.
pub fn bind_labs(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    candidates: &[LabCandidate],
    selected: &[usize],
    binding: &LabBinding,
) -> Result<Bound, FlowError> {
    authorise_action(
        ctx,
        Action::BindLabImport,
        Scope::LabResults,
        switches,
        now_ms,
    )?;
    if selected.is_empty() {
        return Err(FlowError::NothingConfirmed);
    }
    let mut order: Vec<usize> = selected.to_vec();
    order.sort_unstable();
    order.dedup();
    let mut labs = Vec::with_capacity(order.len());
    for index in order {
        let candidate = candidates.get(index).ok_or(FlowError::BadSelection)?;
        labs.push(LabResult {
            meta: meta(
                ctx,
                Scope::LabResults,
                Provenance::ImportedFile,
                &binding.binding,
            )?,
            test: candidate.test.clone(),
            value: candidate.value,
            unit: candidate.unit.clone(),
            method: binding.method.clone(),
            reference_range: candidate.reference_range.clone(),
            as_of: binding.binding.as_of.clone(),
        });
    }
    Ok(Bound {
        labs,
        source_file: binding.source_file,
    })
}

/// A medication the person typed.
#[derive(Clone, PartialEq, Eq)]
pub struct MedicationEntry {
    pub name: Text,
    pub clinician_order: Option<ClinicianOrder>,
    pub reported_use: Option<ReportedUse>,
    pub binding: Binding,
}

redacted_debug!(MedicationEntry);

/// Make a medication record from what the person entered. Human-only. The person entered and is reviewing it
/// on their own surface, so it is recorded as person-reported and person-confirmed; nothing is added to it.
pub fn enter_medication(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    entry: MedicationEntry,
) -> Result<Medication, FlowError> {
    authorise_action(
        ctx,
        Action::EnterMedication,
        Scope::Medications,
        switches,
        now_ms,
    )?;
    let meta = meta(
        ctx,
        Scope::Medications,
        Provenance::PersonReported,
        &entry.binding,
    )?;
    Ok(Medication {
        meta,
        finding: Presence::Reported(MedicationDetail {
            name: entry.name,
            clinician_order: entry.clinician_order,
            reported_use: entry.reported_use,
        }),
        as_of: entry.binding.as_of,
    })
}
