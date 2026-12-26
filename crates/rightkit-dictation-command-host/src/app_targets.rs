//! The applications a dictation host treats specially: Windows terminals and opaque hosts, and the
//! macOS applications known by bundle identifier. These are the defaults the dictation apps ship
//! with; a host passes them as they are, or adds its own with [`with_defaults`].

use crate::evidence_gate::{AppTargetPolicy, UnclassifiedPaste};

/// Windows: the terminal processes that take a pane pin (`DeliveryConfig::wezterm_gui_process_names`,
/// `StreamingHost::terminal_process_names`).
pub const TERMINAL_PROCESS_NAMES: &[&str] = &["wezterm-gui.exe"];

/// Windows: the apps whose focused child is unstable (`DeliveryConfig::opaque_process_names`).
pub const OPAQUE_PROCESS_NAMES: &[&str] = &[
    "WhatsApp.Root.exe",
    "WindowsTerminal.exe",
    "wt.exe",
    "OpenConsole.exe",
    "conhost.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "alacritty.exe",
    "mintty.exe",
];

/// macOS: the terminals that are never written into automatically.
pub const MACOS_TERMINAL_BUNDLE_IDS: &[&str] = &[];

/// macOS: the applications streaming may write into.
pub const MACOS_STREAMING_BUNDLE_IDS: &[&str] = &["com.apple.TextEdit", "com.apple.Notes"];

/// The policy over the default macOS lists. The host still chooses what an unlisted application
/// does on paste.
pub const fn macos_app_policy(unclassified_paste: UnclassifiedPaste) -> AppTargetPolicy {
    match AppTargetPolicy::new(
        MACOS_TERMINAL_BUNDLE_IDS,
        MACOS_STREAMING_BUNDLE_IDS,
        unclassified_paste,
    ) {
        Err(_) => panic!("the default macOS application lists are invalid"),
        Ok(policy) => policy,
    }
}

/// `defaults` followed by the host's `added`, for a `static` list. `N` must be both lengths
/// together; any other `N` fails the build.
pub const fn with_defaults<const N: usize>(
    defaults: &[&'static str],
    added: &[&'static str],
) -> [&'static str; N] {
    assert!(N == defaults.len() + added.len(), "N must hold both lists");
    let mut all = [""; N];
    let mut i = 0;
    while i < N {
        all[i] = if i < defaults.len() {
            defaults[i]
        } else {
            added[i - defaults.len()]
        };
        i += 1;
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence_gate::AppClass;

    #[test]
    fn default_windows_lists_name_the_terminal_and_the_opaque_hosts() {
        assert_eq!(TERMINAL_PROCESS_NAMES, ["wezterm-gui.exe"]);
        assert_eq!(OPAQUE_PROCESS_NAMES.len(), 10);
        assert!(OPAQUE_PROCESS_NAMES.contains(&"WindowsTerminal.exe"));
        assert!(OPAQUE_PROCESS_NAMES.contains(&"WhatsApp.Root.exe"));
    }

    #[test]
    fn default_macos_policy_streams_into_the_listed_apps_only() {
        let policy = macos_app_policy(UnclassifiedPaste::Allow);
        assert!(matches!(
            policy.classify("com.apple.Notes"),
            AppClass::StreamingAllowed
        ));
        assert!(matches!(
            policy.classify("com.example.other"),
            AppClass::Unclassified
        ));
        assert!(matches!(
            policy.unclassified_paste(),
            UnclassifiedPaste::Allow
        ));
    }

    #[test]
    fn a_host_adds_to_a_default_list() {
        static LIST: [&str; 2] = with_defaults(TERMINAL_PROCESS_NAMES, &["mine.exe"]);
        assert_eq!(LIST, ["wezterm-gui.exe", "mine.exe"]);
    }
}
