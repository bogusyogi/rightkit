//! CLI surface for the `{app}` binary.

use clap::{Parser, Subcommand, ValueEnum};

/// CLI flag selector for the prompt input channel used by `{app} run`.
/// `text` (default) keeps the existing positional-prompt behavior untouched;
/// `stream-json` reads JSONL events from stdin and drives the run from them
/// (FEATURE-MATRIX par §#32 + #35 — inbound complement to `--stream-json`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, ValueEnum)]
#[clap(rename_all = "kebab-case")]
pub enum InputFormat {
    #[default]
    Text,
    StreamJson,
}

pub use rightkit_agent_engine_cli::schedule_spec::{ScheduleCommand, SpecCommand};

#[path = "cli_definitions_command.rs"]
mod cli_definitions_command;
pub use cli_definitions_command::*;
#[path = "cli_definitions_launch.rs"]
mod cli_definitions_launch;
pub use cli_definitions_launch::*;
#[path = "cli_definitions_mcp_plugins.rs"]
mod cli_definitions_mcp_plugins;
pub use cli_definitions_mcp_plugins::*;
#[path = "cli_definitions_execution_session.rs"]
mod cli_definitions_execution_session;
pub use cli_definitions_execution_session::*;
#[path = "cli_definitions_remote_recipe.rs"]
mod cli_definitions_remote_recipe;
pub use cli_definitions_remote_recipe::*;
#[path = "cli_definitions_schedule_spec.rs"]
mod cli_definitions_schedule_spec;
#[path = "cli_definitions_skills_learning_diag.rs"]
mod cli_definitions_skills_learning_diag;
pub use cli_definitions_skills_learning_diag::*;

#[path = "command_registry.rs"]
pub mod command_registry;

pub use cli_definitions_command_run::RunArgs as CliRunArgs;
pub use cli_definitions_command_run::{CliColor, CliPermissionMode, OutputFormat};

/// Whether `run`, `review` and `recipe run` auto-approve edit-class actions: the `--auto-approve`
/// flag of `run` and `review` (a host whose `legacy_auto_approve_flags` is off has none, and
/// `recipe run` never had one), or the global `--yes` on a host that sets
/// `host_options::yes_flag_is_auto_approve` (the twin's `--yes` was an alias of `--auto-approve`;
/// a host whose `--yes` only completes a dry run leaves it unset).
pub fn effective_auto_approve(auto_approve: bool, yes: bool) -> bool {
    auto_approve || (yes && crate::host_options::yes_flag_is_auto_approve())
}

/// The command line of the installed host: the derived [`Cli`] command with the product names
/// in its help text filled in. The derive attributes and doc comments are `'static` text, so
/// they carry the placeholders `{app}` (the command name), `{APP_NAME}` (the display name),
/// `{ENV_PREFIX}` (the environment-variable prefix, without the trailing `_`) and
/// `{STATE_DIR}` (the state folder name, with its dot); this function replaces them with owned
/// strings at use, so no product's name is compiled into the library. Parse through this
/// command (`Cli::from_arg_matches`), not through the bare derive, so the help names the host.
pub fn localized_command() -> clap::Command {
    hide_removed_items(localize_command(<Cli as clap::CommandFactory>::command()))
        .version(crate::host_identity::version())
}

/// The subcommands a host option removes from the command line, as paths from the root
/// (`["plugin", "marketplace"]`). The derive grammar carries them for every host; clap cannot drop
/// a subcommand from a built command, so a removed one is hidden from the help and refused as an
/// unrecognised subcommand by [`reject_removed_items`], which is what a host that never had it
/// answers.
fn removed_subcommands() -> Vec<&'static [&'static str]> {
    let mut removed: Vec<&'static [&'static str]> = Vec::new();
    if !crate::host_options::acp_server() {
        removed.push(&["acp-server"]);
    }
    if !crate::host_options::plugin_marketplace() {
        removed.push(&["plugin", "marketplace"]);
        removed.push(&["plugin", "install-marketplace"]);
        removed.push(&["plugin", "marketplace-sync"]);
    }
    if !crate::host_options::mcp_public_server() {
        removed.push(&["mcp", "status"]);
    }
    removed
}

