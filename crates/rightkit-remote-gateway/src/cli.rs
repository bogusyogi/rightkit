//! The `files`, `docs`, chat-read and `act` command words read into gateway calls. The host names
//! its program, runs the calls and owns the help texts; answers print as one JSON object.

use std::borrow::Cow;

use rightkit_app_cli::args::{BadArgument, CliFailure, Options, parse_options, take_flag};
use rightkit_chat_bridge::chat::asking::session_chat;
use serde_json::Value;

use crate::{Call, Refusal};

/// A command's refusal: the message and its code.
pub type Failure = (String, Option<Cow<'static, str>>);

/// The code of a refusal that only a running engine can lift.
pub const ENGINE_UNAVAILABLE: &str = "engine_unavailable";

const CALLER_CHAT: [&str; 3] = [
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_SESSION_ID",
    "CODEX_THREAD_ID",
];

/// Every gateway tool a host's engine answers by name.
pub const REMOTE_TOOL_METHODS: &[&str] = &[
    "files.info",
    "files.read",
    "files.find",
    "files.image",
    "docs.read",
    "chat.read",
    "files.patch",
    "files.manage",
    "term.exec",
    "term.write",
    "term.read",
    "term.stop",
    "procs.list",
    "procs.stop",
    "memory.push",
    "memory.search",
    "screen.observe",
    "screen.act",
    "apps.launch",
    "media.control",
    "login.fill",
    "payment.fill",
    "google.mail_list",
    "google.mail_read",
    "google.calendar_list",
    "browser.start",
    "browser.go",
    "browser.look",
    "browser.do",
    "browser.handoff",
    "browser.stop",
    "browser.read",
    "google.mail_draft",
    "google.mail_label",
    "google.mail_archive",
    "google.mail_send",
    "google.calendar_add",
];

/// The methods with command words of their own, which [`act`] does not run.
const OWN_COMMAND_METHODS: &[&str] = &[
    "files.info",
    "files.read",
    "files.find",
    "files.image",
    "docs.read",
    "chat.read",
];

/// Whether [`act`] runs `tool`.
fn act_runs(tool: &str) -> bool {
    REMOTE_TOOL_METHODS.contains(&tool) && !OWN_COMMAND_METHODS.contains(&tool)
}

/// What the host gives the read commands.
pub struct Cli<'a> {
    /// The command the person typed, as messages name it.
    pub program: &'a str,
    /// The name a failed write to stdout is reported under.
    pub label: &'a str,
    /// Runs one call with its structured arguments.
    pub execute: &'a dyn Fn(&Call, &Value) -> crate::Result<Value>,
    /// What a shut gate says when the settings cannot be read at all.
    pub settings_unreadable: &'a str,
}

/// What a command line prints and exits with for a refused command: 3 when only a running engine
/// can lift the refusal, else 2.
pub fn cli_failure(failure: Failure) -> CliFailure {
    let (message, code) = failure;
    CliFailure {
        exit: if code.as_deref() == Some(ENGINE_UNAVAILABLE) {
            3
        } else {
            2
        },
        body: Some(rightkit_app_cli::out::error_body(&message, code.as_deref())),
    }
}

fn fail(message: impl Into<String>, code: &'static str) -> Failure {
    (message.into(), Some(Cow::Borrowed(code)))
}

fn refused(bad: BadArgument) -> Failure {
    fail(bad.to_string(), "invalid_request")
}

fn parse(args: Vec<String>, takes: &[&str]) -> Result<(Vec<String>, Options), Failure> {
    parse_options(args, takes).map_err(refused)
}

fn number(options: &Options, name: &str) -> Result<Option<u64>, Failure> {
    options.number(name).map_err(refused)
}

