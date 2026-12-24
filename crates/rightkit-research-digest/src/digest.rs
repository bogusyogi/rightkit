//! The digest rules: input checks, the plan (free slots and entries in order), and the apply sequence. Every
//! read and write goes through [`DigestStore`], which extends the host's [`CalendarStore`]. The calendar calls
//! are `rightkit-content-plan`'s, unchanged.
//!
//! - `put` stores a digest once. The same id with the same content is a no-op; different content is
//!   `digest_mismatch`. An entry without a source is `bad_input` naming the entry.
//! - `plan` lists what `apply` would add. A slot is free when its UTC instant is not the instant of a calendar
//!   entry in scope (an entry this plan would create does not count) and not reserved. Entries take the free
//!   slots in order; the rest are `unplaced`. Every slot is checked (zone, wall time, day inside the week)
//!   before anything is written.
//! - `apply` does, per planned item: `brief.put` (lineage in the payload), then `calendar.put` (state draft,
//!   caption starting with the placeholder prefix so `calendar.approve` refuses it), then records the
//!   application and its slot reservation in one transaction. Ids derive from the digest and entry ids, so a
//!   retry reuses the brief and the entry and records nothing twice.
//! - `applied` lists which digest entries produced which calendar entries.
//! - `release` frees one reservation (the calendar entry is untouched); `reserved` lists them.
use std::collections::BTreeSet;

use rightkit_content_plan::calendar::{self, PLACEHOLDER_CAPTION_PREFIX};
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{
    bad, in_txn, internal, parse_input, require_channel, to_value,
};
use serde_json::{json, Value};

use crate::port::DigestStore;
use crate::protocol::{
    DigestApplication, DigestAppliedInput, DigestAppliedOutput, DigestApplyInput,
    DigestApplyOutput, DigestEntry, DigestEntryInput, DigestGetInput, DigestListInput,
    DigestListOutput, DigestPlanInput, DigestPlanItem, DigestPlanOutput, DigestPutInput,
    DigestPutOutput, DigestRecord, DigestReleaseInput, DigestReleaseOutput, DigestReservedInput,
    DigestReservedOutput, DigestSlot, DigestSlotReservation,
};
use crate::Fail;

/// Ids are 1 to this many bytes: letters, digits, `-` and `_`. The derived ids join them with `.`.
const MAX_ID: usize = 48;
/// The seven days a week plan covers, in seconds.
const WEEK_SECS: i64 = 7 * 86_400;

/// The copy and the brief type the host gives the digest. Both are product wording, so they are passed in.
#[derive(Debug, Clone, Copy)]
pub struct DigestConfig<'a> {
    /// The sentence-case noun of the copy, for example "Research digest". It opens every brief title and
    /// draft caption, and the not-found message uses it in lower case.
    pub label: &'a str,
    /// The brief type every digest brief carries.
    pub brief_type: &'a str,
}

/// The digest commands over a host store.
#[derive(Debug, Clone, Copy)]
pub struct Digests<'a, S: DigestStore> {
    store: &'a S,
    config: DigestConfig<'a>,
}

impl<'a, S: DigestStore> Digests<'a, S> {
    pub fn new(store: &'a S, config: DigestConfig<'a>) -> Self {
        Self { store, config }
    }

