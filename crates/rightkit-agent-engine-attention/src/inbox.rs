// Agent Inbox (RK-3, the RightKit half of AG-3 and the routing part of AG-5).
//
// An Inbox item is what the agent found, why, the evidence behind it, what it proposes, and
// where it stands. This module holds: the item, dedupe on (check id + sorted fact ids), a snooze
// and an expiry that run on a caller-supplied clock, quiet hours in local civil time that HOLD
// an alert (never drop it), and the routing rules of "Alerts follow you" as pure functions.
//
// Naming: types are `Inbox*` and the module is `inbox`. Nothing here uses `chat_inbox` or
// anything that reads as Pulse's `/var/lib/pulse-inbox`; this crate never names a path outside
// its own `<state-dir>/attention/` directory. The pre-existing `AttentionState` enum is a
// different thing (typed banner status) and is untouched.
//
// Time: every instant is Unix seconds (`i64`) and always passed in; nothing here reads a clock.
// Zones: quiet-hours windows carry an optional zone name. The crate has no zone database, so the
// caller supplies `offset_for(zone, unix)`, the offset in seconds east of UTC; `zone` is the
// window's own zone name, or `None` when the window names none (the caller's default zone).
//
// Storage: the decision logic is pure functions over `&mut Vec<InboxItem>`. The host persists
// through `InboxStore::update`, one atomic read-modify-write. `FileInboxStore` follows the
// crate's existing pattern (`<state-dir>/attention/inbox.json`, `lock_attention_state`,
// `atomic_write`; a damaged file is an error); `MemoryInboxStore` is for hosts that keep items
// elsewhere. Storage failures are returned, never swallowed.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use rightkit_agent_task_contract::human_request::{
    HUMAN_RECEIPT_SCHEMA_VERSION, HUMAN_REQUEST_SCHEMA_VERSION,
};
use rightkit_agent_task_contract::{
    dedup_key as request_dedup_key, is_legal_request_transition, ActionBinding, DeliveryChannel,
    DeliveryPolicy, HumanReceipt, HumanRequest, HumanRequestError, HumanResponse, InputField,
    ModelVisibleResult, PersonScope, ReceiptOutcome, RequestKind, RequestState, Sensitivity,
    VersionedInputSchema,
};

use super::QuietHoursResponse;
use super::QuietHoursWindow;

// ─── The item ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum InboxState {
    /// Waiting for the owner; eligible for routing.
    Open,
    /// Hidden until `snooze_until`, then returns as `Open`.
    Snoozed,
    /// The owner dismissed it. Terminal; the key stays dismissed.
    Dismissed,
    /// The owner acted on it. Terminal.
    Handled,
    /// `expires_at` passed before it was resolved. Terminal.
    Expired,
}

impl InboxState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            InboxState::Dismissed | InboxState::Handled | InboxState::Expired
        )
    }
}

/// How sure the agent is of a finding. A finding is a candidate, not a verdict: a mismatch can
/// have an innocent explanation, and a lower confidence with `missing_information` says so.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum InboxConfidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalNeed {
    /// Safe to run without a signed approval.
    None,
    /// Needs a signed approval bound to the exact effect before it runs.
    Signed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InboxAction {
    pub id: String,
    pub label: String,
    pub approval: ApprovalNeed,
    /// True when the agent already did this; false when it is only proposed.
    #[serde(default)]
    pub done: bool,
}

/// One alert already sent to one device.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InboxDelivery {
    pub device_id: String,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    pub id: String,
    pub finding: String,
    pub rule: String,
    pub check_id: String,
    /// Sorted, de-duplicated.
    pub fact_ids: Vec<String>,
    pub evidence_ids: Vec<String>,
    #[serde(default)]
    pub proposed_actions: Vec<InboxAction>,
    /// How sure the agent is that this finding is right. `None` when the check did not say.
    #[serde(default)]
    pub confidence: Option<InboxConfidence>,
    /// What information is missing: what the agent could not find or confirm and would need in
    /// order to be sure. Empty when nothing is known to be missing.
    #[serde(default)]
    pub missing_information: Vec<String>,
    pub state: InboxState,
    pub dedupe_key: String,
    #[serde(default)]
    pub urgent: bool,
    pub created_at: i64,
    #[serde(default)]
    pub snooze_until: Option<i64>,
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// When it reached a terminal state.
    #[serde(default)]
    pub resolved_at: Option<i64>,
    /// When the state last changed after the item was raised: what a replicated copy is compared
    /// by. Absent on an item that never changed.
    #[serde(default)]
    pub changed_at: Option<i64>,
    #[serde(default)]
    pub deliveries: Vec<InboxDelivery>,
    /// The human request this item carries (R4 `14`), with its responses, receipt, locators and
    /// protected sessions. `None` for every ordinary finding. See [`HumanRecord`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human: Option<HumanRecord>,
    /// Why the item was raised, deferred or held back (R11 A22). Absent on an item stored before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<AttentionReceipt>,
    /// Related events raised with the same key inside [`MERGE_WINDOW_SECS`] join this item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_key: Option<String>,
}

/// What a check hands over to raise an item. The host mints the id.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewInboxItem {
    pub id: String,
    pub finding: String,
    pub rule: String,
    pub check_id: String,
    pub fact_ids: Vec<String>,
    pub evidence_ids: Vec<String>,
    #[serde(default)]
    pub proposed_actions: Vec<InboxAction>,
    #[serde(default)]
    pub confidence: Option<InboxConfidence>,
    #[serde(default)]
    pub missing_information: Vec<String>,
    #[serde(default)]
    pub urgent: bool,
    #[serde(default)]
    pub expires_at: Option<i64>,
}

/// What [`raise_with`] adds to a [`NewInboxItem`] (R11 A17, A22). Kept apart so every existing
/// `NewInboxItem` literal still compiles.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaiseOptions {
    /// Raise the item already deferred to a stated time, with the reason (A17). Deferral is an
    /// outcome, not a failure to act.
    #[serde(default)]
    pub deferred: Option<Deferral>,
    #[serde(default)]
    pub receipt: Option<AttentionReceipt>,
    /// Events with the same merge key, raised while an open item with that key is younger than
    /// [`MERGE_WINDOW_SECS`], become one item with all their evidence (A22).
    #[serde(default)]
    pub merge_key: Option<String>,
}

/// How long after an item is raised a related event still joins it.
pub const MERGE_WINDOW_SECS: i64 = 15 * 60;

/// A finding raised already deferred.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deferral {
    /// Unix seconds when the item returns as open.
    pub until: i64,
    pub reason: String,
}

/// Why an item was raised, deferred or held back, so the owner can open it and cancel (R11 A22).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttentionReceipt {
    /// The condition that matched, in words.
    #[serde(default)]
    pub condition: String,
    /// The evidence read before raising it (ids, never content).
    #[serde(default)]
    pub evidence_read: Vec<String>,
    /// What is still missing.
    #[serde(default)]
    pub missing: Vec<String>,
    /// Unix seconds when Prana looks again, if it will.
    #[serde(default)]
    pub look_again_at: Option<i64>,
    /// Why it was deferred, when it was.
    #[serde(default)]
    pub deferred_reason: Option<String>,
}

/// The three computed views of the one Inbox (R11 A22); no store behind them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxView {
    /// Needs the owner's decision: a human request, or an urgent item.
    Decide,
    /// Work has been prepared for the owner to review.
    Review,
    /// Only being watched.
    Watch,
}

/// The view an item belongs to.
pub fn view(item: &InboxItem) -> InboxView {
    if item.human.is_some() || item.urgent {
        InboxView::Decide
    } else if !item.proposed_actions.is_empty() {
        InboxView::Review
    } else {
        InboxView::Watch
    }
}

fn escape_key_part(part: &str, out: &mut String) {
    for ch in part.chars() {
        if ch == '\\' || ch == '|' || ch == ',' {
            out.push('\\');
        }
        out.push(ch);
    }
}

/// The dedupe key: the check id, then the fact ids sorted and de-duplicated, with `\`, `|` and
/// `,` escaped so two different (check, facts) pairs can never produce the same key.
pub fn dedupe_key(check_id: &str, fact_ids: &[String]) -> String {
    let sorted: BTreeSet<&str> = fact_ids.iter().map(String::as_str).collect();
    let mut key = String::new();
    escape_key_part(check_id, &mut key);
    key.push('|');
    for (i, fact) in sorted.iter().enumerate() {
        if i > 0 {
            key.push(',');
        }
        escape_key_part(fact, &mut key);
    }
    key
}

// ─── Raise, dismiss, snooze, expire (pure over the item list) ────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RaiseOutcome {
    /// A new open item was stored.
    Created { id: String },
    /// An open or snoozed item with this key exists; nothing was added.
    AlreadyOpen { id: String },
    /// An item with this key was dismissed, handled or expired; nothing was added. A dismissed
    /// key stays dismissed.
    Suppressed { id: String, state: InboxState },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Applied,
    /// The item is not in a state this change applies to, or the argument is not usable.
    NoChange,
    NotFound,
}

/// Raises an item. The same key never yields a second non-terminal item, and a key whose item
/// reached any terminal state is never raised again (so a re-run check cannot nag).
///
/// A candidate whose `expires_at` is already past is stored as an `Expired` record, so the key
/// is remembered, and reported as `Suppressed`.
pub fn raise(
    items: &mut Vec<InboxItem>,
    new: NewInboxItem,
    now: i64,
) -> Result<RaiseOutcome, String> {
    raise_with(items, new, RaiseOptions::default(), now)
}

/// [`raise`] with a deferral, an attention receipt and a merge key (R11 A17, A22). An event whose
/// merge key matches an open item raised within [`MERGE_WINDOW_SECS`] adds its evidence and facts
/// to that item and reports `AlreadyOpen`.
pub fn raise_with(
    items: &mut Vec<InboxItem>,
    new: NewInboxItem,
    options: RaiseOptions,
    now: i64,
) -> Result<RaiseOutcome, String> {
    if new.id.trim().is_empty() {
        return Err("inbox item id is empty".to_string());
    }
    if new.check_id.trim().is_empty() {
        return Err("inbox item check id is empty".to_string());
    }
    let key = dedupe_key(&new.check_id, &new.fact_ids);
    // An item that took in other findings keeps its own key, so a repeat of any finding it holds is
    // recognised by its facts.
    if let Some(existing) = items.iter().find(|i| {
        i.dedupe_key == key
            || (i.merge_key.is_some()
                && i.check_id == new.check_id
                && !new.fact_ids.is_empty()
                && new.fact_ids.iter().all(|fact| i.fact_ids.contains(fact)))
    }) {
        return Ok(if existing.state.is_terminal() {
            RaiseOutcome::Suppressed {
                id: existing.id.clone(),
                state: existing.state,
            }
        } else {
            RaiseOutcome::AlreadyOpen {
                id: existing.id.clone(),
            }
        });
    }
    let merge_into = options
        .merge_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .and_then(|merge_key| {
            items.iter().position(|i| {
                !i.state.is_terminal()
                    && i.merge_key.as_deref() == Some(merge_key)
                    && now.saturating_sub(i.created_at) <= MERGE_WINDOW_SECS
            })
        });
    if let Some(index) = merge_into {
        let existing = &mut items[index];
        for evidence in new.evidence_ids {
            if !existing.evidence_ids.contains(&evidence) {
                existing.evidence_ids.push(evidence);
            }
        }
        for fact in new.fact_ids {
            if !existing.fact_ids.contains(&fact) {
                existing.fact_ids.push(fact);
            }
        }
        existing.fact_ids.sort();
        return Ok(RaiseOutcome::AlreadyOpen {
            id: existing.id.clone(),
        });
    }
    if items.iter().any(|i| i.id == new.id) {
        return Err(format!("inbox item id '{}' is already in use", new.id));
    }
    let id = new.id.clone();
    let deferred = options.deferred.filter(|d| d.until > now);
    let mut receipt = options.receipt;
    if let Some(deferral) = &deferred {
        receipt
            .get_or_insert_with(AttentionReceipt::default)
            .deferred_reason = Some(deferral.reason.clone());
    }
    let facts: BTreeSet<String> = new.fact_ids.into_iter().collect();
    let expired = new.expires_at.is_some_and(|at| at <= now);
    items.push(InboxItem {
        id: new.id,
        finding: new.finding,
        rule: new.rule,
        check_id: new.check_id,
        fact_ids: facts.into_iter().collect(),
        evidence_ids: new.evidence_ids,
        proposed_actions: new.proposed_actions,
        confidence: new.confidence,
        missing_information: new.missing_information,
        state: if expired {
            InboxState::Expired
        } else if deferred.is_some() {
            InboxState::Snoozed
        } else {
            InboxState::Open
        },
        dedupe_key: key,
        urgent: new.urgent,
        created_at: now,
        snooze_until: deferred.as_ref().map(|d| d.until),
        expires_at: new.expires_at,
        resolved_at: if expired { Some(now) } else { None },
        changed_at: None,
        deliveries: Vec::new(),
        human: None,
        receipt,
        merge_key: options.merge_key,
    });
    Ok(if expired {
        RaiseOutcome::Suppressed {
            id,
            state: InboxState::Expired,
        }
    } else {
        RaiseOutcome::Created { id }
    })
}

