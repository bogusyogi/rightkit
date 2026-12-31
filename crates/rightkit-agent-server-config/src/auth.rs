use rightkit_agents::driver_host::{ClaudeAccountIdentity, ClaudeAccountLaunch};

/// The Claude account a session selected, resolved to launch inputs plus the non-secret
/// identity stamped onto its rate-limit and cost events.
pub struct ResolvedClaudeAccount {
    pub launch: ClaudeAccountLaunch,
    pub identity: ClaudeAccountIdentity,
}

/// Shared by every provider with per-account homes/keys (Claude and Codex): one code path.
pub fn account_for_selection(
    expected_provider: &str,
    account_id: &str,
    load_key: impl Fn(&str) -> Result<Option<String>, String>,
    load_profile: impl Fn(&str) -> Result<Option<(std::path::PathBuf, ClaudeAccountIdentity)>, String>,
) -> Result<Option<ResolvedClaudeAccount>, String> {
    let mut parts = account_id.split('/');
    let (kind, provider, tail) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(kind), Some(provider), Some(tail), None) => (kind, provider, tail),
        _ => return Err(format!("malformed account selection: {account_id}")),
    };
    if provider != expected_provider {
        return Ok(None);
    }
    match kind {
        "subscription" => {
            let (managed_home, identity) = load_profile(tail)?.ok_or_else(|| {
                format!("selected {provider} account {account_id} has no managed profile")
            })?;
            Ok(Some(ResolvedClaudeAccount {
                launch: ClaudeAccountLaunch::Subscription { managed_home },
                identity,
            }))
        }
        "api_key" => {
            let key = load_key(account_id)?.ok_or_else(|| {
                format!("selected {provider} account {account_id} has no stored API key")
            })?;
            Ok(Some(ResolvedClaudeAccount {
                launch: ClaudeAccountLaunch::ApiKey { key },
                identity: ClaudeAccountIdentity::api_key(provider, tail, tail),
            }))
        }
        _ => Err(format!("malformed account selection: {account_id}")),
    }
}

/// Resolve the session's selected Claude account (session selection, else project default,
/// else none). Never picks another account.
pub fn resolve_claude_account(
    session_id: &str,
    project: &str,
) -> Result<Option<ResolvedClaudeAccount>, String> {
    resolve_provider_account("claude", session_id, project)
}

