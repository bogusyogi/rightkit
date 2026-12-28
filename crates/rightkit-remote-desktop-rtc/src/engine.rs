//! The engine thread: `str0m` is sans-IO, so this owns the sockets, the clock and the timers.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::channel::{ChannelConfig, ChannelId, Reliability};
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, CandidateKind, IceConnectionState, Output, Rtc};

use crate::relay::{Relay, Relayed};
use crate::stun;
use crate::{
    CandidateType, Channel, Command, Config, Description, Error, Event, PathInfo, Role, Stats,
    TurnServer,
};

const QUEUED_VIDEO_LIMIT: usize = 60;
const IDLE: Duration = Duration::from_millis(200);
const STUN_RETRY: Duration = Duration::from_millis(500);
const STUN_ATTEMPTS: u8 = 5;
/// Socket errors in a row that are retried at once: a burst of ICMP reports clears in these.
const PROMPT_ERRORS: u32 = 16;
/// The wait before each further retry, so a socket that stays broken does not spin a core.
const ERROR_PAUSE: Duration = Duration::from_millis(10);

pub(crate) enum Input {
    Command(Command),
    Datagram(usize, SocketAddr, Vec<u8>),
}

struct Socket {
    socket: UdpSocket,
    local: SocketAddr,
    reader: Option<JoinHandle<()>>,
}

struct Reflexive {
    socket: usize,
    server: SocketAddr,
    transaction: stun::Transaction,
    sent: u8,
    due: Instant,
}

pub(crate) struct Engine {
    rtc: Rtc,
    pub(crate) fingerprint: String,
    role: Role,
    relay_only: bool,
    sockets: Vec<Socket>,
    stop: Arc<AtomicBool>,
    reflexive: Vec<Reflexive>,
    relay: Option<Relay>,
    remote: HashMap<SocketAddr, CandidateType>,
    local: HashMap<SocketAddr, CandidateType>,
    mid: Option<Mid>,
    channels: HashMap<ChannelId, Channel>,
    pending: Option<SdpPendingOffer>,
    stats: Stats,
    events: Sender<Event>,
    queued_video: Arc<AtomicUsize>,
    lost_video: bool,
}

fn rejected(error: impl std::fmt::Display) -> Error {
    Error::Rejected(error.to_string())
}

fn channel_config(channel: Channel) -> ChannelConfig {
    let (label, ordered, reliability) = match channel {
        Channel::Control => ("control", true, Reliability::Reliable),
        Channel::Pointer => (
            "pointer",
            false,
            Reliability::MaxRetransmits { retransmits: 0 },
        ),
    };
    ChannelConfig {
        label: label.into(),
        ordered,
        reliability,
        ..Default::default()
    }
}

fn candidate_type(kind: CandidateKind) -> CandidateType {
    match kind {
        CandidateKind::Host => CandidateType::Host,
        CandidateKind::Relayed => CandidateType::Relayed,
        _ => CandidateType::ServerReflexive,
    }
}

fn check_fingerprint(sdp: &str, expected: &str) -> Result<(), Error> {
    let mut found = sdp
        .lines()
        .filter_map(|line| line.trim().strip_prefix("a=fingerprint:"))
        .peekable();
    if found.peek().is_some() && found.all(|value| value.eq_ignore_ascii_case(expected.trim())) {
        Ok(())
    } else {
        Err(Error::Fingerprint)
    }
}

fn read(
    mut receive: impl FnMut(&mut [u8]) -> io::Result<(usize, SocketAddr)>,
    index: usize,
    input: Sender<Input>,
    stop: Arc<AtomicBool>,
) {
    let mut buffer = vec![0; 65_536];
    let mut errors = 0_u32;
    while !stop.load(Ordering::Relaxed) {
        match receive(&mut buffer) {
            Ok((length, from)) => {
                errors = 0;
                let datagram = Input::Datagram(index, from, buffer[..length].to_vec());
                if input.send(datagram).is_err() {
                    break;
                }
            }
            // The read timeout already waited.
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                errors = 0;
            }
            // No error ends the reader: an ICMP port unreachable arrives as one (WSAECONNRESET
            // on Windows) and the socket still works. The stop flag ends the loop.
            Err(_) => {
                errors = errors.saturating_add(1);
                if errors > PROMPT_ERRORS {
                    std::thread::sleep(ERROR_PAUSE);
                }
            }
        }
    }
}