fn resolve(items: &mut [InboxItem], id: &str, to: InboxState, now: i64) -> Transition {
    let Some(item) = items.iter_mut().find(|i| i.id == id) else {
        return Transition::NotFound;
    };
    if item.state.is_terminal() {
        return Transition::NoChange;
    }
    if let Some(human) = item.human.as_mut() {
        // A person's dismissal of a waiting human request is a denial; "handled" is reached only
        // when the request is satisfied, through the human ports.
        if to != InboxState::Dismissed || human.request.transition(RequestState::Denied).is_err() {
            return Transition::NoChange;
        }
    }
    item.state = to;
    item.snooze_until = None;
    item.resolved_at = Some(now);
    Transition::Applied
}

/// The owner dismissed the item on any device. It clears everywhere because routing reads
/// state, and the key stays dismissed.
pub fn dismiss(items: &mut [InboxItem], id: &str, now: i64) -> Transition {
    resolve(items, id, InboxState::Dismissed, now)
}

/// The owner acted on the item on any device.
pub fn mark_handled(items: &mut [InboxItem], id: &str, now: i64) -> Transition {
    resolve(items, id, InboxState::Handled, now)
}

/// The version a replicated item is compared by, in milliseconds.
pub fn synced_version(item: &InboxItem) -> i64 {
    [item.resolved_at, item.changed_at]
        .into_iter()
        .flatten()
        .fold(item.created_at, i64::max)
        .saturating_mul(1000)
}

/// Takes in items replicated from another device: a new one is added, a newer one moves this
/// copy's state. Delivery records stay per device.
pub fn merge_synced_items(items: &mut Vec<InboxItem>, incoming: Vec<InboxItem>) {
    for mut remote in incoming {
        remote.deliveries.clear();
        match items.iter_mut().find(|local| local.id == remote.id) {
            None => items.push(remote),
            Some(local) if synced_version(&remote) > synced_version(local) => {
                local.state = remote.state;
                local.resolved_at = remote.resolved_at;
                local.snooze_until = remote.snooze_until;
                local.changed_at = remote.changed_at;
            }
            Some(_) => {}
        }
    }
}

/// Snoozes an open or snoozed item until `until` (must be after `now`). Re-snoozing replaces
/// the time.
pub fn snooze(items: &mut [InboxItem], id: &str, until: i64, now: i64) -> Transition {
    let Some(item) = items.iter_mut().find(|i| i.id == id) else {
        return Transition::NotFound;
    };
    if item.state.is_terminal() || until <= now {
        return Transition::NoChange;
    }
    item.state = InboxState::Snoozed;
    item.snooze_until = Some(until);
    item.changed_at = Some(now);
    Transition::Applied
}

/// Records that an alert for `id` was actually sent to `device_id`. The host calls this after a
/// successful send, so a failed send is re-offered by the next routing pass.
pub fn record_delivery(items: &mut [InboxItem], id: &str, device_id: &str, now: i64) -> Transition {
    let Some(item) = items.iter_mut().find(|i| i.id == id) else {
        return Transition::NotFound;
    };
    if item.state != InboxState::Open {
        return Transition::NoChange;
    }
    if item.deliveries.iter().any(|d| d.device_id == device_id) {
        return Transition::NoChange;
    }
    item.deliveries.push(InboxDelivery {
        device_id: device_id.to_string(),
        at: now,
    });
    if let Some(human) = item.human.as_mut() {
        if human.request.state == RequestState::Pending {
            human.request.state = RequestState::Presented;
        }
    }
    Transition::Applied
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickReport {
    pub expired: Vec<String>,
    pub woken: Vec<String>,
    /// Items whose expiry passed while quiet hours held them, never delivered: they stay open so
    /// routing delivers them once after the hold, and they expire on the tick after that.
    pub expiry_deferred: Vec<String>,
}

/// True when `item` is open, was never delivered, and its expiry instant fell inside a quiet-hours
/// hold that applied to it. Such an item is owed one delivery before it may expire.
fn expiry_fell_in_hold(
    item: &InboxItem,
    settings: &RoutingSettings,
    release_at: &dyn Fn(i64) -> Option<i64>,
) -> bool {
    let Some(expiry) = item.expires_at else {
        return false;
    };
    item.state == InboxState::Open
        && item.deliveries.is_empty()
        && !(item.urgent && settings.urgent_bypasses_quiet_hours)
        && release_at(expiry).is_some_and(|release| release > expiry)
}

/// Moves time forward. Expiry is checked first, so an item whose expiry and snooze both passed
/// is expired, not woken. A woken item returns as `Open` with its delivery history cleared, so
/// it alerts again.
///
/// A held alert is never lost to expiry: an open item that was never delivered and whose expiry
/// instant fell inside a quiet-hours hold is not expired. It stays open, is listed in
/// `expiry_deferred`, is delivered once by routing after the hold ends, and expires on the first
/// tick after that delivery is recorded. A snoozed item is not held by quiet hours (the owner
/// hid it), so it expires normally.
///
/// `release_at(t)` is the release instant of the quiet-hours hold in force at `t`, or `None` when
/// quiet hours are not in force at `t` (see [`quiet_hours_release_at`]). It is asked about the
/// item's expiry instant, so changing the quiet-hours setting afterwards can change the answer.
pub fn tick(
    items: &mut [InboxItem],
    now: i64,
    settings: &RoutingSettings,
    release_at: &dyn Fn(i64) -> Option<i64>,
) -> TickReport {
    let mut report = TickReport::default();
    for item in items.iter_mut() {
        if item.state.is_terminal() {
            continue;
        }
        if item.expires_at.is_some_and(|at| at <= now) {
            if expiry_fell_in_hold(item, settings, release_at) {
                report.expiry_deferred.push(item.id.clone());
                continue;
            }
            item.state = InboxState::Expired;
            item.snooze_until = None;
            item.resolved_at = Some(now);
            if let Some(human) = item.human.as_mut() {
                if !human.request.state.is_terminal() {
                    human.request.state = RequestState::Expired;
                }
            }
            report.expired.push(item.id.clone());
            continue;
        }
        if item.state == InboxState::Snoozed && item.snooze_until.is_none_or(|at| at <= now) {
            item.state = InboxState::Open;
            item.snooze_until = None;
            item.changed_at = Some(now);
            item.deliveries.clear();
            report.woken.push(item.id.clone());
        }
    }
    report
}

// ─── Quiet hours in local civil time ─────────────────────────────────────────

fn hhmm_minutes(value: &str) -> Option<i64> {
    if !super::valid_hhmm(value) {
        return None;
    }
    let (h, m) = value.split_once(':')?;
    Some(h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?)
}

/// Seconds since local midnight at `unix` in the zone whose offset is `offset_secs`. An offset
/// `rightkit-time` rejects is treated as UTC rather than failing.
fn local_second_of_day(unix: i64, offset_secs: i32) -> i64 {
    let civil = rightkit_time::DateTime::from_unix(unix, offset_secs)
        .or_else(|| rightkit_time::DateTime::from_unix(unix, 0));
    match civil {
        Some(c) => c.hour as i64 * 3600 + c.minute as i64 * 60 + c.second as i64,
        None => unix.rem_euclid(86_400),
    }
}

/// Start and end, in seconds from local midnight, of a usable window: both times parse and
/// `start != end` (equal is empty).
fn window_bounds(w: &QuietHoursWindow) -> Option<(i64, i64)> {
    let (s, e) = (hhmm_minutes(&w.start)? * 60, hhmm_minutes(&w.end)? * 60);
    (s != e).then_some((s, e))
}

fn second_inside(start: i64, end: i64, sod: i64) -> bool {
    if start < end {
        start <= sod && sod < end
    } else {
        sod >= start || sod < end
    }
}

/// True when `unix` is inside any of `windows`, each read in its own zone (see
/// [`quiet_release_at`] for `offset_for`). Unlike [`quiet_release_at`] it does not care whether
/// the windows ever end, so windows that cover the whole day are all-day active here.
pub fn quiet_windows_contain(
    unix: i64,
    windows: &[QuietHoursWindow],
    offset_for: &dyn Fn(Option<&str>, i64) -> i32,
) -> bool {
    windows.iter().any(|w| {
        window_bounds(w).is_some_and(|(start, end)| {
            let sod = local_second_of_day(unix, offset_for(w.timezone.as_deref(), unix));
            second_inside(start, end, sod)
        })
    })
}

/// If `now` is inside quiet hours, the Unix second at which they end (the first instant outside
/// every window); `None` when quiet hours are not in force.
///
/// `windows` are `HH:MM` local-time windows; `start > end` crosses midnight and `start == end`
/// is empty (the same rules as the crate's existing quiet-hours predicate). Windows with an
/// unparsable time are ignored. Each window is read in its own zone: `offset_for(zone, unix)`
/// returns that zone's UTC offset in seconds, east positive, at that instant (`zone` is the
/// window's `timezone`, `None` when it names none), so the caller's zone database handles DST.
/// Windows that together cover the whole day hold nothing: a window that never ends would drop
/// alerts, not hold them.
pub fn quiet_release_at(
    now: i64,
    windows: &[QuietHoursWindow],
    offset_for: &dyn Fn(Option<&str>, i64) -> i32,
) -> Option<i64> {
    let parsed: Vec<(&QuietHoursWindow, i64, i64)> = windows
        .iter()
        .filter_map(|w| window_bounds(w).map(|(s, e)| (w, s, e)))
        .collect();
    if parsed.is_empty() {
        return None;
    }
    let mut t = now;
    for _ in 0..(parsed.len() * 2 + 2) {
        let mut next: Option<i64> = None;
        for &(w, start, end) in &parsed {
            let sod = local_second_of_day(t, offset_for(w.timezone.as_deref(), t));
            if second_inside(start, end, sod) {
                let candidate = t + (end - sod).rem_euclid(86_400);
                next = Some(next.map_or(candidate, |n| n.max(candidate)));
            }
        }
        match next {
            None => return if t == now { None } else { Some(t) },
            Some(n) => t = n,
        }
    }
    None
}

/// As [`quiet_release_at`], for the crate's stored quiet-hours settings (`enabled` honoured).
pub fn quiet_hours_release_at(
    settings: &QuietHoursResponse,
    now: i64,
    offset_for: &dyn Fn(Option<&str>, i64) -> i32,
) -> Option<i64> {
    if !settings.enabled {
        return None;
    }
    quiet_release_at(now, &settings.windows, offset_for)
}

// ─── Routing: "Alerts follow you" ────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DeviceKind {
    Computer,
    Phone,
}

