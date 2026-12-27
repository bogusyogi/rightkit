use rightkit_mesh::devicelink::DevicePlatform;

use super::*;

const NOW: u64 = 1_800_000_000_000;
const RELAY: &str = "https://relay.example";
const LINK: &str = "0123456789abcdef0123456789abcdef";

fn key(byte: &str) -> String {
    byte.repeat(32)
}

fn device(key: &str, state: Value, guest_until: Option<u64>) -> PairedDevice {
    let guest = guest_until.map(|until| {
        json!({
            "minted_by": "mac", "approved_ms": 1, "lease_expires_ms": until, "idle_ms": u64::MAX / 4,
            "last_seen_ms": 1, "check_code": "",
        })
    });
    serde_json::from_value(json!({
        "schema_version": 2,
        "pairing_id": LINK,
        "device": { "schema_version": 1, "device_id": format!("d-{}", &key[..4]), "platform": "linux", "display_name": null },
        "public_key": key,
        "paired_at_ms": 1,
        "revision": 1,
        "state": state,
        "grants": [],
        "grants_expire_at_ms": null,
        "manage_peers": false,
        "guest": guest,
    }))
    .expect("a paired device")
}

fn active() -> Value {
    json!({ "state": "active" })
}

fn revoked() -> Value {
    json!({ "state": "revoked", "at_ms": 5, "by": "local" })
}

fn send_all(list: &mut AccessList) -> Vec<(String, bool)> {
    let batch = list.unsent();
    list.mark_sent(RELAY, &batch);
    batch.into_iter().map(|e| (e.id, e.allowed)).collect()
}

fn list() -> AccessList {
    let mut list = AccessList::default();
    list.use_relay(RELAY);
    list
}

#[test]
fn a_guest_link_admits_its_keys_and_closing_it_removes_them() {
    let mut list = list();
    list.admit_link(LINK, &key("aa"), NOW + 1_000, NOW);
    list.admit_link(LINK, &key("bb"), NOW + 1_000, NOW);
    assert_eq!(send_all(&mut list), [(key("aa"), true), (key("bb"), true)]);
    list.close_link(LINK, &[], NOW + 1);
    assert_eq!(
        send_all(&mut list),
        [(key("aa"), false), (key("bb"), false)]
    );
    list.follow(&[], NOW + 2);
    assert_eq!(list.entries, []);
}

#[test]
fn closing_a_link_keeps_a_guest_that_was_approved() {
    let far = u64::MAX / 4;
    let mut list = list();
    list.admit_link(LINK, &key("aa"), NOW + 1_000, NOW);
    let devices = [device(&key("aa"), active(), Some(far))];
    list.follow(&devices, NOW + 1);
    list.close_link(LINK, &devices, NOW + 2);
    let batch = list.unsent();
    assert_eq!(
        (batch.len(), batch[0].allowed, batch[0].until),
        (1, true, Some(far))
    );
}

#[test]
fn a_revoked_device_is_removed_and_one_that_paired_again_is_admitted() {
    let mut list = list();
    list.follow(&[device(&key("aa"), active(), None)], NOW);
    assert_eq!(send_all(&mut list), [(key("aa"), true)]);
    let gone = device(&key("aa"), revoked(), None);
    list.follow(std::slice::from_ref(&gone), NOW + 1);
    assert_eq!(send_all(&mut list), [(key("aa"), false)]);
    list.follow(&[gone, device(&key("aa"), active(), None)], NOW + 2);
    assert_eq!(send_all(&mut list), [(key("aa"), true)]);
}

#[test]
fn a_change_made_while_another_is_sent_is_still_sent_and_is_later() {
    let mut list = list();
    list.admit_link(LINK, &key("aa"), NOW + 1_000, NOW);
    let on_the_way = list.unsent();
    list.close_link(LINK, &[], NOW);
    list.mark_sent(RELAY, &on_the_way);
    let next = list.unsent();
    assert_eq!((next.len(), next[0].allowed), (1, false));
    assert!(next[0].at > on_the_way[0].at);
}

#[test]
fn an_unchanged_list_is_sent_once_and_again_to_another_relay() {
    let devices = [device(&key("aa"), active(), None)];
    let mut list = list();
    list.follow(&devices, NOW);
    assert_eq!(send_all(&mut list).len(), 1);
    list.follow(&devices, NOW + 60_000);
    assert_eq!(list.unsent(), []);
    list.use_relay("https://other.example");
    assert_eq!(list.unsent().len(), 1);
}

#[test]
fn the_host_is_the_one_the_relay_sees() {
    for (url, host) in [
        ("https://Relay.Example/", Some("relay.example")),
        ("HTTPS://relay.example:443", Some("relay.example")),
        ("https://relay.example:8443/x", Some("relay.example:8443")),
        ("https://a@relay.example", None),
        ("http://relay.example", None),
        ("https://", None),
    ] {
        assert_eq!(relay_host(url).as_deref(), host, "{url}");
    }
}

/// The Worker's own test checks the same request (`packages/relay-worker/test/relay.test.mjs`).
#[test]
fn the_signed_request_is_the_one_the_relay_worker_checks() {
    let identity = DeviceIdentity::from_seed(&[7; 32], DevicePlatform::Linux, None).expect("key");
    let body = body_of(&[Entry {
        id: key("ab"),
        at: NOW - 100_000_000_000,
        until: None,
        allowed: true,
        pairing: Some(LINK.to_string()),
        sent: false,
    }]);
    assert_eq!(
        (
            identity.public_key_hex().as_str(),
            String::from_utf8(body.clone()).expect("text").as_str(),
            sign_relay_access(&identity, "relay.example", &body).as_str(),
        ),
        (
            "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c",
            r#"[{"allowed":true,"at":1700000000000,"id":"abababababababababababababababababababababababababababababababab","until":null}]"#,
            "a9ff31358bfa5460b4eb632a9ab9138c76ecf24a1d9d98e2563e57b535d8c8ba2b836cb22178e7e32662a5466fb78a04c1748fb6bbedf6c344dbc0e2a4fc9005",
        )
    );
}
