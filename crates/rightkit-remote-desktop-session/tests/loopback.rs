use std::cell::RefCell;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use turn_client_proto::stun::Instant as TurnInstant;
use turn_client_proto::stun::agent::Transmit;
use turn_client_proto::types::TransportType;
use turn_server_proto::api::{TurnServerApi, TurnServerPollRet};

use rightkit_remote_desktop_session::{
    Button, CaptureParams, Closed, Display, Error, FrameSink, Grant, HostEvent, HostSession, Input,
    Issuance, KEYFRAME_INTERVAL_MS, Ledger, PairKeys, Path, PeerNetwork, Refused, RelayPolicy,
    Scope, ScreenHost, SignalRoute, SignalSession, Signaling, StopReason, ViewerEvent,
    ViewerSession,
};

const HOST: [u8; 32] = [1; 32];
const PHONE: [u8; 32] = [2; 32];
const KEY_A: u16 = 0x04;

struct Memory(Sender<Vec<u8>>, Receiver<Vec<u8>>);

impl SignalRoute for Memory {
    fn send(&mut self, envelope: Vec<u8>) -> std::io::Result<()> {
        // The other end may already be gone.
        let _ = self.0.send(envelope);
        Ok(())
    }

    fn recv(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        Ok(self.1.try_recv().ok())
    }
}

#[derive(Default)]
struct Desktop {
    sink: Option<FrameSink>,
    capturing: bool,
    starts: usize,
    keyframes: usize,
    injected: Vec<Input>,
}

struct Recorder(Rc<RefCell<Desktop>>);

impl ScreenHost for Recorder {
    fn geometry(&mut self) -> Vec<Display> {
        vec![Display {
            id: 7,
            width: 1920,
            height: 1080,
            scale_percent: 100,
        }]
    }

    fn start(&mut self, _display: u32, _params: CaptureParams, frames: FrameSink) -> bool {
        let mut desktop = self.0.borrow_mut();
        desktop.sink = Some(frames);
        desktop.capturing = true;
        desktop.starts += 1;
        true
    }

    fn stop(&mut self) {
        self.0.borrow_mut().capturing = false;
    }

    fn keyframe(&mut self) {
        self.0.borrow_mut().keyframes += 1;
    }

    fn set_bitrate(&mut self, _bits_per_second: u32) {}

    fn inject(&mut self, input: Input) {
        self.0.borrow_mut().injected.push(input);
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(since.as_millis()).unwrap()
}

fn frame() -> Vec<u8> {
    let mut frame = vec![0, 0, 0, 1, 0x65];
    frame.extend((0..3000_u32).map(|i| (i % 250) as u8 + 1));
    frame
}

fn signaling(local: [u8; 32], peer: [u8; 32], route: Memory) -> Signaling<Memory> {
    let (send, recv) = if local == HOST { (4, 5) } else { (5, 4) };
    Signaling {
        keys: PairKeys {
            peer,
            epoch: 1,
            send: [send; 32],
            recv: [recv; 32],
        },
        session: SignalSession::new(local, peer, "memory", [9; 16], Scope::Control).unwrap(),
        route,
    }
}

struct Pair {
    host: HostSession<Recorder, Memory>,
    viewer: ViewerSession<Memory>,
    desktop: Rc<RefCell<Desktop>>,
    host_seen: Vec<HostEvent>,
    viewer_seen: Vec<ViewerEvent>,
}

impl Pair {
    fn turn(&mut self) {
        let sink = self.desktop.borrow().sink.clone();
        if let Some(sink) = sink {
            sink.send(frame(), Duration::from_millis(now() % 1_000_000));
        }
        let wait = Duration::from_millis(5);
        self.host_seen.extend(self.host.step(now(), wait));
        self.viewer_seen.extend(self.viewer.step(now(), wait));
    }

    fn until(&mut self, what: &str, done: impl Fn(&Pair) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out: {what}");
            self.turn();
        }
    }

    fn frames(&self) -> usize {
        self.viewer_seen
            .iter()
            .filter(|e| matches!(e, ViewerEvent::Frame { .. }))
            .count()
    }
}