/// What a desktop's presence reports. Anything but `Available` keeps the notch quiet.
/// `Locked` (a locked screen) is not in use, like the others: routing never counts it as a computer in use.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PresenceState {
    Available,
    InMeeting,
    Fullscreen,
    DoNotDisturb,
    Locked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DevicePresence {
    pub device_id: String,
    pub kind: DeviceKind,
    /// Unix seconds of the last real (human) input; `None` when never or unknown.
    #[serde(default)]
    pub last_input_at: Option<i64>,
    pub presence: PresenceState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoutingSettings {
    /// A computer counts as in use when its last real input is at most this many seconds old.
    /// Blueprint default 120 (2 minutes).
    pub recent_input_secs: i64,
    /// An item shown on a computer and still untouched this many seconds later also goes to the
    /// phone. Blueprint default 180 (3 minutes).
    pub escalate_to_phone_secs: i64,
    /// Quiet hours hold urgent items too unless this is true. The blueprint lists no exception,
    /// so the default is false.
    pub urgent_bypasses_quiet_hours: bool,
}

impl Default for RoutingSettings {
    fn default() -> Self {
        RoutingSettings {
            recent_input_secs: 120,
            escalate_to_phone_secs: 180,
            urgent_bypasses_quiet_hours: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteReason {
    /// Snoozed, dismissed, handled or expired: nothing to send, and it clears everywhere.
    NotOpen,
    /// Quiet hours; `hold_until` says when it is released.
    HeldQuietHours,
    /// Urgent: the computer in use (if any) and the phone together.
    Urgent,
    /// A computer is in use; it gets the item and the phone follows at `escalate_phone_at`.
    ComputerInUse,
    /// A computer got it and sat untouched past the escalation time; the phone gets it too.
    EscalatedToPhone,
    /// No computer is in use; the phone gets it.
    NoComputerInUse,
    /// Nothing reachable is listed. The item stays open and is routed again on the next pass.
    NoReachableDevice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDecision {
    pub reason: RouteReason,
    /// Devices that should be sent the alert now and have not been yet.
    pub deliver_now: Vec<String>,
    /// When the phone is due to be added if the item is still untouched; route again then.
    pub escalate_phone_at: Option<i64>,
    /// While held by quiet hours: when to route again.
    pub hold_until: Option<i64>,
}

impl RouteDecision {
    fn empty(reason: RouteReason) -> Self {
        RouteDecision {
            reason,
            deliver_now: Vec::new(),
            escalate_phone_at: None,
            hold_until: None,
        }
    }
}

/// Decides where `item` goes at `now`. Pure: the same inputs always give the same answer, so the
/// host can call it on every pass and on every device report.
///
/// `quiet_release_at` is the result of [`quiet_release_at`] for `now` (`Some(end)` while quiet
/// hours are in force).
///
/// Rules ("Alerts follow you"):
/// - Not open: nothing.
/// - Quiet hours: held (urgent too, unless the setting says otherwise); released by calling
///   again once `now` reaches `hold_until`.
/// - Urgent: the computer in use and the phone at once.
/// - A computer with real input within `recent_input_secs` and `Available` presence is in use;
///   the one with the newest input gets it. The phone is added once the item has sat on a
///   computer for `escalate_to_phone_secs` (measured from the first send to a computer).
/// - No computer in use: the phone.
///
/// Devices already sent this item are never listed again.
pub fn route_item(
    item: &InboxItem,
    devices: &[DevicePresence],
    settings: &RoutingSettings,
    quiet_release_at: Option<i64>,
    now: i64,
) -> RouteDecision {
    if item.state != InboxState::Open {
        return RouteDecision::empty(RouteReason::NotOpen);
    }
    if let Some(release) = quiet_release_at {
        if release > now && !(item.urgent && settings.urgent_bypasses_quiet_hours) {
            let mut held = RouteDecision::empty(RouteReason::HeldQuietHours);
            held.hold_until = Some(release);
            return held;
        }
    }

    let phones: Vec<&DevicePresence> = devices
        .iter()
        .filter(|d| d.kind == DeviceKind::Phone)
        .collect();
    // Newest input wins; ties go to the smaller device id, so the answer is deterministic.
    let computer_in_use = devices
        .iter()
        .filter(|d| d.kind == DeviceKind::Computer && d.presence == PresenceState::Available)
        .filter_map(|d| d.last_input_at.map(|at| (at, d)))
        .filter(|(at, _)| now.saturating_sub(*at) <= settings.recent_input_secs)
        .max_by(|(a_at, a), (b_at, b)| a_at.cmp(b_at).then_with(|| b.device_id.cmp(&a.device_id)))
        .map(|(_, d)| d);

    let mut wanted: Vec<&str> = Vec::new();
    let mut reason = RouteReason::NoComputerInUse;
    let mut escalate_phone_at = None;

    if item.urgent {
        reason = RouteReason::Urgent;
        if let Some(c) = computer_in_use {
            wanted.push(c.device_id.as_str());
        }
        wanted.extend(phones.iter().map(|p| p.device_id.as_str()));
    } else if let Some(c) = computer_in_use {
        reason = RouteReason::ComputerInUse;
        wanted.push(c.device_id.as_str());
        let shown_at = item
            .deliveries
            .iter()
            .filter(|d| !phones.iter().any(|p| p.device_id == d.device_id))
            .map(|d| d.at)
            .min()
            .unwrap_or(now);
        let due = shown_at.saturating_add(settings.escalate_to_phone_secs);
        if now >= due {
            reason = RouteReason::EscalatedToPhone;
            wanted.extend(phones.iter().map(|p| p.device_id.as_str()));
        } else {
            escalate_phone_at = Some(due);
        }
    } else {
        wanted.extend(phones.iter().map(|p| p.device_id.as_str()));
    }

    if wanted.is_empty() {
        return RouteDecision::empty(RouteReason::NoReachableDevice);
    }
    let deliver_now = wanted
        .into_iter()
        .filter(|id| !item.deliveries.iter().any(|d| d.device_id == *id))
        .map(str::to_string)
        .collect();
    RouteDecision {
        reason,
        deliver_now,
        escalate_phone_at,
        hold_until: None,
    }
}

// ─── Storage ─────────────────────────────────────────────────────────────────

/// The host's persistence. `update` is one atomic read-modify-write over the whole item list:
/// load, run `f`, save if `f` changed anything, return `f`'s result. Raising, dismissing and
/// routing each run inside one `update`, so two requests cannot lose each other's change.
pub trait InboxStore {
    fn update<R>(&self, f: impl FnOnce(&mut Vec<InboxItem>) -> R) -> Result<R, String>;
}

/// Items kept in memory; for hosts that persist elsewhere, and for embedding.
#[derive(Default)]
pub struct MemoryInboxStore {
    items: std::sync::Mutex<Vec<InboxItem>>,
}

impl InboxStore for MemoryInboxStore {
    fn update<R>(&self, f: impl FnOnce(&mut Vec<InboxItem>) -> R) -> Result<R, String> {
        let mut items = self.items.lock().unwrap_or_else(|e| e.into_inner());
        Ok(f(&mut items))
    }
}

/// Items kept in `<state-dir>/attention/inbox.json` under a workspace root, with the same
/// serialisation lock and atomic write as the rest of the crate. A file that exists and cannot be
/// read or parsed is an error and stays where it is: an empty Inbox in its place would count as
/// every item deleted once it is synced.
pub struct FileInboxStore {
    pub workspace_root: String,
}

impl FileInboxStore {
    pub fn new(workspace_root: impl Into<String>) -> Self {
        FileInboxStore {
            workspace_root: workspace_root.into(),
        }
    }

    fn path(&self) -> std::path::PathBuf {
        super::attention_dir(&self.workspace_root).join("inbox.json")
    }
}

impl InboxStore for FileInboxStore {
    fn update<R>(&self, f: impl FnOnce(&mut Vec<InboxItem>) -> R) -> Result<R, String> {
        let _guard = super::lock_attention_state();
        let path = self.path();
        let mut items: Vec<InboxItem> = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw)
                .map_err(|e| format!("the Inbox file '{}' is damaged: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                return Err(format!(
                    "the Inbox file '{}' could not be read: {e}",
                    path.display()
                ))
            }
        };
        let before = items.clone();
        let result = f(&mut items);
        if items != before {
            super::write_json(&path, &items)?;
        }
        Ok(result)
    }
}

// ─── The engine over a store ─────────────────────────────────────────────────

/// What one pass found: time-driven changes, and where each open item goes now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollReport {
    pub ticked: TickReport,
    /// One entry per open item, in store order. Entries with an empty `deliver_now` need no send.
    pub decisions: Vec<(String, RouteDecision)>,
}

pub struct Inbox<S: InboxStore> {
    store: S,
}

impl<S: InboxStore> Inbox<S> {
    pub fn new(store: S) -> Self {
        Inbox { store }
    }

    pub fn raise(&self, new: NewInboxItem, now: i64) -> Result<RaiseOutcome, String> {
        self.store.update(|items| raise(items, new, now))?
    }

    pub fn raise_with(
        &self,
        new: NewInboxItem,
        options: RaiseOptions,
        now: i64,
    ) -> Result<RaiseOutcome, String> {
        self.store
            .update(|items| raise_with(items, new, options, now))?
    }

    pub fn dismiss(&self, id: &str, now: i64) -> Result<Transition, String> {
        self.store.update(|items| dismiss(items, id, now))
    }

    pub fn mark_handled(&self, id: &str, now: i64) -> Result<Transition, String> {
        self.store.update(|items| mark_handled(items, id, now))
    }

    pub fn snooze(&self, id: &str, until: i64, now: i64) -> Result<Transition, String> {
        self.store.update(|items| snooze(items, id, until, now))
    }

    pub fn record_delivery(
        &self,
        id: &str,
        device_id: &str,
        now: i64,
    ) -> Result<Transition, String> {
        self.store
            .update(|items| record_delivery(items, id, device_id, now))
    }

    pub fn list(&self) -> Result<Vec<InboxItem>, String> {
        self.store.update(|items| items.clone())
    }

    /// One pass: expire and wake by time, then route every open item. `quiet` is the stored
    /// quiet-hours setting; `offset_for` is the zone offset function (see [`quiet_release_at`]).
    /// An item whose expiry fell inside a quiet-hours hold is delivered once after the hold and
    /// expires on a later pass (see [`tick`]). Nothing is marked sent: the host sends, then calls
    /// [`Inbox::record_delivery`], so a failed send is offered again.
    pub fn poll(
        &self,
        now: i64,
        devices: &[DevicePresence],
        settings: &RoutingSettings,
        quiet: &QuietHoursResponse,
        offset_for: &dyn Fn(Option<&str>, i64) -> i32,
    ) -> Result<PollReport, String> {
        let release_at = |t: i64| quiet_hours_release_at(quiet, t, offset_for);
        let release = release_at(now);
        self.store.update(|items| {
            let ticked = tick(items, now, settings, &release_at);
            let decisions = items
                .iter()
                .filter(|i| i.state == InboxState::Open)
                .map(|i| (i.id.clone(), route_item(i, devices, settings, release, now)))
                .collect();
            PollReport { ticked, decisions }
        })
    }
}

// ─── Host helpers: reads, list views and the alert pass ──────

/// The longest id (item, action, evidence, fact) an act or a reply accepts.
pub const MAX_ID_LEN: usize = 128;

/// An item older than this that was never alerted is not alerted now: a phone that registers late
/// must not get a flood of old items. A snoozed item that wakes is the exception (its delivery
/// history is cleared on purpose).
pub const ALERT_MAX_AGE_SECS: i64 = 24 * 3600;

/// The item's state as of `now`: a snoozed item whose time has passed is open, an unresolved item
/// past its expiry is expired. Read only; [`tick`] is what writes that change back.
pub fn state_at(item: &InboxItem, now: i64) -> InboxState {
    if item.state.is_terminal() {
        return item.state;
    }
    if item.expires_at.is_some_and(|at| at <= now) {
        return InboxState::Expired;
    }
    if item.state == InboxState::Snoozed && item.snooze_until.is_none_or(|at| at <= now) {
        return InboxState::Open;
    }
    item.state
}

/// The state's word as a reply carries it.
pub fn state_word(state: InboxState) -> &'static str {
    match state {
        InboxState::Open => "open",
        InboxState::Snoozed => "snoozed",
        InboxState::Dismissed => "dismissed",
        InboxState::Handled => "handled",
        InboxState::Expired => "expired",
    }
}

/// An id (item, action, evidence, fact) is a plain token: 1 to [`MAX_ID_LEN`] bytes of
/// `A-Z a-z 0-9 . _ : @ # = -`.
pub fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '@' | '#' | '=' | '-')
        })
}

/// One item as a list reply shows it (camelCase): no evidence ids, only their count.
pub fn summary(item: &InboxItem, now: i64) -> serde_json::Value {
    serde_json::json!({
        "id": item.id,
        "finding": item.finding,
        "rule": item.rule,
        "state": state_word(state_at(item, now)),
        "urgent": item.urgent,
        "confidence": item.confidence,
        "createdAt": item.created_at,
        "snoozeUntil": item.snooze_until,
        "expiresAt": item.expires_at,
        "evidenceCount": item.evidence_ids.len(),
        "actions": item.proposed_actions.iter().map(|a| serde_json::json!({
            "id": a.id,
            "label": a.label,
            "approval": a.approval,
            "done": a.done,
        })).collect::<Vec<_>>(),
    })
}

/// The states a list may ask for.
pub fn is_list_state(word: &str) -> bool {
    matches!(
        word,
        "active" | "all" | "open" | "snoozed" | "dismissed" | "handled" | "expired"
    )
}

/// The list view: keeps the items whose state as of `now` matches `which` (`active` is open and
/// snoozed, `all` is every one, otherwise one state's word), sorts urgent first then newest first
/// then by id, and cuts to `limit`. Returns the kept items and whether more were cut.
pub fn list_view(
    items: Vec<InboxItem>,
    which: &str,
    limit: usize,
    now: i64,
) -> (Vec<InboxItem>, bool) {
    list_page(&items, which, limit, now)
}

/// The page `list_view` returns, cloning only the items on it.
pub fn list_page(
    items: &[InboxItem],
    which: &str,
    limit: usize,
    now: i64,
) -> (Vec<InboxItem>, bool) {
    let mut page: Vec<&InboxItem> = items
        .iter()
        .filter(|item| {
            let state = state_at(item, now);
            match which {
                "all" => true,
                "active" => matches!(state, InboxState::Open | InboxState::Snoozed),
                other => state_word(state) == other,
            }
        })
        .collect();
    page.sort_by(|a, b| {
        b.urgent
            .cmp(&a.urgent)
            .then(b.created_at.cmp(&a.created_at))
            .then(a.id.cmp(&b.id))
    });
    let truncated = page.len() > limit;
    page.truncate(limit);
    (page.into_iter().cloned().collect(), truncated)
}

/// The item with `id`, if the store holds one.
pub fn find_item<S: InboxStore>(store: &S, id: &str) -> Result<Option<InboxItem>, String> {
    store.update(|items| items.iter().find(|i| i.id == id).cloned())
}

/// The longest item id an alert can name (`PhoneAlert`): 128 bytes.
const ALERT_ID_MAX: usize = 128;

