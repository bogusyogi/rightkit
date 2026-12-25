//! A settings command handed to the running owner, and what became of it. The host words each
//! outcome and chooses its exit code.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::same_value;

/// What the owner said when a command was handed over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handed {
    Answered {
        status: String,
        reason: String,
    },
    Unanswered,
    /// Nothing was sent.
    OwnerDown,
}

/// Reads `{"taken": bool, "result": {"status", "reason"}}`; `None` when the owner did not take
/// the command.
pub fn handed_from_reply(reply: &Value) -> Option<Handed> {
    if reply["taken"] == false {
        return None;
    }
    Some(match reply["result"]["status"].as_str() {
        Some(status) => Handed::Answered {
            status: status.to_string(),
            reason: reply["result"]["reason"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        },
        None => Handed::Unanswered,
    })
}

/// How a change ended.
#[derive(Clone, Debug, PartialEq)]
pub enum ChangeOutcome {
    OwnerDown,
    /// `status` is `rejected` or `not_saved`.
    Refused {
        status: String,
        reason: String,
    },
    Changed,
    /// The owner answered but its snapshot still holds the old value.
    Stale(Value),
    /// The owner answered and shows something else; `Null` when the host has no value to show.
    Adjusted(Value),
    Unconfirmed,
}

fn refusal(handed: &Handed) -> Option<ChangeOutcome> {
    match handed {
        Handed::OwnerDown => Some(ChangeOutcome::OwnerDown),
        Handed::Answered { status, reason } if status == "rejected" || status == "not_saved" => {
            Some(ChangeOutcome::Refused {
                status: status.clone(),
                reason: reason.clone(),
            })
        }
        _ => None,
    }
}

/// Settles a change of one value: `arrived` waits for the snapshot to show it, `now` reads what
/// it shows instead.
pub fn settle_value(
    handed: &Handed,
    current: &Value,
    arrived: impl FnOnce() -> bool,
    now: impl FnOnce() -> Value,
) -> ChangeOutcome {
    if let Some(done) = refusal(handed) {
        return done;
    }
    if arrived() {
        return ChangeOutcome::Changed;
    }
    if *handed == Handed::Unanswered {
        return ChangeOutcome::Unconfirmed;
    }
    let shown = now();
    if same_value(&shown, current) {
        ChangeOutcome::Stale(shown)
    } else {
        ChangeOutcome::Adjusted(shown)
    }
}

/// Settles a change the snapshot can only be asked about, polling `shown` every `every` for at
/// most `wait`.
pub fn settle_shown(
    handed: &Handed,
    wait: Duration,
    every: Duration,
    shown: impl Fn() -> bool,
) -> ChangeOutcome {
    if let Some(done) = refusal(handed) {
        return done;
    }
    let seen = rightkit_wait::named("the setting to show in the owner's snapshot").poll_until(
        Instant::now() + wait,
        every,
        || shown().then_some(()),
    );
    if seen.is_some() {
        return ChangeOutcome::Changed;
    }
    if *handed == Handed::Unanswered {
        ChangeOutcome::Unconfirmed
    } else {
        ChangeOutcome::Adjusted(Value::Null)
    }
}

/// A gauge as the owner publishes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gauge {
    pub id: String,
    pub name: String,
    pub on: bool,
}

/// The `gauges` rows of a snapshot, in order; `None` when it publishes none.
pub fn published_gauges(state: &Value) -> Option<Vec<Gauge>> {
    Some(
        state["gauges"]
            .as_array()?
            .iter()
            .filter_map(|row| {
                Some(Gauge {
                    id: row["id"].as_str()?.to_string(),
                    name: row["name"].as_str().unwrap_or_default().to_string(),
                    on: row["connected"].as_bool()?,
                })
            })
            .collect(),
    )
}

/// Why a gauge order was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadOrder {
    Unknown(String),
    Twice(String),
}

/// Each id once, and each one a gauge.
pub fn check_order(ids: &[&str], gauges: &[Gauge]) -> Result<(), BadOrder> {
    for (at, id) in ids.iter().enumerate() {
        if !gauges.iter().any(|g| g.id == *id) {
            return Err(BadOrder::Unknown(id.to_string()));
        }
        if ids[..at].contains(id) {
            return Err(BadOrder::Twice(id.to_string()));
        }
    }
    Ok(())
}

/// The first `count` ids.
pub fn leading(gauges: &[Gauge], count: usize) -> Vec<String> {
    gauges.iter().take(count).map(|g| g.id.clone()).collect()
}

/// `base` with up to `cap` rows of each group inserted after every row `at` accepts.
pub fn insert_after<T: Clone>(
    base: impl IntoIterator<Item = T>,
    at: impl Fn(&T) -> bool,
    groups: &[Vec<T>],
    cap: usize,
) -> Vec<T> {
    let mut all = Vec::new();
    for row in base {
        let here = at(&row);
        all.push(row);
        if here {
            for group in groups {
                all.extend(group.iter().take(cap).cloned());
            }
        }
    }
    all
}

/// The rows named by `saved` first, in that order, then the rest as they were.
pub fn in_saved_order<T>(mut rest: Vec<T>, saved: &[String], id: impl Fn(&T) -> &str) -> Vec<T> {
    let mut arranged = Vec::with_capacity(rest.len());
    for wanted in saved {
        if let Some(index) = rest.iter().position(|row| id(row) == wanted) {
            arranged.push(rest.remove(index));
        }
    }
    arranged.extend(rest);
    arranged
}

