//! Reminders as responsibilities, and the urgent-care guidance.
//!
//! A reminder names who is responsible for it, whose health it is about, the record it refers to (by source
//! id, not by value) and when it is due. What a lock screen or a push service sees is generic until the
//! device is unlocked: [`Reminder::payload`] with [`Lock::Locked`] never contains a medication, a dose or a
//! name.
//!
//! The urgent-care guidance is a fixed text. [`urgent_care_guidance`] takes no context, no grant and no
//! switch and starts no task, so it can be shown at once; nothing waits on an approval for it.

use crate::access::AuthContext;
use crate::action::{authorise_action, Action};
use crate::meta::Scope;
use crate::text::{redacted_debug, IsoDate, Namespace, PersonId, SourceId, Text};
use crate::FlowError;
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The generic title a locked device shows.
pub const GENERIC_TITLE: &str = "Reminder";
/// The generic body a locked device shows.
pub const GENERIC_BODY: &str = "You have something due. Open the app to see it.";

/// Whether the device is unlocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    Locked,
    Unlocked,
}

/// What a notification carries.
#[derive(Clone, PartialEq, Eq)]
pub struct Payload {
    pub title: &'static str,
    pub body: String,
}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Payload(..)")
    }
}

/// A reminder. It is a responsibility: someone is responsible, and it stays open until acknowledged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    pub namespace: Namespace,
    /// Whose health it is about.
    pub subject: PersonId,
    /// Who is responsible for acting on it.
    pub responsible: PersonId,
    /// The record it refers to.
    pub about: SourceId,
    pub label: Text,
    pub schedule: Text,
    pub next_due: IsoDate,
    pub acknowledged_on: Option<IsoDate>,
}

redacted_debug!(Reminder);

/// What the person supplies to create a reminder.
#[derive(Clone, PartialEq, Eq)]
pub struct ReminderSpec {
    pub responsible: PersonId,
    pub about: SourceId,
    pub label: Text,
    pub schedule: Text,
    pub next_due: IsoDate,
}

redacted_debug!(ReminderSpec);

impl Reminder {
    /// Create a reminder for the context's subject. Human-only.
    pub fn create(
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        spec: ReminderSpec,
    ) -> Result<Reminder, FlowError> {
        authorise_action(
            ctx,
            Action::CreateReminder,
            Scope::Medications,
            switches,
            now_ms,
        )?;
        Ok(Reminder {
            namespace: ctx.namespace.clone(),
            subject: ctx.subject.clone(),
            responsible: spec.responsible,
            about: spec.about,
            label: spec.label,
            schedule: spec.schedule,
            next_due: spec.next_due,
            acknowledged_on: None,
        })
    }

    /// Whether it is due on `today` and not yet acknowledged for that due date.
    pub fn is_due(&self, today: &IsoDate) -> bool {
        self.next_due <= *today
            && self
                .acknowledged_on
                .as_ref()
                .is_none_or(|done| *done < self.next_due)
    }

    /// Acknowledge it on `on`. The context must be this reminder's own namespace and subject.
    pub fn acknowledge(
        &mut self,
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        on: IsoDate,
    ) -> Result<(), FlowError> {
        authorise_action(
            ctx,
            Action::CreateReminder,
            Scope::Medications,
            switches,
            now_ms,
        )?;
        if self.namespace != ctx.namespace || self.subject != ctx.subject {
            return Err(FlowError::NotFound);
        }
        self.acknowledged_on = Some(on);
        Ok(())
    }

    /// The notification for this reminder. Locked: the fixed generic text only. Unlocked: the label and the
    /// schedule.
    pub fn payload(&self, lock: Lock) -> Payload {
        match lock {
            Lock::Locked => Payload {
                title: GENERIC_TITLE,
                body: GENERIC_BODY.to_owned(),
            },
            Lock::Unlocked => Payload {
                title: GENERIC_TITLE,
                body: format!("{}: {}", self.label.as_str(), self.schedule.as_str()),
            },
        }
    }
}

/// A fixed urgent-care message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UrgentGuidance {
    pub heading: &'static str,
    pub text: &'static str,
}

/// The urgent-care guidance, shown at once. It says to seek urgent help and says nothing about what a
/// symptom or a value means.
pub fn urgent_care_guidance() -> UrgentGuidance {
    UrgentGuidance {
        heading: "Need urgent help?",
        text: "If this might be an emergency, call your local emergency number now or go to the nearest emergency department. This app does not diagnose or advise on treatment.",
    }
}
