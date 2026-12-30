//! The client: one connection that sends, receives, confirms after storing and comes back by itself.
//!
//! Receipts of a message sent: `Pending` here, `Held` while the mailbox keeps it, `Delivered` only after the
//! receiver's [`Inbox::store`] said it has it. A message sent while the mailbox is away is sent when it is back, with
//! the same bytes, so it is taken once.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use rightkit_circle_key::{
    new_id, verify_signature, Chain, Checker, Keys, Refused, Removed, Sign, Signed, CLOCK_SKEW_SECS,
};
use tokio::sync::{mpsc, watch};
use tokio::time::{timeout, Instant};
use tokio_tungstenite::tungstenite::Message;
use url::Url;

pub use crate::connect::Proxy;
use crate::connect::{connect, host_of, mailbox_url, Socket};
use crate::protocol::{
    delivered_bytes, hello_bytes, Envelope, FromClient, FromMailbox, Proof, Reason, Route, State,
    Who, MAX_PLAINTEXT_BYTES, MAX_RETENTION_SECS, VERSION,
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Peer {
    pub address: String,
    pub sign_key: [u8; 32],
    /// The X-Wing public key messages to it are sealed to.
    pub enc_key: Vec<u8>,
}

impl Peer {
    pub fn new(address: impl Into<String>, sign_key: [u8; 32], enc_key: Vec<u8>) -> Peer {
        Peer {
            address: address.into(),
            sign_key,
            enc_key,
        }
    }
}

/// What a received message is checked against. Start from [`Trust::default`] and set what is known.
#[derive(Clone, Default)]
#[non_exhaustive]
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
#[non_exhaustive]
pub struct Received {
    pub id: String,
    pub from: String,
    /// The sender is a cloud session. Its words are never the owner's.
    pub cloud: bool,
    /// The sender's clock, in seconds.
    pub sent_at: u64,
    pub text: Vec<u8>,
    /// The keys the sender was checked with: what an answer is sealed to, also for a cloud session.
    pub sender: Peer,
    /// For a cloud session, the cloud grant it came from and when its own credential ends (seconds).
    pub session: Option<(String, u64)>,
}

/// The signed device list to read through the mailbox: whose, and the first device it starts at. A cloud session
/// sets it, so that it knows the computers as they are now and not only as they were when its key was made.
#[cfg(feature = "circle")]
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Follow {
    pub account: String,
    /// The first device's id.
    pub root: String,
}

#[cfg(feature = "circle")]
impl Follow {
    pub fn new(account: impl Into<String>, root: impl Into<String>) -> Follow {
        Follow {
            account: account.into(),
            root: root.into(),
        }
    }
}

/// What [`Inbox::store`] did with a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stored {
    /// It is kept: the sender is told it was delivered.
    Kept,
    /// Not now: the mailbox offers it again after a pause.
    Later,
}

/// Why the client could not do what was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClientError {
    /// The mailbox's address is not usable.
    Address(String),
    /// The mailbox's id is not known: it was never reached and none was given.
    NotReached,
    /// The text is longer than [`MAX_PLAINTEXT_BYTES`].
    TooLong,
    Failed(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Address(why) | ClientError::Failed(why) => f.write_str(why),
            ClientError::NotReached => f.write_str("the mailbox has not been reached yet"),
            ClientError::TooLong => f.write_str("the message is too long"),
        }
    }
}

impl std::error::Error for ClientError {}

