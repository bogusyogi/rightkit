//! What both ends share: the peer, its sealed signaling and the path read from its stats.

use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use rightkit_mesh::seal::PairKeys;
use rightkit_mesh::signal_seal::{Fingerprint, Notice, Signal, SignalSession};
use rightkit_remote_desktop::ice::{Candidate, IceServer, SelectedPair};
use rightkit_remote_desktop_rtc::{CandidateType, Config, Event, Peer, Role, TurnServer};

use crate::Error;

/// Carries sealed signaling bytes between the two devices, in either direction, without reading
/// them: the device mesh, the owner's worker or anything else.
pub trait SignalRoute {
    /// Sends one envelope to the other device.
    ///
    /// # Errors
    /// When the route cannot take it.
    fn send(&mut self, envelope: Vec<u8>) -> io::Result<()>;

    /// The next envelope from the other device, without waiting.
    ///
    /// # Errors
    /// When the route is broken.
    fn recv(&mut self) -> io::Result<Option<Vec<u8>>>;
}

/// The pairing keys and the signaling session for one connection.
pub struct Signaling<R> {
    /// The newest pairing keys held for the other device.
    pub keys: PairKeys,
    /// This side's sealed session; new for every connection.
    pub session: SignalSession,
    /// How envelopes travel.
    pub route: R,
}

/// Where the peer binds and which STUN servers it asks.
#[derive(Clone, Debug, Default)]
pub struct PeerNetwork {
    /// Concrete local interface addresses.
    pub addresses: Vec<IpAddr>,
    /// Resolved STUN servers.
    pub stun: Vec<SocketAddr>,
    /// Host only: offer no direct candidate and ignore direct packets, so media can only take
    /// the owner's relay.
    pub relay_only: bool,
}

fn fingerprint_bytes(text: &str) -> Option<Fingerprint> {
    let (_, hex) = text.split_once(' ')?;
    let mut out = [0; 32];
    let mut parts = hex.split(':');
    for byte in &mut out {
        *byte = u8::from_str_radix(parts.next()?, 16).ok()?;
    }
    parts.next().is_none().then_some(out)
}

fn fingerprint_text(bytes: &Fingerprint) -> String {
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
    format!("sha-256 {}", hex.join(":"))
}

pub(crate) enum Incoming {
    Peer(Event),
    Ended(Notice),
}

pub(crate) struct Link<R> {
    pub(crate) peer: Option<Peer>,
    addresses: Vec<IpAddr>,
    signaling: Signaling<R>,
    generation: u32,
    received: u64,
    lost: bool,
}

impl<R: SignalRoute> Link<R> {
    pub(crate) fn new(
        role: Role,
        network: PeerNetwork,
        signaling: Signaling<R>,
    ) -> Result<Self, Error> {
        let addresses = network.addresses.clone();
        let peer = Peer::new(Config {
            role,
            addresses: network.addresses,
            stun: network.stun,
            turn: None,
            relay_only: network.relay_only,
        })?;
        Ok(Self {
            addresses,
            peer: Some(peer),
            signaling,
            generation: 1,
            received: 0,
            lost: false,
        })
    }

    fn seal(&mut self, signal: Signal, now_ms: u64) -> Result<(), Error> {
        let own = self
            .peer
            .as_ref()
            .and_then(|peer| fingerprint_bytes(peer.fingerprint()));
        let envelope = self.signaling.session.seal(
            &self.signaling.keys,
            self.generation,
            own,
            signal,
            now_ms,
        )?;
        self.signaling.route.send(envelope)?;
        Ok(())
    }

    /// Offers, or restarts ICE when called again.
    pub(crate) fn offer(&mut self, now_ms: u64) -> Result<(), Error> {
        let description = self.peer.as_ref().ok_or(Error::NotConnected)?.offer()?;
        self.seal(
            Signal::Offer {
                sdp: description.sdp,
            },
            now_ms,
        )
    }

