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
