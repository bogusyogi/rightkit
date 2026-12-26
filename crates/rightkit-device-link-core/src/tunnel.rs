//! The two local ends of a byte tunnel over a paired stream: the loopback server the far side
//! reaches, and the one local client allowed to use this side. Who may open a tunnel is the
//! host's check, made before either.

use rightkit_app_cli::engine::{Failure, REFUSED_EXIT, UNKNOWN_EXIT};
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

/// The first byte the serving side sends.
pub const STATUS_OK: u8 = 0;
pub const STATUS_NOT_OWNER: u8 = 1;
pub const STATUS_NO_LISTENER: u8 = 2;
pub const STATUS_CONNECT_FAILED: u8 = 3;

const TOKEN_READ_WAIT: Duration = Duration::from_secs(5);
const ACCEPT_GAP: Duration = Duration::from_millis(50);
const RELAY_BUF: usize = 32 * 1024;

/// Connect to the server on this computer's loopback `port`. On failure: the status byte to send
/// and the reason to log.
pub fn connect_local(port: u16, wait: Duration) -> Result<TcpStream, (u8, &'static str)> {
    let local = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&local, wait).map_err(|error| {
        if error.kind() == io::ErrorKind::ConnectionRefused {
            (STATUS_NO_LISTENER, "no_listener")
        } else {
            (STATUS_CONNECT_FAILED, "connect_failed")
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptFailure {
    NotConnected,
    Failed,
}

/// Wait up to `wait` on a non-blocking `listener` for the client that opens with `token` and a
/// newline; any other connection is dropped. `pause` sleeps between polls.
pub fn accept_with_token(
    listener: &TcpListener,
    token: &str,
    wait: Duration,
    pause: impl Fn(Duration),
) -> Result<TcpStream, AcceptFailure> {
    let deadline = Instant::now() + wait;
    loop {
        match listener.accept() {
            Ok((tcp, _)) => {
                let mut line = vec![0u8; token.len() + 1];
                // A silent client cannot hold the loop past the accept deadline.
                let token_wait = deadline
                    .saturating_duration_since(Instant::now())
                    .clamp(Duration::from_millis(1), TOKEN_READ_WAIT);
                let proven = tcp.set_nonblocking(false).is_ok()
                    && tcp.set_read_timeout(Some(token_wait)).is_ok()
                    && (&tcp).read_exact(&mut line).is_ok()
                    && line[token.len()] == b'\n'
                    && rightkit_crypto::ct_eq(&line[..token.len()], token.as_bytes());
                if proven && tcp.set_read_timeout(None).is_ok() {
                    return Ok(tcp);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(AcceptFailure::NotConnected);
                }
                pause(ACCEPT_GAP);
            }
            Err(_) => return Err(AcceptFailure::Failed),
        }
    }
}

/// The local door of a tunnel did not take the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DoorClosed;

/// The client of the door on this computer's loopback `port`: prove `token`, then carry `input`
/// to it and its bytes to `output` until the far side ends.
pub fn relay(
    port: u16,
    token: &str,
    wait: Duration,
    mut input: impl Read + Send + 'static,
    mut output: impl Write,
) -> Result<(), DoorClosed> {
    let local = SocketAddr::from(([127, 0, 0, 1], port));
    let mut socket = TcpStream::connect_timeout(&local, wait).map_err(|_| DoorClosed)?;
    if let Err(error) = socket.set_nodelay(true) {
        eprintln!("could not turn off Nagle on the tunnel: {error}");
    }
    socket
        .write_all(format!("{token}\n").as_bytes())
        .map_err(|_| DoorClosed)?;
    let mut upstream = socket.try_clone().map_err(|_| DoorClosed)?;
    std::thread::spawn(move || {
        let mut buf = vec![0u8; RELAY_BUF];
        loop {
            match input.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if upstream.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        if let Err(error) = upstream.shutdown(Shutdown::Write)
            && error.kind() != io::ErrorKind::NotConnected
        {
            eprintln!("could not close the tunnel's sending side: {error}");
        }
    });
    let mut buf = vec![0u8; RELAY_BUF];
    loop {
        match socket.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if output
                    .write_all(&buf[..n])
                    .and_then(|()| output.flush())
                    .is_err()
                {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    if let Err(error) = socket.shutdown(Shutdown::Both)
        && error.kind() != io::ErrorKind::NotConnected
    {
        eprintln!("could not close the tunnel: {error}");
    }
    Ok(())
}

/// Why `connect` did not carry a session.
#[derive(Debug)]
pub enum ConnectFailed {
    /// Only port 22 is carried.
    PortRefused,
    /// The engine did not open a door.
    Engine(Failure),
    /// The engine's answer had no usable port and token.
    BadAnswer,
    /// The local door did not open.
    NoDoor,
}

impl ConnectFailed {
    /// The error code and exit code; `None` for an engine failure, which carries its own.
    pub fn code_and_exit(&self) -> Option<(&'static str, u8)> {
        match self {
            Self::PortRefused => Some(("port_refused", REFUSED_EXIT)),
            Self::Engine(_) => None,
            Self::BadAnswer => Some(("bad_answer", UNKNOWN_EXIT)),
            Self::NoDoor => Some(("tunnel_unreachable", UNKNOWN_EXIT)),
        }
    }
}

/// The command line in front of [`connect`]: help, or `connect <device> <port>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshCommand<'a> {
    Help,
    Connect { device: &'a str, port: &'a str },
}

impl<'a> MeshCommand<'a> {
    /// `None` when the words are neither; the host prints its usage.
    pub fn parse(arguments: &'a [String]) -> Option<Self> {
        let help = |word: &String| matches!(word.as_str(), "help" | "--help" | "-h");
        if arguments.is_empty() || arguments.iter().any(help) {
            return Some(Self::Help);
        }
        match arguments {
            [command, device, port] if command == "connect" => Some(Self::Connect { device, port }),
            _ => None,
        }
    }
}

/// The ssh proxy command: asks `call` for a local door to port 22 of `device`, then carries
/// `input` and `output` through it.
pub fn connect(
    device: &str,
    port: &str,
    call: impl FnOnce(Value) -> Result<Value, Failure>,
    local_wait: Duration,
    input: impl Read + Send + 'static,
    output: impl Write,
) -> Result<(), ConnectFailed> {
    if port.parse::<u16>().ok() != Some(22) {
        return Err(ConnectFailed::PortRefused);
    }
    let answer = call(json!({"device": device, "port": 22})).map_err(ConnectFailed::Engine)?;
    let (Some(port), Some(token)) = (
        answer["port"].as_u64().and_then(|p| u16::try_from(p).ok()),
        answer["token"].as_str(),
    ) else {
        return Err(ConnectFailed::BadAnswer);
    };
    relay(port, token, local_wait, input, output).map_err(|_| ConnectFailed::NoDoor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn listener() -> TcpListener {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        listener
    }

    #[test]
    fn the_mesh_command_takes_connect_a_device_and_a_port() {
        let words = |line: &str| {
            line.split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            MeshCommand::parse(&words("connect box 22")),
            Some(MeshCommand::Connect {
                device: "box",
                port: "22"
            })
        );
        for help in ["", "connect -h", "help"] {
            assert_eq!(MeshCommand::parse(&words(help)), Some(MeshCommand::Help));
        }
        for bad in ["connect box", "open box 22"] {
            assert_eq!(MeshCommand::parse(&words(bad)), None, "{bad}");
        }
    }

    #[test]
    fn only_the_client_with_the_token_is_taken() {
        let listener = listener();
        let addr = listener.local_addr().unwrap();
        let mut wrong = TcpStream::connect(addr).unwrap();
        wrong.write_all(b"nope\n").unwrap();
        let mut right = TcpStream::connect(addr).unwrap();
        right.write_all(b"good\nx").unwrap();
        let mut taken = accept_with_token(
            &listener,
            "good",
            Duration::from_secs(5),
            std::thread::sleep,
        )
        .unwrap();
        let mut next = [0u8; 1];
        taken.read_exact(&mut next).unwrap();
        assert_eq!(&next, b"x");
    }

    #[test]
    fn no_client_ends_the_wait() {
        let ended = accept_with_token(&listener(), "good", Duration::ZERO, std::thread::sleep);
        assert_eq!(ended.err(), Some(AcceptFailure::NotConnected));
    }
}
