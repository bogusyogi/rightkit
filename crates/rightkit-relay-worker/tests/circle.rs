//! The built Worker with a circle: who may use the relay is the owner's signed roster.

use std::io::{BufRead, BufReader, Lines, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer, SigningKey};
use rightkit_circle_list::EndpointStatement;
use rightkit_vault_sync::{Action, DeviceKeys, RosterEntry};
use sha2::{Digest, Sha256};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

#[path = "../../rightkit-circle-list/tests/support/roster.rs"]
mod support;
use support::{append, owner, Owner, ACCOUNT};

const APP: &str = "app_test";
const WAIT: Duration = Duration::from_secs(5);
/// Past the relay's once-a-minute check.
const CHECK_WAIT: Duration = Duration::from_secs(90);

/// An iroh endpoint: its own key, not a signing key of the roster.
struct Endpoint(SigningKey);

impl Endpoint {
    fn new() -> Endpoint {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed).unwrap();
        Endpoint(SigningKey::from_bytes(&seed))
    }

    fn key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }
}

struct Relay {
    child: Child,
    orders: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    host: String,
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn said(lines: &mut Lines<BufReader<ChildStdout>>, words: &str) -> String {
    lines
        .map_while(Result::ok)
        .inspect(|line| println!("{line}"))
        .find_map(|line| Some(line.split_once(words)?.1.to_owned()))
        .unwrap_or_else(|| panic!("the server says {words}"))
}

impl Relay {
    fn start(owner: &Owner, owners: &str) -> Relay {
        let mut relay = Relay::start_with(owner, owners, false);
        relay.list(&owner.list);
        relay
    }

    /// A relay with no list yet, beside the sync Worker when `sync` is set.
    fn start_with(owner: &Owner, owners: &str, sync: bool) -> Relay {
        Relay::start_set(owner, owners, sync, "")
    }

    /// As [`Relay::start_with`], with `CIRCLE_MAX_AGE_SECONDS` set to `age` when it is not empty.
    fn start_set(owner: &Owner, owners: &str, sync: bool, age: &str) -> Relay {
        let vars = serde_json::json!({
            "CIRCLE_MAX_AGE_SECONDS": age,
            "OWNERS": owners,
            "MONTHLY_GB": "50",
            "CIRCLE_ROOT": owner.first.id().as_str(),
            "CIRCLE_ACCOUNT": ACCOUNT,
            "CIRCLE_APP": APP,
            "WITH_SYNC": sync,
        })
        .to_string();
        // The runtime keeps the object's storage under TMPDIR, which the test gives to this process alone.
        let scratch = std::env::temp_dir().join(format!(
            "rk-relay-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&scratch).unwrap();
        let mut child = Command::new("node")
            .env("TMPDIR", &scratch)
            .args(["tests/serve-circle.mjs", &vars])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("node starts");
        let orders = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = said(&mut lines, "Ready on http://");
        Relay {
            child,
            orders,
            lines,
            host: ready.trim().trim_end_matches('/').to_owned(),
        }
    }

    fn order(&mut self, line: &str, answer: &str) {
        self.orders
            .write_all(format!("{line}\n").as_bytes())
            .unwrap();
        said(&mut self.lines, answer);
    }

    /// `owner` lets `endpoints` use the relay, in the signed access list.
    fn grant(&self, owner: &Endpoint, endpoints: &[&Endpoint]) {
        let at = now_ms();
        self.change(owner, endpoints, at, None);
    }

    /// `owner` signs a change to the access list: `endpoints` allowed until `until`, as of `at`.
    fn change(&self, owner: &Endpoint, endpoints: &[&Endpoint], at: i64, until: Option<i64>) {
        let changes: Vec<_> = endpoints
            .iter()
            .map(|e| serde_json::json!({ "id": hex::encode(e.key()), "at": at, "until": until, "allowed": true }))
            .collect();
        let body = serde_json::to_string(&changes).unwrap();
        let digest = hex::encode(Sha256::digest(&body));
        let message = format!("rightkit-relay-access-v1\n{}\n{digest}", self.host);
        let response = ureq::post(format!("http://{}/access", self.host))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(WAIT))
            .build()
            .header("host", &self.host)
            .header("x-relay-key", hex::encode(owner.key()))
            .header(
                "x-relay-signature",
                hex::encode(owner.0.sign(message.as_bytes()).to_bytes()),
            )
            .send(&body)
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
    }

    fn list(&mut self, entries: &[RosterEntry]) {
        let line = serde_json::to_string(entries).unwrap() + "\n";
        self.orders.write_all(line.as_bytes()).unwrap();
        said(&mut self.lines, "Listed");
    }

    fn post(&self, path: &str, body: &str) -> (u16, String) {
        let mut response = ureq::post(format!("http://{}{path}", self.host))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(WAIT))
            .build()
            .send(body)
            .unwrap();
        let status = response.status().as_u16();
        (status, response.body_mut().read_to_string().unwrap())
    }