/// Ends and joins the socket readers, also when setup fails after some have started.
impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for socket in &mut self.sockets {
            // Wakes the reader at once; its read timeout is the fallback.
            let _ = socket.socket.send_to(&[], socket.local);
            if let Some(reader) = socket.reader.take() {
                let _ = reader.join();
            }
        }
    }
}

impl Engine {
    pub(crate) fn new(
        config: Config,
        input: Sender<Input>,
        events: Sender<Event>,
        queued_video: Arc<AtomicUsize>,
    ) -> Result<Self, Error> {
        if config.addresses.is_empty() || config.addresses.iter().any(IpAddr::is_unspecified) {
            return Err(Error::NoAddress);
        }
        let mut rtc = Rtc::builder()
            .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
            .clear_codecs()
            .enable_h264(true)
            .set_stats_interval(Some(Duration::from_secs(1)))
            .build(Instant::now());
        let fingerprint = {
            let direct = rtc.direct_api();
            let print = direct.local_dtls_fingerprint();
            let bytes: Vec<String> = print.bytes.iter().map(|b| format!("{b:02X}")).collect();
            format!("{} {}", print.hash_func, bytes.join(":"))
        };
        let mut engine = Self {
            rtc,
            fingerprint,
            role: config.role,
            relay_only: config.relay_only,
            sockets: Vec::new(),
            stop: Arc::new(AtomicBool::new(false)),
            reflexive: Vec::new(),
            relay: None,
            remote: HashMap::new(),
            local: HashMap::new(),
            mid: None,
            channels: HashMap::new(),
            pending: None,
            stats: Stats::default(),
            events,
            queued_video,
            lost_video: false,
        };
        let mut unbound = None;
        for address in &config.addresses {
            // An interface can go away between listing and binding; the others still serve.
            let socket = match UdpSocket::bind((*address, 0)) {
                Ok(socket) => socket,
                Err(error) => {
                    unbound = Some(error);
                    continue;
                }
            };
            socket.set_read_timeout(Some(IDLE))?;
            let local = socket.local_addr()?;
            let index = engine.sockets.len();
            let (clone, input, stop) = (socket.try_clone()?, input.clone(), engine.stop.clone());
            let reader = std::thread::Builder::new()
                .name("remote-desktop-rtc-socket".into())
                .spawn(move || {
                    read(|buffer| clone.recv_from(buffer), index, input, stop);
                })?;
            engine.sockets.push(Socket {
                socket,
                local,
                reader: Some(reader),
            });
            if !config.relay_only {
                let candidate = Candidate::host(local, Protocol::Udp).map_err(rejected)?;
                engine.add_local(candidate);
                for server in config
                    .stun
                    .iter()
                    .filter(|s| s.is_ipv4() == local.is_ipv4())
                {
                    let mut transaction = [0; 12];
                    getrandom::fill(&mut transaction).map_err(rejected)?;
                    engine.reflexive.push(Reflexive {
                        socket: index,
                        server: *server,
                        transaction,
                        sent: 0,
                        due: Instant::now(),
                    });
                }
            }
        }
        if engine.sockets.is_empty() {
            return Err(unbound.map_or(Error::NoAddress, Error::Io));
        }
        if let Some(turn) = &config.turn {
            engine.set_turn(turn)?;
        }
        Ok(engine)
    }

