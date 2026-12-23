//! One bounded run of the person's own command-line agent (feature `cli-run`): where the program is,
//! the launch preset with every tool off or with one server's tools only, a private scratch folder,
//! and the answer. What the run is asked, and what the person is told when it fails, are the host's.
//! The process is `rightkit-llm`'s `CliProvider`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use rightkit_llm::provider::cli::CliSpec;
use rightkit_llm::provider::cli::{resolve_program, CliError, CliProvider, UsageReport};
use rightkit_llm::ChatRequest;
use serde_json::{json, Value};

use crate::claude_cli;
use crate::routes::{NOT_INSTALLED_CODE, NOT_SIGNED_IN_CODE};
use crate::{now_ms, TaskError};

const CODEX_FEATURES_OFF: [&str; 8] = [
    "shell_tool",
    "unified_exec",
    "view_image",
    "apps",
    "plugins",
    "browser_use",
    "computer_use",
    "multi_agent",
];
const NO_PROJECT_FILES: (&str, &str) = ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1");

/// What the host says for each way the program can fail.
pub struct CliWords {
    pub not_installed: &'static str,
    pub not_signed_in: &'static str,
    pub timed_out: &'static str,
    pub output_too_large: &'static str,
}

pub fn map_cli(words: &CliWords, error: CliError) -> TaskError {
    match &error {
        CliError::NotInstalled { .. } => TaskError::new(NOT_INSTALLED_CODE, words.not_installed),
        CliError::NotSignedIn { .. } => TaskError::new(NOT_SIGNED_IN_CODE, words.not_signed_in),
        CliError::Timeout { .. } | CliError::IdleTimeout { .. } => {
            TaskError::new("agent_timed_out", words.timed_out)
        }
        CliError::OutputTooLarge { .. } => {
            TaskError::new("agent_output_too_large", words.output_too_large)
        }
        other => TaskError::new("agent_failed", other.to_string()),
    }
}

/// Why no Claude Code program was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unresolved {
    /// A configured path is not an absolute path to an executable file; nothing else is tried.
    ConfiguredNotExecutable,
    NotFound,
}

/// The configured program when there is one, else the usual install places, else `search_path`.
pub fn resolve_claude(
    configured: Option<&str>,
    home: &Path,
    appdata: Option<&OsStr>,
    search_path: Option<&OsStr>,
) -> Result<PathBuf, Unresolved> {
    if let Some(configured) = configured.map(str::trim).filter(|path| !path.is_empty()) {
        let path = PathBuf::from(configured);
        return if path.is_absolute() && claude_cli::is_executable_file(&path) {
            Ok(path)
        } else {
            Err(Unresolved::ConfiguredNotExecutable)
        };
    }
    let (candidates, names) = claude_cli::claude_candidates(home, appdata);
    if let Some(found) = claude_cli::first_executable(candidates) {
        return Ok(found);
    }
    search_path
        .and_then(|path| names.iter().find_map(|name| resolve_program(name, path)))
        .ok_or(Unresolved::NotFound)
}

pub fn resolve_codex(
    home: &Path,
    appdata: Option<&OsStr>,
    search_path: Option<&OsStr>,
) -> Option<PathBuf> {
    let (candidates, name) = claude_cli::codex_candidates(home, appdata);
    claude_cli::first_executable(candidates)
        .or_else(|| search_path.and_then(|path| resolve_program(name, path)))
}

fn all_args(spec: &CliSpec) -> Vec<&str> {
    spec.args
        .iter()
        .chain(spec.model_args.iter())
        .map(String::as_str)
        .collect()
}

fn widen(spec: &mut CliSpec) {
    if let Some(path) = claude_cli::widened_path(&spec.program) {
        spec.env_set.push(("PATH".into(), path));
    }
}

/// Claude Code with every tool off. `None` when the preset no longer turns them off.
pub fn answer_only_spec(program: PathBuf) -> Option<CliSpec> {
    let mut spec = CliSpec::claude_code(program);
    if !claude_cli::tools_are_off_args(&all_args(&spec)) {
        return None;
    }
    spec.env_set
        .push((NO_PROJECT_FILES.0.into(), NO_PROJECT_FILES.1.into()));
    Some(spec)
}

/// Codex with its own tools off.
pub fn codex_no_tools_spec(program: PathBuf) -> CliSpec {
    let mut spec = CliSpec::codex_exec(program);
    let off = CODEX_FEATURES_OFF
        .iter()
        .flat_map(|feature| ["--disable".to_string(), feature.to_string()]);
    spec.args.splice(1..1, off);
    spec
}

