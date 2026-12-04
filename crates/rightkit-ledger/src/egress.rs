//! The model-route egress gate. It is enforced once, here, not per feature: whatever a feature wants to send
//! to a model, embed, cache or trace, it asks [`decide`] or [`choose_route`] first. Default deny.
//!
//! A cloud route needs a switch for the finance data class that records processor, region, retention, the
//! no-training term and the consent revision. Revoking consent changes the revision (or clears the active
//! flag) and the very next call is refused. Embeddings, prompt caches and tool traces persist derived data,
//! so they obey the same switch on any route. A vector index over finance data is refused unless erasure and
//! encryption are both qualified.

use crate::access::AuthContext;
use crate::text::Text;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Where a model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    /// On the person's own device.
    Local,
    /// A processor outside the device.
    Cloud,
}

/// What the route is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteUse {
    /// A model answers from the minimised facts and nothing is kept.
    Completion,
    /// A vector is made from the data.
    Embedding,
    /// A prompt or its answer is cached.
    PromptCache,
    /// A tool call and its result are traced.
    ToolTrace,
}

/// What the person agreed to when they switched the data class on.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EgressTerms {
    pub processor: Text,
    pub region: Text,
    pub retention_days: u32,
    /// The processor's term that it does not train on the data. Without it the switch grants nothing.
    pub no_training: bool,
    pub consent_revision: u64,
}

impl fmt::Debug for EgressTerms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EgressTerms(..)")
    }
}

/// The switch for the finance data class. Off unless the person switched it on with terms.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EgressSwitch {
    terms: Option<EgressTerms>,
}

impl fmt::Debug for EgressSwitch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EgressSwitch(..)")
    }
}

impl EgressSwitch {
    /// The switch as it is until the person turns it on.
    pub fn off() -> EgressSwitch {
        EgressSwitch::default()
    }

    /// The switch turned on with the recorded terms.
    pub fn on(terms: EgressTerms) -> EgressSwitch {
        EgressSwitch { terms: Some(terms) }
    }

    pub fn is_on(&self) -> bool {
        self.terms.is_some()
    }

    pub fn terms(&self) -> Option<&EgressTerms> {
        self.terms.as_ref()
    }
}

/// Why the gate said no. Each has a fixed sentence the specialist can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The data class is switched off.
    SwitchOff,
    /// The switch is off and no local model is available.
    NoLocalModel,
    /// Consent was revoked or changed since the switch was set.
    ConsentChanged,
    /// The recorded terms do not include the no-training term.
    NoTrainingTermMissing,
    /// A vector index was asked for before erasure and encryption are qualified.
    IndexNotQualified,
}

impl Refusal {
    /// What the specialist tells the person. No value, no name.
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::SwitchOff => {
                "Finance data is not switched on for a cloud model, so it was not sent."
            }
            Refusal::NoLocalModel => {
                "Finance data is not switched on for a cloud model and no local model is available, so I cannot help with this."
            }
            Refusal::ConsentChanged => {
                "Your consent for sending finance data to a cloud model changed, so it was not sent."
            }
            Refusal::NoTrainingTermMissing => {
                "The processor's no-training term is not recorded, so finance data was not sent."
            }
            Refusal::IndexNotQualified => {
                "Finance data is not indexed for search until erasure and encryption are qualified."
            }
        }
    }
}

/// Decide one use of one route. A local completion needs no switch; every cloud use, and any use that
/// persists derived data (embedding, prompt cache, tool trace), needs the switch on with the current consent
/// revision and the no-training term.
pub fn decide(
    ctx: &AuthContext,
    switch: &EgressSwitch,
    route: RouteKind,
    usage: RouteUse,
) -> Result<(), Refusal> {
    if route == RouteKind::Local && usage == RouteUse::Completion {
        return Ok(());
    }
    let terms = switch.terms().ok_or(Refusal::SwitchOff)?;
    if !ctx.consent_active || ctx.consent_revision != terms.consent_revision {
        return Err(Refusal::ConsentChanged);
    }
    if !terms.no_training {
        return Err(Refusal::NoTrainingTermMissing);
    }
    Ok(())
}

/// Pick a route for a use: the local one when it can serve, else the cloud one when the switch allows it,
/// else a refusal. With the switch off and no local model the refusal is [`Refusal::NoLocalModel`].
pub fn choose_route(
    ctx: &AuthContext,
    switch: &EgressSwitch,
    local_available: bool,
    usage: RouteUse,
) -> Result<RouteKind, Refusal> {
    if local_available && decide(ctx, switch, RouteKind::Local, usage).is_ok() {
        return Ok(RouteKind::Local);
    }
    match decide(ctx, switch, RouteKind::Cloud, usage) {
        Ok(()) => Ok(RouteKind::Cloud),
        Err(Refusal::SwitchOff) if !local_available => Err(Refusal::NoLocalModel),
        Err(refusal) => Err(refusal),
    }
}

/// Whether erasure and encryption of a vector index have each been qualified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexQualification {
    pub erasure_qualified: bool,
    pub encryption_qualified: bool,
}

/// A vector index over finance data is allowed only when both are qualified.
pub fn vector_index(qualification: IndexQualification) -> Result<(), Refusal> {
    if qualification.erasure_qualified && qualification.encryption_qualified {
        Ok(())
    } else {
        Err(Refusal::IndexNotQualified)
    }
}
