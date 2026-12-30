//! The built Worker with a circle: an owner computer is one on the signed roster.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::thread::{sleep, spawn};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer, SigningKey};
use rightkit_circle_list::EndpointStatement;
use rightkit_vault_sync::{Action, DeviceKeys, RosterEntry};
use serde_json::json;
use sha2::{Digest, Sha256};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

#[path = "../../rightkit-circle-list/tests/support/roster.rs"]
mod support;
use support::{append, owner, Owner, ACCOUNT};

const APP: &str = "app_test";
const WAIT: Duration = Duration::from_secs(5);
/// Past the rooms' once-a-minute check.
const CHECK_WAIT: Duration = Duration::from_secs(90);
const SESSION: &str = "0123456789abcdef0123456789abcdef";

/// A computer's signaling identity, which is its iroh endpoint.
struct Computer(SigningKey);

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

impl Computer {
    fn new() -> Computer {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed).unwrap();
        Computer(SigningKey::from_bytes(&seed))
    }

    fn id(&self) -> String {
        hex::encode(self.0.verifying_key().to_bytes())
    }

    fn headers(
        &self,
        host: &str,
        method: &str,
        path: &str,
        body: &[u8],
    ) -> [(&'static str, String); 3] {
        let at = now();
        let message = format!(
            "rightkit-signal-v1\n{host}\n{method}\n{path}\n{at}\n{}",
            hex::encode(Sha256::digest(body))
        );
        [
            ("x-signal-key", self.id()),
            ("x-signal-at", at.to_string()),
            (
                "x-signal-signature",
                hex::encode(self.0.sign(message.as_bytes()).to_bytes()),
            ),
        ]
    }
}

struct Server {
    child: Child,
    orders: ChildStdin,
    lines: Receiver<String>,
    host: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What follows `words` on the next line that holds them, within `wait`.
fn said(lines: &Receiver<String>, words: &str, wait: Duration) -> Option<String> {
    let end = std::time::Instant::now() + wait;
    loop {
        let left = end.checked_duration_since(std::time::Instant::now())?;
        let line = lines.recv_timeout(left).ok()?;
        println!("{line}");
        if let Some((_, rest)) = line.split_once(words) {
            return Some(rest.to_owned());
        }
    }
}

impl Server {
    fn start(owner: &Owner, owners: &str) -> Server {
        Server::start_set(owner, owners, "")
    }

    /// As [`Server::start`], with `CIRCLE_MAX_AGE_SECONDS` set to `age` when it is not empty.
    fn start_set(owner: &Owner, owners: &str, age: &str) -> Server {
        let vars = json!({
            "CIRCLE_MAX_AGE_SECONDS": age,
            "OWNERS": owners,
            "MONTHLY_GB": "50",
            "CIRCLE_ROOT": owner.first.id().as_str(),
            "CIRCLE_ACCOUNT": ACCOUNT,
            "CIRCLE_APP": APP,
            "TURN_KEY_ID": "test-key",
            "TURN_KEY_API_TOKEN": "test-token",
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
        let out = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let ready =
            said(&lines, "Ready on http://", Duration::from_secs(60)).expect("the server is ready");
        let mut server = Server {
            child,
            orders,
            lines,
            host: ready.trim().trim_end_matches('/').to_owned(),
        };
        server.list(&owner.list);
        server
    }

    fn order(&mut self, line: &str, answer: &str) {
        self.orders
            .write_all(format!("{line}\n").as_bytes())
            .unwrap();
        said(&self.lines, answer, Duration::from_secs(60)).expect("the order is carried out");
    }

    fn list(&mut self, entries: &[RosterEntry]) {
        let line = serde_json::to_string(entries).unwrap();
        self.order(&line, "Listed");
    }

    /// The path of the next request the stand-in provider got, within `wait`.
    fn provider(&self, wait: Duration) -> Option<String> {
        said(&self.lines, "Provider ", wait)
    }

    fn send(&self, path: &str, headers: &[(&'static str, String)], body: &str) -> (u16, String) {
        let mut request = ureq::post(format!("http://{}{path}", self.host))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(WAIT))
            .build()
            .header("host", &self.host);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let mut response = request.send(body).unwrap();
        let status = response.status().as_u16();
        (status, response.body_mut().read_to_string().unwrap())
    }

    fn health(&self) -> String {
        ureq::get(format!("http://{}/health", self.host))
            .config()
            .timeout_global(Some(WAIT))
            .build()
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap()
    }

    fn bind(&self, device: &DeviceKeys, computer: &Computer, number: u64) -> (u16, String) {
        let endpoint = computer.0.verifying_key().to_bytes();
        let statement = EndpointStatement::sign(ACCOUNT, device, &endpoint, number);
        self.send("/circle", &[], &serde_json::to_string(&statement).unwrap())
    }

    /// The computer's side of a session, or the status that refused it.
    fn room(&self, computer: &Computer) -> Result<WebSocket<TcpStream>, u16> {
        self.join(computer, computer)
    }

    /// `who` joins `computer`'s room.
    fn join(&self, computer: &Computer, who: &Computer) -> Result<WebSocket<TcpStream>, u16> {
        let path = format!("/rooms/{}/{SESSION}", computer.id());
        let mut request = format!("ws://{}{path}", self.host)
            .into_client_request()
            .unwrap();
        for (name, value) in who.headers(&self.host, "GET", &path, b"") {
            request.headers_mut().insert(name, value.parse().unwrap());
        }
        let stream = TcpStream::connect(&self.host).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        match tungstenite::client(request, stream) {
            Ok((socket, _)) => Ok(socket),
            Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))) => {
                Err(response.status().as_u16())
            }
            Err(other) => panic!("{other}"),
        }
    }