/// Every id of `known` once: those `saved` names first, then the others.
pub fn known_order<'a>(saved: &[String], known: &[&'a str]) -> Vec<&'a str> {
    let mut ids: Vec<&'a str> = Vec::new();
    for wanted in saved {
        let found = known.iter().copied().find(|id| *id == wanted.as_str());
        if let Some(id) = found.filter(|id| !ids.contains(id)) {
            ids.push(id);
        }
    }
    for id in known {
        if !ids.contains(id) {
            ids.push(id);
        }
    }
    ids
}

/// Shows or hides `wanted` in the hidden list. False for an unknown id, and when hiding it would
/// leave none shown (the list then already names it: the caller discards it).
pub fn set_shown(hidden: &mut Vec<String>, known: &[&str], wanted: &str, shown: bool) -> bool {
    let Some(id) = known.iter().find(|id| **id == wanted) else {
        return false;
    };
    hidden.retain(|held| held != id);
    if !shown {
        hidden.push(id.to_string());
        if known.iter().all(|id| hidden.iter().any(|held| held == id)) {
            return false;
        }
    }
    true
}

/// Saves a new order: the known ids of `wanted` once each, then the saved ids it did not name,
/// which may be for rows that are not there now.
pub fn save_order(saved: &mut Vec<String>, known: &[&str], wanted: &[String]) {
    let mut named: Vec<String> = Vec::new();
    for id in wanted {
        if known.iter().any(|row| row == id) && !named.contains(id) {
            named.push(id.clone());
        }
    }
    let kept: Vec<String> = saved
        .iter()
        .filter(|id| !named.contains(id))
        .cloned()
        .collect();
    *saved = named.into_iter().chain(kept).collect();
}

pub fn is_hidden(hidden: &[String], id: &str) -> bool {
    hidden.iter().any(|held| held == id)
}

/// The rows not named by `hidden`, in the order of [`in_saved_order`].
pub fn shown_in_saved_order<T>(
    rows: Vec<T>,
    saved: &[String],
    hidden: &[String],
    id: impl Fn(&T) -> &str,
) -> Vec<T> {
    let mut arranged = in_saved_order(rows, saved, &id);
    arranged.retain(|row| !is_hidden(hidden, id(row)));
    arranged
}

/// A value as a question to the owner names it: a switch as `on` or `off`, text and lists in
/// quotation marks, and `unknown` for what has no short form.
pub fn quoted_value(value: &Value, on: &str, off: &str, unknown: &str) -> String {
    match value {
        Value::Bool(true) => on.to_string(),
        Value::Bool(false) => off.to_string(),
        Value::String(text) => format!("\u{201c}{text}\u{201d}"),
        Value::Array(items) => {
            let items: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
            format!("\u{201c}{}\u{201d}", items.join(", "))
        }
        Value::Number(number) => number.to_string(),
        Value::Null | Value::Object(_) => unknown.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answered(status: &str) -> Handed {
        Handed::Answered {
            status: status.into(),
            reason: String::new(),
        }
    }

    #[test]
    fn an_answered_change_the_snapshot_does_not_show_is_stale_or_adjusted() {
        let old = json!(1);
        let stale = settle_value(&answered("ok"), &old, || false, || json!(1));
        assert_eq!(stale, ChangeOutcome::Stale(json!(1)));
        let adjusted = settle_value(&answered("ok"), &old, || false, || json!(2));
        assert_eq!(adjusted, ChangeOutcome::Adjusted(json!(2)));
        let silent = settle_value(&Handed::Unanswered, &old, || false, || json!(2));
        assert_eq!(silent, ChangeOutcome::Unconfirmed);
    }

    #[test]
    fn a_refusal_is_not_waited_for() {
        let outcome = settle_value(&answered("rejected"), &json!(1), || true, || json!(1));
        assert!(matches!(outcome, ChangeOutcome::Refused { .. }));
    }

    #[test]
    fn a_hidden_row_is_left_out_of_the_saved_order() {
        let saved = vec!["c".to_string(), "b".to_string()];
        let hidden = vec!["b".to_string()];
        let shown = shown_in_saved_order(vec!["a", "b", "c"], &saved, &hidden, |id| id);
        assert_eq!(shown, ["c", "a"]);
    }

    #[test]
    fn a_value_is_quoted_for_a_question() {
        let quoted = |value| quoted_value(&value, "on", "off", "unknown");
        assert_eq!(quoted(json!(true)), "on");
        assert_eq!(quoted(json!(["a", "b"])), "\u{201c}a, b\u{201d}");
        assert_eq!(quoted(json!(null)), "unknown");
    }

    #[test]
    fn an_order_names_each_gauge_once() {
        let state = json!({"gauges": [{"id": "a", "connected": true}]});
        let gauges = published_gauges(&state).unwrap_or_default();
        assert_eq!(check_order(&["a"], &gauges), Ok(()));
        assert_eq!(
            check_order(&["a", "a"], &gauges),
            Err(BadOrder::Twice("a".into()))
        );
        assert_eq!(
            check_order(&["b"], &gauges),
            Err(BadOrder::Unknown("b".into()))
        );
    }
}
