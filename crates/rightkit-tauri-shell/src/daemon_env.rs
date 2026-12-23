//! The environment of a daemon launched from the desktop (Finder, the Dock, a launch agent),
//! which inherits only the session's minimal one: `PATH` merged with the login shell's and the
//! usual CLI folders, and the provider key variables read from the login shell. Unix only; on
//! Windows the command is left as it is. The host names the variables and passes its parsed
//! configuration.

use std::{process::Command, time::Duration};

use serde_json::Value;

const KNOWN_CLI_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/opt/homebrew/sbin",
    "/usr/local/bin",
    "/usr/local/sbin",
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
];

const KNOWN_CLI_HOME_DIRS: &[&str] = &[".local/bin", ".cargo/bin", ".bun/bin", ".deno/bin"];

const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(2);

/// The current entries, then the login shell's, then the known CLI folders; no duplicates.
pub fn merge_path(current: Option<&str>, login: Option<&str>, home: Option<&str>) -> String {
    let mut candidates: Vec<String> = Vec::new();
    for src in [current, login].into_iter().flatten() {
        candidates.extend(src.split(':').map(|s| s.trim().to_string()));
    }
    candidates.extend(KNOWN_CLI_DIRS.iter().map(|s| (*s).to_string()));
    if let Some(home) = home {
        let home = home.trim_end_matches('/');
        candidates.extend(KNOWN_CLI_HOME_DIRS.iter().map(|s| format!("{home}/{s}")));
    }
    let mut seen = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter(|entry| !entry.is_empty() && seen.insert(entry.clone()))
        .collect::<Vec<_>>()
        .join(":")
}

/// `known`, plus every string stored under `key` anywhere in `config` that is a plain variable
/// name (these names go into a shell script).
pub fn key_env_names(known: &[&str], key: &str, config: Option<&Value>) -> Vec<String> {
    let mut names: Vec<String> = known.iter().map(|n| n.to_string()).collect();
    if let Some(config) = config {
        collect_names(config, key, &mut names);
    }
    names
}

fn push_name(name: &str, names: &mut Vec<String>) {
    let name = name.trim();
    let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid && !names.iter().any(|known| known == name) {
        names.push(name.to_string());
    }
}

fn collect_names(value: &Value, key: &str, names: &mut Vec<String>) {
    match value {
        Value::Object(table) => {
            for (entry, child) in table {
                match child {
                    Value::String(name) if entry == key => push_name(name, names),
                    _ => collect_names(child, key, names),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_names(item, key, names);
            }
        }
        _ => {}
    }
}

/// Set the merged `PATH` on `command`, and each wanted variable that this process does not have
/// from the login shell. `known` and `key` are as in [`key_env_names`].
pub fn apply_login_environment(
    command: &mut Command,
    known: &[&str],
    key: &str,
    config: Option<&Value>,
) {
    #[cfg(unix)]
    {
        let current = std::env::var("PATH").ok();
        let login = rightkit_child_process::login_shell::path(LOGIN_SHELL_TIMEOUT);
        let home = std::env::var("HOME").ok();
        command.env(
            "PATH",
            merge_path(current.as_deref(), login.as_deref(), home.as_deref()),
        );
        let wanted: Vec<String> = key_env_names(known, key, config)
            .into_iter()
            .filter(|name| std::env::var(name).is_err())
            .collect();
        for (name, value) in
            rightkit_child_process::login_shell::env_values(&wanted, LOGIN_SHELL_TIMEOUT)
        {
            command.env(name, value);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (command, known, key, config, LOGIN_SHELL_TIMEOUT);
    }
}

#[cfg(test)]
mod tests {
    use super::{key_env_names, merge_path};
    use serde_json::json;

    const KNOWN: [&str; 2] = ["FIRST_API_KEY", "SECOND_API_KEY"];

    #[test]
    fn collects_every_known_name_plus_names_declared_by_the_config() {
        let config = json!({
            "model": { "default-model": "m" },
            "provider-routes": {
                "first": { "api-key-env": "FIRST_API_KEY" },
                "other": { "api-key-env": "OTHER_KEY" },
            },
        });
        let names = key_env_names(&KNOWN, "api-key-env", Some(&config));
        assert_eq!(names, ["FIRST_API_KEY", "SECOND_API_KEY", "OTHER_KEY"]);
    }

    #[test]
    fn a_value_that_is_not_a_variable_name_is_dropped() {
        let config = json!({ "routes": [
            { "api-key-env": "GOOD_NAME" },
            { "api-key-env": "bad name; rm -rf /" },
            { "api-key-env": "$(whoami)" },
            { "api-key-env": "" },
            { "other": "NOT_THIS" },
        ]});
        let names = key_env_names(&[], "api-key-env", Some(&config));
        assert_eq!(names, ["GOOD_NAME"]);
    }

    #[test]
    fn no_config_still_asks_for_every_known_name() {
        assert_eq!(key_env_names(&KNOWN, "api-key-env", None), KNOWN.to_vec());
    }

    #[test]
    fn path_keeps_order_adds_known_folders_and_drops_duplicates() {
        let out = merge_path(
            Some("/a:/usr/bin:"),
            Some("/b:/a"),
            Some("/Users/x/"),
        );
        assert!(out.starts_with("/a:/usr/bin:/b:/opt/homebrew/bin:"), "{out}");
        assert!(out.contains("/Users/x/.local/bin"), "{out}");
        assert_eq!(out.split(':').filter(|e| *e == "/a").count(), 1, "{out}");
        assert!(!out.split(':').any(str::is_empty), "{out}");
    }
}
