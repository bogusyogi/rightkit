//! The read-only model commands an app with local speech models exposes (`version`,
//! `list_models`, `model_status`), and the background host that serves them. The app supplies its
//! name, version, backend ids and how to read its selection and a model's status. Nothing here
//! grants access: callers are checked by the service's allowlist.

use std::sync::{Arc, Mutex};

use rightkit_daemon::{CallContext, Hosted, ServiceError, Suite};
use serde_json::{json, Value};

use crate::{serve_commands, AppProfile};

/// The command names [`ModelCommands::answer`] handles.
pub const MODEL_COMMAND_NAMES: [&str; 3] = ["version", "list_models", "model_status"];

#[derive(Clone, Copy)]
pub struct ModelCommands {
    pub app: &'static str,
    pub version: &'static str,
    /// The backends `model_status` accepts, in `list_models` order.
    pub backends: &'static [&'static str],
    pub current_backend: fn() -> String,
    /// One backend's status; an error is reported as `internal`.
    pub status: fn(&str) -> Result<Value, String>,
}

impl ModelCommands {
    /// `args` is empty, a backend name, a JSON string, or `{"backend": name}`.
    fn requested_backend(&self, args: &str) -> Result<String, ServiceError> {
        let text = args.trim();
        if text.is_empty() {
            return Ok((self.current_backend)());
        }
        let name = match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(fields)) => match fields.get("backend").and_then(Value::as_str) {
                Some(name) => name.to_string(),
                None => return Ok((self.current_backend)()),
            },
            Ok(Value::String(name)) => name,
            _ => text.to_string(),
        };
        if self.backends.contains(&name.as_str()) {
            Ok(name)
        } else {
            Err(ServiceError::new(
                "invalid_input",
                format!("unknown backend `{name}`; one of {:?}", self.backends),
            ))
        }
    }

    fn status_of(&self, backend: &str) -> Result<Value, ServiceError> {
        (self.status)(backend).map_err(|error| ServiceError::new("internal", error))
    }

    pub fn answer(&self, name: &str, args: &str) -> Result<Value, ServiceError> {
        match name {
            "version" => Ok(json!({"app": self.app, "version": self.version})),
            "list_models" => {
                let models = self
                    .backends
                    .iter()
                    .map(|backend| self.status_of(backend))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(json!({"current": (self.current_backend)(), "models": models}))
            }
            "model_status" => self.status_of(&self.requested_backend(args)?),
            other => Err(ServiceError::new(
                "not_allowed",
                format!("command `{other}` is not exposed for {}", self.app),
            )),
        }
    }
}

/// Holds the hosted command service for as long as the app keeps it.
#[derive(Clone, Default)]
pub struct CommandHostSlot {
    hosted: Arc<Mutex<Option<Hosted>>>,
    owner_session: bool,
}

impl CommandHostSlot {
    /// The slot of this process. A session its owner drives (`owner_session`) must not answer for
    /// the installed app, so its slot serves nothing.
    pub fn for_session(owner_session: bool) -> Self {
        Self {
            owner_session,
            ..Self::default()
        }
    }

    /// [`serve_commands`] on a new thread, keeping the host in this slot. A failure goes to
    /// `on_error`. Nothing is served from the slot of an owner session.
    pub fn serve_in_background<F>(
        &self,
        profile: AppProfile,
        role: &'static str,
        rank: u8,
        version: &'static str,
        handler: F,
        on_error: fn(&str),
    ) where
        F: Fn(&CallContext, &str, &str) -> Result<Value, ServiceError> + Send + Sync + 'static,
    {
        if self.owner_session {
            return;
        }
        let slot = self.hosted.clone();
        std::thread::spawn(move || {
            let started = Suite::resolve()
                .map_err(|e| e.to_string())
                .and_then(|suite| {
                    let config = profile.service_config(role, rank, version);
                    serve_commands(&suite, &profile, config, handler).map_err(|e| e.to_string())
                });
            match started {
                Ok(hosted) => *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(hosted),
                Err(error) => on_error(&error),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMANDS: ModelCommands = ModelCommands {
        app: "test",
        version: "1.0.0",
        backends: &["one", "two"],
        current_backend: || "two".to_string(),
        status: |backend| Ok(json!({ "backend": backend })),
    };

    #[test]
    fn backend_arguments_and_refusals() {
        for (args, expected) in [
            ("", "two"),
            ("one", "one"),
            ("\"one\"", "one"),
            ("{\"backend\":\"one\"}", "one"),
            ("{}", "two"),
        ] {
            let status = COMMANDS.answer("model_status", args).expect("status");
            assert_eq!(status["backend"], expected, "{args}");
        }
        let unknown = COMMANDS
            .answer("model_status", "three")
            .expect_err("refused");
        assert_eq!(unknown.code, "invalid_input");
        let other = COMMANDS.answer("delete", "").expect_err("refused");
        assert_eq!(other.code, "not_allowed");
    }
}
