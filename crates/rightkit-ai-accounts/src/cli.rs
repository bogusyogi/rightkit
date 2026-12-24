//! The account command: list and switch command-line accounts, save and switch Claude Desktop
//! logins, and sync, restore and mirror their chats. The host names its program and lends the
//! remembered-chat functions; answers print as JSON.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_app_cli::args::{self, require_empty, take_flag};
use rightkit_app_cli::engine::print_answer;
use serde_json::{Value, json};

use crate::runs::{self, ApplyFailure};
use crate::sync::{self, SyncError};
use crate::{cli_accounts, desktop};

/// A command's refusal: the message and, when it has one, its code.
pub type Failure = (String, Option<&'static str>);

/// What the host gives the command.
pub struct Host<'a> {
    /// The command the person typed, as usage lines name it.
    pub program: &'a str,
    /// The name a failed write to stdout is reported under.
    pub label: &'a str,
    /// How long the account list waits for Claude Desktop's folders.
    pub desktop_wait: Duration,
    /// Where the chats that were open are remembered, when `--file` names none.
    pub chats_file: fn() -> Result<PathBuf, SyncError>,
    /// Notes the running chats in that file.
    pub remember: fn(&Path, Option<&Path>, u64) -> Result<Value, SyncError>,
    /// Opens (or, with `false`, only lists) the remembered chats of a data folder.
    pub reopen: fn(&Path, &Path, u64, bool) -> Value,
}

fn fail(error: SyncError) -> Failure {
    (error.to_string(), Some(error.code()))
}

fn plain(message: impl Into<String>) -> Failure {
    (message.into(), None)
}

