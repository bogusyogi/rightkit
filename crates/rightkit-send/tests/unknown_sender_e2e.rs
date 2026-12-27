//! End to end: a certificate alone does not make a sender known; the owner's Allow does.
//! One test in a file of its own: the identity a process presents is process-wide.
#![cfg(feature = "transport")]

mod support;

use rightkit_send::{Identity, Policy, Service, TrustState, net, proto};
use serde_json::{Value, json};
use support::{Scratch, start};

/// One request from `sender` to `service`, as another device makes it.
fn post(service: &Service, target: &str, body: &[u8]) -> net::Reply {
    let me = service.snapshot().fingerprint;
    let to = net::Endpoint {
        ip: std::net::IpAddr::from([127, 0, 0, 1]),
        port: service.bound_port(),
        https: true,
        fingerprint: &me,
    };
    let target = format!("{}{target}", proto::API);
    net::request_json(
        to,
        "POST",
        &target,
        Some(body),
        std::time::Duration::from_secs(20),
    )
    .expect("an answer")
}

fn ask(service: &Service, sender: &Identity, file: Value) -> net::Reply {
    let request = json!({
        "info": { "alias": "sender", "fingerprint": sender.fingerprint },
        "files": { "f": file },
    });
    post(service, "/prepare-upload", request.to_string().as_bytes())
}

#[test]
fn a_certificate_does_not_lift_the_limits_until_the_owner_allows_the_device() {
    let scratch = Scratch::new();
    let me = Identity::generate("e2e").expect("own identity");
    let sender = Identity::generate("sender").expect("sender identity");
    let service = start(&scratch.0, &me);
    net::set_client_identity(&sender);

    let too_much = Policy::default().unproven_max_bytes + 1;
    let file = json!({ "id": "f", "fileName": "a.bin", "size": too_much });
    assert_eq!(ask(&service, &sender, file.clone()).status, 413);

    service
        .set_trust(&sender.fingerprint, TrustState::Allow)
        .expect("trust");
    assert_eq!(ask(&service, &sender, file).status, 200);
    service.stop();
}