/// An item id inside the set a phone alert can name, `A-Z a-z 0-9 . _ : -` and at most 128 bytes,
/// so no item is ever left without an alert for its id. An id already inside the set is returned
/// as it is. Any other is mapped: each character outside the set becomes `-`, the text is cut to
/// leave room, and the first 8 hex digits of the SHA-256 of the original are appended, so two
/// different raw ids cannot meet. The same raw id always maps to the same id.
pub fn alert_safe_id(raw: &str) -> String {
    let inside = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-');
    if !raw.is_empty() && raw.len() <= ALERT_ID_MAX && raw.chars().all(inside) {
        return raw.to_string();
    }
    let digest = rightkit_crypto::hex_encode(&rightkit_crypto::sha256(raw.as_bytes()));
    let mapped: String = raw
        .chars()
        .map(|c| if inside(c) { c } else { '-' })
        .take(ALERT_ID_MAX - 9)
        .collect();
    format!("{mapped}-{}", &digest[..8])
}

/// An alert one open item owes one phone.
pub struct OwedAlert {
    pub item_id: String,
    pub urgent: bool,
    pub device_id: String,
}

/// One pass of the phone-only poll: moves time forward ([`tick`]: snoozes end, expiries fall due,
/// an expiry inside a quiet-hours hold is deferred) and routes each open item with [`route_item`]
/// over `phones`, the owner's own paired phones that hold an alert token. No computer is taken as
/// in use, so the phone is the target; quiet hours hold an alert as the stored setting of
/// `workspace_root` says. Nothing is marked sent here: the sender calls
/// [`Inbox::record_delivery`] after a send, so a failed one is offered again on the next pass.
pub fn route_pass<S: InboxStore>(
    store: &S,
    workspace_root: &str,
    now: i64,
    phones: &[String],
) -> Result<Vec<OwedAlert>, String> {
    let settings = RoutingSettings::default();
    let release = |at: i64| {
        let seconds = u64::try_from(at).ok()?;
        super::quiet_hours_release_for_workspace(workspace_root, seconds)
            .and_then(|end| i64::try_from(end).ok())
    };
    let devices: Vec<DevicePresence> = phones
        .iter()
        .map(|id| DevicePresence {
            device_id: id.clone(),
            kind: DeviceKind::Phone,
            last_input_at: None,
            presence: PresenceState::Available,
        })
        .collect();
    store.update(|items| {
        let ticked = tick(items, now, &settings, &release);
        let release_now = release(now);
        let mut owed = Vec::new();
        for item in items.iter().filter(|i| i.state == InboxState::Open) {
            let fresh =
                item.created_at >= now - ALERT_MAX_AGE_SECS || ticked.woken.contains(&item.id);
            if !fresh {
                continue;
            }
            let decision = route_item(item, &devices, &settings, release_now, now);
            for device_id in decision.deliver_now {
                owed.push(OwedAlert {
                    item_id: item.id.clone(),
                    urgent: item.urgent,
                    device_id,
                });
            }
        }
        owed
    })
}

// ─── Routing to the devices in use (R5 C-04) ─────────────────────────────────

/// Whether the phone is pushed while some device is in use. With nothing in use the phone is always
/// pushed, whatever this says.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PhonePushPreference {
    /// The phone stays silent while any device is in use. The default.
    #[default]
    WhenNothingInUse,
    /// The phone is added once the item has sat untouched on the devices in use for
    /// `RoutingSettings::escalate_to_phone_secs` (the behaviour of [`route_item`]).
    AfterUntouched,
    /// The phone is pushed together with the devices in use.
    Always,
}

/// The devices in use at `now`: presence `Available` and real input within
/// `RoutingSettings::recent_input_secs`. Any kind counts (a phone in your hand is the device you are
/// interacting with), so there can be two or more. Ordered by device id.
pub fn devices_in_use<'a>(
    devices: &'a [DevicePresence],
    settings: &RoutingSettings,
    now: i64,
) -> Vec<&'a DevicePresence> {
    let mut in_use: Vec<&DevicePresence> = devices
        .iter()
        .filter(|d| d.presence == PresenceState::Available)
        .filter(|d| {
            d.last_input_at
                .is_some_and(|at| now.saturating_sub(at) <= settings.recent_input_secs)
        })
        .collect();
    in_use.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    in_use
}

/// Decides where `item` goes at `now` when routing takes the set of devices in use. As
/// [`route_item`] (not open: nothing; quiet hours hold; urgent goes to the devices in use and every
/// phone), except that:
/// - an alert shows on every device in use, not only the one with the newest input;
/// - the phone is pushed according to `phone_push` while any device is in use, and always when none is.
///
/// A device in use is reported with `RouteReason::ComputerInUse` whatever its kind (the reason set is
/// unchanged so existing hosts keep compiling). Pure; devices already sent the item are not listed.
pub fn route_item_for_devices_in_use(
    item: &InboxItem,
    devices: &[DevicePresence],
    settings: &RoutingSettings,
    phone_push: PhonePushPreference,
    quiet_release_at: Option<i64>,
    now: i64,
) -> RouteDecision {
    if item.state != InboxState::Open {
        return RouteDecision::empty(RouteReason::NotOpen);
    }
    if let Some(release) = quiet_release_at {
        if release > now && !(item.urgent && settings.urgent_bypasses_quiet_hours) {
            let mut held = RouteDecision::empty(RouteReason::HeldQuietHours);
            held.hold_until = Some(release);
            return held;
        }
    }

    let in_use = devices_in_use(devices, settings, now);
    let in_use_ids: Vec<&str> = in_use.iter().map(|d| d.device_id.as_str()).collect();
    let phones_not_in_use: Vec<&str> = devices
        .iter()
        .filter(|d| d.kind == DeviceKind::Phone)
        .map(|d| d.device_id.as_str())
        .filter(|id| !in_use_ids.contains(id))
        .collect();

    let mut wanted: Vec<&str> = in_use_ids.clone();
    let mut reason = RouteReason::NoComputerInUse;
    let mut escalate_phone_at = None;

    if item.urgent {
        reason = RouteReason::Urgent;
        wanted.extend(phones_not_in_use.iter().copied());
    } else if in_use_ids.is_empty() {
        wanted.extend(phones_not_in_use.iter().copied());
    } else {
        reason = RouteReason::ComputerInUse;
        match phone_push {
            PhonePushPreference::WhenNothingInUse => {}
            PhonePushPreference::Always => wanted.extend(phones_not_in_use.iter().copied()),
            PhonePushPreference::AfterUntouched => {
                let shown_at = item
                    .deliveries
                    .iter()
                    .filter(|d| in_use_ids.contains(&d.device_id.as_str()))
                    .map(|d| d.at)
                    .min()
                    .unwrap_or(now);
                let due = shown_at.saturating_add(settings.escalate_to_phone_secs);
                if now >= due {
                    reason = RouteReason::EscalatedToPhone;
                    wanted.extend(phones_not_in_use.iter().copied());
                } else {
                    escalate_phone_at = Some(due);
                }
            }
        }
    }

    if wanted.is_empty() {
        return RouteDecision::empty(RouteReason::NoReachableDevice);
    }
    let deliver_now = wanted
        .into_iter()
        .filter(|id| !item.deliveries.iter().any(|d| d.device_id == *id))
        .map(str::to_string)
        .collect();
    RouteDecision {
        reason,
        deliver_now,
        escalate_phone_at,
        hold_until: None,
    }
}

/// As [`route_pass`], over every device the host lists (computers and phones, with their presence and
/// last real input) and the phone-push preference, so an alert reaches each device in use.
pub fn route_pass_for_devices_in_use<S: InboxStore>(
    store: &S,
    workspace_root: &str,
    now: i64,
    devices: &[DevicePresence],
    settings: &RoutingSettings,
    phone_push: PhonePushPreference,
) -> Result<Vec<OwedAlert>, String> {
    let release = |at: i64| {
        let seconds = u64::try_from(at).ok()?;
        super::quiet_hours_release_for_workspace(workspace_root, seconds)
            .and_then(|end| i64::try_from(end).ok())
    };
    store.update(|items| {
        let ticked = tick(items, now, settings, &release);
        let release_now = release(now);
        let mut owed = Vec::new();
        for item in items.iter().filter(|i| i.state == InboxState::Open) {
            let fresh =
                item.created_at >= now - ALERT_MAX_AGE_SECS || ticked.woken.contains(&item.id);
            if !fresh {
                continue;
            }
            let decision = route_item_for_devices_in_use(
                item,
                devices,
                settings,
                phone_push,
                release_now,
                now,
            );
            for device_id in decision.deliver_now {
                owed.push(OwedAlert {
                    item_id: item.id.clone(),
                    urgent: item.urgent,
                    device_id,
                });
            }
        }
        owed
    })
}

impl<S: InboxStore> Inbox<S> {
    /// As [`Inbox::poll`], routing with [`route_item_for_devices_in_use`].
    pub fn poll_for_devices_in_use(
        &self,
        now: i64,
        devices: &[DevicePresence],
        settings: &RoutingSettings,
        phone_push: PhonePushPreference,
        quiet: &QuietHoursResponse,
        offset_for: &dyn Fn(Option<&str>, i64) -> i32,
    ) -> Result<PollReport, String> {
        let release_at = |t: i64| quiet_hours_release_at(quiet, t, offset_for);
        let release = release_at(now);
        self.store.update(|items| {
            let ticked = tick(items, now, settings, &release_at);
            let decisions = items
                .iter()
                .filter(|i| i.state == InboxState::Open)
                .map(|i| {
                    (
                        i.id.clone(),
                        route_item_for_devices_in_use(
                            i, devices, settings, phone_push, release, now,
                        ),
                    )
                })
                .collect();
            PollReport { ticked, decisions }
        })
    }
}

// ─── Human requests (R4 14 section 3; ATT-1) ─────────────────────────────────
//
// An inbox item may carry a `HumanRequest` (the record is frozen in `rightkit-agent-task-contract`).
// The request, its responses, its receipt, its opaque locators and its protected sessions live in the
// item's `HumanRecord`, so one `InboxStore::update` changes all of them atomically and no second
// workflow store exists. This section holds the eight ports of R4 14 section 3 as pure functions over
// the item list plus the `HumanRequestPorts` trait on `Inbox<S>`. It has no gateway, link renderer,
// form or vault: the host mints ids and supplies entropy, a trusted adapter commits verified receipts,
// and the four protected kinds stay refused until `HumanPolicy::protected_kinds_enabled` is set (after
// the vault passes). Times in this section are Unix milliseconds, as in the contract; the item's own
// times stay Unix seconds.

/// `rule` and `check_id` of an item that carries a human request.
pub const HUMAN_RULE: &str = "human-request";
const LOCATOR_PREFIX: &str = "hl_";
const SESSION_PREFIX: &str = "hs_";
const LOCATOR_DOMAIN: &str = "rightkit.human-locator.v1";
const SESSION_DOMAIN: &str = "rightkit.human-session.v1";

/// 256 bits of caller-supplied randomness for one locator or session token (the minimum is 128). The
/// host draws it from the operating system's random source; an all-zero value is refused.
pub type Entropy = [u8; 32];

/// One opaque locator, as stored: only its hash. Bound to one request revision, one tenant, one
/// intended person and one kind. It is a way to open the request, never a credential or approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocatorRecord {
    /// `sha256` hex of the domain-separated locator text.
    pub locator_hash: String,
    pub request_id: String,
    pub request_revision: u64,
    pub tenant: String,
    /// The principal the locator is for.
    pub principal: String,
    pub kind: RequestKind,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// One protected session (a single-use completion nonce): short-lived, single-purpose, audience-bound.
/// Only its hash is stored; redeeming it removes it, so a replay finds nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub session_hash: String,
    pub request_id: String,
    pub request_revision: u64,
    pub principal: String,
    /// What the session was issued to (a trusted view, a device); the submission must name the same.
    pub audience: String,
    pub kind: RequestKind,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Everything the inbox holds for one human request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanRecord {
    pub request: HumanRequest,
    #[serde(default)]
    pub responses: Vec<HumanResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<HumanReceipt>,
    /// Live locators only; a reissue, a revision, a cancel and an expiry remove the earlier ones.
    #[serde(default)]
    pub locators: Vec<LocatorRecord>,
    #[serde(default)]
    pub sessions: Vec<SessionRecord>,
    /// Redeliveries made at this revision, against `DeliveryPolicy::max_reminders`.
    #[serde(default)]
    pub redeliveries: u32,
    /// When a locator was last issued at this revision, for `reminder_interval_ms`.
    #[serde(default)]
    pub last_issued_at_ms: u64,
    /// When the host resumed the task on this request's end (an answer, a denial, an expiry or a
    /// cancel). Until then [`human_wakes`] offers it again, so a restart loses no wake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_resumed_at_ms: Option<u64>,
}

/// What the host decides for the whole inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanPolicy {
    /// Off until the vault passes: private input, credential setup, payment-method setup and browser
    /// takeover are refused while false.
    pub protected_kinds_enabled: bool,
    /// Components (as a receipt names them in `verifier`) that may commit a verified receipt.
    pub trusted_verifiers: Vec<String>,
    /// Life of a protected session, in milliseconds (never past the request's own expiry).
    pub session_ttl_ms: u64,
}

