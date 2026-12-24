//! The content record commands: put, get, list, withdraw, variants, occurrences (plan, cancel, mark
//! published) and next allowed time. Each write runs in one host transaction through [`ContentStore`].
//! This module makes NO network call and posts nothing.
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::{Scope, PLATFORMS};
use rightkit_social_publish::util::{
    bad, in_txn, invalid_transition, non_empty, parse_input, require_channel, to_value,
};
use serde_json::Value;

use crate::experiments;
use crate::protocol::{
    ContentAddVariantInput, ContentAddVariantOutput, ContentCancelOccurrenceInput, ContentGetInput,
    ContentGetOutput, ContentListInput, ContentListOutput, ContentMarkPublishedInput,
    ContentNextAllowedInput, ContentNextAllowedOutput, ContentOccurrence,
    ContentPlanOccurrenceInput, ContentPlanOccurrenceOutput, ContentPutInput, ContentRecord,
    ContentVariant, ContentWithdrawInput, ContentWithdrawOutput, CONTENT_MEDIA_KINDS,
    CONTENT_STATES, CONTENT_VARIANT_KINDS,
};
use crate::rules::{
    check_expected, clock, conflict, content_id_of, earliest_free, instant_opt, missing, one_of,
    past_expiry, trimmed_opt, with_derived_state, SECS_PER_DAY,
};
use crate::store::ContentStore;
use crate::Fail;

/// Every method this module routes in [`dispatch`].
pub const METHODS: &[&str] = &[
    "content.put",
    "content.get",
    "content.list",
    "content.withdraw",
    "content.add_variant",
    "content.plan_occurrence",
    "content.cancel_occurrence",
    "content.mark_published",
    "content.next_allowed",
    "content.experiment_summary",
    "content.declare_metric",
];

/// Methods that write. A dry run reports these and writes nothing.
pub const WRITE_METHODS: &[&str] = &[
    "content.declare_metric",
    "content.put",
    "content.withdraw",
    "content.add_variant",
    "content.plan_occurrence",
    "content.cancel_occurrence",
    "content.mark_published",
];

/// The record at `content_id` with its derived state at `now`, or `not_found`.
pub fn record_or_missing(
    store: &dyn ContentStore,
    scope: &Scope,
    content_id: &str,
    now: i64,
) -> Result<ContentRecord, Fail> {
    let stored = store
        .record(scope, content_id)?
        .ok_or_else(|| missing("content record", content_id))?;
    with_derived_state(stored, now)
}

/// A stored variant id for a record, checked for kind and ownership. `None` when the request gave none.
fn check_variant(
    store: &dyn ContentStore,
    scope: &Scope,
    content_id: &str,
    variant_id: Option<&str>,
    kind: &str,
) -> Result<Option<String>, Fail> {
    match trimmed_opt(variant_id) {
        None => Ok(None),
        Some(id) => {
            let found = store
                .variant(scope, &id)?
                .filter(|v| v.content_id == content_id && v.kind == kind)
                .ok_or_else(|| {
                    (
                        "variant_not_found",
                        format!("no {kind} variant {id} for content {content_id} in this scope"),
                    )
                })?;
            Ok(Some(found.variant_id))
        }
    }
}

