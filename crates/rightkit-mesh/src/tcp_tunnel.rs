//! A loopback TCP port of the far computer carried over one paired stream: the serving side and the
//! asking side. Who may open a tunnel is the host's check, passed in as `allowed`.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use rightkit_device_link_core::host_support::{pump_socket, tunnel_end_reason};
use rightkit_device_link_core::tunnel::{
    AcceptFailure, STATUS_NO_LISTENER, STATUS_NOT_OWNER, STATUS_OK, accept_with_token,
    connect_local,
};

use crate::endpoint::BlockingStream;

/// The waits and buffer of one tunnel.
#[derive(Clone, Copy)]
pub struct TunnelLimits {
    pub local_connect: Duration,
    pub status: Duration,
    pub client: Duration,
    pub read: Duration,
    pub write: Duration,
    pub buffer_bytes: usize,
    /// Name of the thread that copies from the socket to the stream.
    pub thread_name: &'static str,
}

/// How a served or local tunnel ended. `Failed` and `Refused` name the reason to log.
#[derive(Debug, PartialEq, Eq)]
pub enum TunnelEnd {
    Ok,
    Refused(&'static str),
    Failed(String),
}

impl TunnelEnd {
    /// The log outcome word and, unless it ended well, the reason.
    pub fn outcome(&self) -> (&'static str, Option<&str>) {
        match self {
            TunnelEnd::Ok => ("ok", None),
            TunnelEnd::Refused(reason) => ("refused", Some(reason)),
            TunnelEnd::Failed(reason) => ("failed", Some(reason)),
        }
    }
}

/// The fields of one tunnel's log line; the device id is cut to 12 characters.
pub fn log_fields(
    side: &str,
    device_id: &str,
    outcome: &str,
    reason: Option<&str>,
    started: std::time::Instant,
) -> serde_json::Value {
    serde_json::json!({
        "side": side,
        "device": device_id.chars().take(12).collect::<String>(),
        "outcome": outcome,
        "reason": reason,
        "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

fn pumped(tcp: TcpStream, stream: BlockingStream, limits: TunnelLimits) -> TunnelEnd {
    let (reader, writer) = stream.split(limits.read, limits.write);
    match tunnel_end_reason(pump_socket(
        tcp,
        reader,
        writer,
        limits.buffer_bytes,
        limits.thread_name,
    )) {
        None => TunnelEnd::Ok,
        Some(reason) => TunnelEnd::Failed(reason),
    }
}

/// Carry this computer's loopback `port` to the peer. `told` sees the write of a refusal byte,
/// `nodelay` the socket option.
pub fn serve(
    mut stream: BlockingStream,
    allowed: bool,
    port: u16,
    limits: TunnelLimits,
    told: impl Fn(io::Result<()>),
    nodelay: impl Fn(io::Result<()>),
) -> TunnelEnd {
    stream.control().set_timeout(limits.status);
    if !allowed {
        told(
            stream
                .write_all(&[STATUS_NOT_OWNER])
                .and_then(|()| stream.flush()),
        );
        return TunnelEnd::Refused("not_owner_device");
    }
    let tcp = match connect_local(port, limits.local_connect) {
        Ok(tcp) => tcp,
        Err((status, reason)) => {
            told(stream.write_all(&[status]).and_then(|()| stream.flush()));
            return TunnelEnd::Refused(reason);
        }
    };
    nodelay(tcp.set_nodelay(true));
    if stream
        .write_all(&[STATUS_OK])
        .and_then(|()| stream.flush())
        .is_err()
    {
        return TunnelEnd::Failed("status_not_sent".to_string());
    }
    pumped(tcp, stream, limits)
}

#[derive(Debug, PartialEq, Eq)]
pub enum FarRefusal {
    NoAnswer,
    NotOwner,
    NoListener,
    ConnectFailed,
}

/// Read the serving side's first byte.
pub fn read_status(stream: &mut BlockingStream, limits: TunnelLimits) -> Result<(), FarRefusal> {
    stream.control().set_timeout(limits.status);
    let mut status = [0u8; 1];
    if stream.read_exact(&mut status).is_err() {
        return Err(FarRefusal::NoAnswer);
    }
    match status[0] {
        STATUS_OK => Ok(()),
        STATUS_NOT_OWNER => Err(FarRefusal::NotOwner),
        STATUS_NO_LISTENER => Err(FarRefusal::NoListener),
        _ => Err(FarRefusal::ConnectFailed),
    }
}

/// A non-blocking loopback listener on a free port.
pub fn listen_local() -> Option<(TcpListener, u16)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.set_nonblocking(true).map(|()| l))
        .ok()?;
    let port = listener.local_addr().ok()?.port();
    Some((listener, port))
}

/// Wait for the one local client that opens with `token`, then carry it over `stream`.
pub fn carry_local(
    listener: TcpListener,
    token: &str,
    stream: BlockingStream,
    limits: TunnelLimits,
    pause: impl Fn(Duration),
    nodelay: impl Fn(io::Result<()>),
) -> TunnelEnd {
    let tcp = match accept_with_token(&listener, token, limits.client, pause) {
        Ok(tcp) => tcp,
        Err(AcceptFailure::NotConnected) => {
            return TunnelEnd::Failed("cli_not_connected".to_string());
        }
        Err(AcceptFailure::Failed) => return TunnelEnd::Failed("accept_failed".to_string()),
    };
    drop(listener);
    nodelay(tcp.set_nodelay(true));
    pumped(tcp, stream, limits)
}
