//! Signed device roster and client sync for the RightPass vault.
//!
//! The server is treated as hostile. It stores and orders signed ciphertext. Every key and every membership
//! decision is checked on a device the owner controls.
//!
//! * [`roster`]: the append-only, hash-chained, Ed25519-signed log of device enrollments and revocations, and the
//!   verifier that refuses unknown and revoked signers, replays, reordering, forks and broken chains.
//! * [`pairing`]: the short-code comparison that authorizes an enrollment (the `rk-pair/1` SAS of
//!   `rightkit-identity`, with both device keys and the root device bound in).
//! * [`enroll`]: the sealed enrollment bundle (root key, recovery generation, public vault header) an approving device
//!   seals to a new device, and the transcript that binds it to one pairing and one roster head.
//! * [`ops`], [`state`]: signed operations (encrypted item revisions and tombstones) and the derived item heads,
//!   with conflict heads kept and nothing resolved silently.
//! * [`checkpoint`]: signed snapshots of the heads, pinned for rollback and fork detection.
//! * [`keydist`]: collection keys wrapped to each active device's X-Wing key and signed by the issuer, and the key
//!   rotation a revocation demands.
//! * [`transport`]: the [`SyncServer`] trait the client talks to, the refusal codes, and how it maps onto
//!   `rightkit-vault-sync-server` / `rightkit-vault-sync-worker`.
//! * `http` (feature `http`, on by default): [`HttpSyncServer`], the trait over `rightkit-http` for the worker's
//!   `/v2` routes and the v1 record store for key wraps.
//! * [`bridge`]: the one table between the vault's revision ids and the sync log's revisions and operation ids.
//! * [`client`]: [`SyncClient`], the offline queue, the sync pass and the snapshot a host persists.
//!
//! * `driver` (feature `driver`): the host an engine process runs between its vault and the sync worker.
//!
//! Without `driver` the crate holds no clock and starts no thread: the host passes `now_ms` and calls `sync` on its
//! own tick. It has not had an independent cryptographic review; see the README before storing anything real.

pub mod account_device;
pub mod backup;
pub mod bridge;
pub mod checkpoint;
pub mod client;
mod codec;
#[cfg(feature = "driver")]
pub mod driver;
pub mod enroll;
pub mod error;
pub mod header;
#[cfg(feature = "worker-auth")]
pub mod header_sync;
#[cfg(feature = "http")]
pub mod http;
pub mod hybrid;
pub mod identity;
/// Deterministic cross-target Known-Answer Test (KAT) vectors (native and `wasm32`).
pub mod kat;
pub mod keydist;
#[cfg(feature = "mirror")]
pub mod mirror;
#[cfg(feature = "native-authority")]
pub mod native_authority;
pub mod ops;
pub mod pairing;
pub mod recovery;
pub mod recovery_device;
#[cfg(feature = "worker-auth")]
pub mod recovery_wraps;
pub mod roster;
pub mod session;
pub mod state;
#[cfg(feature = "sync-store")]
pub mod sync_store;
pub mod transport;
pub mod wire;
#[cfg(feature = "worker-auth")]
pub mod worker_auth;

#[cfg(feature = "worker-auth")]
pub use account_device::sign_in_browser;
pub use account_device::{
    enroll_body, enroll_with_sign_in, header_body, sign_in_device_keys, SignInState,
};
pub use bridge::{RevisionLink, RevisionMap};
pub use checkpoint::SignedCheckpoint;
pub use client::{
    chain_link, Config, PinRecord, Snapshot, SnapshotOp, SyncClient, SyncReport, WriteReceipt,
    MAX_PUSH_ROUNDS,
};
pub use codec::{random_id, Hash, ZERO_HASH};
pub use enroll::{open_bundle, seal_bundle, BundleContents, EnrollTranscript};
pub use error::{Error, Result};
#[cfg(feature = "http")]
pub use http::{HttpSyncServer, ServerTrouble, TokenSource};
pub use hybrid::{KemKey, SUITE_HYBRID};
pub use identity::{DeviceId, DeviceKeys, DeviceSigner};
pub use keydist::{
    key_id, open_collection_name, seal_collection_name, CollectionMetaEnvelope, KeyBook,
    KeyBookMeta, KeyWrap, RotationDemand,
};
pub use ops::{OpDraft, OpKind, SignedOp, MAX_CIPHERTEXT, MAX_PARENTS};
pub use pairing::{
    ApproverSession, NewDeviceSession, PairingOffer, PairingRequest, PairingReveal, MAX_WRONG_CODES,
};
pub use recovery::{
    canonicalize as canonicalize_recovery_code, generate_code as generate_recovery_code,
    recovery_proof_bytes, RecoveryKeys, CODE_PREFIX as RECOVERY_CODE_PREFIX,
};
pub use recovery_device::{enroll_with_recovery, recovery_device_keys, recovery_device_seeds};
pub use roster::{
    Action, Applied, AuthorFault, DeviceRecord, PairingProof, Revocation, Roster, RosterEntry,
    MAX_DEVICES,
};
pub use session::{session_bytes, sign_in, sign_session, SessionChallenge};
pub use state::{ItemView, Refusal, Revision};
#[cfg(feature = "sync-store")]
pub use sync_store::DeviceTokens;
pub use transport::{
    refusal_from_worker, AppendOutcome, FileStore, Live, LiveWait, OpPage, PushItem, PushOutcome,
    RefusalCode, Route, ServerOp, StoredFile, SyncServer, TransportError,
};