    /// `digest.put`: stores the digest once. The same content again is `unchanged`; different content is
    /// `digest_mismatch`, and nothing is written.
    pub fn put(&self, input: Value) -> Result<Value, Fail> {
        let req: DigestPutInput = parse_input(input, "digest.put")?;
        check_id(&req.digest_id, "digest_id")?;
        check_date(&req.digest_date, "digest_date")?;
        let now = time::parse_instant(&req.now, "now")?;
        let entries = check_entries(&req.entries)?;
        let entry_count = entries.len() as i64;

        let unchanged = in_txn(self.store, || {
            require_channel(self.store, &req.scope)?;
            match self.store.digest(&req.scope, &req.digest_id)? {
                Some(old) => {
                    if old.digest_date != req.digest_date || old.entries != entries {
                        return Err((
                            "digest_mismatch",
                            format!(
                                "digest {} is already stored with different content; a digest is immutable",
                                req.digest_id
                            ),
                        ));
                    }
                    Ok(true)
                }
                None => {
                    self.store.insert_digest(&DigestRecord {
                        scope: req.scope.clone(),
                        digest_id: req.digest_id.clone(),
                        digest_date: req.digest_date.clone(),
                        entries: entries.clone(),
                        created_at: time::format_instant(now),
                    })?;
                    Ok(false)
                }
            }
        })?;
        to_value(&DigestPutOutput {
            scope: req.scope,
            digest_id: req.digest_id,
            digest_date: req.digest_date,
            entry_count,
            unchanged,
        })
    }

    /// `digest.get`: one digest in scope.
    pub fn get(&self, input: Value) -> Result<Value, Fail> {
        let req: DigestGetInput = parse_input(input, "digest.get")?;
        require_channel(self.store, &req.scope)?;
        to_value(&self.load(&req.scope, &req.digest_id)?)
    }

    /// `digest.list`: every digest in scope, ordered by digest date then id.
    pub fn list(&self, input: Value) -> Result<Value, Fail> {
        let req: DigestListInput = parse_input(input, "digest.list")?;
        require_channel(self.store, &req.scope)?;
        let digests = self.store.digests(&req.scope)?;
        to_value(&DigestListOutput {
            scope: req.scope,
            digests,
        })
    }

    /// `digest.plan`: what `digest.apply` would add. Writes nothing.
    pub fn plan(&self, input: Value) -> Result<Value, Fail> {
        let req: DigestPlanInput = parse_input(input, "digest.plan")?;
        require_channel(self.store, &req.scope)?;
        let digest = self.load(&req.scope, &req.digest_id)?;
        let planned = build_plan(self.store, &req.scope, &digest, &req.week_start, &req.slots)?;
        to_value(&DigestPlanOutput {
            scope: req.scope,
            digest_id: req.digest_id,
            week_start: req.week_start,
            items: planned.items,
            unplaced: planned.unplaced,
            already_applied: planned.already_applied,
        })
    }

