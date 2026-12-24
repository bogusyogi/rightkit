//! A [`published_usage::report`](crate::published_usage::report) read back for a person: which of
//! a reading's forms to show, the accounts to list and the snapshot's age. The words are the
//! host's; every string from the report comes escaped for a terminal.

use rightkit_app_cli::report::{items, reason_of, text};
use serde_json::Value;

/// One provider's reading.
#[derive(Clone, Debug, PartialEq)]
pub enum Headline<'a> {
    /// The limit windows, as [`windows_line`] writes them.
    Windows {
        windows: String,
        /// A state other than `ok`.
        state: Option<&'a str>,
        observed_at: Option<&'a str>,
    },
    /// No value, with what the reading says about why.
    Unavailable(String),
    /// A value that is not a list of windows.
    Value {
        value: String,
        source: Option<&'a str>,
        observed_at: Option<&'a str>,
    },
}

pub fn headline(reading: &Value) -> Headline<'_> {
    let observed_at = reading["observed_at"].as_str();
    if let Some(limits) = reading["value"]["limits"].as_array() {
        Headline::Windows {
            windows: windows_line(limits),
            state: state_to_say(reading),
            observed_at,
        }
    } else if reading["value"].is_null() || !reading.is_object() {
        Headline::Unavailable(reason_of(reading))
    } else {
        Headline::Value {
            value: text(&reading["value"]),
            source: reading["source"].as_str(),
            observed_at,
        }
    }
}

/// A reading's state when it is worth saying: any but `ok`.
pub fn state_to_say(reading: &Value) -> Option<&str> {
    reading["state"].as_str().filter(|state| *state != "ok")
}

/// Limit windows as `<label> <used>%`, joined with commas; a whole percentage has no decimals.
pub fn windows_line(limits: &[Value]) -> String {
    limits
        .iter()
        .map(|limit| {
            format!(
                "{} {}%",
                text(&limit["label"]),
                text(&limit["used_percent"]).trim_end_matches(".0")
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One account of a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRow {
    pub label: String,
    pub active: bool,
    /// Empty when the account has no reading.
    pub windows: String,
    pub age_seconds: Option<u64>,
}

/// The accounts the report names for `provider`; only Claude's are listed.
pub fn account_rows(report: &Value, provider: &str) -> Vec<AccountRow> {
    if provider != "claude" {
        return Vec::new();
    }
    items(&report["claude_accounts"])
        .iter()
        .map(|account| AccountRow {
            label: text(&account["label"]),
            active: account["active"] == true,
            windows: windows_line(items(&account["limits"])),
            age_seconds: account["age_seconds"].as_u64(),
        })
        .collect()
}

/// How old the snapshot is and whether its publisher, named as in
/// [`Reading::publisher`](crate::published_usage::Reading), is known to have stopped.
pub fn snapshot_age(report: &Value, publisher: &str) -> Option<(u64, bool)> {
    let about = &report["snapshot"];
    let age = about["age_seconds"].as_u64()?;
    Some((age, about[format!("{publisher}_running")] == false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reading_is_windows_a_value_or_unavailable() {
        let windows = json!({"value": {"limits": [{"label": "5h", "used_percent": 45.0},
            {"label": "week", "used_percent": 7.5}]}, "state": "ok"});
        assert_eq!(
            headline(&windows),
            Headline::Windows {
                windows: "5h 45%, week 7.5%".into(),
                state: None,
                observed_at: None
            }
        );
        let gone = json!({"value": null, "state": "unavailable", "reason": "off"});
        assert!(matches!(headline(&gone), Headline::Unavailable(_)));
        let raw = json!({"value": "x", "source": "s"});
        assert!(matches!(headline(&raw), Headline::Value { .. }));
    }

    #[test]
    fn only_claude_accounts_are_listed_and_a_stopped_publisher_is_known() {
        let report = json!({
            "claude_accounts": [{"label": "a", "active": true, "limits": []}],
            "snapshot": {"age_seconds": 3, "tray_running": false},
        });
        assert_eq!(account_rows(&report, "claude").len(), 1);
        assert!(account_rows(&report, "codex").is_empty());
        assert_eq!(snapshot_age(&report, "tray"), Some((3, true)));
    }
}
