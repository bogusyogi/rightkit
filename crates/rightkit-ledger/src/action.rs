//! The verbs that are not reads. Every one is human-only: a model caller, or a caller whose destination is a
//! model route, is refused with the same [`Denial`] a read gets, and the caller sees only
//! [`crate::FlowError::NotFound`]. The read verbs are [`crate::Verb`]; together they are every operation this
//! crate has. None of them pays, transfers or trades (C56): there is no such variant, and a read grant is not
//! a payment mandate, so the payment broker has nothing here to inherit.

use crate::access::{AuthContext, Caller, Denial, Destination, Exposure};
use crate::meta::Scope;
use rightkit_profile::{Area, Switches};
use serde::{Deserialize, Serialize};

/// An operation that creates, changes or removes something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// The person stages and publishes a statement.
    ImportStatement,
    /// The person records a co-owner's authority for a joint account.
    RecordCoOwnerAuthority,
    /// The person erases a record and everything derived from it.
    Erase,
}

impl Action {
    pub const ALL: [Action; 3] = [
        Action::ImportStatement,
        Action::RecordCoOwnerAuthority,
        Action::Erase,
    ];

    /// How the action may be reached. A new variant must be placed here on purpose.
    pub fn exposure(self) -> Exposure {
        match self {
            Action::ImportStatement | Action::RecordCoOwnerAuthority | Action::Erase => {
                Exposure::HumanOnly
            }
        }
    }

    /// The actions a model may be given as tools. Always empty: a Class A scan can assert it.
    pub fn model_tools() -> Vec<Action> {
        Action::ALL
            .into_iter()
            .filter(|action| action.exposure() == Exposure::ModelTool)
            .collect()
    }
}

/// Decide an action at the context level. The context is the host-built one (the same type a read takes);
/// its `operation` field names a read and is not consulted here, the `action` and `scope` are. Deny wins.
/// Books are checked by the caller of this function against the record or statement it touches.
pub fn authorise_action(
    ctx: &AuthContext,
    action: Action,
    scope: Scope,
    switches: Switches,
    now_ms: i64,
) -> Result<(), Denial> {
    if now_ms >= ctx.expires_at_ms {
        return Err(Denial::Expired);
    }
    if !ctx.consent_active {
        return Err(Denial::ConsentInactive);
    }
    if ctx.denied.contains(&scope) {
        return Err(Denial::ScopeDenied);
    }
    if !ctx.scopes.contains(&scope) {
        return Err(Denial::ScopeNotGranted);
    }
    let reachable = match action.exposure() {
        Exposure::HumanOnly => ctx.caller == Caller::Human,
        Exposure::ModelTool => true,
        Exposure::Internal => ctx.caller != Caller::Model,
    };
    if !reachable || ctx.destination == Destination::ModelRoute {
        return Err(Denial::VerbNotExposed);
    }
    if !switches.allows(Area::Money.floor()) {
        return Err(Denial::SwitchOff);
    }
    Ok(())
}
