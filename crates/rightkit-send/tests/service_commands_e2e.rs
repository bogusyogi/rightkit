//! End to end: a real `Service` (generated TLS identity, real loopback listener on port 0, real trust file)
//! driven through the JSON command surface a host's webview uses (`commands::invoke`).
//!
//! It proves the snapshot names the service's own identity, that a trust decision and a label set
//! through the commands are listed back, that both survive a restart of the service on the same
//! trust file, that forgetting removes the device, and that an unknown command is refused.
//! Two services on one computer cannot exchange files: the crate ignores devices heard from its
//! own addresses, loopback included.
#![cfg(feature = "transport")]

use rightkit_send::{Identity, Service, commands};
use serde_json::{Value, json};

mod support;
use support::{Scratch, start};

/// The trust entry for `fingerprint` from `trustList`, if listed.
fn listed(service: &Service, fingerprint: &str) -> Option<Value> {
    let list = commands::invoke(service, "trustList", &json!({})).expect("trustList");
    list.as_array()
        .expect("trustList is an array")
        .iter()
        .find(|e| {
            e["fingerprint"]
                .as_str()
                .is_some_and(|f| f.eq_ignore_ascii_case(fingerprint))
        })
        .cloned()
}

#[test]
fn trust_set_through_the_commands_survives_a_restart() {
    let scratch = Scratch::new();
    let me = Identity::generate("e2e").expect("own identity");
    let other = Identity::generate("other").expect("other identity");

    let service = start(&scratch.0, &me);
    assert_eq!(service.snapshot().fingerprint, me.fingerprint);
    assert_ne!(service.bound_port(), 0, "the listener is bound");

    commands::invoke(
        &service,
        "trustSet",
        &json!({ "fingerprint": other.fingerprint, "state": "allow" }),
    )
    .expect("trustSet");
    commands::invoke(
        &service,
        "trustLabel",
        &json!({ "fingerprint": other.fingerprint, "label": "Desk" }),
    )
    .expect("trustLabel");
    let entry = listed(&service, &other.fingerprint).expect("listed after trustSet");
    assert_eq!(entry["label"], "Desk");
    service.stop();
    assert!(
        scratch.0.join("trust.json").exists(),
        "the trust decision is written to the trust file"
    );

    let again = start(&scratch.0, &me);
    let entry = listed(&again, &other.fingerprint).expect("still listed after a restart");
    assert_eq!(entry["label"], "Desk");

    commands::invoke(
        &again,
        "trustForget",
        &json!({ "fingerprint": other.fingerprint }),
    )
    .expect("trustForget");
    assert!(listed(&again, &other.fingerprint).is_none(), "forgotten");

    assert!(
        commands::invoke(&again, "noSuchCommand", &json!({})).is_err(),
        "an unknown command is refused"
    );
    again.stop();
}
