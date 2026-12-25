//! The Inbox command line: its options as the params of `inbox.*`, and the `inbox` command itself.
//! The app names its command, gives the help, reaches its engine (attaching the chat that asks)
//! and decides which tools may run.

use rightkit_app_cli::args::{
    self, take_long_value as take, whole_number, BadArgument, BadDuration, CliFailure,
};
use rightkit_app_cli::out;
use rightkit_app_cli::text::without_controls as plain;
use serde_json::{json, Value};

/// What the app supplies to the `inbox` command.
pub struct InboxCli<'a> {
    /// The name a failed write to stdout is reported under.
    pub label: &'a str,
    /// The command the person typed.
    pub command: &'a str,
    pub help: &'a str,
    /// One engine call, with the chat the command runs in attached.
    pub call: fn(&str, Value) -> Result<Value, CliFailure>,
    /// Whether the tool of this name may run from a terminal.
    pub admit: fn(&str) -> Result<(), CliFailure>,
}

/// The tool a subcommand is admitted as.
pub fn tool_of(command: &str) -> Option<&'static str> {
    match command {
        "list" => Some("inbox_list"),
        "get" => Some("inbox_get"),
        "dismiss" => Some("inbox_dismiss"),
        "snooze" => Some("inbox_snooze"),
        "act" => Some("inbox_act"),
        _ => None,
    }
}

pub fn run(cli: &InboxCli<'_>, arguments: Vec<String>, machine: bool) -> Result<(), CliFailure> {
    let Some(command) = arguments.first().map(String::as_str) else {
        cli.line(cli.help);
        return Ok(());
    };
    if matches!(command, "help" | "--help" | "-h") {
        cli.line(cli.help);
        return Ok(());
    }
    let rest = &arguments[1..];
    if let Some(name) = tool_of(command) {
        (cli.admit)(name)?;
    }
    match command {
        "list" => cli.list(rest, machine),
        "get" => cli.by_id("inbox.get", rest, "get"),
        "dismiss" => cli.by_id("inbox.dismiss", rest, "dismiss"),
        "snooze" => {
            let params = snooze_params(rest).map_err(|e| cli.bad("snooze", e))?;
            cli.answer("inbox.snooze", params)
        }
        "act" => {
            let params = act_params(rest).map_err(|e| cli.bad("act", e))?;
            cli.answer("inbox.act", params)
        }
        other => Err(format!(
            "unknown inbox command: {other} ({} inbox --help)",
            cli.command
        )
        .into()),
    }
}

impl InboxCli<'_> {
    fn line(&self, text: &str) {
        out::write(self.label, format_args!("{text}"), true);
    }

    fn ask(&self, method: &str, params: Value) -> Result<Value, CliFailure> {
        (self.call)(method, params)
    }

    fn answer(&self, method: &str, params: Value) -> Result<(), CliFailure> {
        let answer = self.ask(method, params)?;
        self.line(&answer.to_string());
        Ok(())
    }

    fn bad(&self, command: &str, bad: BadArgs) -> CliFailure {
        let help = format!("{} inbox --help", self.command);
        match bad {
            BadArgs::Argument(bad) => args::bad_argument(bad, command, &help),
            BadArgs::Duration(BadDuration::Unit) => {
                format!("--for takes seconds or a number with s, m, h or d ({help})").into()
            }
            BadArgs::Duration(BadDuration::Number) => {
                format!("--for takes a whole number ({help})").into()
            }
            BadArgs::Duration(BadDuration::TooLarge) => "--for is too large".into(),
            BadArgs::OneId => format!("{command} takes one <id> ({help})").into(),
            BadArgs::ForOrUntil => {
                format!("snooze needs exactly one of --for and --until ({help})").into()
            }
        }
    }

    fn by_id(&self, method: &str, arguments: &[String], command: &str) -> Result<(), CliFailure> {
        let params = id_params(arguments).map_err(|e| self.bad(command, e))?;
        self.answer(method, params)
    }

    fn list(&self, arguments: &[String], machine: bool) -> Result<(), CliFailure> {
        let params = list_params(arguments).map_err(|e| self.bad("list", e))?;
        let answer = self.ask("inbox.list", params)?;
        if machine {
            self.line(&answer.to_string());
            return Ok(());
        }
        let items = answer["items"].as_array().cloned().unwrap_or_default();
        if items.is_empty() {
            self.line("The inbox is empty.");
            return Ok(());
        }
        for item in &items {
            let text = |key: &str| plain(item[key].as_str().unwrap_or(""));
            let urgent = if item["urgent"] == true {
                " urgent"
            } else {
                ""
            };
            self.line(&format!(
                "{}  {}{}  {}",
                text("id"),
                text("state"),
                urgent,
                text("finding")
            ));
            for action in item["actions"].as_array().into_iter().flatten() {
                let done = if action["done"] == true {
                    " (done)"
                } else {
                    ""
                };
                self.line(&format!(
                    "    action {}: {}{}",
                    plain(action["id"].as_str().unwrap_or("")),
                    plain(action["label"].as_str().unwrap_or("")),
                    done
                ));
            }
        }
        if answer["truncated"] == true {
            self.line("(more items: raise --limit)");
        }
        Ok(())
    }
}

