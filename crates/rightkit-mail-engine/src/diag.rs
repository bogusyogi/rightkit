//! Diagnostic log redaction. The privacy page lets users attach the local
//! `diagnostics.log` to a support email, so any PII that lands in a diag line
//! is potentially exportable. The audit's medium-severity finding (Med-5)
//! is that the search path had a dedicated `redact_search_diag` helper while
//! every other writer (`append_diag` from the frontend, `write_perf_diag`
//! from the scheduler) wrote raw account emails and Gmail label identifiers
//! verbatim.
//!
//! This module centralises the redaction policy. Every code path that writes
//! a line into `diagnostics.log` (or `startup.log`) must go through
//! [`redact_diag_line`] first. The policy:
//!
//! - Account identifiers (`account=`, `account_id=`) and Gmail label
//!   identifiers (`label=`, `label_id=`) become `tok_<24 hex>` tokens made by
//!   `rightkit_logs::redact_key_tokens_with` under a salt private to this
//!   installation, kept in the OS credential store. One account or label keeps
//!   one token, so its lines stay correlatable. The wildcard `*`, Gmail system
//!   labels and the frontend's `ALL_MAIL` / `SNOOZED` views stay readable.
//! - Everything then passes `scrub_text` (e-mails, home directories, IPs,
//!   credentials); other text is left as-is so genuine engineering signals
//!   (timings, error codes, visibility, etc.) are preserved.

use rightkit_credentials::Secret;
use rightkit_logs::{redact_key_tokens_with, scrub_text, KeyTokenRule};
use std::sync::OnceLock;

/// Credential name of the token salt, after the app's credential prefix.
const SALT_ITEM: &str = "log-token-salt";
const SALT_BYTES: usize = 32;

/// Label values that reveal nothing the user typed.
const READABLE_LABELS: &[&str] = &[
    "INBOX",
    "SENT",
    "DRAFT",
    "SPAM",
    "TRASH",
    "STARRED",
    "UNREAD",
    "IMPORTANT",
    "CHAT",
    "CATEGORY_PERSONAL",
    "CATEGORY_SOCIAL",
    "CATEGORY_PROMOTIONS",
    "CATEGORY_UPDATES",
    "CATEGORY_FORUMS",
    // The frontend's "All Mail" and "Snoozed" views, not real Gmail labels.
    "ALL_MAIL",
    "SNOOZED",
];

const RULES: &[KeyTokenRule<'_>] = &[
    KeyTokenRule {
        keys: &["account", "account_id"],
        keep: &["*"],
        ignore_case: false,
        // E-mail addresses name the same account in any case.
        fold_value: true,
        until_space: true,
    },
    KeyTokenRule {
        keys: &["label", "label_id"],
        keep: READABLE_LABELS,
        ignore_case: true,
        fold_value: false,
        until_space: true,
    },
];

/// The installation's token salt, created on first use. Read once per process;
/// when the credential store cannot give it, values are written as `<redacted>`.
fn salt() -> &'static [u8] {
    static SALT: OnceLock<Option<Secret>> = OnceLock::new();
    SALT.get_or_init(|| {
        let name = format!("{}{SALT_ITEM}", crate::host::host().credentials.name_prefix);
        let account = crate::credential_store::account(&name).ok()?;
        crate::credential_store::store()
            .ok()?
            .get_or_create_key(account, SALT_BYTES)
            .ok()
            .map(|(key, _created)| key)
    })
    .as_ref()
    .and_then(|key| key.expose_str().ok())
    .map_or(&[][..], str::as_bytes)
}

/// Rewrite one diagnostics line before it reaches disk: tokens for account and
/// label values, then `scrub_text`.
pub fn redact_diag_line(line: &str) -> String {
    // A line with no such key never touches the credential store.
    let lower = line.to_ascii_lowercase();
    let keyed = RULES
        .iter()
        .flat_map(|rule| rule.keys)
        .any(|key| lower.contains(&format!("{key}=")));
    if !keyed {
        return scrub_text(line);
    }
    scrub_text(&redact_key_tokens_with(line, RULES, salt()))
}
