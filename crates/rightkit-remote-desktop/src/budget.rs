//! Local usage budget rules.
//!
//! These are conservative local circuit breakers, not a provider spend cap. Time is passed in as
//! Unix milliseconds. The caller persists the [`Ledger`] after every call that changes it and
//! before it sends the request that depends on the change.

use serde::{Deserialize, Serialize};

/// Relayed sessions allowed at once.
pub const MAX_RELAYED_SESSIONS: usize = 1;
/// Longest relayed session.
pub const MAX_SESSION_MS: u64 = 30 * 60 * 1000;
/// Video encoder target ceiling while relayed, in bits per second.
pub const RELAYED_BITRATE_CAP: u32 = 2_000_000;
/// Default monthly estimated relay ceiling, both directions counted.
pub const MONTHLY_CEILING_BYTES: u64 = 50_000_000_000;
/// A relayed session whose byte counter is silent this long is stopped.
pub const COUNTER_STALE_MS: u64 = 30_000;
/// Label for the local figure.
pub const ESTIMATE_LABEL: &str = "Estimated Prana relay usage";
/// Label for the provider's own figure, which this crate never computes.
pub const BILLED_LABEL: &str = "Cloudflare account billed usage";

/// Why the budget refuses or ends relay use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denial {
    /// The ledger could not be read.
    LedgerUnreadable,
    /// The host byte counter could not be read, or went silent.
    CounterUnreadable,
    /// Another relayed session holds the slot.
    SessionActive,
    /// The monthly estimated ceiling is reached.
    MonthlyCeiling,
    /// The session ran for [`MAX_SESSION_MS`].
    SessionTooLong,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Reservation {
    id: u64,
    started_ms: u64,
    reported_ms: u64,
    counter: u64,
    held_until_ms: Option<u64>,
}

/// Durable record of estimated relay usage and reserved sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    month: u32,
    used_bytes: u64,
    ceiling_bytes: u64,
    next_id: u64,
    reservations: Vec<Reservation>,
}

impl Ledger {
    /// An empty ledger. Only for first-time setup: a ledger that should exist and does not is
    /// unreadable, not empty.
    #[must_use]
    pub fn create(now_ms: u64) -> Self {
        Self {
            month: month_of(now_ms),
            used_bytes: 0,
            ceiling_bytes: MONTHLY_CEILING_BYTES,
            next_id: 1,
            reservations: Vec::new(),
        }
    }

    /// Reads a stored ledger.
    ///
    /// # Errors
    /// [`Denial::LedgerUnreadable`] when the text is missing or does not parse.
    pub fn from_json(text: Option<&str>) -> Result<Self, Denial> {
        text.and_then(|text| serde_json::from_str(text).ok())
            .ok_or(Denial::LedgerUnreadable)
    }

    /// The text to store.
    ///
    /// # Errors
    /// [`Denial::LedgerUnreadable`] when the ledger cannot be encoded.
    pub fn to_json(&self) -> Result<String, Denial> {
        serde_json::to_string(self).map_err(|_| Denial::LedgerUnreadable)
    }

    /// Estimated relay bytes used in the month of `now_ms`.
    #[must_use]
    pub fn estimated_bytes(&self, now_ms: u64) -> u64 {
        if month_of(now_ms) > self.month {
            0
        } else {
            self.used_bytes
        }
    }

