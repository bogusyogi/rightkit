//! Variables that look like credentials and so do not reach a shell command
//! (`env_secrets`). The model is told their names, never a value.
//!
//! The provider and host credentials the launcher knows by name are removed already
//! (`process_launch::inherited_scrubbed_env_names`). This adds the ones nobody listed: whatever the
//! host was started with, judged by the variable's name or by a value of a known shape. Removing a
//! variable widens nothing. Not covered: a secret under an ordinary name with a value of no known
//! shape, and credentials that are files or agents (`SSH_AUTH_SOCK`), which the sandbox decides.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};

/// Name parts that make a variable a credential wherever they stand.
const SECRET_PARTS: &[&str] = &[
    "TOKEN",
    "SECRET",
    "SECRETS",
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "PWD",
    "CREDENTIAL",
    "CREDENTIALS",
    "APIKEY",
    "PAT",
    "JWT",
];
/// Last name parts that say the value is a place, a switch or a size, not the credential itself.
const HARMLESS_ENDS: &[&str] = &[
    "FILE", "PATH", "DIR", "HOME", "SOCK", "URL", "URI", "HOST", "PORT", "TTL", "TYPE", "NAME",
    "ID", "USER", "USERNAME", "LIMIT", "SIZE", "COUNT", "TIMEOUT", "ENABLED", "DISABLED", "HELPER",
];
/// Names that would match and are none.
const NEVER: &[&str] = &["PWD", "OLDPWD"];
/// What stands before `KEY` where it is no credential.
const HARMLESS_KEYS: &[&str] = &["PUBLIC", "CACHE", "SORT", "PRIMARY", "FOREIGN", "HOT"];
/// Names shown in one note.
const MAX_NAMED: usize = 12;

/// Whether the variable looks like a credential.
pub fn looks_like_credential(name: &str, value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || NEVER.contains(&name) {
        return false;
    }
    if crate::output_compaction::holds_known_credential(value) {
        return true;
    }
    if matches!(
        value.to_ascii_lowercase().as_str(),
        "0" | "1" | "true" | "false" | "yes" | "no" | "on" | "off"
    ) {
        return false;
    }
    let upper = name.to_ascii_uppercase();
    let parts: Vec<&str> = upper
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    let Some(last) = parts.last() else {
        return false;
    };
    // `AWS_ACCESS_KEY_ID` goes with its secret; every other place or switch stays.
    if HARMLESS_ENDS.contains(last) && !upper.contains("ACCESS_KEY_ID") {
        return false;
    }
    if parts.iter().any(|part| SECRET_PARTS.contains(part)) || upper.contains("ACCESS_KEY") {
        return true;
    }
    // Written without separators: `apiKey`, `MYTOKEN`.
    if upper.ends_with("APIKEY") || upper.ends_with("PASSWORD") || upper.ends_with("SECRET") {
        return true;
    }
    let before = parts.len().checked_sub(2).map(|at| parts[at]);
    matches!(*last, "KEY" | "KEYS")
        && parts[0] != "GIT"
        && before.is_some_and(|before| !HARMLESS_KEYS.contains(&before))
}

/// The variables of this process that a shell command does not get, sorted. Empty with the switch
/// off. `<prefix>_SHELL_ENV_KEEP`, names separated by commas, lets variables through.
pub fn withheld_names() -> Vec<OsString> {
    if !crate::harness_options::env_secrets() {
        return Vec::new();
    }
    let kept = std::env::var(rightkit_agent_config::env_name("SHELL_ENV_KEEP")).unwrap_or_default();
    withheld_from(std::env::vars_os(), &kept)
}

fn withheld_from(
    variables: impl Iterator<Item = (OsString, OsString)>,
    kept: &str,
) -> Vec<OsString> {
    let kept: Vec<&str> = kept.split(',').map(str::trim).collect();
    let mut git_settings = Vec::new();
    let mut names = Vec::new();
    let mut in_git_settings = false;
    for (name, value) in variables {
        let text = name.to_string_lossy();
        let secret =
            !kept.contains(&&*text) && looks_like_credential(&text, &value.to_string_lossy());
        // `GIT_CONFIG_COUNT` announces the numbered ones, and git stops at a missing one.
        if text == "GIT_CONFIG_COUNT"
            || text.starts_with("GIT_CONFIG_KEY_")
            || text.starts_with("GIT_CONFIG_VALUE_")
        {
            in_git_settings |= secret;
            git_settings.push(name);
        } else if secret {
            names.push(name);
        }
    }
    if in_git_settings {
        names.extend(git_settings);
    }
    names.sort();
    names
}

/// Take the withheld variables out of what `command` would inherit. One the launch sets itself is
/// its own choice and stays.
pub fn remove_from(command: &mut std::process::Command) {
    for name in withheld_names() {
        let set_here = command
            .get_envs()
            .any(|(set, value)| set == name.as_os_str() && value.is_some());
        if !set_here {
            command.env_remove(&name);
        }
    }
}

/// The withheld variables a launch with this environment of its own does not set.
pub fn withheld_beside(own: &[(String, String)]) -> Vec<OsString> {
    withheld_names()
        .into_iter()
        .filter(|name| {
            !own.iter()
                .any(|(set, _)| OsStr::new(set) == name.as_os_str())
        })
        .collect()
}