/// `content.put`: create or edit one record. Editing a withdrawn record is `invalid_transition`.
pub fn content_put(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentPutInput = parse_input(input, "content.put")?;
    let content_id = content_id_of(&req.content_id)?;
    non_empty(&req.title, "title")?;
    if req.media.is_empty() {
        return Err(bad("media must list at least one item"));
    }
    for m in &req.media {
        non_empty(&m.hash, "media hash")?;
        one_of(&m.kind, &CONTENT_MEDIA_KINDS, "media kind")?;
    }
    if !(0..=36_500).contains(&req.cooldown_days) {
        return Err(bad(format!(
            "cooldown_days must be from 0 to 36500, got {}",
            req.cooldown_days
        )));
    }
    let expires_at = instant_opt(req.expires_at.as_deref(), "expires_at")?;
    let (now, stamp) = clock(req.now.as_deref())?;

    in_txn(store, || -> Result<Value, Fail> {
        require_channel(store, &req.scope)?;
        let scope = &req.scope;
        match store.record(scope, &content_id)? {
            None => {
                match req.expected_revision {
                    None | Some(0) => {}
                    Some(n) => {
                        return Err(conflict(format!(
                            "content {content_id} does not exist (revision 0); expected_revision {n} is stale"
                        )))
                    }
                }
                let record = ContentRecord {
                    scope: scope.clone(),
                    content_id: content_id.clone(),
                    title: req.title.clone(),
                    media: req.media.clone(),
                    base_caption: req.base_caption.clone(),
                    evergreen: req.evergreen,
                    cooldown_days: req.cooldown_days,
                    expires_at: expires_at.clone(),
                    state: "active".to_string(),
                    withdrawal_reason: None,
                    revision: 1,
                    created_at: stamp.clone(),
                    updated_at: stamp.clone(),
                };
                store.insert_record(&record)?;
            }
            Some(stored) => {
                let cur = with_derived_state(stored, now)?;
                let expected = req.expected_revision.ok_or_else(|| {
                    (
                        "revision_required",
                        format!("content {content_id} exists: expected_revision is required"),
                    )
                })?;
                check_expected(&cur, expected)?;
                if cur.state == "withdrawn" {
                    return Err(invalid_transition(format!(
                        "content {content_id} is withdrawn and cannot be edited"
                    )));
                }
                let edited = ContentRecord {
                    scope: scope.clone(),
                    content_id: content_id.clone(),
                    title: req.title.clone(),
                    media: req.media.clone(),
                    base_caption: req.base_caption.clone(),
                    evergreen: req.evergreen,
                    cooldown_days: req.cooldown_days,
                    expires_at: expires_at.clone(),
                    state: "active".to_string(),
                    withdrawal_reason: None,
                    revision: cur.revision + 1,
                    created_at: cur.created_at.clone(),
                    updated_at: stamp.clone(),
                };
                if !store.put_record(&edited, expected)? {
                    return Err(conflict(format!(
                        "content {content_id} changed while it was written"
                    )));
                }
            }
        }
        let saved = record_or_missing(store, scope, &content_id, now)?;
        to_value(&saved)
    })
}

/// `content.get`: one record with its variants, at the clock given by `now`.
pub fn content_get(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentGetInput = parse_input(input, "content.get")?;
    let now = time::now_secs(req.now.as_deref())?;
    require_channel(store, &req.scope)?;
    let record = record_or_missing(store, &req.scope, &req.content_id, now)?;
    let variants = store.variants_of(&req.scope, &req.content_id)?;
    to_value(&ContentGetOutput { record, variants })
}

/// `content.list`: the records in one scope, filtered by derived state when given. Ordered by content id.
pub fn content_list(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentListInput = parse_input(input, "content.list")?;
    if let Some(state) = req.state.as_deref() {
        one_of(state, &CONTENT_STATES, "state")?;
    }
    let now = time::now_secs(req.now.as_deref())?;
    require_channel(store, &req.scope)?;
    let mut records = Vec::new();
    for stored in store.records_of(&req.scope)? {
        let record = with_derived_state(stored, now)?;
        if req.state.as_deref().is_none_or(|s| s == record.state) {
            records.push(record);
        }
    }
    to_value(&ContentListOutput {
        scope: req.scope.clone(),
        records,
    })
}

/// `content.withdraw`: ends a record. Its planned occurrences become cancelled in the same transaction.
pub fn content_withdraw(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentWithdrawInput = parse_input(input, "content.withdraw")?;
    let content_id = content_id_of(&req.content_id)?;
    let reason = req.reason.trim().to_string();
    if reason.is_empty() {
        return Err(bad("reason must not be empty"));
    }
    let (now, stamp) = clock(req.now.as_deref())?;

    in_txn(store, || -> Result<Value, Fail> {
        require_channel(store, &req.scope)?;
        let scope = &req.scope;
        let cur = record_or_missing(store, scope, &content_id, now)?;
        check_expected(&cur, req.expected_revision)?;
        if cur.state == "withdrawn" {
            return Err(invalid_transition(format!(
                "content {content_id} is already withdrawn"
            )));
        }
        let planned: Vec<String> = store
            .occurrences_of(scope, &content_id)?
            .into_iter()
            .filter(|o| o.state == "planned")
            .map(|o| o.occurrence_id)
            .collect();
        let withdrawn = ContentRecord {
            state: "withdrawn".to_string(),
            withdrawal_reason: Some(reason.clone()),
            revision: cur.revision + 1,
            updated_at: stamp.clone(),
            ..cur.clone()
        };
        if !store.withdraw_record(&withdrawn, req.expected_revision)? {
            return Err(conflict(format!(
                "content {content_id} changed while it was written"
            )));
        }
        store.cancel_planned_for_record(scope, &content_id, &stamp)?;
        let saved = record_or_missing(store, scope, &content_id, now)?;
        to_value(&ContentWithdrawOutput {
            record: saved,
            cancelled_occurrences: planned,
        })
    })
}

