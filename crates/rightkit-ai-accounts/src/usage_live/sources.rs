//! The provider endpoints, the Claude sign-in file and the `claude /usage` command.

use super::model::{LimitWindow, Status};
use crate::desktop_usage_cache::is_account_id;
use crate::usage_windows::{ResetCredits, capitalize, jwt_claims, jwt_expiry, parse_iso8601};
use rightkit_child_process::{JobAssignmentMode, OwnedCommand, read_bounded};
use rightkit_http::client::{Client, ClientConfig, ProxyMode, Request, Response};
use rightkit_http::{HttpError, RetryPolicy};
use rightkit_launcher::json::{self, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
pub const CREDENTIAL_MAX_BYTES: usize = 64 * 1024;
pub const RESPONSE_MAX_BYTES: usize = 512 * 1024;
pub(super) const CLAUDE_CONFIG_MAX_BYTES: u64 = 8 * 1024 * 1024;
const RETRY_AFTER_MAX_SECONDS: u64 = 24 * 3600;
const CLI_TIMEOUT: Duration = Duration::from_secs(20);
const CLI_OUTPUT_MAX: usize = 256 * 1024;
const REAP_BOUND: Duration = Duration::from_secs(5);

pub fn https_client(user_agent: &str, host: &str, timeout: Duration) -> Result<Client, HttpError> {
    Client::try_new(ClientConfig {
        user_agent: user_agent.to_string(),
        connect_timeout: Some(timeout),
        request_timeout: timeout * 3,
        response_timeout: Some(timeout),
        idle_timeout: Some(timeout),
        max_redirects: 10,
        max_response_bytes: RESPONSE_MAX_BYTES,
        retry: RetryPolicy::none(),
        proxy: ProxyMode::SystemForUrl(format!("https://{host}/")),
        https_only: true,
        ..ClientConfig::default()
    })
}

pub fn https_get(
    user_agent: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<Response, HttpError> {
    let mut request = Request::get(format!("https://{host}{path}"));
    for (name, value) in headers {
        request = request.secret_header(*name, *value);
    }
    https_client(user_agent, host, timeout)?.send_any(&request)
}

/// The windows of a usage response, or why there are none; a 429's `Retry-After` seconds
/// (capped at a day) go to `retry_after`.
pub(super) fn classify(
    response: Result<Response, HttpError>,
    retry_after: &mut u64,
    windows: impl FnOnce(&Value) -> Vec<LimitWindow>,
) -> Result<Vec<LimitWindow>, Status> {
    let response = response.map_err(|error| match error {
        HttpError::Transport { .. } | HttpError::Timeout { .. } => Status::Offline,
        _ => Status::Unavailable,
    })?;
    match response.status {
        401 | 403 => Err(Status::SignIn),
        429 => {
            *retry_after = response
                .header("retry-after")
                .and_then(|value| value.trim().parse::<u64>().ok())
                .unwrap_or(0)
                .min(RETRY_AFTER_MAX_SECONDS);
            Err(Status::RateLimited)
        }
        200..=299 => {
            let root =
                json::parse(&response.body, RESPONSE_MAX_BYTES).ok_or(Status::Unavailable)?;
            let found = windows(&root);
            if found.is_empty() {
                Err(Status::Unavailable)
            } else {
                Ok(found)
            }
        }
        _ => Err(Status::Unavailable),
    }
}

pub fn home() -> Option<PathBuf> {
    rightkit_env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn env_dir(name: &str) -> Option<PathBuf> {
    rightkit_env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub(super) fn claude_config_dir() -> Option<PathBuf> {
    env_dir("CLAUDE_CONFIG_DIR").or_else(|| home().map(|h| h.join(".claude")))
}

/// Where Codex keeps its sign-in: `CODEX_HOME`, or `.codex` in the home folder.
pub fn codex_home() -> Option<PathBuf> {
    env_dir("CODEX_HOME").or_else(|| home().map(|h| h.join(".codex")))
}

/// A sign-in file of at most [`CREDENTIAL_MAX_BYTES`] as JSON.
pub fn read_small_json(path: &Path) -> Result<Value, Status> {
    let denied = |error: std::io::Error| {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            Status::AccessDenied
        } else {
            Status::SignIn
        }
    };
    let meta = std::fs::metadata(path).map_err(denied)?;
    if !meta.is_file() || meta.len() > CREDENTIAL_MAX_BYTES as u64 {
        return Err(Status::SignIn);
    }
    let bytes = std::fs::read(path).map_err(denied)?;
    json::parse(&bytes, CREDENTIAL_MAX_BYTES).ok_or(Status::SignIn)
}

pub(super) struct ClaudeLogin {
    pub token: String,
    pub plan: Option<String>,
}

pub(super) fn claude_login(now: u64) -> Result<ClaudeLogin, Status> {
    let dir = claude_config_dir().ok_or(Status::SignIn)?;
    claude_login_in(&dir, now)
}

pub(super) fn claude_login_in(dir: &Path, now: u64) -> Result<ClaudeLogin, Status> {
    let root = read_small_json(&dir.join(".credentials.json"))?;
    let oauth = root.get("claudeAiOauth").ok_or(Status::SignIn)?;
    let token = oauth
        .get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or(Status::SignIn)?
        .to_string();
    let expires = oauth
        .get("expiresAt")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if expires / 1000.0 <= now as f64 {
        return Err(Status::Expired);
    }
    let plan = oauth
        .get("subscriptionType")
        .and_then(Value::as_str)
        .map(capitalize);
    Ok(ClaudeLogin { token, plan })
}

pub(super) fn claude_login_plan() -> Option<String> {
    let dir = claude_config_dir()?;
    let root = read_small_json(&dir.join(".credentials.json")).ok()?;
    root.path(&["claudeAiOauth", "subscriptionType"])
        .and_then(Value::as_str)
        .map(|plan| plan.trim().to_ascii_lowercase())
        .filter(|plan| !plan.is_empty())
}

pub(super) fn profile_has_login(dir: &Path) -> bool {
    read_small_json(&dir.join(".credentials.json"))
        .ok()
        .and_then(|root| {
            root.path(&["claudeAiOauth", "accessToken"])
                .and_then(Value::as_str)
                .map(|token| !token.trim().is_empty())
        })
        .unwrap_or(false)
}

/// The account id and address in a `.claude.json` `oauthAccount` object.
pub(super) fn oauth_identity(root: &Value) -> (Option<String>, Option<String>) {
    let text = |key: &str| {
        root.get(key)
            .and_then(Value::as_str)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let id = text("accountUuid")
        .map(|id| id.to_ascii_lowercase())
        .filter(|id| is_account_id(id));
    (id, text("emailAddress"))
}

/// The plan `.claude.json` names, with the rate-limit multiple when its tier says one.
pub(super) fn config_plan(root: &Value) -> Option<String> {
    let organization = root
        .get("organizationType")
        .and_then(Value::as_str)?
        .trim()
        .to_ascii_lowercase();
    let name = organization
        .strip_prefix("claude_")
        .unwrap_or(&organization);
    if name.is_empty() {
        return None;
    }
    let tier = root
        .get("organizationRateLimitTier")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let multiple = ["20x", "5x"].into_iter().find(|m| tier.ends_with(*m));
    Some(match multiple {
        Some(multiple) => format!("{} {multiple}", capitalize(name)),
        None => capitalize(name),
    })
}

/// The tokens of the Codex sign-in file.
pub(super) struct CodexTokens {
    pub access_token: String,
    pub account_id: String,
    pub id_token: Option<String>,
}

/// The tokens object of `auth.json` in [`codex_home`]; an access token and an account id are
/// required.
pub(super) fn codex_tokens() -> Result<CodexTokens, Status> {
    let dir = codex_home().ok_or(Status::SignIn)?;
    let root = read_small_json(&dir.join("auth.json"))?;
    let text = |key: &str| {
        root.path(&["tokens", key])
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    };
    let token = text("access_token").ok_or(Status::SignIn)?;
    let account = text("account_id").ok_or(Status::SignIn)?;
    Ok(CodexTokens {
        access_token: token,
        account_id: account,
        id_token: text("id_token"),
    })
}

pub(super) struct CodexLogin {
    pub token: String,
    pub account: String,
    pub plan: Option<String>,
    pub plan_until: Option<u64>,
    pub email: Option<String>,
}

pub(super) fn codex_login(tokens: CodexTokens, now: u64) -> Result<CodexLogin, Status> {
    let CodexTokens {
        access_token,
        account_id,
        id_token,
    } = tokens;
    if jwt_expiry(&access_token).is_some_and(|exp| exp <= now) {
        return Err(Status::Expired);
    }
    let claims = id_token.and_then(|id| jwt_claims(&id));
    let auth = claims
        .as_ref()
        .and_then(|claims| claims.get("https://api.openai.com/auth"));
    let plan = auth
        .and_then(|auth| auth.get("chatgpt_plan_type"))
        .and_then(Value::as_str)
        .map(capitalize);
    let plan_until = auth
        .and_then(|auth| auth.get("chatgpt_subscription_active_until"))
        .and_then(Value::as_str)
        .and_then(parse_iso8601)
        .filter(|until| *until > now);
    let email = claims
        .as_ref()
        .and_then(|claims| claims.get("email"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_string);
    Ok(CodexLogin {
        token: access_token,
        account: account_id,
        plan,
        plan_until,
        email,
    })
}

pub fn claude_reset_credits(root: &Value, now: u64) -> Option<ResetCredits> {
    let block = root.get("cedar_ember")?;
    let eligible = block.get("eligible").and_then(Value::as_bool)?;
    if !eligible && block.get("ineligible_reason").and_then(Value::as_str) == Some("surface") {
        return None;
    }
    let mut available = 0u32;
    let mut next_expiry: Option<u64> = None;
    if eligible {
        for grant in block.get("grants").and_then(Value::as_array)? {
            let (Some(left), Some(starts), Some(ends)) = (
                grant.get("resets_left").and_then(Value::as_f64),
                grant
                    .get("starts_at")
                    .and_then(Value::as_str)
                    .and_then(parse_iso8601),
                grant
                    .get("ends_at")
                    .and_then(Value::as_str)
                    .and_then(parse_iso8601),
            ) else {
                continue;
            };
            let paused = grant.get("paused").and_then(Value::as_bool).unwrap_or(true);
            if left < 1.0 || paused || starts > now || ends <= now {
                continue;
            }
            available = available.checked_add(left as u32)?;
            next_expiry = Some(next_expiry.map_or(ends, |soonest| soonest.min(ends)));
        }
    }
    Some(ResetCredits {
        available,
        next_expiry,
    })
}

/// The installed command `stem`, on `PATH` or where the vendors' installers put it.
pub(super) fn tool_binary(stem: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = rightkit_env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = home() {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".claude").join("local"));
    }
    if let Some(appdata) = rightkit_env::var_os("APPDATA").map(PathBuf::from) {
        dirs.push(appdata.join("npm"));
    }
    dirs.into_iter()
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            [
                dir.join(format!("{stem}.exe")),
                dir.join(format!("{stem}.cmd")),
            ]
        })
        .find(|path| path.is_file())
}

/// The host's log: an event name and its fields.
type Log<'a> = dyn Fn(&str, &[(&str, &str)]) + 'a;

/// `claude --print /usage`, run in `scratch`, under `profile`'s folder when one is given.
pub(super) fn claude_usage_text(
    scratch: &Path,
    profile: Option<&Path>,
    log: &Log<'_>,
) -> Option<String> {
    let binary = tool_binary("claude")?;
    std::fs::create_dir_all(scratch).ok()?;
    let mut command = rightkit_child_process::command_std(binary);
    command
        .args([
            "--print",
            "--no-session-persistence",
            "--strict-mcp-config",
            "/usage",
        ])
        .current_dir(scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(dir) = profile {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
    let mut owned = OwnedCommand::from_command(command);
    owned.job_assignment_mode(JobAssignmentMode::BestEffort);
    let mut child = owned.spawn().ok()?;
    let stdout = child.take_stdout()?;
    let reader = std::thread::spawn(move || read_bounded(stdout, CLI_OUTPUT_MAX));
    let status = match child.wait_timeout(CLI_TIMEOUT) {
        Ok(Some(status)) => status,
        _ => {
            if let Err(error) = child.terminate_tree_bounded(REAP_BOUND) {
                log(
                    "claude_usage_cli",
                    &[("result", "not_reaped"), ("reason", &error.to_string())],
                );
            }
            log("claude_usage_cli", &[("result", "timeout")]);
            return None;
        }
    };
    if !status.success() {
        log("claude_usage_cli", &[("result", "declined")]);
        return None;
    }
    String::from_utf8(reader.join().ok()?.ok()?.bytes).ok()
}

pub(super) fn cli_plan(text: &str) -> Option<String> {
    let head: String = text.lines().take(4).collect::<Vec<_>>().join("\n");
    let lower = head.to_ascii_lowercase();
    ["Max 20x", "Max 5x", "extra usage", "Max", "Pro", "Team"]
        .iter()
        .find(|phrase| lower.contains(&phrase.to_ascii_lowercase()))
        .map(|phrase| (*phrase).to_string())
}

/// Unix seconds of a time on this computer's clock. Only Windows answers.
#[cfg(windows)]
pub(super) fn local_to_unix(
    year: i64,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
) -> Option<u64> {
    use windows::Win32::Foundation::SYSTEMTIME;
    let local = SYSTEMTIME {
        wYear: u16::try_from(year).ok()?,
        wMonth: month,
        wDay: day,
        wHour: hour,
        wMinute: minute,
        ..SYSTEMTIME::default()
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: both pointers are to live SYSTEMTIMEs; a null zone means the current one.
    let converted = unsafe {
        windows::Win32::System::Time::TzSpecificLocalTimeToSystemTime(None, &local, &mut utc)
    };
    if converted.is_err() {
        return None;
    }
    let days = rightkit_time::days_from_civil(
        i64::from(utc.wYear),
        u32::from(utc.wMonth),
        u32::from(utc.wDay),
    );
    let seconds = days * 86_400
        + i64::from(utc.wHour) * 3600
        + i64::from(utc.wMinute) * 60
        + i64::from(utc.wSecond);
    u64::try_from(seconds).ok()
}

#[cfg(not(windows))]
pub(super) fn local_to_unix(_: i64, _: u16, _: u16, _: u16, _: u16) -> Option<u64> {
    None
}
