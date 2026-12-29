//! The adapters behind [`super::calls::CallAdapter`] and what the `@` picker can call.
//!
//! * **An existing session** gets the ordinary exact-session send, from a return address made for
//!   the call, so its reply lands in that call's own inbox ([`reply_of`]). It runs under its own
//!   permissions, which the call does not change.
//! * **A new model chat** and a **registered agent** are a fresh `claude -p` session in an empty
//!   folder, on the chosen profile, with no MCP servers, hooks, settings or instructions files.
//!   Only the brief and the shared context go in. A provider with no enforceable no-tools mode is
//!   refused as unsupported.

use super::Store;
use super::calls::Authority;
use super::calls::CallRecord;
use super::calls::Outcome;
use super::calls::Target as CallTo;
use super::capability::Access;
use super::random_hex;
use super::return_address;
use super::roster::Peer;
use rightkit_child_process::OwnedCommand;
use rightkit_child_process::RunOptions;
use serde::Deserialize;
use serde::Serialize;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

/// The app word of the return addresses made for calls.
pub const APP: &str = "chatcall";

/// How long a call's return address takes a reply.
pub const REPLY_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

/// How long a model or agent chat may take to answer.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Why a sent call is still unknown: the chat has the message.
pub const WAITING_DELIVERED: &str = "delivered; waiting for the reply";

/// Why a sent call is still unknown: the message waits for the chat.
pub const WAITING_QUEUED: &str = "queued for that chat; waiting for the reply";

/// The only tools a read-only agent may keep.
pub const READ_ONLY_TOOLS: [&str; 3] = ["Read", "Grep", "Glob"];

/// Variables that would replace the chosen profile's sign-in or tie the child to this chat.
pub const FOREIGN_ENV: [&str; 9] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_ENTRYPOINT",
];

/// A configured provider sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallProfile {
    pub provider: String,
    pub name: String,
    /// The `CLAUDE_CONFIG_DIR` of a Claude profile.
    pub config_dir: PathBuf,
    /// Why nothing may run on it (revoked, not signed in).
    pub unavailable: Option<String>,
}

/// A model the owner may start a chat on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallModel {
    pub provider: String,
    pub profile: String,
    pub model: String,
    pub label: String,
}

/// A registered agent as its host has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallAgent {
    pub agent_id: String,
    pub revision: String,
    pub name: String,
    pub provider: String,
    pub profile: String,
    pub model: String,
    pub instructions: String,
    pub tools: Vec<String>,
    /// Never given to the agent, even when `tools` names them.
    pub excluded_tools: Vec<String>,
}

/// What the host app has configured for calls.
#[derive(Debug, Clone, Default)]
pub struct CallSetup {
    pub profiles: Vec<CallProfile>,
    pub models: Vec<CallModel>,
    pub agents: Vec<CallAgent>,
    /// The Claude CLI ([`claude_binary`]).
    pub claude: Option<PathBuf>,
}

/// The Claude command-line accounts under `base` (`cli_accounts::default_base`) as profiles.
pub fn claude_profiles(base: &Path) -> Vec<CallProfile> {
    rightkit_ai_accounts::cli_accounts::list(base)
        .accounts
        .into_iter()
        .map(|account| CallProfile {
            provider: "claude".into(),
            unavailable: (!account.started).then(|| "not signed in".to_string()),
            config_dir: PathBuf::from(account.dir),
            name: account.name,
        })
        .collect()
}

/// The Claude CLI at its install locations, never from the `PATH`.
pub fn claude_binary() -> Option<PathBuf> {
    let home = rightkit_app_host::account_home();
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let mut candidates = vec![
        home.join(".claude").join("local").join(name),
        home.join(".local").join("bin").join(name),
    ];
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            let npm = PathBuf::from(appdata).join("npm");
            candidates.extend([npm.join("claude.cmd"), npm.join("claude.exe")]);
        }
    } else {
        candidates.push(PathBuf::from("/opt/homebrew/bin/claude"));
        candidates.push(PathBuf::from("/usr/local/bin/claude"));
    }
    candidates.into_iter().find(|c| c.is_file())
}

/// The whole text a called chat is sent: the brief and what was explicitly shared.
pub fn payload(record: &CallRecord) -> String {
    let mut text = record.intent.brief.clone();
    for shared in &record.intent.context {
        text.push_str("\n\n--- Shared context ---\n");
        text.push_str(shared);
    }
    text
}