impl Default for HumanPolicy {
    fn default() -> Self {
        HumanPolicy {
            protected_kinds_enabled: false,
            trusted_verifiers: Vec::new(),
            session_ttl_ms: 600_000,
        }
    }
}

/// Why a human-request port refused. Locator and principal failures all read `Refused`, so a caller
/// learns nothing about which part of a guess was close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HumanError {
    /// The contract refused the request, response or receipt.
    Request(HumanRequestError),
    /// No human request has this id.
    NotFound,
    /// Wrong person, wrong or unknown locator, wrong tenant or kind: fails closed with no detail.
    Refused,
    /// The revision named is not the current one.
    StaleRevision,
    /// The request has ended or is not in a state that takes this.
    NotWaiting,
    /// The request expired (and is now recorded as expired).
    Expired,
    /// A sensitive request needs fresh step-up, or a protected one needs a protected session.
    StepUpRequired,
    /// The protected session is unknown, used, expired, for another person, audience or request.
    SessionInvalid,
    /// The idempotency key was used before with a different answer, or a different receipt arrived.
    Conflict,
    /// The receipt is not verified, or its verifier is not a trusted adapter.
    UntrustedVerifier,
    /// A receipt outcome this port does not commit (`provided` comes from `submit_response`).
    OutcomeNotAllowed,
    /// The entropy was all zero.
    Entropy,
    /// Redelivery is used up for this revision.
    RedeliveryLimit,
    /// A reminder was sent more recently than `reminder_interval_ms`.
    RedeliveryTooSoon,
    /// The store failed.
    Store(String),
}

impl std::fmt::Display for HumanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HumanError::Request(e) => write!(f, "{e}"),
            HumanError::NotFound => write!(f, "no such human request"),
            HumanError::Refused => write!(f, "refused"),
            HumanError::StaleRevision => write!(f, "the request has a newer revision"),
            HumanError::NotWaiting => write!(f, "the request is not waiting for this"),
            HumanError::Expired => write!(f, "the request has expired"),
            HumanError::StepUpRequired => write!(f, "step-up verification is required"),
            HumanError::SessionInvalid => write!(f, "the protected session is not valid"),
            HumanError::Conflict => write!(f, "conflicts with what was already recorded"),
            HumanError::UntrustedVerifier => write!(f, "the receipt is not from a trusted adapter"),
            HumanError::OutcomeNotAllowed => write!(f, "this port does not commit that outcome"),
            HumanError::Entropy => write!(f, "the entropy is all zero"),
            HumanError::RedeliveryLimit => write!(f, "redelivery limit reached"),
            HumanError::RedeliveryTooSoon => write!(f, "redelivered too recently"),
            HumanError::Store(e) => write!(f, "store: {e}"),
        }
    }
}

impl std::error::Error for HumanError {}

impl From<HumanRequestError> for HumanError {
    fn from(e: HumanRequestError) -> Self {
        HumanError::Request(e)
    }
}

/// The authenticated context a request is created in. Every id here comes from the gateway's
/// authenticated context, never from a model's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanRequestContext {
    pub tenant: String,
    pub subject: PersonScope,
    /// The principal that may answer.
    pub responder: String,
    pub agent_id: String,
    pub task_id: String,
    pub checkpoint_id: String,
    pub step_id: String,
    pub policy_epoch: u64,
}

/// What a model may propose, validated by the gateway against the registered operation schema: the
/// kind, the missing input, the purpose and a safe explanation; the gateway fills the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanRequestProposal {
    pub kind: RequestKind,
    pub purpose: String,
    pub schema: VersionedInputSchema,
    pub binding: ActionBinding,
    pub sensitivity: Sensitivity,
    pub delivery: DeliveryPolicy,
    pub expires_at_ms: u64,
}

/// A created request: the reference a task waits on. `locator` is the plaintext locator, shown once,
/// present only when the delivery policy names a channel beyond the inbox; it must not reach a model.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestRef {
    pub request_id: String,
    pub revision: u64,
    pub state: RequestState,
    /// False when a request with the same dedup key already existed and this is that one.
    pub created: bool,
    pub locator: Option<String>,
}

impl std::fmt::Debug for RequestRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestRef")
            .field("request_id", &self.request_id)
            .field("revision", &self.revision)
            .field("state", &self.state)
            .field("created", &self.created)
            .field("locator", &self.locator.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// One waiting request in the list: no values, no locator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRequest {
    pub request_id: String,
    pub revision: u64,
    pub kind: RequestKind,
    pub purpose: String,
    pub sensitivity: Sensitivity,
    pub state: RequestState,
    pub task_id: String,
    pub agent_id: String,
    pub expires_at_ms: u64,
}

/// What an authorised person sees to answer a request. Built from the stored request only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedView {
    pub request_id: String,
    pub revision: u64,
    pub kind: RequestKind,
    pub purpose: String,
    pub sensitivity: Sensitivity,
    pub state: RequestState,
    pub expires_at_ms: u64,
    pub fields: Vec<InputField>,
    /// Names already answered by a partial submission at this revision.
    pub answered: Vec<String>,
    /// True when answering needs step-up (anything above ordinary sensitivity).
    pub needs_step_up: bool,
}

/// A protected session handed to the trusted view, shown once.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionGrant {
    pub token: String,
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for SessionGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionGrant")
            .field("token", &"<redacted>")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// The inputs of `begin_protected_session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtectedSessionRequest<'a> {
    pub request_id: &'a str,
    pub revision: u64,
    /// The authenticated principal.
    pub principal: &'a str,
    /// What the session is for (the trusted view or device that will use it).
    pub audience: &'a str,
    /// Whether the host has verified fresh step-up for this principal and this request.
    pub step_up_verified: bool,
}

/// A protected session as the submission presents it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionPresentation<'a> {
    pub token: &'a str,
    pub audience: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitOutcome {
    /// A partial answer was recorded; the request stays where it was.
    Partial,
    /// The answer was recorded and the request waits for a trusted adapter's verified receipt.
    AwaitingVerification,
    /// The request is satisfied. `wakes_task` is the contract's `wakes_task` for the receipt.
    Satisfied { wakes_task: bool },
    /// The same idempotency key was submitted before with the same answer; nothing changed.
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitReport {
    pub outcome: SubmitOutcome,
    pub state: RequestState,
    pub result: ModelVisibleResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitReport {
    pub state: RequestState,
    pub wakes_task: bool,
    /// True when this exact receipt was committed before; nothing changed.
    pub duplicate: bool,
    pub result: ModelVisibleResult,
}

/// A redelivery: the fresh plaintext locator (shown once; `None` when the policy has only the inbox) and
/// how many redeliveries this revision has used.
#[derive(Clone, PartialEq, Eq)]
pub struct Redelivery {
    pub locator: Option<String>,
    pub count: u32,
}

impl std::fmt::Debug for Redelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Redelivery")
            .field("locator", &self.locator.as_ref().map(|_| "<redacted>"))
            .field("count", &self.count)
            .finish()
    }
}

fn secs_floor(ms: u64) -> i64 {
    i64::try_from(ms / 1000).unwrap_or(i64::MAX)
}

fn secs_ceil(ms: u64) -> i64 {
    i64::try_from(ms.div_ceil(1000)).unwrap_or(i64::MAX)
}

fn token_hash(domain: &str, token: &str) -> String {
    let mut bytes = Vec::with_capacity(domain.len() + 1 + token.len());
    bytes.extend_from_slice(domain.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(token.as_bytes());
    rightkit_crypto::hex_encode(&rightkit_crypto::sha256(&bytes))
}

fn mint_token(prefix: &str, entropy: &Entropy) -> Result<String, HumanError> {
    if entropy.iter().all(|b| *b == 0) {
        return Err(HumanError::Entropy);
    }
    Ok(format!("{prefix}{}", rightkit_crypto::hex_encode(entropy)))
}

fn wants_link(policy: &DeliveryPolicy) -> bool {
    policy.channels.iter().any(|c| *c != DeliveryChannel::Inbox)
}

/// Replaces every earlier locator with a fresh one when the delivery policy has a channel beyond the
/// inbox, and returns its plaintext. The earlier ones stop working either way.
fn issue_locator(
    rec: &mut HumanRecord,
    entropy: &Entropy,
    now_ms: u64,
) -> Result<Option<String>, HumanError> {
    rec.locators.clear();
    if !wants_link(&rec.request.delivery) {
        return Ok(None);
    }
    let token = mint_token(LOCATOR_PREFIX, entropy)?;
    rec.locators.push(LocatorRecord {
        locator_hash: token_hash(LOCATOR_DOMAIN, &token),
        request_id: rec.request.request_id.clone(),
        request_revision: rec.request.revision,
        tenant: rec.request.tenant.clone(),
        principal: rec.request.responder.clone(),
        kind: rec.request.kind,
        issued_at_ms: now_ms,
        expires_at_ms: rec.request.expires_at_ms,
    });
    rec.last_issued_at_ms = now_ms;
    Ok(Some(token))
}

fn locator_opens(rec: &HumanRecord, locator: &str, principal: &str, now_ms: u64) -> bool {
    let hash = token_hash(LOCATOR_DOMAIN, locator);
    let mut opens = false;
    for l in &rec.locators {
        let same = rightkit_crypto::ct_eq(l.locator_hash.as_bytes(), hash.as_bytes());
        let bound = l.request_id == rec.request.request_id
            && l.request_revision == rec.request.revision
            && l.tenant == rec.request.tenant
            && l.principal == principal
            && l.kind == rec.request.kind
            && now_ms < l.expires_at_ms;
        opens |= same & bound;
    }
    opens
}

fn latest_response(rec: &HumanRecord) -> Option<&HumanResponse> {
    rec.responses
        .iter()
        .rev()
        .find(|r| r.request_revision == rec.request.revision)
}

/// Marks the request expired once its time has passed and clears what could still open it.
fn expire_if_due(rec: &mut HumanRecord, now_ms: u64) -> bool {
    if rec.request.state.is_terminal() || !rec.request.is_expired(now_ms) {
        return false;
    }
    rec.request.state = RequestState::Expired;
    rec.locators.clear();
    rec.sessions.clear();
    true
}

/// Brings the item's own state in line with its request: satisfied is handled, denied, cancelled and
/// revoked are dismissed, expired is expired.
fn sync_item_state(item: &mut InboxItem, now_secs: i64) {
    let Some(human) = item.human.as_ref() else {
        return;
    };
    let to = match human.request.state {
        RequestState::Satisfied => InboxState::Handled,
        RequestState::Denied | RequestState::Cancelled | RequestState::Revoked => {
            InboxState::Dismissed
        }
        RequestState::Expired => InboxState::Expired,
        _ => return,
    };
    if !item.state.is_terminal() {
        item.state = to;
        item.snooze_until = None;
        item.resolved_at = Some(now_secs);
    }
}

fn find_human_item<'a>(
    items: &'a mut [InboxItem],
    request_id: &str,
) -> Result<&'a mut InboxItem, HumanError> {
    items
        .iter_mut()
        .find(|i| i.id == request_id && i.human.is_some())
        .ok_or(HumanError::NotFound)
}

/// Runs `f` on the record of request `request_id`, then syncs the item state, also when `f` refused
/// (a lazy expiry it recorded must reach the item).
fn with_human<R>(
    items: &mut [InboxItem],
    request_id: &str,
    now_ms: u64,
    f: impl FnOnce(&mut HumanRecord) -> Result<R, HumanError>,
) -> Result<R, HumanError> {
    let item = find_human_item(items, request_id)?;
    let result = match item.human.as_mut() {
        Some(rec) => f(rec),
        None => Err(HumanError::NotFound),
    };
    sync_item_state(item, secs_floor(now_ms));
    result
}

fn request_ref(rec: &HumanRecord, created: bool, locator: Option<String>) -> RequestRef {
    RequestRef {
        request_id: rec.request.request_id.clone(),
        revision: rec.request.revision,
        state: rec.request.state,
        created,
        locator,
    }
}

