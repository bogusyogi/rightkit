//! Configure and run session hooks with a single daemon-wide revocation registry.
use rightkit_hooks::agent_hooks::{
    ConfiguredHooks, HookBus, HookEvent, HookKind, HookRegistry, IdentifiedHook,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
    time::Duration,
};
/// The hooks a daemon-side runner serves, identified, plus its shared services.
#[derive(Clone, Default)]
pub struct HookRunnerConfig {
    pub hooks: Vec<IdentifiedHook>,
    pub mcp: Option<Arc<rightkit_mcp::agent_mcp::McpManager>>,
    /// Shared, daemon-wide revocation registry consulted by the runner per
    /// event. `None` = runner ignores revocations.
    pub revoked: Option<Arc<HookRegistry>>,
    /// The session workspace a project hook's revocation is scoped to. `None` falls back to the
    /// daemon's cwd.
    pub workspace_root: Option<std::path::PathBuf>,
    /// The session's MCP channel, which a server's `allowedChannels` is checked against.
    pub mcp_channel: String,
}

impl HookRunnerConfig {
    /// Every hook `bus` serves (config key, project file, JSON environment variable). An invalid
    /// surface yields no hooks here; the engine's chain reports it and fails `PreToolUse` closed.
    fn from_bus(bus: &HookBus) -> Self {
        Self {
            hooks: bus.inventory().unwrap_or_default(),
            mcp: None,
            revoked: None,
            workspace_root: None,
            mcp_channel: String::new(),
        }
    }

    /// Whether the runner has anything to do: a URL or MCP hook anywhere.
    fn is_empty(&self) -> bool {
        !self.hooks.iter().any(runner_serves)
    }

    fn needs_mcp(&self) -> bool {
        self.hooks
            .iter()
            .any(|hook| hook.spec.kind == HookKind::Mcp)
    }
}

/// Whether the daemon runner (not the engine chain) serves `hook`.
fn runner_serves(hook: &IdentifiedHook) -> bool {
    hook.spec.kind != HookKind::Command
}

/// Names the host to the hook crate: the prefix of the variables hooks read and receive and the
/// folder of the project hook file. The hook crate keeps the first choice (a start-up path may
/// have made it already, with the same names), so this is safe to call on every bus build.
fn init_hook_conventions() {
    rightkit_hooks::agent_hooks::set_env_prefix(rightkit_agent_config::env_prefix());
    rightkit_hooks::agent_hooks::set_state_dir_name(rightkit_agent_config::state_dir_name());
}

/// Read the hooks of one session's workspace into `bus` (tools rule 58): the `[hooks]` key
/// (user layer always; the workspace layer only when trusted) and the project hook file (trusted
/// workspaces only). An unreadable or invalid project file, or one whose bytes changed since it
/// was pinned at approval (`project_hook_pin_error`), is carried as an error so `PreToolUse`
/// fails closed rather than dropping the hooks.
pub fn configure_session_hooks(bus: &HookBus, workspace_root: &Path) {
    init_hook_conventions();
    let trusted = rightkit_agent_config::is_workspace_trusted(workspace_root);
    let config =
        rightkit_agent_config::ConfigLoader::new().load_files_for_workspace(workspace_root);
    let configured = if rightkit_agent_server_host::harness_options::run_tests() {
        rightkit_agent_server_workspace::completion_tests::with_stop_gate(
            config.hooks.as_document(),
        )
    } else {
        config.hooks.as_document()
    };
    let mut hooks = ConfiguredHooks::new(configured.clone(), None);
    let pin_error = if trusted {
        project_hook_pin_error(workspace_root)
    } else {
        None
    };
    if let Some(error) = pin_error {
        hooks = hooks.with_error(error);
    } else {
        match rightkit_hooks::agent_hooks::chain::load_project_hook_file(workspace_root, trusted) {
            Ok(project) => hooks = ConfiguredHooks::new(configured, project),
            Err(error) => hooks = hooks.with_error(error),
        }
    }
    for warning in hooks.warnings() {
        tracing::warn!(warning = %warning, "hook configuration");
    }
    bus.set_configured_hooks(hooks);
    // Events the engine fires through the chain are not on the bus, so the chain hands their `url`
    // hooks to the same bounded fire-and-forget POST the runner uses.
    bus.set_url_sink(Arc::new(|url: String, body: Value| {
        post_http_hook(url, body)
    }));
    // The engine runs the command hooks of every event through this bus, so the
    // bus must honour `/hooks/revoke` by the same stable key the list, test and runner paths use
    // (audit 2026-11-05 round 2, finding 3). The registry is read on every chain run, so a
    // revocation made after the session started applies to its next event.
    let scope = workspace_scope(workspace_root);
    bus.set_revocation_filter(Arc::new(move |hook: &IdentifiedHook| {
        shared_registry().is_revoked(&hook_revocation_key(hook, &scope))
    }));
}

