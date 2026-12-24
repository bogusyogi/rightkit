//! The recovery ledger of an encrypted transcript history: it records a database that was set
//! aside, and finishes when a consent-bound replay has restored the rows.
//!
//! [`HistoryRecovery`] joins [`RecoveryLedger`] to the hooks of `rightkit-db`'s encrypted
//! lifecycle. The application supplies its marker file, its clock and, when it syncs, its consent.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use rightkit_db::encrypted_lifecycle::support::{
    quarantine_entry, unix_millis_suffix, PathPairJournal, ReasonWords,
};
use rightkit_db::encrypted_lifecycle::{LegacyQuarantineJournal, QuarantineNotice, RebuildReason};

use crate::recovery_marker::{
    LedgerEvent, RecoveryConsent, RecoveryHost, RecoveryLedger, RecoveryStatus, ReplayReceipt,
};

const REASON_WORDS: ReasonWords<'static> = ReasonWords {
    key_absent: "keychain_key_absent",
    key_rejected: "stored_key_rejected",
};

/// Marks a consent-authorized commit; see [`RecoveryHost::commit_recovery_if_authorized`].
pub type CommitIfAuthorized = fn(
    &ReplayReceipt,
    &RecoveryConsent,
    &mut dyn FnMut() -> Result<(), String>,
) -> Result<bool, String>;

/// The consent of an application that syncs its history.
#[derive(Clone, Copy)]
pub struct RecoveryConsentSource {
    pub authorized_scope: fn() -> Option<String>,
    pub consent_epoch: fn() -> u64,
    pub recovery_consent: fn() -> Option<RecoveryConsent>,
    pub commit: CommitIfAuthorized,
}

/// What one application supplies.
#[derive(Clone, Copy)]
pub struct HistoryRecoverySpec {
    pub marker_path: fn() -> PathBuf,
    pub now_ms: fn() -> u64,
    /// Reopen the history and count its rows.
    pub replacement_total: fn() -> Result<u32, String>,
    /// `None` on a build without sync: a recovery then stays pending.
    pub consent: Option<RecoveryConsentSource>,
    /// Title of [`HistoryRecovery::diagnostics`].
    pub title: &'static str,
    pub sink: fn(&str, &str),
}

struct SpecHost(HistoryRecoverySpec);

impl RecoveryHost for SpecHost {
    fn marker_path(&self) -> PathBuf {
        (self.0.marker_path)()
    }

    fn now_ms(&self) -> u64 {
        (self.0.now_ms)()
    }

    fn authorized_scope(&self) -> Option<String> {
        self.0
            .consent
            .and_then(|consent| (consent.authorized_scope)())
    }

    fn consent_epoch(&self) -> u64 {
        self.0
            .consent
            .map_or(0, |consent| (consent.consent_epoch)())
    }

    fn recovery_consent(&self) -> Option<RecoveryConsent> {
        self.0
            .consent
            .and_then(|consent| (consent.recovery_consent)())
    }

    fn commit_recovery_if_authorized(
        &self,
        receipt: &ReplayReceipt,
        consent: &RecoveryConsent,
        commit: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<bool, String> {
        match self.0.consent {
            Some(source) => (source.commit)(receipt, consent, commit),
            None => Ok(false),
        }
    }

    fn verify_replacement(&self) -> Result<u32, String> {
        (self.0.replacement_total)()
    }

    fn event(&self, event: LedgerEvent, detail: &str) {
        let name = match event {
            LedgerEvent::Quarantined => "history_db_quarantined",
            LedgerEvent::MarkerReadFailed => "history_recovery_marker_read_failed",
            LedgerEvent::MarkerUnreadable => "history_recovery_marker_unreadable",
            LedgerEvent::FinalizeRejected => "history_recovery_finalize_rejected",
            LedgerEvent::Completed => "history_recovery_completed",
        };
        (self.0.sink)(name, detail);
    }
}

/// The recovery of one application's history, for a `static`.
pub struct HistoryRecovery {
    ledger: RecoveryLedger<SpecHost>,
}

impl HistoryRecovery {
    pub const fn new(spec: HistoryRecoverySpec) -> Self {
        Self {
            ledger: RecoveryLedger::new(SpecHost(spec)),
        }
    }

