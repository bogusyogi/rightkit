//! The usage readings a local process publishes to a snapshot file, read into one record per
//! provider and account.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::names::{Names, label_in};
use crate::usage_live::{Status, Usage};
use rightkit_app_settings::{push_json_optional, push_json_string};

/// Epoch seconds as RFC 3339; empty when out of range.
pub fn rfc3339(epoch: u64) -> String {
    i64::try_from(epoch)
        .ok()
        .and_then(|secs| rightkit_time::DateTime::from_unix(secs, 0))
        .map(|at| at.format_rfc3339())
        .unwrap_or_default()
}

/// The limit windows of one published account row.
pub fn limits(account: &Value) -> Vec<Value> {
    account["limits"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let used = row["usedFraction"].as_f64().filter(|f| f.is_finite())?;
                    let mut out = json!({
                        "label": row["label"].as_str().unwrap_or("limit"),
                        "used_fraction": used,
                        "used_percent": (used * 1000.0).round() / 10.0,
                    });
                    if let Some(seconds) = row["seconds"].as_f64() {
                        out["window_seconds"] = json!(seconds);
                    }
                    Some(out)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The email a provider's row is labelled with. A Claude reading taken for a Claude Desktop
/// account is not labelled with the command line's email.
pub fn account_email(
    id: &str,
    reading: &Usage,
    claude: impl FnOnce() -> Option<String>,
    codex: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if id == "claude" {
        if reading.account.is_some() {
            None
        } else {
            claude()
        }
    } else {
        codex()
    }
}

/// The account a provider's card names: the reading's own, else as [`account_email`] gives it for
/// the command line. `id` is empty for a card that is neither provider's own.
pub fn card_account(
    id: &str,
    reading: &Usage,
    claude: impl FnOnce() -> Option<String>,
) -> Option<String> {
    reading
        .account
        .clone()
        .or_else(|| account_email(id, reading, claude, || None))
}

/// The publisher's words for the states a row reports as its last error.
#[derive(Clone, Copy, Debug)]
pub struct ErrorWords<'a> {
    pub rate_limited: &'a str,
    pub unavailable: &'a str,
    pub offline: &'a str,
    pub sign_in: &'a str,
}

/// One provider's account row as the publisher writes it.
pub struct ProviderRow<'a> {
    pub id: &'a str,
    pub name: &'a str,
    /// The user has the provider switched on.
    pub connected: bool,
    pub uses_keychain: bool,
    pub reading: &'a Usage,
    pub sign_in_explanation: &'a str,
    /// Written only while there is no reading.
    pub sign_in_title: &'a str,
    pub email: Option<&'a str>,
    /// Written only once there is a reading.
    pub summary: &'a str,
    pub errors: ErrorWords<'a>,
}

/// Appends the row's JSON object; `more` adds the publisher's own members before it closes.
pub fn push_provider_row(out: &mut String, row: &ProviderRow<'_>, more: impl FnOnce(&mut String)) {
    let reading = row.reading;
    let has_reading = !reading.windows.is_empty() || reading.status == Status::Ok;
    out.push_str("{\"id\":");
    push_json_string(out, row.id);
    out.push_str(",\"name\":");
    push_json_string(out, row.name);
    out.push_str(&format!(
        ",\"connected\":{},\"usesKeychain\":{},\"refusedAccess\":{},\"needsRenewal\":{},\"signInExplanation\":",
        row.connected,
        row.uses_keychain,
        reading.status == Status::AccessDenied,
        reading.status == Status::Expired,
    ));
    push_json_string(out, row.sign_in_explanation);
    if !has_reading {
        out.push_str(",\"signInTitle\":");
        push_json_string(out, row.sign_in_title);
    }
    if has_reading {
        out.push_str(",\"summary\":");
        push_json_string(out, row.summary);
    }
    out.push_str(",\"label\":");
    push_json_optional(out, row.email);
    out.push_str(",\"plan\":");
    push_json_optional(out, reading.plan.as_deref());
    out.push_str(",\"limits\":[");
    for (n, window) in reading
        .windows
        .iter()
        .filter(|window| !window.unknown)
        .enumerate()
    {
        if n > 0 {
            out.push(',');
        }
        out.push_str("{\"label\":");
        let label = match &window.group {
            Some(group) => format!("{group} \u{b7} {}", window.label),
            None => window.label.clone(),
        };
        push_json_string(out, &label);
        out.push_str(&format!(
            ",\"usedFraction\":{}",
            if window.fraction.is_finite() {
                window.fraction
            } else {
                0.0
            }
        ));
        if let Some(seconds) = window.seconds() {
            out.push_str(&format!(",\"seconds\":{seconds}"));
        }
        out.push('}');
    }
    out.push(']');
    if has_reading && let Some(updated) = reading.updated {
        out.push_str(",\"lastReadAt\":");
        push_json_string(out, &rfc3339(updated));
    }
    let error = match reading.status {
        Status::RateLimited => Some(row.errors.rate_limited),
        Status::Unavailable => Some(row.errors.unavailable),
        Status::Offline => Some(row.errors.offline),
        Status::SignIn => Some(row.errors.sign_in),
        _ => None,
    };
    if has_reading && let Some(error) = error {
        out.push_str(",\"lastError\":");
        push_json_string(out, error);
    }
    more(out);
    out.push('}');
}