/// Port `request_human_input`: validates the proposal in its authenticated context, writes the request
/// as a waiting inbox item (dedup by task, step, kind and revision) and returns the reference the task
/// waits on. A request with the same dedup key returns the existing one with `created` false. Protected
/// kinds are refused while `policy.protected_kinds_enabled` is false.
pub fn raise_human_request(
    items: &mut Vec<InboxItem>,
    ctx: &HumanRequestContext,
    proposal: HumanRequestProposal,
    request_id: String,
    entropy: &Entropy,
    policy: &HumanPolicy,
    now_ms: u64,
) -> Result<RequestRef, HumanError> {
    let revision = 1;
    let key = request_dedup_key(&ctx.task_id, &ctx.step_id, proposal.kind, revision);
    if let Some(rec) = items
        .iter()
        .filter_map(|i| i.human.as_ref())
        .find(|h| h.request.dedup_key == key)
    {
        return Ok(request_ref(rec, false, None));
    }
    let mut request = HumanRequest {
        schema_version: HUMAN_REQUEST_SCHEMA_VERSION,
        request_id: request_id.clone(),
        revision,
        tenant: ctx.tenant.clone(),
        subject: ctx.subject.clone(),
        responder: ctx.responder.clone(),
        agent_id: ctx.agent_id.clone(),
        task_id: ctx.task_id.clone(),
        checkpoint_id: ctx.checkpoint_id.clone(),
        step_id: ctx.step_id.clone(),
        kind: proposal.kind,
        purpose: proposal.purpose,
        schema: proposal.schema,
        binding: proposal.binding,
        policy_epoch: ctx.policy_epoch,
        created_at_ms: now_ms,
        expires_at_ms: proposal.expires_at_ms,
        sensitivity: proposal.sensitivity,
        delivery: proposal.delivery,
        dedup_key: key.clone(),
        state: RequestState::Proposed,
    };
    request.check_create(policy.protected_kinds_enabled)?;
    request.transition(RequestState::Validated)?;
    request.transition(RequestState::Pending)?;
    // Refused before the item is stored, so a retry is not answered by a half-made request.
    if wants_link(&request.delivery) && entropy.iter().all(|b| *b == 0) {
        return Err(HumanError::Entropy);
    }
    let outcome = raise(
        items,
        NewInboxItem {
            id: request_id.clone(),
            finding: request.purpose.clone(),
            rule: HUMAN_RULE.to_string(),
            check_id: HUMAN_RULE.to_string(),
            fact_ids: vec![key],
            evidence_ids: Vec::new(),
            proposed_actions: Vec::new(),
            confidence: None,
            missing_information: Vec::new(),
            urgent: false,
            expires_at: Some(secs_ceil(request.expires_at_ms)),
        },
        secs_floor(now_ms),
    )
    .map_err(HumanError::Store)?;
    match outcome {
        RaiseOutcome::Created { .. } => {}
        RaiseOutcome::AlreadyOpen { id } | RaiseOutcome::Suppressed { id, .. } => {
            let existing = items
                .iter()
                .find(|i| i.id == id)
                .and_then(|i| i.human.as_ref())
                .ok_or(HumanError::Conflict)?;
            return Ok(request_ref(existing, false, None));
        }
    }
    let mut rec = HumanRecord {
        request,
        responses: Vec::new(),
        receipt: None,
        locators: Vec::new(),
        sessions: Vec::new(),
        redeliveries: 0,
        last_issued_at_ms: now_ms,
        task_resumed_at_ms: None,
    };
    let locator = issue_locator(&mut rec, entropy, now_ms)?;
    let reference = request_ref(&rec, true, locator);
    if let Some(item) = items.iter_mut().find(|i| i.id == request_id) {
        item.human = Some(rec);
    }
    Ok(reference)
}

/// Port `list_pending`: the requests `responder` may answer that are still waiting, soonest expiry
/// first. No values and no locators.
pub fn list_pending_human_requests(
    items: &[InboxItem],
    responder: &str,
    now_ms: u64,
) -> Vec<PendingRequest> {
    let mut pending: Vec<PendingRequest> = items
        .iter()
        .filter_map(|i| i.human.as_ref())
        .filter(|h| {
            h.request.responder == responder
                && h.request.state.is_waiting()
                && !h.request.is_expired(now_ms)
        })
        .map(|h| PendingRequest {
            request_id: h.request.request_id.clone(),
            revision: h.request.revision,
            kind: h.request.kind,
            purpose: h.request.purpose.clone(),
            sensitivity: h.request.sensitivity,
            state: h.request.state,
            task_id: h.request.task_id.clone(),
            agent_id: h.request.agent_id.clone(),
            expires_at_ms: h.request.expires_at_ms,
        })
        .collect();
    pending.sort_by(|a, b| {
        a.expires_at_ms
            .cmp(&b.expires_at_ms)
            .then(a.request_id.cmp(&b.request_id))
    });
    pending
}

/// Port `get_authorized_view`. Read only, so a GET, a HEAD, a preview or a prefetch of a link never
/// redeems or changes anything. `principal` is the authenticated principal; with a `locator` it must
/// open this request at this revision for this principal, tenant and kind. Any failure before the
/// principal matches reads `Refused`.
pub fn get_authorized_human_view(
    items: &[InboxItem],
    request_id: &str,
    principal: &str,
    locator: Option<&str>,
    now_ms: u64,
) -> Result<AuthorizedView, HumanError> {
    let rec = items
        .iter()
        .find(|i| i.id == request_id)
        .and_then(|i| i.human.as_ref())
        .ok_or(HumanError::Refused)?;
    if rec.request.responder != principal {
        return Err(HumanError::Refused);
    }
    if let Some(locator) = locator {
        if !locator_opens(rec, locator, principal, now_ms) {
            return Err(HumanError::Refused);
        }
    }
    if !rec.request.state.is_waiting() {
        return Err(HumanError::NotWaiting);
    }
    if rec.request.is_expired(now_ms) {
        return Err(HumanError::Expired);
    }
    let answered = rec
        .responses
        .iter()
        .filter(|r| r.request_revision == rec.request.revision)
        .flat_map(|r| r.fields.iter().map(|f| f.name.clone()))
        .collect();
    Ok(AuthorizedView {
        request_id: rec.request.request_id.clone(),
        revision: rec.request.revision,
        kind: rec.request.kind,
        purpose: rec.request.purpose.clone(),
        sensitivity: rec.request.sensitivity,
        state: rec.request.state,
        expires_at_ms: rec.request.expires_at_ms,
        fields: rec.request.schema.fields.clone(),
        answered,
        needs_step_up: rec.request.sensitivity != Sensitivity::Ordinary,
    })
}

/// Port `submit_response`. Matches by request id and revision only. The same idempotency key records
/// one response (a repeat with the same answer is a `Duplicate`, with another a `Conflict`). A late
/// answer after cancel, expiry or revocation is refused and resumes nothing. A protected request needs
/// a protected session, redeemed atomically with the final answer (a partial answer does not spend
/// it). A partial answer leaves the request where it was. A final answer to a kind or effect that needs
/// independent verification, and any file given for an artifact input, leaves the request `validating`
/// (held apart, nothing visible to the model) until a trusted adapter commits a verified receipt; any
/// other final answer satisfies it with a `provided` receipt.
pub fn submit_human_response(
    items: &mut [InboxItem],
    request_id: &str,
    revision: u64,
    response: HumanResponse,
    session: Option<SessionPresentation<'_>>,
    policy: &HumanPolicy,
    now_ms: u64,
) -> Result<SubmitReport, HumanError> {
    with_human(items, request_id, now_ms, |rec| {
        if response.request_id != request_id || response.request_revision != revision {
            return Err(HumanError::Request(HumanRequestError::WrongRequest));
        }
        if rec.request.revision != revision {
            return Err(HumanError::StaleRevision);
        }
        if response.responder != rec.request.responder || response.scope != rec.request.subject {
            return Err(HumanError::Refused);
        }
        if let Some(prev) = rec.responses.iter().find(|r| {
            r.request_revision == revision && r.idempotency_key == response.idempotency_key
        }) {
            if *prev != response {
                return Err(HumanError::Conflict);
            }
            return Ok(SubmitReport {
                outcome: SubmitOutcome::Duplicate,
                state: rec.request.state,
                result: rec.request.model_view(Some(prev), rec.receipt.as_ref()),
            });
        }
        if rec.request.state.is_terminal() {
            return Err(HumanError::NotWaiting);
        }
        if expire_if_due(rec, now_ms) {
            return Err(HumanError::Expired);
        }
        if rec.request.kind.is_protected() && !policy.protected_kinds_enabled {
            return Err(HumanError::Request(HumanRequestError::ProtectedKindOff));
        }
        rec.request.check_response(&response, now_ms)?;
        if !response.partial
            && !is_legal_request_transition(rec.request.state, RequestState::ResponseReceived)
        {
            return Err(HumanError::Request(HumanRequestError::Transition {
                from: rec.request.state,
                to: RequestState::ResponseReceived,
            }));
        }
        let mut redeem = None;
        if rec.request.sensitivity == Sensitivity::Protected {
            let Some(presented) = session else {
                return Err(HumanError::StepUpRequired);
            };
            let hash = token_hash(SESSION_DOMAIN, presented.token);
            let mut found = None;
            for (index, s) in rec.sessions.iter().enumerate() {
                let same = rightkit_crypto::ct_eq(s.session_hash.as_bytes(), hash.as_bytes());
                let bound = s.request_id == rec.request.request_id
                    && s.request_revision == rec.request.revision
                    && s.principal == response.responder
                    && s.audience == presented.audience
                    && s.kind == rec.request.kind
                    && now_ms < s.expires_at_ms;
                if same & bound {
                    found = Some(index);
                }
            }
            redeem = Some(found.ok_or(HumanError::SessionInvalid)?);
        }
        rec.responses.push(response.clone());
        if response.partial {
            return Ok(SubmitReport {
                outcome: SubmitOutcome::Partial,
                state: rec.request.state,
                result: rec.request.model_view(None, None),
            });
        }
        if let Some(index) = redeem {
            rec.sessions.remove(index);
        }
        rec.request.transition(RequestState::ResponseReceived)?;
        rec.request.transition(RequestState::Validating)?;
        if rec.request.kind.needs_verification()
            || rec.request.kind == RequestKind::ArtifactInput
            || rec.request.binding.effect_ref.is_some()
        {
            return Ok(SubmitReport {
                outcome: SubmitOutcome::AwaitingVerification,
                state: rec.request.state,
                result: rec.request.model_view(Some(&response), None),
            });
        }
        let receipt = HumanReceipt {
            schema_version: HUMAN_RECEIPT_SCHEMA_VERSION,
            receipt_id: format!(
                "hrc_{}",
                token_hash(
                    "rightkit.human-receipt.v1",
                    &format!("{}\0{}\0{}", request_id, revision, response.idempotency_key)
                )
            ),
            request_id: request_id.to_string(),
            request_revision: revision,
            scope: rec.request.subject.clone(),
            outcome: ReceiptOutcome::Provided,
            verified: false,
            verifier: None,
            approval_ref: None,
            handle: None,
            masked_label: None,
            granted_scope: Vec::new(),
            evidence_ref: None,
            committed_at_ms: now_ms,
        };
        rec.request.check_receipt(&receipt)?;
        rec.request.transition(RequestState::Satisfied)?;
        let wakes_task = rec.request.wakes_task(&receipt);
        let result = rec.request.model_view(Some(&response), Some(&receipt));
        rec.receipt = Some(receipt);
        rec.locators.clear();
        rec.sessions.clear();
        Ok(SubmitReport {
            outcome: SubmitOutcome::Satisfied { wakes_task },
            state: RequestState::Satisfied,
            result,
        })
    })
}

/// Port `begin_protected_session`: issues a short-lived, single-purpose, audience-bound token for the
/// trusted view, replacing any earlier one. The host has verified `step_up_verified`; a request above
/// ordinary sensitivity is refused without it. The token is stored only as a hash.
pub fn begin_protected_human_session(
    items: &mut [InboxItem],
    start: ProtectedSessionRequest<'_>,
    entropy: &Entropy,
    policy: &HumanPolicy,
    now_ms: u64,
) -> Result<SessionGrant, HumanError> {
    with_human(items, start.request_id, now_ms, |rec| {
        if rec.request.revision != start.revision {
            return Err(HumanError::StaleRevision);
        }
        if rec.request.responder != start.principal {
            return Err(HumanError::Refused);
        }
        if rec.request.state.is_terminal() {
            return Err(HumanError::NotWaiting);
        }
        if expire_if_due(rec, now_ms) {
            return Err(HumanError::Expired);
        }
        if !rec.request.state.is_waiting() {
            return Err(HumanError::NotWaiting);
        }
        if rec.request.kind.is_protected() && !policy.protected_kinds_enabled {
            return Err(HumanError::Request(HumanRequestError::ProtectedKindOff));
        }
        if rec.request.sensitivity != Sensitivity::Ordinary && !start.step_up_verified {
            return Err(HumanError::StepUpRequired);
        }
        rightkit_agent_task_contract::check_id("audience", start.audience)
            .map_err(HumanRequestError::from)?;
        let token = mint_token(SESSION_PREFIX, entropy)?;
        let expires_at_ms = now_ms
            .saturating_add(policy.session_ttl_ms)
            .min(rec.request.expires_at_ms);
        rec.sessions.clear();
        rec.sessions.push(SessionRecord {
            session_hash: token_hash(SESSION_DOMAIN, &token),
            request_id: rec.request.request_id.clone(),
            request_revision: rec.request.revision,
            principal: start.principal.to_string(),
            audience: start.audience.to_string(),
            kind: rec.request.kind,
            issued_at_ms: now_ms,
            expires_at_ms,
        });
        if matches!(
            rec.request.state,
            RequestState::Pending | RequestState::Presented
        ) {
            rec.request.transition(RequestState::InProgress)?;
        }
        Ok(SessionGrant {
            token,
            expires_at_ms,
        })
    })
}