    fn get(&self, path: &str) -> (u16, String) {
        let mut response = ureq::get(format!("http://{}{path}", self.host))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(WAIT))
            .build()
            .call()
            .unwrap();
        let status = response.status().as_u16();
        (status, response.body_mut().read_to_string().unwrap())
    }

    /// `device` says `endpoint` is its own.
    fn bind(&self, device: &DeviceKeys, endpoint: &Endpoint, number: u64) -> (u16, String) {
        let statement = EndpointStatement::sign(ACCOUNT, device, &endpoint.key(), number);
        self.post("/circle", &serde_json::to_string(&statement).unwrap())
    }

    /// The answer to a sign-in with `endpoint`'s key, and the connection.
    fn join(&self, endpoint: &Endpoint) -> (Vec<u8>, WebSocket<TcpStream>) {
        let mut socket = self.knock(endpoint);
        (read(&mut socket), socket)
    }

    /// A connection that has sent its sign-in and not read the answer.
    fn knock(&self, endpoint: &Endpoint) -> WebSocket<TcpStream> {
        let mut socket = self.socket();
        self.prove(&mut socket, endpoint);
        socket
    }

    /// A connection with its challenge still unread.
    fn socket(&self) -> WebSocket<TcpStream> {
        let mut request = format!("ws://{}/relay", self.host)
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("sec-websocket-protocol", "iroh-relay-v2".parse().unwrap());
        let stream = TcpStream::connect(&self.host).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        tungstenite::client(request, stream).unwrap().0
    }

    fn prove(&self, socket: &mut WebSocket<TcpStream>, endpoint: &Endpoint) {
        let challenge = read(socket);
        let message = blake3::derive_key(
            "iroh-relay handshake v1 challenge signature",
            &challenge[1..],
        );
        let mut auth = vec![1];
        auth.extend(endpoint.key());
        auth.push(64);
        auth.extend(endpoint.0.sign(&message).to_bytes());
        socket.send(Message::binary(auth)).unwrap();
    }

