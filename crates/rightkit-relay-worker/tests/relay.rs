//! The built Worker in Cloudflare's local runtime, driven over real sockets by a client that knows
//! the relay protocol.

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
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
    /// Holds the input whose end stops the server.
    _server: Child,
    host: String,
    owner: Device,
}

/// One running Worker for the whole file.
fn relay() -> &'static Relay {
    static RELAY: OnceLock<Relay> = OnceLock::new();
    RELAY.get_or_init(|| {
        let owner = Device::new();
        let mut child = Command::new("node")
            .args(["tests/serve.mjs", &format!("{},{HOST_KEY}", owner.id())])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("node starts");
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let host = lines
            .by_ref()
            .map_while(Result::ok)
            .inspect(|line| println!("{line}"))
            .find_map(|line| {
                let (_, address) = line.split_once("Ready on http://")?;
                Some(address.trim().trim_end_matches('/').to_owned())
            })
            .expect("the relay names its address");
        std::thread::spawn(move || lines.for_each(drop));
        Relay {
            _server: child,
            host,
            owner,
        }
    })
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

fn join(claimed: &Device, signer: &Device, version: &str) -> Link {
    let host = &relay().host;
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

fn open(device: &Device) -> Link {
    join(device, device, "iroh-relay-v2")
}

fn admitted(device: &Device) -> bool {
    let link = open(device);
    let admitted = link.answer[0] == 2;
    if admitted {
        link.close();
    }
    admitted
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

fn post(key: &str, signature: &str, body: &str, host: &str) -> (u16, String) {
    let mut response = ureq::post(format!("http://{}/access", relay().host))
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

fn change_for(host: &str, signer: &Device, list: &Value) -> (u16, String) {
    let body = list.to_string();
    let digest = hex::encode(Sha256::digest(body.as_bytes()));
    let signed = signer
        .0
        .sign(format!("rightkit-relay-access-v1\n{host}\n{digest}").as_bytes());
    post(
        &signer.id(),
        &hex::encode(signed.to_bytes()),
        &body,
        &relay().host,
    )
}

fn change(list: Value) -> (u16, String) {
    change_for(&relay().host, &relay().owner, &list)
}

fn guest() -> Device {
    let guest = Device::new();
    assert_eq!(change(json!([grant(&guest, now())])).0, 200);
    guest
}

fn datagram(to: &Device, text: &str) -> Vec<u8> {
    [&[4][..], &to.key(), &[0], text.as_bytes()].concat()
}

#[test]
fn two_devices_exchange_datagrams_stamped_with_the_real_sender() {
    let (one, two) = (guest(), guest());
    let (mut a, mut b) = (open(&one), open(&two));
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
    let refused = open(&stranger);
    assert_eq!(
        (refused.answer[0], &refused.answer[2..]),
        (3, &b"not authorized"[..])
    );
    let borrowed = join(&relay().owner, &stranger, "iroh-relay-v2");
    assert_eq!(
        (borrowed.answer[0], &borrowed.answer[2..]),
        (3, &b"signature invalid"[..])
    );
}

#[test]
fn removing_a_guest_cuts_its_open_connection_and_an_older_grant_does_not_undo_it() {
    let guest = Device::new();
    let at = now();
    assert_eq!(change(json!([grant(&guest, at)])).0, 200);
    let mut link = open(&guest);
    assert_eq!(link.answer, [2]);
    let removal = json!([{ "id": guest.id(), "at": at + 1, "until": null, "allowed": false }]);
    assert_eq!(change(removal), (200, r#"{"applied":1,"closed":1}"#.into()));
    assert_eq!(link.end(), "access removed");
    assert_eq!(change(json!([grant(&guest, at)])).0, 200);
    assert!(!admitted(&guest));
}

#[test]
fn a_grant_that_has_ended_admits_nobody() {
    let guest = Device::new();
    let at = now();
    let ended = json!([{ "id": guest.id(), "at": at, "until": at - 1, "allowed": true }]);
    assert_eq!(change(ended).0, 200);
    assert!(!admitted(&guest));
}

#[test]
fn only_an_owner_device_for_this_address_can_change_the_list() {
    let guest = Device::new();
    let (here, owner) = (&relay().host, &relay().owner);
    let list = json!([grant(&guest, now())]);
    assert_eq!(change_for(here, &guest, &list).0, 403);
    assert_eq!(change_for("other.example", owner, &list).0, 403);
    assert_eq!(change(json!([grant(&guest, now() + 3_600_000)])).0, 400);
    let endless = json!([{ "id": guest.id(), "at": now(), "allowed": true }]);
    assert_eq!(
        change(endless).0,
        400,
        "a change must say when it ends, or null"
    );
    assert!(!admitted(&guest));
}

#[test]
fn the_device_link_hosts_own_signed_request_is_taken() {
    let changed = HOST_BODY.replace("true", "false");
    let send = |body: &str| post(HOST_KEY, HOST_SIGNATURE, body, "relay.example").0;
    assert_eq!(send(&changed), 403);
    assert_eq!(send(HOST_BODY), 200);
}

#[test]
fn a_second_connection_takes_over_and_the_first_gets_its_turn_back() {
    let (one, two) = (guest(), guest());
    let (mut first, mut later) = (open(&two), open(&two));
    assert_eq!(first.read(), [13, 1]);
    let mut a = open(&one);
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
    let mut link = join(owner, owner, "iroh-relay-v1");
    link.send(vec![9, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(link.read(), [10, 1, 2, 3, 4, 5, 6, 7, 8]);
    link.send(vec![4, 1]);
    assert_eq!(link.end(), "invalid frame");
}
