//! Allow skips the card only for a sender that proved its key. One that merely names an allowed
//! device's fingerprint is still asked about.
//! One test in a file of its own: the identity a process presents is process-wide.
#![cfg(feature = "transport")]

#[path = "../support/mod.rs"]
mod support;

use std::time::Duration;

use rightkit_send::{Identity, TrustState, net, proto};
use serde_json::json;
use support::{Scratch, start};

#[test]
fn an_allowed_fingerprint_claimed_without_its_key_is_still_asked_about() {
    let scratch = Scratch::new();
    let me = Identity::generate("e2e").expect("own identity");
    let allowed = Identity::generate("allowed").expect("allowed identity");
    let stranger = Identity::generate("stranger").expect("stranger identity");
    let service = start(&scratch.0, &me);
    service
        .set_trust(&allowed.fingerprint, TrustState::Allow)
        .expect("trust");
    net::set_client_identity(&stranger);

    let own = service.snapshot().fingerprint;
    let port = service.bound_port();
    let request = json!({
        "info": { "alias": "allowed", "fingerprint": allowed.fingerprint },
        "files": { "f": { "id": "f", "fileName": "a.bin", "size": 3 } },
    })
    .to_string();
    std::thread::scope(|scope| {
        let sending = scope.spawn(|| {
            let to = net::Endpoint {
                ip: std::net::IpAddr::from([127, 0, 0, 1]),
                port,
                https: true,
                fingerprint: &own,
            };
            net::request_json(
                to,
                "POST",
                &format!("{}/prepare-upload", proto::API),
                Some(request.as_bytes()),
                Duration::from_secs(30),
            )
            .expect("an answer")
        });
        // The owner declines the card, if one is raised.
        for _ in 0..400 {
            if sending.is_finished() {
                break;
            }
            if let Some(card) = service.snapshot().incoming.first() {
                service.respond(&card.id, false);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let status = sending.join().expect("sender").status;
        assert_ne!(status, 200, "files were accepted without asking");
    });
    service.stop();
}