    /// `digest.apply`: creates the brief and the draft calendar entry for each planned item, in plan order, and
    /// records each application. A replay reuses what exists and returns an empty `diff`.
    pub fn apply(&self, input: Value) -> Result<Value, Fail> {
        let req: DigestApplyInput = parse_input(input, "digest.apply")?;
        let now = time::parse_instant(&req.now, "now")?;
        let stamp = time::format_instant(now);

        require_channel(self.store, &req.scope)?;
        let digest = self.load(&req.scope, &req.digest_id)?;
        let planned = build_plan(self.store, &req.scope, &digest, &req.week_start, &req.slots)?;

        let mut diff = Vec::new();
        for item in planned.items {
            let brief = calendar::brief_put(
                self.store,
                json!({
                    "scope": req.scope,
                    "brief_id": item.brief_id,
                    "brief_type": self.config.brief_type,
                    "title": format!(
                        "{} {} entry {}: {}",
                        self.config.label, req.digest_id, item.digest_entry_id, item.entry.topic
                    ),
                    "payload": {
                        "digest_id": req.digest_id,
                        "digest_date": digest.digest_date,
                        "digest_entry_id": item.digest_entry_id,
                        "topic": item.entry.topic,
                        "finding": item.entry.finding,
                        "source": item.entry.source,
                        "fetched_on": item.entry.fetched_on,
                        "platform": item.entry.platform,
                        "format": item.entry.format,
                        "week_start": req.week_start,
                    },
                    "now": req.now,
                }),
            )?;
            let brief_revision = brief
                .get("revision")
                .and_then(Value::as_i64)
                .ok_or_else(|| internal("brief.put returned no revision"))?;

            match calendar::calendar_get(
                self.store,
                json!({ "scope": req.scope, "entry_id": item.entry_id, "now": req.now }),
            ) {
                Ok(_) => {}
                Err(e) if e.0 != "not_found" => return Err(e),
                Err(_) => {
                    calendar::calendar_put(
                        self.store,
                        json!({
                            "scope": req.scope,
                            "entry_id": item.entry_id,
                            "brief_id": item.brief_id,
                            "brief_revision": brief_revision,
                            "platform": item.entry.platform,
                            "format": item.entry.format,
                            "caption": format!(
                                "{} {} {}, entry {} ({}): {}. Source: {}",
                                PLACEHOLDER_CAPTION_PREFIX,
                                self.config.label,
                                req.digest_id,
                                item.digest_entry_id,
                                item.entry.topic,
                                item.entry.finding,
                                item.entry.source
                            ),
                            "media": [],
                            "timezone": item.timezone,
                            "local_time": item.local_time,
                            "fold": item.fold,
                            "now": req.now,
                        }),
                    )?;
                }
            }

            let application = DigestApplication {
                digest_id: req.digest_id.clone(),
                digest_entry_id: item.digest_entry_id.clone(),
                brief_id: item.brief_id.clone(),
                entry_id: item.entry_id.clone(),
                applied_at: stamp.clone(),
            };
            let added = in_txn(self.store, || {
                require_channel(self.store, &req.scope)?;
                let added = self.store.insert_application(&req.scope, &application)?;
                if added {
                    self.store.insert_reservation(
                        &req.scope,
                        &DigestSlotReservation {
                            digest_id: req.digest_id.clone(),
                            digest_entry_id: item.digest_entry_id.clone(),
                            entry_id: item.entry_id.clone(),
                            scheduled_at: item.scheduled_at.clone(),
                            reserved_at: stamp.clone(),
                        },
                    )?;
                }
                Ok(added)
            })?;
            if added {
                diff.push(application);
            }
        }

        to_value(&DigestApplyOutput {
            scope: req.scope,
            digest_id: req.digest_id,
            week_start: req.week_start,
            diff,
            already_applied: planned.already_applied,
            unplaced: planned.unplaced,
        })
    }

    /// `digest.applied`: which digest entries produced which calendar entries.
    pub fn applied(&self, input: Value) -> Result<Value, Fail> {
        let req: DigestAppliedInput = parse_input(input, "digest.applied")?;
        require_channel(self.store, &req.scope)?;
        if self.store.digest(&req.scope, &req.digest_id)?.is_none() {
            return Err(self.not_found(&req.digest_id));
        }
        let applications = self.store.applications(&req.scope, &req.digest_id)?;
        to_value(&DigestAppliedOutput {
            scope: req.scope,
            digest_id: req.digest_id,
            applications,
        })
    }

    /// `digest.release`: frees the slot one digest entry reserved. The calendar entry is untouched. An entry with
    /// no reservation reports `released: false`; a digest that is not stored is `not_found`.
    pub fn release(&self, input: Value) -> Result<Value, Fail> {
        let req: DigestReleaseInput = parse_input(input, "digest.release")?;
        check_id(&req.digest_id, "digest_id")?;
        check_id(&req.digest_entry_id, "digest_entry_id")?;
        let released = in_txn(self.store, || {
            require_channel(self.store, &req.scope)?;
            if self.store.digest(&req.scope, &req.digest_id)?.is_none() {
                return Err(self.not_found(&req.digest_id));
            }
            self.store
                .delete_reservation(&req.scope, &req.digest_id, &req.digest_entry_id)
        })?;
        to_value(&DigestReleaseOutput {
            scope: req.scope,
            digest_id: req.digest_id,
            digest_entry_id: req.digest_entry_id,
            released,
        })
    }