/// Where received messages go.
pub trait Inbox: Send + 'static {
    /// Keep the message. [`Stored::Kept`] confirms it to the sender as delivered; [`Stored::Later`] leaves it in
    /// the mailbox, to come again after a pause. The same message can come twice, so keep by sender and id. It runs on the client's task: be quick.
    fn store(&mut self, message: &Received) -> Stored;

    /// The computers of the list as just read and checked ([`Config::follow`]).
    fn computers(&mut self, _computers: &[Peer]) {}

    /// The mailbox says it is not the one given in [`Config::mailbox`]: it was deployed anew, or this is another one.
    /// The client has stopped. Once the owner accepts `id`, start a new one with it; what was sealed for the old one
    /// then ends as refused and can be sealed again.
    fn mailbox_changed(&mut self, _id: &str) {}

    /// The mailbox's id, when it is first heard of. Keep it, and give it back in
    /// [`Config::mailbox`], so that a message can be sealed before the mailbox is reached.
    fn mailbox(&mut self, _id: &str) {}

    /// A removal list the app asked for waits for the mailbox. Keep it until [`Inbox::removal_answered`].
    fn keep_removal(&mut self, _list: &Signed) {}

    /// The lists kept and not yet answered, asked once when the client starts.
    fn kept_removals(&mut self) -> Vec<Signed> {
        Vec::new()
    }

    /// The mailbox has taken the list with this signature (`None`), or will never take it (why). Keep it no longer.
    fn removal_answered(&mut self, _signature: &str, _refused: Option<Reason>) {}

    /// A receipt for a message sent by an earlier run, which no [`Client::send`] is waiting for.
    fn receipt(&mut self, _id: &str, _outcome: Outcome) {}

    /// What is removed has grown. Keep it, and give it back in [`Trust::removed`] after a restart.
    fn removals(&mut self, _removed: &Removed) {}

    /// A message came from a sender the trust does not name: read the device list again and give the client the
    /// new [`Trust`]. The message is offered again.
    fn unknown_sender(&mut self, _from: &str) {}

    /// A message that could not be checked or opened.
    fn not_taken(&mut self, _from: &str, _id: &str, _why: &str) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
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
#[non_exhaustive]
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
#[non_exhaustive]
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

#[non_exhaustive]
pub struct Config {
    /// `https://…` of the mailbox Worker.
    pub url: String,
    /// The mailbox's id as [`Inbox::mailbox`] last gave it.
    pub mailbox: Option<String>,
    /// Those the app's unfinished messages were sealed to: keep the [`Peer`] with each, and give it back here, so
    /// that its receipt is believed after a restart. It matters for a cloud session, which no list names.
    pub sealed_to: Vec<Peer>,
    #[cfg(feature = "circle")]
    pub follow: Option<Follow>,
    pub identity: Identity,
    pub trust: Trust,
    pub proxy: Proxy,
    pub timing: Timing,
}

