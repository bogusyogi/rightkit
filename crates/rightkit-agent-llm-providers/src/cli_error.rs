//! Failures of a command-line route. Lives beside [`LlmError`], which carries it.

use std::path::PathBuf;
use std::time::Duration;

use crate::error::LlmError;
use crate::types::Spend;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    Stdout,
    Stderr,
}

/// Typed failures of a CLI route. Messages carry stderr only truncated and
/// redacted.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CliError {
    /// The spec is unusable (relative program, credential-like env name, ...).
    InvalidSpec(String),
    /// The request cannot be served by a text-only CLI route.
    InvalidRequest(String),
    /// Tool use, forced-tool output or another unsupported capability.
    Unsupported(String),
    /// The program does not exist or is not executable.
    NotInstalled { program: PathBuf },
    /// The tool reported that it is not signed in.
    NotSignedIn { detail: String },
    /// The caller cancelled the run through a `CancelHandle`; the process tree was
    /// killed. Not a failover trigger: the caller asked for the stop.
    Cancelled,
    /// Wall-clock timeout; the tree was killed.
    Timeout { after: Duration },
    /// No output for the idle timeout; the tree was killed.
    IdleTimeout { after: Duration },
    /// A stream exceeded its byte cap; the tree was killed.
    OutputTooLarge { stream: StreamKind, limit: usize },
    /// Output was not valid UTF-8 / JSON or lacked the expected field.
    BadOutput(String),
    /// The tool exited non-zero.
    NonZeroExit { code: Option<i32>, stderr: String },
    /// The tool's JSON said the run failed although it exited zero.
    ToolReportedError { message: String },
    /// The OS refused to start the child.
    Spawn(String),
    /// A bound was hit and the process tree could not be confirmed dead.
    Kill(String),
}

impl CliError {
    /// Whether another route could plausibly succeed.
    pub fn is_failover_trigger(&self) -> bool {
        !matches!(
            self,
            CliError::InvalidSpec(_)
                | CliError::InvalidRequest(_)
                | CliError::Unsupported(_)
                | CliError::Cancelled
        )
    }
}

impl CliError {
    /// Spend state of a run that ended with this error. Nothing was run for a spec, request,
    /// capability, install, sign-in or spawn problem; after the tool started, the tool's own
    /// token use is unknown (and the route is subscription-metered, so no per-token price
    /// applies either way).
    pub fn spend(&self) -> Spend {
        match self {
            CliError::InvalidSpec(_)
            | CliError::InvalidRequest(_)
            | CliError::Unsupported(_)
            | CliError::NotInstalled { .. }
            | CliError::NotSignedIn { .. }
            | CliError::Spawn(_) => Spend::NotSpent,
            _ => Spend::Unknown,
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CliError::InvalidSpec(m) => write!(f, "invalid CLI spec: {m}"),
            CliError::InvalidRequest(m) => write!(f, "invalid CLI request: {m}"),
            CliError::Unsupported(m) => write!(f, "unsupported by CLI route: {m}"),
            CliError::NotInstalled { program } => {
                write!(f, "CLI not installed: {}", program.display())
            }
            CliError::NotSignedIn { detail } => write!(f, "CLI not signed in: {detail}"),
            CliError::Cancelled => write!(f, "CLI call was cancelled"),
            CliError::Timeout { after } => write!(f, "CLI timed out after {after:?}"),
            CliError::IdleTimeout { after } => write!(f, "CLI produced no output for {after:?}"),
            CliError::OutputTooLarge { stream, limit } => {
                write!(f, "CLI {stream:?} exceeded {limit} bytes")
            }
            CliError::BadOutput(m) => write!(f, "CLI output unusable: {m}"),
            CliError::NonZeroExit { code, stderr } => match code {
                Some(c) => write!(f, "CLI exited with status {c}: {stderr}"),
                None => write!(f, "CLI terminated by signal: {stderr}"),
            },
            CliError::ToolReportedError { message } => {
                write!(f, "CLI reported an error: {message}")
            }
            CliError::Spawn(m) => write!(f, "CLI could not start: {m}"),
            CliError::Kill(m) => write!(f, "CLI process tree not confirmed dead: {m}"),
        }
    }
}

impl std::error::Error for CliError {}

impl From<CliError> for LlmError {
    fn from(e: CliError) -> Self {
        LlmError::Cli(e)
    }
}
