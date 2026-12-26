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

/// Runs `call` only when `method` is one of [`LOCAL`], for a host that forwards its page's calls:
/// no other method reaches the engine through this door.
pub fn forward_local<T>(
    method: &str,
    call: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if !LOCAL.contains(&method) {
        return Err("that is not a sync command".to_string());
    }
    call()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_method_is_called() {
        assert_eq!(forward_local("sync.status", || Ok(1)), Ok(1));
        let refused = forward_local::<()>("secrets.read", || panic!("not called"));
        assert_eq!(refused, Err("that is not a sync command".to_string()));
    }
}