impl Config {
    pub fn new(url: impl Into<String>, identity: Identity, trust: Trust) -> Config {
        Config {
            url: url.into(),
            mailbox: None,
            sealed_to: Vec::new(),
            #[cfg(feature = "circle")]
            follow: None,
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

/// The signing keys of those a message was sealed to, to check what they confirm.
type SealedTo = Arc<Mutex<HashMap<String, [u8; 32]>>>;
/// The mailbox's id, once known.
type MailboxId = Arc<Mutex<Option<String>>>;

/// A running client. Dropping it ends the connection.
pub struct Client {
    identity: Arc<Identity>,
    mailbox: MailboxId,
    sealed_to: SealedTo,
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
    pub fn start(config: Config, mut inbox: impl Inbox) -> Result<Client, ClientError> {
        let url = mailbox_url(&config.url).map_err(ClientError::Address)?;
        let mailbox = MailboxId::new(Mutex::new(config.mailbox));
        let identity = Arc::new(config.identity);
        let (commands, receiver) = mpsc::unbounded_channel();
        let (state, connection) = watch::channel(Connection::Connecting);
        let sealed_to = SealedTo::new(Mutex::new(
            config
                .sealed_to
                .into_iter()
                .map(|peer| (peer.address, peer.sign_key))
                .collect(),
        ));
        let removing = inbox
            .kept_removals()
            .into_iter()
            .map(|list| (list.signature.clone(), list))
            .collect();
        let worker = Running {
            url,
            identity: identity.clone(),
            trust: config.trust,
            proxy: config.proxy,
            timing: config.timing,
            inbox: Box::new(inbox),
            mailbox: mailbox.clone(),
            outbox: HashMap::new(),
            sealed_to: sealed_to.clone(),
            removing,
            put_off: false,
            #[cfg(feature = "circle")]
            follow: config.follow,
            #[cfg(feature = "circle")]
            listing: Vec::new(),
            commands: receiver,
            state,
        };
        Ok(Client {
            identity,
            mailbox,
            sealed_to,
            commands,
            connection,
            task: tokio::spawn(worker.run()),
        })
    }

    pub fn address(&self) -> String {
        self.identity.address()
    }

    /// The mailbox's id, once it is known.
    pub fn mailbox(&self) -> Option<String> {
        id_of(&self.mailbox)
    }

    pub fn connection(&self) -> watch::Receiver<Connection> {
        self.connection.clone()
    }

    /// Seals `text` to `to`. Keep the envelope, and `to` with it, to send the same message again after a restart.
    /// An error while the mailbox's id is not known: it was never reached and none was given.
    pub fn seal(&self, to: &Peer, text: &[u8]) -> Result<Envelope, ClientError> {
        if text.len() > MAX_PLAINTEXT_BYTES {
            return Err(ClientError::TooLong);
        }
        let mailbox = self.mailbox().ok_or(ClientError::NotReached)?;
        let from = self.identity.address();
        let id = new_id().map_err(|e| ClientError::Failed(e.to_string()))?;
        self.sealed_to
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(to.address.clone(), to.sign_key);
        let route = Route {
            mailbox: &mailbox,
            id: &id,
            from: &from,
            to: &to.address,
        };
        let (encapsulated, sealed) = seal::seal(&route, &to.enc_key, text)
            .map_err(|e| ClientError::Failed(e.to_string()))?;
        let mut envelope = Envelope::new(&route, now(), &encapsulated, &sealed);
        envelope.chain = self.identity.chain().cloned();
        Ok(envelope.signed(self.identity.keys()))
    }

    /// Sends it, now or when the mailbox is reached, and follows it.
    pub fn send(&self, envelope: Envelope) -> watch::Receiver<Outcome> {
        let (follow, outcome) = watch::channel(Outcome::Pending);
        let _ = self
            .commands
            .send(Command::Send(Box::new(envelope), follow));
        outcome
    }

    /// Takes an owner's removal list: it counts here at once, and is sent until the mailbox has confirmed it.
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
    mailbox: MailboxId,
    outbox: HashMap<String, Sending>,
    sealed_to: SealedTo,
    /// Removal lists the mailbox has not confirmed, by their signature.
    removing: BTreeMap<String, Signed>,
    /// Something was put off since the last new trust.
    put_off: bool,
    #[cfg(feature = "circle")]
    follow: Option<Follow>,
    /// The pieces of the list received so far.
    #[cfg(feature = "circle")]
    listing: Vec<serde_json::Value>,
    commands: mpsc::UnboundedReceiver<Command>,
    state: watch::Sender<Connection>,
}

/// Marks a step's error as the mailbox's word on when to come back.
const COME_BACK: &str = "come back in ";

/// Why a connection ended.
enum End {
    Lost(String),
    Stopped(Reason),
    /// The client was dropped.
    Closed,
    /// The mailbox said to come back after this long.
    Later(Duration),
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
                End::Later(wait) => {
                    self.state
                        .send_replace(Connection::Waiting(Reason::TooFast.to_string()));
                    // A removal that waits is let in; anything else waits as told.
                    if self.removing.is_empty() {
                        if !self.wait_for_removal(wait).await {
                            return;
                        }
                        continue;
                    }
                }
            }
            if !self.wait(pause).await {
                return;
            }
            pause = (pause * 2).min(self.timing.longest_pause);
        }
    }