/// Port `commit_verified_receipt`: only a receipt that names a verifier in `policy.trusted_verifiers`
/// is committed. `verified` satisfies the request (and wakes the task when the contract's
/// `wakes_task` says so), `denied` and `needs_review` end or hold it. A person's answer is never
/// committed here: it comes through [`submit_human_response`]. The same receipt twice is a duplicate.
pub fn commit_verified_human_receipt(
    items: &mut [InboxItem],
    receipt: HumanReceipt,
    policy: &HumanPolicy,
    now_ms: u64,
) -> Result<CommitReport, HumanError> {
    let request_id = receipt.request_id.clone();
    with_human(items, &request_id, now_ms, |rec| {
        if let Some(prev) = &rec.receipt {
            if prev.receipt_id != receipt.receipt_id {
                return Err(HumanError::NotWaiting);
            }
            if *prev != receipt {
                return Err(HumanError::Conflict);
            }
            return Ok(CommitReport {
                state: rec.request.state,
                wakes_task: rec.request.wakes_task(prev),
                duplicate: true,
                result: rec.request.model_view(latest_response(rec), Some(prev)),
            });
        }
        if rec.request.state.is_terminal() {
            return Err(HumanError::NotWaiting);
        }
        if expire_if_due(rec, now_ms) {
            return Err(HumanError::Expired);
        }
        if rec.request.kind.is_protected() && !policy.protected_kinds_enabled {
            return Err(HumanError::Request(HumanRequestError::ProtectedKindOff));
        }
        if !matches!(
            receipt.outcome,
            ReceiptOutcome::Verified | ReceiptOutcome::Denied | ReceiptOutcome::NeedsReview
        ) {
            return Err(HumanError::OutcomeNotAllowed);
        }
        rec.request.check_receipt(&receipt)?;
        if receipt.scope != rec.request.subject {
            return Err(HumanError::Refused);
        }
        let trusted = receipt.verified
            && receipt
                .verifier
                .as_ref()
                .is_some_and(|v| policy.trusted_verifiers.iter().any(|t| t == v));
        if !trusted {
            return Err(HumanError::UntrustedVerifier);
        }
        match receipt.outcome {
            ReceiptOutcome::Verified => {
                match rec.request.state {
                    RequestState::Pending | RequestState::Presented | RequestState::InProgress => {
                        rec.request.transition(RequestState::ResponseReceived)?;
                        rec.request.transition(RequestState::Validating)?;
                    }
                    RequestState::ResponseReceived => {
                        rec.request.transition(RequestState::Validating)?;
                    }
                    _ => {}
                }
                rec.request.transition(RequestState::Satisfied)?;
            }
            ReceiptOutcome::Denied => rec.request.transition(RequestState::Denied)?,
            _ => {
                if rec.request.state != RequestState::NeedsReview {
                    rec.request.transition(RequestState::NeedsReview)?;
                }
            }
        }
        let wakes_task = rec.request.wakes_task(&receipt);
        let result = rec.request.model_view(latest_response(rec), Some(&receipt));
        let state = rec.request.state;
        rec.receipt = Some(receipt);
        if state.is_terminal() {
            rec.locators.clear();
            rec.sessions.clear();
        }
        Ok(CommitReport {
            state,
            wakes_task,
            duplicate: false,
            result,
        })
    })
}

/// Port `cancel/revoke`. `by` is the responder or the asking agent. Cancelling an ended request is a
/// no-change; a later answer to a cancelled or revoked request resumes nothing. Every locator and
/// session is dropped.
pub fn cancel_human_request(
    items: &mut [InboxItem],
    request_id: &str,
    by: &str,
    revoke: bool,
    now_ms: u64,
) -> Result<Transition, HumanError> {
    with_human(items, request_id, now_ms, |rec| {
        if by != rec.request.responder && by != rec.request.agent_id {
            return Err(HumanError::Refused);
        }
        if rec.request.state.is_terminal() {
            return Ok(Transition::NoChange);
        }
        let to = if revoke {
            RequestState::Revoked
        } else {
            RequestState::Cancelled
        };
        rec.request.transition(to)?;
        rec.locators.clear();
        rec.sessions.clear();
        Ok(Transition::Applied)
    })
}

fn redeliver_inner(
    item: &mut InboxItem,
    entropy: &Entropy,
    now_ms: u64,
) -> Result<Redelivery, HumanError> {
    let Some(rec) = item.human.as_mut() else {
        return Err(HumanError::NotFound);
    };
    if rec.request.state.is_terminal() {
        return Err(HumanError::NotWaiting);
    }
    if expire_if_due(rec, now_ms) {
        return Err(HumanError::Expired);
    }
    if !rec.request.state.is_waiting() {
        return Err(HumanError::NotWaiting);
    }
    if rec.redeliveries >= rec.request.delivery.max_reminders {
        return Err(HumanError::RedeliveryLimit);
    }
    if let Some(interval) = rec.request.delivery.reminder_interval_ms {
        if now_ms < rec.last_issued_at_ms.saturating_add(interval) {
            return Err(HumanError::RedeliveryTooSoon);
        }
    }
    let locator = issue_locator(rec, entropy, now_ms)?;
    rec.last_issued_at_ms = now_ms;
    rec.redeliveries += 1;
    let count = rec.redeliveries;
    item.deliveries.clear();
    Ok(Redelivery { locator, count })
}

/// Port `redeliver`: a fresh locator that replaces every earlier one, and the item's delivery history
/// cleared so routing offers the alert to the devices again. Bounded by `DeliveryPolicy::max_reminders`
/// per revision and spaced by `reminder_interval_ms`; the underlying request is untouched.
pub fn redeliver_human_request(
    items: &mut [InboxItem],
    request_id: &str,
    entropy: &Entropy,
    now_ms: u64,
) -> Result<Redelivery, HumanError> {
    let item = find_human_item(items, request_id)?;
    let result = redeliver_inner(item, entropy, now_ms);
    sync_item_state(item, secs_floor(now_ms));
    result
}

fn revise_inner(
    item: &mut InboxItem,
    expires_at_ms: u64,
    entropy: &Entropy,
    policy: &HumanPolicy,
    now_ms: u64,
) -> Result<RequestRef, HumanError> {
    let Some(rec) = item.human.as_mut() else {
        return Err(HumanError::NotFound);
    };
    if rec.request.state.is_terminal() {
        return Err(HumanError::NotWaiting);
    }
    if expire_if_due(rec, now_ms) {
        return Err(HumanError::Expired);
    }
    let mut next = rec.request.revised(now_ms, expires_at_ms);
    next.check_create(policy.protected_kinds_enabled)?;
    next.transition(RequestState::Validated)?;
    next.transition(RequestState::Pending)?;
    // Refused before anything changes: a locator that cannot be minted must not leave a new revision.
    if wants_link(&next.delivery) && entropy.iter().all(|b| *b == 0) {
        return Err(HumanError::Entropy);
    }
    let key = next.dedup_key.clone();
    rec.request = next;
    // The proof answered the earlier revision.
    rec.receipt = None;
    rec.redeliveries = 0;
    rec.sessions.clear();
    let locator = issue_locator(rec, entropy, now_ms)?;
    let reference = request_ref(rec, false, locator);
    item.dedupe_key = dedupe_key(HUMAN_RULE, std::slice::from_ref(&key));
    item.fact_ids = vec![key];
    item.expires_at = Some(secs_ceil(expires_at_ms));
    item.state = InboxState::Open;
    item.snooze_until = None;
    item.changed_at = Some(secs_floor(now_ms));
    item.deliveries.clear();
    Ok(reference)
}

/// A new revision of a waiting request after the situation changed (a recipient, amount, scope or
/// provider state). The earlier revision's locators, sessions and approvals are void, the dedup key
/// changes and the item is delivered again. An ended request is not reopened: recover it with a new
/// request.
pub fn revise_human_request(
    items: &mut [InboxItem],
    request_id: &str,
    expires_at_ms: u64,
    entropy: &Entropy,
    policy: &HumanPolicy,
    now_ms: u64,
) -> Result<RequestRef, HumanError> {
    let item = find_human_item(items, request_id)?;
    let result = revise_inner(item, expires_at_ms, entropy, policy, now_ms);
    sync_item_state(item, secs_floor(now_ms));
    result
}

/// One ended request whose task has not been resumed yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanWake {
    pub request_id: String,
    pub revision: u64,
    pub task_id: String,
    pub agent_id: String,
    pub step_id: String,
    pub state: RequestState,
    /// True only when the contract lets the task continue on the receipt: a satisfied request with
    /// a receipt that counts. A denial, an expiry and a cancel end the wait without continuing.
    pub wakes_task: bool,
    pub result: ModelVisibleResult,
}

/// Whether task `task_id` has a request still waiting at `now_ms`: its wait costs no model call, so a
/// host schedules none for it.
pub fn task_waits_on_human(items: &[InboxItem], task_id: &str, now_ms: u64) -> bool {
    items.iter().filter_map(|i| i.human.as_ref()).any(|h| {
        h.request.task_id == task_id
            && h.request.state.is_waiting()
            && !h.request.is_expired(now_ms)
    })
}

/// The requests that ended and whose task is not resumed yet, oldest first. A request past its
/// expiry is expired here too, so a wait that nobody answered also ends. Reads only the stored
/// record, so after an engine restart the same answer comes back until
/// [`acknowledge_human_wake`] records the resume.
pub fn human_wakes(items: &mut [InboxItem], now_ms: u64) -> Vec<HumanWake> {
    let mut wakes: Vec<(u64, HumanWake)> = Vec::new();
    for item in items.iter_mut() {
        let Some(rec) = item.human.as_mut() else {
            continue;
        };
        expire_if_due(rec, now_ms);
        sync_item_state(item, secs_floor(now_ms));
        let Some(rec) = item.human.as_ref() else {
            continue;
        };
        if !rec.request.state.is_terminal() || rec.task_resumed_at_ms.is_some() {
            continue;
        }
        let wakes_task = rec
            .receipt
            .as_ref()
            .is_some_and(|receipt| rec.request.wakes_task(receipt));
        wakes.push((
            rec.request.created_at_ms,
            HumanWake {
                request_id: rec.request.request_id.clone(),
                revision: rec.request.revision,
                task_id: rec.request.task_id.clone(),
                agent_id: rec.request.agent_id.clone(),
                step_id: rec.request.step_id.clone(),
                state: rec.request.state,
                wakes_task,
                result: rec
                    .request
                    .model_view(latest_response(rec), rec.receipt.as_ref()),
            },
        ));
    }
    wakes.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.request_id.cmp(&b.1.request_id)));
    wakes.into_iter().map(|(_, wake)| wake).collect()
}

/// Records that the task was resumed on request `request_id`. Only an ended request can be
/// acknowledged; a second call changes nothing.
pub fn acknowledge_human_wake(
    items: &mut [InboxItem],
    request_id: &str,
    now_ms: u64,
) -> Result<Transition, HumanError> {
    with_human(items, request_id, now_ms, |rec| {
        if !rec.request.state.is_terminal() {
            return Err(HumanError::NotWaiting);
        }
        if rec.task_resumed_at_ms.is_some() {
            return Ok(Transition::NoChange);
        }
        rec.task_resumed_at_ms = Some(now_ms);
        Ok(Transition::Applied)
    })
}

impl<S: InboxStore> Inbox<S> {
    /// [`task_waits_on_human`] over the stored items.
    pub fn task_waits_on_human(&self, task_id: &str, now_ms: u64) -> Result<bool, HumanError> {
        self.store
            .update(|items| task_waits_on_human(items, task_id, now_ms))
            .map_err(HumanError::Store)
    }

    /// [`human_wakes`] over the stored items; an expiry it finds is stored.
    pub fn human_wakes(&self, now_ms: u64) -> Result<Vec<HumanWake>, HumanError> {
        self.store
            .update(|items| human_wakes(items, now_ms))
            .map_err(HumanError::Store)
    }

    /// [`acknowledge_human_wake`] over the stored items.
    pub fn acknowledge_human_wake(
        &self,
        request_id: &str,
        now_ms: u64,
    ) -> Result<Transition, HumanError> {
        self.store
            .update(|items| acknowledge_human_wake(items, request_id, now_ms))
            .map_err(HumanError::Store)?
    }
}

/// The eight ports of R4 `14` section 3 over an [`Inbox`]. Each runs inside one `InboxStore::update`.
pub trait HumanRequestPorts {
    fn request_human_input(
        &self,
        ctx: &HumanRequestContext,
        proposal: HumanRequestProposal,
        request_id: String,
        entropy: &Entropy,
        policy: &HumanPolicy,
        now_ms: u64,
    ) -> Result<RequestRef, HumanError>;

    fn list_pending(&self, responder: &str, now_ms: u64)
        -> Result<Vec<PendingRequest>, HumanError>;

    fn get_authorized_view(
        &self,
        request_id: &str,
        principal: &str,
        locator: Option<&str>,
        now_ms: u64,
    ) -> Result<AuthorizedView, HumanError>;

