//! A terminal client over SSH on any byte stream: pinned host key, public key login, a PTY, and
//! named sessions (tmux, or the keeper on Windows) that are reattached after the stream drops.

mod link;
mod name;
mod session;

pub use link::{HostKind, Login, Stream, read_host_key};
pub use name::SessionName;
pub use russh::keys::{PrivateKey, PublicKey};
pub use session::{Event, MAX_INPUT, Open, Session, State, Terminal, list_sessions, open};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("this host's key is not pinned ({fingerprint})")]
    UnknownHostKey { fingerprint: String },
    #[error("the host key does not match the pinned key")]
    HostKeyMismatch,
    #[error("host unreachable: {0}")]
    HostUnreachable(String),
    #[error("refused: {0}")]
    Refused(String),
    #[error("no session named {0}")]
    SessionGone(SessionName),
    #[error("a session named {0} already exists")]
    SessionExists(SessionName),
    #[error("session names are 1 to 64 letters, digits, '_' or '-', not starting with '-'")]
    BadSessionName,
    #[error("not connected")]
    NotConnected,
    #[error("too much input waiting")]
    InputFull,
}
