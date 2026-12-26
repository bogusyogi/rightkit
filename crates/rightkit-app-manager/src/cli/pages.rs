//! The command-line router over the pages of a hub: inspect, activity, metrics, growth, storage,
//! permissions, compression, eject, sharing and app updates, each one engine method. The app names
//! its command and product, gives the help and the scan words, and reaches its engine.

use std::time::Duration;

use rightkit_app_cli::args::{CliFailure, Paging, sole, take_flag, take_option, take_paging};
use rightkit_app_cli::engine::{self, Failure};
use rightkit_app_cli::out;
use rightkit_app_cli::paths::resolve_path;
use rightkit_disk_cleanup::cli::{requests, storage};
use rightkit_disk_cleanup::scan_summary::SummaryWords;
use serde_json::{Value, json};

/// How long `storage refresh` waits for a scan before it says the scan is still running.
pub const SCAN_WAIT: Duration = Duration::from_secs(30);
/// How long the status read after a refresh may take.
pub const SCAN_STATUS_WAIT: Duration = Duration::from_secs(5);

const NAMES: &[&str] = &[
    "inspect",
    "startup-items",
    "activity",
    "metrics",
    "growth",
    "storage",
    "permissions",
    "compress",
    "eject",
    "share",
];

type ShareTrust = fn(&str, &[String]) -> Option<(&'static str, Value)>;

/// The host's names, words and ways of reaching its engine.
pub struct PagesCli<'a> {
    /// The name a failed write to stdout is reported under, also named in `usage:` lines.
    pub label: &'a str,
    /// The command the person typed.
    pub command: &'a str,
    pub help: &'a str,
    pub words: SummaryWords<'a>,
    pub call: fn(&str, Value) -> Result<Value, Failure>,
    pub call_bounded: fn(&str, Value, Duration) -> Result<Value, Failure>,
    /// A sharing trust command read into the engine method and its params.
    pub share_trust: ShareTrust,
}

/// Whether this router takes the command.
pub fn handles(command: &str, arguments: &[String]) -> bool {
    NAMES.contains(&command)
        || (command == "apps" && arguments.first().is_some_and(|a| a == "update"))
}

/// The command to run for what was typed: `inspect <page>` is that page, taken off `arguments`.
/// `also` names the pages the host serves outside this router.
pub fn inspect_page(command: String, arguments: &mut Vec<String>, also: &[&str]) -> String {
    let page = command == "inspect"
        && arguments.first().is_some_and(|page| {
            page != "inspect" && (NAMES.contains(&page.as_str()) || also.contains(&page.as_str()))
        });
    if page { arguments.remove(0) } else { command }
}

