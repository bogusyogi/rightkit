use super::*;

/// Interactive prompt shown before each turn: `{app}> `.
pub(in super::super) fn prompt() -> String {
    format!("{}> ", crate::host_identity::app())
}

/// Banner printed once at session start.
pub(in super::super) fn print_banner() {
    println!(
        "{} interactive session. Type a prompt and press Enter.",
        rightkit_agent_config::app_name()
    );
    println!("Type /quit or press Ctrl+D (EOF) to exit.");
}

/// Build a one-shot [`RunArgs`] for a single interactive turn. Provider is
/// resolved once per session from the merged config (same order as
/// `{app} serve`: configured route for the default model, then keyed
/// hosted provider) so a bare session behaves identically to every other
/// entry point instead of hardcoding `openrouter`. The selected
/// repository root is carried on `RunArgs.workspace` so session
/// admission, tool scope, and the canonical Membrane caller all see the
/// selected repository instead of re-deriving scope from the
/// process-global current directory.
pub(in super::super) fn build_turn_args(
    prompt: String,
    session_id: &str,
    provider: &str,
    model: Option<&str>,
    workspace: Option<String>,
    effort: Option<String>,
    silent: bool,
) -> super::super::RunArgs {
    super::super::RunArgs {
        prompt,
        print: false,
        // The line-oriented REPL fallback owns stdout and needs the
        // streamed Text projection. The Ratatui TUI owns the viewport and
        // renders turn events from the durable event stream instead, so a
        // raw print path would corrupt the frame wherever the cursor sat.
        output_format: if silent {
            super::super::OutputFormat::Silent
        } else {
            super::super::OutputFormat::Text
        },
        json_event: false,
        model: model.map(|m| m.to_string()),
        provider: (!provider.is_empty()).then(|| provider.to_string()),
        effort,
        workspace,
        permission_mode: None,
        stream_json: false,
        exit_on_error: false,
        max_turns: None,
        allowed_tools: Vec::new(),
        disallowed_tools: Vec::new(),
        toolset: None,
        own_toolset: None,
        // `--yolo` names both the mode and the trust, as in `run --yolo`: the chat then works
        // in the folder it was started in, not in a worktree the screen never mentions.
        trust_workspace: LAUNCH_YOLO.load(std::sync::atomic::Ordering::Relaxed),
        max_budget_usd: None,
        bare: false,
        safe_mode: false,
        system_prompt: None,
        system_prompt_file: None,
        append_system_prompt: super::super::LAUNCH_PRESET_SYSTEM_PROMPT.get().cloned(),
        append_system_prompt_file: None,
        mcp_config: None,
        session_id: Some(session_id.to_string()),
        add_dir: Vec::new(),
        input_format: super::super::InputFormat::Text,
        output_schema: None,
        image: Vec::new(),
        ephemeral: false,
        output_last_message: None,
        color: crate::cli::CliColor::Auto,
        tools: super::super::LAUNCH_TOOL_FILTERS
            .get()
            .map(|f| f.tools.clone())
            .unwrap_or_default(),
        exclude_tools: super::super::LAUNCH_TOOL_FILTERS
            .get()
            .map(|f| f.exclude_tools.clone())
            .unwrap_or_default(),
        no_mcp: super::super::LAUNCH_TOOL_FILTERS
            .get()
            .is_some_and(|f| f.no_mcp),
        unattended: false,
        approval_callback: false,
    }
}

/// True when the TUI was launched outside any project: the user's home
/// folder or a filesystem root. Everywhere else it opens straight in.
pub(in super::super) fn launch_needs_project_home() -> bool {
    let Ok(cwd) = std::env::current_dir() else {
        return true;
    };
    let cwd = cwd.canonicalize().unwrap_or(cwd);
    if cwd.parent().is_none() {
        return true;
    }
    ["USERPROFILE", "HOME"]
        .iter()
        .filter_map(std::env::var_os)
        .map(std::path::PathBuf::from)
        .any(|home| home.canonicalize().unwrap_or(home) == cwd)
}

/// KRN defect #4: the single place that drives InlineHost's context
/// warm-up (`super::InlineHost::warm`) and publishes truthful readiness
/// for it. Used both by the background warm-up kicked off at TUI start
/// and by each turn's pre-admission wait, so both paths report the
/// same states and share the same underlying single-flight cache
/// (`inline_host_init`) -- a turn that starts after warm-up already
/// succeeded observes `Ready` immediately instead of re-driving a slow
/// native connect.
pub(in super::super) async fn ensure_inline_context_ready(
    readiness_tx: &tokio::sync::watch::Sender<crate::tui_host::HostReadiness>,
) -> Result<(), String> {
    let mut degraded: Option<String> = None;
    let result = publish_context_readiness(readiness_tx, async {
        crate::main_runtime::InlineHost::warm()
            .await
            .map(|reason| degraded = reason)
    })
    .await;
    if result.is_ok() {
        if let Some(reason) = degraded {
            readiness_tx.send_replace(crate::tui_host::HostReadiness::Degraded { reason });
        }
    }
    result
}

pub(in super::super) async fn publish_context_readiness(
    readiness_tx: &tokio::sync::watch::Sender<crate::tui_host::HostReadiness>,
    warm: impl std::future::Future<Output = Result<(), String>>,
) -> Result<(), String> {
    // Warm-up can finish while picker setup is still running, before
    // the TUI subscribes. `send` discards updates with no receivers.
    readiness_tx.send_replace(crate::tui_host::HostReadiness::StartingContext);
    match warm.await {
        Ok(()) => {
            readiness_tx.send_replace(crate::tui_host::HostReadiness::Ready);
            Ok(())
        }
        Err(error) => {
            readiness_tx.send_replace(crate::tui_host::HostReadiness::Failed {
                message: error.clone(),
            });
            Err(error)
        }
    }
}

/// One resolved input line from the REPL loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum ReplLine {
    /// A non-empty prompt to submit to the engine.
    Prompt(String),
    /// Blank line — re-prompt without submitting a turn.
    Blank,
    /// `/quit` (or equivalent) — exit the loop.
    Quit,
    /// EOF (Ctrl+D / closed stdin) — exit the loop.
    Eof,
    /// `/model <model-id>` — queue a model switch for the *next* turn
    /// boundary (13a). Does not itself submit a turn.
    ModelSwitch(String),
    /// `/repo [path]` — select the repository root turns run against.
    /// Empty argument shows the current selection.
    RepoSelect(String),
    /// `/effort <level>` — queue a reasoning-effort value for the *next*
    /// turn. Does not itself submit a turn.
    EffortSelect(String),
    /// `/clear` or `/new` — start a fresh chat; the old one stays in history.
    NewChat,
    /// A command only the terminal UI runs. It is answered, never sent to the model as text.
    TerminalOnly(String),
}

