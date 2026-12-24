//! Content record rules that need no database: input checks, the derived state, the cooldown and expiry
//! windows, the revision check, the compared value of an experiment and the experiment verdict.
use std::collections::BTreeMap;

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::util::{bad, non_empty};

use crate::protocol::{ContentOccurrence, ContentRecord, ContentVariant, VariantCount};
use crate::store::Observation;
use crate::Fail;

/// Seconds in a day, for cooldown windows.
pub const SECS_PER_DAY: i64 = 86_400;

/// Default minimum published occurrences per compared variant, from the plan's twenty-post rule.
pub const DEFAULT_MIN_OCCURRENCES: i64 = 20;

/// The 24-hour rule: a compared observation falls at least this many seconds after the publish instant.
const OBSERVATION_AFTER_PUBLISH_SECS: i64 = SECS_PER_DAY;

/// `not_found` for a record or occurrence that is not in the scope.
pub fn missing(kind: &str, id: &str) -> Fail {
    ("not_found", format!("no {kind} {id} for this scope"))
}

/// `revision_conflict` with a message.
pub fn conflict(msg: impl Into<String>) -> Fail {
    ("revision_conflict", msg.into())
}

/// `bad_input` unless `value` is one of `allowed`.
pub fn one_of(value: &str, allowed: &[&str], name: &str) -> Result<(), Fail> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(bad(format!(
            "{name} must be one of {}, got {value}",
            allowed.join(", ")
        )))
    }
}

/// Trimmed text, or None when absent or blank.
pub fn trimmed_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The optional instant as stored: parsed and rewritten in the fixed-width UTC form.
pub fn instant_opt(raw: Option<&str>, what: &str) -> Result<Option<String>, Fail> {
    raw.map(|s| time::parse_instant(s, what).map(time::format_instant))
        .transpose()
}

/// The clock for a command: `now` when given, else the current time, as seconds and as stored text.
pub fn clock(now: Option<&str>) -> Result<(i64, String), Fail> {
    let secs = time::now_secs(now)?;
    Ok((secs, time::format_instant(secs)))
}

/// A record id is a plain token: no `@`, which separates the parts of an occurrence id.
pub fn content_id_of(raw: &str) -> Result<String, Fail> {
    let id = raw.trim().to_string();
    non_empty(&id, "content_id")?;
    if id.contains('@') {
        return Err(bad("content_id must not contain @"));
    }
    Ok(id)
}

/// `true` when `at` is strictly after the expiry instant. A record without expiry never expires.
pub fn past_expiry(expires_at: Option<&str>, at: i64) -> Result<bool, Fail> {
    match expires_at {
        None => Ok(false),
        Some(e) => Ok(at > time::parse_instant(e, "expires_at")?),
    }
}

/// The derived state: `withdrawn` when stored so, else `expired` when the clock is past expiry, else `active`.
pub fn effective_state(stored: &str, expires_at: Option<&str>, now: i64) -> Result<String, Fail> {
    if stored == "withdrawn" {
        return Ok("withdrawn".to_string());
    }
    if past_expiry(expires_at, now)? {
        return Ok("expired".to_string());
    }
    Ok("active".to_string())
}

/// The record with its derived state set at `now`.
pub fn with_derived_state(mut record: ContentRecord, now: i64) -> Result<ContentRecord, Fail> {
    let state = effective_state(&record.state, record.expires_at.as_deref(), now)?;
    record.state = state;
    Ok(record)
}

/// `revision_conflict` unless the record is at `expected`.
pub fn check_expected(cur: &ContentRecord, expected: i64) -> Result<(), Fail> {
    if cur.revision != expected {
        return Err(conflict(format!(
            "content {} is at revision {}; expected_revision {expected} is stale",
            cur.content_id, cur.revision
        )));
    }
    Ok(())
}

/// Earliest instant at or after `from` at least `window` seconds from every instant in `taken`.
/// Each step moves to the latest instant still in the way, so the result is the first point outside
/// every open interval `(o - window, o + window)`. A zero window never blocks.
pub fn earliest_free(from: i64, taken: &[i64], window: i64) -> i64 {
    let mut t = from;
    loop {
        let blocking = taken
            .iter()
            .filter(|&&o| (t - o).abs() < window)
            .max()
            .copied();
        match blocking {
            None => return t,
            Some(o) => t = o + window,
        }
    }
}

/// A primary metric name: lowercase letters, digits, underscores or dots, at most 64 characters.
pub fn metric_name_ok(metric: &str) -> bool {
    !metric.is_empty()
        && metric.len() <= 64
        && metric
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
}