pub fn run(
    cli: &PagesCli<'_>,
    command: String,
    mut arguments: Vec<String>,
    machine: bool,
) -> Result<(), CliFailure> {
    if arguments.iter().any(|a| a == "--help" || a == "-h") {
        out::write(cli.label, format_args!("{}", cli.help), true);
        return Ok(());
    }
    let command = inspect_page(command, &mut arguments, &[]);
    let yes = take_flag(&mut arguments, "--yes");
    let method = command.clone();
    let name = cli.command;
    let bad = |message: String| cli.refuse(machine, &method, &message);
    let option = |arguments: &mut Vec<String>, flag: &str| -> Result<Option<String>, CliFailure> {
        take_option(arguments, flag).map_err(|m| cli.refuse(machine, &method, &m))
    };
    let number = |arguments: &mut Vec<String>, flag: &str| -> Result<Option<u64>, CliFailure> {
        option(arguments, flag)?
            .map(|v| {
                v.parse::<u64>()
                    .map_err(|_| cli.refuse(machine, &method, &format!("invalid {flag}")))
            })
            .transpose()
    };
    match command.as_str() {
        "inspect" => {
            let pid = cli.one(&arguments, "inspect <pid>").map_err(bad)?;
            let pid: u32 = pid
                .parse()
                .map_err(|_| bad(format!("{pid} is not a process id")))?;
            if rightkit_system_monitor::process_inspect::live_identity(pid).is_none() {
                return Err(bad("That process has already exited.".to_string()));
            }
            let inspection = rightkit_system_monitor::process_inspect::inspect(pid);
            cli.show(
                machine,
                &serde_json::to_value(inspection).map_err(|e| bad(e.to_string()))?,
            );
            Ok(())
        }
        "startup-items" => cli.read(machine, "startup_items", json!({}), &arguments),
        "activity" => match take_paging(&mut arguments, 50).map_err(bad)? {
            Paging::Page { limit, cursor } => cli.read(
                machine,
                "activity_page",
                json!({"limit": limit, "cursor": cursor}),
                &arguments,
            ),
            Paging::Before { limit, before } => cli.read(
                machine,
                "activity_timeline",
                json!({"limit": limit, "before": before}),
                &arguments,
            ),
        },
        "metrics" => {
            let since = number(&mut arguments, "--since-ms")?;
            cli.read(
                machine,
                "metrics_history",
                json!({"sinceMs": since}),
                &arguments,
            )
        }
        "growth" => cli.read(machine, "growth", json!({}), &arguments),
        "storage" => {
            if arguments.is_empty() {
                return Err(bad(format!(
                    "storage takes status|last|summary|refresh|folder|index|index-sizes ({name} storage --help)"
                )));
            }
            let part = arguments.remove(0);
            match part.as_str() {
                "status" => cli.read(machine, "scan_status", json!({}), &arguments),
                "last" => cli.read(machine, "last_scan", json!({}), &arguments),
                "summary" => {
                    let top = requests::summary_top(&mut arguments).map_err(bad)?;
                    let answer = cli.storage_summary(machine, top)?;
                    cli.show(machine, &answer);
                    Ok(())
                }
                "refresh" => {
                    let params =
                        requests::scan_params(&arguments, "storage refresh [<path>] --yes")
                            .map_err(bad)?;
                    cli.refresh(machine, params, yes)
                }
                "index" => cli.read(machine, "disk_index_status", json!({}), &arguments),
                "folder" => {
                    let path = cli.one(&arguments, "storage folder <path>").map_err(bad)?;
                    cli.read(machine, "children", json!({"path": path}), &[])
                }
                "index-sizes" => {
                    let params =
                        requests::index_sizes_params(&arguments, "storage index-sizes <path…>")
                            .map_err(bad)?;
                    cli.read(machine, "disk_index_sizes", params, &[])
                }
                other => Err(bad(format!(
                    "unknown storage command {other} ({name} storage --help)"
                ))),
            }
        }
        "permissions" => {
            if arguments.is_empty() {
                return Err(bad(format!(
                    "permissions takes fda|stale|windows|reset ({name} permissions --help)"
                )));
            }
            let part = arguments.remove(0);
            match part.as_str() {
                "fda" => cli.read(machine, "fda_status", json!({}), &arguments),
                "stale" => cli.read(machine, "tcc_stale_scan", json!({}), &arguments),
                "windows" => cli.read(machine, "windows_permissions", json!({}), &arguments),
                "reset" => {
                    let params = requests::permission_reset_params(
                        &arguments,
                        "permissions reset <id> <service>… [--yes]",
                    )
                    .map_err(bad)?;
                    cli.act(machine, "tcc_reset", params, yes)
                }
                other => Err(bad(format!(
                    "unknown permissions command {other} ({name} permissions --help)"
                ))),
            }
        }
        "compress" => {
            if arguments.first().is_some_and(|a| a == "status") {
                arguments.remove(0);
                return cli.read(machine, "media_compress_status", json!({}), &arguments);
            }
            let usage = cli.usage_line("compress <path>");
            let params = requests::compress_params(&mut arguments, &usage).map_err(bad)?;
            cli.act(machine, "media_compress", params, yes)
        }
        "eject" => {
            let mount = cli.one(&arguments, "eject <mount>").map_err(bad)?;
            cli.act(machine, "eject", json!({"mount": mount}), yes)
        }
        "share" => {
            if arguments.is_empty() {
                return Err(bad(format!(
                    "share takes state|devices|accept|decline|cancel|retry|dismiss|trust ({name} share --help)"
                )));
            }
            let part = arguments.remove(0);
            match part.as_str() {
                "state" => cli.read(machine, "share_state", json!({}), &arguments),
                "devices" => cli.read(machine, "share_devices", json!({}), &arguments),
                "accept" | "decline" | "cancel" | "retry" | "dismiss" => {
                    let id = cli
                        .one(&arguments, &format!("share {part} <id>"))
                        .map_err(bad)?;
                    cli.act(machine, &format!("share_{part}"), json!({"id": id}), yes)
                }
                "trust" => cli.share_trust(machine, arguments, yes),
                other => Err(bad(format!(
                    "unknown share command {other} ({name} share --help)"
                ))),
            }
        }
        "apps" => {
            arguments.remove(0);
            let path = cli.one(&arguments, "apps update <app-path>").map_err(bad)?;
            let path = resolve_path(&path).map_err(bad)?;
            cli.act(
                machine,
                "app_update",
                json!({"path": path.to_string_lossy()}),
                yes,
            )
        }
        _ => Err(bad(format!("unknown command {command}"))),
    }
}

