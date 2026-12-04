//! Principal: who submitted or authorized an act. For gateway-origin requests the
//! principal is the gateway's local connection and client id.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Version of the [`Principal`] record. 2: the record may name a `paired-device` kind.
pub const PRINCIPAL_SCHEMA_VERSION: u32 = 2;
/// Vocabulary version for [`PrincipalKind`]. 2: adds `paired-device`.
pub const PRINCIPAL_KIND_SCHEMA_VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub schema_version: u32,
    pub kind: PrincipalKind,
    /// Owner id, relaying chat id, gateway client id, local client id, or paired
    /// device id (`dev_` plus 32 hex), according to `kind`.
    pub subject: String,
    /// Transport connection, present for gateway calls and local IPC clients. For a
    /// paired device it is the `pairing_id`.
    pub connection: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrincipalKind {
    /// The workspace owner (the owner). Authority from his own words or grants.
    Owner,
    /// A chat that relays the owner's request. Its authority is the relayed
    /// provenance in `intent.source`, never the relay itself.
    RelayingChat,
    /// A gateway client call. Authority is the local grant the owner set.
    GatewayClient,
    /// Notch, hub, CLI or another local client attached to the engine.
    LocalClient,
    /// A remote device paired with this one through the device link. A grant holder
    /// (`devicelink` grants, rechecked on every request), never the owner; a policy check
    /// must not treat it as a local client.
    PairedDevice,
}

/// Version of the [`PersonScope`] record.
pub const PERSON_SCOPE_SCHEMA_VERSION: u32 = 1;
/// Version of the [`ConnectorAccount`] record.
pub const CONNECTOR_ACCOUNT_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`ConnectorState`].
pub const CONNECTOR_STATE_SCHEMA_VERSION: u32 = 1;
/// Longest identifier in any contract record, in bytes.
pub const MAX_ID_BYTES: usize = 256;

/// Why an identifier in a contract record is not well formed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum IdError {
    #[error("{0} is empty")]
    Empty(&'static str),
    #[error("{0} is longer than 256 bytes or holds a control character")]
    Malformed(&'static str),
}

/// Checks one identifier: non-blank, at most [`MAX_ID_BYTES`] bytes, no control character.
pub fn check_id(name: &'static str, value: &str) -> Result<(), IdError> {
    if value.trim().is_empty() {
        return Err(IdError::Empty(name));
    }
    if value.len() > MAX_ID_BYTES || value.chars().any(char::is_control) {
        return Err(IdError::Malformed(name));
    }
    Ok(())
}

/// Whose data a record is: the person, and the household when the person belongs to one.
///
/// Every record the contract adds carries one. Isolation by person and household is enforced from
/// the first exposure, so the ids are never inferred from a model's text: the caller takes them from
/// the authenticated context. A household is not a superuser: `household_id` widens nothing by
/// itself, a record's own visibility rule says who may read it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PersonScope {
    pub schema_version: u32,
    pub person_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub household_id: Option<String>,
}

impl PersonScope {
    pub fn new(person_id: impl Into<String>, household_id: Option<String>) -> Self {
        Self {
            schema_version: PERSON_SCOPE_SCHEMA_VERSION,
            person_id: person_id.into(),
            household_id,
        }
    }

    pub fn validate(&self) -> Result<(), IdError> {
        check_id("person_id", &self.person_id)?;
        if let Some(household) = &self.household_id {
            check_id("household_id", household)?;
        }
        Ok(())
    }

    /// Same person (the household is not compared).
    pub fn same_person(&self, other: &PersonScope) -> bool {
        self.person_id == other.person_id
    }

    /// Both name the same household.
    pub fn same_household(&self, other: &PersonScope) -> bool {
        matches!((&self.household_id, &other.household_id), (Some(a), Some(b)) if a == b)
    }
}

/// Where a connected account stands. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectorState {
    /// Consent started; the provider's callback has not been verified.
    Pending,
    /// Consent verified and the account reads or acts with its granted scopes.
    Connected,
    /// Still connected but a recent call failed or was throttled.
    Degraded,
    /// The grant lapsed (token expired or refused); the person must connect again.
    NeedsReconnect,
    /// The work needs a scope the account was not granted; the person must consent to more.
    ScopeUpgradeRequired,
    /// The person or the provider withdrew consent. Nothing runs on this account.
    Revoked,
}

impl ConnectorState {
    /// Whether work may use the account now.
    pub const fn usable(self) -> bool {
        matches!(self, ConnectorState::Connected | ConnectorState::Degraded)
    }
}

/// Whether an account may move from one state to another. Revoked is final: a new consent is a new record.
pub const fn is_legal_connector_transition(from: ConnectorState, to: ConnectorState) -> bool {
    use ConnectorState::*;
    matches!(
        (from, to),
        (Pending, Connected | Revoked)
            | (
                Connected,
                Degraded | NeedsReconnect | ScopeUpgradeRequired | Revoked
            )
            | (
                Degraded,
                Connected | NeedsReconnect | ScopeUpgradeRequired | Revoked
            )
            | (NeedsReconnect, Connected | Revoked)
            | (ScopeUpgradeRequired, Connected | NeedsReconnect | Revoked)
    )
}

/// One connected outside account (mail, calendar, a provider) and its lifecycle: consent, expiry,
/// revocation, scope upgrades and health. Holds handles and scope names, never a token, a secret or a
/// cookie: those stay in the vault.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorAccount {
    pub schema_version: u32,
    pub account_id: String,
    /// The connector's name (for example `google-workspace`), the host's vocabulary.
    pub connector: String,
    pub scope: PersonScope,
    pub state: ConnectorState,
    /// Scopes the provider actually granted. Work is checked against these, not against what was asked.
    pub granted_scopes: Vec<String>,
    /// Scopes asked for in a pending upgrade; empty otherwise.
    #[serde(default)]
    pub requested_scopes: Vec<String>,
    /// Vault handle of the credential, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_handle: Option<String>,
    pub consented_at_ms: Option<u64>,
    /// When the grant lapses, when the provider says.
    pub expires_at_ms: Option<u64>,
    /// Last time a call on the account succeeded.
    pub last_ok_at_ms: Option<u64>,
    pub revoked_at_ms: Option<u64>,
}

impl ConnectorAccount {
    pub fn validate(&self) -> Result<(), IdError> {
        check_id("account_id", &self.account_id)?;
        check_id("connector", &self.connector)?;
        self.scope.validate()
    }

    /// Whether the account may be used at `now_ms` for every scope in `needed`: usable state, not
    /// past `expires_at_ms`, and every scope granted.
    pub fn permits(&self, needed: &[String], now_ms: u64) -> bool {
        self.state.usable()
            && self.expires_at_ms.is_none_or(|expires| now_ms < expires)
            && needed
                .iter()
                .all(|scope| self.granted_scopes.contains(scope))
    }

    /// The state change `expires_at_ms` implies at `now_ms`: a connected account past its expiry needs reconnecting.
    pub fn state_at(&self, now_ms: u64) -> ConnectorState {
        match (self.state.usable(), self.expires_at_ms) {
            (true, Some(expires)) if now_ms >= expires => ConnectorState::NeedsReconnect,
            _ => self.state,
        }
    }
}