/// Pure classifier for one raw line read from stdin. Split out from the
/// I/O loop so the exit/quit/blank/prompt branching is unit-testable
/// without a real stdin.
///
/// This used to hand-match `/quit`/`/exit`/`/q` and hand-parse
/// `/model <id>` as REPL-local literals (CR-24: the exact defect where
/// `/model` here and `session set --model` on the CLI were two
/// implementations that could disagree). Both now resolve through
/// [`crate::cli::command_registry::CommandRouter`], the same registry
/// the CLI and `/help` render from, so there is exactly one place that
/// knows a line typed `/q` means `/quit`.
pub(in super::super) fn classify_line(raw: Option<&str>) -> ReplLine {
    let Some(raw) = raw else {
        return ReplLine::Eof;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ReplLine::Blank;
    }
    if !trimmed.starts_with('/') {
        return ReplLine::Prompt(trimmed.to_string());
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let head = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();

    let router = crate::cli::command_registry::CommandRouter;
    match router.resolve(head) {
        Some(name) if name == "/quit" => ReplLine::Quit,
        Some(name) if name == "/model" => {
            // Non-tty fallback only: bare `/model` falls through and is
            // submitted as a literal prompt so it is visibly re-prompted
            // rather than silently swallowed. The TTY/TUI path differs:
            // `EngineTurnHost::execute_command` honours
            // RendererHint::Picker there and presents the SHARED route
            // picker (`route_catalog`), then accepts `/model <n>`
            // or `/model <model-id>` via `resolve_model_selection`.
            if rest.is_empty() {
                ReplLine::Prompt(trimmed.to_string())
            } else {
                ReplLine::ModelSwitch(rest.to_string())
            }
        }
        Some(name) if name == "/repo" => ReplLine::RepoSelect(rest.to_string()),
        Some(name) if name == "/effort" => ReplLine::EffortSelect(rest.to_string()),
        Some(name) if name == "/clear" => ReplLine::NewChat,
        Some(name) => ReplLine::TerminalOnly(name),
        None => ReplLine::Prompt(trimmed.to_string()),
    }
}

/// Read one line of input, returning `None` on EOF. `rustyline`-free by
/// design — this is the minimal line-oriented REPL the lane spec calls
/// for, not a full editor/history TUI (follow-up scope).
pub(in super::super) fn read_line<R: std::io::BufRead>(
    reader: &mut R,
) -> std::io::Result<Option<String>> {
    let mut buf = String::new();
    let bytes_read = reader.read_line(&mut buf)?;
    if bytes_read == 0 {
        return Ok(None);
    }
    Ok(Some(buf))
}

// ── Repository scope selection (1C) ──────────────────────────────────

pub(in super::super) type SelectedRepository =
    rightkit_memory_client::backend::repository_scope::CanonicalRepositoryScope;

/// Initialize the selected repository from the launch directory. The cwd
/// is consulted ONCE here and only when the existing canonical
/// repository scope resolves; an unenrolled or unresolvable launch
/// directory starts with no repository selected (never a silently
/// enrolled home directory, never a direct-mode fallback).
pub(in super::super) fn resolve_launch_repository() -> Result<Option<SelectedRepository>, String> {
    let cwd = std::env::current_dir()
        .map_err(|error| format!("launch directory is unavailable: {error}"))?;
    resolve_repository(&cwd)
}

/// Resolve `root` to its registry binding. Enrolment is Pulse's concern;
/// The host never runs `membrane init`.
pub(in super::super) fn resolve_repository(
    root: &std::path::Path,
) -> Result<Option<SelectedRepository>, String> {
    use rightkit_memory_client::backend::repository_scope::resolve_canonical_repository_scope;
    resolve_canonical_repository_scope(root)
}

/// The selected canonical repository, else (D18: context unavailable runs
/// visibly degraded, never refused) the launch folder — except the home
/// folder or a filesystem root, which are never a workspace.
pub(in super::super) fn turn_workspace(
    selected: Option<String>,
    launch: Option<String>,
) -> Option<String> {
    selected.or_else(|| launch.filter(|root| is_workspace_candidate(std::path::Path::new(root))))
}

pub(in super::super) fn is_workspace_candidate(root: &std::path::Path) -> bool {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(std::path::PathBuf::from)
        .map(|home| home.canonicalize().unwrap_or(home));
    root.is_dir() && root.parent().is_some() && home.as_deref() != Some(root.as_path())
}

/// Set when this terminal UI was launched with `--yolo` (or a preset that means it).
static LAUNCH_YOLO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(in super::super) fn fresh_interactive_session_id() -> String {
    format!("interactive-{}", rightkit_agent_engine_protocol::uuid_v7())
}

#[derive(Debug, Clone)]
pub struct LaunchSession {
    pub id: String,
    pub workspace: Option<String>,
    pub(in super::super::super) provider: Option<String>,
    pub(in super::super::super) model: Option<String>,
    pub effort: Option<String>,
}

/// The session `--resume` or `--continue` names. With `within`, `--continue` takes the newest
/// session of that workspace only.
pub async fn resolve_launch_session(
    launch: &super::super::LaunchCli,
    within: Option<&str>,
) -> Result<Option<LaunchSession>, String> {
    if launch.resume.is_none() && !launch.continue_last {
        return Ok(None);
    }
    let rows = if super::super::service_host_explicitly_selected() {
        let provider = launch.provider.clone().unwrap_or_default();
        let host = EngineTurnHost::new(fresh_interactive_session_id(), provider, true, true);
        host.daemon_client().await?.list_sessions().await?
    } else {
        super::super::InlineHost::warm().await?;
        super::super::InlineHost::list_all_sessions().await?
    };
    let selected = if let Some(id) = launch.resume.as_deref() {
        rows.into_iter()
            .find(|row| row.get("id").and_then(serde_json::Value::as_str) == Some(id))
            .ok_or_else(|| format!("session {id} was not found"))?
    } else {
        rows.into_iter()
            .filter(|row| {
                row.get("parentSessionId")
                    .is_none_or(serde_json::Value::is_null)
            })
            .filter(|row| {
                !matches!(
                    row.get("status").and_then(serde_json::Value::as_str),
                    Some("archived" | "deleted")
                )
            })
            .filter(|row| within.is_none_or(|workspace| row_is_in_workspace(row, workspace)))
            .max_by_key(|row| {
                row.get("updatedAt")
                    .or_else(|| row.get("updated_at"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .ok_or_else(|| "no session is available to continue".to_string())?
    };
    let string = |key: &str| {
        selected
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let id = string("id").ok_or_else(|| "selected session has no id".to_string())?;
    Ok(Some(LaunchSession {
        id,
        workspace: string("workspaceRoot").or_else(|| string("workspace")),
        provider: string("providerId"),
        model: string("model"),
        effort: string("effort"),
    }))
}

pub(in super::super) fn row_is_in_workspace(row: &serde_json::Value, workspace: &str) -> bool {
    row.get("workspaceRoot")
        .or_else(|| row.get("workspace"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|root| crate::api::same_path(root, std::path::Path::new(workspace)))
}

pub async fn resolve_launch_route_state(
    launch: &super::super::LaunchCli,
    session: Option<&LaunchSession>,
) -> Result<(String, String), String> {
    let route = if let Some(requested) = launch.model.as_deref() {
        resolve_launch_route(requested).await?
    } else if let Some(model) = session.and_then(|row| row.model.as_deref()) {
        match session.and_then(|row| row.provider.as_deref()) {
            Some(provider) => (provider.to_string(), model.to_string()),
            None => resolve_launch_route(model).await?,
        }
    } else if let Some(route) = super::super::load_model_selection() {
        route
    } else if launch.prompt.is_some()
        || !super::super::load_current_merged_config()
            .model
            .default_model
            .trim()
            .is_empty()
    {
        let configured_model = super::super::load_current_merged_config()
            .model
            .default_model;
        if configured_model.trim().is_empty() {
            (
                super::super::resolve_default_provider_id_checked(
                    &super::super::load_current_merged_config(),
                )
                .unwrap_or_default(),
                String::new(),
            )
        } else {
            resolve_launch_route(configured_model.trim()).await?
        }
    } else {
        (
            super::super::resolve_default_provider_id_checked(
                &super::super::load_current_merged_config(),
            )
            .unwrap_or_default(),
            String::new(),
        )
    };
    let route = match launch.provider.as_deref() {
        Some(provider) if !route.1.is_empty() => {
            resolve_launch_route(&format!("{provider}{ROUTE_SELECTION_SEP}{}", route.1)).await?
        }
        Some(provider) => (provider.to_string(), route.1),
        None => route,
    };
    Ok(route)
}

pub(in super::super) fn resolve_launch_effort(
    launch: &super::super::LaunchCli,
    session: Option<&LaunchSession>,
) -> Result<Option<String>, String> {
    let raw = launch
        .effort
        .as_deref()
        .or_else(|| session.and_then(|row| row.effort.as_deref()));
    crate::api::normalize_effort(raw.map(str::to_string))
}

/// Resolve a `/repo <path>` argument to an enrolled repository's
/// canonical scope. `path` may be relative; it is interpreted against
/// the process launch directory exactly once, then canonicalized by the
/// registry resolver. Unenrolled roots fail with a typed
/// setup/degradation answer — never an enrollment, index, or silent
/// context switch.
pub(in super::super) fn resolve_repository_selection(
    path_arg: &str,
) -> Result<SelectedRepository, String> {
    let trimmed = path_arg.trim();
    if trimmed.is_empty() {
        return Err("usage: /repo [path]".to_string());
    }
    let candidate = std::path::PathBuf::from(trimmed);
    match resolve_repository(&candidate) {
        Ok(Some(scope)) => Ok(scope),
        Ok(None) => Err(format!(
            "{trimmed} is not a directory {app} can open",
            app = rightkit_agent_config::app_name()
        )),
        Err(reason) => Err(format!("repository selection unavailable: {reason}")),
    }
}

/// Route/scope fields restored from one durable session row (the
/// `session_snapshot` projection `list_sessions`/`session_row` emit).
/// Missing fields stay `None` — no local guess ever substitutes for
/// an absent durable value, and a missing/invalid root is a typed
/// failure, never a silent keep of the previous session's scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in super::super) struct RestoredSessionRoute {
    pub(in super::super) workspace_root: Option<String>,
    pub(in super::super) provider_id: Option<String>,
    pub(in super::super) model: Option<String>,
    pub(in super::super) effort: Option<String>,
}

/// Project the durable route fields out of one session snapshot row.
/// Pure: the row is the only input, so restoration semantics are
/// unit-testable without a host or store.
pub(in super::super) fn session_snapshot_route(row: &serde_json::Value) -> RestoredSessionRoute {
    let string = |key: &str| {
        row.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    RestoredSessionRoute {
        workspace_root: string("workspaceRoot").or_else(|| string("workspace")),
        provider_id: string("providerId"),
        model: string("model"),
        effort: string("effort"),
    }
}

/// Merge a field-level update into the pending no-repo route tuple
/// `(model, provider, effort)`. `Some` wins over the stored field;
/// `None` preserves it — an effort-only or model-only selection must
/// never overwrite the other pending fields with empties.
pub(in super::super) fn merge_pending_route(
    pending: Option<(String, String, Option<String>)>,
    model: Option<String>,
    provider: Option<String>,
    effort: Option<String>,
) -> (String, String, Option<String>) {
    let (old_model, old_provider, old_effort) = pending.unwrap_or_default();
    (
        model.unwrap_or(old_model),
        provider.unwrap_or(old_provider),
        effort.or(old_effort),
    )
}

/// The provider a durable session row's model resolves to when the row
/// itself does not record `providerId`: `Some` only when the shared
/// catalog names exactly ONE selectable provider for the model.
/// Ambiguity or absence returns `None` — callers turn that into a typed
/// refusal; the previous session's provider is never a guess.
pub(in super::super) fn unique_route_provider(
    catalog: &[CatalogRoute],
    model: &str,
) -> Option<String> {
    let providers: std::collections::BTreeSet<&str> = catalog
        .iter()
        .filter(|route| route.model == model && route.selectable)
        .map(|route| route.provider.as_str())
        .collect();
    (providers.len() == 1).then(|| {
        providers
            .into_iter()
            .next()
            .expect("len checked")
            .to_string()
    })
}

/// Render the `/repo` picker as a plain list. `roots` are candidate
/// repository roots already known to this host (session-attributed
/// roots); `current` marks the selected one. The donor list widget
/// replaces this projection when Stage 3 lands — the content contract
/// (one canonical root per row, current marked) is what callers and
/// tests pin down.
pub(in super::super) fn format_repo_picker(roots: &[String], current: Option<&str>) -> String {
    use std::fmt::Write as _;
    let mut out =
        String::from("Select the repository for new turns — `/repo <path>` or `/repo <n>`:\n");
    for (i, root) in roots.iter().enumerate() {
        let marker = if Some(root.as_str()) == current {
            " (selected)"
        } else {
            ""
        };
        let _ = writeln!(out, "  {}) {}{}", i + 1, root, marker);
    }
    if roots.is_empty() {
        out.push_str("  (no repository roots are known to this session yet)\n");
    }
    out
}

/// Repository roots known to this host: the canonical roots of durable
/// sessions this process created (`session_roots`) plus the current
/// selection. Every entry came through `resolve_canonical_repository_scope`,
/// so the list only ever holds enrolled roots — nothing is enrolled or
/// indexed here. A registry-wide enumeration is a parent-owned seam (the
/// bin has no `membrane_runtime` dependency and `SessionExecutionHost`
/// exposes no root listing yet).
pub(in super::super) fn known_repository_roots(
    session_roots: &std::collections::HashMap<String, String>,
    current: Option<&str>,
) -> Vec<String> {
    let mut roots: Vec<String> = session_roots.values().cloned().collect();
    if let Some(root) = current {
        if !roots.iter().any(|known| known == root) {
            roots.push(root.to_string());
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

/// Materialize a durable root session for a repository scope through the
/// shared `SessionExecutionHost::ensure_session` authority — the same
/// session-create body admission uses, so the new session is canonical
/// before any local state points at it.
pub(in super::super) async fn ensure_root_session(
    session_id: &str,
    workspace_root: &str,
    provider: &str,
    model: Option<&str>,
    effort: Option<String>,
) -> Result<(), String> {
    let host = super::super::SessionExecutionHost::select().await?;
    let mut args = build_turn_args(
        String::new(),
        session_id,
        provider,
        model,
        Some(workspace_root.to_string()),
        effort,
        true,
    );
    // A chat made after `/preset` is created with the preset's tools and prompt: a session
    // keeps the tool set and system prompt it was created with, so this is the only moment
    // they can be set.
    if apply_chat_preset_parts(session_id, &mut args) {
        let (_, allowed, disallowed) = super::super::resolve_cli_tool_filters_with_mcp(
            None,
            std::mem::take(&mut args.tools),
            std::mem::take(&mut args.exclude_tools),
            args.no_mcp,
        )?;
        args.allowed_tools = allowed;
        args.disallowed_tools = disallowed;
    }
    host.ensure_session(&args, session_id, workspace_root).await
}

/// Generic CLI titles carry no searchable identity. Project the first
/// admitted prompt from canonical history without renaming the session
/// or making a provider request merely to populate a picker.
pub(in super::super) async fn session_picker_label(row: &serde_json::Value) -> Option<String> {
    let title = row
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if !title.trim().is_empty()
        && !["CLI session", "New session", "Default session"]
            .iter()
            .any(|generic| title.trim().eq_ignore_ascii_case(generic))
    {
        return Some(title.to_string());
    }
    let id = row.get("id").and_then(serde_json::Value::as_str)?;
    let host = super::super::SessionExecutionHost::select_if_ready()?;
    let page = host.fetch_history(id, 65, 64).await.ok()?;
    let events = page.as_array()?;
    let text = events.iter().find_map(|event| {
        let kind = event
            .get("$kind")
            .or_else(|| event.get("type"))
            .and_then(serde_json::Value::as_str)?;
        if kind != "userMessageSubmitted" {
            return None;
        }
        event.get("text")?.as_str()
    })?;
    let label = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(90)
        .collect::<String>();
    (!label.is_empty()).then_some(label)
}

/// Non-secret broker status for one provider, projected from the public
/// `api_provider_auth::terminal_status` record (`configured`, `source`,
/// `subscription_auth_state`, `available_model_ids`). Credential bytes
/// are never read — `configured`/`available_model_ids` are the only
/// signals this host consumes.
#[derive(Debug, Clone, Default)]
pub(in super::super) struct ProviderAuthStatus {
    /// The broker resolved some configured credential source.
    pub(in super::super) configured: bool,
    /// The configured source is the provider's subscription OAuth
    /// (`source == "supported_subscription_oauth"`).
    pub(in super::super) oauth: bool,
    /// Provider-scoped models the subscription flow reported (broker
    /// account lists or the live catalog fetch). Empty means the account
    /// proved no per-model list — never treated as a catalog.
    pub(in super::super) available_models: Vec<crate::api_provider_auth::CatalogModel>,
}

/// Read one provider's broker status. Providers the broker does not
/// register (custom) fall back to presence-only keychain/env
/// checks — the same substrate onboarding inspects.
pub(in super::super) async fn provider_auth_status(provider_id: &str) -> ProviderAuthStatus {
    let status = match crate::api_provider_auth::terminal_status(provider_id).await {
        Ok(record) => ProviderAuthStatus {
            configured: record
                .get("configured")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            oauth: record.get("source").and_then(serde_json::Value::as_str)
                == Some("supported_subscription_oauth"),
            available_models: record
                .get("available_model_ids")
                .and_then(serde_json::Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(serde_json::Value::as_str)
                        .filter(|id| !id.trim().is_empty())
                        .map(|id| crate::api_provider_auth::CatalogModel {
                            slug: id.to_string(),
                            display_name: id.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        },
        // Broker knows nothing about custom endpoint: fall back to the production
        // keychain/env
        // presence check rather than declaring it unconfigured.
        Err(_) => ProviderAuthStatus {
            configured: rightkit_llm::agent_providers::load_api_key(provider_id).is_some()
                || rightkit_llm::agent_providers::KeyStore::get(
                    rightkit_llm::agent_providers::KeyStore::default_service(),
                    provider_id,
                )
                .ok()
                .is_some_and(|value| !value.trim().is_empty()),
            ..ProviderAuthStatus::default()
        },
    };
    // A ChatGPT sign-in proves no model list in the stored credential;
    // ask the account's live catalog so new models appear without a
    // host release. A fetch failure keeps "no account list"
    // semantics here — `{app} models --provider openai` surfaces the
    // typed stage error instead.
    // The broker's status `source` can name a stored key even when the
    // credential turns resolve is the ChatGPT sign-in, so the resolved
    // credential decides: a catalog answer proves the sign-in.
    if status.configured && status.available_models.is_empty() {
        if let Ok(models) =
            crate::api_provider_auth::fetch_chatgpt_account_models(provider_id).await
        {
            if !models.is_empty() {
                return ProviderAuthStatus {
                    oauth: true,
                    available_models: models,
                    ..status
                };
            }
        }
    }
    status
}

/// One route the model picker can offer: the provider id, the NATIVE
/// model id the route authority admits (`MiniMax-M3`, `gpt-6.1-sol`,
/// `moonshotai/kimi-k2.6`), and its canonical capability row when the
/// shared `model_metadata` table knows it.
#[derive(Debug, Clone)]
pub(in super::super) struct CatalogRoute {
    pub(in super::super) provider: String,
    pub(in super::super) model: String,
    pub(in super::super) display_name: String,
    /// `false` = a typed-unavailable row: shown (with `availability_note`)
    /// so the picker displays reality, but selecting it errors at the
    /// route authority instead of pretending to be a valid choice.
    pub(in super::super) selectable: bool,
    pub(in super::super) availability_note: Option<String>,
    /// The session-configured default pin (renders `(default)`).
    pub(in super::super) is_default: bool,
    pub(in super::super) capability:
        Option<&'static rightkit_llm::agent_providers::model_metadata::ModelCapability>,
}

/// Canonical metadata rows a provider can actually serve, as
/// `(native model id, capability)` pairs. OpenRouter accepts catalog
/// slugs verbatim; MiniMax/OpenAI translate to their native id forms
/// through `provider_model_id`/prefix-stripping. Aggregator-unknown
/// routes (custom) have no canonical projection — only
/// committed/configured pins are authoritative there.
pub(in super::super) fn canonical_models_for_provider(
    provider_id: &str,
) -> Vec<(
    String,
    &'static rightkit_llm::agent_providers::model_metadata::ModelCapability,
)> {
    let mut rows: Vec<_> = Vec::new();
    for cap in rightkit_llm::agent_providers::model_metadata_table() {
        let (vendor, native) = match cap.slug.split_once('/') {
            Some(pair) => pair,
            None => continue,
        };
        let id = if provider_id == "openrouter" {
            // OpenRouter's native id IS the catalog slug.
            cap.slug.clone()
        } else if vendor == provider_id {
            // `provider_model_id` owns native-id translation (e.g.
            // minimax/minimax-m3 -> MiniMax-M3); the plain remainder is
            // already native for openai-style providers.
            rightkit_llm::agent_providers::provider_model_id(provider_id, native)
        } else {
            continue;
        };
        rows.push((id, cap));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

/// Capability row for a `(provider, native model id)` pair: direct slug
/// lookup (covers `vendor/model` ids and the tested `gpt-6.1-sol`
/// native alias), then the provider-prefixed slug, then the provider's
/// id translation over the canonical table.
pub(in super::super) fn capability_for_route(
    provider_id: &str,
    model_id: &str,
) -> Option<&'static rightkit_llm::agent_providers::model_metadata::ModelCapability> {
    if let Some(cap) = rightkit_llm::agent_providers::capability_of(model_id) {
        return Some(cap);
    }
    if let Some(cap) =
        rightkit_llm::agent_providers::capability_of(&format!("{provider_id}/{model_id}"))
    {
        return Some(cap);
    }
    rightkit_llm::agent_providers::model_metadata_table()
        .iter()
        .find(|cap| {
            cap.slug.split('/').next() == Some(provider_id)
                && rightkit_llm::agent_providers::provider_model_id(provider_id, &cap.slug)
                    == model_id
        })
}

/// Effort ids a model actually accepts: `normalize_effort`'s closed set
/// (`low|medium|high|xhigh|max`) intersected with the canonical capability row's
/// explicit supported_efforts metadata. Reasoning depth never implies effort. `None` means the model has no canonical capability row:
/// callers may keep the already-committed effort but must never invent
/// a level.
pub(in super::super) fn supported_effort_ids(
    capability: Option<&rightkit_llm::agent_providers::model_metadata::ModelCapability>,
) -> Option<Vec<&'static str>> {
    const LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
    let capability = capability?;
    capability.supported_efforts.as_ref()?;
    Some(
        LEVELS
            .iter()
            .filter(|id| {
                capability
                    .supported_efforts
                    .as_ref()
                    .is_some_and(|supported| supported.iter().any(|value| value == **id))
            })
            .copied()
            .collect(),
    )
}

/// Effort rows a picker advertises for one model: the canonical
/// capability row's supported levels, `current` marked. Unknown
/// capability permits only the already-committed level, labelled so the
/// picker does not invent modes. An empty result means the model takes
/// no effort step (commits directly) or `/effort` reports unavailable.
pub(in super::super) fn effort_choices(
    capability: Option<&rightkit_llm::agent_providers::model_metadata::ModelCapability>,
    committed_effort: Option<&str>,
) -> Vec<rightkit_terminal_ui::nav::EffortChoice> {
    use rightkit_terminal_ui::nav::EffortChoice;
    const LABELS: [(&str, &str); 5] = [
        ("low", "Low"),
        ("medium", "Medium"),
        ("high", "High"),
        ("xhigh", "Extra high"),
        ("max", "Max"),
    ];
    match supported_effort_ids(capability) {
        Some(ids) => LABELS
            .iter()
            .filter(|(id, _)| ids.contains(id))
            .map(|(id, label)| {
                EffortChoice::new(*id, *label).current(committed_effort == Some(*id))
            })
            .collect(),
        None => committed_effort
            .map(|level| {
                let label = LABELS
                    .iter()
                    .find(|(id, _)| *id == level)
                    .map(|(_, label)| *label)
                    .unwrap_or(level);
                vec![EffortChoice::new(level, label)
                    .current(true)
                    .description("committed level — model capabilities are unknown")]
            })
            .unwrap_or_default(),
    }
}

/// Build the shared catalog projection every surface consumes (picker,
/// `/model <n>`, `/model <id>`): canonical provider metadata for
/// configured API-key routes, broker-reported account ids for OAuth
/// routes, plus the always-present committed/configured authority rows
/// and explicit `provider-routes.*` entries already resolved through
/// the configured-route engine path (`configured_routes` carries
/// pre-validated `(provider_id, model)` pairs — unresolvable rows
/// never arrive here). `statuses` maps provider id → broker status
/// (absent = unconfigured).
pub(in super::super) fn build_route_catalog(
    committed: Option<(&str, &str)>,
    configured: Option<(&str, &str)>,
    statuses: &std::collections::HashMap<String, ProviderAuthStatus>,
    configured_routes: &[(String, String)],
) -> Vec<CatalogRoute> {
    let authoritative = |provider: &str, model: &str| -> bool {
        [committed, configured]
            .into_iter()
            .flatten()
            .any(|(m, p)| p == provider && !m.is_empty() && m == model)
    };
    let is_configured = |provider: &str, model: &str| -> bool {
        configured
            .map(|(m, p)| p == provider && !m.is_empty() && m == model)
            .unwrap_or(false)
    };
    let mut routes: Vec<CatalogRoute> = Vec::new();
    let mut push = |route: CatalogRoute| {
        if !routes
            .iter()
            .any(|r| r.provider == route.provider && r.model == route.model)
        {
            routes.push(route);
        }
    };
    for choice in super::super::runtime_route_picker() {
        let status = statuses.get(&choice.provider).cloned().unwrap_or_default();
        if !status.configured {
            continue;
        }
        if choice.native_subscription && status.oauth {
            if status.available_models.is_empty() {
                // The account reported no per-model list: only the
                // authoritative (committed/configured/route-default) row
                // is selectable; other canonical provider models render
                // as typed-unavailable rows rather than a fabricated
                // account catalog.
                for (id, cap) in canonical_models_for_provider(&choice.provider) {
                    let ok = authoritative(&choice.provider, &id) || id == choice.model;
                    push(CatalogRoute {
                        provider: choice.provider.clone(),
                        model: id.clone(),
                        display_name: id.clone(),
                        selectable: ok,
                        availability_note: (!ok).then(|| {
                            format!(
                                "{} does not report this model as available on the account",
                                choice.provider
                            )
                        }),
                        is_default: is_configured(&choice.provider, &id),
                        capability: Some(cap),
                    });
                }
            } else {
                for model in &status.available_models {
                    let cap = capability_for_route(&choice.provider, &model.slug);
                    push(CatalogRoute {
                        provider: choice.provider.clone(),
                        model: model.slug.clone(),
                        display_name: model.display_name.clone(),
                        selectable: cap.is_some(),
                        availability_note: cap.is_none().then(|| {
                            format!(
                                "loaded model catalog has no capacity profile for {}",
                                model.slug
                            )
                        }),
                        is_default: is_configured(&choice.provider, &model.slug),
                        capability: cap,
                    });
                }
            }
        } else {
            // API-key configured route: the canonical provider model
            // metadata is the catalog.
            for (id, cap) in canonical_models_for_provider(&choice.provider) {
                push(CatalogRoute {
                    provider: choice.provider.clone(),
                    display_name: id.clone(),
                    is_default: is_configured(&choice.provider, &id),
                    model: id,
                    selectable: true,
                    availability_note: None,
                    capability: Some(cap),
                });
            }
        }
        // The route's configured default is an authority even when the
        // canonical projection does not carry it.
        if !choice.model.is_empty() {
            let cap = capability_for_route(&choice.provider, &choice.model);
            push(CatalogRoute {
                provider: choice.provider.clone(),
                display_name: choice.model.clone(),
                is_default: is_configured(&choice.provider, &choice.model),
                model: choice.model.clone(),
                selectable: true,
                availability_note: None,
                capability: cap,
            });
        }
    }
    // Explicit `provider-routes.*` entries are a route authority this
    // host already owns: each row admitted by configured-route engine
    // resolution offers exactly its configured model — never a
    // fabricated account/catalog list. `push` dedup keeps the earlier
    // canonical row when a configured route names the same
    // provider+model, and `provider::model` qualification still
    // disambiguates a same-named model under distinct providers.
    for (provider_id, model) in configured_routes {
        // Account-reported availability remains authoritative for native
        // subscriptions, including explicit config rows.
        if statuses.get(provider_id).is_some_and(|status| status.oauth) {
            continue;
        }
        let cap = capability_for_route(provider_id, model);
        push(CatalogRoute {
            provider: provider_id.clone(),
            model: model.clone(),
            display_name: model.clone(),
            selectable: true,
            availability_note: None,
            is_default: is_configured(provider_id, model),
            capability: cap,
        });
    }
    // Committed and configured pins are ALWAYS offered — an authority
    // the picker must display even when no other choice exists.
    for pin in [committed, configured].into_iter().flatten() {
        let (model, provider) = pin;
        if model.is_empty() || provider.is_empty() {
            continue;
        }
        let cap = capability_for_route(provider, model);
        push(CatalogRoute {
            provider: provider.to_string(),
            model: model.to_string(),
            display_name: model.to_string(),
            selectable: true,
            availability_note: None,
            is_default: is_configured(provider, model),
            capability: cap,
        });
    }
    routes
}

/// Resolve per-picker-provider broker status, then project the shared
/// catalog and hand back the statuses alongside it — `/providers` and
/// the provider-first `/model` need the same status records the catalog
/// was built from (auth-source labels, configured state) without a
/// second broker round-trip. `committed`/`configured` are
/// `(model, provider)` authority pins (committed route state,
/// session-configured default).
pub(in super::super) async fn route_catalog_with_statuses(
    committed: Option<(&str, &str)>,
    configured: Option<(&str, &str)>,
) -> (
    Vec<CatalogRoute>,
    std::collections::HashMap<String, ProviderAuthStatus>,
) {
    let mut statuses = std::collections::HashMap::new();
    for choice in super::super::runtime_route_picker() {
        statuses.insert(
            choice.provider.clone(),
            provider_auth_status(&choice.provider).await,
        );
    }
    // Explicit `provider-routes.*` entries come from the same resolved
    // config/session source that created this host —
    // `load_current_merged_config`, the one `resolve_engine_config`
    // itself consults — so a configured route the fixed picker cannot
    // know still offers its configured model.
    let configured_routes =
        super::super::configured_catalog_routes(&super::super::load_current_merged_config());
    let mut catalog = build_route_catalog(committed, configured, &statuses, &configured_routes);
    let vendors = tokio::task::spawn_blocking(|| {
        use rightkit_agents::driver_host::vendor_cli::{list_models, VendorCli};
        [VendorCli::ClaudeCode, VendorCli::Antigravity]
            .into_iter()
            .map(|kind| (kind.provider_id(), list_models(kind)))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for (provider, models) in vendors {
        append_vendor_routes(&mut catalog, provider, &models);
    }
    (catalog, statuses)
}

pub(in super::super) fn append_vendor_routes(
    catalog: &mut Vec<CatalogRoute>,
    provider: &str,
    models: &[(String, String)],
) {
    for (model, display_name) in models {
        if catalog
            .iter()
            .any(|route| route.provider == provider && route.model == *model)
        {
            continue;
        }
        catalog.push(CatalogRoute {
            provider: provider.to_string(),
            model: model.clone(),
            display_name: display_name.clone(),
            selectable: true,
            availability_note: None,
            is_default: false,
            capability: None,
        });
    }
}

pub(in super::super) async fn route_catalog(
    committed: Option<(&str, &str)>,
    configured: Option<(&str, &str)>,
) -> Vec<CatalogRoute> {
    route_catalog_with_statuses(committed, configured).await.0
}

/// Group the shared route catalog into provider rows for the
/// provider-first `/model` flow and the `/providers` visibility
/// manager. Every picker provider appears — configured or not — with
/// its catalog rows carrying the persisted `model-visibility.json`
/// flags; an unconfigured provider's model list falls back to its
/// canonical projection so visibility can be managed before
/// credentials exist. Pure: picker composition is unit-testable
/// without a session host.
pub(in super::super) fn group_catalog_by_provider(
    catalog: &[CatalogRoute],
    statuses: &std::collections::HashMap<String, ProviderAuthStatus>,
    visibility: &std::collections::BTreeMap<String, Vec<String>>,
    committed: Option<(&str, &str)>,
    committed_effort: Option<&str>,
) -> Vec<rightkit_terminal_ui::nav::ProviderChoice> {
    use rightkit_terminal_ui::nav::{ModelChoice, ProviderChoice, ProviderModel};
    // The `/providers` screen's fixed provider list, in screen order.
    // Providers outside it (minimax/opencode/custom) are hidden from
    // both `/providers` and `/model`; their code and keys stay.
    let provider_ids: Vec<String> = super::super::provider_setup::SCREEN_PROVIDERS
        .iter()
        .map(|screen| screen.id.to_string())
        .collect();
    let mut groups: Vec<ProviderChoice> = provider_ids
        .into_iter()
        .map(|provider| {
            let status = statuses.get(&provider);
            let oauth = status.map(|s| s.oauth).unwrap_or(false);
            let screen = super::super::provider_setup::screen_provider(&provider)
                .expect("screen provider ids come from SCREEN_PROVIDERS");
            // A provider counts as configured when the broker says so
            // OR the catalog carries one of its rows — configured and
            // committed pins are real routes even without a broker
            // record.
            let credential_present = status.map(|s| s.configured).unwrap_or(false);
            let configured =
                credential_present || catalog.iter().any(|route| route.provider == provider);
            let ready = match screen.kind {
                rightkit_terminal_ui::nav::ProviderKind::OAuth => oauth,
                _ => credential_present,
            };
            let status_text = super::super::provider_setup::project_status(
                screen.kind,
                credential_present,
                oauth,
                None,
            );
            let off = super::super::provider_is_off(
                &super::super::load_current_merged_config(),
                &provider,
            );
            let label = super::super::provider_setup::screen_label(screen, status_text);
            let label = if off {
                format!("{label} · off")
            } else {
                label
            };
            let hidden = |model: &str| {
                off || visibility
                    .get(&provider)
                    .is_some_and(|ids| ids.iter().any(|id| id == model))
            };
            let mut models: Vec<ProviderModel> = catalog
                .iter()
                .filter(|route| route.provider == provider)
                .map(|route| {
                    let is_current = committed
                        .map(|(model, p)| model == route.model && p == route.provider)
                        .unwrap_or(false);
                    let mut choice = ModelChoice::new(
                        route_selection_id(catalog, route, committed),
                        route.display_name.clone(),
                    )
                    .provider(route.provider.clone())
                    .current(is_current)
                    .default_flag(route.is_default);
                    if route.selectable {
                        choice = choice.efforts(effort_choices(route.capability, committed_effort));
                    } else if let Some(note) = &route.availability_note {
                        choice = choice.description(note.clone());
                    }
                    ProviderModel {
                        model_id: route.model.clone(),
                        hidden: hidden(&route.model),
                        choice,
                    }
                })
                .collect();
            if models.is_empty() {
                // No catalog rows (an unconfigured provider): the
                // canonical projection still lets `/providers` manage
                // visibility before credentials exist.
                for (id, cap) in canonical_models_for_provider(&provider) {
                    models.push(ProviderModel {
                        model_id: id.clone(),
                        hidden: hidden(&id),
                        choice: ModelChoice::new(id.clone(), id.clone())
                            .provider(provider.clone())
                            .efforts(effort_choices(Some(cap), committed_effort)),
                    });
                }
            }
            ProviderChoice {
                id: provider.clone(),
                label,
                is_current: committed.map(|(_, p)| p == provider).unwrap_or(false),
                configured,
                models,
                kind: screen.kind,
                ready,
                note: None,
            }
        })
        .collect();
    // Explicit `provider-routes.*` entries (and committed/configured
    // pins) the fixed screen cannot know still arrive as catalog rows.
    // `/model` offers them as their own provider groups so a configured
    // route is selectable; the hidden built-ins stay hidden.
    let mut custom_ids: Vec<&str> = Vec::new();
    for route in catalog {
        let id = route.provider.as_str();
        if super::super::provider_setup::screen_provider(id).is_none()
            && !["minimax", "opencode", "custom"]
                .iter()
                .any(|hidden| hidden.eq_ignore_ascii_case(id))
            && rightkit_agents::driver_host::vendor_cli::VendorCli::from_provider_id(id).is_none()
            && !custom_ids.contains(&id)
        {
            custom_ids.push(id);
        }
    }
    for id in custom_ids {
        let models: Vec<ProviderModel> = catalog
            .iter()
            .filter(|route| route.provider == id)
            .map(|route| {
                let is_current = committed
                    .map(|(model, p)| model == route.model && p == route.provider)
                    .unwrap_or(false);
                let mut choice = ModelChoice::new(
                    route_selection_id(catalog, route, committed),
                    route.display_name.clone(),
                )
                .provider(route.provider.clone())
                .current(is_current)
                .default_flag(route.is_default);
                if route.selectable {
                    choice = choice.efforts(effort_choices(route.capability, committed_effort));
                } else if let Some(note) = &route.availability_note {
                    choice = choice.description(note.clone());
                }
                ProviderModel {
                    model_id: route.model.clone(),
                    hidden: visibility
                        .get(id)
                        .is_some_and(|ids| ids.iter().any(|m| m == &route.model)),
                    choice,
                }
            })
            .collect();
        groups.push(ProviderChoice {
            id: id.to_string(),
            label: id.to_string(),
            is_current: committed.map(|(_, p)| p == id).unwrap_or(false),
            configured: true,
            models,
            kind: rightkit_terminal_ui::nav::ProviderKind::ApiKey,
            ready: true,
            note: None,
        });
    }
    groups
}

/// `{app} models [--provider <id>]`: print one model id per line —
/// the live account catalog for a native-subscription (ChatGPT sign-in)
/// provider, the broker's account-reported list for other OAuth routes,
/// or the canonical provider table for API-key routes. This is the
/// direct verification surface for the live fetch: fetch failures print
/// the typed stage error and exit non-zero instead of collapsing to an
/// empty list.
pub async fn cli_models(provider_arg: Option<String>, json: bool) -> i32 {
    let provider = provider_arg
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| {
            super::super::resolve_default_provider_id(&super::super::load_current_merged_config())
        });
    match models_for_provider(&provider).await {
        Ok(mut ids) => {
            let config = super::super::load_current_merged_config();
            ids.retain(|id| {
                !super::super::provider_is_off(&config, &provider)
                    && !super::super::model_is_off(&config, &provider, id)
            });
            if json {
                println!("{}", models_json(&provider, &ids));
            } else {
                for id in ids {
                    println!("{id}");
                }
            }
            0
        }
        Err(message) => {
            eprintln!(
                "{app} models {provider}: {message}",
                app = crate::host_identity::app()
            );
            1
        }
    }
}

/// `--json` output of `models`: one tagged object (headless R12, D12).
pub(in super::super::super) fn models_json(provider: &str, ids: &[String]) -> String {
    serde_json::json!({
        "schema_version": crate::host_identity::schema("cli.models.v1"),
        "provider": provider,
        "models": ids,
    })
    .to_string()
}

/// The model ids one provider can serve: the vendor catalog, the live
/// account catalog of a sign-in provider, or the canonical table.
pub(crate) async fn models_for_provider(provider: &str) -> Result<Vec<String>, String> {
    let provider = provider.to_string();
    if let Some(kind) =
        rightkit_agents::driver_host::vendor_cli::VendorCli::from_provider_id(&provider)
    {
        let models = tokio::task::spawn_blocking(move || {
            rightkit_agents::driver_host::vendor_cli::list_models(kind)
        })
        .await
        .unwrap_or_default();
        if models.is_empty() {
            return Err("vendor catalog unavailable".to_string());
        }
        return Ok(models.into_iter().map(|(id, _)| id).collect());
    }
    let native = super::super::runtime_route_picker()
        .iter()
        .any(|choice| choice.provider == provider && choice.native_subscription);
    if native {
        // Signed in: the live account catalog. Signed out: the canonical table
        // below, so `models` still lists what the provider offers (providers R7).
        if let Ok(models) = crate::api_provider_auth::fetch_chatgpt_account_models(&provider).await
        {
            return Ok(models.into_iter().map(|model| model.slug).collect());
        }
    }
    let status = provider_auth_status(&provider).await;
    if status.oauth {
        return Ok(status
            .available_models
            .iter()
            .map(|model| model.slug.clone())
            .collect());
    }
    let mut ids: Vec<String> = canonical_models_for_provider(&provider)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    if ids.is_empty() {
        // A configured custom endpoint carries only its pinned model.
        let configured_routes =
            super::super::configured_catalog_routes(&super::super::load_current_merged_config());
        ids.extend(
            configured_routes
                .iter()
                .filter(|(p, _)| p == &provider)
                .map(|(_, model)| model.clone()),
        );
    }
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Err("provider is not configured or has no known models".to_string());
    }
    Ok(ids)
}

/// Look up a model id in the shared catalog projection. Selectable rows
/// resolve; a typed-unavailable row resolves to its provider so callers
/// can report the real reason rather than "unknown model".
pub(in super::super) fn catalog_route_for_model<'a>(
    catalog: &'a [CatalogRoute],
    model_id: &str,
) -> Option<&'a CatalogRoute> {
    catalog.iter().find(|route| route.model == model_id)
}

/// Separator inside one opaque picker selection id: `provider::model`.
/// A picker row's `ModelChoice.id` carries this key whenever the same
/// native model id is served by more than one provider — the bare id
/// cannot name one route, and collapsing to "first match" silently
/// picks a provider the user did not choose.
pub(in super::super) const ROUTE_SELECTION_SEP: &str = "::";

/// The picker-facing selection id for one catalog row: the bare native
/// model id when no other provider offers that model, else the opaque
/// `provider::model` key. The COMMITTED row keeps its bare id even
/// under collision — the effort picker locates the committed model's
/// effort rows by that id, and re-affirming the current route resolves
/// deterministically to the committed provider.
pub(in super::super) fn route_selection_id(
    catalog: &[CatalogRoute],
    route: &CatalogRoute,
    committed: Option<(&str, &str)>,
) -> String {
    let collides = catalog
        .iter()
        .any(|other| other.model == route.model && other.provider != route.provider);
    let is_committed = committed
        .map(|(model, provider)| model == route.model && provider == route.provider)
        .unwrap_or(false);
    if collides && !is_committed {
        format!("{}{ROUTE_SELECTION_SEP}{}", route.provider, route.model)
    } else {
        route.model.clone()
    }
}

/// Resolve one selection id to its catalog row: an opaque
/// `provider::model` key matches the exact provider row; a bare model
/// id resolves only when exactly ONE selectable route offers it — a
/// same-named model under distinct providers is a typed ambiguity,
/// never a first-match guess. Unresolvable input reports the real
/// reason (unavailable note where one exists).
pub(in super::super) fn resolve_catalog_route<'a>(
    catalog: &'a [CatalogRoute],
    selection: &str,
) -> Result<std::borrow::Cow<'a, CatalogRoute>, String> {
    use std::borrow::Cow;
    let trimmed = selection.trim();
    if let Some((kind, model)) = super::super::parse_vendor_route(trimmed) {
        return resolve_catalog_route(catalog, &format!("{}::{model}", kind.provider_id()));
    }
    if let Some((provider, model)) = trimmed.split_once(ROUTE_SELECTION_SEP) {
        if let Some(route) = catalog
            .iter()
            .find(|route| route.provider == provider && route.model == model)
        {
            return Ok(Cow::Borrowed(route));
        }
        // A declared route takes model ids it does not list, as `resolve_model_selection`
        // and `run --model` do.
        return catalog
            .iter()
            .find(|route| route.provider == provider)
            .map(|route| {
                Cow::Owned(CatalogRoute {
                    model: model.to_string(),
                    display_name: model.to_string(),
                    is_default: false,
                    capability: None,
                    ..route.clone()
                })
            })
            .ok_or_else(|| format!("unknown route '{trimmed}'"));
    }
    let selectable: Vec<&CatalogRoute> = catalog
        .iter()
        .filter(|route| route.model == trimmed && route.selectable)
        .collect();
    match selectable.len() {
        1 => Ok(Cow::Borrowed(selectable[0])),
        n if n > 1 => Err(format!(
            "model '{trimmed}' is served by multiple providers; qualify it as '<provider>::{trimmed}'"
        )),
        _ => match catalog_route_for_model(catalog, trimmed) {
            Some(route) => Err(format!(
                "model '{trimmed}' is unavailable: {}",
                route
                    .availability_note
                    .as_deref()
                    .unwrap_or("provider has no configured credential")
            )),
            None => Err(format!("unknown model '{trimmed}'")),
        },
    }
}

/// Picker-path resolution: strict `resolve_catalog_route`, plus one
/// deterministic fallback — a bare ambiguous id that names the
/// COMMITTED route resolves to the committed provider's row (the
/// committed row keeps its bare picker id; re-affirming the current
/// route is not an ambiguity). Typed commands stay strict.
pub(in super::super) fn resolve_picker_route<'a>(
    catalog: &'a [CatalogRoute],
    selection: &str,
    committed: Option<(&str, &str)>,
) -> Result<std::borrow::Cow<'a, CatalogRoute>, String> {
    match resolve_catalog_route(catalog, selection) {
        Err(reason) => {
            let trimmed = selection.trim();
            if let Some((model, provider)) = committed {
                if trimmed == model && !trimmed.contains(ROUTE_SELECTION_SEP) {
                    if let Some(route) = catalog
                        .iter()
                        .find(|route| route.model == model && route.provider == provider)
                    {
                        return Ok(std::borrow::Cow::Borrowed(route));
                    }
                }
            }
            Err(reason)
        }
        resolved => resolved,
    }
}

/// Validate a requested effort against a model's canonical capability
/// BEFORE any route commit: closed set from `normalize_effort`,
/// intersected with explicit supported-effort metadata. Unknown capability
/// permits only the already-committed value — typed unavailable, no
/// invented mode.
pub(in super::super) fn validate_effort_for_route(
    model_id: &str,
    capability: Option<&rightkit_llm::agent_providers::model_metadata::ModelCapability>,
    committed_effort: Option<&str>,
    requested: &str,
) -> Result<String, String> {
    let effort = crate::api::normalize_effort(Some(requested.to_string()))?
        .ok_or_else(|| "empty effort selection".to_string())?;
    match supported_effort_ids(capability) {
        Some(ids) if ids.contains(&effort.as_str()) => Ok(effort),
        Some(_) => Err(format!(
            "effort '{effort}' is not supported by model '{model_id}'"
        )),
        None if committed_effort == Some(effort.as_str()) => Ok(effort),
        None => Err(format!(
            "effort '{effort}' is unavailable for '{model_id}': the model's capabilities are unknown"
        )),
    }
}

/// What the interactive loop starts from: the session id and provider, and the model,
/// workspace, effort and first prompt the launch supplied.
pub(in super::super) struct InteractiveLaunch<'a> {
    pub(in super::super) session_id: &'a str,
    pub(in super::super) provider: &'a str,
    pub(in super::super) initial_model: Option<&'a str>,
    pub(in super::super) initial_workspace: Option<String>,
    pub(in super::super) initial_effort: Option<String>,
    pub(in super::super) initial_prompt: Option<String>,
    /// The launch's `--permission-mode` / `--ask`, applied to every turn of the loop.
    pub(in super::super) initial_permission_mode: Option<rightkit_agent_policy::PermissionMode>,
}

/// Drive the interactive loop over the given reader/writer pair. Returns
/// the process exit code (0 on clean `/quit`/EOF). Each turn calls
/// `run_turn` once; kept generic over the turn function so the loop
/// control-flow (blank/quit/EOF/prompt) is unit-testable without
/// spinning up a real engine session.
pub(in super::super) async fn run_loop<R, F, Fut>(
    mut reader: R,
    launch: InteractiveLaunch<'_>,
    mut run_turn: F,
) -> i32
where
    R: std::io::BufRead,
    F: FnMut(super::super::RunArgs) -> Fut,
    Fut: std::future::Future<Output = i32>,
{
    let InteractiveLaunch {
        session_id,
        provider,
        initial_model,
        initial_workspace,
        initial_effort,
        initial_prompt,
        initial_permission_mode,
    } = launch;
    // 13a: the per-turn model is a session field, mutable at turn
    // boundaries only. `/model <id>` queues a switch that takes effect
    // starting the *next* turn (`begin_turn` below); it never rewrites
    // the turn currently in flight and never ends the session.
    let mut turn_model = rightkit_agent_orchestration::coding::SessionTurnModel::new(
        session_id,
        provider,
        initial_model.unwrap_or(""),
    );
    // 1C: the launch directory seeds the selected repository only when
    // the canonical scope resolves; every later switch goes through
    // `/repo` and selects/creates a root session for the new root rather
    // than retargeting this session's history.
    let mut selected_root: Option<String> = match initial_workspace.as_deref() {
        Some(path) => resolve_repository(std::path::Path::new(path))
            .ok()
            .flatten()
            .map(|scope| scope.root)
            .or_else(|| {
                std::path::Path::new(path)
                    .canonicalize()
                    .ok()
                    .map(|root| root.to_string_lossy().into_owned())
            }),
        None => resolve_launch_repository()
            .ok()
            .flatten()
            .map(|scope| scope.root),
    };
    let mut selected_effort = initial_effort;
    let mut active_session_id = session_id.to_string();
    let mut initial_prompt = initial_prompt;
    loop {
        print!("{}", prompt());
        let _ = std::io::stdout().flush();
        let raw = match initial_prompt
            .take()
            .map(|prompt| Ok(Some(prompt)))
            .unwrap_or_else(|| read_line(&mut reader))
        {
            Ok(line) => line,
            Err(error) => {
                eprintln!("[interactive] failed to read stdin: {error}");
                return 1;
            }
        };
        match classify_line(raw.as_deref()) {
            ReplLine::Eof | ReplLine::Quit => return 0,
            ReplLine::Blank => continue,
            ReplLine::ModelSwitch(model_id) => {
                // `/model <n>` and `/model <model-id>` resolve against the
                // SAME shared catalog the picker presents (one source of
                // truth — no second model list here, never a literal
                // fallback). The non-TTY path awaits the same broker-backed
                // projection the TUI uses.
                let committed = {
                    let id = turn_model.model_id().to_string();
                    (!id.is_empty()).then(|| (id, turn_model.provider_id().to_string()))
                };
                let configured_model = {
                    let m = super::super::load_current_merged_config()
                        .model
                        .default_model;
                    (!m.trim().is_empty()).then(|| m.trim().to_string())
                };
                let catalog = route_catalog(
                    committed.as_ref().map(|(m, p)| (m.as_str(), p.as_str())),
                    configured_model.as_deref().map(|m| (m, provider)),
                )
                .await;
                match resolve_model_selection(&catalog, &model_id) {
                    Ok(selection) => {
                        let switch_provider = if selection.provider.is_empty() {
                            provider.to_string()
                        } else {
                            selection.provider
                        };
                        turn_model.request_switch_for_next_turn(
                            switch_provider,
                            selection.model,
                            rightkit_agent_orchestration::coding::PrefixChangeReason::UserRequestedSwitch,
                        );
                    }
                    Err(reason) => eprintln!("[interactive] {reason}"),
                }
                continue;
            }
            ReplLine::RepoSelect(rest) => {
                if rest.is_empty() {
                    // Non-tty fallback: the picker is a text projection
                    // of roots this session process has selected; a
                    // registry-wide list is the parent-owned host seam.
                    let mut roots = known_repository_roots(
                        &std::collections::HashMap::new(),
                        selected_root.as_deref(),
                    );
                    if let Ok(scopes) =
                        rightkit_memory_client::backend::repository_scope::enrolled_repository_scopes()
                    {
                        roots.extend(scopes.into_iter().map(|scope| scope.root));
                    }
                    roots.sort();
                    roots.dedup();
                    if roots.is_empty() {
                        println!(
                            "No repository selected — `/repo <path>` selects an enrolled root."
                        );
                    } else {
                        println!("{}", format_repo_picker(&roots, selected_root.as_deref()));
                    }
                    continue;
                }
                match resolve_repository_selection(&rest) {
                    Ok(scope) => {
                        // A scope change materializes a fresh durable
                        // root session through `ensure_session` BEFORE the
                        // selection moves — admitted history is never
                        // retargeted, and a uuid id cannot collide across
                        // restarts.
                        let next_session =
                            format!("s-{}", rightkit_agent_engine_protocol::uuid_v7());
                        match ensure_root_session(
                            &next_session,
                            &scope.root,
                            turn_model.provider_id(),
                            {
                                let id = turn_model.model_id();
                                (!id.is_empty()).then(|| id.to_string())
                            }
                            .as_deref(),
                            selected_effort.clone(),
                        )
                        .await
                        {
                            Ok(()) => {
                                selected_root = Some(scope.root.clone());
                                active_session_id = next_session.clone();
                                turn_model.rebind_session(next_session);
                                println!("Repository selected: {}", scope.root);
                            }
                            Err(reason) => eprintln!("[interactive] {reason}"),
                        }
                    }
                    Err(reason) => eprintln!("[interactive] {reason}"),
                }
                continue;
            }
            ReplLine::EffortSelect(rest) => {
                match crate::api::normalize_effort((!rest.is_empty()).then(|| rest.to_string())) {
                    // A bare `/effort` names no level: the earlier choice stays in force.
                    Ok(effort) => match effort {
                        Some(level) => {
                            println!("Next turn will use effort {level}.");
                            selected_effort = Some(level);
                        }
                        None => println!("Usage: /effort <low|medium|high>"),
                    },
                    Err(reason) => eprintln!("[interactive] {reason}"),
                }
                continue;
            }
            ReplLine::NewChat => {
                active_session_id = fresh_interactive_session_id();
                println!("Started a new chat. The one before stays in history (--resume).");
                continue;
            }
            ReplLine::TerminalOnly(name) => {
                println!("{name} works in the terminal UI only; this is the plain prompt.");
                continue;
            }
            ReplLine::Prompt(prompt) => {
                // A model switch mutates the cached prompt prefix, so the
                // break has to be attributable — otherwise a cache miss
                // looks like provider flakiness rather than something we
                // did on purpose. `begin_turn` returns the event exactly
                // once, on the first turn after a switch; dropping it here
                // is why a real `/model` switch produced no record at all.
                if let Some(change) = turn_model.begin_turn() {
                    tracing::info!(
                        operation = "prefix_change",
                        session_id = %change.session_id,
                        turn_index = change.turn_index,
                        previous_provider_id =
                            change.previous_provider_id.as_deref().unwrap_or(""),
                        previous_model_id =
                            change.previous_model_id.as_deref().unwrap_or(""),
                        new_provider_id = %change.new_provider_id,
                        new_model_id = %change.new_model_id,
                        reason = ?change.reason,
                        "active model changed; prompt-cache prefix will break"
                    );
                }
                let model_for_turn = if turn_model.model_id().is_empty() {
                    None
                } else {
                    Some(turn_model.model_id())
                };
                // 1C/1E: the selected repository root is the turn's
                // workspace — never the process cwd — and the validated
                // effort rides into the session-create body at admission
                // (the canonical route authority's committed value).
                let mut turn = build_turn_args(
                    prompt,
                    &active_session_id,
                    turn_model.provider_id(),
                    model_for_turn,
                    selected_root.clone(),
                    selected_effort.clone(),
                    false,
                );
                turn.permission_mode = initial_permission_mode;
                let _ = run_turn(turn).await;
            }
        }
    }
}

/// Entry point called from `async_main` when `{app}` is invoked with
/// no subcommand. A fresh UUID identifies each launch so PID reuse cannot
/// implicitly resume an unrelated durable session; the
/// provider id is resolved from the merged config like every other path.
///
/// R6/CR-20: this used to run [`run_loop`] directly against raw stdin --
/// a strictly sequential, line-oriented REPL with no reachable TUI. It
/// now hands off to [`crate::tui_host::drive`], the real terminal host
/// (event loop, composer, scheduler, panic-safe raw mode) built for this
/// lane. [`run_loop`] and [`classify_line`] are kept and still tested
/// below: they remain the fallback path for a non-interactive stdin (a
/// pipe, a CI runner) where raw mode cannot be enabled at all --
/// `crate::tui_host::terminal_available` reports that case rather than
/// guessing, and this function falls back to the line-oriented loop when
/// it does.
pub async fn run(launch: super::super::LaunchCli) -> i32 {
    let requested_session = match resolve_launch_session(&launch, None).await {
        Ok(session) => session,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let session_id = requested_session
        .as_ref()
        .map(|row| row.id.clone())
        .unwrap_or_else(fresh_interactive_session_id);

    // KRN defect #1: startup truthfulness applies to the real TUI --
    // the surface that implied readiness it did not have. The
    // non-interactive fallback below (a pipe, CI, this file's own
    // non-tty tests) stays exactly as it was: a raw-mode-free REPL
    // that still resolves a real provider per-turn and, unconfigured,
    // fails at `run_session` like every other entry point rather than
    // running interactive onboarding prompts against a stdin that is
    // not a terminal.
    if !crate::tui_host::terminal_available() {
        let (provider, model) =
            match resolve_launch_route_state(&launch, requested_session.as_ref()).await {
                Ok(route) => route,
                Err(error) => {
                    eprintln!("{error}");
                    return 2;
                }
            };
        let workspace = launch.workspace.clone().or_else(|| {
            requested_session
                .as_ref()
                .and_then(|row| row.workspace.clone())
        });
        if workspace
            .as_deref()
            .is_some_and(|path| !std::path::Path::new(path).is_dir())
        {
            eprintln!("launch workspace is not an accessible directory");
            return 2;
        }
        let effort = match resolve_launch_effort(&launch, requested_session.as_ref()) {
            Ok(effort) => effort,
            Err(error) => {
                eprintln!("{error}");
                return 2;
            }
        };
        print_banner();
        let stdin = std::io::stdin();
        let reader = stdin.lock();
        return run_loop(
            reader,
            InteractiveLaunch {
                session_id: &session_id,
                provider: &provider,
                initial_model: (!model.is_empty()).then_some(model.as_str()),
                initial_workspace: workspace,
                initial_effort: effort,
                initial_prompt: launch.prompt.clone(),
                initial_permission_mode: launch.permission_mode(),
            },
            super::super::run_session,
        )
        .await;
    }

    // Bare `{app}` used to resolve a provider id (falling all the
    // way through to hardcoded "openrouter") and enter the TUI even
    // with nothing configured. Detect first-run state from the SAME
    // real config + credential store `{app} onboard` and
    // `/onboard` use, and run the SAME onboarding flow (never a second
    // implementation) before constructing any execution host.
    if requested_session.is_none() {
        if let Some(code) = run_onboarding_if_needed().await {
            return code;
        }
    }

    // Resolve the provider AFTER onboarding (so a fresh answer takes
    // effect this run) via the checked resolution that distinguishes
    // an actually configured provider from the unconditional
    // last-resort fallback. Onboarding either configured one or the
    // user explicitly aborted -- either way, entering the TUI with no
    // usable provider is never acceptable.
    // No built-in default model: start on the remembered explicit
    // selection, else with no model at all — the TUI then opens the
    // model picker and refuses turns until one is chosen.
    let (provider, initial_model) =
        match resolve_launch_route_state(&launch, requested_session.as_ref()).await {
            Ok(route) => route,
            Err(error) => {
                eprintln!("{error}");
                return 2;
            }
        };
    if launch.prompt.is_some() && initial_model.trim().is_empty() {
        eprintln!("a bare positional prompt requires a selected model; pass --model or configure a default model");
        return 2;
    }
    // DL-014: presence attach for the interactive TUI now submits
    // through the shared `authority()` singleton instead of calling
    // `cli_presence::attach_cli_presence` directly; see
    // `daemon::lifecycle_backend::attach_tui_presence`.
    let layout_flags = interactive_layout_flags(std::env::args_os());
    let host = EngineTurnHost::new(
        session_id.clone(),
        provider.clone(),
        layout_flags.0,
        layout_flags.1,
    );
    host.seed_initial_model(&initial_model);
    // A resumed session whose workspace folder is gone does not stop the start: the terminal
    // opens in this folder and asks (Continue here / Fork here / Cancel). B-folderrgone.
    let gone_session_folder = if launch.workspace.is_none() {
        requested_session
            .as_ref()
            .and_then(|row| row.workspace.clone())
            .filter(|path| !path.trim().is_empty() && !std::path::Path::new(path).is_dir())
    } else {
        None
    };
    if let Some(root) = gone_session_folder.as_ref() {
        host.queue_startup_picker(crate::tui_host::PickerRequest::FolderGone {
            root: root.clone(),
        });
    } else if let Some(workspace) = launch.workspace.as_deref().or_else(|| {
        requested_session
            .as_ref()
            .and_then(|row| row.workspace.as_deref())
    }) {
        if let Err(error) = host.set_initial_workspace(workspace) {
            eprintln!("{error}");
            return 2;
        }
    }
    let initial_effort = match resolve_launch_effort(&launch, requested_session.as_ref()) {
        Ok(effort) => effort,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    if !initial_model.trim().is_empty() {
        if let Err(error) = host
            .apply_route_selection_inner(&initial_model, Some(&provider), initial_effort.as_deref())
            .await
        {
            // For a session whose folder is gone the stored row cannot be updated from this folder before the
            // person has chosen to continue or fork: the card comes first and the start goes on.
            if gone_session_folder.is_none() {
                eprintln!("{error}");
                return 2;
            }
            tracing::warn!(%error, "route of a session whose folder is gone not applied at launch");
        }
    }
    let attached = crate::daemon::lifecycle_backend::attach_tui_presence("interactive").await;
    if FIRST_RUN_PROVIDER_SCREEN.swap(false, std::sync::atomic::Ordering::SeqCst) {
        // Nothing configured: the first screen, and no model picker stacked under it.
        host.drop_startup_picker(&crate::tui_host::PickerRequest::Model);
        host.queue_startup_picker(crate::tui_host::PickerRequest::FirstRun);
    }
    if let Some(mode) = launch.permission_mode() {
        host.store_permission_mode(mode);
        LAUNCH_YOLO.store(
            mode == rightkit_agent_policy::PermissionMode::Bypass,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    if let Some(root) = launch.workspace.as_deref() {
        crate::custom_commands::set_active_workspace(std::path::Path::new(root));
    }
    // KRN defect #4: start InlineHost's context warm-up as soon as
    // the TUI starts (Membrane mode), not on the first submitted
    // message, so a slow cold worker connect never stalls the
    // first turn's admission.
    host.spawn_context_warmup();
    if let Some(prompt) = launch.prompt.clone() {
        drop(crate::tui_host::TurnHost::spawn_turn(&host, prompt));
    }
    let server = rightkit_agent_server_tui::ServerHost {
        app: crate::host_identity::app(),
        version: crate::host_identity::version(),
        open_stderr_sink: crate::cli_log::open_stderr_sink,
        no_alt_screen_requested: crate::main_runtime::no_alt_screen_requested,
        scoped_cycle_models: crate::main_runtime::scoped_cycle_models,
        is_screen_provider: |id| crate::main_runtime::provider_setup::screen_provider(id).is_some(),
        custom_command_rows: crate::custom_commands::popup_rows,
        toggle_pin: crate::session_seen::toggle_pin,
        git_read: crate::git_workspace::read,
        git_read_text: crate::git_workspace::read_text,
        git_write: crate::git_workspace::write,
        resolve_github_token: crate::github_signin::resolve_access_token,
    };
    let code = crate::tui_host::drive(host, server).await;

    if attached {
        crate::daemon::lifecycle_backend::detach_tui_presence("interactive").await;
    }
    code
}

/// Run onboarding exactly when it is needed, before any execution host
/// exists. Returns `Some(exit_code)` when the caller must exit instead
/// of entering a session (onboarding cancelled or failed and nothing
/// is configured); `None` means proceed -- either nothing was needed,
/// or onboarding just completed successfully.
pub(in super::super) async fn run_onboarding_if_needed() -> Option<i32> {
    use crate::main_runtime::onboarding::detect_from_config_with_native_auth;
    let config = super::super::load_current_merged_config();
    let backend = rightkit_llm::agent_providers::OsKeyStore;
    let state = detect_from_config_with_native_auth(&backend, &config).await;
    // A model is never required here — it is picked in the TUI. Only a
    // missing connection (no credential at all) needs setup, and setup
    // is the `/providers` screen itself (no separate prompt flow): the
    // TUI opens it at launch via `PickerRequest::Providers`.
    // A configured `provider-routes.*` row whose key resolves (route keys included,
    // providers R4) is a working connection too: no setup screen over it.
    let has_route = !super::super::configured_catalog_routes(&config).is_empty();
    if first_run_needs_provider_screen(
        state.has_credential || has_route,
        super::super::load_model_selection().is_some(),
    ) {
        FIRST_RUN_PROVIDER_SCREEN.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    None
}

/// Set when no provider is configured at launch; consumed once to open
/// the `/providers` screen instead of the old onboarding prompts.
pub(in super::super) static FIRST_RUN_PROVIDER_SCREEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// First-run rule, pure: no credential and no remembered selection.
pub(in super::super) fn first_run_needs_provider_screen(
    has_credential: bool,
    has_selection: bool,
) -> bool {
    !has_credential && !has_selection
}

/// A command name in the slash form the shared parser requires. Specs such
/// as `resume` and `session list` carry bare canonical names.
pub(in super::super::super) fn slash_form(name: &str) -> String {
    if name.starts_with('/') {
        name.to_string()
    } else {
        format!("/{name}")
    }
}

/// The permission mode a `/ask` `/accept-edits` `/auto` `/yolo` slash
/// command selects (registry-canonical names).
pub(in super::super) fn permission_mode_for_command(
    name: &str,
) -> Option<rightkit_agent_policy::PermissionMode> {
    rightkit_agent_policy::PermissionMode::from_user_name(name.strip_prefix('/')?)
}

/// The parts of a preset that change the provider prefix of a chat: its tool filter and its
/// system prompt. A chat keeps one system prompt and one tool set for its whole life (the
/// prefix stays cacheable, sessions rule 39), so `/preset` hands these to the next new chat.
#[derive(Clone, Default)]
pub(in super::super) struct PresetChatParts {
    pub(in super::super) tools: Vec<String>,
    pub(in super::super) exclude_tools: Vec<String>,
    pub(in super::super) no_mcp: bool,
    pub(in super::super) system_prompt: Option<String>,
}

/// Parts waiting for the next new chat.
pub(in super::super) static PENDING_PRESET_PARTS: std::sync::Mutex<Option<PresetChatParts>> =
    std::sync::Mutex::new(None);

/// Parts a chat was created with, by session id.
pub(in super::super) static CHAT_PRESET_PARTS: std::sync::Mutex<Vec<(String, PresetChatParts)>> =
    std::sync::Mutex::new(Vec::new());

/// Tie the waiting preset parts (if any) to a chat that was just created.
pub(in super::super) fn bind_pending_preset_parts(session_id: &str) {
    let taken = PENDING_PRESET_PARTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(parts) = taken {
        CHAT_PRESET_PARTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((session_id.to_string(), parts));
    }
}

/// Replace a turn's tool filter and appended prompt with those of the preset its chat was made under.
pub(in super::super) fn apply_chat_preset_parts(
    session_id: &str,
    args: &mut super::super::RunArgs,
) -> bool {
    let parts = CHAT_PRESET_PARTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _)| id == session_id)
        .map(|(_, parts)| parts.clone());
    let Some(parts) = parts else { return false };
    args.tools = parts.tools;
    args.exclude_tools = parts.exclude_tools;
    args.no_mcp = parts.no_mcp;
    if parts.system_prompt.is_some() {
        args.append_system_prompt = parts.system_prompt;
    }
    true
}

/// Cards raised for the `!{cmd}` commands of a typed prompt, by request id: the answer the
/// card gets reaches `resolve_approval`, which hands it to the expansion that is waiting.
pub(in super::super) static INLINE_SHELL_APPROVALS: std::sync::Mutex<
    Vec<(
        String,
        tokio::sync::oneshot::Sender<rightkit_agent_engine_protocol::ReviewDecision>,
    )>,
> = std::sync::Mutex::new(Vec::new());

/// The typed prompt the next `spawn_turn` expands (set by the TUI for a prompt the user typed).
pub(in super::super) static STAGED_INLINE_PROMPT: std::sync::Mutex<Option<String>> =
    std::sync::Mutex::new(None);

pub(in super::super) static INLINE_SHELL_CARD_SEQ: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

pub(in super::super) fn take_inline_shell_approval(
    request_id: &str,
) -> Option<tokio::sync::oneshot::Sender<rightkit_agent_engine_protocol::ReviewDecision>> {
    let mut waiting = INLINE_SHELL_APPROVALS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let at = waiting.iter().position(|(id, _)| id == request_id)?;
    Some(waiting.remove(at).1)
}

/// Run one `!{cmd}` of a typed prompt under the shell permission policy: `Allow` runs, `Deny`
/// refuses, `Ask` raises the usual approval card and waits for the answer. `None` means the
/// turn was cancelled while the card was open.
pub(in super::super) async fn run_inline_shell_command(
    command: &str,
    mode: rightkit_agent_policy::PermissionMode,
    trust: rightkit_agent_policy::WorkspaceTrust,
    workspace: &std::path::Path,
    events: &std::sync::Mutex<
        std::collections::VecDeque<rightkit_terminal_ui::transcript::timeline::DaemonEvent>,
    >,
    control: &super::super::RunCancellation,
) -> Option<rightkit_agent_skills::inline_shell::ShellOutcome> {
    use rightkit_agent_skills::inline_shell::ShellOutcome;
    let (decision, reason) = crate::inline_shell_runner::verdict(mode, trust, command);
    match decision {
        rightkit_agent_policy::PermissionDecision::Deny => {
            return Some(ShellOutcome::Denied(reason))
        }
        rightkit_agent_policy::PermissionDecision::Allow => {}
        rightkit_agent_policy::PermissionDecision::Ask => {
            let request_id = format!(
                "inline-shell-{}",
                INLINE_SHELL_CARD_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let (tx, rx) = tokio::sync::oneshot::channel();
            INLINE_SHELL_APPROVALS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((request_id.clone(), tx));
            if let Ok(mut queue) = events.lock() {
                queue.push_back(
                    rightkit_terminal_ui::transcript::timeline::DaemonEvent::ToolApprovalRequested {
                        request_id: request_id.clone(),
                        summary: format!("Inline shell command from your prompt: {command}"),
                        call_name: "shell".to_string(),
                        arguments_json: serde_json::json!({ "command": command }).to_string(),
                        policy_source: None,
                        proposed_change: None,
                        facts: Vec::new(),
                    },
                );
            }
            let answer = tokio::select! {
                answer = rx => answer.ok(),
                _ = control.cancelled() => {
                    let _ = take_inline_shell_approval(&request_id);
                    return None;
                }
            };
            if !answer.is_some_and(|decision| decision.is_approved()) {
                return Some(ShellOutcome::Denied("not approved".to_string()));
            }
        }
    }
    let (workspace, command) = (workspace.to_path_buf(), command.to_string());
    Some(
        tokio::task::spawn_blocking(move || {
            crate::inline_shell_runner::execute_shell(&workspace, &command)
        })
        .await
        .unwrap_or_else(|error| ShellOutcome::Failed(error.to_string())),
    )
}

/// Take the staged typed prompt for the turn that sends `prompt`. It is taken whether or not it is
/// part of that prompt, so a stale staging never outlives its turn.
pub(in super::super) fn take_staged_inline_prompt(prompt: &str) -> Option<String> {
    let staged = STAGED_INLINE_PROMPT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    staged.filter(|text| prompt.contains(text))
}

/// `prompt` with the `typed` part of it expanded ([`expand_typed_prompt_inline`]). Every route asks
/// this before the text leaves the host. `None` means the turn was cancelled at an approval card.
pub(in super::super) async fn expand_staged_prompt(
    prompt: String,
    typed: Option<String>,
    mode: rightkit_agent_policy::PermissionMode,
    workspace: &str,
    events: &std::sync::Mutex<
        std::collections::VecDeque<rightkit_terminal_ui::transcript::timeline::DaemonEvent>,
    >,
    control: &super::super::RunCancellation,
) -> Option<String> {
    let Some(typed) = typed else {
        return Some(prompt);
    };
    let expanded = expand_typed_prompt_inline(
        &typed,
        mode,
        crate::main_runtime::workspace_trust_for(workspace),
        std::path::Path::new(workspace),
        events,
        control,
    )
    .await?;
    Some(prompt.replacen(&typed, &expanded, 1))
}

/// Replace every `!{cmd}` of a typed prompt with its command's output (see
/// `run_inline_shell_command`). A refused or failed command leaves a visible bracketed note.
pub(in super::super) async fn expand_typed_prompt_inline(
    template: &str,
    mode: rightkit_agent_policy::PermissionMode,
    trust: rightkit_agent_policy::WorkspaceTrust,
    workspace: &std::path::Path,
    events: &std::sync::Mutex<
        std::collections::VecDeque<rightkit_terminal_ui::transcript::timeline::DaemonEvent>,
    >,
    control: &super::super::RunCancellation,
) -> Option<String> {
    use rightkit_agent_skills::inline_shell::ShellOutcome;
    let mut out = String::with_capacity(template.len());
    let mut cursor = 0;
    for marker in rightkit_agent_skills::inline_shell::find_markers(template) {
        out.push_str(&template[cursor..marker.start]);
        match run_inline_shell_command(&marker.command, mode, trust, workspace, events, control)
            .await?
        {
            ShellOutcome::Output(text) => {
                out.push_str(rightkit_agent_skills::inline_shell::without_line_end(&text))
            }
            ShellOutcome::Denied(reason) => {
                out.push_str(&format!("[command not run: {reason}: {}]", marker.command))
            }
            ShellOutcome::Failed(reason) => {
                out.push_str(&format!("[command failed: {reason}: {}]", marker.command))
            }
        }
        cursor = marker.end;
    }
    out.push_str(&template[cursor..]);
    Some(out)
}

/// A preset's `permission_mode` text: the slash-command names plus `plan` and the launch-flag spellings.
pub(in super::super) fn preset_permission_mode(
    text: &str,
) -> Option<rightkit_agent_policy::PermissionMode> {
    use rightkit_agent_policy::PermissionMode;
    match text.trim().to_ascii_lowercase().as_str() {
        "accept-edits" | "acceptedits" => Some(PermissionMode::AcceptEdits),
        "auto-safe" | "autosafe" => Some(PermissionMode::AutoSafe),
        "bypass" => Some(PermissionMode::Bypass),
        other => PermissionMode::from_user_name(other),
    }
}

/// Resolve a launch-time `--model` value against the route catalog:
/// `<provider>/<model>` (the provider part must be a catalog provider
/// that serves the model), `<provider>::<model>`, or a bare `<model>`
/// (ambiguity and unavailable routes are typed errors, exactly like
/// `/model`). Picker numbers are not accepted — they are positional in
/// an interactive picker, meaningless on a command line.
pub(in super::super) fn resolve_launch_selection(
    catalog: &[CatalogRoute],
    requested: &str,
) -> Result<ModelSelection, String> {
    let requested = requested.trim();
    if requested.is_empty() {
        return Err("--model needs a value: <provider>/<model> or <model>".to_string());
    }
    if requested.parse::<usize>().is_ok() {
        return Err(format!(
            "--model '{requested}' is not a model id; use <provider>/<model> or <model>"
        ));
    }
    if !requested.contains(ROUTE_SELECTION_SEP) {
        if let Some((provider, model)) = requested.split_once('/') {
            if catalog
                .iter()
                .any(|route| route.provider == provider && route.model == model)
            {
                return resolve_model_selection(
                    catalog,
                    &format!("{provider}{ROUTE_SELECTION_SEP}{model}"),
                );
            }
        }
    }
    resolve_model_selection(catalog, requested)
}

/// Resolve `--model` to `(provider, model)` over the live route catalog.
pub(crate) async fn resolve_launch_route(requested: &str) -> Result<(String, String), String> {
    let catalog = route_catalog(None, None).await;
    resolve_launch_selection(&catalog, requested)
        .map(|selection| (selection.provider, selection.model))
}

/// Startup layout flags are intentionally parsed at the interactive entry
/// point so the TUI host receives the same explicit authority as its
/// environment fallback. Unknown arguments remain owned by the outer CLI.
pub(in super::super) fn interactive_layout_flags<I>(args: I) -> (bool, bool)
where
    I: IntoIterator,
    I::Item: AsRef<std::ffi::OsStr>,
{
    let mut plain = false;
    let mut reduced_motion = false;
    for arg in args {
        match arg.as_ref().to_str() {
            Some("--plain") => plain = true,
            Some("--reduced-motion") => reduced_motion = true,
            _ => {}
        }
    }
    (plain, reduced_motion)
}

// ── Shared picker + registry-driven help (CR-24 / R10 CR-26) ────────

/// One resolved `/model` argument: a model id AND the catalog provider
/// that owns it. Unknown ids never reach the route authority — a
/// resolved selection is always a catalog route.
#[derive(Debug)]
pub(in super::super) struct ModelSelection {
    pub(in super::super) provider: String,
    pub(in super::super) model: String,
}

/// Resolve a `/model <rest>` argument against the SHARED catalog
/// projection ([`route_catalog`] — the same rows the model picker shows,
/// in the same order). Accepts a 1-based picker number, an exact
/// catalog model id, or a provider-qualified `provider::model` key; a
/// bare model id served by multiple providers is a typed ambiguity, a
/// typed-unavailable row reports its real reason, and anything else —
/// including plausible-looking literals — is a typed error, never a
/// guess at a model the route authority may not know.
pub(in super::super) fn resolve_model_selection(
    catalog: &[CatalogRoute],
    rest: &str,
) -> Result<ModelSelection, String> {
    let trimmed = rest.trim();
    if let Some((kind, model)) = super::super::parse_vendor_route(trimmed) {
        return resolve_model_selection(catalog, &format!("{}::{model}", kind.provider_id()));
    }
    if let Ok(n) = trimmed.parse::<usize>() {
        if let Some(route) = n.checked_sub(1).and_then(|i| catalog.get(i)) {
            if !route.selectable {
                return Err(format!(
                    "route {n} ({}) is unavailable: {}",
                    route.model,
                    route
                        .availability_note
                        .as_deref()
                        .unwrap_or("no configured credential")
                ));
            }
            return Ok(ModelSelection {
                provider: route.provider.clone(),
                model: route.model.clone(),
            });
        }
        return Err(format!(
            "no route {trimmed}; choose 1..={} (see `/model`)",
            catalog.len()
        ));
    }
    // `provider::model` qualifies the exact route row; a bare model id
    // resolves only when exactly ONE selectable route offers it — a
    // same-named model under distinct providers is a typed ambiguity,
    // never a first-match pick.
    if let Some((provider, model)) = trimmed.split_once(ROUTE_SELECTION_SEP) {
        if let Some(route) = catalog
            .iter()
            .find(|route| route.provider == provider && route.model == model)
        {
            if !route.selectable {
                return Err(format!(
                    "route '{trimmed}' is unavailable: {}",
                    route
                        .availability_note
                        .as_deref()
                        .unwrap_or("no configured credential")
                ));
            }
            return Ok(ModelSelection {
                provider: route.provider.clone(),
                model: route.model.clone(),
            });
        }
        // The route exists but declares other models. `run --model` accepts any model id on a
        // declared route, so the TUI does too (a wrong id surfaces as the provider's own error).
        if let Some(route) = catalog.iter().find(|route| route.provider == provider) {
            if !route.selectable {
                return Err(format!(
                    "route '{provider}' is unavailable: {}",
                    route
                        .availability_note
                        .as_deref()
                        .unwrap_or("no configured credential")
                ));
            }
            return Ok(ModelSelection {
                provider: route.provider.clone(),
                model: model.to_string(),
            });
        }
        // A `[provider-routes.<id>]` whose id is a built-in provider's (for example
        // `claude`, the Claude Code driver) is shadowed by it; say so instead of "unknown".
        if super::super::load_current_merged_config()
            .provider_routes
            .contains_key(provider)
        {
            return Err(format!(
                "route '{trimmed}' is not selectable: the id '{provider}' is taken by a built-in \
                 provider; rename the [provider-routes.{provider}] table (for example \
                 '{provider}-api') and select '{provider}-api{ROUTE_SELECTION_SEP}{model}'"
            ));
        }
        return Err(format!(
            "unknown route '{trimmed}'; use `/model` to pick from the catalog"
        ));
    }
    let selectable: Vec<&CatalogRoute> = catalog
        .iter()
        .filter(|route| route.model == trimmed && route.selectable)
        .collect();
    match selectable.len() {
        1 => {
            return Ok(ModelSelection {
                provider: selectable[0].provider.clone(),
                model: selectable[0].model.clone(),
            });
        }
        n if n > 1 => {
            let providers: Vec<&str> = selectable
                .iter()
                .map(|route| route.provider.as_str())
                .collect();
            return Err(format!(
                "model '{trimmed}' is served by multiple providers ({}); \
                 qualify it as '<provider>::{trimmed}'",
                providers.join(", ")
            ));
        }
        _ => {}
    }
    if let Some(route) = catalog_route_for_model(catalog, trimmed) {
        return Err(format!(
            "model '{trimmed}' is unavailable: {}",
            route
                .availability_note
                .as_deref()
                .unwrap_or("no configured credential")
        ));
    }
    Err(format!(
        "unknown model '{trimmed}'; use `/model` to pick from the catalog"
    ))
}

/// Render `/help` by iterating COMMAND_REGISTRY filtered to the
/// interactive surface — CR-24's fourth-surface requirement: any help
/// text this host renders must be a projection of the one registry, not
/// a hand-maintained list. `--all` adds the Advanced group.
pub(in super::super) fn render_registry_help(include_advanced: bool) -> String {
    use crate::cli::command_registry::{entries_in_group, HelpGroup};
    use std::fmt::Write as _;
    let groups: &[HelpGroup] = if include_advanced {
        &[HelpGroup::Common, HelpGroup::Advanced]
    } else {
        &[HelpGroup::Common]
    };
    let mut out = String::from("Commands (interactive surface):\n");
    for group in groups {
        for entry in entries_in_group(*group).filter(|e| e.surfaces.interactive) {
            let _ = write!(out, "  {:<12} {}", entry.name, entry.summary());
            if !entry.aliases.is_empty() {
                let _ = write!(out, " (aliases: {})", entry.aliases.join(", "));
            }
            out.push('\n');
        }
    }
    let custom = crate::custom_commands::popup_rows();
    if !custom.is_empty() {
        out.push_str("Custom commands:\n");
        for (name, summary) in custom {
            let _ = writeln!(out, "  /{name:<11} {summary}");
        }
    }
    out
}

#[cfg(test)]
mod effort_level_tests {
    use super::*;
    use rightkit_llm::agent_providers::model_metadata::{ModelCapability, ModelTier};

    fn capability(efforts: Option<&[&str]>) -> ModelCapability {
        ModelCapability {
            slug: "openai/gpt-6.1-sol".to_string(),
            prompt_per_m: 1.25,
            completion_per_m: 10.0,
            cache_read_per_m: None,
            context_window_tokens: 400_000,
            compaction_trigger_percent: 70,
            compaction_reserve_tokens: 32_768,
            compaction_max_output_tokens: 20_000,
            tier: ModelTier::Capable,
            reasoning: 3,
            supported_efforts: efforts.map(|ids| ids.iter().map(|id| id.to_string()).collect()),
            tool_schema_class: "openai".to_string(),
            vision: true,
            long_context_threshold_tokens: None,
            long_prompt_per_m: None,
            long_completion_per_m: None,
        }
    }

    #[test]
    fn xhigh_and_max_are_accepted_when_the_model_declares_them() {
        let declared = capability(Some(&["low", "medium", "high", "xhigh", "max"]));
        assert_eq!(
            supported_effort_ids(Some(&declared)),
            Some(vec!["low", "medium", "high", "xhigh", "max"])
        );
        assert_eq!(
            validate_effort_for_route("openai/gpt-6.1-sol", Some(&declared), None, "max"),
            Ok("max".to_string())
        );
        assert_eq!(
            validate_effort_for_route("openai/gpt-6.1-sol", Some(&declared), None, "xhigh"),
            Ok("xhigh".to_string())
        );
    }

    #[test]
    fn an_effort_the_model_does_not_declare_is_still_refused() {
        let narrow = capability(Some(&["low", "medium", "high"]));
        assert!(
            validate_effort_for_route("openai/gpt-6.1-sol", Some(&narrow), None, "max").is_err()
        );
    }
}

#[cfg(test)]
mod interactive_loop_tests {
    use super::*;
    use rightkit_agent_policy::PermissionMode;
    use std::sync::{Arc, Mutex};

    type Sent = (Option<String>, Option<PermissionMode>);

    /// What each turn the piped loop runs over `input` would send: (effort, permission mode).
    async fn piped_turns(input: &str, launch_mode: Option<PermissionMode>) -> Vec<Sent> {
        let seen: Arc<Mutex<Vec<Sent>>> = Arc::default();
        let sink = Arc::clone(&seen);
        run_loop(
            std::io::Cursor::new(input.as_bytes().to_vec()),
            InteractiveLaunch {
                session_id: "effort-loop-test",
                provider: "openrouter",
                initial_model: None,
                initial_workspace: None,
                initial_effort: None,
                initial_prompt: None,
                initial_permission_mode: launch_mode,
            },
            move |args| {
                sink.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((args.effort, args.permission_mode));
                async { 0 }
            },
        )
        .await;
        let turns = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
        turns
    }

    #[tokio::test]
    async fn a_bare_effort_command_keeps_the_earlier_choice() {
        let turns = piped_turns("/effort high\n/effort\nhi\n", None).await;
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].0.as_deref(), Some("high"));
    }

    #[tokio::test]
    async fn a_piped_session_applies_the_launch_permission_mode_to_its_turns() {
        let turns = piped_turns("hi\n", Some(PermissionMode::Plan)).await;
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].1, Some(PermissionMode::Plan));
    }
}

#[cfg(test)]
mod staged_prompt_tests {
    use super::*;
    use rightkit_agent_policy::PermissionMode;

    #[tokio::test]
    async fn the_typed_part_is_expanded_and_the_rest_is_sent_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = folder.path().to_str().unwrap();
        let events = std::sync::Mutex::new(std::collections::VecDeque::new());
        let control = super::super::super::RunCancellation::new();
        *STAGED_INLINE_PROMPT.lock().unwrap() = Some("say !{echo inline-ok}".to_string());
        let prompt = "context !{kept}\nsay !{echo inline-ok}".to_string();
        let staged = take_staged_inline_prompt(&prompt);
        assert!(STAGED_INLINE_PROMPT.lock().unwrap().is_none());
        let sent = expand_staged_prompt(
            prompt,
            staged,
            PermissionMode::Bypass,
            workspace,
            &events,
            &control,
        )
        .await
        .unwrap();
        assert_eq!(sent, "context !{kept}\nsay inline-ok");
        let plain = expand_staged_prompt(
            "no !{marker} was typed".to_string(),
            None,
            PermissionMode::Bypass,
            workspace,
            &events,
            &control,
        )
        .await;
        assert_eq!(plain.as_deref(), Some("no !{marker} was typed"));
    }
}
