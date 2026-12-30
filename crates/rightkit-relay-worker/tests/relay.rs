//! The built Worker in Cloudflare's local runtime, driven over real sockets by a client that knows
//! the relay protocol.

use std::io::{BufRead, BufReader, Lines, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const WAIT: Duration = Duration::from_secs(5);
/// The request the device link host signs with the seed of 32 bytes 7 (its own test,
/// `crates/rightkit-device-link-host/src/relay_access/tests.rs`, holds the same values).
const HOST_KEY: &str = "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c";
const HOST_BODY: &str = r#"[{"allowed":true,"at":1700000000000,"id":"abababababababababababababababababababababababababababababababab","until":null}]"#;
const HOST_SIGNATURE: &str = "a9ff31358bfa5460b4eb632a9ab9138c76ecf24a1d9d98e2563e57b535d8c8ba2b836cb22178e7e32662a5466fb78a04c1748fb6bbedf6c344dbc0e2a4fc9005";

struct Device(SigningKey);

impl Device {
    fn new() -> Device {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed).unwrap();
        Device(SigningKey::from_bytes(&seed))
    }

    fn key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    fn id(&self) -> String {
        hex::encode(self.key())
    }
}

struct Relay {
    /// Its input takes the order to sleep, and its end stops the server.
    server: Mutex<(Child, Lines<BufReader<ChildStdout>>)>,
    host: String,
    owner: Device,
}

/// One running Worker for the tests that need no limits or sleep of their own.
fn relay() -> &'static Relay {
    static RELAY: OnceLock<Relay> = OnceLock::new();
    RELAY.get_or_init(|| Relay::start("50"))
}

impl Relay {
    fn start(monthly_gb: &str) -> Relay {
        let owner = Device::new();
        let mut child = Command::new("node")
            .args(["tests/serve.mjs", &format!("{},{HOST_KEY}", owner.id())])
            .arg(monthly_gb)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("node starts");
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = said(&mut lines, "Ready on http://");
        Relay {
            server: Mutex::new((child, lines)),
            host: ready.trim().trim_end_matches('/').to_owned(),
            owner,
        }
    }

    fn sleep(&self) {
        let mut server = self.server.lock().unwrap();
        let orders = server.0.stdin.as_mut().unwrap();
        orders.write_all(b"sleep\n").unwrap();
        said(&mut server.1, "Asleep");
    }

    fn join(&self, claimed: &Device, signer: &Device, version: &str) -> Link {
        let host = &self.host;
        let mut request = format!("ws://{host}/relay").into_client_request().unwrap();
        let version = version.parse().unwrap();
        request
            .headers_mut()
            .insert("sec-websocket-protocol", version);
        let stream = TcpStream::connect(host).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let (mut socket, _) = tungstenite::client(request, stream).unwrap();
        let challenge = read(&mut socket);
        assert_eq!(challenge[0], 0);
        let message = blake3::derive_key(
            "iroh-relay handshake v1 challenge signature",
            &challenge[1..],
        );
        let mut auth = vec![1];
        auth.extend(claimed.key());
        auth.push(64);
        auth.extend(signer.0.sign(&message).to_bytes());
        socket.send(Message::binary(auth)).unwrap();
        let answer = read(&mut socket);
        Link { socket, answer }
    }

    fn open(&self, device: &Device) -> Link {
        self.join(device, device, "iroh-relay-v2")
    }

    fn admitted(&self, device: &Device) -> bool {
        let link = self.open(device);
        let admitted = link.answer[0] == 2;
        if admitted {
            link.close();
        }
        admitted
    }

    fn post(&self, key: &str, signature: &str, body: &str, host: &str) -> (u16, String) {
        let mut response = ureq::post(format!("http://{}/access", self.host))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(WAIT))
            .build()
            .header("host", host)
            .header("x-relay-key", key)
            .header("x-relay-signature", signature)
            .send(body)
            .unwrap();
        let status = response.status().as_u16();
        (status, response.body_mut().read_to_string().unwrap())
    }

    fn change_for(&self, host: &str, signer: &Device, list: &Value) -> (u16, String) {
        let body = list.to_string();
        let digest = hex::encode(Sha256::digest(body.as_bytes()));
        let signed = signer
            .0
            .sign(format!("rightkit-relay-access-v1\n{host}\n{digest}").as_bytes());
        self.post(
            &signer.id(),
            &hex::encode(signed.to_bytes()),
            &body,
            &self.host,
        )
    }

    fn change(&self, list: Value) -> (u16, String) {
        self.change_for(&self.host, &self.owner, &list)
    }

    fn guest(&self) -> Device {
        let guest = Device::new();
        assert_eq!(self.change(json!([grant(&guest, now())])).0, 200);
        guest
    }
}