pub fn resolve_provider_account(
    provider_name: &'static str,
    session_id: &str,
    project: &str,
) -> Result<Option<ResolvedClaudeAccount>, String> {
    let store = match rightkit_agent_config::accounts::AccountStore::default_location() {
        Ok(store) => store,
        Err(rightkit_agent_config::accounts::AccountsError::NoStateRoot) => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let Some(account_id) = store
        .resolve(Some(session_id), Some(project))
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let mut resolved = account_for_selection(
        provider_name,
        &account_id,
        |id| {
            rightkit_llm::agent_providers::client::load_account_key(id)
                .map_err(|error| error.to_string())
        },
        |label| {
            let provider =
                rightkit_agents::driver_host::cli_runtime::CliProviderId::new(provider_name);
            let record =
                rightkit_agents::driver_host::cli_runtime::profile::load_profile(&provider, label)
                    .map_err(|error| error.to_string())?;
            // A managed profile, else a folder the user linked (Claude only): its config home.
            let home = match record {
                Some(record) => Some(record.managed_home),
                None if provider_name == "claude" => {
                    let linked =
                        rightkit_agents::driver_host::cli_runtime::account_identity::linked_profile_home(
                            provider_name,
                            label,
                        );
                    if let Some(folder) = linked.as_ref().filter(|folder| !folder.is_dir()) {
                        return Err(format!(
                            "the linked folder {} no longer exists; link it again or pick another account",
                            folder.display()
                        ));
                    }
                    linked
                }
                None => None,
            };
            Ok(home.map(|home| {
                let identity =
                    rightkit_agents::driver_host::cli_runtime::account_identity::identity_for_profile(
                        &format!("{provider_name}/{label}"),
                    )
                    .unwrap_or(ClaudeAccountIdentity {
                        provider_id: provider_name.to_string(),
                        label: Some(label.to_string()),
                        kind: Some("subscription".to_string()),
                        account_id: Some(format!("subscription/{provider_name}/{label}")),
                        ..Default::default()
                    });
                (home, identity)
            }))
        },
    )?;
    if let Some(resolved) = resolved.as_mut() {
        apply_api_key_label(&mut resolved.identity, &account_id, &store);
    }
    Ok(resolved)
}

/// An API-key identity starts with its slug as the label; swap in the label the user gave the
/// config (for example "Team") when the registry has it.
pub(super) fn apply_api_key_label(
    identity: &mut ClaudeAccountIdentity,
    account_id: &str,
    store: &rightkit_agent_config::accounts::AccountStore,
) {
    if identity.kind.as_deref() != Some("api_key") {
        return;
    }
    if let Some(entry) = store.load().ok().and_then(|file| {
        file.api_key_accounts
            .into_iter()
            .find(|a| a.id == account_id)
    }) {
        identity.label = Some(entry.label);
    }
}

/// Credential variables that would outrank (or silently replace) a managed subscription login.
/// Claude Code reads these before the profile's own login (#344).
pub const CLAUDE_CREDENTIAL_ENV: [&str; 3] = [
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
];

/// Codex counterpart: only matters for a subscription account (an API-key account sets its own).
pub const CODEX_CREDENTIAL_ENV: [&str; 1] = ["OPENAI_API_KEY"];

/// Credential precedence guard (#344). Under a managed subscription profile the profile login
/// must be the only credential in play, so every ambient credential variable is removed from the
/// child environment. Under a Claude API-key account only the OAuth-style tokens are removed
/// (the account's own `ANTHROPIC_API_KEY` stays). Returns the names that were present in the
/// ambient environment or the spec and got stripped, so the caller can flag them.
pub fn apply_credential_precedence_guard(
    spec: &mut rightkit_agents::driver_host::LaunchSpec,
    provider: &str,
    account: Option<&ClaudeAccountLaunch>,
    ambient_present: &dyn Fn(&str) -> bool,
) -> Vec<&'static str> {
    let Some(account) = account else {
        return Vec::new();
    };
    let names: &[&'static str] = match (provider, account) {
        ("claude", ClaudeAccountLaunch::Subscription { .. }) => &CLAUDE_CREDENTIAL_ENV,
        ("claude", ClaudeAccountLaunch::ApiKey { .. }) => {
            &["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_AUTH_TOKEN"]
        }
        ("codex", ClaudeAccountLaunch::Subscription { .. }) => &CODEX_CREDENTIAL_ENV,
        _ => &[],
    };
    let mut stripped = Vec::new();
    for name in names {
        if ambient_present(name) || spec.env.contains_key(*name) {
            stripped.push(*name);
        }
        spec.env.remove(*name);
        spec.env_remove.insert((*name).to_string());
    }
    stripped
}

pub fn ambient_env_present(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

/// The active auth method of one session, for `/status`, the driver status route and the
/// desktop UI (#347). Never carries a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthMethodReport {
    pub provider: String,
    /// `subscription`, `api_key`, `api_key_env`, `oauth_token_env`, `ambient_login`, `unavailable`.
    pub method: &'static str,
    pub account_id: Option<String>,
    pub label: Option<String>,
    /// Credential variables stripped from the child env by the precedence guard (#344).
    pub stripped_env: Vec<&'static str>,
    pub warnings: Vec<String>,
}

