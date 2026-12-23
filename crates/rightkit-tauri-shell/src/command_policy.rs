//! A default-deny allowlist for an app's IPC commands. The app supplies the table (each command,
//! the capability it exercises and the windows that may call it) and the two window labels; a
//! command that is not in the table, or is called from another window, is refused.

use std::fmt;

/// Which of the app's windows may call a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowScope {
    Main,
    Onboarding,
    MainOrOnboarding,
    AnyApplicationWindow,
}

/// One allowlisted command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandRule<C> {
    pub command: &'static str,
    pub capability: C,
    pub scope: WindowScope,
}

/// Why a command was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandRefusal<C> {
    UnknownCommand(String),
    WindowNotAllowed {
        command: String,
        window: String,
        capability: C,
    },
}

impl<C: fmt::Display> fmt::Display for CommandRefusal<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCommand(command) => write!(f, "IPC command is not allowlisted: {command}"),
            Self::WindowNotAllowed {
                command,
                window,
                capability,
            } => write!(
                f,
                "IPC command {command} requires {capability} and is not allowed from window {window}"
            ),
        }
    }
}

impl<C: fmt::Debug + fmt::Display> std::error::Error for CommandRefusal<C> {}

/// The app's allowlist.
pub struct CommandTable<C: 'static> {
    pub rules: &'static [CommandRule<C>],
    pub main_window: &'static str,
    pub onboarding_window: &'static str,
}

impl<C: Copy> CommandTable<C> {
    fn window_matches(&self, scope: WindowScope, label: &str) -> bool {
        match scope {
            WindowScope::Main => label == self.main_window,
            WindowScope::Onboarding => label == self.onboarding_window,
            WindowScope::MainOrOnboarding | WindowScope::AnyApplicationWindow => {
                label == self.main_window || label == self.onboarding_window
            }
        }
    }

    /// The rule for `command`, if it is allowlisted.
    pub fn rule(&self, command: &str) -> Option<&'static CommandRule<C>> {
        self.rules.iter().find(|entry| entry.command == command)
    }

    /// The rule that lets `window_label` call `command`.
    pub fn authorize(
        &self,
        window_label: &str,
        command: &str,
    ) -> Result<&'static CommandRule<C>, CommandRefusal<C>> {
        let entry = self
            .rule(command)
            .ok_or_else(|| CommandRefusal::UnknownCommand(command.to_owned()))?;
        if self.window_matches(entry.scope, window_label) {
            Ok(entry)
        } else {
            Err(CommandRefusal::WindowNotAllowed {
                command: command.to_owned(),
                window: window_label.to_owned(),
                capability: entry.capability,
            })
        }
    }
}

/// Wrap an invoke handler so that only calls the table allows reach it.
pub fn enforce<R, F, C>(
    table: &'static CommandTable<C>,
    handler: F,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static
where
    R: tauri::Runtime,
    F: Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
    C: Copy + fmt::Display + Send + Sync + 'static,
{
    move |invoke| {
        let label = invoke.message.webview_ref().label().to_owned();
        match table.authorize(&label, invoke.message.command()) {
            Ok(_) => handler(invoke),
            Err(error) => {
                invoke.resolver.reject(error.to_string());
                true
            }
        }
    }
}
