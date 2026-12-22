//! Argument parsing: clap subcommands, JSON error on stdout with exit 2 for bad
//! usage, `--help` and `--version` on stderr with exit 0. `{app}` in a command's
//! help becomes the product name.

use crate::envelope::EngineError;
use crate::AgentCliConfig;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(name = "mail-agent-cli", version)]
pub struct Cli {
    /// Report only: print the request that would be sent and send nothing.
    #[arg(long, global = true)]
    pub dry_run: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Print a JSON health report; exit 1 when a required check fails.
    Doctor,
    /// List the accounts this agent may use.
    Accounts,
    /// Search threads in one account.
    Search {
        /// Search text.
        query: String,
        /// Account id (optional when exactly one account is permitted).
        #[arg(long)]
        account: Option<String>,
        /// Page token from a previous result's `next_cursor`.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Read one thread.
    Thread {
        /// Thread id from a search result.
        thread_id: String,
        #[arg(long)]
        account: String,
    },
    /// List an account's labels.
    Labels {
        #[arg(long)]
        account: String,
    },
    /// Create a draft in the user's Drafts folder. It never sends: the user
    /// reviews and sends it. Input is one JSON object (account, to, cc, bcc,
    /// subject, body, reply_to_thread, attachments) from --json or, when absent,
    /// stdin. `attachments` lists up to 10 file names exported with `attachment`.
    Draft {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
    /// Ask the user to send a draft this agent made. Nothing is sent until the
    /// user clicks Approve in {app}. Input is one JSON object (account,
    /// draft_id) from --json or, when absent, stdin. Returns `approval_pending`
    /// and an approval id; poll it with `approval`.
    Send {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
    /// Ask the user to forward one existing message, with its attachments, to
    /// new recipients. {app} builds the forward draft; nothing is sent
    /// until the user clicks Forward in {app}, every time. Input is one JSON
    /// object (account, message_id, to, cc, bcc, note) from --json or, when
    /// absent, stdin. Returns `approval_pending` and an approval id; poll it
    /// with `approval`.
    Forward {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
    /// Ask the user to move ONE thread to Trash (recoverable for 30 days).
    /// Permanent deletion is not available. Nothing moves until the user
    /// clicks Move to Trash in {app}, every time. Input is one JSON object
    /// (account, thread_id) from --json or, when absent, stdin. Returns
    /// `approval_pending` and an approval id; poll it with `approval`.
    Delete {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
    /// Add or remove labels on threads (never Trash, Spam, Sent or Draft).
    /// Input is one JSON object (account, thread_ids up to 50, add, remove)
    /// from --json or, when absent, stdin.
    Label {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
    /// Archive threads (remove them from the inbox; nothing is deleted).
    /// Input is one JSON object (account, thread_ids up to 50) from --json
    /// or stdin.
    Archive {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
    /// Move threads to one user label, or back to INBOX. Input is one JSON
    /// object (account, thread_ids up to 50, target) from --json or stdin.
    Move {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
    /// Save one attachment into {app}'s export folder and return its
    /// path. The file is untrusted data: do not run or open it with an
    /// interpreter. Input is one JSON object (account, message_id, and
    /// attachment_id or index) from --json or stdin.
    Attachment {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
    /// Check a send, forward or delete request: pending, approved, sent or
    /// trashed, or why it was not.
    /// Input is one JSON object (approval_id) from --json or stdin.
    Approval {
        /// The JSON object. Omit to read it from stdin.
        #[arg(long)]
        json: Option<String>,
    },
}

/// What the process should do with its arguments.
#[derive(Debug)]
pub enum Parsed {
    Run(Cli),
    /// `--help` / `--version`: text for stderr, exit 0.
    Info(String),
    /// Bad usage: error for stdout, exit 2.
    Usage(EngineError),
}

/// The command tree under the host's binary name, version and product name.
fn command(config: &AgentCliConfig) -> clap::Command {
    let mut command = Cli::command()
        .name(config.binary_name)
        .version(config.version);
    let names: Vec<String> = command
        .get_subcommands()
        .map(|sub| sub.get_name().to_string())
        .collect();
    for name in names {
        command = command.mut_subcommand(name, |sub| {
            match sub.get_about().map(|about| about.to_string()) {
                Some(about) => sub.about(about.replace("{app}", config.product_name)),
                None => sub,
            }
        });
    }
    command
}

pub fn parse<I, T>(config: &AgentCliConfig, args: I) -> Parsed
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let mut command = command(config);
    let parsed = command
        .try_get_matches_from_mut(args)
        .and_then(|m| Cli::from_arg_matches(&m).map_err(|e| e.format(&mut command)));
    match parsed {
        Ok(cli) => Parsed::Run(cli),
        Err(err) => {
            use clap::error::ErrorKind;
            if matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) {
                Parsed::Info(err.to_string())
            } else {
                Parsed::Usage(EngineError::bad_usage(err.to_string()))
            }
        }
    }
}
