//! Who may call what on a resident engine that serves several programs of one app: the desktop
//! shell, the settings window, the command line and a gateway for outside clients. The host passes
//! its own program labels and method names; the rules are here.

use std::sync::atomic::{AtomicBool, Ordering};

use rightkit_daemon::single_instance::Claim;
use rightkit_daemon::ServiceError;

/// The labels the engine gives its verified callers.
#[derive(Clone, Copy)]
pub struct Apps {
    /// The always-running desktop shell.
    pub shell: &'static str,
    /// The settings window.
    pub window: &'static str,
    pub cli: &'static str,
    pub gateway: &'static str,
}

impl Apps {
    fn owner_ui(&self, app: &str) -> bool {
        app == self.shell || app == self.window
    }

    /// The programs that run on this computer for its user; anything else is treated as outside.
    pub fn is_local(&self, app: &str) -> bool {
        self.owner_ui(app) || app == self.cli
    }

    fn task_app(&self, app: &str) -> bool {
        app == self.shell || app == self.cli
    }
}

/// A method family some of which only the person at the computer may call.
#[derive(Clone, Copy)]
pub struct Family<'a> {
    pub methods: &'a [&'a str],
    pub owner_only: fn(&str) -> bool,
}

/// The host's method names, by the class each belongs to. A list the build does not serve is empty.
pub struct Methods<'a> {
    /// Memory service methods, for the owner's two windows.
    pub memory_service: &'a [&'a str],
    /// The `profile.*` methods the owner's windows alone may call.
    pub profile_owner: &'a [&'a str],
    /// The `sync.*` methods the owner's windows alone may call.
    pub sync_owner: &'a [&'a str],
    pub admin_run: &'a str,
    pub admin_pending: &'a str,
    pub owner_run: &'a str,
    pub identity_provide: &'a str,
    /// The shell's command queue: `shell_submit` puts a command, the rest are the shell's own.
    pub shell_submit: &'a str,
    pub shell_commands: &'a [&'a str],
    pub inbox: Option<Family<'a>>,
    pub assist: Option<Family<'a>>,
    pub agent_resume: &'a str,
    pub tasks: &'a [&'a str],
    /// The task methods the settings window may also call.
    pub window_tasks: &'a [&'a str],
    /// Questions asked from a page of the settings window.
    pub window_ask: &'a [&'a str],
    pub remote_owner: &'a [&'a str],
    /// For a build with a device link: whether a `device.*` method needs the owner's window.
    pub device_owner_ui: Option<fn(&str) -> bool>,
}

/// Whether the caller labelled `app` may call `method`.
pub fn may_call(apps: &Apps, methods: &Methods<'_>, app: &str, method: &str) -> bool {
    let owner_ui = apps.owner_ui(app);
    let local = apps.is_local(app);
    if method == "shutdown" {
        return apps.task_app(app);
    }
    if methods.memory_service.contains(&method) {
        return owner_ui;
    }
    if method.starts_with("profile.") {
        return if methods.profile_owner.contains(&method) {
            owner_ui
        } else {
            local
        };
    }
    if method.starts_with("sync.") {
        return if methods.sync_owner.contains(&method) {
            owner_ui
        } else {
            local
        };
    }
    if method == methods.admin_run || method == methods.owner_run {
        return app == apps.cli;
    }
    if method == methods.admin_pending {
        return app == apps.shell;
    }
    if method == methods.identity_provide {
        return app == apps.window;
    }
    if method == methods.shell_submit {
        return app == apps.window || app == apps.cli;
    }
    if methods.shell_commands.contains(&method) {
        return app == apps.shell;
    }
    if method.starts_with("browser.remote.") {
        return owner_ui;
    }
    if method.starts_with("browser.") {
        return local;
    }
    for family in [methods.inbox, methods.assist].into_iter().flatten() {
        if family.methods.contains(&method) {
            return if (family.owner_only)(method) {
                owner_ui
            } else {
                local
            };
        }
    }
    if method == methods.agent_resume {
        return owner_ui;
    }
    if methods.tasks.contains(&method) {
        return apps.task_app(app)
            || (app == apps.window && methods.window_tasks.contains(&method));
    }
    if methods.window_ask.contains(&method) {
        return app == apps.window;
    }
    if methods.remote_owner.contains(&method) {
        return owner_ui;
    }
    if let Some(needs_owner_ui) = methods.device_owner_ui {
        if method.starts_with("device.") {
            if !local {
                return false;
            }
            if !owner_ui {
                return !needs_owner_ui(method);
            }
        }
    }
    true
}

/// The refusal of a method that only the person at the computer may call.
pub fn owner_ui_required(method: &str, needs: &str) -> ServiceError {
    ServiceError::new("owner_ui_required", format!("{method} {needs}"))
}

/// The "chat is starting" state of a resident engine: chat methods are refused, retryably, while
/// the chat service is still coming up.
pub struct ChatStart {
    starting: AtomicBool,
}

impl Default for ChatStart {
    fn default() -> Self {
        Self::new()
    }
}

/// Why chat was not started.
pub struct ChatNotStarted {
    /// True when the claim itself failed, so chat stays off for everyone.
    pub failed: bool,
    pub claim: Claim,
}

/// Clears the starting state when the start ends, however it ends.
pub struct ChatStarting<'a>(&'a ChatStart);

impl Drop for ChatStarting<'_> {
    fn drop(&mut self) {
        self.0.starting.store(false, Ordering::SeqCst);
    }
}

impl ChatStart {
    pub const fn new() -> Self {
        Self {
            starting: AtomicBool::new(false),
        }
    }

    pub fn is_starting(&self) -> bool {
        self.starting.load(Ordering::SeqCst)
    }

    /// Only the instance that owns the claim starts chat; anything else fails closed. The host
    /// drops the returned guard when its start has finished.
    ///
    /// # Errors
    ///
    /// Why chat stays off.
    pub fn begin(&self, claim: Claim) -> Result<ChatStarting<'_>, ChatNotStarted> {
        match claim {
            Claim::Owned => {
                self.starting.store(true, Ordering::SeqCst);
                Ok(ChatStarting(self))
            }
            Claim::Taken => Err(ChatNotStarted {
                failed: false,
                claim: Claim::Taken,
            }),
            Claim::Unavailable => Err(ChatNotStarted {
                failed: true,
                claim: Claim::Unavailable,
            }),
        }
    }

    /// The refusal of a `chat.*` method while chat is starting.
    ///
    /// # Errors
    ///
    /// `chat_starting`, retryable.
    pub fn gate(&self, method: &str) -> Result<(), ServiceError> {
        if method.starts_with("chat.") && self.is_starting() {
            return Err(ServiceError::retryable(
                "chat_starting",
                "Chat is starting; retry shortly",
            ));
        }
        Ok(())
    }

    /// [`ChatStart::gate`] for a chat service whose errors are text: `chat_starting: <sentence>`.
    ///
    /// # Errors
    ///
    /// While chat is starting.
    pub fn ready(&self) -> Result<(), String> {
        self.gate("chat.")
            .map_err(|refused| format!("{}: {}", refused.code, refused.message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_starting_chat_refuses_with_its_code_in_the_text() {
        let chat = ChatStart::new();
        assert_eq!(chat.ready(), Ok(()));
        let starting = chat.begin(Claim::Owned);
        assert_eq!(
            chat.ready(),
            Err("chat_starting: Chat is starting; retry shortly".to_string())
        );
        drop(starting);
        assert_eq!(chat.ready(), Ok(()));
    }
}