/// One child chat to start: everything that reaches the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub session_id: String,
    pub args: Vec<String>,
    pub config_dir: PathBuf,
    pub stdin: String,
}

pub fn profile<'a>(
    setup: &'a CallSetup,
    provider: &str,
    name: &str,
) -> Result<&'a CallProfile, String> {
    if provider != "claude" {
        return Err(format!(
            "unsupported: {provider} has no mode in which all tools are enforced off"
        ));
    }
    let found = setup
        .profiles
        .iter()
        .find(|p| p.provider == provider && p.name == name)
        .ok_or_else(|| format!("no {provider} profile named {name}"))?;
    match &found.unavailable {
        Some(why) => Err(format!("profile {name} cannot be used: {why}")),
        None => Ok(found),
    }
}

/// The launch of a model or agent call, or why nothing may be launched. `session_id` is the new
/// chat's UUID.
pub fn plan(setup: &CallSetup, record: &CallRecord, session_id: &str) -> Result<Launch, String> {
    let (provider, name, model, instructions, tools) = match &record.intent.target.target {
        CallTo::ExistingSession { .. } => return Err("that call starts no chat".into()),
        CallTo::NewModelChat {
            provider,
            profile,
            model,
        } => {
            if !setup
                .models
                .iter()
                .any(|m| &m.provider == provider && &m.profile == profile && &m.model == model)
            {
                return Err("that model is not configured on that profile".into());
            }
            (provider, profile, model, None, Vec::new())
        }
        CallTo::RegisteredAgent { agent_id, revision } => {
            let agent = setup
                .agents
                .iter()
                .find(|a| &a.agent_id == agent_id)
                .ok_or("that agent is not registered")?;
            if &agent.revision != revision {
                return Err("that agent has changed since it was chosen".into());
            }
            let tools = match record.intent.authority {
                Authority::NoTools => Vec::new(),
                Authority::ReadOnly => agent
                    .tools
                    .iter()
                    .filter(|t| {
                        READ_ONLY_TOOLS.contains(&t.as_str()) && !agent.excluded_tools.contains(t)
                    })
                    .cloned()
                    .collect(),
            };
            (
                &agent.provider,
                &agent.profile,
                &agent.model,
                Some(&agent.instructions),
                tools,
            )
        }
    };
    let profile = profile(setup, provider, name)?;
    if model.is_empty() || model.starts_with('-') {
        return Err("that is not a model name".into());
    }
    let mut args: Vec<String> = [
        "-p",
        "--safe-mode",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--setting-sources",
        "",
        "--output-format",
        "json",
        "--model",
        model,
        "--session-id",
        session_id,
        "--tools",
    ]
    .map(String::from)
    .to_vec();
    args.push(tools.join(","));
    if let Some(instructions) = instructions {
        args.push("--system-prompt".into());
        args.push(instructions.clone());
    }
    Ok(Launch {
        session_id: session_id.to_string(),
        args,
        config_dir: profile.config_dir.clone(),
        stdin: payload(record),
    })
}

