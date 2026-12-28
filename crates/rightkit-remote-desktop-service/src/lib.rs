//! Remote desktop inside an app engine: [`Desktop`] keeps the one session, the screen process
//! connects over a local socket and the app carries the sealed signals over its own device link.

mod bridge;
mod keys;
#[cfg(unix)]
mod listen;
mod network;
mod relay;
mod screen;
mod service;

#[cfg(unix)]
pub use listen::listen;
pub use network::peer_network;
pub use relay::{RelayIssuer, Sign, WorkerIssuer};
pub use rightkit_remote_desktop::ice::Issuance;
pub use rightkit_remote_desktop_session::{PairKeys, PeerNetwork};
pub use screen::{Words, listen_local, run_screen};
pub use service::{AUDIENCE, Desktop, Refusal, Relay, Request, Status};
