use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rightkit_remote_desktop_rtc::{
    CandidateType, Channel, Config, Error, Event, Peer, Role, TurnServer,
};
use turn_client_proto::stun::agent::Transmit;
use turn_client_proto::stun::Instant as TurnInstant;
use turn_client_proto::types::TransportType;
use turn_server_proto::api::{TurnServerApi, TurnServerPollRet};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn config(role: Role, turn: Option<TurnServer>) -> Config {
    Config {
        role,
        addresses: vec![LOOPBACK],
        stun: Vec::new(),
        relay_only: turn.is_some(),
        turn,
    }
}

fn frame() -> Vec<u8> {
    let mut frame = vec![0, 0, 0, 1, 0x65];
    frame.extend((0..5000_u32).map(|i| (i % 250) as u8 + 1));
    frame
}

struct Seen {
    open: Vec<Channel>,
    data: Vec<(Channel, Vec<u8>)>,
    video: Vec<Vec<u8>>,
    keyframe: bool,
    connected: bool,
}

/// Carries trickled candidates across and records events until `done`.
fn pump(peers: [&Peer; 2], seen: &mut [Seen; 2], mut done: impl FnMut(&[Seen; 2]) -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done(seen) {
        assert!(Instant::now() < until, "timed out");
        for side in 0..2 {
            while let Some(event) = peers[side].next_event(Duration::from_millis(5)) {
                match event {
                    Event::Candidate(c) => peers[1 - side].add_remote_candidate(&c).unwrap(),
                    Event::Connected => seen[side].connected = true,
                    Event::ChannelOpen(channel) => seen[side].open.push(channel),
                    Event::Data(channel, data) => seen[side].data.push((channel, data)),
                    Event::Video { data, .. } => seen[side].video.push(data),
                    Event::KeyframeRequest => seen[side].keyframe = true,
                    Event::Closed(reason) => panic!("closed: {reason}"),
                    Event::RelayFailed => panic!("relay failed"),
                    Event::Disconnected => {}
                }
            }
        }
    }
}

fn session(host: &Peer, viewer: &Peer, expected: CandidateType) {
    let new = || Seen {
        open: Vec::new(),
        data: Vec::new(),
        video: Vec::new(),
        keyframe: false,
        connected: false,
    };
    let mut seen = [new(), new()];
    let offer = host.offer().unwrap();
    let wrong = viewer.fingerprint().to_string();
    assert!(matches!(
        viewer.answer(&offer.sdp, &wrong),
        Err(Error::Fingerprint)
    ));
    let answer = viewer.answer(&offer.sdp, &offer.fingerprint).unwrap();
    host.accept_answer(&answer.sdp, &answer.fingerprint)
        .unwrap();
    pump([host, viewer], &mut seen, |seen| {
        seen.iter().all(|s| s.connected && s.open.len() == 2)
    });

    host.send_video(frame(), Duration::from_millis(33)).unwrap();
    host.send(Channel::Control, b"geometry".to_vec()).unwrap();
    viewer.send(Channel::Pointer, b"move".to_vec()).unwrap();
    pump([host, viewer], &mut seen, |seen| {
        !seen[1].video.is_empty() && !seen[1].data.is_empty() && !seen[0].data.is_empty()
    });
    assert_eq!(seen[1].video[0], frame());
    assert_eq!(seen[1].data[0], (Channel::Control, b"geometry".to_vec()));
    assert_eq!(seen[0].data[0], (Channel::Pointer, b"move".to_vec()));

    viewer.request_keyframe().unwrap();
    pump([host, viewer], &mut seen, |seen| seen[0].keyframe);

    pump([host, viewer], &mut seen, |_| {
        let stats = host.stats().unwrap();
        stats.path.is_some() && stats.bytes_sent > 5000
    });
    let stats = host.stats().unwrap();
    assert_eq!(stats.path.unwrap().kind(), expected);

    let restart = host.offer().unwrap();
    assert_ne!(ufrag(&restart.sdp), ufrag(&offer.sdp));
    let answer = viewer.answer(&restart.sdp, &restart.fingerprint).unwrap();
    host.accept_answer(&answer.sdp, &answer.fingerprint)
        .unwrap();
    seen[1].data.clear();
    let until = Instant::now() + Duration::from_secs(10);
    pump([host, viewer], &mut seen, |seen| {
        assert!(Instant::now() < until);
        let _ = host.send(Channel::Control, b"again".to_vec());
        !seen[1].data.is_empty()
    });
}

fn ufrag(sdp: &str) -> Option<&str> {
    sdp.lines().find(|line| line.starts_with("a=ice-ufrag:"))
}

#[test]
fn two_peers_share_video_both_channels_and_survive_an_ice_restart() {
    let host = Peer::new(config(Role::Host, None)).unwrap();
    let viewer = Peer::new(config(Role::Viewer, None)).unwrap();
    session(&host, &viewer, CandidateType::Host);
}

#[test]
fn relay_only_peers_connect_through_turn() {
    let server = TestTurn::start();
    let turn = || {
        Some(TurnServer {
            server: server.address,
            username: "user".into(),
            password: "pass".into(),
        })
    };
    let host = Peer::new(config(Role::Host, turn())).unwrap();
    let viewer = Peer::new(config(Role::Viewer, turn())).unwrap();
    session(&host, &viewer, CandidateType::Relayed);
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
