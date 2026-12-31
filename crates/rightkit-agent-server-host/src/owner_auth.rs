//! The strict owner-auth switch of client API revision 2, read by the token check and by the
//! event-stream routes.

static STRICT_OWNER_AUTH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turns on the strict owner-auth rules of client API revision 2: an empty configured token
/// refuses every request (503), the owner token in a query string is refused (401), the LAN
/// limiter keeps one bucket per guest link and logs refusals, and a not-live event stream
/// answers a typed 404. Off by default: with it off every one of these behaves as before.
pub fn set_strict_owner_auth(on: bool) {
    STRICT_OWNER_AUTH.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// Whether [`set_strict_owner_auth`] is on.
pub fn strict_owner_auth() -> bool {
    STRICT_OWNER_AUTH.load(std::sync::atomic::Ordering::SeqCst)
}
