//! The built Worker in Cloudflare's local runtime, and the parties of a circle.

use std::io::{BufRead, BufReader, Lines, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_chat_mailbox::protocol::{
    delivered_bytes, hello_bytes, Deployment, Envelope, FromClient, FromMailbox, Who,
};
use rightkit_chat_mailbox::seal;
use rightkit_circle_key::{new_id, session_id, Chain, CloudGrant, Keys, Sign};
use serde_json::json;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

pub const WAIT: Duration = Duration::from_secs(10);

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A computer or a cloud session.
pub struct Party {
    pub keys: Keys,
    pub seeds: ([u8; 32], [u8; 32]),
    pub address: String,
    pub chain: Option<Chain>,
}

fn made() -> (Keys, ([u8; 32], [u8; 32])) {
    let mut seeds = ([0; 32], [0; 32]);
    getrandom::fill(&mut seeds.0).unwrap();
    getrandom::fill(&mut seeds.1).unwrap();
    (Keys::from_seeds(&seeds.0, &seeds.1).unwrap(), seeds)
}

impl Party {
    pub fn device() -> Party {
        let (keys, seeds) = made();
        Party {
            keys,
            seeds,
            address: new_id().unwrap(),
            chain: None,
        }
    }

    /// The same party again, to move into a stand-in mailbox.
    pub fn copy(&self) -> Party {
        Party {
            keys: Keys::from_seeds(&self.seeds.0, &self.seeds.1).unwrap(),
            seeds: self.seeds,
            address: self.address.clone(),
            chain: self.chain.clone(),
        }
    }

    pub fn who(&self) -> Who {
        match &self.chain {
            Some(chain) => Who::Cloud(chain.clone()),
            None => Who::Device(self.address.clone()),
        }
    }

    pub fn envelope(&self, mailbox: &Worker, to: &Party, id: &str, text: &str) -> Envelope {
        self.envelope_in(&mailbox.deployment(), to, id, text)
    }

    pub fn envelope_in(
        &self,
        deployment: &Deployment,
        to: &Party,
        id: &str,
        text: &str,
    ) -> Envelope {
        let (encapsulated, sealed) = seal::seal(
            deployment,
            &to.keys.public().enc,
            &self.address,
            &to.address,
            id,
            text.as_bytes(),
        )
        .unwrap();
        Envelope {
            id: id.into(),
            from: self.address.clone(),
            to: to.address.clone(),
            sent_at: now(),
            encapsulated: hex::encode(encapsulated),
            sealed: hex::encode(sealed),
            signature: String::new(),
            chain: self.chain.clone(),
        }
        .signed(&self.keys, deployment)
    }

    /// Opens what was sealed for `mailbox`.
    pub fn open_at(&self, mailbox: &Worker, envelope: &Envelope) -> String {
        let text = seal::open(
            &mailbox.deployment(),
            self.keys.enc_seed(),
            &envelope.from,
            &envelope.to,
            &envelope.id,
            &hex::decode(&envelope.encapsulated).unwrap(),
            &hex::decode(&envelope.sealed).unwrap(),
        )
        .unwrap();
        String::from_utf8(text).unwrap()
    }
}

/// A cloud key and the owner who granted it.
pub struct Cloud {
    pub keys: Keys,
    pub grant: rightkit_circle_key::Signed,
    pub grant_id: String,
}

impl Cloud {
    pub fn new(owner: &Party, ttl: u64) -> Cloud {
        let keys = Keys::generate().unwrap();
        let grant_id = new_id().unwrap();
        let grant = CloudGrant::issue(
            &owner.keys,
            &keys.sign_public(),
            grant_id.clone(),
            now(),
            ttl,
        );
        Cloud {
            keys,
            grant,
            grant_id,
        }
    }

    pub fn session(&self, ttl: u64) -> Party {
        let (keys, seeds) = made();
        let chain = Chain::issue(&self.keys, &self.grant, keys.public(), now(), ttl).unwrap();
        let address = session_id(keys.public());
        Party {
            keys,
            seeds,
            address,
            chain: Some(chain),
        }
    }
}

pub fn circle(devices: &[(&Party, bool)]) -> String {
    let list: Vec<_> = devices
        .iter()
        .map(|(party, owner)| {
            json!({"id": party.address, "sign_key": hex::encode(party.keys.sign_public()), "owner": owner})
        })
        .collect();
    json!(list).to_string()
}

pub struct Worker {
    /// The account it was set up with.
    account: String,
    /// Its input takes the order to sleep, and its end stops the server.
    server: Mutex<(Child, Lines<BufReader<ChildStdout>>)>,
    pub host: String,
}

impl Worker {
    pub fn start(circle: &str, extra: &[(&str, &str)]) -> Worker {
        let mut vars = serde_json::Map::new();
        vars.insert("CIRCLE".into(), circle.into());
        for (name, value) in extra {
            vars.insert((*name).into(), (*value).into());
        }
        let scratch = std::env::temp_dir().join(format!("rk-mailbox-{}", new_id().unwrap()));
        std::fs::create_dir_all(&scratch).unwrap();
        let mut child = Command::new("node")
            .args([
                "tests/serve.mjs",
                &serde_json::Value::Object(vars).to_string(),
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("TMPDIR", &scratch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("node starts");
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = said(&mut lines, "Ready on http://");
        Worker {
            account: extra
                .iter()
                .find(|(name, _)| *name == "CIRCLE_ACCOUNT")
                .map_or_else(String::new, |(_, value)| (*value).to_string()),
            server: Mutex::new((child, lines)),
            host: ready.trim().trim_end_matches('/').to_owned(),
        }
    }

    pub fn deployment(&self) -> Deployment {
        Deployment {
            host: self.host.clone(),
            account: self.account.clone(),
        }
    }

    /// Puts `entries` where the Worker reads the circle list.
    pub fn list(&self, entries: &[rightkit_vault_sync::RosterEntry]) {
        let mut server = self.server.lock().unwrap();
        let orders = server.0.stdin.as_mut().unwrap();
        writeln!(orders, "list {}", serde_json::to_string(entries).unwrap()).unwrap();
        said(&mut server.1, "Listed");
    }

    /// The status and text of a plain request.
    pub fn get(&self, path: &str) -> (u16, String) {
        use std::io::Read;
        let mut stream = TcpStream::connect(&self.host).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let host = &self.host;
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        let status = answer
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok());
        (status.unwrap_or(0), answer)
    }

    pub fn url(&self) -> String {
        format!("ws://{}/mailbox", self.host)
    }

    pub fn sleep(&self) {
        let mut server = self.server.lock().unwrap();
        let orders = server.0.stdin.as_mut().unwrap();
        orders.write_all(b"sleep\n").unwrap();
        said(&mut server.1, "Asleep");
    }

    /// Runs `query` inside the Durable Object.
    pub fn sql(&self, query: &str) -> serde_json::Value {
        let mut server = self.server.lock().unwrap();
        let orders = server.0.stdin.as_mut().unwrap();
        writeln!(orders, "sql {}", query.replace('\n', " ")).unwrap();
        serde_json::from_str(&said(&mut server.1, "Rows ")).unwrap()
    }

    /// Runs `query` in the runtime's file of the object's alarms.
    pub fn alarms(&self, query: &str) -> serde_json::Value {
        let mut server = self.server.lock().unwrap();
        let orders = server.0.stdin.as_mut().unwrap();
        writeln!(orders, "meta {}", query.replace('\n', " ")).unwrap();
        serde_json::from_str(&said(&mut server.1, "Rows ")).unwrap()
    }

    pub fn socket(&self) -> WebSocket<TcpStream> {
        let request = self.url().into_client_request().unwrap();
        let stream = TcpStream::connect(&self.host).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        tungstenite::client(request, stream).unwrap().0
    }

    /// The answer to the sign-in of `party`, which signs with `signer`'s key.
    pub fn sign_in_as(&self, party: &Party, signer: &Keys) -> (Link, FromMailbox) {
        self.sign_in_with(&party.address, party.who(), |bytes| {
            signer.sign(bytes).to_vec()
        })
    }

    pub fn sign_in_with(
        &self,
        address: &str,
        who: Who,
        sign: impl Fn(&[u8]) -> Vec<u8>,
    ) -> (Link, FromMailbox) {
        let mut link = self.knock();
        let answer = self.enter(&mut link, address, who, sign);
        (link, answer)
    }

    /// A connection that has not signed in.
    pub fn knock(&self) -> Link {
        Link {
            socket: self.socket(),
            deployment: self.deployment(),
            seeds: None,
        }
    }

    pub fn enter(
        &self,
        link: &mut Link,
        address: &str,
        who: Who,
        sign: impl Fn(&[u8]) -> Vec<u8>,
    ) -> FromMailbox {
        let FromMailbox::Challenge { nonce } = link.read() else {
            panic!("a challenge");
        };
        let signature = sign(&hello_bytes(&self.host, &nonce, address));
        link.say(&FromClient::Hello {
            who,
            signature: hex::encode(signature),
        });
        link.read()
    }

    pub fn connect(&self, party: &Party) -> Link {
        let (mut link, answer) = self.sign_in_as(party, &party.keys);
        assert_eq!(
            answer,
            FromMailbox::Welcome {
                address: party.address.clone()
            }
        );
        link.seeds = Some(party.seeds);
        link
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

pub struct Link {
    pub socket: WebSocket<TcpStream>,
    deployment: Deployment,
    /// The keys of the party signed in, to confirm with.
    seeds: Option<([u8; 32], [u8; 32])>,
}

impl Link {
    pub fn say(&mut self, message: &FromClient) {
        self.socket
            .send(Message::text(serde_json::to_string(message).unwrap()))
            .unwrap();
    }

    pub fn send(&mut self, envelope: &Envelope) {
        self.say(&FromClient::Send {
            envelope: Box::new(envelope.clone()),
        });
    }

    pub fn confirm(&mut self, envelope: &Envelope) {
        let (sign, enc) = self.seeds.expect("signed in");
        let keys = Keys::from_seeds(&sign, &enc).unwrap();
        let signed = delivered_bytes(
            &self.deployment,
            &envelope.from,
            &envelope.to,
            &envelope.id,
            &envelope.digest(&self.deployment),
        );
        self.say(&FromClient::Confirm {
            from: envelope.from.clone(),
            id: envelope.id.clone(),
            signature: hex::encode(keys.sign(&signed)),
        });
    }

    /// The next frame, without the signatures that differ every run.
    pub fn read(&mut self) -> FromMailbox {
        loop {
            if let Message::Text(text) = self.socket.read().expect("a frame") {
                return match serde_json::from_str(&text).unwrap() {
                    FromMailbox::Receipt {
                        id, state, reason, ..
                    } => FromMailbox::Receipt {
                        id,
                        state,
                        reason,
                        proof: None,
                    },
                    FromMailbox::Removed { .. } => FromMailbox::Removed {
                        signature: String::new(),
                    },
                    other => other,
                };
            }
        }
    }

    pub fn delivered_envelope(&mut self) -> Envelope {
        match self.read() {
            FromMailbox::Deliver { envelope, .. } => *envelope,
            other => panic!("a delivery, not {other:?}"),
        }
    }

    /// Nothing more comes for a short while.
    pub fn is_quiet(&mut self) -> bool {
        self.socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(700)))
            .unwrap();
        let quiet = !matches!(self.socket.read(), Ok(Message::Text(_)));
        self.socket.get_ref().set_read_timeout(Some(WAIT)).unwrap();
        quiet
    }

    /// Every delivery that comes before the mailbox goes quiet.
    pub fn deliveries(&mut self) -> Vec<Envelope> {
        self.socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(700)))
            .unwrap();
        let mut got = Vec::new();
        while let Ok(message) = self.socket.read() {
            if let Message::Text(text) = message {
                if let FromMailbox::Deliver { envelope, .. } = serde_json::from_str(&text).unwrap()
                {
                    got.push(*envelope);
                }
            }
        }
        self.socket.get_ref().set_read_timeout(Some(WAIT)).unwrap();
        got
    }

    /// The reason the mailbox gave for closing.
    pub fn end(&mut self) -> String {
        loop {
            match self.socket.read().expect("a close") {
                Message::Close(frame) => return frame.unwrap().reason.to_string(),
                _ => continue,
            }
        }
    }
}
