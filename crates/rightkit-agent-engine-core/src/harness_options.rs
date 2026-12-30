//! Once-per-process options that make the engine cheaper to run or stricter. Every option is
//! `false` until the host sets it, and every setter returns `false` (changing nothing) when a
//! choice was already made. With all of them off nothing here changes what the model sees or what
//! is stored. `rightkit_agent_server::harness_options::enable` sets the whole group.

// Same pattern as this crate's other host options.
macro_rules! harness_option {
    ($(#[$doc:meta])* $once:ident, $setter:ident, $getter:ident) => {
        static $once: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

        $(#[$doc])*
        pub fn $setter(enabled: bool) -> bool {
            $once.set(enabled).is_ok()
        }

        /// Whether the option of the same name is on (see its setter).
        pub fn $getter() -> bool {
            $once.get().copied().unwrap_or(false)
        }
    };
}

harness_option!(
    /// Compact when the priced break-even favours it, before the window tiers would.
    PRICED_COMPACT,
    set_priced_compact,
    priced_compact
);

harness_option!(
    /// With `priced_compact`: clear no old tool output before the first compaction, unless the
    /// model gets dearer for a long prompt.
    LATE_CLEAR,
    set_late_clear,
    late_clear
);

harness_option!(
    /// `late_clear` for every model, whatever its prices: history that was sent is only added to
    /// until a summary replaces it.
    NEVER_CLEAR,
    set_never_clear,
    never_clear
);

harness_option!(
    /// The typed rule ledger: standing instructions of the user survive every compaction.
    RULES,
    set_rules,
    rules
);

harness_option!(
    /// Keep what varies between two tasks out of the system prompt block, so it stays cached.
    STABLE_PREFIX,
    set_stable_prefix,
    stable_prefix
);

harness_option!(
    /// Judge a repeated failure by the workspace state it left: work that changes the tree goes on.
    LOOP_TREE,
    set_loop_tree,
    loop_tree
);

harness_option!(
    /// One early summary per compaction, brought up to date at the trigger.
    PREFIRE_ONCE,
    set_prefire_once,
    prefire_once
);

harness_option!(
    /// Calls with new arguments and new results are not repeats.
    LOOP_DISTINCT,
    set_loop_distinct,
    loop_distinct
);

harness_option!(
    /// The post-edit check's verdict is part of the last edit's own result.
    CHECK_IN_EDIT,
    set_check_in_edit,
    check_in_edit
);

harness_option!(
    /// Keep the hour-long prompt cache of an idle chat alive while a person is attached to it.
    KEEP_WARM,
    set_keep_warm,
    keep_warm
);

static KEEP_WARM_AFTER: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// For a test: the seconds after a request at which `keep_warm` uses the cache again.
pub fn set_keep_warm_after(seconds: u64) -> bool {
    KEEP_WARM_AFTER.set(seconds).is_ok()
}

pub(crate) fn keep_warm_after() -> Option<u64> {
    KEEP_WARM_AFTER.get().copied()
}