/// The compared value of one published entry, by the 24-hour rule: the lifetime observation closest to
/// 24 hours after publish, never before that window and never after `now`. `observations` are the stored
/// lifetime observations of the metric for the entry's latest complete job. An unavailable or non-integer
/// value is not compared (`None`).
pub fn compared_value(
    published_at: &str,
    now: i64,
    observations: &[Observation],
) -> Result<Option<i128>, Fail> {
    let published = time::parse_instant(published_at, "published_at")?;
    let mut best: Option<(i64, &Observation)> = None;
    for obs in observations {
        let at = time::parse_instant(&obs.observed_at, "observed_at")?;
        let age = at - published;
        if age < OBSERVATION_AFTER_PUBLISH_SECS || at > now {
            continue;
        }
        if best.as_ref().is_none_or(|(b, _)| age < *b) {
            best = Some((age, obs));
        }
    }
    Ok(match best {
        Some((_, obs)) if obs.state == "value" => obs
            .value
            .as_deref()
            .and_then(|text| text.parse::<i128>().ok()),
        _ => None,
    })
}

/// The variant id an occurrence holds for one kind.
pub fn picked<'a>(o: &'a ContentOccurrence, kind: &str) -> Option<&'a str> {
    if kind == "caption" {
        o.caption_variant_id.as_deref()
    } else {
        o.cta_variant_id.as_deref()
    }
}

/// Counts for each stored variant of one kind. Only published occurrences count toward the minimum.
/// Occurrences with no variant of that kind are not counted. `values` holds the compared value of each
/// published occurrence, keyed by occurrence id, when a primary metric is declared (`measured`).
pub fn variant_counts(
    variants: &[ContentVariant],
    kind: &str,
    occurrences: &[ContentOccurrence],
    min: i64,
    measured: bool,
    values: &BTreeMap<String, i128>,
) -> Vec<VariantCount> {
    variants
        .iter()
        .filter(|v| v.kind == kind)
        .map(|v| {
            let mine: Vec<&ContentOccurrence> = occurrences
                .iter()
                .filter(|o| picked(o, kind) == Some(v.variant_id.as_str()))
                .collect();
            let published = mine.iter().filter(|o| o.state == "published").count() as i64;
            let compared_values: Vec<i128> = mine
                .iter()
                .filter(|o| o.state == "published")
                .filter_map(|o| values.get(&o.occurrence_id).copied())
                .collect();
            let compared = compared_values.len() as i64;
            let total: i128 = compared_values.iter().sum();
            VariantCount {
                variant_id: v.variant_id.clone(),
                text: v.text.clone(),
                planned: mine.iter().filter(|o| o.state == "planned").count() as i64,
                published,
                cancelled: mine.iter().filter(|o| o.state == "cancelled").count() as i64,
                compared,
                total: total.to_string(),
                meets_minimum: if measured {
                    compared >= min
                } else {
                    published >= min
                },
            }
        })
        .collect()
}

/// Reasons one kind of variants is not comparable. Empty when it is.
pub fn kind_reasons(kind: &str, counts: &[VariantCount], min: i64, measured: bool) -> Vec<String> {
    let mut reasons = Vec::new();
    if counts.len() < 2 {
        reasons.push(format!(
            "fewer than two {kind} variants are stored ({})",
            counts.len()
        ));
    }
    for c in counts {
        if !c.meets_minimum {
            reasons.push(if measured {
                format!(
                    "{kind} variant {} has {} compared occurrences; the minimum is {min}",
                    c.variant_id, c.compared
                )
            } else {
                format!(
                    "{kind} variant {} has {} published occurrences; the minimum is {min}",
                    c.variant_id, c.published
                )
            });
        }
    }
    reasons
}

/// The strict maximum mean of one compared kind, by exact integer cross-multiplication. `Ok(None)` when the kind
/// has no variant. `Err` names the tie. Callers check the counts and the minimum first.
pub fn kind_winner(kind: &str, counts: &[VariantCount]) -> Result<Option<String>, String> {
    let mut top: Vec<&VariantCount> = Vec::new();
    for c in counts {
        let c_total: i128 = c.total.parse().unwrap_or(0);
        let leader = top
            .first()
            .map(|t| (t.total.parse::<i128>().unwrap_or(0), t.compared as i128));
        match leader {
            None => top.push(c),
            Some((t_total, t_compared)) => {
                let lhs = c_total * t_compared;
                let rhs = t_total * c.compared as i128;
                if lhs > rhs {
                    top.clear();
                    top.push(c);
                } else if lhs == rhs {
                    top.push(c);
                }
            }
        }
    }
    match top.as_slice() {
        [] => Ok(None),
        [only] => Ok(Some(only.variant_id.clone())),
        many => Err(format!(
            "{kind} variants {} tie on the primary metric mean; no winner is named",
            many.iter()
                .map(|c| c.variant_id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}