    fn set_turn(&mut self, turn: &TurnServer) -> Result<(), Error> {
        let (index, local) = self
            .sockets
            .iter()
            .enumerate()
            .map(|(index, socket)| (index, socket.local))
            .find(|(_, local)| local.is_ipv4() == turn.server.is_ipv4())
            .ok_or(Error::NoAddress)?;
        if let Some(old) = &mut self.relay {
            old.release(&self.sockets[old.socket].socket);
        }
        let mut relay = Relay::new(turn, index, local);
        for address in self.remote.keys() {
            if address.is_ipv4() == turn.server.is_ipv4() {
                relay.permit(*address);
            }
        }
        self.relay = Some(relay);
        Ok(())
    }

    pub(crate) fn run(mut self, inbox: Receiver<Input>) {
        loop {
            let deadline = match self.drive() {
                Ok(deadline) => deadline,
                Err(reason) => {
                    let _ = self.events.send(Event::Closed(reason.to_string()));
                    break;
                }
            };
            match inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Input::Command(Command::Close)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Input::Command(command)) => self.command(command),
                Ok(Input::Datagram(socket, from, data)) => self.datagram(socket, from, &data),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        self.shut_down();
    }

    fn shut_down(&mut self) {
        let _ = self.rtc.close();
        while let Ok(Output::Transmit(transmit)) = self.rtc.poll_output() {
            self.transmit(transmit.source, transmit.destination, &transmit.contents);
        }
        if let Some(relay) = &mut self.relay {
            relay.release(&self.sockets[relay.socket].socket);
        }
    }

    /// Fires timers and drains output; returns when to wake next.
    fn drive(&mut self) -> Result<Instant, str0m::RtcError> {
        let now = Instant::now();
        let mut deadline = now + IDLE;
        for query in &mut self.reflexive {
            if query.due <= now && query.sent < STUN_ATTEMPTS {
                let request = stun::binding_request(&query.transaction);
                let _ = self.sockets[query.socket]
                    .socket
                    .send_to(&request, query.server);
                query.sent += 1;
                query.due = now + STUN_RETRY;
            }
        }
        if let Some(relay) = &mut self.relay {
            let (news, due) = relay.drive(&self.sockets[relay.socket].socket);
            let local = self.sockets[relay.socket].local;
            deadline = due.map_or(deadline, |due| deadline.min(due));
            for item in news {
                match item {
                    Relayed::Allocated(address) => {
                        if let Ok(candidate) = Candidate::relayed(address, local, Protocol::Udp) {
                            self.trickle(candidate);
                        }
                    }
                    Relayed::Failed => {
                        let _ = self.events.send(Event::RelayFailed);
                    }
                }
            }
        }
        self.rtc
            .handle_input(str0m::Input::Timeout(Instant::now()))?;
        loop {
            match self.rtc.poll_output()? {
                Output::Timeout(at) => return Ok(deadline.min(at)),
                Output::Transmit(transmit) => {
                    self.transmit(transmit.source, transmit.destination, &transmit.contents);
                }
                Output::Event(event) => self.event(event),
            }
        }
    }

    fn transmit(&mut self, source: SocketAddr, destination: SocketAddr, data: &[u8]) {
        if let Some(relay) = &mut self.relay {
            if relay.address == Some(source) {
                relay.send(&self.sockets[relay.socket].socket, destination, data);
                return;
            }
        }
        if let Some(socket) = self.sockets.iter().find(|s| s.local == source) {
            let _ = socket.socket.send_to(data, destination);
        }
    }

    fn datagram(&mut self, socket: usize, from: SocketAddr, data: &[u8]) {
        let local = self.sockets[socket].local;
        if let Some(relay) = &mut self.relay {
            if relay.socket == socket && relay.server == from {
                if let (Some((peer, data)), Some(address)) =
                    (relay.receive(local, data), relay.address)
                {
                    self.receive(peer, address, &data);
                    return;
                }
                // A TURN server also answers STUN binding, so fall through for that.
            }
        }
        if let Some((transaction, mapped)) = stun::binding_response(data) {
            let query = self.reflexive.iter().position(|q| {
                q.socket == socket && q.server == from && q.transaction == transaction
            });
            if let Some(query) = query {
                self.reflexive.remove(query);
                if mapped != local {
                    if let Ok(candidate) = Candidate::server_reflexive(mapped, local, Protocol::Udp)
                    {
                        self.trickle(candidate);
                    }
                }
                return;
            }
        }
        if !self.relay_only {
            self.receive(from, local, data);
        }
    }