    fn grant(&self, computer: &Computer) -> u16 {
        self.grant_to(computer, &Computer::new())
    }

    fn grant_to(&self, computer: &Computer, phone: &Computer) -> u16 {
        let body = json!([{ "id": phone.id(), "at": now(), "until": null,
            "allowed": true, "turn": true }])
        .to_string();
        let headers = computer.headers(&self.host, "POST", "/access", body.as_bytes());
        self.send("/access", &headers, &body).0
    }

    fn turn(&self, computer: &Computer, phone: &Computer) -> (u16, String) {
        let body =
            json!({ "session": SESSION, "phone": phone.id(), "relayed_bytes": 0 }).to_string();
        let headers = computer.headers(&self.host, "POST", "/turn", body.as_bytes());
        self.send("/turn", &headers, &body)
    }
}

#[test]
fn a_computer_on_the_list_is_an_owner_and_owners_no_longer_count() {
    let owner = owner();
    let (named, unnamed, old) = (Computer::new(), Computer::new(), Computer::new());
    let server = Server::start(&owner, &old.id());
    assert_eq!(server.bind(&owner.second, &named, 1).0, 200);
    assert_eq!(server.grant(&named), 200);
    assert!(server.room(&named).is_ok());
    assert_eq!(server.grant(&unnamed), 403);
    assert_eq!(server.grant(&old), 403, "OWNERS no longer counts");
    assert!(server.room(&old).is_err());
    let health = server.health();
    assert!(health.contains(r#""admission":"circle""#), "{health}");
    assert_eq!(server.bind(&support::keys(), &unnamed, 1).0, 403);
}

#[test]
fn a_removed_computer_loses_its_open_session() {
    let mut owner = owner();
    let computer = Computer::new();
    let mut server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.second, &computer, 1).0, 200);
    let mut socket = server.room(&computer).expect("the session opens");

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    server.list(&owner.list);
    socket.get_ref().set_read_timeout(Some(CHECK_WAIT)).unwrap();
    loop {
        match socket.read().expect("the Worker closes the session") {
            Message::Close(_) => break,
            _ => continue,
        }
    }
    assert_eq!(server.room(&computer).err(), Some(403));
}

fn closed(socket: &mut WebSocket<TcpStream>) {
    socket.get_ref().set_read_timeout(Some(CHECK_WAIT)).unwrap();
    loop {
        match socket.read().expect("the Worker closes the session") {
            Message::Close(_) => break,
            _ => continue,
        }
    }
}

#[test]
fn removing_a_computer_ends_its_session_and_revokes_its_turn_credentials() {
    let mut owner = owner();
    let (computer, phone) = (Computer::new(), Computer::new());
    let mut server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.second, &computer, 1).0, 200);
    assert_eq!(server.grant_to(&computer, &phone), 200);
    let mut host = server.room(&computer).expect("the computer joins");
    let mut guest = server.join(&computer, &phone).expect("the phone joins");
    assert_eq!(server.turn(&computer, &phone).0, 200);
    let issued = server.provider(WAIT).expect("an issue");
    assert!(issued.ends_with("/generate-ice-servers"), "{issued}");

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    server.list(&owner.list);
    closed(&mut host);
    closed(&mut guest);
    let revoked = server.provider(CHECK_WAIT).expect("a revocation");
    assert!(revoked.ends_with("/credentials/user-1/revoke"), "{revoked}");
}

