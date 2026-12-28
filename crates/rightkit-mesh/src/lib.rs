//! `rightkit-mesh`: the Orthic device mesh (Pulse #138), built in-tree in Pulse and handed to
//! RightKit later, like `swift/RightKitHub`. Pulse never edits the RightKit repository.
//!
//! What it is (Adrian, 2026-10-17: "Build in Pulse now"; the hybrid design):
//!
//! * **Live sessions on iroh 1.3.0.** Direct first, falling back to OUR iroh-relay on the
//!   existing Hetzner box. No default public relay, no n0 DNS, no DHT (`endpoint.rs`).
//! * **Identity and trust from device-link.** The Pulse identity seed is the iroh secret key; the
//!   endpoint id is the device-link public key. Trust is the paired registry, asked through
//!   [`PeerTrust`]; the mesh keeps no second device list (`identity.rs`; the host implements it).
//! * **End-to-end mailbox for offline devices.** Sealed items (ChaCha20-Poly1305 under
//!   per-pairing keys exchanged on the first live connection) deposited at `rightkit-mesh-mailbox`;
//!   the recipient dials out, pulls, acknowledges, and the server deletes (`mailbox/`, `seal.rs`,
//!   `keys.rs`). 7-day TTL.
//! * **Sync reconciliation by record id** on connect: "what do you have since X" (`sync.rs`).
//! * **Capped relayed transfers** (D7): 25 MB per transfer, 10 MB per clipboard or phone image or
//!   chat attachment, 250 MB per circle per month, screens direct-only; phone images prefer a
//!   direct stream and relay only as the capped fallback (`caps.rs`, `transfer.rs`).
//! * **The owner circle (D4):** introductions add a device everywhere with no grants; members may
//!   revoke third devices; revoke-only (`circle.rs`).
//!
//! The whole mesh is OFF by default (`MeshSettings::enabled`) until it is verified on installed
//! builds. Nothing here has been compiled or run; see `rightkit-mesh/README.md`.

pub mod caps;
pub mod circle;
pub mod circle_household;
#[cfg(feature = "circle-keys")]
pub mod circle_keys;
pub mod circle_ledger;
pub mod circle_pull;
pub mod endpoint;
pub mod error;
pub mod frame;
pub mod hello;
pub mod identity;
pub mod keys;
pub mod mailbox;
pub mod pump;
pub mod queue;
pub mod seal;
mod sealed_keys;
pub mod settings;
pub mod signal_seal;
pub mod sync;
pub mod transfer;

/// The device link lives in `rightkit-device-link-core` (no iroh, no tokio); this keeps
/// `rightkit_mesh::devicelink::*` paths working.
#[cfg(feature = "devicelink")]
pub use rightkit_device_link_core as devicelink;

#[cfg(feature = "devicelink")]
impl rightkit_device_link_core::host_support::PathObservation for PathEvent {
    fn label(&self) -> &'static str {
        self.label.as_str()
    }
    fn remote(&self) -> &str {
        &self.remote
    }
    fn rtt_ms(&self) -> u64 {
        self.rtt_ms
    }
    fn side(&self) -> &'static str {
        self.side
    }
    fn change(&self) -> &'static str {
        self.change
    }
}

#[cfg(feature = "devicelink")]
pub mod link_call;
#[cfg(feature = "devicelink")]
pub mod mail_route;
#[cfg(feature = "devicelink")]
pub mod pair_stream;
#[cfg(feature = "devicelink")]
pub mod relay_enrol;
#[cfg(feature = "devicelink")]
pub mod small_item;
#[cfg(feature = "devicelink")]
pub mod tcp_tunnel;

#[cfg(feature = "devicelink")]
mod registry_trust;
#[cfg(feature = "devicelink")]
pub use registry_trust::RegistryTrust;

mod util;

pub use caps::{
    Kind, PathKind, Refusal, RefusalCode, RelayBudget, Route, check_route, check_small, month_key,
};
pub use circle::{
    CircleMessage, CircleOutcome, DEADMAN_DEFAULT_DAYS, DeadmanClock, DeadmanPolicy, HouseholdLink,
    Introduction, MembershipRevision, RevokeRecord, RevokeRecordOutcome, WIPE_TARGETS, WipeAck,
    WipeNotice, WipeOrder, WipeStatus, WipeTarget, apply_revoke_record, check_wipe_ack,
    handle_circle_message, handle_wipe_notice,
};
pub use endpoint::{
    BlockingStream, Mesh, MeshInit, PathEvent, PathLabel, PeerPath, StreamControl, StreamService,
    SyncMesh, TunnelReader, TunnelWriter, path_is_nearby, path_kind, set_path_observer,
};
pub use error::MeshError;
pub use hello::{ALPN_HELLO, HelloEvent, PeerHello, set_hello_observer};
pub use identity::{IntroOutcome, PeerInfo, PeerTrust, public_key_for_seed, secret_key_from_seed};
pub use mailbox::{Inbound, Mailbox, MailboxClient, PullReport};
pub use seal::{KeyStore, MemoryKeyStore, PairKeys};
pub use sealed_keys::{KeysUnreadable, SealedKeyStore};
pub use settings::{MailboxTarget, MeshSettings, MeshShape};
pub use sync::{Change, CollectionGate, PullResult, RecordStore, Stamp, supersedes};
pub use transfer::{Begin, BulkReceiver, BulkSink, Delivery, Offer, SendOutcome};