fn exit(exit: u8) -> CliFailure {
    CliFailure { body: None, exit }
}

impl PagesCli<'_> {
    fn share_trust(
        &self,
        machine: bool,
        mut arguments: Vec<String>,
        yes: bool,
    ) -> Result<(), CliFailure> {
        let bad = |message: &str| self.refuse(machine, "share_trust", message);
        let name = self.command;
        if arguments.is_empty() {
            return Err(bad(&format!(
                "share trust takes set|label|forget|default ({name} share --help)"
            )));
        }
        let part = arguments.remove(0);
        let Some((method, params)) = (self.share_trust)(&part, &arguments) else {
            return Err(bad(
                "share trust set <fingerprint> allow|ask|deny | label <fingerprint> <name> | forget <fingerprint> | default allow|ask|deny",
            ));
        };
        self.act(machine, method, params, yes)
    }

    fn usage_line(&self, usage: &str) -> String {
        let label = self.label;
        format!("usage: {label} {usage} ({label} --help)")
    }

    fn one(&self, arguments: &[String], usage: &str) -> Result<String, String> {
        sole(arguments, "-").ok_or_else(|| self.usage_line(usage))
    }

    fn read(
        &self,
        machine: bool,
        method: &str,
        params: Value,
        extra: &[String],
    ) -> Result<(), CliFailure> {
        if !extra.is_empty() {
            return Err(self.refuse(
                machine,
                method,
                &format!("unexpected arguments: {}", extra.join(" ")),
            ));
        }
        let answer = self.ask(machine, method, params)?;
        self.show(machine, &answer);
        Ok(())
    }

    fn act(&self, machine: bool, method: &str, params: Value, yes: bool) -> Result<(), CliFailure> {
        engine::act(
            self.label,
            machine,
            method,
            params,
            yes,
            |method, params| self.ask(machine, method, params),
        )
    }

    fn refresh(&self, machine: bool, params: Value, yes: bool) -> Result<(), CliFailure> {
        let name = self.command;
        let running_reason = format!(
            "the scan is still running in the engine after {} s and keeps going; read `{name} storage status` (running, scanned_at, age_seconds) or `{name} storage summary`. A new `storage refresh --yes` replaces it.",
            SCAN_WAIT.as_secs()
        );
        let scan = storage::ScanCall {
            label: self.label,
            method: "scan",
            status_method: "scan_status",
            wait: SCAN_WAIT,
            status_wait: SCAN_STATUS_WAIT,
            running_reason: &running_reason,
        };
        storage::refresh(&scan, machine, params, yes, self.call_bounded).map_err(exit)
    }

    fn ask(&self, machine: bool, method: &str, params: Value) -> Result<Value, CliFailure> {
        (self.call)(method, params)
            .map_err(|failure| exit(engine::failed(self.label, machine, method, failure)))
    }

    fn show(&self, machine: bool, answer: &Value) {
        engine::print_answer(self.label, machine, answer);
    }

    fn storage_summary(&self, machine: bool, top: usize) -> Result<Value, CliFailure> {
        storage::summary(
            ["scan_status", "last_scan", "growth"],
            top,
            &self.words,
            |method| self.ask(machine, method, json!({})),
            |method| (self.call)(method, json!({})).ok(),
        )
    }

    fn refuse(&self, machine: bool, method: &str, reason: &str) -> CliFailure {
        exit(engine::refused(self.label, machine, method, reason))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_names_a_page_and_keeps_a_process_id() {
        for (typed, command, left) in [
            ("growth", "growth", 0),
            ("apps", "apps", 0),
            ("4242", "inspect", 1),
            ("inspect", "inspect", 1),
        ] {
            let mut arguments = vec![typed.to_string()];
            let run = inspect_page("inspect".to_string(), &mut arguments, &["apps"]);
            assert_eq!((run.as_str(), arguments.len()), (command, left), "{typed}");
        }
    }
}
