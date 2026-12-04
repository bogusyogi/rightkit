//! The authentication context. Every read and write takes one. The host builds it from the authenticated transport
//! (R4 `08` section 4); nothing a model supplies reaches it. It has no `Deserialize`, no `Serialize` and no `Default`,
//! so a person id or scope inside model-supplied JSON cannot become one, and its `Debug` prints nothing.

use crate::ids::{NamespaceId, PersonId, PrincipalId, Purpose};
use crate::surface::Verb;
use rightkit_profile::Area;
use std::fmt;

/// Where the result goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Destination {
    /// The person's own trusted surface.
    LocalSurface,
    /// An audience-bound brokered view of a share.
    BrokeredView,
    /// A derived record a share created in the recipient's namespace.
    DerivedRecord,
    /// A household's shared namespace.
    HouseholdShared,
    /// A model route. No share in this crate may name it.
    ModelRoute,
}

/// What the transport proved.
pub struct ContextParts {
    /// The authenticated human principal.
    pub actor: PrincipalId,
    /// The agent acting for the actor, if any. An agent never calls a human-only or internal verb.
    pub agent: Option<PrincipalId>,
    pub namespace: NamespaceId,
    pub subject: PersonId,
    pub scope: Area,
    pub purpose: Purpose,
    pub operation: Verb,
    pub destination: Destination,
    /// The consent revision the transport verified for this exact request.
    pub consent_revision: u64,
    /// The grant revision the transport verified for this exact request.
    pub grant_revision: u64,
    /// Unix milliseconds after which the context is void.
    pub expires_at_ms: i64,
}

/// Built by the host from the authenticated transport, never from a model's arguments.
pub struct AuthContext {
    parts: ContextParts,
}

impl AuthContext {
    /// Binds what the transport proved. Only the host's transport layer calls this.
    pub fn from_transport(parts: ContextParts) -> Self {
        Self { parts }
    }

    pub fn actor(&self) -> &PrincipalId {
        &self.parts.actor
    }

    pub fn agent(&self) -> Option<&PrincipalId> {
        self.parts.agent.as_ref()
    }

    pub fn namespace(&self) -> &NamespaceId {
        &self.parts.namespace
    }

    pub fn subject(&self) -> &PersonId {
        &self.parts.subject
    }

    pub fn scope(&self) -> Area {
        self.parts.scope
    }

    pub fn purpose(&self) -> &Purpose {
        &self.parts.purpose
    }

    pub fn operation(&self) -> Verb {
        self.parts.operation
    }

    pub fn destination(&self) -> Destination {
        self.parts.destination
    }

    pub fn consent_revision(&self) -> u64 {
        self.parts.consent_revision
    }

    pub fn grant_revision(&self) -> u64 {
        self.parts.grant_revision
    }

    pub fn expires_at_ms(&self) -> i64 {
        self.parts.expires_at_ms
    }
}

impl fmt::Debug for AuthContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthContext").finish_non_exhaustive()
    }
}