/// Which of the publisher's sign-in explanations a row carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInHelp {
    SignIn,
    Expired,
    AccessDenied,
    /// Nothing to do with the sign-in: the reading speaks for itself.
    Reading,
}

pub fn sign_in_help(status: Status) -> SignInHelp {
    match status {
        Status::SignIn => SignInHelp::SignIn,
        Status::Expired => SignInHelp::Expired,
        Status::AccessDenied => SignInHelp::AccessDenied,
        _ => SignInHelp::Reading,
    }
}

/// Whose sign-in a row's reading came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSource {
    ClaudeDesktop,
    ClaudeCode,
    Codex,
}

/// A reading with an account is Claude Desktop's.
pub fn account_source(id: &str, reading: &Usage) -> AccountSource {
    match id {
        "claude" if reading.account.is_some() => AccountSource::ClaudeDesktop,
        "claude" => AccountSource::ClaudeCode,
        _ => AccountSource::Codex,
    }
}

/// A row's summary line: the address, the plan and `via`, the publisher's words for the source.
/// Claude Desktop's reading states no plan of the account shown.
pub fn account_line(
    source: AccountSource,
    reading: &Usage,
    email: Option<&str>,
    via: String,
) -> String {
    let plan = reading
        .plan
        .as_deref()
        .filter(|_| source != AccountSource::ClaudeDesktop);
    let mut parts: Vec<String> = Vec::new();
    parts.extend(email.map(str::to_string));
    parts.extend(plan.map(str::to_string));
    parts.push(via);
    parts.join(" \u{b7} ")
}

/// The members only the Claude row has; `accounts` and `cli_account` are JSON.
pub fn push_claude_members(
    out: &mut String,
    notice: Option<&str>,
    accounts: &str,
    cli_account: Option<&str>,
) {
    if let Some(notice) = notice {
        out.push_str(",\"notice\":");
        push_json_string(out, notice);
    }
    out.push_str(",\"claudeAccounts\":");
    out.push_str(accounts);
    if let Some(cli) = cli_account {
        out.push_str(",\"claudeCliAccount\":");
        out.push_str(cli);
    }
}

/// Where a published snapshot came from.
pub struct Published<'a> {
    /// The snapshot file's name.
    pub source: &'a str,
    /// The process that publishes it, as it reads after "the".
    pub publisher: &'a str,
    /// When the file was last written, RFC 3339 or null.
    pub observed: &'a Value,
    /// Whether the publisher is running; `None` when that could not be told.
    pub running: Option<bool>,
}

/// One provider's reading, with why it is missing or out of date.
pub fn provider(snapshot: &Value, id: &str, published: &Published<'_>) -> Value {
    let Published {
        source,
        publisher,
        observed,
        running,
    } = *published;
    let Some(account) = snapshot["accounts"]
        .as_array()
        .and_then(|rows| rows.iter().find(|a| a["id"] == id))
    else {
        return json!({"value": null, "state": "unavailable", "source": source,
                      "observed_at": observed,
                      "reason": format!("the {publisher}'s snapshot has no such account")});
    };
    let rows = limits(account);
    let summary = account["summary"].as_str().unwrap_or("");
    let (mut state, reason) = if account["connected"].as_bool() == Some(false) {
        (
            "hidden",
            format!("the provider is switched off in the {publisher}"),
        )
    } else if account["needsRenewal"].as_bool() == Some(true) {
        (
            "needs_sign_in",
            "sign-in expired; use the provider's app once to refresh".to_string(),
        )
    } else if account["refusedAccess"].as_bool() == Some(true) {
        (
            "access_denied",
            format!("the {publisher} was refused access to the provider's sign-in"),
        )
    } else if rows.is_empty() {
        (
            "no_reading",
            format!("the {publisher} has no limit reading for this provider yet"),
        )
    } else {
        ("ok", String::new())
    };
    let mut reason = reason;
    if running == Some(false) {
        state = "stale";
        reason = format!("the {publisher} is not running; this is its last published reading");
    }
    let value = if rows.is_empty() {
        Value::Null
    } else {
        json!({"limits": rows, "plan": account["plan"]})
    };
    let mut out = json!({"value": value, "state": state, "source": source,
                         "observed_at": observed, "summary": summary});
    if !reason.is_empty() {
        out["reason"] = json!(reason);
    }
    out
}

