//! `quit <pid|app>` and `force-quit <pid|app>`: a dry run without `--yes`, and the process
//! identity is re-checked before anything is closed.

#[cfg(windows)]
use rightkit_system_monitor::ProcessInfo;
use serde_json::Value;
#[cfg(unix)]
use serde_json::json;

use super::CliFailure;
#[cfg(any(unix, windows))]
use super::take_flag;

/// What the app supplies to the process commands.
pub struct ProcessCli<'a> {
    /// The app's command as the user types it.
    pub name: &'a str,
    /// The app's name as messages say it.
    pub product: &'a str,
    /// Windows: processes whose names start with this (lower case) are the app's own.
    pub own_prefix: &'a str,
    /// Windows: the running processes. Unix reads them through `crate::process_control`.
    #[cfg(windows)]
    pub processes: &'a dyn Fn() -> Vec<ProcessInfo>,
    pub emit: &'a dyn Fn(Value),
}

/// Runs `command`, which is `quit` or `force-quit`.
pub fn run(app: &ProcessCli<'_>, command: &str, args: Vec<String>) -> Result<(), CliFailure> {
    #[cfg(windows)]
    {
        win::run(app, command, args)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (app, args);
        Err(format!("{command} is not available from the CLI on this system").into())
    }
    #[cfg(unix)]
    {
        use crate::process_control::{self, QuitOutcome};
        let mut args = args;
        let force = command == "force-quit";
        let yes = take_flag(&mut args, "--yes");
        if args.len() != 1 || args[0].starts_with('-') {
            return Err(
                format!("{command} requires exactly one <pid|app> (and --yes to act)").into(),
            );
        }
        let target = args.remove(0);
        let rows = process_control::process_rows();
        let mut chosen: Vec<_> = rows.iter().filter(|r| r.key == target).collect();
        if chosen.is_empty() {
            if let Ok(pid) = target.parse::<u32>() {
                chosen = rows.iter().filter(|r| r.lead.pid == pid).collect();
                if chosen.is_empty() {
                    return Err(format!("pid {pid} is not the main process of a listed app or process (see `{} procs --groups`)", app.name).into());
                }
            } else {
                let lower = target.to_lowercase();
                chosen = rows
                    .iter()
                    .filter(|r| {
                        r.name.to_lowercase() == lower
                            || r.bundle_id.as_deref().map(str::to_lowercase).as_deref()
                                == Some(lower.as_str())
                    })
                    .collect();
            }
        }
        let row = match chosen.as_slice() {
            [one] => *one,
            [] => return Err(format!("no listed app or process matches {target}").into()),
            many => {
                return Err(format!(
                    "{target} matches several; pass a pid: {}",
                    many.iter()
                        .map(|r| format!("{} (pid {})", r.name, r.lead.pid))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .into());
            }
        };
        if !row.can_act {
            return Err(row
                .refusal
                .clone()
                .unwrap_or_else(|| format!("{} does not act on this process.", app.product))
                .into());
        }
        let action = if force { "force_quit" } else { "quit" };
        if !yes {
            (app.emit)(json!({
                "dry_run": true,
                "action": action,
                "name": row.name,
                "key": row.key,
                "pid": row.lead.pid,
                "processes": row.members.len(),
                "would": if force { "send SIGKILL to every process of this group (unsaved work is lost)" } else { "ask it to quit gracefully; it is not forced" },
                "note": "Nothing was changed. Add --yes to act; the process identity is re-checked first.",
            }));
            return Ok(());
        }
        let outcome = if force {
            process_control::force_quit(&row.key, &row.lead)?
        } else {
            process_control::quit(&row.key, &row.lead)?
        };
        let still = matches!(outcome, QuitOutcome::StillRunning);
        (app.emit)(
            json!({"dry_run": false, "action": action, "name": row.name, "pid": row.lead.pid, "outcome": outcome}),
        );
        if still {
            return Err(CliFailure {
                body: None,
                exit: 1,
            });
        }
        Ok(())
    }
}

#[cfg(windows)]
mod win {
    use std::collections::{HashMap, HashSet};
    use std::time::Duration;

    use rightkit_system_monitor::{ProcessIdentity, ProcessInfo};
    use serde_json::json;

    use super::{CliFailure, ProcessCli, take_flag};

    const SYSTEM_NAMES: &[&str] = &[
        "system",
        "system idle process",
        "registry",
        "smss.exe",
        "csrss.exe",
        "wininit.exe",
        "services.exe",
        "lsass.exe",
        "winlogon.exe",
        "svchost.exe",
        "dwm.exe",
        "fontdrvhost.exe",
        "memory compression",
        "explorer.exe",
        "sihost.exe",
        "ctfmon.exe",
        "taskhostw.exe",
        "audiodg.exe",
        "spoolsv.exe",
        "msmpeng.exe",
        "securityhealthservice.exe",
        "wudfhost.exe",
        "lsaiso.exe",
        "searchindexer.exe",
        "secure system",
        "system interrupts",
        "vmmem",
        "vmmemwsl",
    ];

    struct Row {
        key: String,
        name: String,
        lead: ProcessIdentity,
        pids: Vec<u32>,
        refusal: Option<String>,
    }

    fn refusal_for(app: &ProcessCli<'_>, name: &str, pid: u32) -> Option<String> {
        let lower = name.to_lowercase();
        if pid <= 4 || SYSTEM_NAMES.contains(&lower.as_str()) {
            Some("A Windows system process.".into())
        } else if pid == std::process::id() || lower.starts_with(app.own_prefix) {
            Some(format!("Part of {}.", app.product))
        } else {
            None
        }
    }

    fn rows(app: &ProcessCli<'_>) -> Vec<Row> {
        let mut groups: HashMap<String, Vec<ProcessInfo>> = HashMap::new();
        for process in (app.processes)() {
            groups
                .entry(process.name.to_lowercase())
                .or_default()
                .push(process);
        }
        groups
            .into_iter()
            .map(|(lower, members)| {
                let pids: HashSet<u32> = members.iter().map(|m| m.identity.pid).collect();
                let lead = members
                    .iter()
                    .filter(|m| m.parent_pid.is_none_or(|parent| !pids.contains(&parent)))
                    .max_by_key(|m| m.memory.value.unwrap_or(0))
                    .or_else(|| members.iter().max_by_key(|m| m.memory.value.unwrap_or(0)))
                    .map(|m| (m.identity.clone(), m.name.clone()))
                    .unwrap_or_else(|| {
                        (
                            ProcessIdentity {
                                pid: 0,
                                start_time: 0,
                            },
                            lower.clone(),
                        )
                    });
                let refusal = refusal_for(app, &lead.1, lead.0.pid);
                let mut pids: Vec<u32> = pids.into_iter().collect();
                pids.sort_unstable();
                Row {
                    key: format!("name:{lower}"),
                    name: lead.1,
                    lead: lead.0,
                    pids,
                    refusal,
                }
            })
            .collect()
    }

    fn close_request(pid: u32) -> Result<(), String> {
        let output = rightkit_child_process::run(
            "taskkill.exe",
            ["/PID", &pid.to_string()],
            &rightkit_child_process::RunOptions::new(Duration::from_secs(15)),
        )
        .map_err(|e| e.to_string())?;
        if output.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&output.stderr.bytes)
            .trim()
            .to_string();
        let text = if text.is_empty() {
            String::from_utf8_lossy(&output.stdout.bytes)
                .trim()
                .to_string()
        } else {
            text
        };
        Err(if text.is_empty() {
            "taskkill failed".into()
        } else {
            text
        })
    }

    fn force_tree(app: &ProcessCli<'_>, lead: &ProcessIdentity) -> Result<(), String> {
        let Some(pid) = std::num::NonZeroU32::new(lead.pid) else {
            return Err("That process cannot be closed.".into());
        };
        let Some(root) =
            rightkit_child_process::AdoptedIdentity::capture(pid).map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        let same = rows(app)
            .into_iter()
            .any(|r| r.lead.pid == lead.pid && r.lead.start_time == lead.start_time);
        if !same {
            return Err("That process changed since the list was read. Nothing was closed.".into());
        }
        let mut targets = root.descendants().map_err(|e| e.to_string())?;
        targets.reverse();
        targets.push(root);
        let report =
            rightkit_child_process::sweep(&targets, Duration::ZERO).map_err(|e| e.to_string())?;
        if report.failed.is_empty() && report.survivors.is_empty() {
            Ok(())
        } else {
            Err(format!("Windows did not let {} close it.", app.product))
        }
    }

    pub fn run(app: &ProcessCli<'_>, command: &str, args: Vec<String>) -> Result<(), CliFailure> {
        if app.own_prefix.is_empty() {
            return Err(format!(
                "{} has no own process prefix configured, so nothing was closed.",
                app.product
            )
            .into());
        }
        let mut args = args;
        let force = command == "force-quit";
        let yes = take_flag(&mut args, "--yes");
        if args.len() != 1 || args[0].starts_with('-') {
            return Err(
                format!("{command} requires exactly one <pid|app> (and --yes to act)").into(),
            );
        }
        let target = args.remove(0);
        let all = rows(app);
        let mut chosen: Vec<&Row> = all.iter().filter(|r| r.key == target).collect();
        if chosen.is_empty() {
            if let Ok(pid) = target.parse::<u32>() {
                chosen = all.iter().filter(|r| r.lead.pid == pid).collect();
                if chosen.is_empty() {
                    return Err(format!("pid {pid} is not the main process of a listed app or process (see `{} procs --groups`)", app.name).into());
                }
            } else {
                let lower = target.to_lowercase();
                chosen = all
                    .iter()
                    .filter(|r| r.name.to_lowercase() == lower)
                    .collect();
            }
        }
        let row = match chosen.as_slice() {
            [one] => *one,
            [] => return Err(format!("no listed app or process matches {target}").into()),
            many => {
                return Err(format!(
                    "{target} matches several; pass a pid: {}",
                    many.iter()
                        .map(|r| format!("{} (pid {})", r.name, r.lead.pid))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .into());
            }
        };
        if let Some(reason) = &row.refusal {
            return Err(reason.clone().into());
        }
        let action = if force { "force_quit" } else { "quit" };
        if !yes {
            (app.emit)(json!({
                "dry_run": true,
                "action": action,
                "name": row.name,
                "key": row.key,
                "pid": row.lead.pid,
                "processes": row.pids.len(),
                "would": if force { "end this process and the processes it started (forced; unsaved work is lost)" } else { "ask it to close gracefully; it is not forced" },
                "note": "Nothing was changed. Add --yes to act; the process identity is re-checked first.",
            }));
            return Ok(());
        }
        let fresh = rows(app)
            .into_iter()
            .find(|r| r.key == row.key)
            .ok_or_else(|| "That app has already quit.".to_string())?;
        if fresh.lead.pid != row.lead.pid || fresh.lead.start_time != row.lead.start_time {
            return Err("That process changed since the list was read. Nothing was closed.".into());
        }
        if let Some(reason) = fresh.refusal {
            return Err(reason.into());
        }
        if force {
            force_tree(app, &fresh.lead)?;
        } else {
            close_request(fresh.lead.pid)?;
        }
        let mut gone = false;
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(250));
            if !rows(app)
                .iter()
                .any(|r| r.key == fresh.key && r.pids.contains(&fresh.lead.pid))
            {
                gone = true;
                break;
            }
        }
        (app.emit)(
            json!({"dry_run": false, "action": action, "name": row.name, "pid": row.lead.pid, "outcome": if gone { "quit" } else { "still_running" }}),
        );
        if !gone {
            return Err(CliFailure {
                body: None,
                exit: 1,
            });
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn empty_own_prefix_is_a_configuration_error_not_a_refusal() {
            let processes = Vec::<ProcessInfo>::new;
            let emit = |_: serde_json::Value| {};
            let app = ProcessCli {
                name: "app",
                product: "App",
                own_prefix: "",
                processes: &processes,
                emit: &emit,
            };
            let err = run(&app, "quit", vec!["notepad.exe".to_string()]).unwrap_err();
            let text = err.body.map(|b| b.to_string()).unwrap_or_default();
            assert!(text.contains("no own process prefix configured"), "{text}");
        }
    }
}