/// Why the arguments were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadArgs {
    Argument(BadArgument),
    /// The `--for` length.
    Duration(BadDuration),
    /// Not exactly one item id.
    OneId,
    /// Not exactly one of `--for` and `--until`.
    ForOrUntil,
}

impl From<BadArgument> for BadArgs {
    fn from(bad: BadArgument) -> Self {
        Self::Argument(bad)
    }
}

fn one_id(arguments: &[String]) -> Result<String, BadArgs> {
    args::sole(arguments, "--").ok_or(BadArgs::OneId)
}

/// `list [--state S] [--limit N]`.
pub fn list_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let state = take(&mut arguments, "--state")?;
    let limit = take(&mut arguments, "--limit")?;
    args::none_left(&arguments)?;
    let mut params = json!({});
    if let Some(state) = state {
        params["state"] = json!(state);
    }
    if let Some(limit) = limit {
        params["limit"] = json!(whole_number("--limit", &limit)?);
    }
    Ok(params)
}

/// `get <id>` and `dismiss <id>`.
pub fn id_params(arguments: &[String]) -> Result<Value, BadArgs> {
    Ok(json!({ "id": one_id(arguments)? }))
}

/// `snooze <id> --for <length> | --until <unix-seconds>`.
pub fn snooze_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let length = take(&mut arguments, "--for")?;
    let until = take(&mut arguments, "--until")?;
    let id = one_id(&arguments)?;
    let mut params = json!({ "id": id });
    match (length, until) {
        (Some(length), None) => {
            params["forSeconds"] = json!(args::duration_secs(&length).map_err(BadArgs::Duration)?);
        }
        (None, Some(until)) => params["until"] = json!(whole_number("--until", &until)?),
        _ => return Err(BadArgs::ForOrUntil),
    }
    Ok(params)
}

/// `act <id> [--action A] [--retry N]`.
pub fn act_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let action = take(&mut arguments, "--action")?;
    let retry = take(&mut arguments, "--retry")?;
    let id = one_id(&arguments)?;
    let mut params = json!({ "id": id });
    if let Some(action) = action {
        params["action"] = json!(action);
    }
    if let Some(retry) = retry {
        params["retry"] = json!(whole_number("--retry", &retry)?);
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_snooze_takes_exactly_one_of_a_length_and_an_end() {
        assert_eq!(snooze_params(&words("i")), Err(BadArgs::ForOrUntil));
        assert_eq!(
            snooze_params(&words("i --for 1h --until 5")),
            Err(BadArgs::ForOrUntil)
        );
        assert_eq!(
            snooze_params(&words("i --for 1h")),
            Ok(json!({ "id": "i", "forSeconds": 3600 }))
        );
    }
}
