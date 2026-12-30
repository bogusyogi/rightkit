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
        let vars = serde_json::json!({
            "OWNERS": owners,
            "MONTHLY_GB": "50",
            "CIRCLE_ROOT": owner.first.id().as_str(),
            "CIRCLE_ACCOUNT": ACCOUNT,
            "CIRCLE_APP": APP,
        })
        .to_string();
        let mut child = Command::new("node")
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
        let mut relay = Relay {
            child,
            orders,
            lines,
            host: ready.trim().trim_end_matches('/').to_owned(),
        };
        relay.list(&owner.list);
        relay
    }

    fn order(&mut self, line: &str, answer: &str) {
        self.orders
            .write_all(format!("{line}\n").as_bytes())
            .unwrap();
        said(&mut self.lines, answer);
    }

    /// `owner` lets `endpoints` use the relay, in the signed access list.
    fn grant(&self, owner: &Endpoint, endpoints: &[&Endpoint]) {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let changes: Vec<_> = endpoints
            .iter()
            .map(|e| serde_json::json!({ "id": hex::encode(e.key()), "at": at, "until": null, "allowed": true }))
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
        let mut request = format!("ws://{}/relay", self.host)
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("sec-websocket-protocol", "iroh-relay-v2".parse().unwrap());
        let stream = TcpStream::connect(&self.host).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let (mut socket, _) = tungstenite::client(request, stream).unwrap();
        let challenge = read(&mut socket);
        let message = blake3::derive_key(
            "iroh-relay handshake v1 challenge signature",
            &challenge[1..],
        );
        let mut auth = vec![1];
        auth.extend(endpoint.key());
        auth.push(64);
        auth.extend(endpoint.0.sign(&message).to_bytes());
        socket.send(Message::binary(auth)).unwrap();
        (read(&mut socket), socket)
    }

    fn admitted(&self, endpoint: &Endpoint) -> bool {
        let (answer, mut socket) = self.join(endpoint);
        let admitted = answer[0] == 2;
        let _ = socket.close(None);
        while socket.read().is_ok() {}
        admitted
    }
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
    assert!(relay.admitted(&guest));
}
