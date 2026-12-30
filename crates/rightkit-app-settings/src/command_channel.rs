//! The commands a settings owner runs and who may change what. Three sources reach it: command
//! files (any program of the same user), the owner's own window (queued in process, already
//! checked by the owner) and the resident engine's queue. Only the owner's sources run owner
//! commands or change a protected key; a change the engine marks as loosening waits for the
//! owner's yes. The command names, the key lists and the effects are the host's.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::{json, Value};

use crate::{
    command_stamp_is_fresh, is_command_stamp, needs_confirmation, parse_hub_command, CommandArg,
    CommandFolder, CommandLimits, HubCommand, PendingCommand, Persisted, StatePublisher,
};

/// How a command ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    Rejected(&'static str),
    Settings(Persisted),
}

impl Outcome {
    pub fn to_json(&self) -> Value {
        match self {
            Outcome::Applied => json!({"status": "applied"}),
            Outcome::Settings(Persisted::Unchanged) => json!({"status": "unchanged"}),
            Outcome::Rejected(reason) => json!({"status": "rejected", "reason": reason}),
            Outcome::Settings(Persisted::Saved) => json!({"status": "committed"}),
            Outcome::Settings(Persisted::NotWritable) => {
                json!({"status": "not_saved", "reason": "not_writable"})
            }
            Outcome::Settings(Persisted::Failed(reason)) => {
                json!({"status": "not_saved", "reason": reason})
            }
        }
    }
}

/// What only the owner may do, and what any other source may set.
#[derive(Clone, Copy, Debug)]
pub struct CommandPolicy {
    pub owner_commands: &'static [&'static str],
    pub protected_keys: &'static [&'static str],
    /// A key under one of these is protected too.
    pub protected_prefixes: &'static [&'static str],
    pub settable_keys: &'static [&'static str],
    pub settable_prefixes: &'static [&'static str],
}

impl CommandPolicy {
    pub fn is_protected(&self, key: &str) -> bool {
        self.protected_keys.contains(&key)
            || self.protected_prefixes.iter().any(|p| key.starts_with(p))
    }

    pub fn is_owner_command(&self, name: &str) -> bool {
        self.owner_commands.contains(&name)
    }

    fn is_settable(&self, key: &str) -> bool {
        self.settable_keys.contains(&key)
            || self.settable_prefixes.iter().any(|p| key.starts_with(p))
    }

    /// The reason `command` is refused from its source; `None` when it may run.
    pub fn refusal(&self, command: &HubCommand, owner: bool) -> Option<&'static str> {
        if owner {
            return None;
        }
        if command.name == "set"
            && command
                .key
                .as_deref()
                .is_some_and(|key| self.is_protected(key) || !self.is_settable(key))
        {
            return Some("protected_setting");
        }
        self.is_owner_command(&command.name)
            .then_some("owner_channel_required")
    }
}

/// Where [`CommandChannel::serve`] publishes the state, and whether anyone is looking at it.
pub struct StateFile<'a> {
    pub path: &'a Path,
    pub publisher: StatePublisher,
    pub visible: fn() -> bool,
}

/// The host's effects. Each is asked only after the channel's checks.
pub trait CommandHost {
    /// The command inside a command file that came from the owner; `None` refuses the file.
    fn owner_text(&self, bytes: &[u8]) -> Option<String>;
    /// A command the host runs from its text rather than through [`CommandHost::apply`], from a
    /// source that is not the owner; `None` leaves it to the normal path.
    fn text_command(&self, command: &HubCommand, text: &str) -> Option<Outcome>;
    /// The same for an owner command from the owner.
    fn owner_text_command(&self, command: &HubCommand, text: &str) -> Option<Outcome>;
    /// Runs a command that passed the policy.
    fn apply(&self, command: &HubCommand) -> Outcome;
    fn engine_running(&self) -> bool;
    /// The engine's waiting commands, `{"commands":[{"id", "command", "guard"}]}`.
    fn engine_take(&self) -> Option<Value>;
    /// Sends `{"id", "result"}` back to the engine; the error is a reason code.
    fn engine_done(&self, params: Value) -> Result<(), String>;
    /// The published state, whose `settings` object holds the current values.
    fn state_json(&self) -> String;
    /// The question the owner is asked before a loosening change.
    fn question(&self, label: &str, current: &Value, wanted: &Value) -> String;
}

