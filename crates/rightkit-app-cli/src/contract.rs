//! The versioned command contract a command-line program publishes, and its `contract` verb.

use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::engine::{self, Failure};
use crate::out;

/// One command of the contract.
pub struct Command {
    pub name: &'static str,
    pub usage: &'static str,
    pub effect: &'static str,
    pub engine: bool,
    pub json: &'static str,
    pub exits: &'static [u8],
}

/// What the app publishes.
pub struct Contract<'a> {
    pub name: &'a str,
    pub version: u32,
    /// The document's key for the program's own version.
    pub program_version_key: &'a str,
    pub program_version: &'a str,
    pub platforms: &'a [&'a str],
    /// Exit code and its meaning.
    pub exit_codes: &'a [(&'a str, &'a str)],
    /// Convention name and its text.
    pub conventions: &'a [(&'a str, &'a str)],
    pub commands: &'a [Command],
}

/// One tool the app offers.
pub struct ToolRow {
    pub name: Value,
    pub effect: Value,
    pub ask: Value,
}

fn texts(pairs: &[(&str, &str)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(key, text)| ((*key).to_string(), Value::from(*text)))
            .collect::<Map<_, _>>(),
    )
}

pub fn document(contract: &Contract<'_>) -> Value {
    let commands: Vec<Value> = contract
        .commands
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "usage": c.usage,
                "effect": c.effect,
                "engine": c.engine,
                "json": c.json,
                "exit_codes": c.exits,
            })
        })
        .collect();
    let mut value = json!({
        "contract": contract.name,
        "contract_version": contract.version,
    });
    value[contract.program_version_key] = json!(contract.program_version);
    value["platforms"] = json!(contract.platforms);
    value["exit_codes"] = texts(contract.exit_codes);
    value["conventions"] = texts(contract.conventions);
    value["commands"] = Value::Array(commands);
    value
}

fn tool_rows(tools: Vec<ToolRow>) -> Value {
    let rows: Vec<Value> = tools
        .into_iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "effect": tool.effect,
                "ask": tool.ask,
            })
        })
        .collect();
    Value::Array(rows)
}

/// What the app supplies to the `contract` verb.
pub struct ContractCli<'a> {
    pub contract: &'a Contract<'a>,
    pub help: &'a str,
    pub tools: &'a dyn Fn() -> Vec<ToolRow>,
    /// Calls the app's resident engine within the given time.
    pub engine: &'a dyn Fn(&str, Value, Duration) -> Result<Value, Failure>,
    /// The name a failed write to stdout is reported under.
    pub label: &'a str,
}

pub fn run(app: &ContractCli<'_>, arguments: Vec<String>, machine: bool) -> Result<(), String> {
    let include_engine = match arguments.as_slice() {
        [] => false,
        [option] if option == "--engine" => true,
        [option, ..] if ["--help", "-h", "help"].contains(&option.as_str()) => {
            out::write(app.label, format_args!("{}", app.help), true);
            return Ok(());
        }
        _ => return Err("contract accepts only --engine and --json".to_string()),
    };
    let mut value = document(app.contract);
    if include_engine {
        let reply =
            (app.engine)("doctor", json!({}), Duration::from_secs(2)).map_err(|failure| {
                match failure {
                    Failure::Unreachable(message) | Failure::Unknown(message) => message,
                    Failure::Refused { code, message } => format!("{code}: {message}"),
                }
            })?;
        let methods: Vec<String> = serde_json::from_value(reply["methods"].clone())
            .map_err(|_| "The resident engine did not return a method list.".to_string())?;
        let method_table = (app.engine)("contract.methods", json!({}), Duration::from_secs(2))
            .unwrap_or(Value::Null);
        value["engine"] = json!({
            "contract_version": reply["contract_version"],
            "ready": reply["ready"],
            "methods": methods,
            "method_table": method_table,
        });
    }
    value["tools"] = tool_rows((app.tools)());
    engine::print_answer(app.label, machine, &value);
    Ok(())
}
