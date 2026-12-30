//! The mailbox is the way after every direct one, and never after a refusal.

use std::sync::{Arc, Mutex};

use rightkit_chat_bridge_adapters::chat::Envelope;
use rightkit_chat_bridge_adapters::chat::links::{Link, Mailbox, post_traced_inner, set_mailbox};
use rightkit_chat_bridge_adapters::chat::mesh::{MeshChat, MeshFailure, MeshPeer, set_provider};
use serde_json::{Value, json};

struct Mesh(Mutex<MeshFailure>);

impl MeshChat for Mesh {
    fn peers(&self) -> Vec<MeshPeer> {
        Vec::new()
    }
    fn call(&self, _: &str, _: &str, _: Value) -> Result<Value, MeshFailure> {
        Err(self
            .0
            .lock()
            .map(|f| f.clone())
            .unwrap_or_else(|e| e.into_inner().clone()))
    }
}

#[derive(Default)]
struct Box_(Mutex<Vec<String>>);

impl Mailbox for Box_ {
    fn leave(&self, _: &Link, env: &Envelope) -> Option<Value> {
        self.0.lock().ok()?.push(env.id.clone());
        Some(json!({"msg_id": env.id, "status": "held"}))
    }
}

#[test]
fn a_message_waits_in_the_mailbox_only_when_no_direct_way_was_reached() {
    let mesh = Arc::new(Mesh(Mutex::new(MeshFailure::new(
        "host_unreachable",
        "asleep",
        false,
    ))));
    let mailbox = Arc::new(Box_::default());
    set_provider(mesh.clone());
    set_mailbox(mailbox.clone());
    let link = Link {
        device: "other".into(),
        ssh: "mesh:abc".into(),
        ..Link::default()
    };
    let env: Envelope = serde_json::from_value(json!({
        "v": 1, "id": "00000000-0000-4000-8000-000000000001", "ts": 1,
        "from": {"device": "here", "session": "s", "name": "n", "harness": "claude"},
        "to": {"device": "other", "session": "t"}, "body": "made up"
    }))
    .unwrap_or_else(|e| panic!("{e}"));

    let (answer, trace) = post_traced_inner(None, &link, &env, None);
    assert_eq!(
        answer
            .ok()
            .and_then(|a| a["status"].as_str().map(str::to_owned)),
        Some("held".into())
    );
    assert_eq!(trace.transport, "mailbox");

    for failure in [
        // A refusal is terminal.
        MeshFailure::new("not_granted", "no", false),
        MeshFailure::new("revoked", "removed", false),
        // It may have arrived: a second way could deliver it twice.
        MeshFailure::new("request_failed", "no answer", true),
    ] {
        *mesh.0.lock().unwrap_or_else(|e| e.into_inner()) = failure.clone();
        let (answer, trace) = post_traced_inner(None, &link, &env, None);
        assert_ne!(trace.transport, "mailbox", "{}", failure.code);
        assert_ne!(
            answer
                .ok()
                .and_then(|a| a["status"].as_str().map(str::to_owned)),
            Some("held".into())
        );
    }
    assert_eq!(mailbox.0.lock().map(|sent| sent.len()).ok(), Some(1));
}
