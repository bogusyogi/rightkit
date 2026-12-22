//! The OS notification for new mail and ended snoozes. It is posted here, not by the window,
//! so it arrives while the webview is hidden or suspended.

use rightkit_app_lock::AppLockState;

use crate::shell::settings::preference;

/// The `notify` preference and the account's own switch; both default to on.
fn wanted(account_id: &str) -> bool {
    let on = preference("notify").and_then(|v| v.as_bool()) != Some(false);
    let muted = preference("notifyAccounts")
        .and_then(|v| v.get(account_id).and_then(serde_json::Value::as_bool))
        == Some(false);
    on && !muted
}

/// Anything but a known unlocked or disabled lock hides what the mail says.
fn locked() -> bool {
    !rightkit_mail_engine::ipc::last_known_lock_status()
        .is_some_and(|s| matches!(s.state, AppLockState::Disabled | AppLockState::Unlocked))
}

pub(crate) fn announce(account_id: &str, count: usize, from: &str, subject: &str) {
    if !wanted(account_id) {
        return;
    }
    let (title, body) = if locked() {
        let plural = if count == 1 { "" } else { "s" };
        ("New mail".into(), format!("{count} new message{plural}"))
    } else if count == 1 {
        let subject = if subject.trim().is_empty() {
            "(no subject)"
        } else {
            subject
        };
        (from.to_string(), subject.to_string())
    } else {
        (account_id.to_string(), format!("{count} new messages"))
    };
    show(title, body);
}

pub(crate) fn announce_snooze(account_id: &str, subject: &str) {
    if !wanted(account_id) {
        return;
    }
    let body = if locked() || subject.trim().is_empty() {
        "A snoozed conversation is back."
    } else {
        subject
    };
    show("Snooze ended".into(), body.to_string());
}

/// Off the event pump thread: the post can wait on an OS permission prompt.
fn show(title: String, body: String) {
    let title = if title.trim().is_empty() {
        "New mail".to_string()
    } else {
        title
    };
    let sound = preference("sound").and_then(|v| v.as_bool()) == Some(true);
    std::thread::spawn(move || {
        if let Err(e) = crate::approval::post(&title, &body, sound) {
            rightkit_mail_engine::write_perf_diag(&format!("mail notification not shown: {e}"));
        }
    });
}