/// Every Claude account the snapshot lists, plus every account the owner has named.
pub fn claude_accounts(snapshot: &Value, now: u64, names: &Names) -> Vec<Value> {
    let mut accounts: Vec<Value> = snapshot["accounts"]
        .as_array()
        .and_then(|rows| rows.iter().find(|a| a["id"] == "claude"))
        .and_then(|claude| claude["claudeAccounts"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["id"].as_str()?.trim().to_ascii_lowercase();
            let captured = row["capturedAt"]
                .as_f64()
                .filter(|t| t.is_finite() && *t > 0.0)
                .map(|t| t as u64);
            Some(json!({
                "id": id,
                "label": label_in(names, &id),
                "active": row["active"].as_bool() == Some(true),
                "on_disk": row["onDisk"].as_bool(),
                "captured_at": captured.map(rfc3339),
                "age_seconds": captured.map(|t| now.saturating_sub(t)),
                "limits": limits(&json!({"limits": row["windows"]})),
            }))
        })
        .collect();
    for id in names.keys() {
        if accounts.iter().all(|a| a["id"] != id.as_str()) {
            accounts.push(json!({
                "id": id,
                "label": label_in(names, id),
                "active": false,
                "on_disk": null,
                "captured_at": null,
                "age_seconds": null,
                "limits": [],
            }));
        }
    }
    accounts
}

/// What the whole report says. `publisher` also names the report's `<publisher>_version` and
/// `<publisher>_running` keys.
#[derive(Clone, Copy, Debug)]
pub struct Reading<'a> {
    /// The snapshot file's name.
    pub source: &'a str,
    pub publisher: &'a str,
    /// The `product` the file must carry.
    pub product: &'a str,
    /// Said when the file carries another product.
    pub wrong_product: &'a str,
    /// Said when the file was never written.
    pub never_published: &'a str,
    /// Said before the error when the file cannot be read.
    pub unreadable: &'a str,
    /// Said when the publisher is not running.
    pub not_running: &'a str,
}

/// The report when there is no usable snapshot.
pub fn unavailable(reason: &str) -> Value {
    let provider = json!({"value": null, "state": "unavailable", "source": null,
                          "observed_at": null, "reason": reason});
    json!({"claude": provider, "codex": provider, "reason": reason})
}

/// Both providers, the Claude accounts and the snapshot's age, from the file `dir` holds as read
/// into `snapshot`.
pub fn report(
    dir: &Path,
    snapshot: Result<Option<Value>, String>,
    reading: &Reading<'_>,
    running: impl FnOnce() -> Option<bool>,
) -> Value {
    let snapshot: Value = match snapshot {
        Ok(Some(v)) if v["product"] == reading.product => v,
        Ok(Some(_)) => return unavailable(reading.wrong_product),
        Ok(None) => return unavailable(reading.never_published),
        Err(e) => return unavailable(&format!("{}: {e}", reading.unreadable)),
    };
    let modified = std::fs::metadata(dir.join(reading.source))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    let age = modified.and_then(|m| now.map(|now| now.saturating_sub(m)));
    let observed = modified.map_or(Value::Null, |m| json!(rfc3339(m)));
    let running = running();
    let accounts = claude_accounts(&snapshot, now.unwrap_or(0), &crate::names::load());
    let published = Published {
        source: reading.source,
        publisher: reading.publisher,
        observed: &observed,
        running,
    };
    let mut claude = provider(&snapshot, "claude", &published);
    claude["account"] = accounts
        .iter()
        .find(|a| a["active"] == true)
        .cloned()
        .unwrap_or(Value::Null);
    let mut about = json!({
        "source": reading.source,
        "published_at": observed,
        "age_seconds": age,
        "platform": snapshot["platform"],
    });
    about[format!("{}_version", reading.publisher)] = snapshot["version"].clone();
    about[format!("{}_running", reading.publisher)] = json!(running);
    let mut out = json!({
        "claude": claude,
        "claude_accounts": accounts,
        "codex": provider(&snapshot, "codex", &published),
        "snapshot": about,
    });
    if running == Some(false) {
        out["reason"] = json!(reading.not_running);
    }
    out
}

/// The accounts of a report another program may be given: signed in, on disk or with a reading.
pub fn shared_accounts(report: &Value) -> Vec<Value> {
    report["claude_accounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| {
            a["active"] == true
                || a["on_disk"] == true
                || a["limits"].as_array().is_some_and(|l| !l.is_empty())
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod card_account_tests {
    use super::{Usage, card_account};

    #[test]
    fn a_card_names_the_readings_account_before_the_command_lines() {
        let line = || Some("line@example.test".to_string());
        let mut reading = Usage::waiting();
        assert_eq!(card_account("claude", &reading, line), line());
        assert_eq!(card_account("", &reading, line), None);
        reading.account = Some("own@example.test".to_string());
        assert_eq!(card_account("claude", &reading, line), reading.account);
        assert_eq!(card_account("", &reading, line), reading.account);
    }
}