/// POL-13: refuse a project hook file whose bytes changed since it was approved. A missing or
/// unreadable file is not this function's concern: `load_project_hook_file` reports it. The
/// first time a trusted workspace's hook file is seen it is pinned; trusting the workspace
/// again clears the pin.
fn project_hook_pin_error(workspace_root: &Path) -> Option<String> {
    let file = workspace_root
        .join(rightkit_hooks::agent_hooks::state_dir_name())
        .join("hooks.json");
    let bytes = std::fs::read(&file).ok()?;
    let store = rightkit_agent_config::definition_pins::pin_store_path("hook-sets.json")?;
    let scope = rightkit_agent_config::workspace_trust_key(&workspace_scope(workspace_root));
    let digest = rightkit_agent_config::definition_pins::digest_of_bytes(&bytes);
    match rightkit_agent_config::definition_pins::check_or_pin(&store, &scope, "hooks.json", &digest) {
        rightkit_agent_config::definition_pins::PinCheck::Changed { pinned } => Some(format!(
            "the project hook file {} changed since it was approved (approved sha256 {}, now {}); none of its hooks ran. Review the file, then approve it again with `{} trust` (or the trust control of the app), which pins the current file.",
            file.display(),
            &pinned[..pinned.len().min(12)],
            &digest[..digest.len().min(12)],
            rightkit_agent_server_host::host_identity::app()
        )),
        _ => None,
    }
}

/// A throwaway bus carrying the daemon-wide view of the hooks (the user config, then the JSON
/// environment variable) for the status, list and test routes.
pub fn daemon_wide_bus() -> HookBus {
    let bus = HookBus::new(1);
    let workspace = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    configure_session_hooks(&bus, &workspace);
    bus
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HttpHookPayload {
    event: String,
    session_id: String,
    tool: Option<String>,
    is_error: Option<bool>,
    role: Option<String>,
    success: Option<bool>,
    message: Option<String>,
    /// Staged diff content for PreCommit hooks.
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<String>,
}

/// `confine` is the session's sandbox requirement (`--safe-mode`). Hook MCP
/// servers are operator-authored, not model-authored: outside safe mode they
/// run unconfined (a typed, recorded opt-out on the launch context). In safe
/// mode every launch is AppContainer/Seatbelt/Landlock-confined and fails closed.
pub fn spawn_hook_runner_for_workspace(
    bus: &HookBus,
    workspace_root: &Path,
    confine: bool,
    mcp_channel: &str,
) {
    // The caller has already installed the session's hooks with `configure_session_hooks`.
    let mut config = HookRunnerConfig::from_bus(bus);
    config.workspace_root = Some(workspace_root.to_path_buf());
    config.mcp_channel = mcp_channel.to_string();
    // Honor the operator's hook revocations via the daemon-wide registry.
    config.revoked = Some(shared_registry());
    if config.is_empty() {
        return;
    }
    if !config.needs_mcp() {
        spawn_hook_runner_with_config(bus, config);
        return;
    }
    let load = load_hook_mcp(workspace_root.to_path_buf(), confine);
    spawn_hook_runner_loading_mcp(bus, config, load);
}

async fn load_hook_mcp(
    workspace_root: std::path::PathBuf,
    confine: bool,
) -> Option<Arc<rightkit_mcp::agent_mcp::McpManager>> {
    let governor =
        match rightkit_agent_coding_tools::process_resource_authority::require_process_resource_governor() {
            Ok(governor) => governor,
            Err(error) => {
                tracing::warn!(error = %error, "MCP hook transport setup denied: process resource authority unavailable");
                return None;
            }
        };
    let launcher: Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter> = Arc::new(
        rightkit_agent_coding_tools::process_resource_authority::GovernedProcessLaunchAdapter::new(
            rightkit_agent_coding_tools::shell::NativeCommandSandboxAdapter,
            governor,
            rightkit_agent_coding_tools::process_resource_authority::ResourceKind::Mcp,
            true,
        ),
    );
    Some(Arc::new(
        rightkit_mcp::agent_mcp::config::load_with_process_launcher(
            Some(&workspace_root),
            launcher,
            rightkit_sandbox::execution::ProcessLaunchContext {
                workspace_root: workspace_root.to_string_lossy().into_owned(),
                sandbox_profile: Some("mcp-hook".to_string()),
                sandbox_required: confine,
                network_required: false,
            },
        )
        .await,
    ))
}

/// URL hooks start at once; MCP hooks hold their events until `load` has the servers.
fn spawn_hook_runner_loading_mcp(
    bus: &HookBus,
    config: HookRunnerConfig,
    load: impl std::future::Future<Output = Option<Arc<rightkit_mcp::agent_mcp::McpManager>>>
        + Send
        + 'static,
) {
    let (mcp_hooks, other_hooks): (Vec<_>, Vec<_>) = config
        .hooks
        .iter()
        .cloned()
        .partition(|hook| hook.spec.kind == HookKind::Mcp);
    spawn_hook_runner_with_config(
        bus,
        HookRunnerConfig {
            hooks: other_hooks,
            ..config.clone()
        },
    );
    // Subscribed here, not after the load, so no event published meanwhile is lost.
    let events = queue_events(bus);
    let mut config = HookRunnerConfig {
        hooks: mcp_hooks,
        ..config
    };
    tokio::spawn(async move {
        let Some(manager) = load.await else {
            return;
        };
        config.mcp = Some(manager);
        run_hooks(events, config).await;
    });
}

/// The bus keeps only a bounded backlog, so events are taken off it as they arrive.
fn queue_events(bus: &HookBus) -> tokio::sync::mpsc::UnboundedReceiver<HookEvent> {
    let mut sub = bus.subscribe();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(event) = sub.recv().await {
            if tx.send(event).is_err() {
                break;
            }
        }
    });
    rx
}

