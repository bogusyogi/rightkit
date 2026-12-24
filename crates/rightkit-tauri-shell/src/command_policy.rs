//! A default-deny allowlist for an app's IPC commands. The app supplies the table (each command,
//! the capability it exercises and the windows that may call it) and the two window labels; a
//! command that is not in the table, or is called from another window, is refused.

use std::fmt;

/// The refusal a command answers when the caller's window is told no reason.
pub const FORBIDDEN: &str = "forbidden";

/// Declare an app's capability enum with the name of each capability. `name` and `Display` give
/// the name; `FromStr` accepts exactly a declared name and refuses everything else.
#[macro_export]
macro_rules! command_capabilities {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $($variant:ident => $text:literal),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        $vis enum $name {
            $($variant),+
        }

        impl $name {
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl ::core::str::FromStr for $name {
            type Err = ();

            fn from_str(value: &str) -> ::core::result::Result<Self, ()> {
                [$(Self::$variant),+]
                    .into_iter()
                    .find(|capability| capability.name() == value)
                    .ok_or(())
            }
        }
    };
}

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

/// Why [`CommandTable::gate`] refused a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateRefusal<C> {
    NotAllowed(CommandRefusal<C>),
    /// The caller may use the command, but the host has its feature switched off.
    Disabled,
}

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

    /// [`Self::authorize`] for a command that answers [`FORBIDDEN`] and nothing more.
    ///
    /// # Errors
    ///
    /// [`FORBIDDEN`], for an unknown command and for a window that may not call it.
    pub fn require(&self, window_label: &str, command: &str) -> Result<(), String> {
        self.authorize(window_label, command)
            .map(|_| ())
            .map_err(|_| FORBIDDEN.to_owned())
    }

    /// [`Self::authorize`] for a command behind the feature switch `enabled`. The caller is checked
    /// first, so a window that may not call the command does not learn whether the feature is on.
    pub fn gate(
        &self,
        window_label: &str,
        command: &str,
        enabled: bool,
    ) -> Result<(), GateRefusal<C>> {
        self.authorize(window_label, command)
            .map_err(GateRefusal::NotAllowed)?;
        if enabled {
            Ok(())
        } else {
            Err(GateRefusal::Disabled)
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

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: CommandTable<&str> = CommandTable {
        rules: &[CommandRule {
            command: "list",
            capability: "devices",
            scope: WindowScope::Main,
        }],
        main_window: "main",
        onboarding_window: "setup",
    };

    crate::command_capabilities! {
        enum Capability {
            DeviceLink => "device-link.registry",
        }
    }

    #[test]
    fn a_capability_is_read_back_from_its_exact_name_only() {
        assert_eq!(Capability::DeviceLink.to_string(), "device-link.registry");
        assert_eq!("device-link.registry".parse(), Ok(Capability::DeviceLink));
        assert_eq!("device-link".parse::<Capability>(), Err(()));
    }

    #[test]
    fn a_refused_caller_is_told_only_forbidden() {
        assert_eq!(TABLE.require("main", "list"), Ok(()));
        for (window, command) in [("setup", "list"), ("main", "unknown")] {
            assert_eq!(TABLE.require(window, command), Err(FORBIDDEN.to_owned()));
        }
    }

    #[test]
    fn the_gate_checks_the_caller_before_the_feature_switch() {
        assert_eq!(TABLE.gate("main", "list", true), Ok(()));
        assert_eq!(
            TABLE.gate("main", "list", false),
            Err(GateRefusal::Disabled)
        );
        for enabled in [true, false] {
            assert!(matches!(
                TABLE.gate("setup", "list", enabled),
                Err(GateRefusal::NotAllowed(_))
            ));
        }
    }
}
