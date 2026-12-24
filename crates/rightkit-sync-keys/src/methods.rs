//! The method names of the sync keys protocol, for a host that routes or allows them.

/// What the `runtime` module's `call` answers: the host's own UI and command line.
pub const LOCAL: [&str; 9] = [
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
