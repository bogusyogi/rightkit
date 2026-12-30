//! "If ssh is connected, it doesn't pass through Cloudflare": the device link while its path is direct, then ssh,
//! then the device link over a relay, then the mailbox. A refusal ends it wherever it happens.

#![cfg(all(unix, feature = "test-overrides"))]

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rightkit_chat_bridge_adapters::chat::links::{Link, Mailbox, post_traced_inner, set_mailbox};
use rightkit_chat_bridge_adapters::chat::mesh::{MeshChat, MeshFailure, MeshPeer, set_provider};
use rightkit_chat_bridge_adapters::chat::{Envelope, Store};
use serde_json::{Value, json};

#[derive(Default)]
struct Mesh {
    relayed: AtomicBool,
    down: AtomicBool,
    calls: AtomicUsize,
}

impl MeshChat for Mesh {
    fn peers(&self) -> Vec<MeshPeer> {
        vec![MeshPeer {
            device_id: "abc".into(),
            name: "other".into(),
        }]
    }
    fn relayed(&self, _: &str) -> bool {
        self.relayed.load(Ordering::SeqCst)
    }
    fn call(&self, _: &str, _: &str, _: Value) -> Result<Value, MeshFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.down.load(Ordering::SeqCst) {
            return Err(MeshFailure::new("host_unreachable", "asleep", false));
        }
        Ok(json!({"status": "delivered", "via": "mesh"}))
    }
}

#[derive(Default)]
struct Waiting(Mutex<usize>);

impl Mailbox for Waiting {
    fn leave(&self, _: &Link, env: &Envelope) -> Option<Value> {
        *self.0.lock().ok()? += 1;
        Some(json!({"msg_id": env.id, "status": "held"}))
    }
}

#[test]
fn ssh_goes_before_a_relay_and_a_refusal_ends_it() {
    let dir = std::env::temp_dir().join(format!("chat-order-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let how = dir.join("how");
    let ran = dir.join("ran");
    let ssh = dir.join("ssh.sh");
    let script = format!(
        r#"#!/bin/sh
echo x >> '{ran}'
case "$(cat '{how}')" in
  up) echo '{{"status":"delivered","via":"ssh"}}' ;;
  down) echo 'ssh: connect to host other port 22: Connection refused' >&2; exit 255 ;;
  denied) echo 'other: Permission denied (publickey).' >&2; exit 255 ;;
esac
"#,
        ran = ran.display(),
        how = how.display()
    );
    std::fs::write(&ssh, script).unwrap_or_else(|e| panic!("{e}"));
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    // SAFETY: this file has one test, so no other thread reads the environment.
    unsafe { std::env::set_var("RIGHTKIT_CHAT_SSH", &ssh) };

    let store = Store::new(&dir.join("chat"));
    std::fs::create_dir_all(store.root()).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(
        store.root().join("links.json"),
        json!([{"device": "other", "ssh": "other-host", "pulse": "pulse"}]).to_string(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mesh = Arc::new(Mesh::default());
    let mailbox = Arc::new(Waiting::default());
    set_provider(mesh.clone());
    set_mailbox(mailbox.clone());
    let link = Link {
        device: "other".into(),
        ssh: "mesh:abc".into(),
        ..Link::default()
    };
    let env: Envelope = serde_json::from_value(json!({
        "v": 1, "id": "00000000-0000-4000-8000-000000000002", "ts": 1,
        "from": {"device": "here", "session": "s", "name": "n", "harness": "claude"},
        "to": {"device": "other", "session": "t"}, "body": "made up"
    }))
    .unwrap_or_else(|e| panic!("{e}"));

    // (relayed, mesh down, ssh) -> (status or "error", last way, mesh calls, ssh runs, mailbox)
    for (relayed, down, state, want, way, meshed, sshed, left) in [
        (false, false, "up", "delivered", "device link", 1, 0, 0),
        (true, false, "up", "delivered", "ssh", 0, 1, 0),
        (true, false, "down", "delivered", "device link", 1, 1, 0),
        (false, true, "up", "delivered", "ssh", 1, 1, 0),
        (false, true, "down", "held", "mailbox", 1, 1, 1),
        (true, true, "down", "held", "mailbox", 1, 1, 1),
        (true, false, "denied", "error", "ssh", 0, 1, 0),
    ] {
        mesh.relayed.store(relayed, Ordering::SeqCst);
        mesh.down.store(down, Ordering::SeqCst);
        mesh.calls.store(0, Ordering::SeqCst);
        *mailbox.0.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        std::fs::write(&how, state).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(&ran, "").unwrap_or_else(|e| panic!("{e}"));
        let case = format!("relayed {relayed}, mesh down {down}, ssh {state}");

        let (answer, trace) = post_traced_inner(Some(&store), &link, &env, None);
        let status = match &answer {
            Ok(a) => a["status"].as_str().unwrap_or("").to_string(),
            Err(_) => "error".to_string(),
        };
        assert_eq!(status, want, "{case}: {answer:?}");
        assert_eq!(trace.transport, way, "{case}");
        assert_eq!(
            mesh.calls.load(Ordering::SeqCst),
            meshed,
            "{case}: mesh calls"
        );
        let runs = std::fs::read_to_string(&ran)
            .unwrap_or_default()
            .lines()
            .count();
        assert_eq!(runs, sshed, "{case}: ssh runs");
        assert_eq!(
            *mailbox.0.lock().unwrap_or_else(|e| e.into_inner()),
            left,
            "{case}: mailbox"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
