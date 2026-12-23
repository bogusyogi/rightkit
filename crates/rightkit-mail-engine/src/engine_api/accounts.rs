//! Group 4, accounts, OAuth and sync controls: `list_accounts`,
//! `remove_account`, the two halves of `add_account` / `reauth_account`,
//! `sync_account`, `load_older` and `sync_all`. Each moved from the command
//! layer with the same gate, audit lines, error strings and credential-store
//! keys.
//!
//! The interactive OAuth flow (it opens the system browser and waits on a
//! loopback listener) stays in the shell. The shell calls `*_begin` to get the
//! Google client credentials, runs `oauth::run_flow`, then hands the result to
//! `*_complete`, which owns every write: credential store, account row, audit.
//! The refresh token crosses the facade once, shell to engine, and is never
//! logged, formatted or returned.
//!
//! The credential store and the Gmail sync calls go through `ctx.remote()`, so tests substitute
//! a fake.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::creds::read_creds_from_conn;
use super::remote::OlderPage;
use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::db;

pub(crate) const LIST_ACCOUNTS: &str = "accounts.list_accounts";
pub(crate) const REMOVE_ACCOUNT: &str = "accounts.remove_account";
pub(crate) const ADD_BEGIN: &str = "accounts.add_begin";
pub(crate) const ADD_COMPLETE: &str = "accounts.add_complete";
pub(crate) const REAUTH_BEGIN: &str = "accounts.reauth_begin";
pub(crate) const REAUTH_COMPLETE: &str = "accounts.reauth_complete";
pub(crate) const SYNC_ACCOUNT: &str = "accounts.sync_account";
pub(crate) const LOAD_OLDER: &str = "accounts.load_older";
pub(crate) const SYNC_ALL: &str = "accounts.sync_all";

const ERR_NO_CREDS: &str = "no Google credentials configured";
const ERR_NO_TOKEN: &str = "no stored refresh token for account";
const ERR_NOT_CONNECTED: &str = "account is not connected locally";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 9] = [
        (LIST_ACCOUNTS, list_accounts as Handler),
        (REMOVE_ACCOUNT, remove_account as Handler),
        (ADD_BEGIN, add_begin as Handler),
        (ADD_COMPLETE, add_complete as Handler),
        (REAUTH_BEGIN, reauth_begin as Handler),
        (REAUTH_COMPLETE, reauth_complete as Handler),
        (SYNC_ACCOUNT, sync_account as Handler),
        (LOAD_OLDER, load_older as Handler),
        (SYNC_ALL, sync_all as Handler),
    ];
    super::register_methods(table, methods);
}

#[derive(Deserialize)]
struct AccountParams {
    account_id: String,
}

// No Debug derive: the token must not be formattable.
#[derive(Deserialize)]
struct AddCompleteParams {
    email: String,
    refresh_token: String,
}

#[derive(Deserialize)]
struct ReauthCompleteParams {
    account_id: String,
    email: String,
    refresh_token: String,
}

#[derive(Deserialize)]
struct LoadOlderParams {
    account_id: String,
    label: String,
    before_ms: i64,
    limit: u32,
}

/// What the shell needs to start the interactive flow.
#[derive(Serialize)]
struct FlowCreds {
    client_id: String,
    client_secret: String,
}

/// Client id and secret from the settings (a read failure counts as absent).
fn creds(ctx: &EngineCtx, op: &'static str) -> Option<(String, String)> {
    ctx.read(op, |c| Ok(read_creds_from_conn(c)))
        .unwrap_or(None)
}

fn require_creds(ctx: &EngineCtx, op: &'static str) -> Result<(String, String), String> {
    creds(ctx, op).ok_or_else(|| ERR_NO_CREDS.to_string())
}

fn account_row(ctx: &EngineCtx, email: &str) -> Result<db::AccountRow, String> {
    ctx.write(db::list_accounts)?
        .into_iter()
        .find(|a| a.id == email)
        .ok_or_else(|| "account row not found after insert".to_string())
}

/// Read on the writer connection, as the command always did.
fn list_accounts(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(ctx.write(db::list_accounts))
}

