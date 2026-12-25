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

/// Runs `call`, handing it to `deleting` when `method` is a [`profile_call_deletes`] one: the host's
/// `deleting` runs it and removes the same rows on the other computers.
pub fn through_profile_deletion<C: FnOnce() -> T, T>(
    method: &str,
    call: C,
    deleting: impl FnOnce(C) -> T,
) -> T {
    if profile_call_deletes(method) {
        deleting(call)
    } else {
        call()
    }
}

/// Whether a `profile.*` call removes rows, which then have to go on the other computers.
pub fn profile_call_deletes(method: &str) -> bool {
    matches!(
        method,
        "profile.answer" | "profile.reject" | "profile.confirm.commit"
    )
}

#[cfg(test)]
mod deletion_tests {
    use super::through_profile_deletion;

    #[test]
    fn only_a_removing_call_goes_through_the_deletion_step() {
        let run = |method| through_profile_deletion(method, || 1, |call| call() + 10);
        assert_eq!(run("profile.reject"), 11);
        assert_eq!(run("profile.list"), 1);
    }
}