/// A failure that does not stop the channel, for the host's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelFault {
    ResultRemove,
    RequestRemove,
    ConfirmThread,
    EngineAnswer,
}

struct Confirmed {
    id: u64,
    text: String,
    refusal: Option<&'static str>,
}

/// The waiting work of one channel.
pub struct CommandQueues {
    owner: Mutex<Vec<HubCommand>>,
    stamped: Mutex<Vec<(String, String)>>,
    own: Mutex<Vec<HubCommand>>,
    confirmed: Mutex<Vec<Confirmed>>,
}

impl CommandQueues {
    pub const fn new() -> Self {
        Self {
            owner: Mutex::new(Vec::new()),
            stamped: Mutex::new(Vec::new()),
            own: Mutex::new(Vec::new()),
            confirmed: Mutex::new(Vec::new()),
        }
    }
}

impl Default for CommandQueues {
    fn default() -> Self {
        Self::new()
    }
}

fn push<T>(queue: &Mutex<Vec<T>>, item: T) {
    queue
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(item);
}

fn take<T>(queue: &Mutex<Vec<T>>) -> Vec<T> {
    std::mem::take(&mut *queue.lock().unwrap_or_else(PoisonError::into_inner))
}

fn set_command(key: &str, value: CommandArg) -> HubCommand {
    HubCommand {
        name: "set".to_string(),
        key: Some(key.to_string()),
        provider: None,
        value,
    }
}

/// One owner's command channel. Keep it in a `static`.
pub struct CommandChannel {
    pub policy: CommandPolicy,
    pub limits: CommandLimits,
    /// Most command files taken in one pass.
    pub max_pending: usize,
    pub result_kept: Duration,
    /// A queued key under this prefix is a stamped owner command: `<prefix><stamp>`.
    pub stamped_prefix: &'static str,
    /// How old a stamped owner command may be.
    pub fresh_within: Duration,
    pub confirm_thread: &'static str,
    /// Asks the owner; runs on its own thread. The error is the refusal reason.
    pub confirm: fn(&str) -> Result<(), &'static str>,
    pub wake: fn(),
    pub fault: fn(ChannelFault, &str),
    pub queues: CommandQueues,
}

impl CommandChannel {
    /// Queues a change the host itself asks for. It is checked like any other source's.
    pub fn queue_own_change(&self, key: &str, value: CommandArg) {
        push(&self.queues.own, set_command(key, value));
        (self.wake)();
    }

    /// Queues what the owner's window asked for: a stamped command, or a protected key. Any
    /// other key is dropped.
    pub fn queue_owner_change(&self, key: &str, value: CommandArg) {
        if let Some(stamp) = key.strip_prefix(self.stamped_prefix) {
            if let CommandArg::Text(text) = value {
                push(&self.queues.stamped, (stamp.to_string(), text));
                (self.wake)();
            }
            return;
        }
        if !self.policy.is_protected(key) {
            return;
        }
        push(&self.queues.owner, set_command(key, value));
        (self.wake)();
    }

    /// Runs everything waiting from all three sources; says whether there was anything.
    pub fn drain(&'static self, dir: &Path, host: &impl CommandHost) -> bool {
        let from_files = self.drain_files(dir, host);
        let from_owner = self.drain_owner(dir, host);
        let from_engine = self.drain_engine(host);
        from_files || from_owner || from_engine
    }