/// Disconnect: delete the mail data (one transaction), then the refresh token
/// and the attachment cache, both best effort after the commit.
fn remove_account(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountParams = parse(REMOVE_ACCOUNT, params)?;
    finish((|| {
        let id = &p.account_id;
        let remote = ctx.remote();
        let creds = creds(ctx, "remove_account");
        let refresh_token = ctx.remote().refresh_token(id);
        // Grants first: if this stops half way, an agent has lost access, never kept it.
        crate::db_gate::with_writer_mut_gated(ctx.state(), |c| {
            crate::agent::drop_account_from_grants(c, id)?;
            db::remove_account_tx(c, id)
        })?;
        // Best effort: the account is already gone, so a retry of the removal cannot help.
        if let Err(e) = remote.delete_refresh_token(id) {
            crate::write_perf_diag(&format!("remove_account token_delete_failed reason={e}"));
        }
        if let Err(e) = remote.clear_attachment_cache(id) {
            crate::write_perf_diag(&format!("remove_account cache_clear_failed reason={e}"));
        }
        if let (Some((client_id, client_secret)), Some(refresh_token)) = (creds, refresh_token) {
            remote.forget_access_token(&client_id, &client_secret, &refresh_token);
        }
        Ok(())
    })())
}

/// The host's account limit without Pro, when `connected` accounts already reach it.
fn limit_reached(connected: usize) -> Option<usize> {
    crate::host::host()
        .licence
        .free_accounts
        .filter(|limit| connected >= *limit)
}

/// Refuse one more account at the limit without Pro. Accounts already connected keep working over
/// it. Call it without a database lock: the Pro check can wait on the OS credential store.
fn admit_account(connected: usize) -> Result<(), String> {
    match limit_reached(connected) {
        Some(limit) if !crate::pro_gate::holds_pro()? => Err(format!(
            "The free plan covers {limit} Google accounts. Pro adds more. To sign in again to an account you already have, use Re-auth in Settings."
        )),
        _ => Ok(()),
    }
}

/// Credentials the shell needs to start the interactive flow. Refuses at the account limit before
/// the browser opens; `add_complete` decides.
fn add_begin(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish((|| {
        let rows = ctx.read("add_account_limit", db::list_accounts)?;
        admit_account(rows.len())?;
        require_creds(ctx, "add_account_creds").map(|(client_id, client_secret)| FlowCreds {
            client_id,
            client_secret,
        })
    })())
}

fn connected(rows: &[db::AccountRow], id: &str) -> bool {
    rows.iter().any(|a| a.id.eq_ignore_ascii_case(id))
}

/// How to put the credential store back after the database write failed.
#[derive(PartialEq, Eq)]
enum TokenUndo {
    Rewrite(String),
    Delete,
    Keep,
}

/// A previous token is restored. With none, the new token is deleted unless the
/// account already existed, where it is the only sign-in that account has.
fn token_undo(previous: Option<String>, account_existed: bool) -> TokenUndo {
    match previous {
        Some(token) => TokenUndo::Rewrite(token),
        None if account_existed => TokenUndo::Keep,
        None => TokenUndo::Delete,
    }
}

/// Apply `undo` and return `cause`, with a failed restore appended to it.
fn undo_token(ctx: &EngineCtx, account_id: &str, undo: TokenUndo, cause: String) -> String {
    let restored = match undo {
        TokenUndo::Rewrite(token) => ctx.remote().write_refresh_token(account_id, &token),
        TokenUndo::Delete => ctx.remote().delete_refresh_token(account_id),
        TokenUndo::Keep => Ok(()),
    };
    match restored {
        Ok(()) => cause,
        Err(e) => format!("{cause} (the stored sign-in could not be restored: {e})"),
    }
}

/// Persist a finished sign-in: token to the credential store, account row and
/// audit to SQLite, download-all indexing on. Returns the new account row. A
/// failed database write restores the credential store.
fn add_complete(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AddCompleteParams = parse(ADD_COMPLETE, params)?;
    finish((|| {
        // Read first: a locked or unreadable database stores no token.
        let rows = ctx.read("add_account_prep", db::list_accounts)?;
        let existed = connected(&rows, &p.email);
        if !existed {
            admit_account(rows.len())?;
        }
        let admitted = rows.len();
        let previous = ctx.remote().refresh_token(&p.email);
        ctx.remote()
            .write_refresh_token(&p.email, &p.refresh_token)?;
        let email = p.email.clone();
        let saved = ctx.write(|conn| {
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| format!("add account: {e}"))?;
            // Again under the writer: two sign-ins can finish together.
            let rows = db::list_accounts(&tx)?;
            if !connected(&rows, &email)
                && rows.len() > admitted
                && limit_reached(rows.len()).is_some()
            {
                return Err("Another account was just connected. Try again.".to_string());
            }
            db::upsert_account(&tx, &email)?;
            db::audit(&tx, "oauth", Some(&email), "account connected")?;
            // Full local search is the default; the job is bounded by Gmail
            // quota and the user can cancel it in Settings -> Privacy.
            db::set_setting(&tx, &format!("download_all_active:{email}"), "1")?;
            tx.commit().map_err(|e| format!("add account: {e}"))
        });
        if let Err(e) = saved {
            return Err(undo_token(ctx, &p.email, token_undo(previous, existed), e));
        }
        account_row(ctx, &p.email)
    })())
}