/// `content.add_variant`: stores one caption or CTA variant and bumps the record revision.
pub fn content_add_variant(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentAddVariantInput = parse_input(input, "content.add_variant")?;
    let content_id = content_id_of(&req.content_id)?;
    non_empty(&req.variant_id, "variant_id")?;
    non_empty(&req.text, "text")?;
    one_of(&req.kind, &CONTENT_VARIANT_KINDS, "kind")?;
    let (now, stamp) = clock(req.now.as_deref())?;

    in_txn(store, || -> Result<Value, Fail> {
        require_channel(store, &req.scope)?;
        let scope = &req.scope;
        let cur = record_or_missing(store, scope, &content_id, now)?;
        check_expected(&cur, req.expected_revision)?;
        if cur.state == "withdrawn" {
            return Err(invalid_transition(format!(
                "content {content_id} is withdrawn; variants cannot be added"
            )));
        }
        if store.variant(scope, &req.variant_id)?.is_some() {
            return Err((
                "variant_exists",
                format!("variant {} already exists in this scope", req.variant_id),
            ));
        }
        let variant = ContentVariant {
            scope: scope.clone(),
            variant_id: req.variant_id.clone(),
            content_id: content_id.clone(),
            kind: req.kind.clone(),
            text: req.text.clone(),
            created_at: stamp.clone(),
        };
        store.insert_variant(&variant)?;
        let bumped = ContentRecord {
            revision: cur.revision + 1,
            updated_at: stamp.clone(),
            ..cur.clone()
        };
        if !store.bump_record(&bumped, req.expected_revision)? {
            return Err(conflict(format!(
                "content {content_id} changed while it was written"
            )));
        }
        let record = record_or_missing(store, scope, &content_id, now)?;
        to_value(&ContentAddVariantOutput { record, variant })
    })
}