    /// Gives the peer the first usable UDP TURN server of `servers`.
    pub(crate) fn set_turn(&mut self, servers: &[IceServer]) -> bool {
        let Some(peer) = self.peer.as_ref() else {
            return false;
        };
        servers
            .iter()
            .flat_map(|server| server.urls.iter().map(move |url| (server, url)))
            .filter_map(|(server, url)| {
                let address = url.strip_prefix("turn:")?;
                let (address, query) = address.split_once('?').unwrap_or((address, ""));
                if query.contains("transport=tcp") {
                    return None;
                }
                let server_address = address.to_socket_addrs().ok()?.find(|found| {
                    self.addresses
                        .iter()
                        .any(|local| local.is_ipv4() == found.is_ipv4())
                })?;
                Some(TurnServer {
                    server: server_address,
                    username: server.username.clone()?,
                    password: server.credential.clone()?,
                })
            })
            .next()
            .is_some_and(|turn| peer.set_turn(turn).is_ok())
    }

    pub(crate) fn restart(&mut self, now_ms: u64) -> Result<(), Error> {
        self.generation += 1;
        self.offer(now_ms)
    }

    /// Applies what arrived by signaling, then waits up to `wait` for peer events. An envelope
    /// that does not open changes nothing.
    pub(crate) fn poll(&mut self, now_ms: u64, wait: Duration) -> Vec<Incoming> {
        let mut out = Vec::new();
        let mut ended = Vec::new();
        while let Ok(Some(envelope)) = self.signaling.route.recv() {
            let keys = std::slice::from_ref(&self.signaling.keys);
            let Ok(opened) = self.signaling.session.open(keys, &envelope, now_ms) else {
                continue;
            };
            let expected = opened.fingerprint.as_ref().map(fingerprint_text);
            let Some(peer) = self.peer.as_ref() else {
                continue;
            };
            match (opened.signal, expected) {
                (Signal::Offer { sdp }, Some(expected)) => {
                    self.generation = opened.generation;
                    if let Ok(answer) = peer.answer(&sdp, &expected) {
                        // A lost answer shows as no path, which the path rules close.
                        let _ = self.seal(Signal::Answer { sdp: answer.sdp }, now_ms);
                    }
                }
                (Signal::Answer { sdp }, Some(expected)) => {
                    let _ = peer.accept_answer(&sdp, &expected);
                }
                (Signal::Candidate { candidate, .. }, _) => {
                    let _ = peer.add_remote_candidate(&candidate);
                }
                (Signal::Notice(Notice::Ready), _) => {}
                (Signal::Notice(notice), _) => ended.push(Incoming::Ended(notice)),
                _ => {}
            }
        }
        let mut wait = wait;
        while let Some(event) = self.peer.as_ref().and_then(|p| p.next_event(wait)) {
            wait = Duration::ZERO;
            match event {
                Event::Candidate(candidate) => {
                    let signal = Signal::Candidate {
                        candidate,
                        mid: None,
                        line: None,
                    };
                    let _ = self.seal(signal, now_ms);
                }
                event => {
                    match event {
                        Event::Disconnected => self.lost = true,
                        Event::Connected => self.lost = false,
                        _ => {}
                    }
                    out.push(Incoming::Peer(event));
                }
            }
        }
        // Last, so a stop reason already on the control channel is read first.
        out.append(&mut ended);
        out
    }

    /// The selected pair, or none before the connection or after it was lost.
    pub(crate) fn pair(&mut self) -> (Option<SelectedPair>, u64) {
        let Some(stats) = self.peer.as_ref().and_then(|p| p.stats().ok()) else {
            return (None, 0);
        };
        if stats.bytes_received > self.received {
            self.received = stats.bytes_received;
            self.lost = false;
        }
        let kind = |kind| match kind {
            CandidateType::Host => Candidate::Host,
            CandidateType::ServerReflexive => Candidate::ServerReflexive,
            CandidateType::Relayed => Candidate::Relay,
        };
        let pair = stats.path.filter(|_| !self.lost).map(|path| SelectedPair {
            local: kind(path.local),
            remote: kind(path.remote),
        });
        (pair, stats.bytes_sent.saturating_add(stats.bytes_received))
    }

    /// Tells the other side and closes the peer.
    pub(crate) fn close(&mut self, notice: Notice, now_ms: u64) {
        if self.peer.is_some() {
            // The control channel or the path timeout covers a route that is down.
            let _ = self.seal(Signal::Notice(notice), now_ms);
            self.peer = None;
        }
    }
}