    /// `digest.reserved`: the reserved slots in scope (one digest when `digest_id` is given), by instant.
    pub fn reserved(&self, input: Value) -> Result<Value, Fail> {
        let req: DigestReservedInput = parse_input(input, "digest.reserved")?;
        require_channel(self.store, &req.scope)?;
        let reservations = self
            .store
            .reservations(&req.scope, req.digest_id.as_deref())?;
        to_value(&DigestReservedOutput {
            scope: req.scope,
            reservations,
        })
    }

    fn load(&self, scope: &Scope, digest_id: &str) -> Result<DigestRecord, Fail> {
        self.store
            .digest(scope, digest_id)?
            .ok_or_else(|| self.not_found(digest_id))
    }

    fn not_found(&self, digest_id: &str) -> Fail {
        (
            "not_found",
            format!(
                "no {} {digest_id} for this scope",
                self.config.label.to_lowercase()
            ),
        )
    }
}

fn id_ok(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_ID
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn check_id(raw: &str, what: &str) -> Result<(), Fail> {
    if id_ok(raw) {
        Ok(())
    } else {
        Err(bad(format!(
            "{what} must be 1 to {MAX_ID} letters, digits, '-' or '_', got {raw:?}"
        )))
    }
}

/// A `YYYY-MM-DD` date, checked as the start of its day.
fn check_date(raw: &str, what: &str) -> Result<(), Fail> {
    // rightkit-time 0.1.0 has no date-only parser; a midnight RFC 3339 instant validates the civil date.
    let ok = raw.len() == 10
        && rightkit_time::DateTime::parse_rfc3339(&format!("{raw}T00:00:00Z")).is_some();
    if ok {
        Ok(())
    } else {
        Err(bad(format!(
            "{what} must be a date YYYY-MM-DD, got {raw:?}"
        )))
    }
}

/// The first day after the week that starts on `week_start` (`YYYY-MM-DD`).
fn week_end(week_start: &str) -> Result<String, Fail> {
    let start = time::parse_instant(&format!("{week_start}T00:00:00Z"), "week_start")?;
    Ok(time::format_instant(start + WEEK_SECS)[..10].to_string())
}

/// A source is an http or https url, or `path:line` with a line of 1 or more.
fn source_ok(raw: &str) -> bool {
    if let Some(rest) = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
    {
        return !rest.is_empty();
    }
    match raw.rsplit_once(':') {
        Some((path, line)) => !path.trim().is_empty() && line.parse::<u64>().is_ok_and(|n| n >= 1),
        None => false,
    }
}

fn entry_id_for(digest_id: &str, entry_id: &str) -> String {
    format!("digest_entry.{digest_id}.{entry_id}")
}

fn brief_id_for(digest_id: &str, entry_id: &str) -> String {
    format!("digest_brief.{digest_id}.{entry_id}")
}

/// Checks every entry and returns the stored form. A digest has at least one entry.
fn check_entries(input: &[DigestEntryInput]) -> Result<Vec<DigestEntry>, Fail> {
    if input.is_empty() {
        return Err(bad("entries must not be empty"));
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(input.len());
    for e in input {
        check_id(&e.entry_id, "entry_id")?;
        if !seen.insert(e.entry_id.as_str()) {
            return Err(bad(format!(
                "entry {} appears more than once in the digest",
                e.entry_id
            )));
        }
        let source = e.source.as_deref().map(str::trim).unwrap_or("");
        if source.is_empty() {
            return Err(bad(format!(
                "entry {} has no source: give an http(s) url or path:line",
                e.entry_id
            )));
        }
        if !source_ok(source) {
            return Err(bad(format!(
                "entry {} source must be an http(s) url or path:line, got {source}",
                e.entry_id
            )));
        }
        let fetched_on = e.fetched_on.trim();
        check_date(fetched_on, "fetched_on").map_err(|_| {
            bad(format!(
                "entry {} fetched_on must be a date YYYY-MM-DD, got {fetched_on:?}",
                e.entry_id
            ))
        })?;
        for (value, what) in [
            (&e.topic, "topic"),
            (&e.finding, "finding"),
            (&e.platform, "platform"),
            (&e.format, "format"),
        ] {
            if value.trim().is_empty() {
                return Err(bad(format!("entry {} has an empty {what}", e.entry_id)));
            }
        }
        out.push(DigestEntry {
            entry_id: e.entry_id.clone(),
            topic: e.topic.trim().to_string(),
            finding: e.finding.trim().to_string(),
            source: source.to_string(),
            fetched_on: fetched_on.to_string(),
            platform: e.platform.trim().to_string(),
            format: e.format.trim().to_string(),
        });
    }
    Ok(out)
}

/// The result of planning: the items to add, the entries with no free slot, and the applications already made.
struct Planned {
    items: Vec<DigestPlanItem>,
    unplaced: Vec<String>,
    already_applied: Vec<DigestApplication>,
}

/// The pure part of the plan, shared by `plan` and `apply`. Reads the store, writes nothing.
fn build_plan<S: DigestStore>(
    store: &S,
    scope: &Scope,
    digest: &DigestRecord,
    week_start: &str,
    slots: &[DigestSlot],
) -> Result<Planned, Fail> {
    check_date(week_start, "week_start")?;
    let week_end = week_end(week_start)?;

    // Every slot is resolved before any write: its zone and wall time, and its day inside the week.
    let mut resolved = Vec::with_capacity(slots.len());
    for (index, slot) in slots.iter().enumerate() {
        let fold = time::parse_fold(slot.fold.as_deref())?;
        let secs = time::to_utc(&slot.timezone, &slot.local_time, fold)?;
        let day = slot.local_time.get(..10).unwrap_or("");
        if day < week_start || day >= week_end.as_str() {
            return Err(bad(format!(
                "slot {index} local_time {} is outside the week starting {week_start}",
                slot.local_time
            )));
        }
        resolved.push((index, time::format_instant(secs)));
    }

    let already_applied = store.applications(scope, &digest.digest_id)?;
    let pending: Vec<DigestEntry> = {
        let applied_ids: BTreeSet<&str> = already_applied
            .iter()
            .map(|a| a.digest_entry_id.as_str())
            .collect();
        digest
            .entries
            .iter()
            .filter(|e| !applied_ids.contains(e.entry_id.as_str()))
            .cloned()
            .collect()
    };
    let planned_ids: BTreeSet<String> = pending
        .iter()
        .map(|e| entry_id_for(&digest.digest_id, &e.entry_id))
        .collect();

    // Instants already used by calendar entries in scope, except the rows this plan would itself write.
    let mut taken = BTreeSet::new();
    for entry in store.list_entries(scope, None, None)? {
        if !planned_ids.contains(&entry.entry_id) {
            taken.insert(entry.scheduled_at);
        }
    }

    // Reserved instants stay taken after the draft that took them moved to another time.
    for reservation in store.reservations(scope, None)? {
        taken.insert(reservation.scheduled_at);
    }

    let mut used = BTreeSet::new();
    let mut free = Vec::new();
    for (index, at) in resolved {
        if taken.contains(&at) || !used.insert(at.clone()) {
            continue;
        }
        free.push((index, at));
    }

    let mut free_iter = free.into_iter();
    let mut items = Vec::new();
    let mut unplaced = Vec::new();
    for entry in pending {
        match free_iter.next() {
            Some((index, at)) => {
                let slot = &slots[index];
                items.push(DigestPlanItem {
                    digest_entry_id: entry.entry_id.clone(),
                    brief_id: brief_id_for(&digest.digest_id, &entry.entry_id),
                    entry_id: entry_id_for(&digest.digest_id, &entry.entry_id),
                    slot_index: index as i64,
                    scheduled_at: at,
                    timezone: slot.timezone.clone(),
                    local_time: slot.local_time.clone(),
                    fold: slot.fold.clone(),
                    entry,
                });
            }
            None => unplaced.push(entry.entry_id),
        }
    }
    Ok(Planned {
        items,
        unplaced,
        already_applied,
    })
}
