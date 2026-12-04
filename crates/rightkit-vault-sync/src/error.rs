//! Errors. Every refusal has its own variant, so a host and a proof can tell a replay from a fork from a rollback.

use thiserror::Error as ThisError;

use crate::transport::TransportError;

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, ThisError)]
pub enum Error {
    #[error("the system random generator failed")]
    Random,
    #[error("invalid {what}: {reason}")]
    Invalid {
        what: &'static str,
        reason: &'static str,
    },
    #[error("signature does not verify")]
    BadSignature,
    #[error("key material is malformed or weak")]
    BadKey,

    // Roster.
    #[error("roster entry is for another account")]
    WrongAccount,
    #[error("the first roster entry is not the pinned root device")]
    UntrustedRoot,
    #[error("roster entry is signed by a device that is not in the roster")]
    UnknownSigner,
    #[error("roster entry is signed by a revoked device")]
    RevokedSigner,
    #[error("roster entry does not chain to the roster head")]
    BrokenChain,
    #[error("roster entry replays a sequence number already applied")]
    RosterReplay,
    #[error("roster entry is out of order")]
    RosterReordered,
    #[error("two different roster entries claim one sequence number")]
    RosterFork,
    #[error("device id does not match its keys")]
    DeviceIdMismatch,
    #[error("device is already in the roster")]
    DuplicateDevice,
    #[error("a key of this device already belongs to another device")]
    KeyReuse,
    #[error("device is not in the roster")]
    UnknownDevice,
    #[error("device is already revoked")]
    AlreadyRevoked,
    #[error("the last active device cannot be revoked")]
    LastDevice,
    #[error("the roster is full")]
    TooManyDevices,
    #[error("roster log position moves backwards")]
    LogPositionRegressed,
    #[error("roster entry is malformed: {0}")]
    BadEntry(&'static str),
    #[error("pairing: {0}")]
    Pairing(&'static str),
    #[error("this device is not an active member of the roster")]
    NotEnrolled,
    #[error("this device has been revoked: stop syncing and wipe local data")]
    SelfRevoked,

    // Log and server behaviour.
    #[error("the server history is older than one already seen (rollback)")]
    Rollback,
    #[error("the server history forks from one already seen")]
    Fork,
    #[error("the server returned a page that is not contiguous")]
    NonContiguous,
    #[error("a signed checkpoint does not match the state at its sequence")]
    CheckpointMismatch,
    #[error(
        "the server says this device is revoked but the signed roster does not: nothing was wiped"
    )]
    ServerContradictsRoster,
    #[error(transparent)]
    Transport(#[from] TransportError),

    // Local writes.
    #[error("item is unknown")]
    UnknownItem,
    #[error("item has conflicting heads: resolve it first")]
    ItemConflict,
    #[error("item is deleted")]
    ItemTombstoned,
    #[error("collection is not registered with this device")]
    UnknownCollection,
    #[error("collection {0} needs a key rotation before it can be written")]
    RotationRequired(String),
    #[error("ciphertext is too large")]
    TooLarge,
    #[error("the offline queue is full")]
    OutboxFull,
    #[error("the operation was refused locally: {0}")]
    Refused(&'static str),
    #[error("key wrap is invalid: {0}")]
    WrapInvalid(&'static str),
    #[error("snapshot is malformed: {0}")]
    BadSnapshot(&'static str),
}

impl Error {
    /// Whether the work a failed sync already verified may be kept. A transport failure and the end of this
    /// device's membership keep it; anything that says the server or the data is wrong discards the whole pass.
    pub fn keeps_progress(&self) -> bool {
        matches!(self, Error::Transport(_) | Error::SelfRevoked)
    }
}
