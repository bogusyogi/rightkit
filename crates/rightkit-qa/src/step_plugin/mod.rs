//! The plugin side of the step protocol that [`crate::plugin`] drives: the serve loop, the spawn
//! requests, the reads of an installed app and the scratch objects a journey makes and removes. The
//! app names itself in a [`Product`] and adds its own kinds through [`Plugin`].

mod link;
mod mcp;
mod objects;
mod objects_mac;
mod objects_win;
mod params;
mod paths;
mod proc;
mod read;
mod screen;
mod sys;

use serde_json::{json, Map, Value};

pub use link::{invalid, Child, Link, FRAME_LIMIT};
pub use mcp::{mcp, mcp_request, McpRequest};
pub use objects::{step as objects_step, KINDS as OBJECT_KINDS};
pub use params::{bool_of, budget, req_str, str_list, str_of, u64_of, Params};
pub use paths::{expand, system32, under, user_home};
pub use proc::{run, run_ok, Ran};
pub use read::{log_fields, os_read, tail_lines};
pub use screen::{step as screen_step, KINDS as SCREEN_KINDS};
pub use sys::{clipboard_text, powershell, restore_clipboard};

const PROTOCOL: u64 = 1;

/// The app under test.
pub struct Product {
    /// Install folder, bundle, data folder, login item and log folder name.
    pub name: &'static str,
    pub vendor: &'static str,
    /// The `root` a step names for the data folder.
    pub data_root: &'static str,
    pub plugin: &'static str,
    pub version: &'static str,
    /// Own processes start with this on Windows; own windows are owned by a name starting with `name`.
    pub process: &'static str,
    /// Marks everything a journey makes, so cleanup never touches anything else.
    pub qa: &'static str,
    pub bundle_prefix: &'static str,
    pub helper_label: &'static str,
    /// Window class of the always-on-screen surface `screen_read` reports.
    pub window_class: &'static str,
    /// Event log in the data folder.
    pub event_log: &'static str,
}

/// The app's own step kinds on top of the shared ones.
pub trait Plugin {
    fn kinds(&self) -> &[&str];
    fn step(&mut self, link: &mut Link, kind: &str, p: &Params) -> Result<Value, String>;
    fn teardown(&mut self, link: &mut Link) -> Result<Value, String>;
}

fn object(message: &Map<String, Value>, key: &str) -> Map<String, Value> {
    message
        .get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn reply(link: &mut Link, id: &Value, outcome: Result<Value, String>) -> std::io::Result<()> {
    let frame = match outcome {
        Ok(value) => json!({
            "type": "result",
            "id": id,
            "value": value,
            "set_vars": {},
            "hold": {},
        }),
        Err(message) => json!({"type": "error", "id": id, "message": message}),
    };
    link.write_frame(&frame)
}

pub fn serve(link: &mut Link, product: &Product, plugin: &mut dyn Plugin) -> std::io::Result<()> {
    let Some(hello) = link.read_frame()? else {
        return Ok(());
    };
    if hello.get("type").and_then(Value::as_str) != Some("hello")
        || hello.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL)
    {
        return Err(invalid("expected a protocol 1 hello first"));
    }
    link.write_frame(&json!({
        "type": "hello",
        "protocol": PROTOCOL,
        "name": product.plugin,
        "version": product.version,
        "kinds": plugin.kinds(),
    }))?;
    loop {
        let Some(message) = link.read_frame()? else {
            return Ok(());
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        match message.get("type").and_then(Value::as_str).unwrap_or("") {
            "shutdown" => {
                reply(link, &id, Ok(Value::Null))?;
                return Ok(());
            }
            "setup" => reply(link, &id, Ok(Value::Null))?,
            "teardown" => {
                let outcome = plugin.teardown(link);
                reply(link, &id, outcome)?;
            }
            "step" => {
                let kind = message.get("kind").and_then(Value::as_str).unwrap_or("");
                let outcome = plugin.step(link, kind, &object(&message, "params"));
                reply(link, &id, outcome)?;
            }
            other => reply(link, &id, Err(format!("unknown request type `{other}`")))?,
        }
    }
}