/// Check the account exists locally and hand back the client credentials.
fn reauth_begin(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountParams = parse(REAUTH_BEGIN, params)?;
    finish((|| {
        let rows = ctx.read("reauth_account_prep", db::list_accounts)?;
        if !connected(&rows, &p.account_id) {
            return Err(ERR_NOT_CONNECTED.to_string());
        }
        require_creds(ctx, "reauth_account_prep").map(|(client_id, client_secret)| FlowCreds {
            client_id,
            client_secret,
        })
    })())
}

/// Persist a finished re-authorization for an existing account. The local
/// mirror is untouched; only the token and one audit line change.
fn reauth_complete(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ReauthCompleteParams = parse(REAUTH_COMPLETE, params)?;
    finish((|| {
        let id = &p.account_id;
        if !p.email.eq_ignore_ascii_case(id) {
            return Err(format!(
                "Google returned {}, but this reconnect is for {id}. No local data was changed.",
                p.email
            ));
        }
        // The account may have been removed while the browser flow ran.
        let rows = ctx.read("reauth_account_prep", db::list_accounts)?;
        if !connected(&rows, id) {
            return Err(ERR_NOT_CONNECTED.to_string());
        }
        let remote = ctx.remote();
        let creds = creds(ctx, "reauth_account_prep");
        let old = remote.refresh_token(id);
        remote.write_refresh_token(id, &p.refresh_token)?;
        // Checked again under the writer, which `remove_account` also needs.
        let recorded = ctx.write(|conn| {
            if !connected(&db::list_accounts(conn)?, id) {
                return Ok(false);
            }
            db::audit(conn, "oauth", Some(id), "account reauthorized")?;
            Ok(true)
        });
        match recorded {
            Ok(true) => {}
            Ok(false) => {
                return Err(undo_token(
                    ctx,
                    id,
                    TokenUndo::Delete,
                    ERR_NOT_CONNECTED.to_string(),
                ))
            }
            // The account was there above: without a previous token the new one
            // is its only sign-in.
            Err(e) => return Err(undo_token(ctx, id, token_undo(old, true), e)),
        }
        if let (Some((client_id, client_secret)), Some(old)) = (creds, old) {
            remote.forget_access_token(&client_id, &client_secret, &old);
        }
        account_row(ctx, id)
    })())
}

fn sync_account(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountParams = parse(SYNC_ACCOUNT, params)?;
    finish(sync_one(ctx, &p.account_id))
}

/// Mint a token from the stored refresh token, pull the recent delta, apply
/// it. A failed fetch is recorded on the account, then returned.
fn sync_one(ctx: &EngineCtx, account_id: &str) -> Result<usize, String> {
    let (client_id, client_secret) = require_creds(ctx, "sync_account")?;
    let refresh = ctx.remote().refresh_token(account_id).ok_or(ERR_NO_TOKEN)?;
    let start = ctx.read("sync_account", |conn| db::get_history_id(conn, account_id))?;
    match ctx
        .remote()
        .fetch_sync(&client_id, &client_secret, &refresh, start.as_deref())
    {
        Ok(work) => {
            let (n, cleared) = ctx.write(|conn| {
                let n = crate::sync::apply_sync_work(conn, account_id, work)?;
                Ok((n, db::set_account_error(conn, account_id, None)))
            })?;
            // The mail is stored; only the old error banner stays until the next sync.
            if let Err(e) = cleared {
                crate::write_perf_diag(&format!("sync_account error_clear_failed reason={e}"));
            }
            Ok(n)
        }
        Err(e) => {
            // The fetch error goes back to the caller whether or not it is recorded.
            if let Err(w) = ctx.write(|conn| db::set_account_error(conn, account_id, Some(&e))) {
                crate::write_perf_diag(&format!("sync_account error_record_failed reason={w}"));
            }
            Err(e)
        }
    }
}

