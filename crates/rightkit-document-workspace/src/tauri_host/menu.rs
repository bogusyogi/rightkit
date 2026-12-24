//! The macOS menu bar of a document workspace: the item ids the page listens for, the key
//! equivalents and the state of the document commands. The app names, orders and words the items.
//!
//! `doc-key:` items replay the keystroke the web shortcut layer already handles, so behaviour, focus
//! guards and per-format routing stay in one place (`useGlobalShortcuts`). `doc-event:` items fire
//! `<app>:<name>`. `doc-cmd:` items are document commands: they start disabled, and the active
//! document enables and ticks the ones that apply through [`set_native_menu_state`].

use rightkit_logs::Level;
use rightkit_tauri_shell::menu::{
    set_scoped_state, MenuBridge, MenuEntry, MenuOverride, OverrideRole,
};
use tauri::{AppHandle, Manager, Wry};

use super::DocumentHost;

const PREFIX: &str = "doc";
const COMMAND_PREFIX: &str = "doc-cmd:";
const UNDO: &str = "editor-undo";
const REDO: &str = "editor-redo";
const QUIT: &str = "application-quit";

/// A key equivalent of the menu bar. The chords mirror `DOCUMENT_SHORTCUTS` in
/// `@rightkit/document-workspace`, where the page handles them.
#[derive(Debug, Clone, Copy)]
pub enum Shortcut {
    New,
    Open,
    ReopenClosed,
    Close,
    Save,
    SaveAs,
    Print,
    Find,
    Replace,
    FindNext,
    FindPrevious,
    ToggleEdit,
    ToggleSidebar,
    ResetZoom,
    DistractionFree,
    CommandPalette,
}

impl Shortcut {
    /// The keystroke the item replays, in the menu bridge's words.
    const fn keys(self) -> &'static str {
        match self {
            Self::New => "meta+n",
            Self::Open => "meta+o",
            Self::ReopenClosed => "meta+shift+t",
            Self::Close => "meta+w",
            Self::Save => "meta+s",
            Self::SaveAs => "meta+shift+s",
            Self::Print => "meta+p",
            Self::Find => "meta+f",
            // Cmd+H is Hide on macOS, so Replace keeps its web Ctrl+H route without a key equivalent.
            Self::Replace => "ctrl+h",
            Self::FindNext => "meta+g",
            Self::FindPrevious => "meta+shift+g",
            Self::ToggleEdit => "meta+e",
            Self::ToggleSidebar => "meta+\\",
            Self::ResetZoom => "meta+0",
            Self::DistractionFree => "meta+shift+f",
            Self::CommandPalette => "meta+shift+p",
        }
    }

    fn accelerator(self) -> Option<String> {
        let keys = self.keys();
        let rest = keys.strip_prefix("meta+")?;
        let mut accelerator = String::from("CmdOrCtrl");
        for part in rest.split('+') {
            accelerator.push('+');
            match part {
                "shift" => accelerator.push_str("Shift"),
                key => accelerator.push_str(&key.to_ascii_uppercase()),
            }
        }
        Some(accelerator)
    }
}

/// An item that replays `shortcut`'s keystroke in the page.
pub fn key(shortcut: Shortcut, label: &str) -> MenuEntry {
    let id = format!("{PREFIX}-key:{}", shortcut.keys());
    match shortcut.accelerator() {
        Some(accelerator) => MenuEntry::accel(&id, label, &accelerator),
        None => MenuEntry::item(&id, label),
    }
}

/// A document command, disabled until the active document enables it.
pub fn command(id: &str, label: &str) -> MenuEntry {
    MenuEntry::item(&format!("{COMMAND_PREFIX}{id}"), label).disabled()
}

/// A document command with a tick.
pub fn check(id: &str, label: &str) -> MenuEntry {
    MenuEntry::check(&format!("{COMMAND_PREFIX}{id}"), label, false).disabled()
}

/// Select Next/Previous Tab, for the Window menu. They fire events: a replayed key only models
/// single alphanumeric accelerators, and Ctrl+Tab is not one.
pub fn tab_items(next: &str, previous: &str) -> Vec<MenuEntry> {
    vec![
        MenuEntry::accel(&format!("{PREFIX}-event:next-tab"), next, "Ctrl+Tab"),
        MenuEntry::accel(
            &format!("{PREFIX}-event:prev-tab"),
            previous,
            "Ctrl+Shift+Tab",
        ),
    ]
}

/// `MenuSpec::settings`: the id and key equivalent of the Settings item.
pub fn settings_item() -> (String, String) {
    (
        format!("{PREFIX}-event:open-settings"),
        "CmdOrCtrl+,".into(),
    )
}

/// Undo, Redo and Quit, routed through the page so editors and the unsaved-changes gate see them.
pub fn overrides() -> Vec<MenuOverride> {
    vec![
        MenuOverride::new(OverrideRole::Undo, UNDO),
        MenuOverride::new(OverrideRole::Redo, REDO),
        MenuOverride::new(OverrideRole::Quit, QUIT),
    ]
}

/// Route a click into the page. `namespace` is the page's event prefix; Quit goes through the same
/// Save/Discard/Cancel gate as the titlebar close button.
pub fn on_menu(app: &AppHandle<Wry>, namespace: &str, id: &str) {
    let bridge = MenuBridge::new(PREFIX, namespace)
        .undo_redo(UNDO, REDO)
        .close_window(QUIT);
    if let Err(error) = bridge.handle(app, id) {
        note(app, "menu_command_not_sent", &error);
    }
}

/// Enables and ticks the document commands of the active document; every other one is disabled.
#[tauri::command]
pub fn set_native_menu_state(app: AppHandle, enabled: Vec<String>, checked: Vec<String>) {
    if let Err(error) = set_scoped_state(&app, COMMAND_PREFIX, &enabled, &checked) {
        note(&app, "menu_state_not_set", &error.to_string());
    }
}

fn note(app: &AppHandle<Wry>, event: &str, error: &str) {
    (app.state::<DocumentHost>().log.detail)(event, Level::Warn, error);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accelerators_spell_the_replayed_keys() {
        assert_eq!(
            Shortcut::ReopenClosed.accelerator().as_deref(),
            Some("CmdOrCtrl+Shift+T")
        );
        assert_eq!(
            Shortcut::ToggleSidebar.accelerator().as_deref(),
            Some("CmdOrCtrl+\\")
        );
        assert_eq!(Shortcut::Replace.accelerator(), None);
    }
}
