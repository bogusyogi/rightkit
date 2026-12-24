//! Classifies a finished voice command's `(action, detail)` pair.
//! The host supplies every displayed label.

/// The kind of a completed command. Variants name what happened, not any wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOutcome {
    LaunchApp,
    MouseClick,
    MouseScroll,
    PowerLock,
    PowerSleep,
    PowerRestart,
    PowerShutdown,
    PowerSignOut,
    PowerOther,
    ClearClipboard,
    BackspaceLast,
    AlwaysOnTop,
    ForceQuit,
    SpecialOther,
    LastPasteTransform,
    RunShortcut,
    SwitchWindow,
    Copy,
    Paste,
    Save,
    Undo,
    Redo,
    Back,
    Forward,
    Refresh,
    Close,
    NewTab,
    Find,
    Other,
}

/// Classify an engine command result. Case-insensitive; `detail` may be absent.
pub fn classify(action: &str, detail: Option<&str>) -> CommandOutcome {
    use CommandOutcome::*;
    let action = action.to_ascii_lowercase();
    let detail = detail.unwrap_or("").to_ascii_lowercase();
    let haystack = format!("{action} {detail}");

    if action == "launch_app" {
        return LaunchApp;
    }
    if action == "mouse_click" {
        return MouseClick;
    }
    if action == "mouse_scroll" {
        return MouseScroll;
    }
    if action == "power" {
        if haystack.contains("lock") {
            return PowerLock;
        }
        if haystack.contains("sleep") {
            return PowerSleep;
        }
        if haystack.contains("restart") {
            return PowerRestart;
        }
        if haystack.contains("shutdown") {
            return PowerShutdown;
        }
        if haystack.contains("sign out") {
            return PowerSignOut;
        }
        return PowerOther;
    }
    if action == "special" {
        if haystack.contains("clear_clipboard") {
            return ClearClipboard;
        }
        if haystack.contains("backspace_last") {
            return BackspaceLast;
        }
        if haystack.contains("always_on_top") {
            return AlwaysOnTop;
        }
        if haystack.contains("force_quit") {
            return ForceQuit;
        }
        return SpecialOther;
    }
    if action == "last_paste_transform" {
        return LastPasteTransform;
    }
    if action == "run_shortcut" {
        return RunShortcut;
    }
    if action == "key_sequence" {
        // Whole chords only: "ctrl+shift+z" is not "ctrl+s", and the description is free text.
        let chords: Vec<&str> = detail
            .split_once("chords=")
            .and_then(|(_, rest)| rest.split_once("  desc="))
            .map(|(list, _)| list.split('|').collect())
            .unwrap_or_default();
        let sent = |any_of: &[&str]| chords.iter().any(|chord| any_of.contains(chord));
        if sent(&["cmd+tab", "alt+tab", "ctrl+tab", "ctrl+shift+tab"]) {
            return SwitchWindow;
        }
        if sent(&["ctrl+c", "cmd+c"]) {
            return Copy;
        }
        if sent(&["ctrl+v", "cmd+v"]) {
            return Paste;
        }
        if sent(&["ctrl+s", "cmd+s"]) {
            return Save;
        }
        if sent(&["ctrl+z", "cmd+z"]) {
            return Undo;
        }
        if sent(&["ctrl+y", "cmd+shift+z", "ctrl+shift+z"]) {
            return Redo;
        }
        if sent(&["alt+left", "cmd+["]) {
            return Back;
        }
        if sent(&["alt+right", "cmd+]"]) {
            return Forward;
        }
        if sent(&["ctrl+r", "cmd+r", "f5"]) {
            return Refresh;
        }
        if sent(&["ctrl+w", "cmd+w"]) {
            return Close;
        }
        if sent(&["ctrl+t", "cmd+t"]) {
            return NewTab;
        }
        if sent(&["ctrl+f", "cmd+f"]) {
            return Find;
        }
    }
    Other
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The detail as `rightkit-dictation-command-host` writes it.
    fn keys(chords: &str, description: &str) -> CommandOutcome {
        let detail = format!("1 chord(s)  chords={chords}  desc=Some({description:?})");
        classify("key_sequence", Some(&detail))
    }

    #[test]
    fn a_key_command_is_named_by_its_whole_chord() {
        assert_eq!(keys("ctrl+c", "Copy"), CommandOutcome::Copy);
        assert_eq!(keys("ctrl+z", "Undo"), CommandOutcome::Undo);
        assert_eq!(
            keys("ctrl+shift+z", "Chord ctrl+shift+z"),
            CommandOutcome::Redo
        );
        assert_eq!(
            keys("ctrl+shift+x", "Chord ctrl+shift+x"),
            CommandOutcome::Other
        );
        assert_eq!(keys("shift+end|ctrl+c", "Copy line"), CommandOutcome::Copy);
    }
}
