//! Remote desktop host and viewer sessions. The rules live in `rightkit-remote-desktop`, the
//! transport in `rightkit-remote-desktop-rtc` and signaling is sealed by `rightkit-mesh`.

mod host;
mod link;
mod viewer;

pub use host::{
    CaptureParams, DIRECT_BITRATE, FrameSink, Grant, HostEvent, HostSession, ScreenHost,
};
pub use link::{PeerNetwork, SignalRoute, Signaling};
pub use rightkit_mesh::seal::PairKeys;
pub use rightkit_mesh::signal_seal::{Scope, SignalSession};
pub use rightkit_remote_desktop::budget::Ledger;
pub use rightkit_remote_desktop::ice::{Closed, IceServer, Issuance, Path, RelayPolicy};
pub use rightkit_remote_desktop::session::{Indicator, Input, Refused};
pub use rightkit_remote_desktop::wire::{Button, Display, Geometry, Modifiers, StopReason};
pub use viewer::{KEYFRAME_INTERVAL_MS, STALE_AFTER_MS, ViewerEvent, ViewerSession};

/// Why a session call failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The owner granted no access, or not control.
    #[error("not granted by the owner")]
    NotGranted,
    /// The session rules refused the call.
    #[error(transparent)]
    Refused(#[from] Refused),
    /// The WebRTC peer failed.
    #[error("peer: {0}")]
    Peer(#[from] rightkit_remote_desktop_rtc::Error),
    /// A signal could not be sealed.
    #[error("signal: {0}")]
    Signal(#[from] rightkit_mesh::signal_seal::SignalError),
    /// The signaling route failed.
    #[error("signal route: {0}")]
    Route(#[from] std::io::Error),
    /// The session has ended, or the host has not said hello yet.
    #[error("not connected")]
    NotConnected,
}