/// `content.plan_occurrence`. Checks run in this order and the first failure writes nothing:
/// `content_withdrawn`; `content_expired` (clock or scheduled instant past expiry); `variant_not_found`;
/// an existing key returns that occurrence (`created` false), or `invalid_transition` when it was cancelled,
/// or `occurrence_mismatch` when its variants or calendar entry differ; `cooldown_active`.
pub fn content_plan_occurrence(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentPlanOccurrenceInput = parse_input(input, "content.plan_occurrence")?;
    let content_id = content_id_of(&req.content_id)?;
    one_of(&req.platform, &PLATFORMS, "platform")?;
    let scheduled_req = time::parse_instant(&req.scheduled_at, "scheduled_at")?;
    let (now, stamp) = clock(req.now.as_deref())?;
    let calendar_entry_id = trimmed_opt(req.calendar_entry_id.as_deref());
    let reschedule = req.reschedule_on_cooldown.unwrap_or(false);

    in_txn(store, || -> Result<Value, Fail> {
        require_channel(store, &req.scope)?;
        let scope = &req.scope;
        let mut at = scheduled_req;
        let record = record_or_missing(store, scope, &content_id, now)?;
        if record.state == "withdrawn" {
            return Err((
                "content_withdrawn",
                format!(
                    "content {content_id} is withdrawn: {}",
                    record.withdrawal_reason.clone().unwrap_or_default()
                ),
            ));
        }
        if past_expiry(record.expires_at.as_deref(), now)?
            || past_expiry(record.expires_at.as_deref(), at)?
        {
            return Err((
                "content_expired",
                format!(
                    "content {content_id} expired at {}; it cannot be planned at {} or later",
                    record.expires_at.clone().unwrap_or_default(),
                    req.scheduled_at
                ),
            ));
        }
        let caption_variant_id = check_variant(
            store,
            scope,
            &content_id,
            req.caption_variant_id.as_deref(),
            "caption",
        )?;
        let cta_variant_id = check_variant(
            store,
            scope,
            &content_id,
            req.cta_variant_id.as_deref(),
            "cta",
        )?;

        // A rescheduled plan is replayed by its calendar entry: the same entry returns the occurrence it already got.
        if let (true, Some(entry)) = (reschedule, calendar_entry_id.as_deref()) {
            let replay = store
                .occurrences_of(scope, &content_id)?
                .into_iter()
                .find(|o| {
                    o.state != "cancelled"
                        && o.platform == req.platform
                        && o.calendar_entry_id.as_deref() == Some(entry)
                });
            if let Some(stored) = replay {
                return to_value(&ContentPlanOccurrenceOutput {
                    occurrence: stored,
                    created: false,
                });
            }
        }

        let mut scheduled = time::format_instant(at);
        let mut occurrence_id = format!("{content_id}@{}@{scheduled}", req.platform);
        if let Some(existing) = store.occurrence(scope, &occurrence_id)? {
            if existing.state == "cancelled" {
                return Err(invalid_transition(format!(
                    "occurrence {occurrence_id} was cancelled; plan a new time instead"
                )));
            }
            if existing.caption_variant_id != caption_variant_id
                || existing.cta_variant_id != cta_variant_id
                || existing.calendar_entry_id != calendar_entry_id
            {
                return Err((
                    "occurrence_mismatch",
                    format!(
                        "occurrence {occurrence_id} is already planned with different variants or calendar entry"
                    ),
                ));
            }
            return to_value(&ContentPlanOccurrenceOutput {
                occurrence: existing,
                created: false,
            });
        }

        let live: Vec<ContentOccurrence> = store
            .occurrences_of(scope, &content_id)?
            .into_iter()
            .filter(|o| o.state != "cancelled" && o.platform == req.platform)
            .collect();
        // A record that is not evergreen runs once per platform: a second live occurrence is refused.
        if !record.evergreen {
            if let Some(prior) = live.first() {
                return Err((
                    "content_not_evergreen",
                    format!(
                        "content {content_id} is not evergreen and already has occurrence {} on {}; only an evergreen record is reused",
                        prior.occurrence_id, req.platform
                    ),
                ));
            }
        }
        let mut taken = Vec::with_capacity(live.len());
        for o in &live {
            taken.push(time::parse_instant(&o.scheduled_at, "scheduled_at")?);
        }
        let window = record.cooldown_days * SECS_PER_DAY;
        if let Some(idx) = taken.iter().position(|&o| (at - o).abs() < window) {
            let blocker = &live[idx];
            let earliest = earliest_free(at, &taken, window);
            if !reschedule {
                return Err((
                    "cooldown_active",
                    format!(
                        "content {content_id} on {} is cooling down: occurrence {} at {} is within {} days; earliest_allowed_at {}",
                        req.platform,
                        blocker.occurrence_id,
                        blocker.scheduled_at,
                        record.cooldown_days,
                        time::format_instant(earliest)
                    ),
                ));
            }
            // Reschedule: move to the earliest allowed instant, then check expiry and the key at that instant.
            at = earliest;
            if past_expiry(record.expires_at.as_deref(), at)? {
                return Err((
                    "content_expired",
                    format!(
                        "content {content_id} expires at {}; the earliest allowed time {} is after it",
                        record.expires_at.clone().unwrap_or_default(),
                        time::format_instant(at)
                    ),
                ));
            }
            scheduled = time::format_instant(at);
            occurrence_id = format!("{content_id}@{}@{scheduled}", req.platform);
            if store.occurrence(scope, &occurrence_id)?.is_some() {
                return Err(invalid_transition(format!(
                    "occurrence {occurrence_id} exists at the earliest allowed time; plan again with a later time"
                )));
            }
        }

        let occurrence = ContentOccurrence {
            scope: scope.clone(),
            occurrence_id: occurrence_id.clone(),
            content_id: content_id.clone(),
            platform: req.platform.clone(),
            calendar_entry_id: calendar_entry_id.clone(),
            caption_variant_id: caption_variant_id.clone(),
            cta_variant_id: cta_variant_id.clone(),
            scheduled_at: scheduled.clone(),
            state: "planned".to_string(),
            published_at: None,
            created_at: stamp.clone(),
            updated_at: stamp.clone(),
        };
        store.insert_occurrence(&occurrence)?;
        let saved = store
            .occurrence(scope, &occurrence_id)?
            .ok_or_else(|| missing("occurrence", &occurrence_id))?;
        to_value(&ContentPlanOccurrenceOutput {
            occurrence: saved,
            created: true,
        })
    })
}

