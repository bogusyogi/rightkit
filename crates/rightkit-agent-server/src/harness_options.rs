//! Once-per-process options that make the harness cheaper to run or stricter, this crate's own and,
//! through [`enable`], those of the engine, the tools and the store. Every option is `false` until
//! the host sets it, the first call winning.

// The pattern of `rightkit_agent_engine_core::host_options`.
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
    /// Put sessions nobody has used for a while to sleep without being asked to.
    IDLE_EVICT,
    set_idle_evict,
    idle_evict
);

harness_option!(
    /// Run the edited package's tests before a turn that edited code may end.
    RUN_TESTS,
    set_run_tests,
    run_tests
);

harness_option!(
    /// The short form of the constant part of the system prompt.
    SHORT_SYSTEM,
    set_short_system,
    short_system
);

harness_option!(
    /// The smallest form of the constant part of the system prompt: every rule once, in few words,
    /// and the skills by name.
    SMALL_PROMPT,
    set_small_prompt,
    small_prompt
);

type Setter = fn(bool) -> bool;

/// Options [`enable`] turns on only when `<prefix>_HARNESS_ON` names them.
const ON_REQUEST: &[(&str, Setter)] = &[
    ("small_prompt", set_small_prompt),
    (
        "never_clear",
        rightkit_agent_engine_core::harness_options::set_never_clear,
    ),
    (
        "short_wrap",
        rightkit_llm::agent_providers::client::set_short_wrap,
    ),
];

/// Every option of the group under the name [`enable`] takes.
const ALL: &[(&str, Setter)] = &[
    (
        "read_plain",
        rightkit_agent_coding_tools::harness_options::set_read_plain,
    ),
    (
        "line_edit",
        rightkit_agent_coding_tools::harness_options::set_line_edit,
    ),
    (
        "symbol",
        rightkit_agent_coding_tools::harness_options::set_symbol,
    ),
    (
        "git_protect",
        rightkit_agent_coding_tools::harness_options::set_git_protect,
    ),
    (
        "test_flag",
        rightkit_agent_coding_tools::harness_options::set_test_flag,
    ),
    (
        "core_diet",
        rightkit_agent_coding_tools::harness_options::set_core_diet,
    ),
    (
        "sandbox_build",
        rightkit_agent_coding_tools::harness_options::set_sandbox_build,
    ),
    (
        "child_cleanup",
        rightkit_agent_coding_tools::harness_options::set_child_cleanup,
    ),
    (
        "output_diag",
        rightkit_agent_coding_tools::harness_options::set_output_diag,
    ),
    (
        "whole_reads",
        rightkit_agent_coding_tools::harness_options::set_whole_reads,
    ),
    (
        "git_refuse",
        rightkit_agent_coding_tools::harness_options::set_git_refuse,
    ),
    (
        "env_secrets",
        rightkit_agent_coding_tools::harness_options::set_env_secrets,
    ),
    (
        "search_compact",
        rightkit_agent_coding_tools::harness_options::set_search_compact,
    ),
    (
        "priced_compact",
        rightkit_agent_engine_core::harness_options::set_priced_compact,
    ),
    (
        "keep_warm",
        rightkit_agent_engine_core::harness_options::set_keep_warm,
    ),
    (
        "late_clear",
        rightkit_agent_engine_core::harness_options::set_late_clear,
    ),
    (
        "rules",
        rightkit_agent_engine_core::harness_options::set_rules,
    ),
    (
        "stable_prefix",
        rightkit_agent_engine_core::harness_options::set_stable_prefix,
    ),
    (
        "loop_tree",
        rightkit_agent_engine_core::harness_options::set_loop_tree,
    ),
    (
        "prefire_once",
        rightkit_agent_engine_core::harness_options::set_prefire_once,
    ),
    (
        "loop_distinct",
        rightkit_agent_engine_core::harness_options::set_loop_distinct,
    ),
    (
        "check_in_edit",
        rightkit_agent_engine_core::harness_options::set_check_in_edit,
    ),
    (
        "event_checksum",
        rightkit_agent_engine_storage::harness_options::set_event_checksum,
    ),
    (
        "bounded_resume",
        rightkit_agent_engine_storage::harness_options::set_bounded_resume,
    ),
    ("idle_evict", set_idle_evict),
    ("run_tests", set_run_tests),
    ("short_system", set_short_system),
];

/// Turn the whole group on, except the options `<prefix>_HARNESS_OFF` names (separated by commas,
/// `all` for every one), so one build can be measured with and without each. Call once at
/// start-up, before the first session. Returns the names left off.
pub fn enable() -> Vec<&'static str> {
    let off = std::env::var(rightkit_agent_config::env_name("HARNESS_OFF")).unwrap_or_default();
    let asked = std::env::var(rightkit_agent_config::env_name("HARNESS_ON")).unwrap_or_default();
    if let Some(seconds) = std::env::var(rightkit_agent_config::env_name("KEEP_WARM_SECONDS"))
        .ok()
        .and_then(|seconds| seconds.parse().ok())
    {
        rightkit_agent_engine_core::harness_options::set_keep_warm_after(seconds);
    }
    for (name, set) in ON_REQUEST {
        set(is_named(&asked, name));
    }
    let mut left_off = Vec::new();
    for (name, set) in ALL {
        let on = !is_named(&off, name);
        set(on);
        if !on {
            left_off.push(*name);
        }
    }
    left_off
}

pub(crate) fn is_named(list: &str, name: &str) -> bool {
    list.split(',')
        .map(str::trim)
        .any(|named| named == "all" || named.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::{is_named, ALL};

    #[test]
    fn an_option_is_left_off_only_when_it_is_named() {
        assert!(!is_named("", "run_tests"));
        assert!(!is_named("run", "run_tests"));
        assert!(is_named("symbol, RUN_TESTS", "run_tests"));
        assert!(is_named("all", "run_tests"));
    }

    #[test]
    fn every_name_is_there_once() {
        let mut names: Vec<_> = ALL.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
    }
}