    /// The pause between tries. What the app asks meanwhile is taken in at once: a removal counts here although
    /// the mailbox cannot be reached. `false` when the client was dropped.
    async fn wait(&mut self, pause: Duration) -> bool {
        let until = Instant::now() + pause;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(until) => return true,
                command = self.commands.recv() => match command {
                    Some(command) => self.keep(command),
                    None => return false,
                },
            }
        }
    }

    /// As [`Running::wait`], ending early when the app asks for a removal.
    async fn wait_for_removal(&mut self, pause: Duration) -> bool {
        let until = Instant::now() + pause;
        while self.removing.is_empty() {
            tokio::select! {
                () = tokio::time::sleep_until(until) => return true,
                command = self.commands.recv() => match command {
                    Some(command) => self.keep(command),
                    None => return false,
                },
            }
        }
        true
    }

    /// Takes in what the app asked, without a connection.
    fn keep(&mut self, command: Command) {
        match command {
            Command::Send(envelope, follow) => {
                self.outbox
                    .insert(envelope.id.clone(), Sending { envelope, follow });
            }
            Command::Remove(list) => {
                self.learn(&list);
                self.inbox.keep_removal(&list);
                self.removing.insert(list.signature.clone(), list);
            }
            Command::Trust(mut trust) => {
                // What was removed stays removed.
                let mut union = Checker::new(Vec::new());
                union.restore(&self.trust.removed);
                union.restore(&trust.removed);
                trust.removed = union.removed().clone();
                self.trust = *trust;
            }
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
                return match why.strip_prefix(COME_BACK) {
                    Some(secs) => End::Later(Duration::from_secs(secs.parse().unwrap_or(60))),
                    None => End::Lost(why),
                };
            }
        }
    }

    async fn sign_in(&mut self) -> Result<Socket, End> {
        let mut socket = connect(&self.url, &self.proxy).await.map_err(End::Lost)?;
        let lost = |why: &str| End::Lost(why.to_string());
        let FromMailbox::Challenge { v, nonce, mailbox } =
            read(&mut socket).await.map_err(End::Lost)?
        else {
            return Err(lost("no challenge"));
        };
        if v != VERSION {
            return Err(End::Stopped(Reason::UnsupportedVersion));
        }
        match id_of(&self.mailbox) {
            None => {
                self.inbox.mailbox(&mailbox);
                *self.mailbox.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(mailbox.clone());
            }
            // Never taken over silently: the app says when.
            Some(known) if known != mailbox => {
                self.inbox.mailbox_changed(&mailbox);
                return Err(End::Stopped(Reason::OtherMailbox));
            }
            Some(_) => {}
        }
        let who = match self.identity.as_ref() {
            Identity::Device { address, .. } => Who::Device(address.clone()),
            Identity::Session { chain, .. } => Who::Cloud(chain.clone()),
        };
        let bytes = hello_bytes(
            VERSION,
            &mailbox,
            &host_of(&self.url),
            &nonce,
            &self.identity.address(),
        );
        let signature = hex::encode(self.identity.keys().sign(&bytes));
        let hello = FromClient::Hello {
            v: VERSION,
            who,
            signature,
            urgent: !self.removing.is_empty(),
        };
        write(&mut socket, &hello).await.map_err(End::Lost)?;
        match read(&mut socket).await.map_err(End::Lost)? {
            FromMailbox::Welcome { .. } => Ok(socket),
            FromMailbox::Refused { reason, .. }
                if matches!(
                    reason,
                    Reason::Removed | Reason::Ended | Reason::UnsupportedVersion
                ) =>
            {
                Err(End::Stopped(reason))
            }
            FromMailbox::Refused {
                reason: Reason::TooFast,
                retry_after_secs: Some(secs),
                ..
            } => Err(End::Later(Duration::from_secs(secs))),
            FromMailbox::Refused { reason, .. } => Err(End::Lost(reason.to_string())),
            _ => Err(lost("not a welcome")),
        }
    }

    /// After coming back: send what never arrived, and ask after what waits.
    async fn again(&mut self, socket: &mut Socket) -> Result<(), String> {
        #[cfg(feature = "circle")]
        if self.follow.is_some() {
            self.listing.clear();
            write(socket, &FromClient::List).await?;
        }
        // Removals first: nothing else should be sent past what takes access away.
        for list in self.removing.values() {
            write(socket, &FromClient::Removals { list: list.clone() }).await?;
        }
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
        let message = match &command {
            Command::Send(envelope, _) => Some(FromClient::Send {
                envelope: envelope.clone(),
            }),
            Command::Remove(list) => Some(FromClient::Removals { list: list.clone() }),
            // What was put off may be taken now.
            Command::Trust(_) => std::mem::take(&mut self.put_off).then_some(FromClient::Again),
        };
        // Kept first, so a connection that breaks now sends it again.
        self.keep(command);
        match message {
            Some(message) => write(socket, &message).await,
            None => Ok(()),
        }
    }

    async fn take(&mut self, socket: &mut Socket, text: &str) -> Result<(), String> {
        let message: FromMailbox = match serde_json::from_str(text) {
            Ok(message) => message,
            Err(_) => return self.unreadable(socket, text).await,
        };
        match message {
            FromMailbox::Deliver {
                envelope,
                accepted_at,
            } => {
                let later = FromClient::Later {
                    from: envelope.from.clone(),
                    id: envelope.id.clone(),
                };
                let answer = match self.open(&envelope, accepted_at) {
                    Ok(received) => match self.inbox.store(&received) {
                        Stored::Kept => self.confirmation(&envelope),
                        Stored::Later => later,
                    },
                    Err(Untaken::Never(reason)) => {
                        self.inbox
                            .not_taken(&envelope.from, &envelope.id, &reason.to_string());
                        FromClient::Reject {
                            from: envelope.from.clone(),
                            id: envelope.id.clone(),
                            reason,
                        }
                    }
                    Err(Untaken::UnknownSender) => {
                        self.put_off = true;
                        self.inbox.unknown_sender(&envelope.from);
                        later
                    }
                    Err(Untaken::NotNow(why)) => {
                        self.inbox.not_taken(&envelope.from, &envelope.id, why);
                        later
                    }
                };
                write(socket, &answer).await
            }
            FromMailbox::Receipt {
                id,
                state,
                reason,
                proof,
            } => {
                let outcome = match state {
                    State::Held => Outcome::Held,
                    // Only on the receiver's own signature.
                    State::Delivered if !self.proves(&id, proof.as_ref()) => return Ok(()),
                    State::Delivered => Outcome::Delivered,
                    State::Expired => Outcome::Expired,
                    State::Refused => Outcome::Refused {
                        reason: reason.unwrap_or(Reason::NotAdmitted),
                        retry_after_secs: None,
                    },
                    _ => Outcome::Unknown,
                };
                self.settle(&id, outcome);
                Ok(())
            }
            #[cfg(feature = "circle")]
            FromMailbox::List { entries, more } => {
                self.listing.extend(entries);
                if !more {
                    self.take_list();
                }
                Ok(())
            }
            FromMailbox::Removals { list } => {
                self.learn(&list);
                Ok(())
            }
            FromMailbox::Removed { signature } => {
                self.answered(&signature, None);
                Ok(())
            }
            FromMailbox::RemovalRefused { signature, reason } => {
                self.answered(&signature, Some(reason));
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
            FromMailbox::Refused {
                reason: Reason::TooFast,
                retry_after_secs: Some(secs),
                ..
            } => Err(format!("{COME_BACK}{secs}")),
            // Too many frames: the mailbox dropped one. What matters is asked for again on the next connection.
            FromMailbox::Refused { reason, .. } => Err(reason.to_string()),
            _ => Ok(()),
        }
    }

    /// A frame this version cannot read, as a later one may send. A delivery is put off, so that nothing behind it
    /// is held up; anything else is skipped.
    async fn unreadable(&mut self, socket: &mut Socket, text: &str) -> Result<(), String> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|_| "not a mailbox message")?;
        let envelope = &value["envelope"];
        match (envelope["from"].as_str(), envelope["id"].as_str()) {
            (Some(from), Some(id)) if value["type"] == "deliver" => {
                self.inbox.not_taken(from, id, "made by another version");
                let later = FromClient::Later {
                    from: from.to_string(),
                    id: id.to_string(),
                };
                write(socket, &later).await
            }
            _ => Ok(()),
        }
    }

    /// Takes the list once it has been checked from the first device the app named. One that does not check changes
    /// nothing.
    #[cfg(feature = "circle")]
    fn take_list(&mut self) {
        let pieces = std::mem::take(&mut self.listing);
        let Some(follow) = &self.follow else {
            return;
        };
        let entries: Option<Vec<rightkit_vault_sync::RosterEntry>> = pieces
            .into_iter()
            .map(|entry| serde_json::from_value(entry).ok())
            .collect();
        let root = rightkit_vault_sync::DeviceId::parse(&follow.root).ok();
        let (Some(entries), Some(root)) = (entries, root) else {
            return;
        };
        let now_ms = i64::try_from(now().saturating_mul(1000)).unwrap_or(i64::MAX);
        let mut list = rightkit_circle_list::Circle::new(&follow.account, root, 3_600_000, None);
        if list.update(&entries, now_ms).is_err() {
            return;
        }
        if let Some(trust) = crate::circle::trust(&list, now_ms, self.trust.removed.clone()) {
            self.trust = trust;
            self.inbox.computers(&self.trust.computers);
        }
    }

    fn answered(&mut self, signature: &str, refused: Option<Reason>) {
        if self.removing.remove(signature).is_some() {
            self.inbox.removal_answered(signature, refused);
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
        checker.set_computers(
            self.trust
                .computers
                .iter()
                .map(|peer| peer.address.clone())
                .collect(),
        );
        checker.restore(&self.trust.removed);
        if checker.apply_removals(list, now()) == Ok(true) {
            self.trust.removed = checker.removed().clone();
            self.inbox.removals(&self.trust.removed);
        }
    }

    /// This client's signature that it has stored `envelope`.
    fn confirmation(&self, envelope: &Envelope) -> FromClient {
        let signed = delivered_bytes(
            &envelope.mailbox,
            &envelope.from,
            &envelope.to,
            &envelope.id,
            &envelope.digest(),
        );
        FromClient::Confirm {
            from: envelope.from.clone(),
            id: envelope.id.clone(),
            signature: hex::encode(self.identity.keys().sign(&signed)),
        }
    }

    /// Did the receiver of the message `id` sign that it stored it? Checked with the key the list holds for it.
    fn proves(&self, id: &str, proof: Option<&Proof>) -> bool {
        let Some(proof) = proof else {
            return false;
        };
        let sending = self.outbox.get(id);
        if let Some(sending) = sending {
            if sending.envelope.to != proof.to || sending.envelope.digest() != proof.digest {
                return false;
            }
        }
        let mailbox = sending
            .map(|sending| sending.envelope.mailbox.clone())
            .or_else(|| id_of(&self.mailbox))
            .unwrap_or_default();
        let key = self
            .trust
            .computers
            .iter()
            .find(|c| c.address == proof.to)
            .map(|c| c.sign_key)
            .or_else(|| {
                let sealed_to = self
                    .sealed_to
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                sealed_to.get(&proof.to).copied()
            });
        let signed = delivered_bytes(
            &mailbox,
            &self.identity.address(),
            &proof.to,
            id,
            &proof.digest,
        );
        match (key, hex::decode(&proof.signature)) {
            (Some(key), Ok(signature)) => verify_signature(&key, &signed, &signature),
            _ => false,
        }
    }

    /// Checks the sender and opens the message.
    fn open(&self, envelope: &Envelope, accepted_at: u64) -> Result<Received, Untaken> {
        if envelope.to != self.identity.address() {
            return Err(Untaken::NotNow("not for this computer"));
        }
        if envelope.v != VERSION {
            return Err(Untaken::NotNow("made by another version"));
        }
        if Some(&envelope.mailbox) != id_of(&self.mailbox).as_ref() {
            return Err(Untaken::NotNow("made for another mailbox"));
        }
        // Its age counts from when the mailbox took it, which may be long after it was sent; the two clocks
        // agree within the skew, so an old message cannot be passed off as taken just now.
        let now = now();
        if accepted_at > now + CLOCK_SKEW_SECS
            || now.saturating_sub(accepted_at) > MAX_RETENTION_SECS + CLOCK_SKEW_SECS
            || envelope.sent_at > accepted_at + CLOCK_SKEW_SECS
            || accepted_at.saturating_sub(envelope.sent_at) > MAX_RETENTION_SECS + CLOCK_SKEW_SECS
        {
            return Err(Untaken::NotNow("the time it was sent is not possible"));
        }
        let (sender, session) = match &envelope.chain {
            Some(chain) => {
                let mut checker = Checker::new(self.trust.owners.clone());
                checker.restore(&self.trust.removed);
                // As of when it was sent: it may have waited past the session's end.
                let session = checker
                    .check(chain, envelope.sent_at)
                    .map_err(|no| match no {
                        Refused::Removed => Untaken::Never(Reason::Removed),
                        // An owner this computer has not read of yet.
                        Refused::NotOwner => Untaken::UnknownSender,
                        _ => Untaken::Never(Reason::BadSignature),
                    })?;
                if session.id != envelope.from {
                    return Err(Untaken::Never(Reason::BadSignature));
                }
                let sender = Peer {
                    address: session.id,
                    sign_key: session.keys.sign,
                    enc_key: session.keys.enc,
                };
                (sender, Some((session.parent, session.expires_at)))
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
                    .ok_or(Untaken::UnknownSender)?;
                (computer.clone(), None)
            }
        };
        if !envelope.is_well_formed(&sender.sign_key) {
            return Err(Untaken::Never(Reason::BadSignature));
        }
        let does_not_open = |_| Untaken::Never(Reason::DoesNotOpen);
        let route = Route {
            mailbox: &envelope.mailbox,
            id: &envelope.id,
            from: &envelope.from,
            to: &envelope.to,
        };
        let text = seal::open(
            &route,
            self.identity.keys().enc_seed(),
            &hex::decode(&envelope.encapsulated)
                .map_err(|_| Untaken::Never(Reason::DoesNotOpen))?,
            &hex::decode(&envelope.sealed).map_err(|_| Untaken::Never(Reason::DoesNotOpen))?,
        )
        .map_err(does_not_open)?;
        Ok(Received {
            id: envelope.id.clone(),
            from: envelope.from.clone(),
            cloud: session.is_some(),
            sent_at: envelope.sent_at,
            text,
            sender,
            session,
        })
    }
}

fn id_of(mailbox: &MailboxId) -> Option<String> {
    mailbox
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Why a delivered message was not stored by this client.
enum Untaken {
    /// It never can be: the mailbox drops it and tells the sender.
    Never(Reason),
    /// The trust does not name the sender yet.
    UnknownSender,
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
