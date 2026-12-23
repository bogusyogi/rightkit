//! What a host does once at start-up: once-per-process options that are set and read back,
//! configuration defaults that may already have been set to the same value, and inherited
//! environment variables it drops.

use std::path::Path;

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

/// The TOML file at `path` as a JSON value; `None` when it is missing or unreadable.
pub fn toml_file_as_json(path: &Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| serde_json::to_value(table).ok())
}
