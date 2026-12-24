//! `rightkit-text-gate`: the deterministic gate a text passes before it is published.
//!
//! The gate runs the `rightkit-review` text rules and two claim rules over a script, hook or caption
//! against the scope's policy, and turns the findings into pass, hold or block. It calls no model and no
//! network.
//!
//! - A publisher calls [`require_pass`]: `Ok` only on a pass under the latest policy; hold, block and every
//!   error are a [`Refusal`].
//! - Policy is data, stored per scope as immutable numbered revisions ([`put_policy`], [`get_policy`]).
//!   There is no default: a scope with no policy passes nothing.
//! - [`check`] evaluates and may store a verdict record; [`records`] reads them.
//!
//! The host owns the database, its channel and proof tables ([`GateHost`]), the clock, the command
//! surface and every product name ([`GateNames`]).

mod check;
mod error;
mod policy;
mod records;
mod rules;
mod types;

pub use check::{check, require_pass, CheckRequest, REFUSED};
pub use error::{GateError, GatePass, Refusal};
pub use policy::{clean_policy, get_policy, put_policy, SCHEMA};
pub use records::records;
pub use rightkit_social_publish::protocol::Scope;
pub use types::{
    CitedProof, GateCheckOutput, GateClaim, GateHost, GateNames, GatePolicy, GatePolicyBody,
    GatePolicyPutOutput, GateRecord, GateRequired, GateRuleResult,
};
