//! The neutral form: one JSON line per entry or proposal, so a profile survives any change of layout
//! (the contract amendment that exempts profile entries from "a store with another layout is replaced").
//!
//! Export writes every entry with its history, then every proposal, then every rejected proposal (kind
//! `rejection`, carrying the owner's confirmation record). Import is additive: it never wipes and
//! never overwrites. A line whose entry is already present and identical changes nothing; a line whose id
//! exists with a different content is rejected; anything malformed is rejected with a reason and the other
//! lines still land. Import cannot confirm: an entry line must carry the owner's confirmation record, and a
//! proposal line must name a source other than the owner and carry none.

use crate::entry::{
    check_date, check_key, check_reference, clean_value, entry_id, Entry, Source, State,
    MAX_HISTORY,
};
use crate::profile::{proposal_id, ProfileState, Rejected};
use crate::ProfileError;
use serde::{Deserialize, Serialize};

/// The `format` of every line.
pub const NEUTRAL_FORMAT: &str = "rightkit.profile.neutral.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Entry,
    Proposal,
    Rejection,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    format: String,
    kind: Kind,
    /// Present on an `entry` or `proposal` line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entry: Option<Entry>,
    /// Present on a `rejection` line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rejected: Option<Rejected>,
}

/// A line that was not imported, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    /// 1-based line number in the input.
    pub line: usize,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub inserted: usize,
    pub already_present: usize,
    pub rejected: Vec<Rejection>,
}

/// Every entry, proposal and rejected proposal of `state`, one JSON line each.
pub fn export(state: &ProfileState) -> Result<String, ProfileError> {
    let entries = state.entries.values().map(|e| (Kind::Entry, e));
    let proposals = state.proposals.values().map(|e| (Kind::Proposal, e));
    let mut lines: Vec<Line> = entries
        .chain(proposals)
        .map(|(kind, entry)| Line {
            format: NEUTRAL_FORMAT.to_owned(),
            kind,
            entry: Some(entry.clone()),
            rejected: None,
        })
        .collect();
    lines.extend(state.rejected.values().map(|r| Line {
        format: NEUTRAL_FORMAT.to_owned(),
        kind: Kind::Rejection,
        entry: None,
        rejected: Some(r.clone()),
    }));
    let mut out = String::new();
    for line in &lines {
        let text = serde_json::to_string(line).map_err(|_| ProfileError::Encode)?;
        out.push_str(&text);
        out.push('\n');
    }
    Ok(out)
}

/// Add the lines of `text` to `state`. See the module notes for what is accepted.
pub fn import(state: &mut ProfileState, text: &str) -> ImportReport {
    let mut report = ImportReport::default();
    for (index, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let line = index + 1;
        let parsed: Line = match serde_json::from_str(raw) {
            Ok(parsed) => parsed,
            Err(_) => {
                report.rejected.push(Rejection {
                    line,
                    reason: "not a profile record",
                });
                continue;
            }
        };
        if parsed.format != NEUTRAL_FORMAT {
            report.rejected.push(Rejection {
                line,
                reason: "unknown format",
            });
            continue;
        }
        if parsed.kind == Kind::Rejection {
            let Some(rejected) = parsed.rejected else {
                report.rejected.push(Rejection {
                    line,
                    reason: "a rejection line needs its record",
                });
                continue;
            };
            if let Err(reason) = check_rejection(&rejected) {
                report.rejected.push(Rejection { line, reason });
                continue;
            }
            let key = proposal_id(&rejected.id, &rejected.value);
            match state.rejected.get(&key) {
                Some(existing) if *existing == rejected => report.already_present += 1,
                Some(_) => report.rejected.push(Rejection {
                    line,
                    reason: "an item with this id holds different content",
                }),
                None => {
                    state.rejected.insert(key, rejected);
                    report.inserted += 1;
                }
            }
            continue;
        }
        let Some(entry) = parsed.entry else {
            report.rejected.push(Rejection {
                line,
                reason: "an entry or proposal line needs its entry",
            });
            continue;
        };
        if let Err(reason) = check_line(parsed.kind, &entry) {
            report.rejected.push(Rejection { line, reason });
            continue;
        }
        let (map, key) = match parsed.kind {
            Kind::Proposal => (&mut state.proposals, proposal_id(&entry.id, &entry.value)),
            _ => (&mut state.entries, entry.id.clone()),
        };
        match map.get(&key) {
            Some(existing) if *existing == entry => report.already_present += 1,
            Some(_) => report.rejected.push(Rejection {
                line,
                reason: "an item with this id holds different content",
            }),
            None => {
                map.insert(key, entry);
                report.inserted += 1;
            }
        }
    }
    report
}

/// Whether a rejection record is well formed: its id names its area and key, its value is clean and
/// the owner's confirmation is present.
pub(crate) fn check_rejection(rejected: &Rejected) -> Result<(), &'static str> {
    if rejected.id != entry_id(rejected.area, &rejected.key) {
        return Err("id does not match area and key");
    }
    if check_key(&rejected.key).is_err() {
        return Err("bad key");
    }
    if clean_value(&rejected.value).ok().as_deref() != Some(rejected.value.as_str()) {
        return Err("bad value");
    }
    if rejected.confirmation.check().is_err() {
        return Err("a rejection needs the owner's confirmation");
    }
    Ok(())
}

pub(crate) fn check_line(kind: Kind, entry: &Entry) -> Result<(), &'static str> {
    if entry.id != entry_id(entry.area, &entry.key) {
        return Err("id does not match area and key");
    }
    if check_key(&entry.key).is_err() {
        return Err("bad key");
    }
    if clean_value(&entry.value).ok().as_deref() != Some(entry.value.as_str()) {
        return Err("bad value");
    }
    if check_reference(&entry.source_ref).is_err() {
        return Err("bad source reference");
    }
    if check_date(entry.true_from.as_deref(), "true_from").is_err()
        || check_date(entry.review_by.as_deref(), "review_by").is_err()
    {
        return Err("bad date");
    }
    if entry.sensitivity < entry.area.floor() {
        return Err("sensitivity below the area's floor");
    }
    if entry.history.len() > MAX_HISTORY {
        return Err("too much history");
    }
    match kind {
        Kind::Entry => {
            if entry.state == State::Proposed {
                return Err("an entry line cannot be proposed");
            }
            match &entry.confirmation {
                Some(confirmation) if confirmation.check().is_ok() => Ok(()),
                _ => Err("an entry needs the owner's confirmation"),
            }
        }
        Kind::Rejection => Err("not an entry or proposal"),
        Kind::Proposal => {
            if entry.state != State::Proposed
                || entry.source == Source::Owner
                || entry.confirmation.is_some()
                || !entry.history.is_empty()
            {
                return Err("not a valid proposal");
            }
            Ok(())
        }
    }
}