    fn admitted(&self, endpoint: &Endpoint) -> bool {
        let (answer, mut socket) = self.join(endpoint);
        let admitted = answer[0] == 2;
        let _ = socket.close(None);
        while socket.read().is_ok() {}
        admitted
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// The reason the relay closes `socket` with, within `wait`.
fn closed_within(socket: &mut WebSocket<TcpStream>, wait: Duration) -> Option<String> {
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let end = std::time::Instant::now() + wait;
    while std::time::Instant::now() < end {
        match socket.read() {
            Ok(Message::Close(frame)) => return Some(frame.unwrap().reason.to_string()),
            Ok(_) | Err(tungstenite::Error::Io(_)) => {}
            Err(_) => return Some(String::new()),
        }
    }
    None
}

fn read(socket: &mut WebSocket<TcpStream>) -> Vec<u8> {
    loop {
        match socket.read().expect("a frame") {
            Message::Binary(bytes) => return bytes.to_vec(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected {other:?}"),
        }
    }
}

#[test]
fn a_device_on_the_list_is_admitted_by_the_endpoint_it_named_and_owners_no_longer_count() {
    let owner = owner();
    let (named, unnamed, old_owner) = (Endpoint::new(), Endpoint::new(), Endpoint::new());
    let relay = Relay::start(&owner, &hex::encode(old_owner.key()));
    assert_eq!(relay.bind(&owner.second, &named, 1).0, 200);
    assert!(relay.admitted(&named));
    assert!(!relay.admitted(&unnamed));
    assert!(!relay.admitted(&old_owner), "OWNERS no longer counts");
    let health = relay.get("/health").1;
    assert!(health.contains(r#""admission":"circle""#), "{health}");
    assert!(health.contains(r#""moved":true"#), "{health}");
}

#[test]
fn only_a_device_of_the_list_can_name_an_endpoint() {
    let owner = owner();
    let relay = Relay::start(&owner, "");
    let endpoint = Endpoint::new();
    let (status, answer) = relay.bind(&support::keys(), &endpoint, 1);
    assert_eq!(status, 403, "{answer}");
    assert!(!relay.admitted(&endpoint));
    assert_eq!(relay.post("/circle", "not a statement").0, 400);
}

#[test]
fn a_removed_device_loses_its_open_connection() {
    let mut owner = owner();
    let endpoint = Endpoint::new();
    let mut relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.second, &endpoint, 1).0, 200);
    let (answer, mut socket) = relay.join(&endpoint);
    assert_eq!(answer[0], 2);

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    relay.list(&owner.list);
    socket.get_ref().set_read_timeout(Some(CHECK_WAIT)).unwrap();
    let reason = loop {
        match socket.read().expect("the relay closes the connection") {
            Message::Close(frame) => break frame.unwrap().reason.to_string(),
            _ => continue,
        }
    };
    assert_eq!(reason, "access removed");
    sleep(Duration::from_secs(6));
    assert!(!relay.admitted(&endpoint));
}

#[test]
fn a_removed_device_stays_out_even_with_an_access_grant_and_after_a_restart() {
    let mut owner = owner();
    let (admin, earlier, later, guest) = (
        Endpoint::new(),
        Endpoint::new(),
        Endpoint::new(),
        Endpoint::new(),
    );
    let mut relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.first, &admin, 1).0, 200);
    assert_eq!(relay.bind(&owner.second, &earlier, 1).0, 200);
    assert_eq!(relay.bind(&owner.second, &later, 2).0, 200);
    relay.grant(&admin, &[&earlier, &later, &guest]);
    let (answer, mut socket) = relay.join(&later);
    assert_eq!(answer[0], 2);

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    relay.list(&owner.list);
    socket.get_ref().set_read_timeout(Some(CHECK_WAIT)).unwrap();
    loop {
        match socket.read().expect("the relay closes the connection") {
            Message::Close(_) => break,
            _ => continue,
        }
    }
    assert!(
        !relay.admitted(&later),
        "the removed device, though granted"
    );
    assert!(!relay.admitted(&earlier), "an endpoint it named before");
    assert!(relay.admitted(&guest), "another grant still counts");

    relay.order("sleep Relay relay", "Asleep");
    assert!(!relay.admitted(&later), "after a restart");
    relay.order("break", "Broken");
    relay.order("sleep Relay relay", "Asleep");
    assert!(
        !relay.admitted(&later),
        "after a restart with no list to read"
    );
    assert!(!relay.admitted(&earlier));
    assert!(
        !relay.admitted(&guest),
        "with no list to read, a grant lets nobody in"
    );
}

/// One datagram from whoever `from` is to `to`.
fn datagram(to: &Endpoint, text: &str) -> Message {
    let mut frame = vec![4];
    frame.extend(to.key());
    frame.push(0);
    frame.extend(text.as_bytes());
    Message::binary(frame)
}

/// The datagram text that reaches `socket` within a short while.
fn arrives(socket: &mut WebSocket<TcpStream>) -> Option<String> {
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    loop {
        match socket.read() {
            Ok(Message::Binary(bytes)) if bytes.first() == Some(&6) => {
                return Some(String::from_utf8_lossy(&bytes[34..]).into_owned())
            }
            Ok(_) => continue,
            Err(_) => return None,
        }
    }
}

#[test]
fn a_removed_device_that_ignores_the_close_is_served_no_more() {
    let mut owner = owner();
    let (stays, goes) = (Endpoint::new(), Endpoint::new());
    let mut relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.first, &stays, 1).0, 200);
    assert_eq!(relay.bind(&owner.second, &goes, 1).0, 200);
    let (answer, mut receiver) = relay.join(&stays);
    assert_eq!(answer[0], 2);
    let (answer, mut removed) = relay.join(&goes);
    assert_eq!(answer[0], 2);
    removed.send(datagram(&stays, "before")).unwrap();
    assert_eq!(arrives(&mut receiver).as_deref(), Some("before"));

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    relay.list(&owner.list);
    sleep(Duration::from_secs(21));
    // A statement has the list read again and the refused closed. The removed device never reads its close.
    assert_eq!(relay.bind(&owner.first, &stays, 2).0, 200);
    removed.send(datagram(&stays, "after")).unwrap();
    assert_eq!(arrives(&mut receiver), None);
    // Nor after the object slept and found its connections again.
    relay.order("sleep Relay relay", "Asleep");
    removed.send(datagram(&stays, "later")).unwrap();
    assert_eq!(arrives(&mut receiver), None);
}

#[test]
fn a_grant_counts_only_while_the_device_that_signed_it_is_admitted() {
    let mut owner = owner();
    let (first, second, guest) = (Endpoint::new(), Endpoint::new(), Endpoint::new());
    let mut relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.first, &first, 1).0, 200);
    assert_eq!(relay.bind(&owner.second, &second, 1).0, 200);
    relay.grant(&second, &[&guest]);
    assert!(relay.admitted(&guest));

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    relay.list(&owner.list);
    sleep(Duration::from_secs(21));
    assert!(!relay.admitted(&guest), "its signer is removed");
    relay.grant(&first, &[&guest]);
    assert!(relay.admitted(&guest), "granted again by an owner");
}

