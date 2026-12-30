use super::*;

/// A peer that is only a name, for a receipt with no chat behind it.
pub fn placeholder(label: &str, alias: &str) -> Peer {
    Peer {
        id: label.to_string(),
        session: label.to_string(),
        name: label.to_string(),
        display: label.to_string(),
        device: alias.to_string(),
        device_alias: alias.to_string(),
        local: true,
        kind: String::new(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: None,
        liveness: "unknown".to_string(),
        last_seen_ms: None,
        wake: String::new(),
        account: String::new(),
        capability: None,
        former: Vec::new(),
    }
}

pub fn failed(label: &str, alias: &str, error: &ChatError) -> SendOutcome {
    let status = match error {
        ChatError::NotFound(_)
        | ChatError::Invalid(_)
        | ChatError::Ambiguous { .. }
        | ChatError::Stale(_) => ReceiptState::Refused,
        _ => ReceiptState::Unknown,
    };
    SendOutcome {
        msg_id: String::new(),
        to: placeholder(label, alias),
        status: status.as_str().to_string(),
        detail: error.to_string(),
    }
}

/// The account's own home folder. A unit test gets an empty scratch folder instead, so none of them
/// reads this computer's chats, its Codex queue or its Claude Desktop folders.
#[cfg(not(any(test, feature = "test-support")))]
pub fn account_home() -> std::path::PathBuf {
    rightkit_app_host::account_home()
}

#[cfg(any(test, feature = "test-support"))]
pub fn account_home() -> std::path::PathBuf {
    let home = std::env::temp_dir().join("rk-chat-test-home");
    std::fs::create_dir_all(&home).expect("a scratch home");
    home
}

/// The folder the environment variable `name` names, when it is set. A unit test takes only one inside
/// the temp folder: a variable of the shell that runs the tests can name the user's real folder.
pub fn env_folder(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .filter(|v| {
            !cfg!(any(test, feature = "test-support"))
                || std::path::Path::new(v).starts_with(std::env::temp_dir())
        })
}