#[test]
fn view_then_control_then_revoke() {
    let network = || PeerNetwork {
        addresses: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
        stun: Vec::new(),
        relay_only: false,
    };
    let (to_viewer, at_viewer) = mpsc::channel();
    let (to_host, at_host) = mpsc::channel();
    let desktop = Rc::new(RefCell::new(Desktop::default()));
    let none = HostSession::new(
        Recorder(desktop.clone()),
        "phone",
        None,
        network(),
        signaling(HOST, PHONE, Memory(mpsc::channel().0, mpsc::channel().1)),
        None,
        now(),
    );
    assert!(matches!(none, Err(Error::NotGranted)));

    let host = HostSession::new(
        Recorder(desktop.clone()),
        "phone",
        Some(Grant {
            scope: Scope::Control,
            relay: RelayPolicy::default(),
        }),
        network(),
        signaling(HOST, PHONE, Memory(to_viewer, at_host)),
        None,
        now(),
    )
    .unwrap();
    let viewer = ViewerSession::new(
        network(),
        signaling(PHONE, HOST, Memory(to_host, at_viewer)),
    )
    .unwrap();
    let mut pair = Pair {
        host,
        viewer,
        desktop,
        host_seen: Vec::new(),
        viewer_seen: Vec::new(),
    };

    pair.until("a frame", |p| {
        p.frames() > 0 && p.viewer.geometry().is_some()
    });
    assert!(
        pair.viewer_seen.contains(&ViewerEvent::Frame {
            data: frame(),
            time: pair
                .viewer_seen
                .iter()
                .find_map(|e| match e {
                    ViewerEvent::Frame { time, .. } => Some(*time),
                    _ => None,
                })
                .unwrap(),
        })
    );
    assert!(!pair.viewer.stale(now()));

    pair.viewer.button(Button::Left, true, 100, 200).unwrap();
    pair.until("refusal", |p| {
        p.host_seen.contains(&HostEvent::Refused(Refused::ViewOnly))
    });
    assert!(pair.desktop.borrow().injected.is_empty());

    pair.viewer.request_control().unwrap();
    pair.until("request", |p| {
        p.host_seen.contains(&HostEvent::ControlRequested)
    });
    pair.host.grant_control().unwrap();
    pair.until("lease", |p| p.viewer.controlling());
    pair.viewer.button(Button::Left, true, 100, 200).unwrap();
    pair.viewer.button(Button::Left, false, 100, 200).unwrap();
    pair.viewer.key(KEY_A, true).unwrap();
    pair.until("input", |p| p.desktop.borrow().injected.len() >= 5);
    let at = Input::Move {
        display_id: 7,
        x: 100,
        y: 200,
    };
    let button = |down| Input::Button {
        button: Button::Left,
        down,
    };
    let key = |down| Input::Key { key: KEY_A, down };
    assert_eq!(
        pair.desktop.borrow().injected,
        [at, button(true), at, button(false), key(true)]
    );

    pair.host.revoke(now());
    assert!(!pair.desktop.borrow().capturing);
    assert_eq!(pair.desktop.borrow().injected.last(), Some(&key(false)));
    let sink = pair.desktop.borrow().sink.clone().unwrap();
    assert!(!sink.send(frame(), Duration::ZERO));

    pair.until("viewer end", |p| {
        p.viewer_seen
            .contains(&ViewerEvent::Ended(Some(StopReason::Revoked)))
    });
    assert!(pair.host_seen.contains(&HostEvent::Ended(Closed::Stopped)));
    let frames = pair.frames();
    for _ in 0..20 {
        pair.turn();
    }
    assert_eq!(pair.frames(), frames);
    assert!(matches!(
        pair.viewer.key(KEY_A, true),
        Err(Error::NotConnected)
    ));
    assert_eq!(pair.desktop.borrow().injected.len(), 6);
}