    /// Runs the channel for the life of the process: drains the command folder and the queues,
    /// publishes [`CommandHost::state_json`] when it is due (always after a command), hands the
    /// outcome of the write to `after`, then waits.
    pub fn serve(
        &'static self,
        commands: &Path,
        host: &impl CommandHost,
        mut state: StateFile<'_>,
        mut after: impl FnMut(rightkit_fs::Result<bool>),
        mut wait: impl FnMut(),
    ) -> ! {
        loop {
            let applied = self.drain(commands, host);
            let visible = state.visible;
            after(
                state
                    .publisher
                    .publish(state.path, host.state_json(), applied, visible),
            );
            wait();
        }
    }

    fn write_result(&self, folder: &CommandFolder, stem: &str, outcome: &Outcome) -> bool {
        folder.answer(stem, &outcome.to_json(), self.result_kept, |error| {
            (self.fault)(ChannelFault::ResultRemove, &error.to_string());
        })
    }

    fn gated(&self, command: &HubCommand, owner: bool, host: &impl CommandHost) -> Outcome {
        match self.policy.refusal(command, owner) {
            Some(reason) => Outcome::Rejected(reason),
            None => host.apply(command),
        }
    }

    fn parse(&self, text: &str) -> Option<HubCommand> {
        parse_hub_command(text.as_bytes(), &self.limits)
    }

    fn run_command(&self, text: &str, host: &impl CommandHost) -> Outcome {
        match self.parse(text) {
            None => Outcome::Rejected("not_a_command"),
            Some(command) if self.policy.is_owner_command(&command.name) => {
                Outcome::Rejected("owner_channel_required")
            }
            Some(command) => match self.policy.refusal(&command, false) {
                Some(reason) => Outcome::Rejected(reason),
                None => host
                    .text_command(&command, text)
                    .unwrap_or_else(|| host.apply(&command)),
            },
        }
    }

    /// A command file's bytes; `None` for one that cannot be read or is far above what a command may be, its owner
    /// wrapping included.
    fn read_command(&self, file: &Path) -> Option<Vec<u8>> {
        let cap = self.limits.max_bytes.saturating_mul(4).max(64 * 1024);
        let mut bytes = Vec::new();
        fs::File::open(file)
            .ok()?
            .take(cap as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() <= cap).then_some(bytes)
    }

    fn run_owner_command(&self, text: &str, host: &impl CommandHost) -> Option<Outcome> {
        let command = self
            .parse(text)
            .filter(|command| self.policy.is_owner_command(&command.name))?;
        Some(match self.policy.refusal(&command, true) {
            Some(reason) => Outcome::Rejected(reason),
            None => host
                .owner_text_command(&command, text)
                .unwrap_or_else(|| host.apply(&command)),
        })
    }

    fn drain_files(&self, dir: &Path, host: &impl CommandHost) -> bool {
        let folder = CommandFolder::new(dir);
        let pending = folder.pending(self.max_pending);
        let handled = !pending.is_empty();
        for PendingCommand { path: file, stem } in pending {
            let bytes = self.read_command(&file);
            // Taken before it runs: a result that cannot be written must not make the command run again.
            if let Err(error) = fs::remove_file(&file) {
                (self.fault)(ChannelFault::RequestRemove, &error.to_string());
                continue;
            }
            let outcome = match bytes {
                None => Outcome::Rejected("unreadable"),
                Some(bytes) => match host.owner_text(&bytes) {
                    Some(text) => self
                        .run_owner_command(&text, host)
                        .unwrap_or_else(|| self.run_command(&text, host)),
                    None => Outcome::Rejected("owner_channel_required"),
                },
            };
            self.write_result(&folder, &stem, &outcome);
        }
        handled
    }

