//! The `assist` command: status, signals, facts, sender lists, schedules, rules, the daily brief,
//! replay and the owner's addresses over the engine's methods. The app names its command, gives the
//! help, names its brief, reaches its engine and decides which tools may run.

use rightkit_app_cli::args::{self, sole, BadDuration, CliFailure};
use rightkit_app_cli::out;
use rightkit_app_cli::text::without_controls as plain;
use serde_json::{json, Value};

use crate::cli_request::{self as request, BadArgs};

/// What the app supplies to the `assist` command.
pub struct AssistCli<'a> {
    /// The name a failed write to stdout is reported under.
    pub label: &'a str,
    /// The command the person typed.
    pub command: &'a str,
    pub help: &'a str,
    /// The schedule and rule id of the daily brief, and its label.
    pub brief_id: &'a str,
    pub brief_label: &'a str,
    /// One engine call, with whatever the app attaches to every call.
    pub call: fn(&str, Value) -> Result<Value, CliFailure>,
    /// Whether the tool of this name may run from a terminal.
    pub admit: fn(&str) -> Result<(), CliFailure>,
}

/// The tool a subcommand is admitted as.
pub fn tool_of(command: &str, rest: &[String]) -> Option<&'static str> {
    let sub = rest.first().map(String::as_str);
    match (command, sub) {
        ("status", _) => Some("assist_status"),
        ("signals", _) => Some("assist_signals"),
        ("facts", _) => Some("assist_facts"),
        ("senders", Some("add" | "remove")) => Some("assist_senders_edit"),
        ("senders", _) => Some("assist_senders"),
        ("replay", _) => Some("assist_replay"),
        ("schedule", Some("add" | "remove")) => Some("assist_schedule_edit"),
        ("schedule", _) => Some("assist_schedule_list"),
        ("rule", Some("propose" | "disable" | "remove")) => Some("assist_rule_edit"),
        ("rule", _) => Some("assist_rule_list"),
        ("brief", _) => Some("assist_brief_set"),
        ("owner", _) => Some("assist_owner_list"),
        _ => None,
    }
}

pub fn run(cli: &AssistCli<'_>, arguments: Vec<String>, machine: bool) -> Result<(), CliFailure> {
    let Some(command) = arguments.first().map(String::as_str) else {
        cli.line(cli.help);
        return Ok(());
    };
    if matches!(command, "help" | "--help" | "-h") {
        cli.line(cli.help);
        return Ok(());
    }
    let rest = &arguments[1..];
    if let Some(name) = tool_of(command, rest) {
        (cli.admit)(name)?;
    }
    match command {
        "status" => cli.status(rest, machine),
        "signals" => cli.signals(rest, machine),
        "facts" => cli.facts(rest, machine),
        "senders" => cli.senders(rest, machine),
        "replay" => cli.replay(rest),
        "schedule" => cli.schedule(rest, machine),
        "rule" => cli.rule(rest, machine),
        "brief" => cli.brief(rest),
        "owner" => cli.owner(rest, machine),
        other => Err(format!(
            "unknown assist command: {other} ({} assist --help)",
            cli.command
        )
        .into()),
    }
}

fn text(value: &Value, key: &str) -> String {
    plain(value[key].as_str().unwrap_or(""))
}

