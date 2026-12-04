//! The typed records. They hold what a source said; none of them diagnoses, prescribes or advises (C56).

use crate::meta::Meta;
use crate::text::{redacted_debug, IsoDate, Quantity, Text};
use serde::{Deserialize, Serialize};
use std::fmt;

/// What is known about an allergy, a condition or a medication. "No allergies reported" is a statement a
/// source made; "unknown" is the absence of one. The two are never the same value.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence<T> {
    Unknown,
    NoneReported,
    Reported(T),
}

impl<T> fmt::Debug for Presence<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Presence(..)")
    }
}

/// The kind of a [`Presence`] without its value.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceKind {
    Unknown,
    NoneReported,
    Reported,
}

impl<T> Presence<T> {
    pub fn kind(&self) -> PresenceKind {
        match self {
            Presence::Unknown => PresenceKind::Unknown,
            Presence::NoneReported => PresenceKind::NoneReported,
            Presence::Reported(_) => PresenceKind::Reported,
        }
    }
}

/// What a clinician ordered, as the source records it. This crate never creates or changes an order.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClinicianOrder {
    pub dose: Text,
    pub schedule: Text,
    #[serde(default)]
    pub ordered_on: Option<IsoDate>,
}

redacted_debug!(ClinicianOrder);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakingState {
    Taking,
    Stopped,
    AsNeeded,
}

/// What the person says they actually do, kept apart from the order.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportedUse {
    pub taking: TakingState,
    pub reported_on: IsoDate,
    #[serde(default)]
    pub note: Option<Text>,
}

redacted_debug!(ReportedUse);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MedicationDetail {
    pub name: Text,
    #[serde(default)]
    pub clinician_order: Option<ClinicianOrder>,
    #[serde(default)]
    pub reported_use: Option<ReportedUse>,
}

redacted_debug!(MedicationDetail);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Medication {
    pub meta: Meta,
    pub finding: Presence<MedicationDetail>,
    pub as_of: IsoDate,
}

redacted_debug!(Medication);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Mild,
    Moderate,
    Severe,
    Unspecified,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllergyDetail {
    pub substance: Text,
    #[serde(default)]
    pub reaction: Option<Text>,
    pub severity: Severity,
}

redacted_debug!(AllergyDetail);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Allergy {
    pub meta: Meta,
    pub finding: Presence<AllergyDetail>,
    pub as_of: IsoDate,
}

redacted_debug!(Allergy);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConditionDetail {
    pub name: Text,
    #[serde(default)]
    pub onset: Option<IsoDate>,
}

redacted_debug!(ConditionDetail);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    pub meta: Meta,
    pub finding: Presence<ConditionDetail>,
    pub as_of: IsoDate,
}

redacted_debug!(Condition);

/// One lab result with its unit, method and as-of date. A reference range is the lab's own text.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabResult {
    pub meta: Meta,
    pub test: Text,
    pub value: Quantity,
    pub unit: Text,
    pub method: Text,
    #[serde(default)]
    pub reference_range: Option<Text>,
    pub as_of: IsoDate,
}

redacted_debug!(LabResult);

/// One observation (a reading, a measurement) with its unit, method and as-of date.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub meta: Meta,
    pub kind: Text,
    pub value: Quantity,
    pub unit: Text,
    pub method: Text,
    pub as_of: IsoDate,
}

redacted_debug!(Observation);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisitKind {
    Appointment,
    Emergency,
    Telehealth,
    Procedure,
    Other,
}

/// A visit: when it happened and what kind. The summary is the source's own words.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Visit {
    pub meta: Meta,
    pub kind: VisitKind,
    pub visited_on: IsoDate,
    #[serde(default)]
    pub summary: Option<Text>,
    pub as_of: IsoDate,
}

redacted_debug!(Visit);

redacted_debug!(PresenceKind);
redacted_debug!(TakingState);
redacted_debug!(Severity);
redacted_debug!(VisitKind);

impl TakingState {
    pub fn as_str(self) -> &'static str {
        match self {
            TakingState::Taking => "taking",
            TakingState::Stopped => "stopped",
            TakingState::AsNeeded => "as_needed",
        }
    }
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Mild => "mild",
            Severity::Moderate => "moderate",
            Severity::Severe => "severe",
            Severity::Unspecified => "unspecified",
        }
    }
}

impl VisitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            VisitKind::Appointment => "appointment",
            VisitKind::Emergency => "emergency",
            VisitKind::Telehealth => "telehealth",
            VisitKind::Procedure => "procedure",
            VisitKind::Other => "other",
        }
    }
}