fn take_option(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, Failure> {
    args::take_first_option(args, flag).map_err(|_| plain(format!("{flag} requires a value")))
}

pub fn run(host: &Host<'_>, mut args: Vec<String>, machine: bool) -> Result<(), Failure> {
    if args.is_empty() {
        return Err(plain(
            "claude requires accounts, use, desktop, known, auto, include, exclude, sync, backups, restore, remember, reopen or mirror",
        ));
    }
    let sub = args.remove(0);
    let root = take_option(&mut args, "--root")?.map(PathBuf::from);
    if let Some(dir) = &root {
        use crate::desktop_roots::{RootRefusal, sync_root_outside_profiles};
        sync_root_outside_profiles(dir).map_err(|refusal| match refusal {
            RootRefusal::Unresolvable(kind) => plain(format!(
                "{} cannot be resolved ({kind}); nothing was read or written",
                dir.display()
            )),
            RootRefusal::OtherProfile => plain(format!(
                "{} belongs to another Claude profile; its chats are separate and are never synced",
                dir.display()
            )),
        })?;
    }
    let root_given = root.is_some();
    let backups_dir = take_option(&mut args, "--backups")?.map(PathBuf::from);
    let registry_override = take_option(&mut args, "--registry")?.map(PathBuf::from);
    let cli_override = take_option(&mut args, "--cli-dir")?.map(PathBuf::from);
    let root = || root.clone().map(Ok).unwrap_or_else(sync::default_root);
    let backups_dir = || {
        backups_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(sync::default_backups)
    };
    let registry = || {
        registry_override
            .clone()
            .map(Ok)
            .unwrap_or_else(sync::registry_path)
    };
    match sub.as_str() {
        "accounts" if args.first().is_some_and(|a| a == "move") => {
            args.remove(0);
            let dry = take_flag(&mut args, "--dry-run");
            if args.len() != 2 {
                return Err(plain("accounts move requires <from> <to> [--dry-run]"));
            }
            let result = desktop::move_chats(&args[0], &args[1], dry)
                .map_err(|(message, code)| (message, Some(code)))?;
            print_answer(host.label, machine, &result);
        }
        "accounts" => {
            require_empty(&args).map_err(plain)?;
            let base = cli_base(cli_override.clone())?;
            let cli_accounts = cli_accounts::list(&base);
            let (read, found) = runs::accounts_within(root(), host.desktop_wait);
            match read.map_err(fail) {
                Ok(Some(accounts)) => print_answer(
                    host.label,
                    machine,
                    &json!({"accounts": accounts, "cli": cli_accounts, "found": found}),
                ),
                Ok(None) => {
                    let slow = format!(
                        "Claude Desktop's accounts were not read within {} seconds",
                        host.desktop_wait.as_secs()
                    );
                    print_answer(
                        host.label,
                        machine,
                        &json!({"accounts": null, "desktopError": slow, "cli": cli_accounts, "found": found}),
                    );
                }
                Err(failure) if cli_accounts.accounts.is_empty() => return Err(failure),
                Err((message, _)) => print_answer(
                    host.label,
                    machine,
                    &json!({"accounts": [], "desktopError": message, "cli": cli_accounts, "found": found}),
                ),
            }
        }
        "use" => {
            if args.first().is_some_and(|a| a == "--help" || a == "-h") {
                rightkit_app_cli::out::write(
                    host.label,
                    format_args!(
                        "usage: {} claude use <account> [--cli-dir PATH]",
                        host.program
                    ),
                    true,
                );
                return Ok(());
            }
            let Some(name) = args.first().cloned() else {
                return Err(plain(
                    "use requires an account name (see `claude accounts`)",
                ));
            };
            args.remove(0);
            require_empty(&args).map_err(plain)?;
            let base = cli_base(cli_override.clone())?;
            let result =
                cli_accounts::use_account(&base, &name).map_err(|e| plain(e.to_string()))?;
            print_answer(host.label, machine, &json!({"cli": result}));
        }
        "desktop" => {
            let force = take_flag(&mut args, "--force");
            let finish = take_flag(&mut args, "--finish");
            let Some(action) = args.first().cloned() else {
                return Err(plain("desktop requires list, add <name> or switch <slot>"));
            };
            args.remove(0);
            let named = |args: &mut Vec<String>| -> Result<String, Failure> {
                if args.is_empty() {
                    return Err(plain(format!("desktop {action} requires a name")));
                }
                Ok(args.remove(0))
            };
            let result = match action.as_str() {
                "list" => {
                    require_empty(&args).map_err(plain)?;
                    desktop::list()
                }
                "add" => {
                    let name = named(&mut args)?;
                    require_empty(&args).map_err(plain)?;
                    if finish {
                        desktop::add_finish(&name, force)
                    } else {
                        desktop::add(&name)
                    }
                }
                "catch-login" => {
                    let name = named(&mut args)?;
                    require_empty(&args).map_err(plain)?;
                    desktop::catch_login(&name)
                }
                "switch" => {
                    let slot = named(&mut args)?;
                    require_empty(&args).map_err(plain)?;
                    desktop::switch(&slot, force)
                }
                other => return Err(plain(format!("unknown desktop command {other}"))),
            };
            print_answer(
                host.label,
                machine,
                &result.map_err(|(message, code)| (message, Some(code)))?,
            );
        }
        "backups" => {
            require_empty(&args).map_err(plain)?;
            let list = sync::backups(&backups_dir().map_err(fail)?);
            print_answer(host.label, machine, &json!({"backups": list}));
        }
        "auto" => {
            require_empty(&args).map_err(plain)?;
            let registry = registry().map_err(fail)?;
            let auto_root = root().map_err(fail)?;
            let (result, repointed) =
                runs::auto(&auto_root, &backups_dir().map_err(fail)?, &registry).map_err(fail)?;
            print_answer(
                host.label,
                machine,
                &json!({"auto": result, "repointed": repointed}),
            );
        }
        "known" => {
            require_empty(&args).map_err(plain)?;
            let known = sync::load_registry(&registry().map_err(fail)?);
            print_answer(host.label, machine, &json!({"registry": known}));
        }
        "include" | "exclude" => {
            let id = args
                .first()
                .cloned()
                .ok_or_else(|| plain("an account id is required"))?;
            args.remove(0);
            require_empty(&args).map_err(plain)?;
            let registry = registry().map_err(fail)?;
            let updated = sync::set_included(&registry, &id, sub == "include").map_err(fail)?;
            print_answer(host.label, machine, &json!({"registry": updated}));
        }
        "sync" => {
            let dry = take_flag(&mut args, "--dry-run");
            let apply = take_flag(&mut args, "--apply");
            require_empty(&args).map_err(plain)?;
            if dry == apply {
                return Err(plain("sync needs exactly one of --dry-run or --apply"));
            }
            let root = root().map_err(fail)?;
            let registry = sync::read_registry(&registry().map_err(fail)?).map_err(fail)?;
            let only = registry.sync_set(&sync::accounts(&root).map_err(fail)?);
            if dry {
                let plan = sync::plan_for(&root, Some(&only)).map_err(fail)?;
                print_answer(host.label, machine, &json!({"dry_run": true, "plan": plan}));
            } else {
                let (result, across) = runs::apply(
                    &root,
                    &backups_dir().map_err(fail)?,
                    &only,
                    &registry.excluded(),
                    !root_given,
                    "--root names one data folder; the account folders are not part of its sync",
                )
                .map_err(|failure| match failure {
                    ApplyFailure::Sync(error) => fail(error),
                    ApplyFailure::Scope((message, code)) => (message, Some(code)),
                })?;
                let out = json!({"dry_run": false, "result": result, "accounts": across});
                print_answer(host.label, machine, &out);
            }
        }
        "restore" => {
            let force = take_flag(&mut args, "--force");
            let Some(ts) = args.first().cloned() else {
                return Err(plain("restore requires a backup id (see `claude backups`)"));
            };
            args.remove(0);
            require_empty(&args).map_err(plain)?;
            let restore_root = root().map_err(fail)?;
            let result = sync::restore(&backups_dir().map_err(fail)?, &ts, force, &|| {
                sync::claude_running_for(&restore_root)
            })
            .map_err(fail)?;
            print_answer(host.label, machine, &json!({"restored": result}));
        }
        "mirror" => {
            require_empty(&args).map_err(plain)?;
            let registry = registry().map_err(fail)?;
            let result = sync::mirror(&root().map_err(fail)?, &registry).map_err(fail)?;
            print_answer(host.label, machine, &json!({"mirror": result}));
        }
        "remember" => {
            let file = take_option(&mut args, "--file")?.map(PathBuf::from);
            require_empty(&args).map_err(plain)?;
            let file = file.map(Ok).unwrap_or_else(host.chats_file).map_err(fail)?;
            let root = root().ok();
            let kept = (host.remember)(&file, root.as_deref(), sync::now_ms()).map_err(fail)?;
            print_answer(host.label, machine, &json!({"chats": kept}));
        }
        "reopen" => {
            let file = take_option(&mut args, "--file")?.map(PathBuf::from);
            let dry = take_flag(&mut args, "--dry-run");
            require_empty(&args).map_err(plain)?;
            let file = file.map(Ok).unwrap_or_else(host.chats_file).map_err(fail)?;
            let result = (host.reopen)(&file, &root().map_err(fail)?, sync::now_ms(), !dry);
            print_answer(host.label, machine, &json!({"reopen": result}));
        }
        other => return Err(plain(format!("unknown claude command {other}"))),
    }
    Ok(())
}

fn cli_base(over: Option<PathBuf>) -> Result<PathBuf, Failure> {
    match over {
        Some(path) => Ok(path),
        None => cli_accounts::default_base().map_err(|e| plain(e.to_string())),
    }
}