    fn receive(&mut self, source: SocketAddr, destination: SocketAddr, data: &[u8]) {
        let Ok(receive) = Receive::new(Protocol::Udp, source, destination, data) else {
            return;
        };
        let input = str0m::Input::Receive(Instant::now(), receive);
        if self.rtc.accepts(&input) {
            // A bad packet from the network must not end the session.
            let _ = self.rtc.handle_input(input);
        }
    }

    fn add_local(&mut self, candidate: Candidate) -> Option<String> {
        let kind = candidate_type(candidate.kind());
        let address = match kind {
            CandidateType::Relayed => candidate.addr(),
            _ => candidate.local(),
        };
        let added = self.rtc.add_local_candidate(candidate)?.to_sdp_string();
        self.local.entry(address).or_insert(kind);
        Some(added)
    }

    fn trickle(&mut self, candidate: Candidate) {
        if let Some(candidate) = self.add_local(candidate) {
            let _ = self.events.send(Event::Candidate(candidate));
        }
    }

    fn note_remote(&mut self, candidate: &Candidate) {
        self.remote
            .insert(candidate.addr(), candidate_type(candidate.kind()));
        if let Some(relay) = &mut self.relay {
            if relay.server.is_ipv4() == candidate.addr().is_ipv4() {
                relay.permit(candidate.addr());
            }
        }
    }

    fn note_description(&mut self, sdp: &str) {
        for line in sdp.lines() {
            if let Some(value) = line.trim().strip_prefix("a=candidate:") {
                if let Ok(candidate) = Candidate::from_sdp_string(&format!("candidate:{value}")) {
                    self.note_remote(&candidate);
                }
            }
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Offer(reply) => {
                let _ = reply.send(self.offer());
            }
            Command::Answer(sdp, expected, reply) => {
                let _ = reply.send(self.answer(&sdp, &expected));
            }
            Command::AcceptAnswer(sdp, expected, reply) => {
                let _ = reply.send(self.accept_answer(&sdp, &expected));
            }
            Command::Candidate(candidate, reply) => {
                let result = Candidate::from_sdp_string(&candidate)
                    .map_err(rejected)
                    .map(|candidate| {
                        self.note_remote(&candidate);
                        self.rtc.add_remote_candidate(candidate);
                    });
                let _ = reply.send(result);
            }
            Command::Turn(server, reply) => {
                let _ = reply.send(self.set_turn(&server));
            }
            Command::Video(data, time, reply) => {
                let _ = reply.send(self.video(data, time));
            }
            Command::Keyframe(reply) => {
                let _ = reply.send(self.keyframe());
            }
            Command::Send(channel, data, reply) => {
                let _ = reply.send(self.send(channel, &data));
            }
            Command::Stats(reply) => {
                let _ = reply.send(Ok(self.stats.clone()));
            }
            Command::Close => {}
        }
    }

    fn description(&self, sdp: String) -> Description {
        Description {
            sdp,
            fingerprint: self.fingerprint.clone(),
        }
    }

    fn offer(&mut self) -> Result<Description, Error> {
        let mut changes = self.rtc.sdp_api();
        let mut channels = Vec::new();
        let mut mid = None;
        if self.mid.is_none() {
            let direction = match self.role {
                Role::Host => Direction::SendOnly,
                Role::Viewer => Direction::RecvOnly,
            };
            mid = Some(changes.add_media(MediaKind::Video, direction, None, None, None));
            for channel in [Channel::Control, Channel::Pointer] {
                let id = changes.add_channel_with_config(channel_config(channel));
                channels.push((id, channel));
            }
        } else {
            changes.ice_restart(true);
        }
        let (offer, pending) = changes.apply().ok_or(Error::NotReady)?;
        self.mid = self.mid.or(mid);
        self.channels.extend(channels);
        self.pending = Some(pending);
        Ok(self.description(offer.to_sdp_string()))
    }

