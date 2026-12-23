//! The usage readings a local process publishes to a snapshot file, read into one record per
//! provider and account.

use serde_json::{Value, json};

use crate::names::{Names, label_in};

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
