//! Once-per-process options that make the tools cheaper to run or stricter. Every option is
//! `false` until the host sets it, and every setter returns `false` (changing nothing) when a
//! choice was already made. With all of them off nothing here changes what the model sees or what
//! is stored. `rightkit_agent_server::harness_options::enable` sets the whole group.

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
            #[cfg(any(test, feature = "test-support"))]
            {
                if test_switches::is_forced_on(stringify!($getter)) {
                    return true;
                }
            }
            $once.get().copied().unwrap_or(false)
        }
    };
}

harness_option!(
    /// `read_file` prints `<line number>\t<text>` under one header line with the file's version tag,
    /// in place of the padded number and per-line hash.
    READ_PLAIN,
    set_read_plain,
    read_plain
);

harness_option!(
    /// `edit_file` also takes `tag`, `start_line`, `end_line` and `new_string`; `read_file` prints
    /// the tag.
    LINE_EDIT,
    set_line_edit,
    line_edit
);

harness_option!(
    /// `search` also takes `symbol` and returns that definition's lines as `read_file` would.
    SYMBOL,
    set_symbol,
    symbol
);

harness_option!(
    /// Changes a shell command makes to the repository's hooks and config are undone and reported.
    GIT_PROTECT,
    set_git_protect,
    git_protect
);

harness_option!(
    /// An edit that removes, disables or weakens a test says so in its result.
    TEST_FLAG,
    set_test_flag,
    test_flag
);

harness_option!(
    /// A smaller always-on tool block.
    CORE_DIET,
    set_core_diet,
    core_diet
);

harness_option!(
    /// Linux: a confined command can start cargo and rustc, and read (never write) the per-user Rust
    /// toolchain and the registry's sources.
    SANDBOX_BUILD,
    set_sandbox_build,
    sandbox_build
);

harness_option!(
    /// Linux: a foreground command's result comes back soon after the command exits, and what it
    /// left running is stopped, a process in a session of its own included.
    CHILD_CLEANUP,
    set_child_cleanup,
    child_cleanup
);

harness_option!(
    /// Shortened command output keeps the first error, warning and panic lines of what it omits,
    /// and says how many lines it omits and how the command exited.
    OUTPUT_DIAG,
    set_output_diag,
    output_diag
);
harness_option!(
    /// With `output_diag`: a command that only prints or searches files shows what a file read
    /// shows, not a shortened log.
    WHOLE_READS,
    set_whole_reads,
    whole_reads
);

harness_option!(
    /// Linux: a shell command cannot write the repository's hooks and config; the write itself fails.
    /// Includes `git_protect` for the places that cannot be made read-only.
    GIT_REFUSE,
    set_git_refuse,
    git_refuse
);

harness_option!(
    /// A shell command does not inherit variables that look like credentials, and the model is told
    /// the names that were withheld.
    ENV_SECRETS,
    set_env_secrets,
    env_secrets
);

harness_option!(
    /// Text search groups its hits by file, shows a bounded number and says how many it left out.
    SEARCH_COMPACT,
    set_search_compact,
    search_compact
);

/// Whether text reads carry the file's version tag: what a line edit is addressed with.
pub fn reads_show_tag() -> bool {
    read_plain() || line_edit()
}

/// Per-thread overrides: the process-wide value is read once, so a test cannot change it.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_switches {
    use std::cell::RefCell;

    thread_local! {
        static FORCED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }

    pub fn is_forced_on(name: &str) -> bool {
        FORCED.with(|forced| forced.borrow().contains(&name))
    }

    /// The named switches are on for this thread until the guard is dropped.
    pub struct Forced(usize);

    pub fn force(names: &[&'static str]) -> Forced {
        FORCED.with(|forced| forced.borrow_mut().extend_from_slice(names));
        Forced(names.len())
    }

    impl Drop for Forced {
        fn drop(&mut self) {
            FORCED.with(|forced| {
                let mut forced = forced.borrow_mut();
                let left = forced.len().saturating_sub(self.0);
                forced.truncate(left);
            });
        }
    }
}