    fn answer(&mut self, sdp: &str, expected: &str) -> Result<Description, Error> {
        check_fingerprint(sdp, expected)?;
        let offer = SdpOffer::from_sdp_string(sdp).map_err(rejected)?;
        let answer = self.rtc.sdp_api().accept_offer(offer).map_err(rejected)?;
        self.pending = None;
        self.note_description(sdp);
        Ok(self.description(answer.to_sdp_string()))
    }

    fn accept_answer(&mut self, sdp: &str, expected: &str) -> Result<(), Error> {
        check_fingerprint(sdp, expected)?;
        let answer = SdpAnswer::from_sdp_string(sdp).map_err(rejected)?;
        let pending = self.pending.take().ok_or(Error::NotReady)?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(rejected)?;
        self.note_description(sdp);
        Ok(())
    }

    fn video(&mut self, data: Vec<u8>, time: Duration) -> Result<(), Error> {
        if !self.rtc.is_connected() {
            return Err(Error::NotReady);
        }
        let mid = self.mid.ok_or(Error::NotReady)?;
        let writer = self.rtc.writer(mid).ok_or(Error::NotReady)?;
        let pt = writer
            .payload_params()
            .find(|p| {
                let spec = p.spec();
                spec.codec == Codec::H264 && spec.format.packetization_mode == Some(1)
            })
            .ok_or(Error::NotReady)?
            .pt();
        let ticks = u64::try_from(time.as_micros() * 9 / 100).unwrap_or(u64::MAX);
        let media_time = MediaTime::new(ticks, Frequency::NINETY_KHZ);
        writer
            .write(pt, Instant::now(), media_time, data)
            .map_err(rejected)
    }

    fn keyframe(&mut self) -> Result<(), Error> {
        let mid = self.mid.ok_or(Error::NotReady)?;
        let mut writer = self.rtc.writer(mid).ok_or(Error::NotReady)?;
        writer
            .request_keyframe(None, KeyframeRequestKind::Pli)
            .map_err(rejected)
    }

    fn send(&mut self, channel: Channel, data: &[u8]) -> Result<(), Error> {
        let id = self
            .channels
            .iter()
            .find_map(|(id, c)| (*c == channel).then_some(*id))
            .ok_or(Error::NotReady)?;
        let mut open = self.rtc.channel(id).ok_or(Error::NotReady)?;
        if open.write(true, data).map_err(rejected)? {
            Ok(())
        } else {
            Err(Error::Congested)
        }
    }

    fn event(&mut self, event: str0m::Event) {
        let report = match event {
            str0m::Event::Connected => Event::Connected,
            str0m::Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                Event::Disconnected
            }
            str0m::Event::MediaAdded(media) => {
                self.mid = Some(media.mid);
                return;
            }
            str0m::Event::ChannelOpen(id, label) => {
                let channel = match label.as_str() {
                    "control" => Channel::Control,
                    "pointer" => Channel::Pointer,
                    _ => return,
                };
                self.channels.insert(id, channel);
                Event::ChannelOpen(channel)
            }
            str0m::Event::ChannelData(message) => match self.channels.get(&message.id) {
                Some(channel) => Event::Data(*channel, message.data),
                None => return,
            },
            str0m::Event::MediaData(media) => {
                if self.queued_video.load(Ordering::Relaxed) >= QUEUED_VIDEO_LIMIT {
                    self.lost_video = true;
                    return;
                }
                self.queued_video.fetch_add(1, Ordering::Relaxed);
                let time = Duration::from_micros(media.time.rebase(Frequency::MICROS).numer());
                Event::Video {
                    contiguous: media.contiguous && !std::mem::take(&mut self.lost_video),
                    data: media.data.to_vec(),
                    time,
                }
            }
            str0m::Event::KeyframeRequest(_) => Event::KeyframeRequest,
            str0m::Event::PeerStats(stats) => {
                self.stats.bytes_sent = stats.peer_bytes_tx;
                self.stats.bytes_received = stats.peer_bytes_rx;
                self.stats.round_trip = stats.rtt;
                if let Some(pair) = stats.selected_candidate_pair {
                    let (local, remote) = (pair.local.addr, pair.remote.addr);
                    self.stats.round_trip = pair.current_round_trip_time.or(stats.rtt);
                    // An address neither side signalled was learned from a check: peer reflexive.
                    let kind = |known: &HashMap<SocketAddr, CandidateType>, address| {
                        known
                            .get(address)
                            .copied()
                            .unwrap_or(CandidateType::ServerReflexive)
                    };
                    self.stats.path = Some(PathInfo {
                        local: kind(&self.local, &local),
                        remote: kind(&self.remote, &remote),
                        local_address: local,
                        remote_address: remote,
                    });
                }
                return;
            }
            _ => return,
        };
        let _ = self.events.send(report);
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;
    use std::sync::mpsc;