/// What follows `words` on the first line that holds them.
fn said(lines: &mut Lines<BufReader<ChildStdout>>, words: &str) -> String {
    lines
        .map_while(Result::ok)
        .inspect(|line| println!("{line}"))
        .find_map(|line| Some(line.split_once(words)?.1.to_owned()))
        .unwrap_or_else(|| panic!("the server says {words}"))
}

struct Link {
    socket: WebSocket<TcpStream>,
    answer: Vec<u8>,
}

impl Link {
    fn send(&mut self, bytes: Vec<u8>) {
        self.socket.send(Message::binary(bytes)).unwrap();
    }

    fn read(&mut self) -> Vec<u8> {
        read(&mut self.socket)
    }

    fn end(&mut self) -> String {
        loop {
            match self.socket.read().expect("a close") {
                Message::Close(frame) => return frame.unwrap().reason.to_string(),
                _ => continue,
            }
        }
    }

    fn close(mut self) {
        self.socket.close(None).unwrap();
        while self.socket.read().is_ok() {}
    }
}

fn read(socket: &mut WebSocket<TcpStream>) -> Vec<u8> {
    loop {
        match socket.read().expect("a frame") {
            Message::Binary(bytes) => return bytes.to_vec(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("not a frame: {other:?}"),
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn grant(device: &Device, at: u64) -> Value {
    json!({ "id": device.id(), "at": at, "until": null, "allowed": true })
}

fn datagram(to: &Device, text: &str) -> Vec<u8> {
    [&[4][..], &to.key(), &[0], text.as_bytes()].concat()
}

#[test]
fn two_devices_exchange_datagrams_stamped_with_the_real_sender() {
    let (one, two) = (relay().guest(), relay().guest());
    let (mut a, mut b) = (relay().open(&one), relay().open(&two));
    assert_eq!(a.answer, [2]);
    a.send(datagram(&two, "hello"));
    assert_eq!(b.read(), [&[6][..], &one.key(), &[0], b"hello"].concat());
    a.send([&[5][..], &two.key(), &[0, 0, 9], b"batch"].concat());
    assert_eq!(
        b.read(),
        [&[7][..], &one.key(), &[0, 0, 9], b"batch"].concat()
    );
    a.close();
    assert_eq!(b.read(), [&[8][..], &one.key()].concat());
}

#[test]
fn a_device_off_the_list_and_a_borrowed_id_are_refused() {
    let stranger = Device::new();
    let refused = relay().open(&stranger);
    assert_eq!(
        (refused.answer[0], &refused.answer[2..]),
        (3, &b"not authorized"[..])
    );
    let borrowed = relay().join(&relay().owner, &stranger, "iroh-relay-v2");
    assert_eq!(
        (borrowed.answer[0], &borrowed.answer[2..]),
        (3, &b"signature invalid"[..])
    );
}

#[test]
fn removing_a_guest_cuts_its_open_connection_and_an_older_grant_does_not_undo_it() {
    let guest = Device::new();
    let at = now();
    assert_eq!(relay().change(json!([grant(&guest, at)])).0, 200);
    let mut link = relay().open(&guest);
    assert_eq!(link.answer, [2]);
    let removal = json!([{ "id": guest.id(), "at": at + 1, "until": null, "allowed": false }]);
    assert_eq!(
        relay().change(removal),
        (200, r#"{"applied":1,"closed":1}"#.into())
    );
    assert_eq!(link.end(), "access removed");
    assert_eq!(relay().change(json!([grant(&guest, at)])).0, 200);
    assert!(!relay().admitted(&guest));
}

#[test]
fn a_grant_that_has_ended_admits_nobody() {
    let guest = Device::new();
    let at = now();
    let ended = json!([{ "id": guest.id(), "at": at, "until": at - 1, "allowed": true }]);
    assert_eq!(relay().change(ended).0, 200);
    assert!(!relay().admitted(&guest));
}

#[test]
fn only_an_owner_device_for_this_address_can_change_the_list() {
    let guest = Device::new();
    let (here, owner) = (&relay().host, &relay().owner);
    let list = json!([grant(&guest, now())]);
    assert_eq!(relay().change_for(here, &guest, &list).0, 403);
    assert_eq!(relay().change_for("other.example", owner, &list).0, 403);
    assert_eq!(
        relay().change(json!([grant(&guest, now() + 3_600_000)])).0,
        400
    );
    let endless = json!([{ "id": guest.id(), "at": now(), "allowed": true }]);
    assert_eq!(
        relay().change(endless).0,
        400,
        "a change must say when it ends, or null"
    );
    assert!(!relay().admitted(&guest));
}

#[test]
fn the_device_link_hosts_own_signed_request_is_taken() {
    let changed = HOST_BODY.replace("true", "false");
    let send = |body: &str| {
        relay()
            .post(HOST_KEY, HOST_SIGNATURE, body, "relay.example")
            .0
    };
    assert_eq!(send(&changed), 403);
    assert_eq!(send(HOST_BODY), 200);
}

#[test]
fn a_second_connection_takes_over_and_the_first_gets_its_turn_back() {
    let (one, two) = (relay().guest(), relay().guest());
    let (mut first, mut later) = (relay().open(&two), relay().open(&two));
    assert_eq!(first.read(), [13, 1]);
    let mut a = relay().open(&one);
    a.send(datagram(&two, "one"));
    assert_eq!(&later.read()[34..], b"one");
    later.close();
    assert_eq!(first.read(), [13, 0]);
    a.send(datagram(&two, "two"));
    assert_eq!(&first.read()[34..], b"two");
}

#[test]
fn a_ping_is_answered_and_a_malformed_frame_ends_the_connection() {
    let owner = &relay().owner;
    let mut link = relay().join(owner, owner, "iroh-relay-v1");
    link.send(vec![9, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(link.read(), [10, 1, 2, 3, 4, 5, 6, 7, 8]);
    link.send(vec![4, 1]);
    assert_eq!(link.end(), "invalid frame");
}

#[test]
fn a_relay_that_slept_keeps_its_connections_and_its_list() {
    let relay = Relay::start("50");
    let (one, two, removed) = (relay.guest(), relay.guest(), relay.guest());
    let list = json!([{ "id": removed.id(), "at": now() + 1, "until": null, "allowed": false }]);
    assert_eq!(relay.change(list).0, 200);
    let (mut a, mut b) = (relay.open(&one), relay.open(&two));
    relay.sleep();
    a.send(datagram(&two, "awake"));
    assert_eq!(&b.read()[34..], b"awake");
    assert!(!relay.admitted(&removed));
}

#[test]
fn a_month_that_is_used_up_carries_nothing_more_and_the_sender_is_told() {
    let relay = Relay::start("0.000002");
    let (one, two) = (relay.guest(), relay.guest());
    let (mut a, mut b) = (relay.open(&one), relay.open(&two));
    let half = "x".repeat(1200);
    a.send(datagram(&two, &half));
    assert_eq!(b.read().len(), 34 + 1200);
    a.send(datagram(&two, &half));
    assert_eq!(a.read(), [13, 2]);
    a.send(datagram(&two, "small"));
    assert_eq!(&b.read()[34..], b"small", "what still fits is carried");
}

#[test]
fn a_limit_that_is_no_amount_is_refused_by_name() {
    let relay = Relay::start("50 GB");
    let (status, words) = relay.change(json!([grant(&Device::new(), now())]));
    assert_eq!(
        (status, words.as_str()),
        (503, "MONTHLY_GB is not an amount")
    );
}

/// The relay tidies up within the 10 seconds a connection has to sign in.
#[test]
fn a_grant_signed_before_a_long_past_end_does_not_come_back() {
    let relay = Relay::start("50");
    let guest = Device::new();
    let at = now();
    let endless = json!([grant(&guest, at)]);
    assert_eq!(relay.change(endless.clone()).0, 200);
    let long_ago = at - 31 * 86_400_000;
    let ended = json!([{ "id": guest.id(), "at": at + 1, "until": long_ago, "allowed": true }]);
    assert_eq!(relay.change(ended).0, 200);
    assert!(!relay.admitted(&guest));
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(relay.change(endless).0, 200);
    assert!(!relay.admitted(&guest));
}

#[test]
fn a_deployment_with_only_owners_says_it_has_not_moved() {
    let relay = relay();
    let mut response = ureq::get(format!("http://{}/health", relay.host))
        .config()
        .timeout_global(Some(WAIT))
        .build()
        .call()
        .unwrap();
    let health: Value =
        serde_json::from_str(&response.body_mut().read_to_string().unwrap()).unwrap();
    assert_eq!(health["admission"], "owners");
    assert_eq!(health["moved"], false);
    let statement = ureq::post(format!("http://{}/circle", relay.host))
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(WAIT))
        .build()
        .send("{}")
        .unwrap();
    assert_eq!(statement.status().as_u16(), 404);
}