pub fn uuid() -> String {
    let hex = random_hex(16);
    format!(
        "{}-{}-4{}-a{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    )
}

/// What `claude -p --output-format json` said.
pub fn outcome_of(success: bool, stdout: &[u8]) -> Outcome {
    let value: serde_json::Value = serde_json::from_slice(stdout).unwrap_or_default();
    match value["result"].as_str() {
        Some(answer) if success && value["is_error"] != true => {
            Outcome::Answered(answer.to_string())
        }
        Some(error) => Outcome::Refused(super::envelope::plain_label(error, 300)),
        None => Outcome::Unknown("the chat ended without a readable answer".into()),
    }
}

pub fn run(claude: &Path, launch: &Launch) -> Result<Outcome, String> {
    let folder = std::env::temp_dir().join(format!("chat-call-{}", launch.session_id));
    rightkit_fs::private_cached::ensure_dir(&folder).map_err(|e| e.to_string())?;
    let mut command = OwnedCommand::new(claude);
    command
        .command_mut()
        .args(&launch.args)
        .current_dir(&folder)
        .env("CLAUDE_CONFIG_DIR", &launch.config_dir);
    for name in FOREIGN_ENV {
        command.command_mut().env_remove(name);
    }
    let done = rightkit_child_process::run_command(
        command,
        Some(launch.stdin.as_bytes()),
        &RunOptions::new(RUN_TIMEOUT),
    );
    // Left behind if the program wrote there.
    let _ = std::fs::remove_dir(&folder);
    Ok(match done {
        Ok(done) if done.timed_out => Outcome::Unknown("no answer in time".into()),
        Ok(done) => outcome_of(done.status.success(), &done.stdout.bytes),
        Err(e) => Outcome::Unknown(format!("lost the chat: {}", e.kind())),
    })
}

/// Names the exact session a picker row was made from.
pub fn generation_of(peer: &Peer) -> String {
    let parts = [&peer.device, &peer.session, &peer.kind, &peer.account].map(String::as_str);
    let digest = rightkit_fs::digest::sha256_bytes(parts.join("\0").as_bytes());
    digest.chars().take(16).collect()
}

/// The reply a call to an existing session has received, if any.
pub fn reply_of(store: &Store, call_id: &str) -> Option<String> {
    let key = format!("{}.{APP}.{call_id}", return_address::KIND);
    store
        .read_inbox(&key)
        .first()
        .map(|entry| entry.env.body.clone())
}

/// A chat the picker offers.
#[derive(Debug, Clone, Serialize)]
pub struct SessionOption {
    pub device: String,
    pub session_id: String,
    pub generation: String,
    pub title: String,
    pub provider: String,
    pub account: String,
    pub project: String,
    #[serde(rename = "updatedMs")]
    pub updated_ms: Option<u64>,
    pub unavailable: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelOption {
    pub provider: String,
    pub profile: String,
    pub model: String,
    pub label: String,
    pub account: String,
    pub unavailable: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentOption {
    pub agent_id: String,
    pub revision: String,
    pub name: String,
    pub unavailable: Option<String>,
}

/// The `ChatCallCatalog` of `chatCalls.ts`.
#[derive(Debug, Clone, Serialize)]
pub struct Catalog {
    pub sessions: Vec<SessionOption>,
    pub models: Vec<ModelOption>,
    pub agents: Vec<AgentOption>,
}

/// Everything the `@` picker offers.
pub fn catalog(setup: &CallSetup, peers: &[Peer]) -> Catalog {
    let sessions = peers
        .iter()
        .map(|p| SessionOption {
            device: p.device.clone(),
            session_id: p.session.clone(),
            generation: generation_of(p),
            title: p.name.clone(),
            provider: p.kind.clone(),
            account: p.account.clone(),
            project: Path::new(&p.cwd)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            updated_ms: p.updated_ms,
            unavailable: match p.capability.as_ref().map(|c| &c.send) {
                Some(Access::LinkOnly { reason }) => Some(reason.clone()),
                _ => None,
            },
        })
        .collect();
    let models = setup
        .models
        .iter()
        .map(|m| ModelOption {
            provider: m.provider.clone(),
            profile: m.profile.clone(),
            model: m.model.clone(),
            label: m.label.clone(),
            account: String::new(),
            unavailable: profile(setup, &m.provider, &m.profile).err(),
        })
        .collect();
    let agents = setup
        .agents
        .iter()
        .map(|a| AgentOption {
            agent_id: a.agent_id.clone(),
            revision: a.revision.clone(),
            name: a.name.clone(),
            unavailable: profile(setup, &a.provider, &a.profile).err(),
        })
        .collect();
    Catalog {
        sessions,
        models,
        agents,
    }
}

/// The state word of `chatCalls.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardState {
    Queued,
    PickedUp,
    Replied,
    Refused,
    Expired,
    Unknown,
}

/// The `CallUpdate` of `chatCalls.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardUpdate {
    #[serde(rename = "callId")]
    pub call_id: String,
    pub state: CardState,
    pub body: Option<String>,
}

/// What a call's card shows now.
pub fn card_of(record: &CallRecord, now_ms: u64) -> CardUpdate {
    use super::calls::CallState;
    let (state, body) = match record.state {
        CallState::Proposed | CallState::Queued => (CardState::Queued, None),
        CallState::Running => (CardState::PickedUp, None),
        CallState::Answered => (CardState::Replied, record.answer.clone()),
        CallState::Refused => (CardState::Refused, record.reason.clone()),
        CallState::Expired => (CardState::Expired, None),
        CallState::Unknown if now_ms < record.intent.expires_ms => match record.reason.as_deref() {
            Some(WAITING_DELIVERED) => (CardState::PickedUp, None),
            Some(WAITING_QUEUED) => (CardState::Queued, None),
            _ => (CardState::Unknown, record.reason.clone()),
        },
        CallState::Unknown => (CardState::Unknown, record.reason.clone()),
    };
    CardUpdate {
        call_id: record.intent.call_id.clone(),
        state,
        body,
    }
}