    fn drain_owner(&self, dir: &Path, host: &impl CommandHost) -> bool {
        let commands = take(&self.queues.owner);
        let stamped = take(&self.queues.stamped);
        let own = take(&self.queues.own);
        let handled = !commands.is_empty() || !stamped.is_empty() || !own.is_empty();
        for command in commands {
            self.gated(&command, true, host);
        }
        for command in own {
            self.gated(&command, false, host);
        }
        for (stamp, text) in stamped {
            if !is_command_stamp(&stamp) {
                continue;
            }
            let outcome = command_stamp_is_fresh(&stamp, self.fresh_within)
                .then(|| self.run_owner_command(&text, host))
                .flatten()
                .unwrap_or(Outcome::Rejected("expired_or_invalid"));
            // The sender of a stamped command waits for a bounded time; there is no one to tell.
            self.write_result(&CommandFolder::new(dir), &stamp, &outcome);
        }
        handled
    }

    fn drain_engine(&'static self, host: &impl CommandHost) -> bool {
        let confirmed = take(&self.queues.confirmed);
        let mut handled = !confirmed.is_empty();
        for Confirmed { id, text, refusal } in confirmed {
            let outcome = refusal.map_or_else(|| self.run_command(&text, host), Outcome::Rejected);
            self.answer_engine(id, &outcome, host);
        }
        if !host.engine_running() {
            return handled;
        }
        let Some(reply) = host.engine_take() else {
            return handled;
        };
        for entry in reply["commands"].as_array().into_iter().flatten() {
            let Some(id) = entry["id"].as_u64() else {
                continue;
            };
            handled = true;
            let text = entry["command"].to_string();
            match loosened(&entry["command"], &entry["guard"], host) {
                Some(question) => self.confirm_then_queue(id, text, question, host),
                None => self.answer_engine(id, &self.run_command(&text, host), host),
            }
        }
        handled
    }

    fn answer_engine(&self, id: u64, outcome: &Outcome, host: &impl CommandHost) {
        let params = json!({ "id": id, "result": outcome.to_json() });
        if let Err(reason) = host.engine_done(params) {
            (self.fault)(ChannelFault::EngineAnswer, &reason);
        }
    }

    fn confirm_then_queue(
        &'static self,
        id: u64,
        text: String,
        question: String,
        host: &impl CommandHost,
    ) {
        let spawned = std::thread::Builder::new()
            .name(self.confirm_thread.into())
            .spawn(move || {
                let refusal = (self.confirm)(&question).err();
                push(&self.queues.confirmed, Confirmed { id, text, refusal });
                (self.wake)();
            });
        if let Err(error) = spawned {
            (self.fault)(ChannelFault::ConfirmThread, &error.to_string());
            self.answer_engine(id, &Outcome::Rejected("owner_check_unavailable"), host);
        }
    }
}

