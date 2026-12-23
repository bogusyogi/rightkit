//! One small item over its own stream: a length-prefixed body, one verdict byte back. What the
//! item is and what is done with it are the host's.

use std::io::{self, Read, Write};
use std::time::Duration;

use rightkit_sidecar::FrameError;

use crate::endpoint::SyncMesh;
use crate::error::MeshError;
use crate::link_call::Timed;

pub const HANDLED: u8 = 0;
pub const DROPPED: u8 = 1;
pub const HELD: u8 = 2;
pub const UNSUPPORTED: u8 = 3;
pub const NO_SCREEN: u8 = 4;
pub const NO_INBOX: u8 = 5;
pub const NO_SPACE: u8 = 6;
pub const QUOTA_FULL: u8 = 7;

/// A short word for a framing failure, fit for a log.
pub fn frame_kind(error: &FrameError) -> String {
    match error {
        FrameError::Io(e) => e.kind().to_string(),
        _ => "frame".to_string(),
    }
}

/// What [`serve`] tells the host while it takes one item.
pub trait SmallHost {
    /// The verdict byte for this body.
    fn take(&self, body: &[u8]) -> u8;
    fn frame_failed(&self, outcome: &str, detail: Option<String>);
    /// The write that told the peer its item was dropped.
    fn peer_gone(&self, written: io::Result<()>);
}

/// Take one item from an already authenticated peer and answer it. Returns the verdict when the
/// body was read.
pub fn serve<S: Read + Write + Timed>(
    host: &dyn SmallHost,
    stream: &mut S,
    max: usize,
    wait: Duration,
) -> Option<u8> {
    stream.wait_each(wait);
    let body = match rightkit_sidecar::length_prefixed::read_frame_bytes(&mut *stream, max) {
        Ok(Some(body)) => body,
        Ok(None) => {
            host.frame_failed("closed_before_item", None);
            return None;
        }
        Err(FrameError::TooLarge { .. }) => {
            host.frame_failed("too_large", None);
            host.peer_gone(stream.write_all(&[DROPPED]));
            return None;
        }
        Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::InvalidData => {
            host.frame_failed("invalid_frame", Some(e.kind().to_string()));
            host.peer_gone(stream.write_all(&[DROPPED]));
            return None;
        }
        Err(error) => {
            host.frame_failed("read_failed", Some(frame_kind(&error)));
            return None;
        }
    };
    let verdict = host.take(&body);
    stream.wait_each(wait);
    let answered = stream.write_all(&[verdict]).and_then(|()| stream.flush());
    if let Err(error) = answered {
        host.frame_failed("answer_not_sent", Some(error.kind().to_string()));
    }
    Some(verdict)
}

#[derive(Debug)]
pub enum NoVerdict {
    /// No stream was opened.
    NotReached(MeshError),
    /// The item may have gone out; no verdict came back. The step and what failed.
    Exchange(&'static str, String),
}

/// Write the body and read the verdict byte on an open stream.
pub fn exchange<S: Read + Write>(stream: &mut S, body: &[u8], max: usize) -> Result<u8, NoVerdict> {
    let mut verdict = [0u8; 1];
    rightkit_sidecar::length_prefixed::write_frame_bytes(&mut *stream, body, max)
        .map_err(|e| NoVerdict::Exchange("write", frame_kind(&e)))?;
    stream
        .read_exact(&mut verdict)
        .map_err(|e| NoVerdict::Exchange("read_verdict", e.kind().to_string()))?;
    Ok(verdict[0])
}

/// How [`send`] dials and waits.
pub struct SendPlan<'a> {
    pub alpn: &'a [u8],
    pub max: usize,
    pub dial_wait: Duration,
    pub answer_wait: Duration,
}

/// Send one item. A first dial that fails to connect is tried once more after a second.
/// `dial_failed` sees each failure with its attempt number and whether it is retried.
pub fn send(
    mesh: &SyncMesh,
    key: &[u8; 32],
    body: &[u8],
    plan: &SendPlan<'_>,
    dial_failed: impl Fn(&MeshError, u32, bool),
    pause: impl Fn(Duration),
) -> Result<u8, NoVerdict> {
    let mut attempt = 1u32;
    let mut stream = loop {
        match mesh.open_stream(key, plan.alpn, plan.dial_wait) {
            Ok(stream) => break stream,
            Err(error) => {
                let retry = attempt == 1 && matches!(error, MeshError::Connect(_));
                dial_failed(&error, attempt, retry);
                if !retry {
                    return Err(NoVerdict::NotReached(error));
                }
                attempt += 1;
                pause(Duration::from_secs(1));
            }
        }
    };
    stream.control().set_timeout(plan.answer_wait);
    exchange(&mut stream, body, plan.max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Seen(Mutex<Vec<String>>);

    impl SmallHost for Seen {
        fn take(&self, body: &[u8]) -> u8 {
            if body == b"item" { HELD } else { DROPPED }
        }
        fn frame_failed(&self, outcome: &str, _detail: Option<String>) {
            self.0.lock().unwrap().push(outcome.to_string());
        }
        fn peer_gone(&self, _written: io::Result<()>) {}
    }

    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (near, listener.accept().unwrap().0)
    }

    #[test]
    fn an_item_gets_the_hosts_verdict() {
        let (mut near, mut far) = pair();
        let serving = std::thread::spawn(move || {
            serve(&Seen::default(), &mut far, 64, Duration::from_secs(5))
        });
        assert_eq!(exchange(&mut near, b"item", 64).unwrap(), HELD);
        assert_eq!(serving.join().unwrap(), Some(HELD));
    }

    #[test]
    fn an_oversized_item_is_dropped_unread() {
        let (mut near, mut far) = pair();
        let serving = std::thread::spawn(move || {
            let seen = Seen::default();
            let verdict = serve(&seen, &mut far, 4, Duration::from_secs(5));
            (verdict, seen.0.into_inner().unwrap())
        });
        // The server closes with the body unread, so the reply may be lost to a reset.
        let _ = exchange(&mut near, b"too long", 64);
        assert_eq!(
            serving.join().unwrap(),
            (None, vec!["too_large".to_string()])
        );
    }
}
