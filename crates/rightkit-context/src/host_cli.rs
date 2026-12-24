//! The command line of a host app that ships its own `membrane` program: the same commands as
//! [`crate::cli`], except that what only the operator may do refuses here, and the store's
//! `purge`, `review`, `preferences` and `mine` commands are part of the tree.
//! [`crate::dispatch::run_host`] runs it. The host passes the help text that names it.

use crate::cli::{
    AdaptMineArgs, AdaptMineSessionArgs, AdaptObserveArgs, AdaptRecallArgs, AdaptStatusArgs,
    AdaptTasteReviewArgs, BlueprintArgs, ContextCommand, DeleteArgs, HistoryArgs, HookArgs,
    InitArgs, LedgerCommand, PurgeArgs, PushArgs, PushCommand, RawArgs, ReceiptsCommand,
    SearchArgs, StatusArgs, TranscriptCommand, WhereArgs,
};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use std::ffi::OsString;

/// The help text a host names itself in.
#[derive(Clone, Copy, Debug)]
pub struct HostHelp {
    /// What the program is, at the top of `--help`.
    pub about: &'static str,
    /// What `--version` prints.
    pub version: &'static str,
    /// The line for `suppress`, `resume`, `apply`, `adjudicate-taste` and `import`.
    pub operator_only: &'static str,
    /// The line for `receipts`.
    pub receipts: &'static str,
    /// The line for `serve`.
    pub serve: &'static str,
}

#[derive(Debug, Parser)]
#[command(
    name = "membrane",
    bin_name = "membrane",
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Context for an agent.
    Context {
        #[command(subcommand)]
        command: ContextCommand,
    },
    /// Durable memory: `push`, `search`, `delete`, plus the maintenance commands.
    Memory {
        #[command(subcommand)]
        command: MemoryCommand,
    },
    /// Search or erase the indexed ChatGPT, Codex and Claude Code history: `search <text>`, `status`, `erase`.
    History(HistoryArgs),
    /// Adapt: observe executions, recall Taste, apply reviewed manifests, and review Taste.
    Adapt {
        #[command(subcommand)]
        command: AdaptCommand,
    },
    /// Append committed session events to a session's transcript, behind a cursor.
    Transcript {
        #[command(subcommand)]
        command: TranscriptCommand,
    },
    /// Registered documents: `register <path>`, `search <text>`, `outline <path>`, `read --source-ref <ref>`.
    Ledger {
        #[command(subcommand)]
        command: LedgerCommand,
    },
    /// Push reduction: run the prose compressor on a file and report what it did.
    Push {
        #[command(subcommand)]
        command: PushCommand,
    },
    /// Query the Blueprint graph of the current repository.
    Blueprint(BlueprintArgs),
    /// Report what Membrane is doing.
    Status(StatusArgs),
    /// Print the path of the running `membrane` binary, with its version (`membrane.where.v1`).
    Where(WhereArgs),
    /// Answer one agent hook event: payload on stdin, reply on stdout. Always exits 0.
    Hook(HookArgs),
    /// Delivery receipts for hook context: `confirm` and `list`.
    Receipts {
        #[command(subcommand)]
        command: ReceiptsCommand,
    },
    /// Run the resident for the host app.
    Serve,
    /// Enroll a repository in the registry that Blueprint and context pulls authorize against.
    Init(InitArgs),
}

#[derive(Debug, Subcommand)]
pub enum MemoryCommand {
    /// Store text as a durable memory, optionally named, scoped, tiered and keyworded.
    Push(PushArgs),
    /// Search memories by text, within tiers and a scope chain or a repository's scope.
    Search(SearchArgs),
    /// Delete one memory by id.
    Delete(DeleteArgs),
    /// Erase the whole memory store, its event ledger, partitions, backups and set-aside files.
    /// Without `--confirm` it only lists what would go. Never run by an uninstaller.
    Purge(PurgeArgs),
    /// `approve`, `reject` and `retry` are operator-only and refuse here; the other review
    /// commands run against the store.
    Review(RawArgs),
    /// Operator-only: refuses here.
    Suppress(RawArgs),
    /// Operator-only: refuses here.
    Resume(RawArgs),
    /// A durable-memory maintenance command (`list`, `get`, `recall`, `put`, `export`, ...),
    /// run in process against the store: `membrane memory <command> [args...]`. `list --json`,
    /// `get <id> --json`, `scopes` and `info` answer as versioned documents.
    #[command(external_subcommand)]
    Durable(Vec<String>),
}

#[derive(Debug, Subcommand)]
pub enum AdaptCommand {
    /// Record one observation: an `AdaptObservationRequestV1` JSON document (`membrane.adapt.observe.v1`).
    Observe(AdaptObserveArgs),
    /// Recall the active Taste records for a query (`membrane.adapt.recall.v1`).
    Recall(AdaptRecallArgs),
    /// Operator-only: refuses here.
    Apply(RawArgs),
    /// Build a pending Taste manifest from native mine output (`membrane.adapt.taste_review.v1`).
    TasteReview(AdaptTasteReviewArgs),
    /// Live Adapt progress for a scope (`membrane.adapt.status.v1`).
    Status(AdaptStatusArgs),
    /// Operator-only: refuses here.
    AdjudicateTaste(RawArgs),
    /// Operator-only: refuses here.
    Import(RawArgs),
    /// `edit`, `narrow` and `delete` are operator-only and refuse here.
    Preferences(RawArgs),
    /// Mine transcript files for Taste and Insights evidence, report only (`membrane.adapt.mine.v1`).
    Mine(AdaptMineArgs),
    /// Mine committed session transcripts from the store, report only (`membrane.adapt.mine_session.v1`).
    MineSession(AdaptMineSessionArgs),
}

/// The command tree with the host's help text in place.
fn command_tree(help: &HostHelp) -> clap::Command {
    let help = *help;
    <Cli as CommandFactory>::command()
        .about(help.about)
        .version(help.version)
        .mut_subcommand("memory", |memory| {
            memory
                .mut_subcommand("suppress", |c| c.about(help.operator_only))
                .mut_subcommand("resume", |c| c.about(help.operator_only))
        })
        .mut_subcommand("adapt", |adapt| {
            adapt
                .mut_subcommand("apply", |c| c.about(help.operator_only))
                .mut_subcommand("adjudicate-taste", |c| c.about(help.operator_only))
                .mut_subcommand("import", |c| c.about(help.operator_only))
        })
        .mut_subcommand("receipts", |c| c.about(help.receipts))
        .mut_subcommand("serve", |c| c.about(help.serve))
}

/// Parse a command line. Argument zero is the program name.
pub fn parse<I, T>(args: I, help: &HostHelp) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let mut tree = command_tree(help);
    let mut matches = tree.try_get_matches_from_mut(args)?;
    <Cli as FromArgMatches>::from_arg_matches_mut(&mut matches)
        .map_err(|error| error.format(&mut tree))
}