/// What the model is told after a command: the names. Once for each session, and again when the
/// command failed, reads the environment or mentions one of them, so a program that misses its key
/// is understood. `None` when nothing was withheld or nothing makes it worth a line.
pub fn note(session: &str, command: &str, output: &str, failed: bool) -> Option<String> {
    let names: Vec<String> = withheld_names()
        .into_iter()
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    if names.is_empty() {
        return None;
    }
    let first = first_time(session);
    let reads_all = command
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| matches!(word, "env" | "printenv" | "environ"));
    let mentioned = names
        .iter()
        .any(|name| command.contains(name.as_str()) || output.contains(name.as_str()));
    (first || failed || reads_all || mentioned).then(|| text(&names))
}

fn text(names: &[String]) -> String {
    let mut shown = names
        .iter()
        .take(MAX_NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > MAX_NAMED {
        shown.push_str(&format!(" and {} more", names.len() - MAX_NAMED));
    }
    // No "credentials: NAME" wording: the secret redaction would hide the name.
    format!("\n[{shown} withheld from the environment of shell commands]")
}

/// Whether this session was not told yet. Remembers the last 256 sessions and nothing else, so
/// there is nothing to release when one ends.
fn first_time(session: &str) -> bool {
    use std::hash::{Hash, Hasher};
    static TOLD: std::sync::Mutex<VecDeque<u64>> = std::sync::Mutex::new(VecDeque::new());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    session.hash(&mut hasher);
    let session = hasher.finish();
    let mut told = TOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if told.contains(&session) {
        return false;
    }
    if told.len() == 256 {
        told.pop_front();
    }
    told.push_back(session);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_recognised_by_name_or_value() {
        for (name, value) in [
            ("BENCH_API_KEY", "abc"),
            ("DATABASE_PASSWORD", "hunter2"),
            ("NPM_TOKEN", "x9"),
            ("STRIPE_KEY", "live-1234"),
            ("AWS_ACCESS_KEY_ID", "something"),
            ("AWS_SECRET_ACCESS_KEY", "something"),
            ("myApiKey", "12345"),
            ("ORDINARY", concat!("gh", "p_0123456789abcdef")),
            ("DATABASE_URL", "postgres://me:hunter2@db/x"),
            ("PEM", "-----BEGIN RSA PRIVATE KEY-----\nabc"),
        ] {
            assert!(looks_like_credential(name, value), "{name}");
        }
    }

    #[test]
    fn build_variables_are_kept() {
        for (name, value) in [
            ("PATH", "/usr/bin"),
            ("PWD", "/w"),
            ("OLDPWD", "/w"),
            ("CARGO_HOME", "/h/.cargo"),
            ("RUSTFLAGS", "-C target-cpu=native"),
            ("CC", "clang"),
            ("SSH_AUTH_SOCK", "/run/agent"),
            ("GIT_CONFIG_KEY_0", "url.https://github.com/.insteadOf"),
            ("GIT_CONFIG_VALUE_0", "ssh://git@github.com/"),
            ("MAX_TOKENS", "4096"),
            ("TOKENIZERS_PARALLELISM", "false"),
            ("AWS_WEB_IDENTITY_TOKEN_FILE", "/var/t"),
            ("USE_TOKEN", "1"),
            ("API_KEY", ""),
            ("CI_CACHE_KEY", "linux-1"),
            ("https_proxy", "http://proxy:3128"),
        ] {
            assert!(!looks_like_credential(name, value), "{name}");
        }
    }

    fn withheld(variables: &[(&str, &str)], kept: &str) -> Vec<String> {
        withheld_from(
            variables
                .iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value))),
            kept,
        )
        .into_iter()
        .map(|name| name.into_string().unwrap())
        .collect()
    }

    #[test]
    fn git_settings_go_together_or_not_at_all() {
        let settings = |value| {
            vec![
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "http.extraheader"),
                ("GIT_CONFIG_VALUE_0", value),
            ]
        };
        assert_eq!(
            withheld(&settings("Authorization: Basic abcd"), "").len(),
            3
        );
        assert!(withheld(&settings("false"), "").is_empty());
    }

    #[test]
    fn a_name_the_operator_keeps_is_not_withheld() {
        let variables = [("A_TOKEN", "secret-a"), ("B_TOKEN", "secret-b")];
        assert_eq!(withheld(&variables, "B_TOKEN, C"), ["A_TOKEN"]);
    }

    #[test]
    fn the_note_has_names_and_no_value() {
        let names: Vec<String> = (0..14).map(|n| format!("KEY_{n}")).collect();
        let text = text(&names);
        assert!(text.contains("KEY_0, KEY_1") && text.contains("and 2 more"));
        assert!(first_time("secret-env-test-session"));
        assert!(!first_time("secret-env-test-session"));
    }

    #[test]
    fn nothing_is_withheld_with_the_switch_off() {
        assert!(withheld_names().is_empty());
        assert_eq!(note("s", "env", "", true), None);
    }

    #[test]
    fn what_the_launch_sets_itself_stays() {
        let own = vec![("A_TOKEN".to_string(), "x".to_string())];
        assert!(withheld_beside(&own).is_empty());
    }
}