pub fn spawn_hook_runner_with_config(bus: &HookBus, config: HookRunnerConfig) {
    if config.is_empty() {
        return;
    }
    let events = queue_events(bus);
    tokio::spawn(run_hooks(events, config));
}

async fn run_hooks(
    mut events: tokio::sync::mpsc::UnboundedReceiver<HookEvent>,
    config: HookRunnerConfig,
) {
    let registry = config.revoked.clone();
    let workspace_root = config.workspace_root.clone().unwrap_or_else(|| {
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
    });
    // M4: revocation is keyed on each hook's stable identity in this workspace, not its list
    // position, so a reordered hook file can neither revive a revoked hook nor block another.
    let scope = workspace_scope(&workspace_root);
    let revocation_keys: Vec<String> = config
        .hooks
        .iter()
        .map(|hook| hook_revocation_key(hook, &scope))
        .collect();
    while let Some(ev) = events.recv().await {
        let reg_ref = registry.as_deref();
        let is_revoked = |key: &str| -> bool { reg_ref.is_some_and(|r| r.is_revoked(key)) };
        let session_id = ev.session_id().to_string();
        let (payload, tool, failed) = match &ev {
            HookEvent::PreToolUse { session_id, tool } => (
                hook_payload("PreToolUse", session_id, Some(tool), None),
                Some(tool.as_str()),
                false,
            ),
            HookEvent::PostToolUse {
                session_id,
                tool,
                is_error,
            } => (
                hook_payload("PostToolUse", session_id, Some(tool), Some(*is_error)),
                Some(tool.as_str()),
                *is_error,
            ),
            HookEvent::UserPromptSubmit { session_id } => (
                hook_payload("UserPromptSubmit", session_id, None, None),
                None,
                false,
            ),
            HookEvent::Notification {
                session_id,
                message,
            } => (
                hook_payload("Notification", session_id, None, None).with_message(message),
                None,
                false,
            ),
            HookEvent::SubagentStop {
                session_id,
                role,
                success,
            } => (
                hook_payload("SubagentStop", session_id, None, None).with_subagent(role, *success),
                None,
                false,
            ),
            HookEvent::PreCommit { session_id, diff } => (
                hook_payload("PreCommit", session_id, None, None).with_diff(diff),
                None,
                false,
            ),
            other => (
                hook_payload(other.name(), other.session_id(), None, None),
                None,
                false,
            ),
        };
        // A failed tool call fires `PostToolUseFailure` after its `PostToolUse` (tools rule 58).
        let mut names = vec![ev.name()];
        if failed {
            names.push("PostToolUseFailure");
        }
        for name in names {
            let mut payload = payload.clone();
            payload.event = name.to_string();
            for (hook, key) in config
                .hooks
                .iter()
                .zip(&revocation_keys)
                .filter(|(hook, _)| hook.event == name)
            {
                if !runner_serves(hook) || is_revoked(key.as_str()) || !hook.spec.matches(tool) {
                    continue;
                }
                match hook.spec.kind {
                    HookKind::Command => {}
                    HookKind::Url => post_http_hook(hook.spec.command.clone(), payload.clone()),
                    HookKind::Mcp => {
                        if let Some(manager) = &config.mcp {
                            invoke_mcp_hook(
                                manager.clone(),
                                hook.spec.command.clone(),
                                payload.clone(),
                                session_id.clone(),
                                config.mcp_channel.clone(),
                            );
                        }
                    }
                }
            }
        }
    }
}

