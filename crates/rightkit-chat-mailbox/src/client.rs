//! The client: one connection that sends, receives, confirms after storing and comes back by itself.
//!
//! Receipts of a message sent: `Pending` here, `Held` while the mailbox keeps it, `Delivered` only after the
//! receiver's [`Inbox::store`] said it has it. A message sent while the mailbox is away is sent when it is back, with
//! the same bytes, so it is taken once.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use rightkit_circle_key::{
    new_id, Chain, Checker, Keys, Refused, Removed, Sign, Signed, CLOCK_SKEW_SECS,
};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, timeout, Instant};
use tokio_tungstenite::tungstenite::Message;
use url::Url;

pub use crate::connect::Proxy;
use crate::connect::{connect, host_of, mailbox_url, Socket};
use crate::protocol::{
    hello_bytes, Envelope, FromClient, FromMailbox, Reason, State, Who, MAX_PLAINTEXT_BYTES,
    MAX_RETENTION_SECS,
};
use crate::seal;

/// Who this client is.
pub enum Identity {
    /// A computer of the circle.
    Device { address: String, keys: Keys },
    /// A cloud session, with the credential its cloud key signed.
    Session { chain: Chain, keys: Keys },
}

impl Identity {
    fn keys(&self) -> &Keys {
        match self {
            Identity::Device { keys, .. } | Identity::Session { keys, .. } => keys,
        }
    }

    pub fn address(&self) -> String {
        match self {
            Identity::Device { address, .. } => address.clone(),
            Identity::Session { keys, .. } => rightkit_circle_key::session_id(keys.public()),
        }
    }

    fn chain(&self) -> Option<&Chain> {
        match self {
            Identity::Device { .. } => None,
            Identity::Session { chain, .. } => Some(chain),
        }
    }
}

/// A computer or session to send to, or to take messages from.
#[derive(Clone, Debug)]
pub struct Peer {
    pub address: String,
    pub sign_key: [u8; 32],
    /// The X-Wing public key messages to it are sealed to.
    pub enc_key: Vec<u8>,
}

/// What a received message is checked against.
#[derive(Clone, Default)]
pub struct Trust {
    /// The computers of the circle.
    pub computers: Vec<Peer>,
    /// The Ed25519 keys of the owner's computers, which sign cloud keys.
    pub owners: Vec<[u8; 32]>,
    /// The keys of computers that have left: their removal lists still count.
    pub former: Vec<[u8; 32]>,
    /// Everything removed, as the app kept it.
    pub removed: Removed,
}

/// A message that was opened and whose sender was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub id: String,
    pub from: String,
    /// The sender is a cloud session. Its words are never the owner's.
    pub cloud: bool,
    /// The sender's clock, in seconds.
    pub sent_at: u64,
    pub text: Vec<u8>,
}

/// Where received messages go.
pub trait Inbox: Send + 'static {
    /// Keep the message. `true` confirms it to the sender as delivered; `false` leaves it in the mailbox, to come
    /// again. The same message can come twice, so keep by sender and id. It runs on the client's task: be quick.
    fn store(&mut self, message: &Received) -> bool;

    /// A receipt for a message sent by an earlier run, which no [`Client::send`] is waiting for.
    fn receipt(&mut self, _id: &str, _outcome: Outcome) {}

    /// What is removed has grown. Keep it, and give it back in [`Trust::removed`] after a restart.
    fn removals(&mut self, _removed: &Removed) {}

    /// A message that could not be checked or opened. It stays in the mailbox and expires.
    fn not_taken(&mut self, _from: &str, _id: &str, _why: &str) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Not yet in the mailbox.
    Pending,
    Held,
    Delivered,
    Expired,
    /// The mailbox no longer knows it.
    Unknown,
    /// The mailbox did not take it.
    Refused {
        reason: Reason,
        retry_after_secs: Option<u64>,
    },
}

/// The connection to the mailbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    Connecting,
    Connected,
    /// Trying again after a pause.
    Waiting(String),
    /// The credential was removed or has ended: the client has stopped.
    Stopped(Reason),
}

/// Pauses and checks. The defaults suit the mailbox Worker.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// The pause after the first failed try; it doubles up to `longest_pause`.
    pub first_pause: Duration,
    pub longest_pause: Duration,
    pub ping_every: Duration,
    /// A connection that says nothing for this long is dropped.
    pub silence: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
            ping_every: Duration::from_secs(30),
            silence: Duration::from_secs(75),
        }
    }
}

pub struct Config {
    /// `https://…` of the mailbox Worker.
    pub url: String,
    pub identity: Identity,
    pub trust: Trust,
    pub proxy: Proxy,
    pub timing: Timing,
}

