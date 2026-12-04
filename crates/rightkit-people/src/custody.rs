//! Key custody (C58, C57). Each adult's data key is created and kept on that adult's own signed-in device or OS
//! account, never in the owner's circle or key store. This module records where a key lives, never the key: a record
//! is a [`KeyId`], a device, an OS account and a domain. Each sensitive domain has its own key. Recovery is per
//! person: a recovery reference belongs to the one key it is set on, and no household role can reach it.
//!
//! A household owner has no path here: registering a key, opening one and rotating one answer not-found to anyone but
//! the subject (or, for a managed dependent, a live legal guardian). A shared OS account or machine administrator is
//! not something this crate can prevent, so every registration returns [`Notice::SharedOsAccount`] and
//! [`Notice::MachineAdministrator`] for the screen.

use crate::context::AuthContext;
use crate::ids::{DeviceId, KeyId, OsAccountRef, PersonId, RecoveryRef};
use crate::notice::Notice;
use crate::records::{PeopleState, PersonKind};
use crate::refusal::{Denial, Refusal};
use crate::surface::Verb;
use rightkit_profile::Area;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyState {
    Active,
    /// Marked for rotation (a hand-over): it opens nothing new and is retired when its replacement is registered.
    Rotating,
    Retired,
}

/// Where one person's key for one domain lives. No key material, no secret, no path.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRecord {
    pub id: KeyId,
    pub person: PersonId,
    pub domain: Area,
    pub device: DeviceId,
    pub os_account: OsAccountRef,
    pub recovery: Option<RecoveryRef>,
    pub created_at_ms: i64,
    pub state: KeyState,
    pub revision: u64,
}

/// A key as asked for. The person is the context's subject, never a field here.
pub struct KeyDraft {
    pub id: KeyId,
    pub domain: Area,
    pub device: DeviceId,
    pub os_account: OsAccountRef,
    pub recovery: Option<RecoveryRef>,
}

/// What a registration returns: the id and what the screen must say. Nothing about any other person.
pub struct KeyRegistration {
    pub id: KeyId,
    pub notices: &'static [Notice],
}

crate::ids::redacted_debug!(KeyRecord, KeyDraft, KeyRegistration);

const NOTICES: &[Notice] = &[
    Notice::SharedOsAccount,
    Notice::MachineAdministrator,
    Notice::RecoveryPerPerson,
];

fn denied(denial: Denial) -> Refusal {
    Refusal::Denied(denial)
}

impl PeopleState {
    /// Whether the actor may manage keys of the context's subject: the subject themself, or a live legal guardian
    /// of a managed dependent. A household owner, a delegate without guardianship, and an agent are not-found.
    fn key_authority(
        &self,
        ctx: &AuthContext,
        verb: Verb,
        now_ms: i64,
    ) -> Result<PersonId, Refusal> {
        let (principal, person) = self.preflight(ctx, verb, now_ms)?;
        let subject = person.id.clone();
        if principal.person == subject {
            return Ok(subject);
        }
        let (_, guardian) = self.delegate_standing(&subject, &principal.id, now_ms);
        if person.kind == PersonKind::ManagedDependent && guardian {
            Ok(subject)
        } else {
            Err(Refusal::NotFound)
        }
    }

    /// Records a key the subject created on their own device or OS account. One live key per person and domain; a
    /// registration for a domain whose key is marked for rotation retires that key. Returns notices every screen shows.
    pub fn register_key(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        draft: KeyDraft,
    ) -> Result<KeyRegistration, Refusal> {
        let subject = self.key_authority(ctx, Verb::RegisterKey, now_ms)?;
        let live_exists = self.keys.values().any(|k| {
            k.person == subject && k.domain == draft.domain && k.state == KeyState::Active
        });
        if self.keys.contains_key(&draft.id) || live_exists {
            return Err(denied(Denial::Invalid));
        }
        for key in self.keys.values_mut() {
            if key.person == subject
                && key.domain == draft.domain
                && key.state == KeyState::Rotating
            {
                key.state = KeyState::Retired;
                key.revision += 1;
            }
        }
        let id = draft.id.clone();
        self.keys.insert(
            id.clone(),
            KeyRecord {
                id: draft.id,
                person: subject,
                domain: draft.domain,
                device: draft.device,
                os_account: draft.os_account,
                recovery: draft.recovery,
                created_at_ms: now_ms,
                state: KeyState::Active,
                revision: 1,
            },
        );
        Ok(KeyRegistration {
            id,
            notices: NOTICES,
        })
    }

    /// Whether this key may be opened on this device and OS account for this subject: only the recorded home, only an
    /// active key. A second OS account, another device, another person or a rotating key all answer not-found, so the
    /// host opens nothing. This is a decision, not protection against an administrator of the machine.
    pub fn may_open_key(
        &self,
        ctx: &AuthContext,
        now_ms: i64,
        key: &KeyId,
        device: &DeviceId,
        os_account: &OsAccountRef,
    ) -> Result<(), Refusal> {
        let subject = self.key_authority(ctx, Verb::OpenKey, now_ms)?;
        match self.keys.get(key) {
            Some(record)
                if record.person == subject
                    && record.state == KeyState::Active
                    && record.device == *device
                    && record.os_account == *os_account =>
            {
                Ok(())
            }
            _ => Err(Refusal::NotFound),
        }
    }

    /// Marks the subject's active keys for the given domains as rotating. Used by a hand-over; the new key is
    /// registered on the new holder's own device. Returns the keys marked.
    pub(crate) fn mark_rotating(&mut self, subject: &PersonId, domains: &[Area]) -> Vec<KeyId> {
        let mut marked = Vec::new();
        for key in self.keys.values_mut() {
            if key.person == *subject
                && key.state == KeyState::Active
                && domains.contains(&key.domain)
            {
                key.state = KeyState::Rotating;
                key.revision += 1;
                marked.push(key.id.clone());
            }
        }
        marked
    }
}