    use super::*;

    const LOOPBACK: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    /// TEST-NET-1: no computer has it, so it cannot be bound.
    const NOT_OURS: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));

    fn engine(
        addresses: Vec<IpAddr>,
        turn: Option<TurnServer>,
    ) -> (Result<Engine, Error>, Receiver<Input>) {
        let (input, inbox) = mpsc::channel();
        let config = Config {
            role: Role::Host,
            addresses,
            stun: Vec::new(),
            turn,
            relay_only: false,
        };
        let engine = Engine::new(config, input, mpsc::channel().0, Arc::default());
        (engine, inbox)
    }

    #[test]
    fn a_setup_that_fails_late_ends_the_socket_readers() {
        // No IPv6 socket for this server, so setup fails after the reader started.
        let turn = TurnServer {
            server: (Ipv6Addr::LOCALHOST, 3478).into(),
            username: "user".into(),
            password: "pass".into(),
        };
        let (engine, inbox) = engine(vec![LOOPBACK], Some(turn));
        assert!(matches!(engine, Err(Error::NoAddress)));
        // Each reader holds a sender: the channel closes only when all of them ended.
        assert!(matches!(
            inbox.recv_timeout(Duration::from_secs(2)),
            Err(RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn an_address_that_cannot_be_bound_is_skipped() {
        let (some, _inbox) = engine(vec![NOT_OURS, LOOPBACK], None);
        assert_eq!(some.map(|engine| engine.sockets.len()).ok(), Some(1));
        let (none, _inbox) = engine(vec![NOT_OURS], None);
        assert!(matches!(none, Err(Error::Io(_))));
    }

    #[test]
    fn a_socket_that_stays_broken_does_not_spin() {
        let stop = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let (input, _inbox) = mpsc::channel();
        let reader = {
            let (stop, calls) = (stop.clone(), calls.clone());
            std::thread::spawn(move || {
                let broken = |_: &mut [u8]| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Err(io::Error::from(ErrorKind::NotConnected))
                };
                read(broken, 0, input, stop);
            })
        };
        std::thread::sleep(Duration::from_millis(300));
        stop.store(true, Ordering::Relaxed);
        reader.join().unwrap();
        let calls = calls.load(Ordering::Relaxed);
        assert!(calls < 100, "{calls} reads in 300 ms");
    }

    #[test]
    fn resets_from_an_unreachable_port_do_not_end_the_reader() {
        let stop = Arc::new(AtomicBool::new(false));
        let (input, inbox) = mpsc::channel();
        let mut resets = 40;
        let from = SocketAddr::from((LOOPBACK, 9));
        let reader = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let receive = move |buffer: &mut [u8]| {
                    if resets > 0 {
                        resets -= 1;
                        return Err(io::Error::from(ErrorKind::ConnectionReset));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                    buffer[0] = 7;
                    Ok((1, from))
                };
                read(receive, 0, input, stop);
            })
        };
        let got = inbox.recv_timeout(Duration::from_secs(2));
        assert!(matches!(got, Ok(Input::Datagram(0, _, data)) if data == [7]));
        stop.store(true, Ordering::Relaxed);
        reader.join().unwrap();
    }
}