impl Config {
    pub fn new(url: impl Into<String>, identity: Identity, trust: Trust) -> Config {
        Config {
            url: url.into(),
            identity,
            trust,
            proxy: Proxy::default(),
            timing: Timing::default(),
        }
    }
}

enum Command {
    Send(Box<Envelope>, watch::Sender<Outcome>),
    Remove(Signed),
    Trust(Box<Trust>),
}

/// A running client. Dropping it ends the connection.
pub struct Client {
    identity: Arc<Identity>,
    commands: mpsc::UnboundedSender<Command>,
    connection: watch::Receiver<Connection>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Client {
    /// Starts connecting. Call from inside a Tokio runtime.
    pub fn start(config: Config, inbox: impl Inbox) -> Result<Client, String> {
        let url = mailbox_url(&config.url)?;
        let identity = Arc::new(config.identity);
        let (commands, receiver) = mpsc::unbounded_channel();
        let (state, connection) = watch::channel(Connection::Connecting);
        let worker = Running {
            url,
            identity: identity.clone(),
            trust: config.trust,
            proxy: config.proxy,
            timing: config.timing,
            inbox: Box::new(inbox),
            outbox: HashMap::new(),
            commands: receiver,
            state,
        };
        Ok(Client {
            identity,
            commands,
            connection,
            task: tokio::spawn(worker.run()),
        })
    }

    pub fn address(&self) -> String {
        self.identity.address()
    }

    pub fn connection(&self) -> watch::Receiver<Connection> {
        self.connection.clone()
    }

    /// Seals `text` to `to`. Keep the envelope to send the same message again after a restart.
    pub fn seal(&self, to: &Peer, text: &[u8]) -> Result<Envelope, String> {
        if text.len() > MAX_PLAINTEXT_BYTES {
            return Err("the message is too long".into());
        }
        let from = self.identity.address();
        let id = new_id()?;
        let (encapsulated, sealed) = seal::seal(&to.enc_key, &from, &to.address, &id, text)?;
        Ok(Envelope {
            id,
            from,
            to: to.address.clone(),
            sent_at: now(),
            encapsulated: hex::encode(encapsulated),
            sealed: hex::encode(sealed),
            signature: String::new(),
            chain: self.identity.chain().cloned(),
        }
        .signed(self.identity.keys()))
    }

    /// Sends it, now or when the mailbox is reached, and follows it.
    pub fn send(&self, envelope: Envelope) -> watch::Receiver<Outcome> {
        let (follow, outcome) = watch::channel(Outcome::Pending);
        let _ = self
            .commands
            .send(Command::Send(Box::new(envelope), follow));
        outcome
    }

    /// Gives the mailbox an owner's removal list.
    pub fn remove(&self, list: Signed) {
        let _ = self.commands.send(Command::Remove(list));
    }

    /// Replaces what received messages are checked against.
    pub fn set_trust(&self, trust: Trust) {
        let _ = self.commands.send(Command::Trust(Box::new(trust)));
    }
}

struct Sending {
    envelope: Box<Envelope>,
    follow: watch::Sender<Outcome>,
}

struct Running {
    url: Url,
    identity: Arc<Identity>,
    trust: Trust,
    proxy: Proxy,
    timing: Timing,
    inbox: Box<dyn Inbox>,
    outbox: HashMap<String, Sending>,
    commands: mpsc::UnboundedReceiver<Command>,
    state: watch::Sender<Connection>,
}

/// Why a connection ended.
enum End {
    Lost(String),
    Stopped(Reason),
    /// The client was dropped.
    Closed,
}

impl Running {
    async fn run(mut self) {
        let mut pause = self.timing.first_pause;
        loop {
            self.state.send_replace(Connection::Connecting);
            let started = Instant::now();
            let end = self.once().await;
            // A connection that lasted starts the pauses again.
            if started.elapsed() >= self.timing.longest_pause {
                pause = self.timing.first_pause;
            }
            match end {
                End::Closed => return,
                End::Stopped(reason) => {
                    self.state.send_replace(Connection::Stopped(reason));
                    return;
                }
                End::Lost(why) => {
                    self.state.send_replace(Connection::Waiting(why));
                }
            }
            sleep(pause).await;
            pause = (pause * 2).min(self.timing.longest_pause);
        }
    }