fn hook_payload(
    event: &str,
    session: &str,
    tool: Option<&str>,
    is_error: Option<bool>,
) -> HttpHookPayload {
    HttpHookPayload {
        event: event.to_string(),
        session_id: session.to_string(),
        tool: tool.map(str::to_string),
        is_error,
        role: None,
        success: None,
        message: None,
        diff: None,
    }
}

impl HttpHookPayload {
    fn with_message(mut self, message: &str) -> Self {
        self.message = Some(message.to_string());
        self
    }

    fn with_subagent(mut self, role: &str, success: bool) -> Self {
        self.role = Some(role.to_string());
        self.success = Some(success);
        self
    }

    fn with_diff(mut self, diff: &str) -> Self {
        self.diff = Some(diff.to_string());
        self
    }
}

fn post_http_hook(url: String, payload: impl Serialize + Send + 'static) {
    tokio::spawn(async move {
        // Fire-and-forget: the hook URL is operator-configured, so its host alone may
        // resolve privately; the call is bounded to 5s and any failure is ignored.
        let Ok(client) =
            rightkit_agent_daemon::http_client::endpoint_client(&url, Duration::from_secs(5))
        else {
            return;
        };
        let Ok(request) = rightkit_http::Request::post(url).json(&payload) else {
            return;
        };
        let _ = client.send_any(&request).await;
    });
}

fn invoke_mcp_hook(
    manager: Arc<rightkit_mcp::agent_mcp::McpManager>,
    tool_name: String,
    payload: HttpHookPayload,
    session_id: String,
    channel: String,
) {
    tokio::spawn(async move {
        // The same channel gate as a model's call to this server.
        if rightkit_mcp::agent_mcp::parse_qualified_name(&tool_name)
            .is_some_and(|(server, _)| !manager.is_channel_allowed(&server, &channel))
        {
            tracing::warn!(tool = %tool_name, channel = %channel, "MCP hook denied: the server is not allowed on this channel");
            return;
        }
        let args = serde_json::to_value(payload).unwrap_or_else(|_| serde_json::json!({}));
        let _ = tokio::time::timeout(
            Duration::from_secs(5),
            manager.invoke(&tool_name, args, Some(&session_id)),
        )
        .await;
    });
}

