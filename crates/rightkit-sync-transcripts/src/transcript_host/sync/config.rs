//! The host's configuration of the sync and the delete token.

use super::*;

/// The account and consent epoch one `delete_everywhere` operation acts under. Captured once at
/// entry from a positive observation of the live account made for that operation, and the only
/// source of the account for every later step: nothing in the operation re-reads
/// `authorized_scope` to decide whose ids these are.
#[derive(Debug, Clone)]
pub(super) struct DeleteToken {
    /// The live account observed at entry, equal to the consent-authorized account.
    pub(super) scope: String,
    /// The consent epoch at entry.
    pub(super) generation: u64,
    /// The durable consent epoch (consent file), read BEFORE the observation that names the
    /// account. The outbox stamp is valid only while it is still the durable epoch.
    pub(super) epoch: u64,
}

/// Returned (as the error text) by a pass that was started for a `delete_everywhere` token and
/// found at its own account observation that the token no longer holds; mapped to
/// `DeleteOutcome::Incomplete("scope_changed")`.
pub(super) const PASS_TOKEN_MISMATCH: &str = "delete_everywhere_token_mismatch";

/// Everything the host chooses. There is no default for any field.
pub struct TranscriptSyncConfig {
    /// Record type, hash domains, default source, helper bundle names and state file names.
    /// Existing installs must pass the exact values they have always used (see
    /// `TranscriptSyncProfile`).
    pub profile: TranscriptSyncProfile,
    /// File name of the consent state under the data root (not environment namespaced).
    pub consent_file: String,
    /// `source` label written on records recorded on this device (a wire value shared with the
    /// other apps that read the same zone).
    pub local_source: String,
    /// Error returned when the live account differs from the one consent was given for.
    pub account_changed_message: String,
    /// Error returned when the transport reports no account scope.
    pub scope_unavailable_message: String,
    /// Most history rows one sync operation will walk. Must be 1..=1_000_000; a value outside that
    /// range makes `TranscriptSync::new` return an error. It bounds the key index a pass keeps
    /// (about 150 bytes per row); row text is read in windows and never held whole. A history over
    /// the limit fails the operation that walked it (nothing is deleted and nothing is read as
    /// "no rows").
    pub max_history_rows: usize,
    pub scheduler: SchedulerPolicy,
    /// Diagnostics sink: `(event name, detail)`. Details are sanitized before they reach it
    /// (path-like tokens replaced, length bounded) and never contain record text.
    pub event_sink: fn(&str, &str),
    pub spawn: Spawner,
}

pub(super) fn check_text(what: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(format!(
            "sync config: {what} is empty, longer than 512 bytes or has control characters"
        ));
    }
    Ok(())
}

pub(super) fn check_file_name(what: &str, value: &str) -> Result<(), String> {
    check_text(what, value)?;
    let mut parts = Path::new(value).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(name)), None)
            if name == OsStr::new(value) && value.len() <= 128 =>
        {
            Ok(())
        }
        _ => Err(format!("sync config: {what} must be one plain file name")),
    }
}

impl TranscriptSyncConfig {
    pub(super) fn validate(&self) -> Result<(), String> {
        let p = &self.profile;
        for (what, value) in [
            ("record_type", p.record_type.as_str()),
            ("id_domain", p.id_domain.as_str()),
            ("scope_domain", p.scope_domain.as_str()),
            ("default_source", p.default_source.as_str()),
            (
                "helper_bundle_production",
                p.helper_bundle_production.as_str(),
            ),
            (
                "helper_bundle_development",
                p.helper_bundle_development.as_str(),
            ),
            ("local_source", self.local_source.as_str()),
            (
                "account_changed_message",
                self.account_changed_message.as_str(),
            ),
            (
                "scope_unavailable_message",
                self.scope_unavailable_message.as_str(),
            ),
        ] {
            check_text(what, value)?;
        }
        for (what, value) in [
            ("files.ledger", p.files.ledger.as_str()),
            ("files.versions", p.files.versions.as_str()),
            ("files.outbox", p.files.outbox.as_str()),
            (
                "files.legacy_tombstones",
                p.files.legacy_tombstones.as_str(),
            ),
            ("files.legacy_pending", p.files.legacy_pending.as_str()),
            ("files.legacy_aliases", p.files.legacy_aliases.as_str()),
            ("files.legacy_acks", p.files.legacy_acks.as_str()),
            ("consent_file", self.consent_file.as_str()),
        ] {
            check_file_name(what, value)?;
        }
        if p.files.ledger.len() > 100 {
            return Err(
                "sync config: files.ledger must be at most 100 bytes (the ledger lock file name adds a suffix)"
                    .to_string(),
            );
        }
        if !(1..=MAX_HISTORY_ROWS_LIMIT).contains(&self.max_history_rows) {
            return Err(format!(
                "sync config: max_history_rows must be 1..={MAX_HISTORY_ROWS_LIMIT}"
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Bounded file helpers
// ---------------------------------------------------------------------------
