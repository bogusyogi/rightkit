//! The engine's outbound seam: credential-store reads and writes and the Gmail
//! calls the handlers make (mutations, accounts and sync, drafts and send).
//! `EngineCtx` holds it as a trait object; [`LiveRemote`] is the one in use.
//! UI-free.
//!
//! Refresh tokens pass through here and are never logged or formatted.

use super::block_on;
use crate::gmail::{SyncOutcome, SyncWork};

/// The scope and size of one page of older messages.
pub struct OlderPage<'a> {
    pub label_ids: &'a [String],
    pub q: &'a str,
    pub include_spam_trash: bool,
    pub limit: u32,
}

pub trait MailRemote: Send + Sync {
    /// The account's stored OAuth refresh token, if any.
    fn refresh_token(&self, account_id: &str) -> Option<String>;
    /// Gmail `batchModify` for a set of message ids.
    fn modify_labels(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        ids: &[String],
        add: &[&str],
        remove: &[&str],
    ) -> Result<(), String>;
    /// Fetch full messages (headers + bodies) for a set of message ids.
    fn fetch_full(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        ids: &[String],
    ) -> Result<SyncOutcome, String>;
    /// Persist the account's refresh token (never SQLite).
    fn write_refresh_token(&self, account_id: &str, token: &str) -> Result<(), String>;
    /// Delete the stored refresh token; a failure is the caller's to ignore.
    fn delete_refresh_token(&self, account_id: &str) -> Result<(), String>;
    /// Drop a cached access token minted from this refresh token.
    fn forget_access_token(&self, client_id: &str, client_secret: &str, refresh_token: &str);
    /// Drop the account's cached attachment bytes (best effort).
    fn clear_attachment_cache(&self, account_id: &str) -> Result<usize, String>;
    /// Gmail full or incremental sync from `start_history_id`.
    fn fetch_sync(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        start_history_id: Option<&str>,
    ) -> Result<SyncWork, String>;
    /// One page of older messages for a scope.
    fn fetch_older(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        page: &OlderPage<'_>,
    ) -> Result<SyncOutcome, String>;
    /// Gmail `messages.send` for a prebuilt RFC 822 message; returns the sent
    /// message id (empty when Gmail returned none).
    fn send_message(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        raw_mime: &str,
        thread_id: Option<&str>,
    ) -> Result<String, String>;
    /// Metadata-only fetch (the sent message, pulled into the local mirror).
    fn fetch_metadata(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        ids: &[String],
    ) -> Result<SyncOutcome, String>;
    /// Create (no id) or update (id) a draft; `(draft_id, message_id)`.
    fn save_draft(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        raw_mime: &str,
        gmail_draft_id: Option<&str>,
    ) -> Result<(String, Option<String>), String>;
    /// `(draft_id, message_id)` pairs.
    fn list_drafts(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
    ) -> Result<Vec<(String, String)>, String>;
    fn delete_draft(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        draft_id: &str,
    ) -> Result<(), String>;
}

/// The real thing: OS credential store plus the Gmail REST client. Handlers run
/// on a blocking thread, so the async client is driven with `block_on`.
pub struct LiveRemote;

impl MailRemote for LiveRemote {
    fn refresh_token(&self, account_id: &str) -> Option<String> {
        // Key naming must not change: the keychain entries use this prefix.
        crate::credential_store::read_named(&crate::credential_store::oauth_name(account_id))
    }

    fn modify_labels(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        ids: &[String],
        add: &[&str],
        remove: &[&str],
    ) -> Result<(), String> {
        block_on(crate::gmail::modify_labels(
            client_id,
            client_secret,
            refresh_token,
            ids,
            add,
            remove,
        ))
    }

    fn fetch_full(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        ids: &[String],
    ) -> Result<SyncOutcome, String> {
        block_on(crate::gmail::fetch_full_batch(
            client_id,
            client_secret,
            refresh_token,
            ids,
        ))
    }

    fn write_refresh_token(&self, account_id: &str, token: &str) -> Result<(), String> {
        // Key naming must not change: the keychain entries use this prefix.
        crate::credential_store::write_named(
            &crate::credential_store::oauth_name(account_id),
            token,
        )
    }

    fn delete_refresh_token(&self, account_id: &str) -> Result<(), String> {
        crate::credential_store::delete_named(&crate::credential_store::oauth_name(account_id))
    }

    fn forget_access_token(&self, client_id: &str, client_secret: &str, refresh_token: &str) {
        crate::google::forget_cached_access_token(client_id, client_secret, refresh_token);
    }

    fn clear_attachment_cache(&self, account_id: &str) -> Result<usize, String> {
        crate::attach_cache::clear_account(account_id)
    }

    fn fetch_sync(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        start_history_id: Option<&str>,
    ) -> Result<SyncWork, String> {
        block_on(crate::gmail::fetch_sync(
            client_id,
            client_secret,
            refresh_token,
            start_history_id,
        ))
    }

    fn fetch_older(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        page: &OlderPage<'_>,
    ) -> Result<SyncOutcome, String> {
        block_on(crate::gmail::fetch_older(
            client_id,
            client_secret,
            refresh_token,
            page.label_ids,
            page.q,
            page.include_spam_trash,
            page.limit,
        ))
    }

    fn send_message(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        raw_mime: &str,
        thread_id: Option<&str>,
    ) -> Result<String, String> {
        block_on(crate::gmail::send_message(
            client_id,
            client_secret,
            refresh_token,
            raw_mime,
            thread_id,
        ))
        .map(|sent| sent.id)
    }

    fn fetch_metadata(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        ids: &[String],
    ) -> Result<SyncOutcome, String> {
        block_on(crate::gmail::fetch_metadata_batch(
            client_id,
            client_secret,
            refresh_token,
            ids,
        ))
    }

    fn save_draft(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        raw_mime: &str,
        gmail_draft_id: Option<&str>,
    ) -> Result<(String, Option<String>), String> {
        block_on(crate::drafts::save_draft(
            client_id,
            client_secret,
            refresh_token,
            raw_mime,
            gmail_draft_id,
        ))
    }

    fn list_drafts(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
    ) -> Result<Vec<(String, String)>, String> {
        block_on(crate::gmail::list_drafts(
            client_id,
            client_secret,
            refresh_token,
        ))
    }

    fn delete_draft(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        draft_id: &str,
    ) -> Result<(), String> {
        block_on(crate::drafts::delete_draft(
            client_id,
            client_secret,
            refresh_token,
            draft_id,
        ))
    }
}
