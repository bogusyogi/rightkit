//! Where the peer of a session binds.

use std::net::{IpAddr, ToSocketAddrs, UdpSocket};

use rightkit_remote_desktop::ice::stun_server;
use rightkit_remote_desktop_session::PeerNetwork;

fn route_address(bind: &str, toward: &str) -> Option<IpAddr> {
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect(toward).ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_unspecified()).then_some(address)
}

/// The addresses of the default routes, found without sending anything, and the STUN server
/// resolved now.
#[must_use]
pub fn peer_network() -> PeerNetwork {
    let addresses = [
        route_address("0.0.0.0:0", "192.0.2.1:9"),
        route_address("[::]:0", "[2001:db8::1]:9"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let stun = stun_server()
        .urls
        .iter()
        .filter_map(|url| url.strip_prefix("stun:"))
        .filter_map(|host| host.to_socket_addrs().ok())
        .flat_map(|found| found.filter(std::net::SocketAddr::is_ipv4).take(1))
        .collect();
    PeerNetwork {
        addresses,
        stun,
        relay_only: false,
    }
}
