//! WebRTC peer for remote desktop sessions, on `str0m`.

mod engine;
mod relay;
mod stun;

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Which end of the session this peer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Shares the screen: sends video.
    Host,
    /// Watches and controls: receives video.
    Viewer,
}

/// A TURN server over UDP with its short-lived credentials.
#[derive(Clone)]
pub struct TurnServer {
    /// Resolved address of the server.
    pub server: SocketAddr,
    /// Opaque user name.
    pub username: String,
    /// Credential for the user name.
    pub password: String,
}

/// How a peer reaches the other side.
#[derive(Clone)]
pub struct Config {
    /// Host or viewer.
    pub role: Role,
    /// Concrete local interface addresses to bind, one UDP socket each.
    pub addresses: Vec<IpAddr>,
    /// STUN servers for server-reflexive candidates.
    pub stun: Vec<SocketAddr>,
    /// Relay, when the owner allowed one.
    pub turn: Option<TurnServer>,
    /// Use relayed candidates only and ignore direct packets.
    pub relay_only: bool,
}

/// A session description to seal and send to the other side.
#[derive(Debug, Clone)]
pub struct Description {
    /// SDP text.
    pub sdp: String,
    /// DTLS certificate fingerprint of the sender, as `sha-256 AB:CD:..`.
    pub fingerprint: String,
}

/// Which of the two data channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Ordered and reliable.
    Control,
    /// Unordered and never retransmitted.
    Pointer,
}

/// What the peer reports.
#[derive(Debug)]
pub enum Event {
    /// A local candidate found after the description was made; send it to the other side.
    Candidate(String),
    /// ICE, DTLS and SRTP are up.
    Connected,
    /// ICE lost the path; `offer` restarts it.
    Disconnected,
    /// A data channel can be used.
    ChannelOpen(Channel),
    /// A message on a data channel.
    Data(Channel, Vec<u8>),
    /// One H.264 access unit in Annex B form.
    Video {
        /// The access unit.
        data: Vec<u8>,
        /// Sender's media time.
        time: Duration,
        /// False when something before this unit was lost; ask for a keyframe.
        contiguous: bool,
    },
    /// The viewer needs a keyframe from the encoder.
    KeyframeRequest,
    /// The TURN server refused an allocation.
    RelayFailed,
    /// The engine stopped, with the reason.
    Closed(String),
}

/// Kind of an ICE candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CandidateType {
    /// A local interface.
    Host,
    /// Seen through a NAT (STUN or learned from the peer).
    ServerReflexive,
    /// Through a TURN server.
    Relayed,
}

/// The candidate pair the engine is sending on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathInfo {
    /// Local candidate kind.
    pub local: CandidateType,
    /// Remote candidate kind.
    pub remote: CandidateType,
    /// Local candidate address.
    pub local_address: SocketAddr,
    /// Remote candidate address.
    pub remote_address: SocketAddr,
}

impl PathInfo {
    /// The kind of the whole path: relayed if either end is, else reflexive if either is.
    pub fn kind(&self) -> CandidateType {
        self.local.max(self.remote)
    }
}

/// Engine counters, refreshed about once a second.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    /// Selected pair, once connected.
    pub path: Option<PathInfo>,
    /// Bytes sent to the peer.
    pub bytes_sent: u64,
    /// Bytes received from the peer.
    pub bytes_received: u64,
    /// Round trip time of the selected pair.
    pub round_trip: Option<Duration>,
}