/// A connected view-only pair with a picture.
fn watching() -> Pair {
    let (to_viewer, at_viewer) = mpsc::channel();
    let (to_host, at_host) = mpsc::channel();
    let desktop = Rc::new(RefCell::new(Desktop::default()));
    let host = HostSession::new(
        Recorder(desktop.clone()),
        "phone",
        Some(Grant {
            scope: Scope::Control,
            relay: RelayPolicy::default(),
        }),
        network(false),
        signaling(HOST, PHONE, Memory(to_viewer, at_host)),
        None,
        now(),
    )
    .unwrap();
    let route = Memory(to_host, at_viewer);
    let viewer = ViewerSession::new(network(false), signaling(PHONE, HOST, route)).unwrap();
    let mut pair = Pair {
        host,
        viewer,
        desktop,
        host_seen: Vec::new(),
        viewer_seen: Vec::new(),
    };
    pair.until("a frame", |p| {
        p.frames() > 0 && p.viewer.geometry().is_some()
    });
    pair
}

#[test]
fn the_picture_comes_back_after_the_screen_unlocks() {
    let mut pair = watching();
    pair.host.set_locked(true);
    assert!(!pair.desktop.borrow().capturing);
    for _ in 0..20 {
        pair.turn();
    }
    assert_eq!(pair.desktop.borrow().starts, 1);
    let frames = pair.frames();

    pair.host.set_locked(false);
    // A started capture begins with a keyframe.
    assert!(pair.desktop.borrow().capturing);
    assert_eq!(pair.desktop.borrow().starts, 2);
    pair.until("a new frame", |p| p.frames() > frames);
}

#[test]
fn a_broken_decoder_cannot_flood_the_host_with_keyframe_requests() {
    let mut pair = watching();
    // No more pictures, so the host has no reason of its own to make a keyframe.
    pair.desktop.borrow_mut().sink = None;
    let settle = |pair: &mut Pair| {
        let until = Instant::now() + Duration::from_millis(400);
        while Instant::now() < until {
            let wait = Duration::from_millis(5);
            pair.host.step(now(), wait);
            pair.viewer.step(now(), wait);
        }
    };
    settle(&mut pair);
    pair.desktop.borrow_mut().keyframes = 0;
    let at = now();
    let ask_often = |pair: &mut Pair, at: u64| {
        for _ in 0..20 {
            pair.viewer.request_keyframe(at).unwrap();
            pair.host.step(now(), Duration::from_millis(10));
        }
        settle(pair);
    };

    ask_often(&mut pair, at);
    assert_eq!(pair.desktop.borrow().keyframes, 1);
    ask_often(&mut pair, at + KEYFRAME_INTERVAL_MS - 1);
    assert_eq!(pair.desktop.borrow().keyframes, 1);
    ask_often(&mut pair, at + KEYFRAME_INTERVAL_MS);
    assert_eq!(pair.desktop.borrow().keyframes, 2);

    pair.host.stop(now());
    pair.until("viewer end", |p| {
        p.viewer_seen
            .iter()
            .any(|e| matches!(e, ViewerEvent::Ended(_)))
    });
    assert!(matches!(
        pair.viewer.request_keyframe(at + 3 * KEYFRAME_INTERVAL_MS),
        Err(Error::NotConnected)
    ));
}

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn network(relay_only: bool) -> PeerNetwork {
    PeerNetwork {
        addresses: vec![LOOPBACK],
        stun: Vec::new(),
        relay_only,
    }
}

fn relay_host(
    desktop: &Rc<RefCell<Desktop>>,
    device_grant: bool,
    route: Memory,
) -> HostSession<Recorder, Memory> {
    HostSession::new(
        Recorder(desktop.clone()),
        "phone",
        Some(Grant {
            scope: Scope::Control,
            relay: RelayPolicy {
                device_grant,
                turn_enabled: true,
            },
        }),
        network(true),
        signaling(HOST, PHONE, route),
        Some(Ledger::create(now())),
        now(),
    )
    .unwrap()
}