impl AuthMethodReport {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "provider": self.provider,
            "method": self.method,
            "accountId": self.account_id,
            "label": self.label,
            "strippedEnv": self.stripped_env,
            "warnings": self.warnings,
        })
    }

    pub fn render_line(&self) -> String {
        let what = match self.method {
            "subscription" => "subscription login (managed profile)",
            "api_key" => "API key account",
            "api_key_env" => "API key from the environment",
            "oauth_token_env" => "OAuth token from the environment",
            "ambient_login" => "the CLI's own login",
            _ => "unavailable",
        };
        let mut line = format!("{} auth: {what}", self.provider);
        if let Some(label) = &self.label {
            line.push_str(&format!(" [{label}]"));
        }
        if !self.stripped_env.is_empty() {
            line.push_str(&format!(
                "\n  credential variables removed from the child environment: {}",
                self.stripped_env.join(", ")
            ));
        }
        for warning in &self.warnings {
            line.push_str(&format!("\n  warning: {warning}"));
        }
        line
    }
}

/// Pure core of [`session_auth_report`]: `account` is the resolved selection, `ambient_present`
/// answers whether a variable is set (and non-empty) in the daemon environment.
pub fn auth_method_report(
    provider: &str,
    account: Option<&ResolvedClaudeAccount>,
    ambient_present: &dyn Fn(&str) -> bool,
) -> AuthMethodReport {
    let mut report = AuthMethodReport {
        provider: provider.to_string(),
        method: "ambient_login",
        account_id: None,
        label: None,
        stripped_env: Vec::new(),
        warnings: Vec::new(),
    };
    match account {
        Some(resolved) => {
            report.account_id = resolved.identity.account_id.clone();
            report.label = Some(resolved.identity.display());
            match &resolved.launch {
                ClaudeAccountLaunch::Subscription { .. } => {
                    report.method = "subscription";
                    let guarded: &[&'static str] = match provider {
                        "claude" => &CLAUDE_CREDENTIAL_ENV,
                        "codex" => &CODEX_CREDENTIAL_ENV,
                        _ => &[],
                    };
                    report.stripped_env = guarded
                        .iter()
                        .copied()
                        .filter(|name| ambient_present(name))
                        .collect();
                }
                ClaudeAccountLaunch::ApiKey { .. } => {
                    report.method = "api_key";
                    if provider == "claude" {
                        report.stripped_env = ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_AUTH_TOKEN"]
                            .into_iter()
                            .filter(|name| ambient_present(name))
                            .collect();
                    }
                }
            }
        }
        None if provider == "claude" => {
            if ambient_present("ANTHROPIC_API_KEY") {
                report.method = "api_key_env";
                report.warnings.push(
                    "ANTHROPIC_API_KEY is set in the environment and overrides a subscription login; usage is billed to API credits, not your plan. Unset it, or pick a subscription account."
                        .to_string(),
                );
            } else if ambient_present("ANTHROPIC_AUTH_TOKEN") {
                report.method = "api_key_env";
                report.warnings.push(
                    "ANTHROPIC_AUTH_TOKEN is set in the environment and overrides a subscription login."
                        .to_string(),
                );
            } else if ambient_present("CLAUDE_CODE_OAUTH_TOKEN") {
                report.method = "oauth_token_env";
                report.warnings.push(
                    "CLAUDE_CODE_OAUTH_TOKEN is set in the environment and overrides the profile login."
                        .to_string(),
                );
            }
        }
        None => {}
    }
    report
}

/// Live auth report for one session: resolves the explicit selection (session, else project
/// default) the same way a launch does, then inspects the daemon environment.
pub fn session_auth_report(
    provider: &'static str,
    session_id: &str,
    project: &str,
) -> AuthMethodReport {
    match resolve_provider_account(provider, session_id, project) {
        Ok(account) => auth_method_report(provider, account.as_ref(), &ambient_env_present),
        Err(error) => AuthMethodReport {
            provider: provider.to_string(),
            method: "unavailable",
            account_id: None,
            label: None,
            stripped_env: Vec::new(),
            warnings: vec![format!("selected account unavailable: {error}")],
        },
    }
}