#[test]
fn a_computer_removed_while_in_no_room_has_its_turn_credentials_revoked() {
    let mut owner = owner();
    let (computer, phone) = (Computer::new(), Computer::new());
    let mut server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.second, &computer, 1).0, 200);
    assert_eq!(server.grant_to(&computer, &phone), 200);
    assert_eq!(server.turn(&computer, &phone).0, 200);
    server.provider(WAIT).expect("an issue");

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    server.list(&owner.list);
    let revoked = server
        .provider(CHECK_WAIT)
        .expect("a revocation, though nobody asked");
    assert!(revoked.ends_with("/credentials/user-1/revoke"), "{revoked}");
}

#[test]
fn a_removed_device_is_not_let_in_as_a_phone_by_a_grant_even_after_a_restart() {
    let mut owner = owner();
    let (computer, removed) = (Computer::new(), Computer::new());
    let mut server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.first, &computer, 1).0, 200);
    assert_eq!(server.bind(&owner.second, &removed, 1).0, 200);
    assert_eq!(server.grant_to(&computer, &removed), 200);
    let _host = server.room(&computer).expect("the computer joins");

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    server.list(&owner.list);
    sleep(Duration::from_secs(21)); // past the age at which the list is read again
    assert_eq!(server.join(&computer, &removed).err(), Some(403));
    assert_eq!(server.turn(&computer, &removed).0, 403);
    server.order("break", "Broken");
    server.order("sleep Ledger ledger", "Asleep");
    assert_eq!(
        server.join(&computer, &removed).err(),
        Some(403),
        "after a restart"
    );
}

/// Nothing that closes `socket` arrives within `wait`, and what does arrive is returned.
fn still_open(socket: &mut WebSocket<TcpStream>, wait: Duration) -> Vec<Message> {
    let end = std::time::Instant::now() + wait;
    let mut got = Vec::new();
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    while std::time::Instant::now() < end {
        match socket.read() {
            Ok(Message::Close(frame)) => panic!("the session was closed: {frame:?}"),
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Ok(other) => got.push(other),
            Err(tungstenite::Error::Io(_)) => {}
            Err(other) => panic!("the session ended: {other}"),
        }
    }
    got
}

fn envelopes(got: &[Message]) -> usize {
    got.iter()
        .filter(|m| matches!(m, Message::Binary(_)))
        .count()
}

#[test]
fn a_removed_phone_ends_nobody_elses_session_and_is_served_no_more() {
    let owner = owner();
    let (computer, phone) = (Computer::new(), Computer::new());
    let server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.second, &computer, 1).0, 200);
    assert_eq!(server.grant_to(&computer, &phone), 200);
    let mut host = server.room(&computer).expect("the computer joins");
    let mut guest = server.join(&computer, &phone).expect("the phone joins");
    guest.send(Message::binary(vec![1])).unwrap();
    assert_eq!(envelopes(&still_open(&mut host, Duration::from_secs(2))), 1);

    let body = json!([{ "id": phone.id(), "at": now() + 1, "until": null,
        "allowed": false, "turn": false }])
    .to_string();
    let headers = computer.headers(&server.host, "POST", "/access", body.as_bytes());
    assert_eq!(server.send("/access", &headers, &body).0, 200);
    // The phone never reads what it is told, and goes on sending.
    for n in 2..5 {
        guest.send(Message::binary(vec![n])).unwrap();
    }
    assert_eq!(envelopes(&still_open(&mut host, Duration::from_secs(3))), 0);
}