    /// Takes the relayed session slot.
    ///
    /// # Errors
    /// When the slot is taken or the month's ceiling is reached.
    pub fn reserve(&mut self, now_ms: u64) -> Result<u64, Denial> {
        self.roll(now_ms);
        self.reservations.retain(|held| match held.held_until_ms {
            Some(until) => now_ms < until,
            None => now_ms < held.started_ms.saturating_add(MAX_SESSION_MS),
        });
        if self.reservations.len() >= MAX_RELAYED_SESSIONS {
            return Err(Denial::SessionActive);
        }
        if self.used_bytes >= self.ceiling_bytes {
            return Err(Denial::MonthlyCeiling);
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.reservations.push(Reservation {
            id,
            started_ms: now_ms,
            reported_ms: now_ms,
            counter: 0,
            held_until_ms: None,
        });
        Ok(id)
    }

    /// Adds the host's cumulative relayed byte count, both directions, for a session.
    /// `None` means the counter could not be read.
    ///
    /// # Errors
    /// When the session must end.
    pub fn report(&mut self, id: u64, now_ms: u64, total: Option<u64>) -> Result<(), Denial> {
        self.roll(now_ms);
        let Some(total) = total else {
            return Err(Denial::CounterUnreadable);
        };
        let held = self
            .reservations
            .iter_mut()
            .find(|held| held.id == id)
            .ok_or(Denial::LedgerUnreadable)?;
        let added = total.checked_sub(held.counter).unwrap_or(total);
        held.counter = total;
        held.reported_ms = now_ms;
        self.used_bytes = self.used_bytes.saturating_add(added);
        self.check(id, now_ms)
    }

    /// Whether a relayed session may carry on.
    ///
    /// # Errors
    /// When the session must end.
    pub fn check(&self, id: u64, now_ms: u64) -> Result<(), Denial> {
        let held = self
            .reservations
            .iter()
            .find(|held| held.id == id)
            .ok_or(Denial::LedgerUnreadable)?;
        if now_ms >= held.started_ms.saturating_add(MAX_SESSION_MS) {
            Err(Denial::SessionTooLong)
        } else if now_ms >= held.reported_ms.saturating_add(COUNTER_STALE_MS) {
            Err(Denial::CounterUnreadable)
        } else if self.estimated_bytes(now_ms) >= self.ceiling_bytes {
            Err(Denial::MonthlyCeiling)
        } else {
            Ok(())
        }
    }

    /// Restarts the counter-silence clock, for when the relayed path comes up.
    pub fn relay_started(&mut self, id: u64, now_ms: u64) {
        if let Some(held) = self.reservations.iter_mut().find(|held| held.id == id) {
            held.reported_ms = now_ms;
        }
    }

    /// Keeps the slot taken until `until_ms`, for credentials whose issuance is unknown.
    pub fn hold(&mut self, id: u64, until_ms: u64) {
        if let Some(held) = self.reservations.iter_mut().find(|held| held.id == id) {
            held.held_until_ms = Some(until_ms);
        }
    }

    /// Frees the slot.
    pub fn release(&mut self, id: u64) {
        self.reservations.retain(|held| held.id != id);
    }

    fn roll(&mut self, now_ms: u64) {
        let month = month_of(now_ms);
        if month > self.month {
            self.month = month;
            self.used_bytes = 0;
        }
    }
}

/// UTC year and month as `yyyymm`.
fn month_of(now_ms: u64) -> u32 {
    let days = now_ms / 86_400_000 + 719_468;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + days / 146_097 * 400 + u64::from(month <= 2);
    u32::try_from(year * 100 + month).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEC_2026: u64 = 1_798_000_000_000;

    #[test]
    fn missing_or_corrupt_ledger_and_counter_fail_closed() {
        assert_eq!(Ledger::from_json(None), Err(Denial::LedgerUnreadable));
        assert_eq!(Ledger::from_json(Some("{")), Err(Denial::LedgerUnreadable));
        let mut ledger = Ledger::create(DEC_2026);
        let id = ledger.reserve(DEC_2026).unwrap();
        assert_eq!(
            ledger.report(id, DEC_2026, None),
            Err(Denial::CounterUnreadable)
        );
        assert_eq!(
            ledger.check(id, DEC_2026 + COUNTER_STALE_MS),
            Err(Denial::CounterUnreadable)
        );
    }

    #[test]
    fn one_slot_and_monthly_ceiling_that_resets_next_month() {
        let mut ledger = Ledger::create(DEC_2026);
        let id = ledger.reserve(DEC_2026).unwrap();
        assert_eq!(ledger.reserve(DEC_2026), Err(Denial::SessionActive));
        assert_eq!(ledger.report(id, DEC_2026, Some(30_000_000_000)), Ok(()));
        assert_eq!(
            ledger.report(id, DEC_2026, Some(20_000_000_000)),
            Err(Denial::MonthlyCeiling),
            "a counter that restarted adds its new total"
        );
        ledger.release(id);
        assert_eq!(ledger.reserve(DEC_2026), Err(Denial::MonthlyCeiling));
        let next_month = DEC_2026 + 40 * 86_400_000;
        assert!(ledger.reserve(next_month).is_ok());
        assert_eq!(ledger.estimated_bytes(next_month), 0);
    }

    #[test]
    fn month_boundaries_are_utc_calendar_months() {
        assert_eq!(month_of(0), 197_001);
        assert_eq!(month_of(1_798_761_599_999), 202_612);
        assert_eq!(month_of(1_798_761_600_000), 202_701);
    }
}
