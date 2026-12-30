//! Once-per-process options that make the session store cheaper to run or stricter. Every option is
//! `false` until the host sets it, and every setter returns `false` (changing nothing) when a
//! choice was already made. With all of them off nothing here changes what the model sees or what
//! is stored. `rightkit_agent_server::harness_options::enable` sets the whole group.
//! A table an option uses is created on first use, not by a migration, so `PRAGMA user_version`
//! never moves and an older binary still opens the database.

// Same pattern as this crate's other host options, with a per-thread override for tests: the
// process-wide value can be set only once.
macro_rules! harness_option {
    ($(#[$doc:meta])* $once:ident, $setter:ident, $getter:ident) => {
        static $once: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

        $(#[$doc])*
        pub fn $setter(enabled: bool) -> bool {
            $once.set(enabled).is_ok()
        }

        /// Whether the option of the same name is on (see its setter).
        pub fn $getter() -> bool {
            #[cfg(test)]
            if let Some(on) = test_override::$once.with(std::cell::Cell::get) {
                return on;
            }
            $once.get().copied().unwrap_or(false)
        }
    };
}

harness_option!(
    /// Store and check a checksum per event row; a damaged log is refused, not replayed.
    EVENT_CHECKSUM,
    set_event_checksum,
    event_checksum
);

harness_option!(
    /// Resume from a checkpoint and the log's tail.
    BOUNDED_RESUME,
    set_bounded_resume,
    bounded_resume
);

/// Tests set a switch for their own thread; the process-wide value is never touched.
#[cfg(test)]
pub(crate) mod test_override {
    use std::cell::Cell;
    thread_local! {
        pub(crate) static EVENT_CHECKSUM: Cell<Option<bool>> = const { Cell::new(None) };
        pub(crate) static BOUNDED_RESUME: Cell<Option<bool>> = const { Cell::new(None) };
    }
}
