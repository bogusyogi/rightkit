//! Responsibility record: a standing duty an agent is accountable for, with the goal, the success
//! condition, what triggers it, its budget, quiet hours and where it stands.
//!
//! A responsibility is not a second scheduler. Its trigger names an engine rule (`rule_id` at
//! `rule_revision`), so a run it starts carries `IntentSource::Engine` with the same pair; the rule store
//! and the occurrence keys stay with the engine.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::claim::OwnerComputer;
use crate::principal::{IdError, PersonScope, check_id};

/// Version of the [`Responsibility`] record.
pub const RESPONSIBILITY_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`ResponsibilityState`].
pub const RESPONSIBILITY_STATE_SCHEMA_VERSION: u32 = 1;
/// Longest goal or success condition, in bytes.
pub const MAX_RESPONSIBILITY_TEXT_BYTES: usize = 2048;
/// Minutes in a day, the bound of a quiet-hours minute.
pub const MINUTES_PER_DAY: u16 = 1440;

/// What starts a run. Kebab-case tag on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ResponsibilityTrigger {
    /// A schedule rule the engine holds.
    Schedule { rule_id: String, rule_revision: u64 },
    /// A signal rule (a mail, a check's finding) the engine holds.
    Signal { rule_id: String, rule_revision: u64 },
    /// Only when the person or the accountable agent starts it.
    Manual,
}

/// What a responsibility may spend. Every field is a ceiling; `None` means the host's default applies.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponsibilityBudget {
    pub runs_per_day: Option<u32>,
    pub seconds_per_run: Option<u64>,
    pub calls_per_run: Option<u64>,
    /// Money ceiling in minor units of `currency`. A spend still needs its own approval or mandate.
    pub spend_minor_units: Option<u64>,
    pub currency: Option<String>,
}

/// Hours in which nothing is started and nobody is notified, in the person's own time zone. The window
/// may cross midnight (`start_minute` greater than `end_minute`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuietHours {
    /// Minutes after local midnight, `0..1440`.
    pub start_minute: u16,
    /// Minutes after local midnight, `0..1440`. Equal to `start_minute` means the whole day.
    pub end_minute: u16,
    /// IANA time zone name.
    pub timezone: String,
}

impl QuietHours {
    pub fn validate(&self) -> Result<(), ResponsibilityError> {
        if self.start_minute >= MINUTES_PER_DAY || self.end_minute >= MINUTES_PER_DAY {
            return Err(ResponsibilityError::QuietMinutes);
        }
        check_id("timezone", &self.timezone)?;
        Ok(())
    }

    /// Whether the local minute of day `minute` (`0..1440`) is quiet.
    pub fn contains(&self, minute: u16) -> bool {
        if self.start_minute == self.end_minute {
            true
        } else if self.start_minute < self.end_minute {
            minute >= self.start_minute && minute < self.end_minute
        } else {
            minute >= self.start_minute || minute < self.end_minute
        }
    }
}

/// Where a responsibility stands. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResponsibilityState {
    /// Written, not yet accepted by the person.
    Proposed,
    /// Running on its trigger.
    Active,
    /// Held by the person or by a budget stop. Nothing starts.
    Paused,
    /// The success condition was met. Final.
    Fulfilled,
    /// Withdrawn. Final.
    Retired,
}

impl ResponsibilityState {
    pub const fn is_final(self) -> bool {
        matches!(
            self,
            ResponsibilityState::Fulfilled | ResponsibilityState::Retired
        )
    }
}

/// Whether a responsibility may move from `from` to `to`.
pub const fn is_legal_responsibility_transition(
    from: ResponsibilityState,
    to: ResponsibilityState,
) -> bool {
    use ResponsibilityState::*;
    matches!(
        (from, to),
        (Proposed, Active | Retired)
            | (Active, Paused | Fulfilled | Retired)
            | (Paused, Active | Retired)
    )
}

/// Why a responsibility record is refused.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ResponsibilityError {
    #[error("{0}")]
    Id(#[from] IdError),
    #[error("goal and success_condition must be 1 to 2048 bytes")]
    Text,
    #[error("quiet-hours minutes must be below 1440")]
    QuietMinutes,
    #[error("a trigger rule_revision must be at least 1")]
    Revision,
    #[error("a spend ceiling needs a currency")]
    Currency,
    #[error("illegal responsibility transition from {from:?} to {to:?}")]
    Transition {
        from: ResponsibilityState,
        to: ResponsibilityState,
    },
}

/// A standing duty. `revision` rises on every change, so a run can be tied to the exact record it started under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Responsibility {
    pub schema_version: u32,
    pub responsibility_id: String,
    pub revision: u64,
    pub scope: PersonScope,
    /// The one agent accountable for it (a primary agent or a specialist).
    pub accountable_agent: String,
    pub goal: String,
    /// How the agent and the person tell it is done.
    pub success_condition: String,
    pub trigger: ResponsibilityTrigger,
    pub budget: ResponsibilityBudget,
    pub quiet_hours: Option<QuietHours>,
    pub state: ResponsibilityState,
    /// The one owner computer, when the duty includes unattended work that cannot be undone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<OwnerComputer>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl Responsibility {
    pub fn validate(&self) -> Result<(), ResponsibilityError> {
        check_id("responsibility_id", &self.responsibility_id)?;
        check_id("accountable_agent", &self.accountable_agent)?;
        self.scope.validate()?;
        for text in [&self.goal, &self.success_condition] {
            if text.trim().is_empty() || text.len() > MAX_RESPONSIBILITY_TEXT_BYTES {
                return Err(ResponsibilityError::Text);
            }
        }
        match &self.trigger {
            ResponsibilityTrigger::Schedule {
                rule_id,
                rule_revision,
            }
            | ResponsibilityTrigger::Signal {
                rule_id,
                rule_revision,
            } => {
                check_id("rule_id", rule_id)?;
                if *rule_revision == 0 {
                    return Err(ResponsibilityError::Revision);
                }
            }
            ResponsibilityTrigger::Manual => {}
        }
        if self.budget.spend_minor_units.is_some() {
            match &self.budget.currency {
                Some(currency) => check_id("currency", currency)?,
                None => return Err(ResponsibilityError::Currency),
            }
        }
        if let Some(quiet) = &self.quiet_hours {
            quiet.validate()?;
        }
        if let Some(owner) = &self.owner {
            owner.validate()?;
        }
        Ok(())
    }

    /// Moves to `to` after the table allows it and raises the revision.
    pub fn transition(
        &mut self,
        to: ResponsibilityState,
        now_ms: u64,
    ) -> Result<(), ResponsibilityError> {
        if !is_legal_responsibility_transition(self.state, to) {
            return Err(ResponsibilityError::Transition {
                from: self.state,
                to,
            });
        }
        self.state = to;
        self.revision += 1;
        self.updated_at_ms = now_ms;
        Ok(())
    }

    /// Whether a run may start at the local minute of day `minute`: active and outside quiet hours.
    pub fn may_start(&self, minute: u16) -> bool {
        self.state == ResponsibilityState::Active
            && !self
                .quiet_hours
                .as_ref()
                .is_some_and(|q| q.contains(minute))
    }
}
