//! The built Worker in Cloudflare's local runtime, driven over real sockets.

use std::io::{BufRead, BufReader, Lines, Read};
use std::net::TcpStream;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use sha2::{Digest, Sha256};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const WAIT: Duration = Duration::from_secs(5);

struct Device(SigningKey);

impl Device {
    fn new() -> Device {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed).unwrap();
        Device(SigningKey::from_bytes(&seed))
    }

    fn id(&self) -> String {
        hex::encode(self.0.verifying_key().to_bytes())
    }

    fn headers(
        &self,
        host: &str,
        method: &str,
        path: &str,
        body: &str,
    ) -> [(&'static str, String); 3] {
        let at = now();
        let digest = hex::encode(Sha256::digest(body.as_bytes()));
        let message = format!("rightkit-signal-v1\n{host}\n{method}\n{path}\n{at}\n{digest}");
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

struct Signal {
    _server: Mutex<(Child, Lines<BufReader<ChildStdout>>)>,
    host: String,
    computer: Device,
}

fn signal() -> &'static Signal {
    static SIGNAL: OnceLock<Signal> = OnceLock::new();
    SIGNAL.get_or_init(|| {
        let computer = Device::new();
        let mut child = Command::new("node")
            .args(["tests/serve.mjs", &computer.id()])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("node starts");
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = lines
            .by_ref()
            .map_while(Result::ok)
            .find_map(|line| Some(line.split_once("Ready on http://")?.1.to_owned()))
            .expect("the server is ready");
        Signal {
            _server: Mutex::new((child, lines)),
            host: ready.trim().trim_end_matches('/').to_owned(),
            computer,
        }
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

type Link = WebSocket<TcpStream>;

impl Signal {
    fn post(&self, device: &Device, path: &str, body: &str) -> (u16, String) {
        let mut request = ureq::post(format!("http://{}{path}", self.host))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(WAIT))
            .build();
        for (name, value) in device.headers(&self.host, "POST", path, body) {
            request = request.header(name, value);
        }
        let mut response = request.send(body).unwrap();
        let status = response.status().as_u16();
        (status, response.body_mut().read_to_string().unwrap())
    }

    fn grant(&self, phone: &Device, allowed: bool) {
        let body =
            json!([{ "id": phone.id(), "at": now(), "until": null, "allowed": allowed, "turn": true }])
                .to_string();
        assert_eq!(self.post(&self.computer, "/access", &body).0, 200);
    }

    fn join(&self, device: &Device, session: &str) -> Result<Link, (u16, String)> {
        let path = format!("/rooms/{}/{session}", self.computer.id());
        let mut request = format!("ws://{}{path}", self.host)
            .into_client_request()
            .unwrap();
        for (name, value) in device.headers(&self.host, "GET", &path, "") {
            request.headers_mut().insert(name, value.parse().unwrap());
        }
        let stream = TcpStream::connect(&self.host).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut rest = stream.try_clone().unwrap();
        match tungstenite::client(request, stream) {
            Ok((socket, _)) => Ok(socket),
            Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))) => {
                let mut words = response.body().clone().unwrap_or_default();
                let length = response
                    .headers()
                    .get("content-length")
                    .and_then(|value| value.to_str().ok()?.parse::<usize>().ok())
                    .expect("a refusal names its length");
                let read = words.len();
                if read < length {
                    // The words can arrive after the headers the handshake stopped at.
                    words.resize(length, 0);
                    rest.read_exact(&mut words[read..]).unwrap();
                }
                Err((
                    response.status().as_u16(),
                    String::from_utf8_lossy(&words).into_owned(),
                ))
            }
            Err(other) => panic!("{other}"),
        }
    }
}

fn next(link: &mut Link) -> Message {
    loop {
        match link.read().expect("a frame") {
            Message::Ping(_) | Message::Pong(_) => continue,
            other => return other,
        }
    }
}

#[test]
fn a_phone_is_refused_without_a_grant_or_a_computer() {
    let signal = signal();
    let phone = Device::new();
    let session = "00000000000000000000000000000001";
    assert_eq!(
        signal.join(&phone, session).err(),
        Some((403, "not_granted".into()))
    );
    signal.grant(&phone, true);
    assert_eq!(
        signal.join(&phone, session).err(),
        Some((503, "host_unavailable".into()))
    );
}

#[test]
fn envelopes_wait_for_the_phone_pass_both_ways_and_a_removal_ends_only_that_phone() {
    let signal = signal();
    let (phone, second) = (Device::new(), Device::new());
    signal.grant(&phone, true);
    signal.grant(&second, true);
    let session = "00000000000000000000000000000002";
    let mut computer = signal.join(&signal.computer, session).unwrap();
    let mut first = signal.join(&phone, session).unwrap();
    assert_eq!(next(&mut computer), Message::text("peer_joined"));
    assert_eq!(next(&mut first), Message::text("peer_joined"));
    assert_eq!(
        signal.join(&second, session).err(),
        Some((409, "session_taken".into()))
    );
    first.close(None).unwrap();
    while first.read().is_ok() {}
    assert_eq!(next(&mut computer), Message::text("peer_left"));
    computer.send(Message::binary(vec![1, 2, 3])).unwrap();
    let mut back = signal.join(&phone, session).unwrap();
    assert_eq!(next(&mut computer), Message::text("peer_joined"));
    assert_eq!(next(&mut back), Message::text("peer_joined"));
    assert_eq!(next(&mut back), Message::binary(vec![1, 2, 3]));
    back.send(Message::binary(vec![4])).unwrap();
    assert_eq!(next(&mut computer), Message::binary(vec![4]));
    signal.grant(&phone, false);
    back.send(Message::binary(vec![5])).unwrap();
    assert_eq!(next(&mut back), Message::text("not_granted"));
    assert!(matches!(next(&mut back), Message::Close(_)));
    // The phone's removal ends the phone's connection and not the computer's.
    computer.send(Message::binary(vec![6])).unwrap();
    assert_eq!(next(&mut computer), Message::text("not_granted"));
}

#[test]
fn turn_is_for_owner_computers_and_says_when_it_is_not_set_up() {
    let signal = signal();
    let body = json!({
        "session": "00000000000000000000000000000003",
        "phone": Device::new().id(),
        "relayed_bytes": 0,
    })
    .to_string();
    assert_eq!(signal.post(&Device::new(), "/turn", &body).0, 403);
    assert_eq!(
        signal.post(&signal.computer, "/turn", &body),
        (503, "turn_not_configured".into())
    );
}

#[test]
fn a_deployment_with_only_owners_says_it_has_not_moved() {
    let signal = signal();
    let health = ureq::get(format!("http://{}/health", signal.host))
        .config()
        .timeout_global(Some(WAIT))
        .build()
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    assert!(health.contains(r#""admission":"owners""#), "{health}");
    assert!(health.contains(r#""moved":false"#), "{health}");
}