#[test]
fn no_list_read_yet_ends_no_session_and_revokes_nothing() {
    let owner = owner();
    let (computer, phone) = (Computer::new(), Computer::new());
    let mut server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.second, &computer, 1).0, 200);
    assert_eq!(server.grant_to(&computer, &phone), 200);
    let mut host = server.room(&computer).expect("the computer joins");
    let mut guest = server.join(&computer, &phone).expect("the phone joins");
    assert_eq!(server.turn(&computer, &phone).0, 200);
    server.provider(WAIT).expect("an issue");

    // The objects forget what they read, and the list cannot be read again.
    server.order("break", "Broken");
    server.order("sleep Ledger ledger", "Asleep");
    let got = still_open(&mut host, Duration::from_secs(75));
    assert!(!got.contains(&Message::text("not_granted")), "{got:?}");
    guest.send(Message::binary(vec![1])).unwrap();
    assert_eq!(envelopes(&still_open(&mut host, Duration::from_secs(2))), 1);
    assert_eq!(server.provider(Duration::from_secs(1)), None, "revoked");
}

#[test]
fn a_removal_seen_before_a_restart_still_ends_that_phones_session() {
    let mut owner = owner();
    let (computer, removed) = (Computer::new(), Computer::new());
    let mut server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.first, &computer, 1).0, 200);
    assert_eq!(server.bind(&owner.second, &removed, 1).0, 200);
    assert_eq!(server.grant_to(&computer, &removed), 200);
    let mut host = server.room(&computer).expect("the computer joins");
    let mut guest = server.join(&computer, &removed).expect("the phone joins");

    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    server.list(&owner.list);
    sleep(Duration::from_secs(21)); // past the age at which the list is read again
    assert_eq!(server.grant(&computer), 200); // the ledger reads the removal
    server.order("break", "Broken");
    server.order("sleep Ledger ledger", "Asleep");
    closed(&mut guest);
    still_open(&mut host, Duration::from_secs(2));
}

/// Signalling needs no signer beside a grant: it is kept under the computer that signed it, and that computer
/// is asked after every time.
#[test]
fn a_grant_of_a_removed_computer_lets_no_phone_in() {
    let mut owner = owner();
    let (computer, phone) = (Computer::new(), Computer::new());
    let mut server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.second, &computer, 1).0, 200);
    assert_eq!(server.grant_to(&computer, &phone), 200);
    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    server.list(&owner.list);
    sleep(Duration::from_secs(21)); // past the age at which the list is read again
    assert_eq!(server.join(&computer, &phone).err(), Some(403));
}

#[test]
fn without_a_list_a_session_is_kept_no_longer_than_the_list_may_be_old() {
    let owner = owner();
    let (computer, phone) = (Computer::new(), Computer::new());
    let mut server = Server::start_set(&owner, "", "5");
    server.list(&owner.list);
    assert_eq!(server.bind(&owner.second, &computer, 1).0, 200);
    assert_eq!(server.grant_to(&computer, &phone), 200);
    let mut host = server.room(&computer).expect("the computer joins");
    let _guest = server.join(&computer, &phone).expect("the phone joins");
    server.order("break", "Broken");
    server.order("sleep Ledger ledger", "Asleep");
    closed(&mut host);
}

#[test]
fn a_grant_that_has_ended_ends_the_phones_connection_also_without_a_list() {
    let owner = owner();
    let (computer, phone) = (Computer::new(), Computer::new());
    let mut server = Server::start(&owner, "");
    assert_eq!(server.bind(&owner.second, &computer, 1).0, 200);
    let body = json!([{ "id": phone.id(), "at": now(), "until": now() + 8_000,
        "allowed": true, "turn": false }])
    .to_string();
    let headers = computer.headers(&server.host, "POST", "/access", body.as_bytes());
    assert_eq!(server.send("/access", &headers, &body).0, 200);
    let mut host = server.room(&computer).expect("the computer joins");
    let mut guest = server.join(&computer, &phone).expect("the phone joins");
    server.order("break", "Broken");
    server.order("sleep Ledger ledger", "Asleep");
    closed(&mut guest);
    still_open(&mut host, Duration::from_secs(2));
}