/// `content.cancel_occurrence`: only a planned occurrence can be cancelled.
pub fn content_cancel_occurrence(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentCancelOccurrenceInput = parse_input(input, "content.cancel_occurrence")?;
    non_empty(&req.occurrence_id, "occurrence_id")?;
    let (_, stamp) = clock(req.now.as_deref())?;

    in_txn(store, || -> Result<Value, Fail> {
        require_channel(store, &req.scope)?;
        let scope = &req.scope;
        let cur = store
            .occurrence(scope, &req.occurrence_id)?
            .ok_or_else(|| missing("occurrence", &req.occurrence_id))?;
        if cur.state != "planned" {
            return Err(invalid_transition(format!(
                "occurrence {} is {}: only a planned occurrence can be cancelled",
                req.occurrence_id, cur.state
            )));
        }
        if !store.cancel_occurrence(scope, &req.occurrence_id, &stamp)? {
            return Err(conflict(format!(
                "occurrence {} changed while it was written",
                req.occurrence_id
            )));
        }
        let saved = store
            .occurrence(scope, &req.occurrence_id)?
            .ok_or_else(|| missing("occurrence", &req.occurrence_id))?;
        to_value(&saved)
    })
}

/// `content.mark_published`: only a planned occurrence can be marked published.
pub fn content_mark_published(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentMarkPublishedInput = parse_input(input, "content.mark_published")?;
    non_empty(&req.occurrence_id, "occurrence_id")?;
    let (_, stamp) = clock(req.now.as_deref())?;
    let published_at =
        instant_opt(req.published_at.as_deref(), "published_at")?.unwrap_or_else(|| stamp.clone());

    in_txn(store, || -> Result<Value, Fail> {
        require_channel(store, &req.scope)?;
        let scope = &req.scope;
        let cur = store
            .occurrence(scope, &req.occurrence_id)?
            .ok_or_else(|| missing("occurrence", &req.occurrence_id))?;
        if cur.state != "planned" {
            return Err(invalid_transition(format!(
                "occurrence {} is {}: only a planned occurrence can be marked published",
                req.occurrence_id, cur.state
            )));
        }
        if !store.mark_occurrence_published(scope, &req.occurrence_id, &published_at, &stamp)? {
            return Err(conflict(format!(
                "occurrence {} changed while it was written",
                req.occurrence_id
            )));
        }
        let saved = store
            .occurrence(scope, &req.occurrence_id)?
            .ok_or_else(|| missing("occurrence", &req.occurrence_id))?;
        to_value(&saved)
    })
}

/// `content.next_allowed`: the earliest instant at or after `now` the record may run on the platform.
/// Null with a reason when withdrawn or when that instant is past expiry.
pub fn content_next_allowed(store: &dyn ContentStore, input: Value) -> Result<Value, Fail> {
    let req: ContentNextAllowedInput = parse_input(input, "content.next_allowed")?;
    let content_id = content_id_of(&req.content_id)?;
    one_of(&req.platform, &PLATFORMS, "platform")?;
    let (now, stamp) = clock(req.now.as_deref())?;
    require_channel(store, &req.scope)?;
    let record = record_or_missing(store, &req.scope, &content_id, now)?;
    let (earliest_allowed_at, reason) = if record.state == "withdrawn" {
        (None, Some("content_withdrawn".to_string()))
    } else {
        let mut taken = Vec::new();
        for o in store.occurrences_of(&req.scope, &content_id)? {
            if o.state != "cancelled" && o.platform == req.platform {
                taken.push(time::parse_instant(&o.scheduled_at, "scheduled_at")?);
            }
        }
        let t = earliest_free(now, &taken, record.cooldown_days * SECS_PER_DAY);
        if past_expiry(record.expires_at.as_deref(), t)? {
            (None, Some("content_expired".to_string()))
        } else {
            (Some(time::format_instant(t)), None)
        }
    };
    to_value(&ContentNextAllowedOutput {
        scope: req.scope.clone(),
        content_id,
        platform: req.platform.clone(),
        now: stamp,
        state: record.state,
        earliest_allowed_at,
        reason,
    })
}

/// Routes one content method. Unknown methods are `unknown_method`.
pub fn dispatch(store: &dyn ContentStore, method: &str, input: Value) -> Result<Value, Fail> {
    match method {
        "content.put" => content_put(store, input),
        "content.get" => content_get(store, input),
        "content.list" => content_list(store, input),
        "content.withdraw" => content_withdraw(store, input),
        "content.add_variant" => content_add_variant(store, input),
        "content.plan_occurrence" => content_plan_occurrence(store, input),
        "content.cancel_occurrence" => content_cancel_occurrence(store, input),
        "content.mark_published" => content_mark_published(store, input),
        "content.next_allowed" => content_next_allowed(store, input),
        "content.experiment_summary" => experiments::content_experiment_summary(store, input),
        "content.declare_metric" => experiments::content_declare_metric(store, input),
        other => Err(("unknown_method", format!("no content method {other}"))),
    }
}