#[test]
fn a_list_rolled_back_is_refused_after_a_restart_too() {
    let mut owner = owner();
    let (endpoint, other) = (Endpoint::new(), Endpoint::new());
    let mut relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.second, &endpoint, 1).0, 200);
    assert!(relay.admitted(&endpoint));
    let before = owner.list.clone();
    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    relay.list(&owner.list);
    sleep(Duration::from_secs(21));
    assert!(!relay.admitted(&endpoint));

    // The database goes back to the list without the removal, and the object forgets all but its storage.
    relay.list(&before);
    relay.order("sleep Relay relay", "Asleep");
    assert_eq!(relay.bind(&owner.second, &other, 2).0, 403);
    assert!(!relay.admitted(&endpoint));
}

#[test]
fn a_failing_write_does_not_stop_the_check_that_closes_a_removed_device() {
    let mut owner = owner();
    let (stays, goes) = (Endpoint::new(), Endpoint::new());
    let mut relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.first, &stays, 1).0, 200);
    assert_eq!(relay.bind(&owner.second, &goes, 1).0, 200);
    let (_, mut receiver) = relay.join(&stays);
    let (_, mut removed) = relay.join(&goes);
    // The month's count can no longer be written, and there is something to write.
    relay.order("sql DROP TABLE usage", "Ran");
    removed.send(datagram(&stays, "counted")).unwrap();
    assert!(arrives(&mut receiver).is_some());
    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    relay.list(&owner.list);
    // Pings keep the object awake: asleep, it would forget what it had still to write.
    removed
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let started = std::time::Instant::now();
    loop {
        match removed.read() {
            Ok(Message::Close(_)) => break,
            Ok(_) => continue,
            Err(_) => {
                assert!(
                    started.elapsed() < CHECK_WAIT,
                    "the relay closes the removed device's connection"
                );
                let ping = [9, 1, 2, 3, 4, 5, 6, 7, 8];
                receiver.send(Message::binary(ping.to_vec())).unwrap();
            }
        }
    }
}

#[test]
fn devices_that_sign_in_while_the_list_is_first_read_wait_for_it() {
    let owner = owner();
    let (first, second) = (Endpoint::new(), Endpoint::new());
    let mut relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.first, &first, 1).0, 200);
    assert_eq!(relay.bind(&owner.second, &second, 1).0, 200);
    for round in 0..5 {
        relay.order("sleep Relay relay", "Asleep");
        // Both challenges are answered before either answer is read: one sign-in meets the other's read.
        let mut one = relay.socket();
        let mut two = relay.socket();
        relay.prove(&mut one, &first);
        relay.prove(&mut two, &second);
        assert_eq!(read(&mut one)[0], 2, "round {round}");
        assert_eq!(read(&mut two)[0], 2, "round {round}");
    }
}

