//! End to end: a real `Service` (generated TLS identity, real loopback listener on port 0, real trust file)
//! driven through the JSON command surface a host's webview uses (`commands::invoke`).
//!
//! It proves the snapshot names the service's own identity, that a trust decision and a label set
//! through the commands are listed back, that both survive a restart of the service on the same
//! trust file, that forgetting removes the device, and that an unknown command is refused.
//! A second test sends to the service over its real port: a failed upload does not block the next
//! request, and a text over the limit is refused whole.
//! Two services on one computer cannot exchange files: the crate ignores devices heard from its
//! own addresses, loopback included.
#![cfg(feature = "transport")]

use rightkit_send::{Config, Identity, Policy, Service, TrustState, commands, net, proto};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rightkit-send-commands-e2e-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create scratch");
        Scratch(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config(root: &Path) -> Config {
    let save_dir = root.join("save");
    std::fs::create_dir_all(&save_dir).expect("create save dir");
    Config {
        product_name: "rightkit-send-e2e".into(),
        alias: "e2e".into(),
        port: 0,
        device_type: "headless".into(),
        device_model: String::new(),
        save_dir,
        trust_path: root.join("trust.json"),
        user_agent: "rightkit-send-e2e".into(),
        quarantine_agent: "rightkit-send-e2e".into(),
        temp_suffix: ".part".into(),
        log_prefix: "e2e:".into(),
        policy: Policy::default(),
    }
}

fn start(root: &Path, identity: &Identity) -> Service {
    Service::start_loopback(config(root), identity.clone(), Arc::new(|_| {}))
        .expect("service starts")
}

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
    net::set_client_identity(&sender);
    let service = start(&scratch.0, &me);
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
