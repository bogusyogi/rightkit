//! What the shell, the engine and the tools agree on.

/// The application's id, as every program of it names itself.
pub const APP_ID: &str = "app.rightsuite.rightapp";

/// The one method the engine answers in this reference.
pub const METHOD_PING: &str = "ping";

/// The engine's answer to [`METHOD_PING`].
pub fn pong(from: &str) -> String {
    format!("pong from {from}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn pong_names_who_answered() {
        assert_eq!(super::pong("engine"), "pong from engine");
    }
}