/// `files info|read|find|image …`; `args` starts at the subcommand, which must be there.
pub fn files(cli: &Cli<'_>, mut args: Vec<String>) -> Result<(), Failure> {
    let program = cli.program;
    let sub = args.remove(0);
    let mut sha256 = false;
    let mut batch = false;
    args.retain(|a| match a.as_str() {
        "--sha256" if sub == "info" => {
            sha256 = true;
            false
        }
        "--batch" if sub == "read" => {
            batch = true;
            false
        }
        _ => true,
    });
    let (tool, takes): (&str, &[&str]) = match sub.as_str() {
        "info" => ("files.info", &["--client", "--tail"]),
        "read" => (
            "files.read",
            &[
                "--client",
                "--offset",
                "--limit",
                "--start-line",
                "--end-line",
            ],
        ),
        "find" => (
            "files.find",
            &["--client", "--root", "--ext", "--limit", "--mode"],
        ),
        "image" => ("files.image", &["--client", "--max-pixel"]),
        other => {
            return Err(fail(
                format!("unknown files command \"{other}\"; try {program} files --help"),
                "invalid_request",
            ));
        }
    };
    let (positional, options) = parse(args, takes)?;
    let mut extra = serde_json::Map::new();
    if let Some(tail) = number(&options, "--tail")? {
        extra.insert("tail".into(), tail.into());
    }
    if sha256 {
        extra.insert("sha256".into(), Value::Bool(true));
    }
    if let Some(line) = number(&options, "--start-line")? {
        extra.insert("startLine".into(), line.into());
    }
    if let Some(line) = number(&options, "--end-line")? {
        extra.insert("endLine".into(), line.into());
    }
    if let Some(mode) = options.get("--mode") {
        extra.insert("mode".into(), Value::String(mode.to_string()));
    }
    if batch {
        if positional.is_empty() {
            return Err(fail(
                format!("{program} files read --batch needs paths"),
                "invalid_request",
            ));
        }
        extra.insert("paths".into(), positional.into());
        let call = Call {
            client: options.get("--client").unwrap_or("cli").to_string(),
            tool: tool.to_string(),
            limit: number(&options, "--limit")?,
            ..Call::default()
        };
        return run_args(cli, &call, &Value::Object(extra));
    }
    let [target] = positional.as_slice() else {
        return Err(fail(
            if sub == "find" {
                format!("{program} files find needs the text to look for")
            } else {
                "that command needs one path".to_string()
            },
            "invalid_request",
        ));
    };
    let mut call = Call {
        client: options.get("--client").unwrap_or("cli").to_string(),
        tool: tool.to_string(),
        offset: number(&options, "--offset")?,
        limit: number(&options, "--limit")?,
        max_pixel: number(&options, "--max-pixel")?,
        root: options.get("--root").map(str::to_string),
        ext: options
            .get("--ext")
            .map(|list| list.split(',').map(str::to_string).collect())
            .unwrap_or_default(),
        ..Call::default()
    };
    if sub == "find" {
        call.query = Some(target.clone());
    } else {
        call.path = Some(target.clone());
    }
    run_args(cli, &call, &Value::Object(extra))
}

/// `docs read <path> …`; `args` starts at the subcommand, which must be there.
pub fn docs(cli: &Cli<'_>, mut args: Vec<String>) -> Result<(), Failure> {
    let program = cli.program;
    let sub = args.remove(0);
    if sub != "read" {
        return Err(fail(
            format!("unknown docs command \"{sub}\"; try {program} docs --help"),
            "invalid_request",
        ));
    }
    let (positional, options) = parse(args, &["--client", "--pages", "--max-chars"])?;
    let [target] = positional.as_slice() else {
        return Err(fail(
            format!("{program} docs read needs one path"),
            "invalid_request",
        ));
    };
    run(
        cli,
        &Call {
            client: options.get("--client").unwrap_or("cli").to_string(),
            tool: "docs.read".into(),
            path: Some(target.clone()),
            pages: options.get("--pages").map(str::to_string),
            max_chars: number(&options, "--max-chars")?,
            ..Call::default()
        },
    )
}

/// `chat read <chat> …`, `args` starting after `read`.
pub fn chat_read(cli: &Cli<'_>, args: Vec<String>, usage: &str) -> Result<(), Failure> {
    let (positional, options) = parse(args, &["--client", "--limit"])?;
    let [chat] = positional.as_slice() else {
        return Err(fail(usage, "invalid_request"));
    };
    run(
        cli,
        &Call {
            client: options.get("--client").unwrap_or("cli").to_string(),
            tool: "chat_read".into(),
            chat: Some(chat.clone()),
            limit: number(&options, "--limit")?,
            ..Call::default()
        },
    )
}

