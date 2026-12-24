//! Routing for the agent tools a host adds through [`crate::HostTools`]: memory, Google and the
//! page read.

use std::path::PathBuf;

use serde_json::Value;

use crate::settings::Settings;
use crate::{Call, Result, google, google_write, memory, web_read};

/// The values these tools take from the host.
pub struct AgentHost {
    /// The sealed Google sign-in; `None` in a build or on a computer without Google support.
    pub google_home: fn() -> Option<google::Home>,
    /// The send log; `None` when the state folder cannot be resolved.
    pub send_log: fn() -> Option<PathBuf>,
    pub web_user_agent: &'static str,
}

/// Runs `call` when it names one of these tools; `None` for any other.
pub fn run(
    host: &AgentHost,
    settings: &Settings,
    call: &Call,
    args: &Value,
) -> Option<Result<Value>> {
    Some(match call.tool.as_str() {
        "memory.push" => memory::push_call(settings, call, args),
        "memory.search" => memory::search_call(settings, call, args),
        "google.mail_list" | "google.mail_read" | "google.calendar_list" => {
            google::run_for_agent(settings, call, (host.google_home)().as_ref(), args)
        }
        "browser.read" => web_read::read_for_agent(settings, call, host.web_user_agent, args),
        "google.mail_draft"
        | "google.mail_label"
        | "google.mail_archive"
        | "google.mail_send"
        | "google.calendar_add" => {
            let home = (host.google_home)();
            let log = (host.send_log)();
            let writes = home.as_ref().map(|home| google_write::WriteHost {
                home,
                send_log: log.as_deref(),
            });
            google_write::run_for_agent(settings, call, writes, args)
        }
        _ => return None,
    })
}