/// The question to ask when the guard's order says the command loosens its setting.
fn loosened(command: &Value, guard: &Value, host: &impl CommandHost) -> Option<String> {
    let order = guard["order"].as_array()?;
    let key = command["key"].as_str().unwrap_or_default();
    let wanted = &command["value"];
    let current = serde_json::from_str::<Value>(&host.state_json())
        .map(|state| state["settings"][key].clone())
        .unwrap_or_default();
    needs_confirmation(wanted, &current, order)
        .then(|| host.question(guard["label"].as_str().unwrap_or(key), &current, wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLICY: CommandPolicy = CommandPolicy {
        owner_commands: &["quit"],
        protected_keys: &["secret"],
        protected_prefixes: &["pay"],
        settable_keys: &["colour", "secret"],
        settable_prefixes: &["hotkey."],
    };

    fn set(key: &str) -> HubCommand {
        set_command(key, CommandArg::Null)
    }

    #[test]
    fn only_the_owner_changes_what_is_protected_or_unlisted() {
        for key in ["secret", "payCap", "other"] {
            assert_eq!(
                POLICY.refusal(&set(key), false),
                Some("protected_setting"),
                "{key}"
            );
            assert_eq!(POLICY.refusal(&set(key), true), None, "{key}");
        }
        assert_eq!(POLICY.refusal(&set("colour"), false), None);
        assert_eq!(POLICY.refusal(&set("hotkey.left"), false), None);
        let quit = HubCommand {
            name: "quit".into(),
            key: None,
            provider: None,
            value: CommandArg::Null,
        };
        assert_eq!(POLICY.refusal(&quit, false), Some("owner_channel_required"));
        assert_eq!(POLICY.refusal(&quit, true), None);
    }

    /// Counts what it is asked to run; a command file is taken as written.
    #[derive(Default)]
    struct Counting(std::cell::Cell<u32>, bool);

    impl CommandHost for Counting {
        fn owner_text(&self, bytes: &[u8]) -> Option<String> {
            String::from_utf8(bytes.to_vec()).ok().filter(|_| !self.1)
        }
        fn text_command(&self, _: &HubCommand, _: &str) -> Option<Outcome> {
            None
        }
        fn owner_text_command(&self, _: &HubCommand, _: &str) -> Option<Outcome> {
            None
        }
        fn apply(&self, _: &HubCommand) -> Outcome {
            self.0.set(self.0.get() + 1);
            Outcome::Rejected("counted")
        }
        fn engine_running(&self) -> bool {
            false
        }
        fn engine_take(&self) -> Option<Value> {
            None
        }
        fn engine_done(&self, _: Value) -> Result<(), String> {
            Ok(())
        }
        fn state_json(&self) -> String {
            String::new()
        }
        fn question(&self, _: &str, _: &Value, _: &Value) -> String {
            String::new()
        }
    }

    fn channel() -> CommandChannel {
        CommandChannel {
            policy: POLICY,
            limits: CommandLimits {
                max_bytes: 1024,
                max_elements: 8,
                max_depth: 4,
                max_list_items: 8,
                max_item_bytes: 64,
            },
            max_pending: 4,
            result_kept: Duration::from_secs(60),
            stamped_prefix: "stamp.",
            fresh_within: Duration::from_secs(60),
            confirm_thread: "confirm",
            confirm: |_| Ok(()),
            wake: || {},
            fault: |_, _| {},
            queues: CommandQueues::new(),
        }
    }

    #[test]
    fn a_command_runs_once_when_its_result_cannot_be_written() {
        let folder = tempfile::tempdir().expect("folder");
        let channel = channel();
        // A file where the results folder should be.
        std::fs::write(folder.path().join("results"), "").expect("block");
        std::fs::write(
            folder.path().join("1.json"),
            r#"{"command":"set","key":"colour","value":"red"}"#,
        )
        .expect("command");
        let host = Counting::default();
        channel.drain_files(folder.path(), &host);
        channel.drain_files(folder.path(), &host);
        assert_eq!(host.0.get(), 1);
    }

    #[test]
    fn a_file_the_owner_did_not_sign_is_removed_and_never_run() {
        let folder = tempfile::tempdir().expect("folder");
        let file = folder.path().join("1.json");
        std::fs::write(&file, r#"{"command":"set","key":"colour","value":"red"}"#)
            .expect("command");
        let host = Counting(Default::default(), true);
        channel().drain_files(folder.path(), &host);
        assert_eq!(host.0.get(), 0);
        assert!(!file.exists());
        let result = std::fs::read_to_string(folder.path().join("results/1.json")).expect("result");
        assert!(result.contains("owner_channel_required"), "{result}");
    }

    #[test]
    fn a_command_file_naming_an_unlisted_key_is_refused_and_never_applied() {
        let folder = tempfile::tempdir().expect("folder");
        std::fs::write(
            folder.path().join("1.json"),
            r#"{"command":"set","key":"newGateKey","value":true}"#,
        )
        .expect("command");
        let host = Counting::default();
        channel().drain_files(folder.path(), &host);
        assert_eq!(host.0.get(), 0);
        let result = std::fs::read_to_string(folder.path().join("results/1.json")).expect("result");
        assert!(result.contains("protected_setting"), "{result}");
    }
}