    fn submit_response(
        &self,
        request_id: &str,
        revision: u64,
        response: HumanResponse,
        session: Option<SessionPresentation<'_>>,
        policy: &HumanPolicy,
        now_ms: u64,
    ) -> Result<SubmitReport, HumanError>;

    fn begin_protected_session(
        &self,
        start: ProtectedSessionRequest<'_>,
        entropy: &Entropy,
        policy: &HumanPolicy,
        now_ms: u64,
    ) -> Result<SessionGrant, HumanError>;

    fn commit_verified_receipt(
        &self,
        receipt: HumanReceipt,
        policy: &HumanPolicy,
        now_ms: u64,
    ) -> Result<CommitReport, HumanError>;

    fn cancel(
        &self,
        request_id: &str,
        by: &str,
        revoke: bool,
        now_ms: u64,
    ) -> Result<Transition, HumanError>;

    fn redeliver(
        &self,
        request_id: &str,
        entropy: &Entropy,
        now_ms: u64,
    ) -> Result<Redelivery, HumanError>;
}

impl<S: InboxStore> HumanRequestPorts for Inbox<S> {
    fn request_human_input(
        &self,
        ctx: &HumanRequestContext,
        proposal: HumanRequestProposal,
        request_id: String,
        entropy: &Entropy,
        policy: &HumanPolicy,
        now_ms: u64,
    ) -> Result<RequestRef, HumanError> {
        self.store
            .update(|items| {
                raise_human_request(items, ctx, proposal, request_id, entropy, policy, now_ms)
            })
            .map_err(HumanError::Store)?
    }

    fn list_pending(
        &self,
        responder: &str,
        now_ms: u64,
    ) -> Result<Vec<PendingRequest>, HumanError> {
        self.store
            .update(|items| list_pending_human_requests(items, responder, now_ms))
            .map_err(HumanError::Store)
    }

    fn get_authorized_view(
        &self,
        request_id: &str,
        principal: &str,
        locator: Option<&str>,
        now_ms: u64,
    ) -> Result<AuthorizedView, HumanError> {
        self.store
            .update(|items| {
                get_authorized_human_view(items, request_id, principal, locator, now_ms)
            })
            .map_err(HumanError::Store)?
    }

    fn submit_response(
        &self,
        request_id: &str,
        revision: u64,
        response: HumanResponse,
        session: Option<SessionPresentation<'_>>,
        policy: &HumanPolicy,
        now_ms: u64,
    ) -> Result<SubmitReport, HumanError> {
        self.store
            .update(|items| {
                submit_human_response(
                    items, request_id, revision, response, session, policy, now_ms,
                )
            })
            .map_err(HumanError::Store)?
    }

    fn begin_protected_session(
        &self,
        start: ProtectedSessionRequest<'_>,
        entropy: &Entropy,
        policy: &HumanPolicy,
        now_ms: u64,
    ) -> Result<SessionGrant, HumanError> {
        self.store
            .update(|items| begin_protected_human_session(items, start, entropy, policy, now_ms))
            .map_err(HumanError::Store)?
    }

    fn commit_verified_receipt(
        &self,
        receipt: HumanReceipt,
        policy: &HumanPolicy,
        now_ms: u64,
    ) -> Result<CommitReport, HumanError> {
        self.store
            .update(|items| commit_verified_human_receipt(items, receipt, policy, now_ms))
            .map_err(HumanError::Store)?
    }

    fn cancel(
        &self,
        request_id: &str,
        by: &str,
        revoke: bool,
        now_ms: u64,
    ) -> Result<Transition, HumanError> {
        self.store
            .update(|items| cancel_human_request(items, request_id, by, revoke, now_ms))
            .map_err(HumanError::Store)?
    }

    fn redeliver(
        &self,
        request_id: &str,
        entropy: &Entropy,
        now_ms: u64,
    ) -> Result<Redelivery, HumanError> {
        self.store
            .update(|items| redeliver_human_request(items, request_id, entropy, now_ms))
            .map_err(HumanError::Store)?
    }
}

#[cfg(test)]
mod file_store_tests {
    use super::*;

    #[test]
    fn a_damaged_inbox_file_is_an_error_and_stays_in_place() {
        let dir = tempfile::tempdir().expect("folder");
        let store = FileInboxStore::new(dir.path().to_string_lossy());
        assert_eq!(store.update(|items| items.len()), Ok(0));
        let path = store.path();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(&path, "[{").expect("write");
        for _ in 0..2 {
            assert!(store.update(|items| items.len()).is_err());
        }
        assert_eq!(std::fs::read_to_string(&path).expect("kept"), "[{");
    }
}

/// The answer a parked task is resumed with.
#[cfg(feature = "host")]
impl From<HumanWake> for rightkit_agent_task_journal::AnsweredWait {
    fn from(wake: HumanWake) -> Self {
        Self {
            answer: serde_json::to_value(&wake.result).unwrap_or(serde_json::Value::Null),
            request_id: wake.request_id,
            task_id: wake.task_id,
        }
    }
}

#[cfg(all(test, feature = "host"))]
mod wake_tests {
    use super::*;
    use rightkit_agent_task_journal::AnsweredWait;

    fn wake(request_id: &str) -> HumanWake {
        HumanWake {
            request_id: request_id.to_string(),
            revision: 1,
            task_id: "task-1".to_string(),
            agent_id: "agent".to_string(),
            step_id: "step".to_string(),
            state: rightkit_agent_task_contract::human_request::RequestState::Denied,
            wakes_task: false,
            result: rightkit_agent_task_contract::human_request::ModelVisibleResult::Denied,
        }
    }

    #[test]
    fn an_ended_request_carries_its_task_and_result_to_the_parked_wait() {
        let wait = AnsweredWait::from(wake("request-1"));
        assert_eq!(wait.request_id, "request-1");
        assert_eq!(wait.task_id, "task-1");
        assert_eq!(wait.answer, serde_json::json!({ "status": "denied" }));
    }
}

#[cfg(test)]
mod synced_snooze_tests {
    use super::*;

    #[test]
    fn a_snooze_reaches_the_other_copy() {
        let mut here = Vec::new();
        let new = NewInboxItem {
            id: "one".to_string(),
            finding: "a finding".to_string(),
            rule: "rule".to_string(),
            check_id: "check".to_string(),
            fact_ids: vec!["fact".to_string()],
            evidence_ids: Vec::new(),
            proposed_actions: Vec::new(),
            confidence: None,
            missing_information: Vec::new(),
            urgent: false,
            expires_at: None,
        };
        raise(&mut here, new, 100).expect("raise");
        let mut there = here.clone();
        assert_eq!(snooze(&mut there, "one", 1_000, 200), Transition::Applied);
        merge_synced_items(&mut here, there);
        assert_eq!(here[0].state, InboxState::Snoozed);
        assert_eq!(here[0].snooze_until, Some(1_000));
    }
}

#[cfg(test)]
mod revised_proof_tests {
    use super::*;
    use rightkit_agent_task_contract::human_request::{
        ActionBinding, DeliveryPolicy, VersionedInputSchema, HUMAN_RECEIPT_SCHEMA_VERSION,
    };

    #[test]
    fn a_revised_request_takes_a_new_proof() {
        let context = HumanRequestContext {
            tenant: "tenant".into(),
            subject: PersonScope::new("person", None),
            responder: "person".into(),
            agent_id: "agent".into(),
            task_id: "task".into(),
            checkpoint_id: "checkpoint".into(),
            step_id: "step".into(),
            policy_epoch: 1,
        };
        let proposal = HumanRequestProposal {
            kind: RequestKind::Question,
            purpose: "Confirm".into(),
            schema: VersionedInputSchema {
                schema_id: "schema".into(),
                version: 1,
                fields: Vec::new(),
            },
            binding: ActionBinding {
                operation_digest: None,
                destination: None,
                expected_revision: None,
                resource: None,
                effect_ref: None,
            },
            sensitivity: Sensitivity::Ordinary,
            delivery: DeliveryPolicy::default(),
            expires_at_ms: 100_000,
        };
        let policy = HumanPolicy {
            trusted_verifiers: vec!["adapter".into()],
            ..HumanPolicy::default()
        };
        let receipt = |id: &str, revision: u64, outcome: ReceiptOutcome| HumanReceipt {
            schema_version: HUMAN_RECEIPT_SCHEMA_VERSION,
            receipt_id: id.into(),
            request_id: "request".into(),
            request_revision: revision,
            scope: PersonScope::new("person", None),
            outcome,
            verified: true,
            verifier: Some("adapter".into()),
            approval_ref: None,
            handle: None,
            masked_label: None,
            granted_scope: Vec::new(),
            evidence_ref: None,
            committed_at_ms: 2_000,
        };
        let mut items = Vec::new();
        raise_human_request(
            &mut items,
            &context,
            proposal,
            "request".into(),
            &[7; 32],
            &policy,
            1_000,
        )
        .expect("raise");
        let held = receipt("first", 1, ReceiptOutcome::NeedsReview);
        commit_verified_human_receipt(&mut items, held, &policy, 2_000).expect("held");
        revise_human_request(&mut items, "request", 200_000, &[8; 32], &policy, 3_000)
            .expect("revise");
        let proof = receipt("second", 2, ReceiptOutcome::Verified);
        let report = commit_verified_human_receipt(&mut items, proof, &policy, 4_000)
            .expect("the new proof");
        assert_eq!(report.state, RequestState::Satisfied);
    }
}

#[cfg(test)]
mod merge_key_tests {
    use super::*;

    fn candidate(id: &str, facts: &[&str]) -> NewInboxItem {
        NewInboxItem {
            id: id.to_string(),
            finding: "a finding".to_string(),
            rule: "rule".to_string(),
            check_id: "check".to_string(),
            fact_ids: facts.iter().map(|f| f.to_string()).collect(),
            evidence_ids: Vec::new(),
            proposed_actions: Vec::new(),
            confidence: None,
            missing_information: Vec::new(),
            urgent: false,
            expires_at: None,
        }
    }

    #[test]
    fn a_repeat_of_any_merged_finding_is_not_a_second_item() {
        let options = || RaiseOptions {
            merge_key: Some("merge".to_string()),
            ..RaiseOptions::default()
        };
        let mut items = Vec::new();
        let first = raise_with(&mut items, candidate("one", &["f1"]), options(), 0);
        assert_eq!(
            first,
            Ok(RaiseOutcome::Created {
                id: "one".to_string()
            })
        );
        let merged = raise_with(&mut items, candidate("two", &["f2"]), options(), 0);
        assert_eq!(
            merged,
            Ok(RaiseOutcome::AlreadyOpen {
                id: "one".to_string()
            })
        );
        // Outside the merge window, only the facts can recognise a repeat.
        for facts in [&["f1"][..], &["f2"], &["f1", "f2"]] {
            let again = raise_with(
                &mut items,
                candidate("three", facts),
                options(),
                MERGE_WINDOW_SECS + 1,
            );
            assert_eq!(
                again,
                Ok(RaiseOutcome::AlreadyOpen {
                    id: "one".to_string()
                })
            );
        }
        assert_eq!(items.len(), 1);
    }
}

#[cfg(test)]
mod refused_entropy_tests {
    use super::*;
    use rightkit_agent_task_contract::human_request::{
        ActionBinding, DeliveryChannel, DeliveryPolicy, VersionedInputSchema,
    };

    #[test]
    fn a_revision_that_cannot_mint_its_locator_changes_nothing() {
        let context = HumanRequestContext {
            tenant: "tenant".into(),
            subject: PersonScope::new("person", None),
            responder: "person".into(),
            agent_id: "agent".into(),
            task_id: "task".into(),
            checkpoint_id: "checkpoint".into(),
            step_id: "step".into(),
            policy_epoch: 1,
        };
        let proposal = HumanRequestProposal {
            kind: RequestKind::Question,
            purpose: "Confirm".into(),
            schema: VersionedInputSchema {
                schema_id: "schema".into(),
                version: 1,
                fields: Vec::new(),
            },
            binding: ActionBinding {
                operation_digest: None,
                destination: None,
                expected_revision: None,
                resource: None,
                effect_ref: None,
            },
            sensitivity: Sensitivity::Ordinary,
            delivery: DeliveryPolicy {
                channels: vec![DeliveryChannel::Inbox, DeliveryChannel::Email],
                ..DeliveryPolicy::default()
            },
            expires_at_ms: 100_000,
        };
        let policy = HumanPolicy {
            trusted_verifiers: vec!["adapter".into()],
            ..HumanPolicy::default()
        };
        let mut items = Vec::new();
        raise_human_request(
            &mut items,
            &context,
            proposal,
            "request".into(),
            &[7; 32],
            &policy,
            1_000,
        )
        .expect("raise");
        let refused =
            revise_human_request(&mut items, "request", 200_000, &[0; 32], &policy, 3_000);
        assert!(matches!(refused, Err(HumanError::Entropy)));
        let rec = items[0].human.as_ref().expect("the request");
        assert_eq!(rec.request.revision, 1);
        assert_eq!(rec.request.state, RequestState::Pending);
    }
}
