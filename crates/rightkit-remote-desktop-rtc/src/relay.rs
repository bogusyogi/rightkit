//! The TURN allocation: `turn-client-proto` with this engine's clock and sockets.

use std::collections::BTreeSet;
use std::net::{SocketAddr, UdpSocket};
use std::time::Instant;

use turn_client_proto::api::{TurnClientApi, TurnConfig, TurnEvent, TurnPollRet, TurnRecvRet};
use turn_client_proto::stun::agent::Transmit;
use turn_client_proto::stun::Instant as TurnInstant;
use turn_client_proto::types::{TransportType, TurnCredentials};
use turn_client_proto::udp::TurnClientUdp;

use crate::TurnServer;

pub(crate) enum Relayed {
    Allocated(SocketAddr),
    Failed,
}

pub(crate) struct Relay {
    client: TurnClientUdp,
    pub(crate) socket: usize,
    pub(crate) server: SocketAddr,
    pub(crate) address: Option<SocketAddr>,
    peers: BTreeSet<SocketAddr>,
    started: Instant,
}

impl Relay {
    pub(crate) fn new(server: &TurnServer, socket: usize, local: SocketAddr) -> Self {
        let credentials = TurnCredentials::new(&server.username, &server.password);
        Self {
            client: TurnClientUdp::allocate(local, server.server, TurnConfig::new(credentials)),
            socket,
            server: server.server,
            address: None,
            peers: BTreeSet::new(),
            started: Instant::now(),
        }
    }

    fn now(&self) -> TurnInstant {
        TurnInstant::from_nanos(
            i64::try_from(self.started.elapsed().as_nanos()).unwrap_or(i64::MAX),
        )
    }

    pub(crate) fn permit(&mut self, peer: SocketAddr) {
        if self.peers.insert(peer) {
            self.request(peer);
        }
    }

    fn request(&mut self, peer: SocketAddr) {
        let now = self.now();
        if self.client.have_permission(TransportType::Udp, peer.ip()) {
            let _ = self.client.bind_channel(TransportType::Udp, peer, now);
        } else {
            let _ = self
                .client
                .create_permission(TransportType::Udp, peer.ip(), now);
        }
    }

    pub(crate) fn send(&mut self, socket: &UdpSocket, peer: SocketAddr, data: &[u8]) {
        self.permit(peer);
        let now = self.now();
        if let Ok(Some(transmit)) = self.client.send_to(TransportType::Udp, peer, data, now) {
            let transmit = transmit.build();
            let _ = socket.send_to(&transmit.data, transmit.to);
        }
    }

    /// Takes a datagram from the server; returns peer data carried in it.
    pub(crate) fn receive(
        &mut self,
        local: SocketAddr,
        data: &[u8],
    ) -> Option<(SocketAddr, Vec<u8>)> {
        let now = self.now();
        let transmit = Transmit::new(data, TransportType::Udp, self.server, local);
        match self.client.recv(transmit, now) {
            TurnRecvRet::PeerData(peer) => Some((peer.peer, peer.data().to_vec())),
            _ => self
                .client
                .poll_recv(now)
                .map(|peer| (peer.peer, peer.data().to_vec())),
        }
    }

    /// Runs timers and refreshes, sends what is due and returns news and the next deadline.
    pub(crate) fn drive(&mut self, socket: &UdpSocket) -> (Vec<Relayed>, Option<Instant>) {
        let mut news = Vec::new();
        let now = self.now();
        let deadline = match self.client.poll(now) {
            TurnPollRet::WaitUntil(at) => Some(Instant::now() + at.saturating_duration_since(now)),
            _ => None,
        };
        while let Some(transmit) = self.client.poll_transmit(now) {
            let _ = socket.send_to(transmit.data.as_ref(), transmit.to);
        }
        while let Some(event) = self.client.poll_event() {
            match event {
                TurnEvent::AllocationCreated(_, address) => {
                    self.address = Some(address);
                    news.push(Relayed::Allocated(address));
                    for peer in self.peers.clone() {
                        self.request(peer);
                    }
                }
                TurnEvent::AllocationCreateFailed(_) => news.push(Relayed::Failed),
                TurnEvent::PermissionCreated(_, ip) => {
                    for peer in self.peers.clone() {
                        if peer.ip() == ip {
                            self.request(peer);
                        }
                    }
                }
                _ => {}
            }
        }
        (news, deadline)
    }

    pub(crate) fn release(&mut self, socket: &UdpSocket) {
        let now = self.now();
        if self.client.delete(now).is_ok() {
            while let Some(transmit) = self.client.poll_transmit(now) {
                let _ = socket.send_to(transmit.data.as_ref(), transmit.to);
            }
        }
    }
}