/// Why a call failed.
#[derive(Debug)]
pub enum Error {
    /// A socket could not be bound or used.
    Io(std::io::Error),
    /// No local address was given, or none matches the TURN server's family.
    NoAddress,
    /// The remote description does not carry the expected DTLS fingerprint.
    Fingerprint,
    /// The engine refused a description, candidate or frame.
    Rejected(String),
    /// Not connected yet, or the channel or track is not open.
    NotReady,
    /// The send buffer is full.
    Congested,
    /// The engine thread has stopped.
    Closed,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "socket: {error}"),
            Self::NoAddress => f.write_str("no usable local address"),
            Self::Fingerprint => f.write_str("DTLS fingerprint does not match"),
            Self::Rejected(reason) => write!(f, "rejected: {reason}"),
            Self::NotReady => f.write_str("not ready"),
            Self::Congested => f.write_str("send buffer full"),
            Self::Closed => f.write_str("peer closed"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

type Reply<T> = Sender<Result<T, Error>>;

enum Command {
    Offer(Reply<Description>),
    Answer(String, String, Reply<Description>),
    AcceptAnswer(String, String, Reply<()>),
    Candidate(String, Reply<()>),
    Turn(TurnServer, Reply<()>),
    Video(Vec<u8>, Duration, Reply<()>),
    Keyframe(Reply<()>),
    Send(Channel, Vec<u8>, Reply<()>),
    Stats(Reply<Stats>),
    Close,
}

/// One end of a WebRTC session, run on its own thread.
pub struct Peer {
    input: Sender<engine::Input>,
    events: Receiver<Event>,
    queued_video: Arc<AtomicUsize>,
    fingerprint: String,
    thread: Option<JoinHandle<()>>,
}

impl Peer {
    /// Binds the sockets and starts gathering candidates.
    pub fn new(config: Config) -> Result<Self, Error> {
        let (input, inbox) = mpsc::channel();
        let (outbox, events) = mpsc::channel();
        let queued_video = Arc::new(AtomicUsize::new(0));
        let engine = engine::Engine::new(config, input.clone(), outbox, queued_video.clone())?;
        let fingerprint = engine.fingerprint.clone();
        let thread = std::thread::Builder::new()
            .name("remote-desktop-rtc".into())
            .spawn(move || engine.run(inbox))?;
        Ok(Self {
            input,
            events,
            queued_video,
            fingerprint,
            thread: Some(thread),
        })
    }

    /// This peer's DTLS certificate fingerprint.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Makes an offer. Called again on an established session it restarts ICE.
    pub fn offer(&self) -> Result<Description, Error> {
        self.call(Command::Offer)
    }

    /// Answers an offer whose fingerprint must equal `expected_fingerprint`.
    pub fn answer(&self, sdp: &str, expected_fingerprint: &str) -> Result<Description, Error> {
        self.call(|reply| Command::Answer(sdp.into(), expected_fingerprint.into(), reply))
    }

    /// Takes the answer to our offer.
    pub fn accept_answer(&self, sdp: &str, expected_fingerprint: &str) -> Result<(), Error> {
        self.call(|reply| Command::AcceptAnswer(sdp.into(), expected_fingerprint.into(), reply))
    }

    /// Adds a trickled candidate from the other side.
    pub fn add_remote_candidate(&self, candidate: &str) -> Result<(), Error> {
        self.call(|reply| Command::Candidate(candidate.into(), reply))
    }

    /// Allocates on `server` for a peer that already runs, replacing an earlier allocation. The
    /// relayed candidate arrives as [`Event::Candidate`]; call `offer` to restart ICE. The DTLS
    /// certificate stays the same.
    pub fn set_turn(&self, server: TurnServer) -> Result<(), Error> {
        self.call(|reply| Command::Turn(server, reply))
    }

    /// Sends one encoded H.264 access unit (Annex B) captured at `time`.
    pub fn send_video(&self, data: Vec<u8>, time: Duration) -> Result<(), Error> {
        self.call(|reply| Command::Video(data, time, reply))
    }

    /// Asks the other side's encoder for a keyframe.
    pub fn request_keyframe(&self) -> Result<(), Error> {
        self.call(Command::Keyframe)
    }

    /// Sends a message on a data channel.
    pub fn send(&self, channel: Channel, data: Vec<u8>) -> Result<(), Error> {
        self.call(|reply| Command::Send(channel, data, reply))
    }

    /// Current counters and selected path.
    pub fn stats(&self) -> Result<Stats, Error> {
        self.call(Command::Stats)
    }

    /// The next event, waiting at most `timeout`.
    pub fn next_event(&self, timeout: Duration) -> Option<Event> {
        let event = self.events.recv_timeout(timeout).ok()?;
        if matches!(event, Event::Video { .. }) {
            self.queued_video.fetch_sub(1, Ordering::Relaxed);
        }
        Some(event)
    }

    fn call<T>(&self, command: impl FnOnce(Reply<T>) -> Command) -> Result<T, Error> {
        let (reply, answer) = mpsc::channel();
        self.input
            .send(engine::Input::Command(command(reply)))
            .map_err(|_| Error::Closed)?;
        answer.recv().map_err(|_| Error::Closed)?
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.input.send(engine::Input::Command(Command::Close));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
