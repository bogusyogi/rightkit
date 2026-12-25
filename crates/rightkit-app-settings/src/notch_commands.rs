//! The commands a notch process takes from its settings window: their wire names, which of them
//! only the owner may give, how a settings change ends and which changed switches reach the system.
//! What each command does is the host's.

use serde_json::Value;

use crate::hub_commands::within_bounds;
use crate::{CommandArg, CommandLimits, HubCommand, Outcome, Persisted};

/// Commands only the owner may give.
pub const NOTCH_OWNER_COMMANDS: [&str; 8] = [
    "forgetClaudeAccount",
    "signOut",
    "forgetReading",
    "clipboardClear",
    "helperEnable",
    "helperDisable",
    "installUpdate",
    "quit",
];

/// What a `voiceNotice` command says happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceNotice {
    GettingReady,
    Failed,
    ClipboardRecovery,
    CancelSaved,
    ScreenshotTaken,
}

/// A command that changes settings. `None` inside a variant is a command that lacks what the
/// change needs, which is invalid.
#[derive(Clone, Copy, Debug)]
pub enum SettingsChange<'a> {
    Set(Option<(&'a str, &'a CommandArg)>),
    /// The row to show or hide.
    Connect(Option<(&'a str, bool)>),
    Order(Option<&'a [String]>),
    ResetPosition,
}

impl SettingsChange<'_> {
    /// Applies the change to a copy of `before`; a change that is not accepted is rejected as
    /// `invalid` and nothing is committed.
    pub fn run<S: Clone>(
        self,
        before: S,
        apply: impl FnOnce(&mut S, Self) -> bool,
        commit: impl FnOnce(S, S) -> Persisted,
    ) -> Outcome {
        let mut next = before.clone();
        if apply(&mut next, self) {
            Outcome::Settings(commit(before, next))
        } else {
            Outcome::Rejected("invalid")
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum NotchCommand<'a> {
    Change(SettingsChange<'a>),
    Refresh,
    ToggleLauncher,
    ClipboardClear,
    WatchSensors,
    CheckUpdates,
    TestNotification,
    /// `None` is a notice this version does not know.
    Voice(Option<VoiceNotice>),
    PreviewReset,
    PreviewSessionLimit,
    PreviewWeeklyLimit,
    InstallUpdate,
    /// The provider id the command names.
    SignIn(Option<&'a str>),
    ForgetReading(Option<&'a str>),
    Quit,
    MembraneRetry,
    HubRetry,
    EngineRestart,
    OpenSection(Option<&'a str>),
    Unsupported,
}

impl<'a> NotchCommand<'a> {
    pub fn of(command: &'a HubCommand) -> Self {
        let key = command.key.as_deref();
        let provider = command.provider.as_deref();
        match command.name.as_str() {
            "set" => Self::Change(SettingsChange::Set(key.map(|key| (key, &command.value)))),
            "connect" => Self::Change(SettingsChange::Connect(match (provider, &command.value) {
                (Some(provider), CommandArg::Bool(on)) => Some((provider, *on)),
                _ => None,
            })),
            "order" => Self::Change(SettingsChange::Order(match &command.value {
                CommandArg::List(ids) => Some(ids.as_slice()),
                _ => None,
            })),
            "resetPosition" => Self::Change(SettingsChange::ResetPosition),
            "refresh" => Self::Refresh,
            "toggleLauncher" => Self::ToggleLauncher,
            "clipboardClear" => Self::ClipboardClear,
            "watchSensors" => Self::WatchSensors,
            "checkUpdates" => Self::CheckUpdates,
            "sendTestNotification" => Self::TestNotification,
            "voiceNotice" => Self::Voice(match key {
                Some("gettingReady") => Some(VoiceNotice::GettingReady),
                Some("failed") => Some(VoiceNotice::Failed),
                Some("clipboardRecovery") => Some(VoiceNotice::ClipboardRecovery),
                Some("cancelSaved") => Some(VoiceNotice::CancelSaved),
                Some("screenshotTaken") => Some(VoiceNotice::ScreenshotTaken),
                _ => None,
            }),
            "previewResetAlert" => Self::PreviewReset,
            "previewSessionLimitAlert" => Self::PreviewSessionLimit,
            "previewWeeklyLimitAlert" => Self::PreviewWeeklyLimit,
            "installUpdate" => Self::InstallUpdate,
            "signIn" => Self::SignIn(provider),
            "forgetReading" | "signOut" => Self::ForgetReading(provider),
            "quit" => Self::Quit,
            "membraneRetry" => Self::MembraneRetry,
            "hubRetry" => Self::HubRetry,
            "engineRestart" => Self::EngineRestart,
            "openSection" => Self::OpenSection(key),
            _ => Self::Unsupported,
        }
    }
}

/// What a command other than a settings change does in the host.
pub trait NotchEffects {
    fn refresh(&self);
    /// Whether the user has the launcher switched on.
    fn launcher_enabled(&self) -> bool;
    fn toggle_launcher(&self);
    fn clipboard_clear(&self);
    fn watch_sensors(&self);
    fn check_updates(&self);
    fn test_notification(&self);
    fn voice(&self, notice: VoiceNotice);
    fn preview_reset(&self);
    fn preview_session_limit(&self);
    fn preview_weekly_limit(&self);
    fn install_update(&self);
    /// False when what signs `provider` in is not installed.
    fn sign_in(&self, provider: &str) -> bool;
    fn forget_reading(&self, provider: &str);
    fn quit(&self);
    fn membrane_retry(&self);
    fn hub_retry(&self);
    fn engine_restart(&self);
    fn open_section(&self, section: &str);
}

impl<'a> NotchCommand<'a> {
    /// Carries out the command: a settings change through `change`, every other one through
    /// `effects`. A command that cannot be carried out is rejected.
    pub fn run(
        self,
        effects: &impl NotchEffects,
        change: impl FnOnce(SettingsChange<'a>) -> Outcome,
    ) -> Outcome {
        match self {
            Self::Change(settings) => return change(settings),
            Self::Refresh => effects.refresh(),
            Self::ToggleLauncher => {
                if effects.launcher_enabled() {
                    effects.toggle_launcher();
                }
            }
            Self::ClipboardClear => effects.clipboard_clear(),
            Self::WatchSensors => effects.watch_sensors(),
            Self::CheckUpdates => effects.check_updates(),
            Self::TestNotification => effects.test_notification(),
            Self::Voice(Some(notice)) => effects.voice(notice),
            Self::Voice(None) => return Outcome::Rejected("invalid"),
            Self::PreviewReset => effects.preview_reset(),
            Self::PreviewSessionLimit => effects.preview_session_limit(),
            Self::PreviewWeeklyLimit => effects.preview_weekly_limit(),
            Self::InstallUpdate => effects.install_update(),
            Self::SignIn(provider) => {
                if provider.is_some_and(|provider| !effects.sign_in(provider)) {
                    return Outcome::Rejected("not installed");
                }
            }
            Self::ForgetReading(provider) => {
                if let Some(provider) = provider {
                    effects.forget_reading(provider);
                }
            }
            Self::Quit => effects.quit(),
            Self::MembraneRetry => effects.membrane_retry(),
            Self::HubRetry => effects.hub_retry(),
            Self::EngineRestart => effects.engine_restart(),
            Self::OpenSection(section) => {
                if let Some(section) = section {
                    effects.open_section(section);
                }
            }
            Self::Unsupported => return Outcome::Rejected("unsupported"),
        }
        Outcome::Applied
    }
}

/// The switches whose change is carried to the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemSwitches {
    pub launch_at_login: bool,
    pub nearby_enabled: bool,
    pub installer_auto: bool,
    pub screenshot_to_desktop: bool,
    pub mac_shortcuts: bool,
    pub screenshot_shortcuts: bool,
    pub auto_update_check: bool,
}

pub trait SwitchEffects {
    fn autostart(&self, on: bool);
    fn nearby(&self, on: bool);
    fn installer_auto(&self, on: bool);
    fn screenshot_to_desktop(&self, on: bool);
    fn shortcuts(&self, mac: bool, screenshot: bool);
    fn auto_update(&self, on: bool);
}

/// Carries a commit to the system. The login item changes only when the settings can be saved;
/// where screenshots go is always written again, because the system holds it.
pub fn apply_switches(
    before: SystemSwitches,
    next: SystemSwitches,
    writable: bool,
    effects: &impl SwitchEffects,
) {
    if next.launch_at_login != before.launch_at_login && writable {
        effects.autostart(next.launch_at_login);
    }
    if next.nearby_enabled != before.nearby_enabled {
        effects.nearby(next.nearby_enabled);
    }
    if next.installer_auto != before.installer_auto {
        effects.installer_auto(next.installer_auto);
    }
    effects.screenshot_to_desktop(next.screenshot_to_desktop);
    if next.mac_shortcuts != before.mac_shortcuts
        || next.screenshot_shortcuts != before.screenshot_shortcuts
    {
        effects.shortcuts(next.mac_shortcuts, next.screenshot_shortcuts);
    }
    if next.auto_update_check != before.auto_update_check {
        effects.auto_update(next.auto_update_check);
    }
}

const DRIVE_ALERT_LIMITS: CommandLimits = CommandLimits {
    max_bytes: 16 * 1024,
    max_elements: 512,
    max_depth: 12,
    max_list_items: 0,
    max_item_bytes: 0,
};

/// The `(id, message)` of a `driveAlert` command's text; `None` when it is not one the host may
/// raise. The command channel has already refused a text that repeats a key.
pub fn parse_drive_alert(text: &str) -> Option<(String, String)> {
    let bytes = text.as_bytes();
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes.len() > DRIVE_ALERT_LIMITS.max_bytes {
        return None;
    }
    let root: Value = serde_json::from_slice(bytes).ok()?;
    if !within_bounds(&root, 0, &DRIVE_ALERT_LIMITS) {
        return None;
    }
    let id = root.get("id")?.as_str().filter(|id| !id.is_empty())?;
    let message = root
        .get("message")?
        .as_str()
        .filter(|message| !message.is_empty())?;
    Some((id.to_string(), message.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Recorded {
        launcher: bool,
        done: RefCell<Vec<String>>,
    }

    impl Recorded {
        fn note(&self, what: &str) {
            self.done.borrow_mut().push(what.to_string());
        }
    }

    impl NotchEffects for Recorded {
        fn refresh(&self) {
            self.note("refresh");
        }
        fn launcher_enabled(&self) -> bool {
            self.launcher
        }
        fn toggle_launcher(&self) {
            self.note("launcher");
        }
        fn clipboard_clear(&self) {
            self.note("clipboard");
        }
        fn watch_sensors(&self) {
            self.note("sensors");
        }
        fn check_updates(&self) {
            self.note("check updates");
        }
        fn test_notification(&self) {
            self.note("test notification");
        }
        fn voice(&self, _: VoiceNotice) {
            self.note("voice");
        }
        fn preview_reset(&self) {
            self.note("preview reset");
        }
        fn preview_session_limit(&self) {
            self.note("preview session");
        }
        fn preview_weekly_limit(&self) {
            self.note("preview weekly");
        }
        fn install_update(&self) {
            self.note("install update");
        }
        fn sign_in(&self, provider: &str) -> bool {
            let installed = provider != "absent";
            if installed {
                self.note("sign in");
            }
            installed
        }
        fn forget_reading(&self, provider: &str) {
            self.note(provider);
        }
        fn quit(&self) {
            self.note("quit");
        }
        fn membrane_retry(&self) {
            self.note("membrane retry");
        }
        fn hub_retry(&self) {
            self.note("hub retry");
        }
        fn engine_restart(&self) {
            self.note("engine restart");
        }
        fn open_section(&self, section: &str) {
            self.note(section);
        }
    }

    fn run(command: NotchCommand<'_>, effects: &Recorded) -> Outcome {
        command.run(effects, |_| Outcome::Rejected("change"))
    }

    #[test]
    fn what_cannot_be_carried_out_is_rejected() {
        let effects = Recorded::default();
        assert_eq!(
            run(NotchCommand::Voice(None), &effects),
            Outcome::Rejected("invalid")
        );
        assert_eq!(
            run(NotchCommand::SignIn(Some("absent")), &effects),
            Outcome::Rejected("not installed")
        );
        assert_eq!(
            run(NotchCommand::Unsupported, &effects),
            Outcome::Rejected("unsupported")
        );
        assert!(effects.done.borrow().is_empty());
    }

    #[test]
    fn each_command_has_its_own_effect() {
        let cases = [
            (NotchCommand::Refresh, "refresh"),
            (NotchCommand::ToggleLauncher, "launcher"),
            (NotchCommand::ClipboardClear, "clipboard"),
            (NotchCommand::WatchSensors, "sensors"),
            (NotchCommand::CheckUpdates, "check updates"),
            (NotchCommand::TestNotification, "test notification"),
            (NotchCommand::Voice(Some(VoiceNotice::Failed)), "voice"),
            (NotchCommand::PreviewReset, "preview reset"),
            (NotchCommand::PreviewSessionLimit, "preview session"),
            (NotchCommand::PreviewWeeklyLimit, "preview weekly"),
            (NotchCommand::InstallUpdate, "install update"),
            (NotchCommand::SignIn(Some("claude")), "sign in"),
            (NotchCommand::ForgetReading(Some("claude")), "claude"),
            (NotchCommand::Quit, "quit"),
            (NotchCommand::MembraneRetry, "membrane retry"),
            (NotchCommand::HubRetry, "hub retry"),
            (NotchCommand::EngineRestart, "engine restart"),
            (NotchCommand::OpenSection(Some("usage")), "usage"),
        ];
        for (command, effect) in cases {
            let effects = Recorded {
                launcher: true,
                ..Recorded::default()
            };
            assert_eq!(run(command, &effects), Outcome::Applied, "{effect}");
            assert_eq!(*effects.done.borrow(), [effect]);
        }
    }

    #[test]
    fn the_launcher_opens_only_while_it_is_switched_on() {
        let mut effects = Recorded::default();
        assert_eq!(
            run(NotchCommand::ToggleLauncher, &effects),
            Outcome::Applied
        );
        assert!(effects.done.borrow().is_empty());
        effects.launcher = true;
        run(NotchCommand::ToggleLauncher, &effects);
        assert_eq!(*effects.done.borrow(), ["launcher"]);
    }

    #[test]
    fn clearing_and_forgetting_delete_only_what_is_named() {
        let effects = Recorded::default();
        assert_eq!(
            run(NotchCommand::ForgetReading(None), &effects),
            Outcome::Applied
        );
        assert!(effects.done.borrow().is_empty());
        assert_eq!(
            run(NotchCommand::ClipboardClear, &effects),
            Outcome::Applied
        );
        assert_eq!(
            run(NotchCommand::ForgetReading(Some("claude")), &effects),
            Outcome::Applied
        );
        assert_eq!(*effects.done.borrow(), ["clipboard", "claude"]);
    }
}