/// Claude Code with exactly the tools `tools` of the MCP server `server` named in `config`, and
/// built-in tools off. `None` when the arguments do not keep it that way.
pub fn tool_server_spec<'a>(
    program: PathBuf,
    config: &Path,
    server: &str,
    tools: impl Iterator<Item = &'a str>,
    wall: Duration,
) -> Option<CliSpec> {
    let allowed = tools
        .map(|name| format!("mcp__{server}__{name}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut spec = CliSpec::claude_code(program);
    claude_cli::strip_disallow_all(&mut spec.args);
    let config_arg = config.to_string_lossy().into_owned();
    spec.args.extend(
        [
            "--mcp-config",
            config_arg.as_str(),
            "--allowedTools",
            allowed.as_str(),
            "--output-format",
            "json",
        ]
        .map(String::from),
    );
    if !claude_cli::only_server_tools_args(&all_args(&spec), config, server) {
        return None;
    }
    widen(&mut spec);
    spec.env_set
        .push((NO_PROJECT_FILES.0.into(), NO_PROJECT_FILES.1.into()));
    spec.limits.wall_timeout = wall;
    spec.limits.idle_timeout = wall;
    Some(spec)
}

fn remove_whole(path: &Path) -> std::io::Result<()> {
    let report = rightkit_fs::remove_tree(path, &rightkit_fs::RemoveOptions::new())
        .map_err(std::io::Error::from)?;
    if report.retained > 0 {
        return Err(std::io::Error::other(format!(
            "{} entries could not be removed",
            report.retained
        )));
    }
    Ok(())
}

/// A private folder for one run under `root`, removed on drop. Folders a dead run left are swept
/// first. `removed` hears how the removal went.
pub struct RunScratch {
    dir: PathBuf,
    removed: fn(std::io::Result<()>),
}

impl RunScratch {
    pub fn create(root: &Path, removed: fn(std::io::Result<()>)) -> Result<RunScratch, TaskError> {
        let dir = root.join(format!("run-{}-{}", std::process::id(), now_ms()));
        let made = rightkit_fs::ensure_private_dir(root)
            .and_then(|_| {
                claude_cli::sweep_stale_runs(root);
                rightkit_fs::ensure_private_dir(&dir)
            })
            .map_err(|e| TaskError::new("agent_failed", format!("scratch folder: {e}")));
        made.map(|_| RunScratch { dir, removed })
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for RunScratch {
    fn drop(&mut self) {
        (self.removed)(remove_whole(&self.dir));
    }
}

/// A finished run: its text, the usage the program reported (or `null`) and its cost (or `null`).
pub struct RunAnswer {
    pub text: String,
    pub usage: Value,
    pub cost_usd: Value,
}

/// A run ready to start.
pub struct PreparedRun {
    provider: CliProvider,
    request: ChatRequest,
}

impl PreparedRun {
    pub fn new(
        spec: CliSpec,
        scratch: &Path,
        words: &CliWords,
        system: &str,
        prompt: &str,
        model: &str,
    ) -> Result<PreparedRun, TaskError> {
        let provider = CliProvider::new(spec, scratch).map_err(|e| map_cli(words, e))?;
        let request = ChatRequest::simple(model.to_string(), system, prompt);
        Ok(PreparedRun { provider, request })
    }

    pub fn complete(&self, words: &CliWords) -> Result<RunAnswer, TaskError> {
        let done = self
            .provider
            .complete_detailed(&self.request)
            .map_err(|e| map_cli(words, e))?;
        let usage = match done.usage {
            UsageReport::Known(u) => json!({
                "input": u.input_tokens,
                "output": u.output_tokens,
                "cache_read": u.cache_read_tokens,
                "cache_write": u.cache_write_tokens,
            }),
            UsageReport::Unknown => Value::Null,
        };
        Ok(RunAnswer {
            text: done.response.text(),
            usage,
            cost_usd: json!(done.reported_cost_usd),
        })
    }
}

/// One run of `spec` in its own scratch folder under `root`.
pub fn run_once(
    mut spec: CliSpec,
    root: &Path,
    removed: fn(std::io::Result<()>),
    words: &CliWords,
    system: &str,
    prompt: &str,
    model: &str,
) -> Result<RunAnswer, TaskError> {
    widen(&mut spec);
    let scratch = RunScratch::create(root, removed)?;
    PreparedRun::new(spec, scratch.path(), words, system, prompt, model)?.complete(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program() -> PathBuf {
        std::env::temp_dir().join("claude")
    }

    #[test]
    fn a_configured_path_that_is_not_executable_is_refused_without_a_search() {
        let found = resolve_claude(Some("relative/claude"), &std::env::temp_dir(), None, None);
        assert_eq!(found, Err(Unresolved::ConfiguredNotExecutable));
    }

    #[test]
    fn a_tool_run_names_only_the_servers_tools() {
        let config = std::env::temp_dir().join("mcp.json");
        let spec = tool_server_spec(
            program(),
            &config,
            "host",
            ["a", "b"].into_iter(),
            Duration::from_secs(5),
        )
        .unwrap();
        let args = all_args(&spec);
        assert!(args.contains(&"mcp__host__a,mcp__host__b"));
        assert_eq!(spec.limits.wall_timeout, Duration::from_secs(5));
    }

    #[test]
    fn an_answer_only_run_has_every_tool_off() {
        assert!(answer_only_spec(program()).is_some());
    }
}