impl AssistCli<'_> {
    fn line(&self, text: &str) {
        out::write(self.label, format_args!("{text}"), true);
    }

    fn print(&self, value: &Value) {
        out::write(self.label, format_args!("{value}"), true);
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, CliFailure> {
        (self.call)(method, params)
    }

    fn bad(&self, command: &str, bad: BadArgs) -> CliFailure {
        let help = format!("{} assist --help", self.command);
        let text = match bad {
            BadArgs::Argument(bad) => return args::bad_argument(bad, command, &help),
            BadArgs::OnePattern => {
                return format!("senders {command} takes one <address|@domain> ({help})").into();
            }
            BadArgs::NoCategory => "senders add needs --as travel|customer|bill|bulk",
            BadArgs::Every(BadDuration::Unit) => {
                "--every takes seconds or a number with s, m, h or d"
            }
            BadArgs::Every(BadDuration::Number | BadDuration::TooLarge) => {
                "--every takes a whole number"
            }
            BadArgs::At => "--at takes Unix seconds",
            BadArgs::OneTime => "schedule add needs exactly one of --daily, --every and --at",
            BadArgs::Param => "--param takes key=value",
            BadArgs::OneTrigger => "rule propose needs exactly one of --on-schedule and --on-mail",
            BadArgs::OneAction => "rule propose needs exactly one of --notify and --recipe",
            BadArgs::BriefTime => "brief takes one HH:MM",
        };
        format!("{text} ({help})").into()
    }

    fn usage(&self, words: &str) -> CliFailure {
        format!("{words} ({} assist --help)", self.command).into()
    }

    fn one_pattern(&self, arguments: &[String], command: &str) -> Result<String, CliFailure> {
        sole(arguments, "--").ok_or_else(|| self.bad(command, BadArgs::OnePattern))
    }

    fn status(&self, arguments: &[String], machine: bool) -> Result<(), CliFailure> {
        args::none_left(arguments).map_err(|e| self.bad("status", e.into()))?;
        let answer = self.call("assist.status", json!({}))?;
        if machine {
            self.print(&answer);
            return Ok(());
        }
        let on = |key: &str| if answer[key] == true { "yes" } else { "no" };
        self.line(&format!(
            "on: {}   ready: {}   built for this computer: {}",
            on("enabled"),
            on("ready"),
            on("built")
        ));
        self.line(&format!(
            "polls every {} s; last poll {}; last good poll {}; baseline taken: {}",
            answer["pollSeconds"],
            answer["lastPollAt"],
            answer["lastOkAt"],
            on("baselineTaken"),
        ));
        if let Some(code) = answer["lastError"].as_str() {
            self.line(&format!("last problem: {}", plain(code)));
        }
        if let Some(until) = answer["pausedUntil"].as_i64() {
            self.line(&format!("paused until {until} (unix seconds)"));
        }
        self.line(&format!(
            "model calls today: {} of {}",
            answer["modelCallsToday"], answer["modelCallsMax"]
        ));
        if let Some(counts) = answer["signals"].as_object() {
            let line: Vec<String> = counts.iter().map(|(k, v)| format!("{k} {v}")).collect();
            self.line(&format!(
                "signals: {}",
                if line.is_empty() {
                    "none yet".to_string()
                } else {
                    line.join(", ")
                }
            ));
        }
        self.line(&format!(
            "facts kept: {}   sender list entries: {}",
            answer["factCount"], answer["senderCount"]
        ));
        Ok(())
    }

    fn signals(&self, arguments: &[String], machine: bool) -> Result<(), CliFailure> {
        let params = request::signals_params(arguments).map_err(|e| self.bad("signals", e))?;
        let answer = self.call("assist.signals", params)?;
        if machine {
            self.print(&answer);
            return Ok(());
        }
        let rows = answer["signals"].as_array().cloned().unwrap_or_default();
        if rows.is_empty() {
            self.line("No signals yet.");
            return Ok(());
        }
        for row in &rows {
            let category = row["category"].as_str().map_or(String::new(), plain);
            let settled = row["settledBy"].as_str().map_or(String::new(), plain);
            self.line(&format!(
                "{}  {}  {}  {}  facts {}  seen {}",
                text(row, "id"),
                text(row, "state"),
                if category.is_empty() { "-" } else { &category },
                if settled.is_empty() { "-" } else { &settled },
                row["factCount"],
                row["seenAt"],
            ));
            if let Some(error) = row["lastError"].as_str() {
                self.line(&format!("    last problem: {}", plain(error)));
            }
        }
        if answer["truncated"] == true {
            self.line("(more signals: raise --limit)");
        }
        Ok(())
    }

    fn facts(&self, arguments: &[String], machine: bool) -> Result<(), CliFailure> {
        let params = request::facts_params(arguments).map_err(|e| self.bad("facts", e))?;
        let answer = self.call("assist.facts", params)?;
        if machine {
            self.print(&answer);
            return Ok(());
        }
        let rows = answer["facts"].as_array().cloned().unwrap_or_default();
        if rows.is_empty() {
            self.line("No facts yet.");
            return Ok(());
        }
        for row in &rows {
            self.line(&format!(
                "{}  signal {}  {}  from {}  {}",
                text(row, "id"),
                text(row, "signalId"),
                text(row, "provenance"),
                text(row, "origin"),
                plain(&row["body"].to_string()),
            ));
        }
        if answer["truncated"] == true {
            self.line("(more facts: raise --limit)");
        }
        Ok(())
    }

    fn senders(&self, arguments: &[String], machine: bool) -> Result<(), CliFailure> {
        match arguments.first().map(String::as_str) {
            Some("add") => {
                let params =
                    request::sender_set_params(&arguments[1..]).map_err(|e| self.bad("add", e))?;
                self.print(&self.call("assist.sender_set", params)?);
                return Ok(());
            }
            Some("remove") => {
                let pattern = self.one_pattern(&arguments[1..], "remove")?;
                self.print(&self.call("assist.sender_remove", json!({ "pattern": pattern }))?);
                return Ok(());
            }
            _ => {}
        }
        args::none_left(arguments).map_err(|e| self.bad("senders", e.into()))?;
        let answer = self.call("assist.senders", json!({}))?;
        if machine {
            self.print(&answer);
            return Ok(());
        }
        let entries = answer["senders"]["entries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if entries.is_empty() {
            self.line("Your sender lists are empty.");
            return Ok(());
        }
        for entry in &entries {
            let note = text(entry, "note");
            self.line(&format!(
                "{}  {}{}{}",
                text(entry, "pattern"),
                text(entry, "category"),
                if note.is_empty() { "" } else { "  " },
                note
            ));
        }
        Ok(())
    }

    fn replay(&self, arguments: &[String]) -> Result<(), CliFailure> {
        let signal =
            sole(arguments, "--").ok_or_else(|| self.usage("replay takes one <signal-id>"))?;
        self.print(&self.call("assist.replay", json!({ "signal": signal }))?);
        Ok(())
    }

    fn schedule(&self, arguments: &[String], machine: bool) -> Result<(), CliFailure> {
        match arguments.first().map(String::as_str) {
            Some("list") => {
                let answer = self.call("schedule.list", json!({}))?;
                if machine {
                    self.print(&answer);
                    return Ok(());
                }
                let rows = answer["schedules"].as_array().cloned().unwrap_or_default();
                if rows.is_empty() {
                    self.line("No schedules.");
                }
                for row in &rows {
                    let state = if row["confirmed"] == true {
                        "scheduled"
                    } else {
                        "waiting for your confirmation in the hub"
                    };
                    let times: Vec<String> = row["nextRuns"]
                        .as_array()
                        .map(|a| a.iter().map(|t| t.to_string()).collect())
                        .unwrap_or_default();
                    self.line(&format!(
                        "{}  {}  next runs (unix seconds): {}",
                        text(row, "id"),
                        state,
                        times.join(", ")
                    ));
                }
                Ok(())
            }
            Some("remove") => {
                let id = self.one_pattern(&arguments[1..], "remove")?;
                self.print(&self.call("schedule.remove", json!({ "id": id }))?);
                Ok(())
            }
            Some("add") => {
                let params = request::schedule_add_params(&arguments[1..])
                    .map_err(|e| self.bad("add", e))?;
                self.print(&self.call("schedule.add", params)?);
                eprintln!("Stored, not scheduled: confirm these times in the hub's Inbox page.");
                Ok(())
            }
            _ => Err(self.usage("schedule takes list, add or remove")),
        }
    }

    fn rule(&self, arguments: &[String], machine: bool) -> Result<(), CliFailure> {
        match arguments.first().map(String::as_str) {
            Some("list") => {
                let answer = self.call("rule.list", json!({}))?;
                if machine {
                    self.print(&answer);
                    return Ok(());
                }
                let rows = answer["rules"].as_array().cloned().unwrap_or_default();
                if rows.is_empty() {
                    self.line("No rules.");
                }
                for row in &rows {
                    let state = if row["active"] == true {
                        "on"
                    } else {
                        "waiting for your approval in the hub"
                    };
                    self.line(&format!(
                        "{}  revision {}  {}",
                        text(row, "id"),
                        row["revision"],
                        state
                    ));
                }
                Ok(())
            }
            Some(word @ ("disable" | "remove")) => {
                let id = self.one_pattern(&arguments[1..], word)?;
                self.print(&self.call(&format!("rule.{word}"), json!({ "id": id }))?);
                Ok(())
            }
            Some("propose") => {
                let params = request::rule_propose_params(&arguments[1..])
                    .map_err(|e| self.bad("propose", e))?;
                self.print(&self.call("rule.propose", params)?);
                eprintln!("Proposed, switched off: approve it in the hub's Inbox page.");
                Ok(())
            }
            _ => Err(self.usage("rule takes list, propose, disable or remove")),
        }
    }

    /// The daily brief is two requests: its schedule, then the rule that runs on it.
    fn brief(&self, arguments: &[String]) -> Result<(), CliFailure> {
        let (schedule, rule) = request::brief_params(arguments, self.brief_id, self.brief_label)
            .map_err(|e| self.bad("brief", e))?;
        self.print(&self.call("schedule.add", schedule)?);
        self.print(&self.call("rule.propose", rule)?);
        eprintln!(
            "Stored, not scheduled: confirm the times and approve the rule in the hub's Inbox page."
        );
        Ok(())
    }

    /// The owner's addresses decide whose mail counts as their own words, so a terminal reads them
    /// and never edits them.
    fn owner(&self, arguments: &[String], machine: bool) -> Result<(), CliFailure> {
        match arguments.first().map(String::as_str) {
            Some("list") => {
                let answer = self.call("assist.owner_list", json!({}))?;
                if machine {
                    self.print(&answer);
                    return Ok(());
                }
                let list = answer["addresses"].as_array().cloned().unwrap_or_default();
                if list.is_empty() {
                    self.line("No addresses are marked as yours.");
                }
                for address in &list {
                    self.line(&plain(address.as_str().unwrap_or("")));
                }
                Ok(())
            }
            Some("add" | "remove") => Err(
                "adding or removing one of your own addresses is done in the hub's Inbox page: it decides whose mail counts as your own words"
                    .into(),
            ),
            _ => Err(self.usage("owner takes list")),
        }
    }
}