/// Pagination for the local mirror: read-only egress, then upsert.
fn load_older(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: LoadOlderParams = parse(LOAD_OLDER, params)?;
    finish((|| {
        let before_secs = (p.before_ms / 1000).max(0);
        // ALL_MAIL has no label id; TRASH and SPAM need includeSpamTrash.
        let (label_ids, q, include_spam_trash): (Vec<String>, String, bool) = match p.label.as_str()
        {
            "ALL_MAIL" => (
                Vec::new(),
                format!("-in:trash -in:spam before:{before_secs}"),
                false,
            ),
            "TRASH" => (vec!["TRASH".into()], format!("before:{before_secs}"), true),
            "SPAM" => (vec!["SPAM".into()], format!("before:{before_secs}"), true),
            other => (
                vec![other.to_string()],
                format!("before:{before_secs}"),
                false,
            ),
        };
        let (client_id, client_secret) = require_creds(ctx, "load_older")?;
        let refresh = ctx
            .remote()
            .refresh_token(&p.account_id)
            .ok_or(ERR_NO_TOKEN)?;
        let limit = p.limit.clamp(1, 100);
        // Network fetch with no database lock held.
        let outcome = ctx.remote().fetch_older(
            &client_id,
            &client_secret,
            &refresh,
            &OlderPage {
                label_ids: &label_ids,
                q: &q,
                include_spam_trash,
                limit,
            },
        )?;
        ctx.write(|conn| db::apply_search_messages(conn, &p.account_id, &outcome.messages))
    })())
}

/// What `sync_all` fetched for one account.
enum Fetched {
    Sync(crate::gmail::SyncWork),
    /// An account that never synced: its newest inbox mail, stored without a cursor, so the
    /// background loop still runs the full sync.
    Newest(crate::gmail::SyncOutcome),
}

const NEWEST_INBOX: OlderPage<'static> = OlderPage {
    label_ids: &[],
    q: "in:inbox",
    include_spam_trash: false,
    limit: 50,
};

/// Sync every connected account, then return the unified inbox. An account that never synced
/// gets its newest inbox mail here and the rest in the background. One account's
/// failure is recorded on that account and does not stop the others.
fn sync_all(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish((|| {
        let (client_id, client_secret) = require_creds(ctx, "sync_all")?;
        let ids: Vec<String> = ctx
            .read("sync_all", db::list_accounts)?
            .into_iter()
            .map(|a| a.id)
            .collect();
        let remote = ctx.remote();
        let mut jobs = Vec::new();
        let mut unread = Vec::new();
        for account_id in ids {
            let Some(refresh) = remote.refresh_token(&account_id) else {
                continue;
            };
            // An unread cursor is not "no cursor": a fetch without one can skip changes.
            match ctx.read("sync_all", |conn| db::get_history_id(conn, &account_id)) {
                Ok(start) => jobs.push((account_id, refresh, start)),
                Err(e) => unread.push((account_id, Err(e))),
            }
        }
        // The UI waits on this (Refresh, reconnect), so the accounts are fetched
        // side by side. The writes below stay one at a time.
        let mut fetched: Vec<_> = std::thread::scope(|scope| {
            let (client_id, client_secret) = (&client_id, &client_secret);
            let running: Vec<_> = jobs
                .into_iter()
                .map(|(account_id, refresh, start)| {
                    let fetch = scope.spawn(move || match start {
                        Some(start) => remote
                            .fetch_sync(client_id, client_secret, &refresh, Some(&start))
                            .map(Fetched::Sync),
                        None => remote
                            .fetch_older(client_id, client_secret, &refresh, &NEWEST_INBOX)
                            .map(Fetched::Newest),
                    });
                    (account_id, fetch)
                })
                .collect();
            running
                .into_iter()
                .map(|(account_id, fetch)| {
                    let outcome = fetch
                        .join()
                        .unwrap_or_else(|_| Err("sync stopped unexpectedly".to_string()));
                    (account_id, outcome)
                })
                .collect()
        });
        fetched.extend(unread);
        let mut unrecorded = None;
        for (account_id, outcome) in fetched {
            // Stays true when the write never runs: the outcome is then unknown.
            let mut failed = true;
            let recorded = ctx.write(|conn| {
                let failure = match outcome {
                    Ok(Fetched::Sync(work)) => {
                        crate::sync::apply_sync_work(conn, &account_id, work).err()
                    }
                    Ok(Fetched::Newest(first)) => {
                        db::apply_search_messages(conn, &account_id, &first.messages).err()
                    }
                    Err(e) => Some(e),
                };
                failed = failure.is_some();
                db::set_account_error(conn, &account_id, failure.as_deref())
            });
            if let Err(e) = recorded {
                crate::write_perf_diag(&format!("sync_all error_record_failed reason={e}"));
                if failed {
                    unrecorded.get_or_insert(e);
                }
            }
        }
        // A failure that could not be put on its account must not read as a clean refresh.
        if let Some(e) = unrecorded {
            return Err(e);
        }
        ctx.write(|c| db::list_threads(c, None, "INBOX"))
    })())
}