/// Needs `rightkit-vault-sync-worker` built beside this Worker.
#[test]
fn an_entry_the_sync_worker_stored_itself_is_read_as_it_is() {
    let owner = owner();
    let mut relay = Relay::start_with(&owner, "", true);
    let claim = serde_json::json!({
        "app": APP,
        "entry": RosterEntry::bootstrap(ACCOUNT, &owner.first),
        "worker_auth": {
            "public_key": hex::encode(Endpoint::new().key()),
            "salt": "ab".repeat(16),
            "kdf": {"memory_kib": 65536, "iterations": 3, "lanes": 4},
        },
    });
    relay.order(&format!("claim {claim}"), "Claimed 201");
    let endpoint = Endpoint::new();
    let (status, answer) = relay.bind(&owner.first, &endpoint, 1);
    assert_eq!(status, 200, "{answer}");
    assert!(relay.admitted(&endpoint));
}

#[test]
fn without_a_list_a_connection_is_kept_no_longer_than_the_list_may_be_old() {
    let owner = owner();
    let endpoint = Endpoint::new();
    let mut relay = Relay::start_set(&owner, "", false, "5");
    relay.list(&owner.list);
    assert_eq!(relay.bind(&owner.second, &endpoint, 1).0, 200);
    let (answer, mut socket) = relay.join(&endpoint);
    assert_eq!(answer[0], 2);
    relay.order("break", "Broken");
    relay.order("sleep Relay relay", "Asleep");
    assert_eq!(
        closed_within(&mut socket, CHECK_WAIT).as_deref(),
        Some("access removed")
    );
}

#[test]
fn a_grant_that_has_ended_ends_the_connection_also_without_a_list() {
    let owner = owner();
    let (admin, guest) = (Endpoint::new(), Endpoint::new());
    let mut relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.first, &admin, 1).0, 200);
    relay.change(&admin, &[&guest], now_ms(), Some(now_ms() + 8_000));
    let (answer, mut socket) = relay.join(&guest);
    assert_eq!(answer[0], 2);
    relay.order("break", "Broken");
    relay.order("sleep Relay relay", "Asleep");
    assert_eq!(
        closed_within(&mut socket, CHECK_WAIT).as_deref(),
        Some("access removed")
    );
}

#[test]
fn a_device_that_names_a_new_endpoint_keeps_the_grants_it_signed() {
    let owner = owner();
    let (before, after, guest) = (Endpoint::new(), Endpoint::new(), Endpoint::new());
    let relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.second, &before, 1).0, 200);
    relay.grant(&before, &[&guest]);
    assert!(relay.admitted(&guest));
    assert_eq!(relay.bind(&owner.second, &after, 2).0, 200);
    sleep(Duration::from_secs(6));
    assert!(relay.admitted(&guest));
}

#[test]
fn a_change_as_new_as_the_one_held_makes_nothing_longer() {
    let owner = owner();
    let (admin, guest) = (Endpoint::new(), Endpoint::new());
    let relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.first, &admin, 1).0, 200);
    let at = now_ms();
    relay.change(&admin, &[&guest], at, Some(now_ms() + 4_000));
    relay.change(&admin, &[&guest], at, None);
    sleep(Duration::from_secs(5));
    assert!(!relay.admitted(&guest), "the shorter end wins");
}

#[test]
fn connections_the_relay_closed_do_not_fill_the_places_for_signing_in() {
    let owner = owner();
    let endpoint = Endpoint::new();
    let relay = Relay::start(&owner, "");
    assert_eq!(relay.bind(&owner.second, &endpoint, 1).0, 200);
    let _dead: Vec<_> = (0..32)
        .map(|_| {
            let mut socket = relay.socket();
            socket.send(Message::text("not a sign-in")).unwrap();
            socket
        })
        .collect();
    sleep(Duration::from_secs(1));
    assert!(relay.admitted(&endpoint));
}