#[test]
fn only_a_granted_device_gets_the_owner_relay() {
    let desktop = Rc::new(RefCell::new(Desktop::default()));
    let unheard = Memory(mpsc::channel().0, mpsc::channel().1);
    let mut other = relay_host(&desktop, false, unheard);
    let events = other.step(now() + 20_000, Duration::ZERO);
    assert_eq!(events, [HostEvent::Ended(Closed::RelayNotAllowed)]);

    let turn = TestTurn::start();
    let (to_viewer, at_viewer) = mpsc::channel();
    let (to_host, at_host) = mpsc::channel();
    let route = Memory(to_host, at_viewer);
    let mut pair = Pair {
        host: relay_host(&desktop, true, Memory(to_viewer, at_host)),
        viewer: ViewerSession::new(network(false), signaling(PHONE, HOST, route)).unwrap(),
        desktop,
        host_seen: Vec::new(),
        viewer_seen: Vec::new(),
    };
    pair.until("credentials wanted", |p| {
        p.host_seen
            .iter()
            .any(|e| matches!(e, HostEvent::CredentialsNeeded { .. }))
    });
    assert_eq!(pair.host.path(), Path::None);
    let body = format!(
        r#"{{"iceServers":[{{"urls":["turn:{}?transport=udp"],"username":"user","credential":"pass"}}]}}"#,
        turn.address
    );
    pair.host.issued(Issuance::from_response(200, &body), now());
    pair.until("a relayed frame", |p| p.frames() > 0);
    assert_eq!(pair.host.path(), Path::Relayed);
    assert!(pair.host.ledger().unwrap().estimated_bytes(now()) > 0);

    pair.host.stop(now());
    let events = pair.host.step(now(), Duration::ZERO);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, HostEvent::RevokeRelay { .. }))
    );
}

/// `turn-server-proto` driven over loopback sockets.
struct TestTurn {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Drop for TestTurn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

type Datagram = (SocketAddr, SocketAddr, Vec<u8>);

fn listen(socket: &UdpSocket, tx: mpsc::Sender<Datagram>, stop: Arc<AtomicBool>) {
    let socket = socket.try_clone().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    std::thread::spawn(move || {
        let to = socket.local_addr().unwrap();
        let mut buffer = vec![0; 65_536];
        while !stop.load(Ordering::Relaxed) {
            if let Ok((length, from)) = socket.recv_from(&mut buffer) {
                let _ = tx.send((from, to, buffer[..length].to_vec()));
            }
        }
    });
}

impl TestTurn {
    fn start() -> Self {
        let main = UdpSocket::bind((LOOPBACK, 0)).unwrap();
        let address = main.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Datagram>();
        listen(&main, tx.clone(), stop.clone());
        let flag = stop.clone();
        std::thread::spawn(move || {
            let mut server = turn_server_proto::server::TurnServer::new(
                TransportType::Udp,
                address,
                "test".into(),
            );
            server.add_user("user".into(), "pass".into());
            let mut sockets = vec![main];
            let started = Instant::now();
            let send = |sockets: &[UdpSocket], from: SocketAddr, to: SocketAddr, data: &[u8]| {
                if let Some(socket) = sockets.iter().find(|s| s.local_addr().unwrap() == from) {
                    let _ = socket.send_to(data, to);
                }
            };
            while !flag.load(Ordering::Relaxed) {
                let now = || TurnInstant::from_nanos(started.elapsed().as_nanos() as i64);
                if let TurnServerPollRet::AllocateSocket {
                    transport,
                    listen_addr,
                    client_addr,
                    allocation_transport,
                    family,
                } = server.poll(now())
                {
                    let relay = UdpSocket::bind((LOOPBACK, 0)).unwrap();
                    let bound = relay.local_addr().unwrap();
                    listen(&relay, tx.clone(), flag.clone());
                    sockets.push(relay);
                    server.allocated_socket(
                        transport,
                        listen_addr,
                        client_addr,
                        allocation_transport,
                        family,
                        Ok(bound),
                        now(),
                    );
                }
                while let Some(t) = server.poll_transmit(now()) {
                    send(&sockets, t.from, t.to, &t.data);
                }
                if let Ok((from, to, data)) = rx.recv_timeout(Duration::from_millis(5)) {
                    let transmit = Transmit::new(data, TransportType::Udp, from, to);
                    if let Some(out) = server.recv(transmit, now()) {
                        let out = out.build();
                        send(&sockets, out.from, out.to, &out.data);
                    }
                }
            }
        });
        Self { address, stop }
    }
}
