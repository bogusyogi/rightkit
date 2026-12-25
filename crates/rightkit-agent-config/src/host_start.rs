//! What a host does once at start-up: once-per-process options that are set and read back,
//! configuration defaults that may already have been set to the same value, and inherited
//! environment variables it drops.

use std::path::{Path, PathBuf};

use crate::BudgetDefaults;

/// One once-per-process boolean option: its name, setter, getter and the value the host runs with.
pub struct HostOption {
    pub name: &'static str,
    pub set: fn(bool) -> bool,
    pub get: fn() -> bool,
    pub value: bool,
}

/// One entry of a host's option table.
pub const fn host_option(
    name: &'static str,
    set: fn(bool) -> bool,
    get: fn() -> bool,
    value: bool,
) -> HostOption {
    HostOption {
        name,
        set,
        get,
        value,
    }
}

/// Set each option and read it back. `kind` names the table and `before` what must not have happened
/// yet, both for the failure message. A choice already made, or one that reads back differently, is a
/// start-up bug and panics.
pub fn apply_host_options(kind: &str, before: &str, options: &[HostOption]) {
    for option in options {
        assert!(
            (option.set)(option.value),
            "the {kind} {} is set once at start-up, before {before}",
            option.name
        );
        assert_eq!(
            (option.get)(),
            option.value,
            "the {kind} {} reads back what start-up set",
            option.name
        );
    }
}

/// Set the budget defaults, or check that the ones already set are these.
pub fn ensure_budget_defaults(defaults: BudgetDefaults, message: &str) {
    if !crate::set_budget_defaults(defaults) {
        assert_eq!(crate::budget_defaults(), defaults, "{message}");
    }
}

/// Retire the configuration keys, or check that the ones already retired are these.
pub fn ensure_retired_config_keys(keys: &[&str], message: &str) {
    if !crate::set_retired_config_keys(keys) {
        assert_eq!(crate::retired_config_keys(), keys, "{message}");
    }
}

/// Drop inherited variables: `RIGHTKIT_<suffix>` for each of `shared`, and the host-prefixed name
/// for each of `host`. Call at start-up, before any other thread exists.
pub fn remove_inherited_env(shared: &[&str], host: &[&str]) {
    for suffix in shared {
        std::env::remove_var(format!("RIGHTKIT_{suffix}"));
    }
    for suffix in host {
        std::env::remove_var(crate::env_name(suffix));
    }
}

/// The variables through which RightKit crates take a debugging or recording hook, by suffix.
const PROVIDER_HOOKS: [&str; 7] = [
    "OAUTH_CALLBACK_HOST",
    "RECORD_REPLAY",
    "DISABLE_DEFAULT_MCP",
    "REPLAY_CORPUS_DIR",
    "DUMP_REQUEST_DIR",
    "CONTEXT_INSPECTION_PATH",
    "CONTEXT_INSPECTION_KEY",
];

/// How many of [`PROVIDER_HOOKS`] also go under the host's own prefix. The request dump folder and
/// the context inspection pair, last in the list, stay there: the person who runs the host turns
/// them on by that name.
const HOST_PREFIXED_HOOKS: usize = 4;

/// Drop the inherited provider hooks, so a variable left in the environment that starts the host
/// cannot redirect a sign-in, replay traffic or turn off the default MCP servers. What stays is
/// `<PREFIX>_DUMP_REQUEST_DIR`, which writes whole request bodies, and the context inspection pair.
/// Call at start-up, before any other thread exists.
pub fn remove_inherited_provider_hooks() {
    remove_inherited_env(&PROVIDER_HOOKS, &PROVIDER_HOOKS[..HOST_PREFIXED_HOOKS]);
}

/// Drop `<PREFIX>_DUMP_REQUEST_DIR`, which writes whole request bodies, unless the host is a debug
/// build (`debug_build` is the host's `cfg!(debug_assertions)`). Call at start-up, before any other
/// thread exists.
pub fn remove_inherited_request_dump(debug_build: bool) {
    if !debug_build {
        remove_inherited_env(&[], &["DUMP_REQUEST_DIR"]);
    }
}

/// Stop a host whose start-up cannot go on: print why, then abort.
pub fn fail_start_up(app_name: &str, reason: impl std::fmt::Display) -> ! {
    eprintln!("{app_name} cannot start: {reason}");
    std::process::abort()
}

/// `config.toml` under the state root as a JSON value; `None` when there is no state root or the
/// file is missing or unreadable.
pub fn user_config_json(state_root: Option<PathBuf>) -> Option<serde_json::Value> {
    state_root.and_then(|root| toml_file_as_json(&root.join("config.toml")))
}

/// The TOML file at `path` as a JSON value; `None` when it is missing or unreadable.
pub fn toml_file_as_json(path: &Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| serde_json::to_value(table).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_hook_is_dropped_under_the_shared_prefix() {
        let names = PROVIDER_HOOKS.map(|suffix| format!("RIGHTKIT_{suffix}"));
        for name in &names {
            std::env::set_var(name, "inherited");
        }
        remove_inherited_provider_hooks();
        for name in &names {
            assert!(std::env::var_os(name).is_none(), "{name}");
        }
    }

    #[test]
    fn only_the_owner_switches_stay_under_the_host_prefix() {
        assert_eq!(
            PROVIDER_HOOKS[HOST_PREFIXED_HOOKS..],
            [
                "DUMP_REQUEST_DIR",
                "CONTEXT_INSPECTION_PATH",
                "CONTEXT_INSPECTION_KEY"
            ]
        );
    }
}