/// The command a completion script is generated from: [`localized_command`] without the
/// subcommands a host option removed. The help hides them, but the completion generators list
/// hidden subcommands too, so a shell would offer a command the binary refuses as unrecognised.
pub fn completion_command() -> clap::Command {
    fn drop_at(command: clap::Command, path: &[&'static str]) -> clap::Command {
        match path {
            [] => command,
            [last] => without_subcommand(command, last),
            [first, rest @ ..] => command.mut_subcommand(*first, |sub| drop_at(sub, rest)),
        }
    }
    let mut command = localized_command();
    for path in removed_subcommands() {
        command = drop_at(command, path);
    }
    command
}

/// `command` rebuilt with its own name, texts, aliases, flags, groups and the settings the
/// completion generators read, and every subcommand but `name` (clap cannot remove one in place).
fn without_subcommand(command: clap::Command, name: &str) -> clap::Command {
    let mut rebuilt = clap::Command::new(command.get_name().to_string())
        .hide(command.is_hide_set())
        .disable_help_flag(command.is_disable_help_flag_set())
        .disable_version_flag(command.is_disable_version_flag_set())
        .disable_help_subcommand(command.is_disable_help_subcommand_set())
        .subcommand_required(command.is_subcommand_required_set())
        .args_conflicts_with_subcommands(command.is_args_conflicts_with_subcommands_set())
        .allow_external_subcommands(command.is_allow_external_subcommands_set());
    if let Some(bin) = command.get_bin_name() {
        rebuilt = rebuilt.bin_name(bin.to_string());
    }
    if let Some(about) = command.get_about() {
        rebuilt = rebuilt.about(about.clone());
    }
    if let Some(long_about) = command.get_long_about() {
        rebuilt = rebuilt.long_about(long_about.clone());
    }
    if let Some(version) = command.get_version() {
        rebuilt = rebuilt.version(version.to_string());
    }
    if let Some(long_version) = command.get_long_version() {
        rebuilt = rebuilt.long_version(long_version.to_string());
    }
    let visible: Vec<&str> = command.get_visible_aliases().collect();
    for alias in command.get_all_aliases() {
        rebuilt = if visible.contains(&alias) {
            rebuilt.visible_alias(alias.to_string())
        } else {
            rebuilt.alias(alias.to_string())
        };
    }
    for arg in command.get_arguments() {
        rebuilt = rebuilt.arg(arg.clone());
    }
    for group in command.get_groups() {
        rebuilt = rebuilt.group(group.clone());
    }
    rebuilt.subcommands(
        command
            .get_subcommands()
            .filter(|sub| sub.get_name() != name)
            .cloned()
            .collect::<Vec<_>>(),
    )
}

/// The flags a host option removes from the command line: the command path and the argument id.
fn removed_flags() -> Vec<(&'static [&'static str], &'static str)> {
    let mut removed: Vec<(&'static [&'static str], &'static str)> = Vec::new();
    if !crate::host_options::legacy_auto_approve_flags() {
        removed.push((&["run"], "auto_approve"));
        removed.push((&["review"], "auto_approve"));
    }
    removed
}

