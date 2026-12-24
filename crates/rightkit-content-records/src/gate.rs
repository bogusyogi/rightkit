//! The publish path's question: may the content record behind a calendar entry still be published?
//! Read only. The publish path calls [`may_publish`] before it posts an entry that a content occurrence
//! names.
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::non_empty;

use crate::Fail;
use crate::commands::record_or_missing;
use crate::store::ContentStore;

/// `Ok` when the calendar entry may be published at `now` (`None` is the current time). An entry no
/// content occurrence names is `Ok`. Planned and cancelled occurrences of the entry are checked; a
/// published one is not. Refused:
/// - `content_withdrawn` when the record is withdrawn (withdrawal also cancels its planned occurrences);
/// - `content_expired` when the clock is strictly after the record's expiry;
/// - `occurrence_cancelled` when every occurrence of the entry was cancelled (a cancelled one that was
///   planned again does not count).
pub fn may_publish(
    store: &dyn ContentStore,
    scope: &Scope,
    calendar_entry_id: &str,
    now: Option<&str>,
) -> Result<(), Fail> {
    non_empty(calendar_entry_id, "calendar_entry_id")?;
    let now_secs = time::now_secs(now)?;
    let occurrences = store.occurrences_for_entry(scope, calendar_entry_id)?;
    let replaced = occurrences.iter().any(|o| o.state != "cancelled");
    for occurrence in occurrences {
        if !speaks_for_entry(&occurrence.state, replaced) {
            continue;
        }
        let record = record_or_missing(store, scope, &occurrence.content_id, now_secs)?;
        if record.state == "withdrawn" {
            return Err((
                "content_withdrawn",
                format!(
                    "content {} is withdrawn: {}",
                    record.content_id,
                    record.withdrawal_reason.clone().unwrap_or_default()
                ),
            ));
        }
        if record.state == "expired" {
            return Err((
                "content_expired",
                format!(
                    "content {} expired at {}; it may not be published at {}",
                    record.content_id,
                    record.expires_at.clone().unwrap_or_default(),
                    time::format_instant(now_secs)
                ),
            ));
        }
        if occurrence.state == "cancelled" {
            return Err((
                "occurrence_cancelled",
                format!(
                    "occurrence {} is cancelled; it may not be published",
                    occurrence.occurrence_id
                ),
            ));
        }
    }
    Ok(())
}

/// A published occurrence needs no check; a cancelled one is skipped once another took its place.
fn speaks_for_entry(state: &str, replaced: bool) -> bool {
    state != "published" && !(state == "cancelled" && replaced)
}

#[cfg(test)]
mod tests {
    use super::speaks_for_entry;

    #[test]
    fn a_replanned_entry_is_not_blocked_by_its_cancelled_occurrence() {
        assert!(!speaks_for_entry("cancelled", true));
        assert!(speaks_for_entry("cancelled", false));
        assert!(speaks_for_entry("planned", true));
        assert!(!speaks_for_entry("published", true));
    }
}