/// The scope a hook's revocation identity lives in: the session workspace, canonicalised when
/// it exists so `/ws` and `/ws/.` name the same scope on every OS.
pub fn workspace_scope(workspace_root: &Path) -> String {
    std::fs::canonicalize(workspace_root)
        .unwrap_or_else(|_| workspace_root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// Prefix of a stable hook revocation key.
pub const HOOK_KEY_PREFIX: &str = "hook:";

/// Stable revocation identity of `hook` (audit 2026-11-05 M4): `hook:<event>:<origin>:<digest>`,
/// where the digest covers what the hook does (kind, matcher, command), not where it sits in the
/// list. A project hook belongs to one workspace, so its digest also covers `scope`; a hook from
/// the operator's own config or `<PREFIX>_HOOKS_JSON` is the same hook in every workspace and a
/// revocation of it holds everywhere. The timeout is left out, so retuning it does not un-revoke.
pub fn hook_revocation_key(hook: &IdentifiedHook, scope: &str) -> String {
    let workspace = if hook.origin == "project" { scope } else { "" };
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    for part in [
        workspace,
        hook.event.as_str(),
        hook.origin,
        hook.spec.kind.as_str(),
        hook.spec.matcher.as_deref().unwrap_or(""),
        hook.spec.command.as_str(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(&[0]);
    }
    let digest: String = hasher.finalize_bytes()[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{HOOK_KEY_PREFIX}{}:{}:{digest}", hook.event, hook.origin)
}

/// Daemon-wide hook revocation registry. Initialised lazily on first access
///.
static REGISTRY: OnceLock<std::sync::Mutex<Arc<HookRegistry>>> = OnceLock::new();

/// Return a clone of the daemon-wide registry, initialising on first use.
pub fn shared_registry() -> Arc<HookRegistry> {
    REGISTRY
        .get_or_init(|| std::sync::Mutex::new(Arc::new(HookRegistry::default())))
        .lock()
        .expect("REGISTRY mutex poisoned")
        .clone()
}

#[cfg(test)]
mod hook_runner_tests {
    use super::*;
    use rightkit_mcp::agent_mcp::{
        McpChannelPermissions, McpError, McpManager, McpResourceContent, McpResourceDef,
        McpToolDef, McpToolResult, McpTransport,
    };
    use serde_json::json;

    /// A server with one `ping` tool that reports the session of each call.
    struct Ping(tokio::sync::mpsc::UnboundedSender<String>);

    #[async_trait::async_trait]
    impl McpTransport for Ping {
        async fn list_tools(&self) -> Result<Vec<McpToolDef>, McpError> {
            Ok(vec![McpToolDef {
                name: "ping".into(),
                description: String::new(),
                annotations: Default::default(),
                input_schema: json!({"type": "object"}),
                restricted_server: false,
            }])
        }

        async fn call_tool(
            &self,
            _name: &str,
            _args: Value,
            session_id: Option<&str>,
        ) -> Result<McpToolResult, McpError> {
            let _ = self.0.send(session_id.unwrap_or_default().to_string());
            Ok(McpToolResult {
                content: String::new(),
                is_error: false,
            })
        }

        async fn list_resources(&self) -> Result<Vec<McpResourceDef>, McpError> {
            Ok(Vec::new())
        }

        async fn read_resource(&self, uri: &str) -> Result<McpResourceContent, McpError> {
            Err(McpError::ResourceNotFound(uri.to_string()))
        }
    }

    fn ping_manager() -> (
        Arc<McpManager>,
        tokio::sync::mpsc::UnboundedReceiver<String>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut manager = McpManager::new();
        manager.register("srv", Arc::new(Ping(tx)));
        manager.register_channel_permissions(
            "srv",
            McpChannelPermissions {
                allowed_channels: vec!["desktop".into()],
                allow_mutating: true,
            },
        );
        (Arc::new(manager), rx)
    }

    fn runner_config(hooks: Value, mcp_channel: &str) -> (HookBus, HookRunnerConfig) {
        let bus = HookBus::new(8);
        bus.set_configured_hooks(ConfiguredHooks::new(None, Some(hooks)));
        let mut config = HookRunnerConfig::from_bus(&bus);
        config.mcp_channel = mcp_channel.to_string();
        (bus, config)
    }

    fn tool_use(session_id: &str) -> HookEvent {
        HookEvent::PreToolUse {
            session_id: session_id.into(),
            tool: "shell".into(),
        }
    }

    #[tokio::test]
    async fn an_event_published_while_mcp_servers_load_reaches_url_and_mcp_hooks() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        let (bus, config) = runner_config(
            json!({"PreToolUse": [
                {"type": "url", "command": url},
                {"type": "mcp", "command": "mcp__srv__ping"},
            ]}),
            "desktop",
        );
        let (loaded, load) = tokio::sync::oneshot::channel();
        spawn_hook_runner_loading_mcp(&bus, config, async move { load.await.ok() });
        bus.publish(tool_use("early"));

        tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("the URL hook does not wait for the MCP servers")
            .unwrap();
        let (manager, mut calls) = ping_manager();
        assert!(loaded.send(manager).is_ok());
        let call = tokio::time::timeout(Duration::from_secs(5), calls.recv()).await;
        assert_eq!(call.unwrap().as_deref(), Some("early"));
    }

    #[tokio::test]
    async fn an_mcp_hook_does_not_run_a_server_limited_to_another_channel() {
        let hooks = json!({"PreToolUse": [{"type": "mcp", "command": "mcp__srv__ping"}]});
        let (manager, mut calls) = ping_manager();
        let buses: Vec<HookBus> = ["schedule", "desktop"]
            .into_iter()
            .map(|channel| {
                let (bus, mut config) = runner_config(hooks.clone(), channel);
                config.mcp = Some(manager.clone());
                spawn_hook_runner_with_config(&bus, config);
                bus.publish(tool_use(channel));
                bus
            })
            .collect();

        let call = tokio::time::timeout(Duration::from_secs(5), calls.recv()).await;
        assert_eq!(call.unwrap().as_deref(), Some("desktop"));
        let other = tokio::time::timeout(Duration::from_millis(200), calls.recv()).await;
        assert!(other.is_err(), "the schedule session must not reach it");
        drop(buses);
    }
}