/// `act <tool> …` through the running engine, for the tools in `tools`; `args` starts at the tool,
/// which must be there. A caller cannot name its own process or chat in the arguments.
pub fn act(label: &str, program: &str, mut args: Vec<String>) -> Result<(), Failure> {
    let tool = args.remove(0);
    if !act_runs(&tool) {
        return Err(fail(
            format!("unknown tool \"{tool}\"; try {program} act --help"),
            "unknown_tool",
        ));
    }
    let stdin = take_flag(&mut args, "--stdin");
    let (positional, options) = parse(args, &["--json", "--from", "--client"])?;
    if !positional.is_empty() {
        return Err(fail(
            format!("{program} act takes the tool and its arguments as --json or --stdin"),
            "invalid_request",
        ));
    }
    let text = if stdin {
        use std::io::Read;
        let mut text = String::new();
        std::io::stdin()
            .take(4 * 1024 * 1024)
            .read_to_string(&mut text)
            .map_err(|_| {
                fail(
                    "the arguments could not be read from stdin",
                    "invalid_request",
                )
            })?;
        text
    } else {
        options.get("--json").unwrap_or("{}").to_string()
    };
    let mut params: Value = serde_json::from_str(&text)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| fail("the arguments are one JSON object", "invalid_request"))?;
    let Some(object) = params.as_object_mut() else {
        return Err(fail("the arguments are one JSON object", "invalid_request"));
    };
    object.remove("callerPid");
    object.remove("fromChat");
    if let Some(chat) = session_chat(options.get("--from"), &CALLER_CHAT) {
        object.insert("fromChat".into(), Value::String(chat));
    }
    object.insert(
        "client".into(),
        Value::String(options.get("--client").unwrap_or("cli").to_string()),
    );
    match crate::approvals::call_engine_tool(&tool, params) {
        Ok(answer) => {
            rightkit_app_cli::out::write(label, format_args!("{answer}"), true);
            Ok(())
        }
        Err((message, code)) => Err((message, Some(Cow::Owned(code)))),
    }
}

fn run(cli: &Cli<'_>, call: &Call) -> Result<(), Failure> {
    run_args(cli, call, &Value::Null)
}

fn run_args(cli: &Cli<'_>, call: &Call, args: &Value) -> Result<(), Failure> {
    match (cli.execute)(call, args) {
        Ok(answer) => {
            rightkit_app_cli::out::write(cli.label, format_args!("{answer}"), true);
            Ok(())
        }
        Err(refusal) => Err(engine_down_remedy(cli, refusal)),
    }
}

fn engine_down_remedy(cli: &Cli<'_>, refusal: Refusal) -> Failure {
    let gate = refusal.code.ends_with("_off")
        || matches!(refusal.code, "no_roots" | "not_selected" | "outside_roots");
    if gate && crate::protected_store::values().is_none() {
        return (
            cli.settings_unreadable.into(),
            Some(Cow::Borrowed(ENGINE_UNAVAILABLE)),
        );
    }
    (refusal.message, Some(Cow::Borrowed(refusal.code)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_engine_that_is_not_running_exits_unknown() {
        assert_eq!(cli_failure(fail("off", ENGINE_UNAVAILABLE)).exit, 3);
        assert_eq!(cli_failure(fail("no", "remote_off")).exit, 2);
        assert_eq!(cli_failure(("no".to_string(), None)).exit, 2);
    }
}

#[cfg(test)]
mod act_list_tests {
    use super::*;

    #[test]
    fn act_runs_the_engine_tools_that_have_no_command_of_their_own() {
        for tool in [
            "screen.act",
            "term.exec",
            "payment.fill",
            "google.mail_send",
        ] {
            assert!(act_runs(tool), "{tool}");
        }
        for tool in OWN_COMMAND_METHODS {
            assert!(REMOTE_TOOL_METHODS.contains(tool), "{tool}");
            assert!(!act_runs(tool), "{tool}");
        }
        assert!(!act_runs("clipboard.read"));
        assert_eq!(REMOTE_TOOL_METHODS.len() - OWN_COMMAND_METHODS.len(), 31);
    }
}
