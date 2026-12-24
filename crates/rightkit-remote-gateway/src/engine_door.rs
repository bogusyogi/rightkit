//! The engine's side of the remote tools: a gateway [`Call`] from a method's params, which door
//! runs a method, and the owner methods whose caller must be one of the host's own surfaces.
//! The host names its tools, its caller labels and its sentences, and passes its own `execute`
//! (which installs what it adds to the gateway).
use crate::{Call, Origin, Refusal, Requester, Result, owner_settings, unlock};
use rightkit_engine_host::params::{Failure, Reply, opt};
use serde_json::{Value, json};

/// Tools whose arguments are the named fields of a [`Call`].
const FIELD_TOOLS: [&str; 6] = [
    "files.info",
    "files.read",
    "files.find",
    "files.image",
    "docs.read",
    "chat.read",
];

fn refused(r: Refusal) -> Failure {
    Failure::Coded(r.code, r.message)
}

/// The host's way into the gateway.
#[derive(Clone, Copy)]
pub struct Door<'a> {
    pub execute: fn(&Call) -> Result<Value>,
    pub execute_args: fn(&Call, &Value) -> Result<Value>,
    /// Every method that is a remote tool.
    pub tools: &'a [&'a str],
}

impl Door<'_> {
    /// A read tool: its params become the fields of the call.
    pub fn read(&self, tool: &str, p: &Value, origin: Origin) -> Reply {
        let manifest_tool = match tool {
            "chat.read" => "chat_read",
            other => other,
        };
        let call = Call {
            client: opt::<String>(p, "client")?.unwrap_or_else(|| "engine".to_string()),
            origin,
            tool: manifest_tool.to_string(),
            path: opt(p, "path")?,
            offset: opt(p, "offset")?,
            limit: opt(p, "limit")?,
            query: opt(p, "query")?,
            root: opt(p, "root")?,
            ext: opt::<Vec<String>>(p, "ext")?.unwrap_or_default(),
            chat: opt(p, "chat")?,
            max_pixel: opt(p, "maxPixel")?,
            pages: opt(p, "pages")?,
            max_chars: opt(p, "maxChars")?,
            requester: Requester::default(),
            caller_pid: None,
        };
        (self.execute)(&call).map_err(refused)
    }

    /// A tool with structured arguments, asked for by the chat its params name. No caller pid.
    pub fn tool(&self, tool: &str, p: &Value, origin: Origin) -> Reply {
        self.tool_as(tool, p, origin, Requester::from_params(p), false)
    }

    /// [`Door::tool`] for a given requester. `callerPid` is believed only when `stamped`: the door
    /// that wrote it is the host's own.
    pub fn tool_as(
        &self,
        tool: &str,
        p: &Value,
        origin: Origin,
        requester: Requester,
        stamped: bool,
    ) -> Reply {
        let call = Call {
            client: opt::<String>(p, "client")?.unwrap_or_else(|| "engine".to_string()),
            origin,
            tool: tool.to_string(),
            requester,
            caller_pid: if stamped {
                p["callerPid"].as_u64().and_then(|n| u32::try_from(n).ok())
            } else {
                None
            },
            ..Default::default()
        };
        (self.execute_args)(&call, p).map_err(refused)
    }

    /// The method `method` of a socket request: its requester is the chat its params name and its
    /// caller pid is the socket's.
    pub fn dispatch(&self, method: &str, p: &Value, origin: Origin) -> Reply {
        self.dispatch_as(method, p, origin, Requester::from_params(p), true)
    }

    /// [`Door::dispatch`] for a given requester.
    pub fn dispatch_as(
        &self,
        method: &str,
        p: &Value,
        origin: Origin,
        requester: Requester,
        stamped: bool,
    ) -> Reply {
        if !self.tools.contains(&method) {
            return Err(Failure::Engine(format!("{method} is not a remote tool")));
        }
        if FIELD_TOOLS.contains(&method) {
            self.read(method, p, origin)
        } else {
            self.tool_as(method, p, origin, requester, stamped)
        }
    }
}

/// The owner surfaces that may run a lost-PIN recovery, and the sentence others get.
#[derive(Clone, Copy, Debug)]
pub struct RecoverySurfaces<'a> {
    pub labels: &'a [&'a str],
    pub refused: &'a str,
}

impl RecoverySurfaces<'_> {
    fn allows(&self, label: &str) -> bool {
        self.labels.contains(&label)
    }

    /// `remote.security.recover`.
    pub fn recover(&self, p: &Value, label: &str) -> Reply {
        let pin: Option<String> = opt::<String>(p, "pin")?.filter(|p| !p.is_empty());
        let repair: bool = opt(p, "repair")?.unwrap_or(false);
        let current: Option<String> = opt(p, "currentPin")?;
        let challenge: Option<String> = opt(p, "challenge")?;
        unlock::recover_security(
            repair,
            pin.as_deref(),
            current.as_deref(),
            challenge.as_deref(),
            p.get("sig"),
            self.allows(label),
        )
        .map_err(refused)?;
        Ok(json!({ "recovered": true }))
    }

    /// `remote.security.recover.challenge`.
    pub fn challenge(&self, label: &str) -> Reply {
        if !self.allows(label) {
            return Err(Failure::Coded(
                "unlock_needs_auth",
                self.refused.to_string(),
            ));
        }
        unlock::recovery_challenge().map_err(refused)
    }
}

/// `remote.settings.take`: the queued owner settings changes, for the one surface that applies them.
pub fn take_settings(label: &str, taker: &str, refused_message: &str) -> Reply {
    if label != taker {
        return Err(Failure::Coded(
            "owner_ui_required",
            refused_message.to_string(),
        ));
    }
    let changes: Vec<Value> = owner_settings::take()
        .into_iter()
        .map(|(key, value)| json!({ "key": key, "value": value }))
        .collect();
    Ok(json!({ "changes": changes }))
}