    /// The suffix of a set-aside database: `.unreadable-<unix ms>`.
    pub fn quarantine_suffix(now: SystemTime) -> String {
        unix_millis_suffix(".unreadable-", now)
    }

    /// Record a database that was set aside; a hook of the encrypted lifecycle.
    pub fn record_quarantine(
        &self,
        notice: &QuarantineNotice,
        orphan_reason: Option<RebuildReason>,
    ) -> Result<(), String> {
        let (destinations, reason) = quarantine_entry(notice, orphan_reason, REASON_WORDS);
        self.ledger.record_quarantine(&destinations, reason)
    }

    /// The journal that settles files an earlier release set aside.
    pub fn legacy_journal(&'static self) -> Arc<dyn LegacyQuarantineJournal> {
        Arc::new(PathPairJournal::new(
            || self.ledger.pending_path_pairs(),
            |consumed, landed| self.ledger.settle_path_pairs(consumed, landed),
        ))
    }

    /// Whether this process recorded a quarantine since the last call: the host then asks for a
    /// restoring pull.
    pub fn take_recorded(&self) -> bool {
        self.ledger.take_recorded()
    }

    /// Run `replay` when [`Self::take_recorded`] says this process recorded a quarantine. Call
    /// after the history opened; a host without sync passes a closure that does nothing.
    pub fn replay_if_recorded(&self, replay: impl FnOnce()) {
        if self.take_recorded() {
            replay();
        }
    }

    pub fn status(&self) -> Option<RecoveryStatus> {
        self.ledger.status()
    }

    pub fn diagnostics(&self) -> String {
        self.ledger.diagnostics(self.ledger.host().0.title)
    }

    pub fn pending_for_scope(&self, scope: &str) -> bool {
        self.ledger.pending_for_scope(scope)
    }

    pub fn finish_after_replay(&self, receipt: &ReplayReceipt) -> Result<(), String> {
        self.ledger.finish_after_replay(receipt)
    }

    /// For `TranscriptHost::recovery_complete`, and nothing else: the sync calls that only after
    /// a fully synced pass (end of the feed reached, nothing left over), so the receipt states a
    /// committed cursor.
    pub fn finish_after_synced_pass(
        &self,
        scope: &str,
        consent_generation: u64,
    ) -> Result<(), String> {
        self.finish_after_replay(&ReplayReceipt {
            scope: scope.to_string(),
            consent_generation,
            cursor_committed: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    static NO_SYNC: HistoryRecovery = HistoryRecovery::new(HistoryRecoverySpec {
        marker_path: || std::env::temp_dir().join("rightkit-history-recovery-absent.json"),
        now_ms: || 1,
        replacement_total: || Ok(0),
        consent: None,
        title: "Example history recovery",
        sink: |_, _| {},
    });

    #[test]
    fn a_history_that_was_never_set_aside_has_nothing_to_recover() {
        assert!(NO_SYNC.status().is_none());
        assert!(!NO_SYNC.take_recorded());
        assert!(!NO_SYNC.pending_for_scope("anyone"));
    }

    #[test]
    fn without_sync_no_commit_is_ever_authorized() {
        let mut ran = false;
        let host = NO_SYNC.ledger.host();
        let receipt = ReplayReceipt {
            scope: "s".into(),
            consent_generation: 0,
            cursor_committed: true,
        };
        let consent = RecoveryConsent {
            scope: "s".into(),
            epoch: 0,
        };
        let committed = host.commit_recovery_if_authorized(&receipt, &consent, &mut || {
            ran = true;
            Ok(())
        });
        assert_eq!(committed, Ok(false));
        assert!(!ran);
    }

    #[test]
    fn the_suffix_names_the_moment() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_millis(1234);
        assert_eq!(HistoryRecovery::quarantine_suffix(at), ".unreadable-1234");
    }
}
