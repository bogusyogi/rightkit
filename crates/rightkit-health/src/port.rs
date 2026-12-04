//! The read side of the health port and the one function that decides a read.

use crate::access::{authorise, AuthContext, Visibility};
use crate::meta::{Meta, Scope, Status};
use crate::record::{
    Allergy, Condition, LabResult, Medication, Observation, Presence, PresenceKind, Visit,
};
use crate::text::{redacted_debug, IsoDate};
use crate::HealthError;
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};
use std::fmt;

/// What a model receives of a record: its scope, whether anything is reported, a short label and detail,
/// and the as-of date. No person id, source, evidence, revision, order or free-text note.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    pub scope: Scope,
    pub presence: PresenceKind,
    pub label: Option<String>,
    pub detail: Option<String>,
    pub as_of: Option<IsoDate>,
    pub status: Status,
}

redacted_debug!(Fact);

/// A record the port can read.
pub trait Record {
    const SCOPE: Scope;
    fn meta(&self) -> &Meta;
    /// The minimised form a model may receive.
    fn fact(&self) -> Fact;
}

fn presence_label<T>(finding: &Presence<T>, name: impl Fn(&T) -> String) -> Option<String> {
    match finding {
        Presence::Reported(detail) => Some(name(detail)),
        Presence::Unknown | Presence::NoneReported => None,
    }
}

impl Record for Medication {
    const SCOPE: Scope = Scope::Medications;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            presence: self.finding.kind(),
            label: presence_label(&self.finding, |d| d.name.as_str().to_owned()),
            detail: match &self.finding {
                Presence::Reported(d) => d
                    .reported_use
                    .as_ref()
                    .map(|u| u.taking.as_str().to_owned()),
                Presence::Unknown | Presence::NoneReported => None,
            },
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Allergy {
    const SCOPE: Scope = Scope::Allergies;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            presence: self.finding.kind(),
            label: presence_label(&self.finding, |d| d.substance.as_str().to_owned()),
            detail: match &self.finding {
                Presence::Reported(d) => Some(d.severity.as_str().to_owned()),
                Presence::Unknown | Presence::NoneReported => None,
            },
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Condition {
    const SCOPE: Scope = Scope::Conditions;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            presence: self.finding.kind(),
            label: presence_label(&self.finding, |d| d.name.as_str().to_owned()),
            detail: None,
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for LabResult {
    const SCOPE: Scope = Scope::LabResults;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            presence: PresenceKind::Reported,
            label: Some(self.test.as_str().to_owned()),
            detail: Some(format!(
                "{} {}",
                self.value.to_decimal_string(),
                self.unit.as_str()
            )),
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Observation {
    const SCOPE: Scope = Scope::Observations;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            presence: PresenceKind::Reported,
            label: Some(self.kind.as_str().to_owned()),
            detail: Some(format!(
                "{} {}",
                self.value.to_decimal_string(),
                self.unit.as_str()
            )),
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Visit {
    const SCOPE: Scope = Scope::Visits;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            presence: PresenceKind::Reported,
            label: Some(self.kind.as_str().to_owned()),
            detail: None,
            as_of: Some(self.visited_on.clone()),
            status: self.meta.status,
        }
    }
}

/// The answer to a read: full records for the person, minimised facts for a model.
pub enum Reply<R> {
    Full(Vec<R>),
    Minimised(Vec<Fact>),
}

impl<R> Reply<R> {
    /// The full records, or `None` for a minimised answer. A view that needs more than a model may see
    /// (a timeline, a packet) takes only this, so a minimised answer is refused rather than widened.
    pub fn into_full(self) -> Option<Vec<R>> {
        match self {
            Reply::Full(records) => Some(records),
            Reply::Minimised(_) => None,
        }
    }
}

impl<R> fmt::Debug for Reply<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Reply(..)")
    }
}

/// Whether `record` may be returned under `ctx`: same namespace and subject, the scope the record claims,
/// well-formed, and (for a minimised answer) not entered in error. A record that fails is dropped, so a
/// record of another person is indistinguishable from one that does not exist.
pub fn is_visible<R: Record>(ctx: &AuthContext, record: &R, visibility: Visibility) -> bool {
    let meta = record.meta();
    meta.namespace == ctx.namespace
        && meta.person == ctx.subject
        && meta.scope == R::SCOPE
        && meta.validate().is_ok()
        && (visibility == Visibility::Full || meta.status != Status::EnteredInError)
}

/// Decide a read. Authorisation failure of any kind is [`HealthError::NotFound`]; an authorised read of a
/// subject with no records is an empty reply, so a host that looks the subject up first returns the same
/// `NotFound` for a subject that does not exist. Records are loaded by the host from the health partition
/// for `ctx.namespace` and `ctx.subject` only.
pub fn select<R: Record>(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    records: Vec<R>,
) -> Result<Reply<R>, HealthError> {
    let visibility = authorise(ctx, R::SCOPE, switches, now_ms)?;
    let visible: Vec<R> = records
        .into_iter()
        .filter(|record| is_visible(ctx, record, visibility))
        .collect();
    Ok(match visibility {
        Visibility::Full => Reply::Full(visible),
        Visibility::Minimised => Reply::Minimised(visible.iter().map(Record::fact).collect()),
    })
}

/// The read operations of the health port. The host implements each by loading the subject's records from
/// the health partition and returning [`select`]. No method takes a person id or a scope: the context names
/// the subject. No write, share, export or effect method exists.
pub trait HealthRead {
    fn medications(&self, ctx: &AuthContext) -> Result<Reply<Medication>, HealthError>;
    fn allergies(&self, ctx: &AuthContext) -> Result<Reply<Allergy>, HealthError>;
    fn conditions(&self, ctx: &AuthContext) -> Result<Reply<Condition>, HealthError>;
    fn lab_results(&self, ctx: &AuthContext) -> Result<Reply<LabResult>, HealthError>;
    fn observations(&self, ctx: &AuthContext) -> Result<Reply<Observation>, HealthError>;
    fn visits(&self, ctx: &AuthContext) -> Result<Reply<Visit>, HealthError>;
}