fn hide_removed_items(mut command: clap::Command) -> clap::Command {
    fn hide_at(command: clap::Command, path: &[&'static str]) -> clap::Command {
        match path {
            [] => command,
            // The removed command is replaced by a hidden stand-in with the same name, no alias,
            // no help flag and one catch-all argument, so any way of typing it parses and is
            // then refused by `reject_removed_items` as an unknown subcommand.
            [last] => command.mut_subcommand(*last, |_| {
                clap::Command::new(*last)
                    .hide(true)
                    .disable_help_flag(true)
                    .arg(
                        clap::Arg::new("removed_command_arguments")
                            .num_args(0..)
                            .trailing_var_arg(true)
                            .allow_hyphen_values(true),
                    )
            }),
            [first, rest @ ..] => command.mut_subcommand(*first, |sub| hide_at(sub, rest)),
        }
    }
    for path in removed_subcommands() {
        command = hide_at(command, path);
    }
    for (path, id) in removed_flags() {
        fn hide_flag(command: clap::Command, path: &[&str], id: &str) -> clap::Command {
            match path {
                [] => command.mut_arg(id, |arg| arg.hide(true)),
                [first, rest @ ..] => {
                    command.mut_subcommand(*first, |sub| hide_flag(sub, rest, id))
                }
            }
        }
        command = hide_flag(command, path, id);
    }
    if !crate::host_options::mcp_public_server() {
        // On this host `mcp-server` is the session-bound driver helper, not a command a person runs.
        command = command.mut_subcommand("mcp-server", |sub| {
            sub.hide(true).about(
                "Internal driver helper: the stdio MCP gateway bound to one live session (`--session-id`). Not a public MCP server (contract R32); hidden from help.",
            )
        });
    }
    command
}

/// Refuse what a host option removed ([`removed_subcommands`], [`removed_flags`]) the way clap
/// refuses an item that is not in the grammar. `command` is the command `matches` came from.
pub fn reject_removed_items(
    matches: &clap::ArgMatches,
    command: &clap::Command,
) -> Result<(), clap::Error> {
    // The error is raised on the command that owns the removed item, so its usage line is the
    // one clap would print for an unknown subcommand or flag there.
    let refuse = |owner: &[&str], kind: clap::error::ErrorKind, text: String| {
        let mut owning = command.clone();
        for segment in owner {
            match owning.find_subcommand(segment) {
                Some(sub) => owning = sub.clone(),
                None => break,
            }
        }
        Err(owning.error(kind, text))
    };
    for path in removed_subcommands() {
        let mut current = matches;
        let mut present = true;
        for segment in path {
            match current.subcommand() {
                Some((name, sub)) if name == *segment => current = sub,
                _ => {
                    present = false;
                    break;
                }
            }
        }
        if present {
            return refuse(
                &path[..path.len().saturating_sub(1)],
                clap::error::ErrorKind::InvalidSubcommand,
                format!(
                    "unrecognized subcommand '{}'",
                    path.last().copied().unwrap_or_default()
                ),
            );
        }
    }
    for (path, id) in removed_flags() {
        let mut current = matches;
        let mut present = true;
        for segment in path {
            match current.subcommand() {
                Some((name, sub)) if name == *segment => current = sub,
                _ => {
                    present = false;
                    break;
                }
            }
        }
        if present
            && matches!(current.try_contains_id(id), Ok(true))
            && current.value_source(id) == Some(clap::parser::ValueSource::CommandLine)
        {
            return refuse(
                path,
                clap::error::ErrorKind::UnknownArgument,
                format!("unexpected argument '--{}' found", id.replace('_', "-")),
            );
        }
    }
    Ok(())
}

/// Parse `args` through [`localized_command`] and refuse what the host's options removed.
pub fn try_cli_matches<I, T>(args: I) -> Result<clap::ArgMatches, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let command = localized_command();
    let matches = command.clone().try_get_matches_from(args)?;
    reject_removed_items(&matches, &command)?;
    Ok(matches)
}

/// The command line of a bare launch (flags only, no subcommand), localized like
/// [`localized_command`]. Parse [`LaunchCli`] through it (`LaunchCli::from_arg_matches`), not
/// through the bare derive, so its help names the host.
pub fn localized_launch_command() -> clap::Command {
    localize_command(<LaunchCli as clap::CommandFactory>::command())
        .version(crate::host_identity::version())
}

fn localize_text(text: &str) -> String {
    text.replace("{app}", crate::host_identity::app())
        .replace("{APP_NAME}", rightkit_agent_config::app_name())
        .replace("{ENV_PREFIX}", rightkit_agent_config::env_prefix())
        .replace("{STATE_DIR}", rightkit_agent_config::state_dir_name())
}

fn localize_command(command: clap::Command) -> clap::Command {
    let mut command = command;
    if let Some(text) = command.get_about().map(ToString::to_string) {
        command = command.about(localize_text(&text));
    }
    if let Some(text) = command.get_long_about().map(ToString::to_string) {
        command = command.long_about(localize_text(&text));
    }
    if let Some(text) = command.get_before_help().map(ToString::to_string) {
        command = command.before_help(localize_text(&text));
    }
    if let Some(text) = command.get_after_help().map(ToString::to_string) {
        command = command.after_help(localize_text(&text));
    }
    if let Some(text) = command.get_after_long_help().map(ToString::to_string) {
        command = command.after_long_help(localize_text(&text));
    }
    command
        .mut_args(|arg| {
            let help = arg.get_help().map(ToString::to_string);
            let long_help = arg.get_long_help().map(ToString::to_string);
            let arg = match help {
                Some(text) => arg.help(localize_text(&text)),
                None => arg,
            };
            match long_help {
                Some(text) => arg.long_help(localize_text(&text)),
                None => arg,
            }
        })
        .mut_subcommands(localize_command)
}
