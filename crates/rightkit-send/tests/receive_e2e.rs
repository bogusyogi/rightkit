//! End to end: a sender with a certificate of its own calls a real `Service` over its loopback port. A
//! failed upload does not block the next request, and a text over the limit is refused whole.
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
fn a_failed_upload_does_not_block_the_next_and_a_long_text_is_refused() {
    let scratch = Scratch::new();
    let me = Identity::generate("e2e").expect("own identity");
    let sender = Identity::generate("sender").expect("sender identity");
    let service = start(&scratch.0, &me);
    // A service presents its own identity when it calls out; from here on this process is the sender.
    net::set_client_identity(&sender);
    service
        .set_trust(&sender.fingerprint, TrustState::Allow)
        .expect("trust");

    let file = json!({ "id": "f", "fileName": "a.bin", "size": 3, "sha256": "00" });
    let accepted = ask(&service, &sender, file.clone());
    assert_eq!(accepted.status, 200);
    let session: Value = serde_json::from_slice(&accepted.body).expect("a session");
    let target = format!(
        "/upload?sessionId={}&fileId=f&token={}",
        session["sessionId"].as_str().expect("an id"),
        session["files"]["f"].as_str().expect("a token"),
    );
    assert_eq!(post(&service, &target, b"abc").status, 422);
    assert_eq!(ask(&service, &sender, file).status, 200);
    service.stop();

    let service = start(&scratch.0, &me);
    net::set_client_identity(&sender);
    let text = |length: usize| {
        let preview = "x".repeat(length);
        json!({ "id": "f", "fileName": "t.txt", "fileType": "text/plain", "preview": preview })
    };
    let most = Policy::default().max_message_chars;
    assert_eq!(ask(&service, &sender, text(most + 1)).status, 413);
    assert!(service.snapshot().transfers.is_empty());
    assert_eq!(ask(&service, &sender, text(most)).status, 204);
    service.stop();
}
