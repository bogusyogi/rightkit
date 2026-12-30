//! The chat a command line runs in: the id its variables name and the label its processes prove.

use super::CLI_CALLER_ID;
use super::identify;
use super::roster;
use super::store::Store;
use serde_json::Value;

/// The variables in which Claude, Codex and Muse name the chat a command runs in.
pub const CHAT_VARIABLES: [&str; 3] = [
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_THREAD_ID",
    "MUSE_SESSION_ID",
];

/// The calling chat: `from` when it is not blank, else what the first set one of `variables` names.
/// A claim, not a proof.
pub fn session_chat(from: Option<&str>, variables: &[&str]) -> Option<String> {
    from.map(str::to_string)
        .filter(|f| !f.trim().is_empty())
        .or_else(|| {
            variables.iter().find_map(|name| {
                rightkit_env::var(name)
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            })
        })
}

/// `params` with `fromChat` set to the chat [`CHAT_VARIABLES`] name, when they name one.
pub fn with_from_chat(mut params: Value) -> Value {
    if let (Some(chat), Value::Object(map)) = (session_chat(None, &CHAT_VARIABLES), &mut params) {
        map.insert("fromChat".to_string(), Value::String(chat));
    }
    params
}

/// Why no chat label was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unverified {
    /// The store could not be opened or the caller could not be identified.
    Failed(String),
    /// `named` is not the chat this runs in, which is `runs_in`.
    OtherName { named: String, runs_in: String },
}

/// `<name> (<8 characters of the id>)` of the chat this process is proven to run in, or
/// `outside` for a plain terminal. A `named` chat must be that one, by name or id.
pub fn verified_label(named: Option<&str>, outside: &str) -> Result<String, Unverified> {
    let store = Store::open_default().map_err(|e| Unverified::Failed(e.to_string()))?;
    let sessions = roster::local_sessions(&store);
    let env = |name: &str| std::env::var(name).ok();
    let proven = identify(&sessions, &env, None).map_err(|e| Unverified::Failed(e.to_string()))?;
    let label = if proven.id == CLI_CALLER_ID || !proven.detected {
        outside.to_string()
    } else {
        let short: String = proven.id.chars().take(8).collect();
        format!("{} ({short})", proven.name)
    };
    if let Some(named) = named {
        let named = named.trim();
        let matches_proven = proven.detected
            && (named.eq_ignore_ascii_case(&proven.name) || named.eq_ignore_ascii_case(&proven.id));
        if !named.is_empty() && !matches_proven {
            return Err(Unverified::OtherName {
                named: named.to_string(),
                runs_in: label,
            });
        }
    }
    Ok(label)
}
