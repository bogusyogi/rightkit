//! `<verb> <words…>` of the device trust commands read into a request. The host maps the verb to
//! its method and owns the usage text.

use serde_json::{Value, json};

/// Which trust change was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustVerb {
    Set,
    Label,
    Forget,
    Default,
}

/// `set <fingerprint> <state>`, `label <fingerprint> <name>`, `forget <fingerprint>` or
/// `default <state>`, where a state is `allow`, `ask` or `deny`; `None` for anything else.
pub fn trust_request(verb: &str, arguments: &[String]) -> Option<(TrustVerb, Value)> {
    let state_ok = |state: &str| ["allow", "ask", "deny"].contains(&state);
    Some(match (verb, arguments) {
        ("set", [fingerprint, state]) if state_ok(state) => (
            TrustVerb::Set,
            json!({"fingerprint": fingerprint, "state": state}),
        ),
        ("label", [fingerprint, label]) => (
            TrustVerb::Label,
            json!({"fingerprint": fingerprint, "label": label}),
        ),
        ("forget", [fingerprint]) => (TrustVerb::Forget, json!({"fingerprint": fingerprint})),
        ("default", [state]) if state_ok(state) => (TrustVerb::Default, json!({"state": state})),
        _ => return None,
    })
}