    /// One connection, from the challenge until it breaks.
    async fn once(&mut self) -> End {
        let limit = Duration::from_secs(20);
        let mut socket = match timeout(limit, self.sign_in()).await {
            Ok(Ok(socket)) => socket,
            Ok(Err(end)) => return end,
            Err(_) => return End::Lost("the mailbox did not answer in time".into()),
        };
        self.state.send_replace(Connection::Connected);
        match self.again(&mut socket).await {
            Ok(()) => {}
            Err(why) => return End::Lost(why),
        }
        let mut ping = tokio::time::interval(self.timing.ping_every);
        ping.tick().await;
        let mut heard = Instant::now();
        loop {
            let step = tokio::select! {
                message = socket.next() => match message {
                    Some(Ok(message)) => {
                        heard = Instant::now();
                        match message {
                            Message::Text(text) => self.take(&mut socket, text.as_str()).await,
                            Message::Close(frame) => {
                                Err(frame.map_or("closed".into(), |f| f.reason.to_string()))
                            }
                            _ => Ok(()),
                        }
                    }
                    Some(Err(e)) => Err(e.to_string()),
                    None => Err("closed".into()),
                },
                command = self.commands.recv() => match command {
                    Some(command) => self.act(&mut socket, command).await,
                    None => return End::Closed,
                },
                _ = ping.tick() => {
                    if heard.elapsed() >= self.timing.silence {
                        Err("the mailbox went silent".into())
                    } else {
                        socket.send(Message::Ping(Default::default())).await.map_err(|e| e.to_string())
                    }
                }
            };
            if let Err(why) = step {
                return End::Lost(why);
            }
        }
    }

    async fn sign_in(&mut self) -> Result<Socket, End> {
        let mut socket = connect(&self.url, &self.proxy).await.map_err(End::Lost)?;
        let lost = |why: &str| End::Lost(why.to_string());
        let FromMailbox::Challenge { nonce } = read(&mut socket).await.map_err(End::Lost)? else {
            return Err(lost("no challenge"));
        };
        let who = match self.identity.as_ref() {
            Identity::Device { address, .. } => Who::Device(address.clone()),
            Identity::Session { chain, .. } => Who::Cloud(chain.clone()),
        };
        let bytes = hello_bytes(&host_of(&self.url), &nonce, &self.identity.address());
        let signature = hex::encode(self.identity.keys().sign(&bytes));
        write(&mut socket, &FromClient::Hello { who, signature })
            .await
            .map_err(End::Lost)?;
        match read(&mut socket).await.map_err(End::Lost)? {
            FromMailbox::Welcome { .. } => Ok(socket),
            FromMailbox::Refused { reason, .. }
                if matches!(reason, Reason::Removed | Reason::Ended) =>
            {
                Err(End::Stopped(reason))
            }
            FromMailbox::Refused { reason, .. } => Err(End::Lost(reason.to_string())),
            _ => Err(lost("not a welcome")),
        }
    }

    /// After coming back: send what never arrived, and ask after what waits.
    async fn again(&mut self, socket: &mut Socket) -> Result<(), String> {
        for sending in self.outbox.values() {
            let message = if *sending.follow.borrow() == Outcome::Pending {
                FromClient::Send {
                    envelope: sending.envelope.clone(),
                }
            } else {
                FromClient::Status {
                    id: sending.envelope.id.clone(),
                }
            };
            write(socket, &message).await?;
        }
        Ok(())
    }

    async fn act(&mut self, socket: &mut Socket, command: Command) -> Result<(), String> {
        match command {
            Command::Send(envelope, follow) => {
                let message = FromClient::Send {
                    envelope: envelope.clone(),
                };
                // Kept first, so a connection that breaks now sends it again.
                self.outbox
                    .insert(envelope.id.clone(), Sending { envelope, follow });
                write(socket, &message).await
            }
            Command::Remove(list) => write(socket, &FromClient::Removals { list }).await,
            Command::Trust(mut trust) => {
                // What was removed stays removed.
                let mut union = Checker::new(Vec::new());
                union.restore(&self.trust.removed);
                union.restore(&trust.removed);
                trust.removed = union.removed().clone();
                self.trust = *trust;
                Ok(())
            }
        }
    }

    async fn take(&mut self, socket: &mut Socket, text: &str) -> Result<(), String> {
        let message: FromMailbox =
            serde_json::from_str(text).map_err(|_| "not a mailbox message")?;
        match message {
            FromMailbox::Deliver { envelope } => {
                match self.open(&envelope) {
                    Ok(received) => {
                        if self.inbox.store(&received) {
                            write(
                                socket,
                                &FromClient::Confirm {
                                    from: received.from,
                                    id: received.id,
                                },
                            )
                            .await?;
                        }
                    }
                    Err(Untaken::Never(reason)) => {
                        self.inbox
                            .not_taken(&envelope.from, &envelope.id, &reason.to_string());
                        write(
                            socket,
                            &FromClient::Reject {
                                from: envelope.from.clone(),
                                id: envelope.id.clone(),
                                reason,
                            },
                        )
                        .await?;
                    }
                    Err(Untaken::NotNow(why)) => {
                        self.inbox.not_taken(&envelope.from, &envelope.id, why)
                    }
                }
                Ok(())
            }
            FromMailbox::Receipt { id, state, reason } => {
                let outcome = match state {
                    State::Held => Outcome::Held,
                    State::Delivered => Outcome::Delivered,
                    State::Expired => Outcome::Expired,
                    State::Refused => Outcome::Refused {
                        reason: reason.unwrap_or(Reason::NotAdmitted),
                        retry_after_secs: None,
                    },
                    State::Unknown => Outcome::Unknown,
                };
                self.settle(&id, outcome);
                Ok(())
            }
            FromMailbox::Removals { list } => {
                self.learn(&list);
                Ok(())
            }
            FromMailbox::Refused {
                reason,
                id: Some(id),
                retry_after_secs,
            } => {
                if let Some(sending) = self.outbox.remove(&id) {
                    sending.follow.send_replace(Outcome::Refused {
                        reason,
                        retry_after_secs,
                    });
                }
                Ok(())
            }
            FromMailbox::Refused { reason, .. } => Err(reason.to_string()),
            _ => Ok(()),
        }
    }

