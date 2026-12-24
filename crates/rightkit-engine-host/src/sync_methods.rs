//! The `sync.*` methods of an engine that keeps the owner's computers in step, who may call each,
//! and which owner calls remove rows that the other computers must remove too.

pub const METHODS: &[&str] = &[
    "sync.status",
    "sync.drive.check",
    "sync.consent",
    "sync.key.create",
    "sync.key.request",
    "sync.key.accept",
    "sync.key.show",
    "sync.key.approve",
    "sync.revoke",
];

/// For the owner's windows alone.
pub const OWNER_METHODS: &[&str] = &[
    "sync.consent",
    "sync.key.create",
    "sync.key.request",
    "sync.key.accept",
    "sync.key.show",
    "sync.key.approve",
    "sync.revoke",
];

/// Served to a paired computer.
pub const PEER_METHODS: &[&str] = &[
    "sync.key.begin",
    "sync.key.reveal",
    "sync.key.transfer",
    "sync.wipe",
];

/// Whether a `profile.*` call removes rows, which then have to go on the other computers.
pub fn profile_call_deletes(method: &str) -> bool {
    matches!(
        method,
        "profile.answer" | "profile.reject" | "profile.confirm.commit"
    )
}