    fn settle(&mut self, id: &str, outcome: Outcome) {
        match self.outbox.get(id) {
            Some(sending) => {
                sending.follow.send_replace(outcome);
                if outcome != Outcome::Held {
                    self.outbox.remove(id);
                }
            }
            None => self.inbox.receipt(id, outcome),
        }
    }

    /// Takes a removal list the mailbox passed on. Only one an owner computer signed counts.
    fn learn(&mut self, list: &Signed) {
        let mut checker = Checker::new(self.trust.owners.clone());
        checker.set_former(self.trust.former.clone());
        checker.restore(&self.trust.removed);
        if checker.apply_removals(list, now()) == Ok(true) {
            self.trust.removed = checker.removed().clone();
            self.inbox.removals(&self.trust.removed);
        }
    }

    /// Checks the sender and opens the message.
    fn open(&self, envelope: &Envelope) -> Result<Received, Untaken> {
        if envelope.to != self.identity.address() {
            return Err(Untaken::NotNow("not for this computer"));
        }
        let now = now();
        if envelope.sent_at > now + CLOCK_SKEW_SECS
            || now.saturating_sub(envelope.sent_at) > MAX_RETENTION_SECS + CLOCK_SKEW_SECS
        {
            return Err(Untaken::NotNow("the time it was sent is not possible"));
        }
        let (sender_key, cloud) = match &envelope.chain {
            Some(chain) => {
                let mut checker = Checker::new(self.trust.owners.clone());
                checker.restore(&self.trust.removed);
                // As of when it was sent: it may have waited past the session's end.
                let session = checker
                    .check(chain, envelope.sent_at)
                    .map_err(|no| match no {
                        Refused::Removed => Untaken::Never(Reason::Removed),
                        _ => Untaken::Never(Reason::UnknownSender),
                    })?;
                if session.id != envelope.from {
                    return Err(Untaken::Never(Reason::BadSignature));
                }
                (session.keys.sign, true)
            }
            None => {
                if self.trust.removed.contains_key(&envelope.from) {
                    return Err(Untaken::Never(Reason::Removed));
                }
                let computer = self
                    .trust
                    .computers
                    .iter()
                    .find(|c| c.address == envelope.from)
                    .ok_or(Untaken::Never(Reason::UnknownSender))?;
                (computer.sign_key, false)
            }
        };
        if !envelope.is_well_formed(&sender_key) {
            return Err(Untaken::Never(Reason::BadSignature));
        }
        let does_not_open = |_| Untaken::Never(Reason::DoesNotOpen);
        let text = seal::open(
            self.identity.keys().enc_seed(),
            &envelope.from,
            &envelope.to,
            &envelope.id,
            &hex::decode(&envelope.encapsulated)
                .map_err(|_| Untaken::Never(Reason::DoesNotOpen))?,
            &hex::decode(&envelope.sealed).map_err(|_| Untaken::Never(Reason::DoesNotOpen))?,
        )
        .map_err(does_not_open)?;
        Ok(Received {
            id: envelope.id.clone(),
            from: envelope.from.clone(),
            cloud,
            sent_at: envelope.sent_at,
            text,
        })
    }
}

/// Why a delivered message was not stored by this client.
enum Untaken {
    /// It never can be: the mailbox drops it and tells the sender.
    Never(Reason),
    /// Left in the mailbox.
    NotNow(&'static str),
}

async fn read(socket: &mut Socket) -> Result<FromMailbox, String> {
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => {
                return serde_json::from_str(text.as_str())
                    .map_err(|_| "not a mailbox message".into());
            }
            Some(Ok(Message::Close(_))) | None => return Err("closed".into()),
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e.to_string()),
        }
    }
}

async fn write(socket: &mut Socket, message: &FromClient) -> Result<(), String> {
    let text = serde_json::to_string(message).map_err(|e| e.to_string())?;
    socket
        .send(Message::text(text))
        .await
        .map_err(|e| e.to_string())
}
