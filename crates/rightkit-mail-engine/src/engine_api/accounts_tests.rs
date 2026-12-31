//! Accounts, OAuth and sync group. Fakes only: a temp database, and a fake behind `MailRemote`
//! for both the credential store and Gmail. No real OAuth flow, keychain or network.

use super::accounts::{
    register, ADD_BEGIN, ADD_COMPLETE, LIST_ACCOUNTS, LOAD_OLDER, REAUTH_BEGIN, REAUTH_COMPLETE,
    REMOVE_ACCOUNT, SYNC_ACCOUNT, SYNC_ALL,
};
use super::creds::{CLIENT_ID_KEY, CLIENT_SECRET_KEY};
use super::remote::OlderPage;
use super::*;
use crate::gmail::{DeltaOutcome, SyncOutcome, SyncWork};
use crate::test_support::{engine_ctx, open_db};
use rightkit_app_lock::AppLockRuntime;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Mutex;

const ACCT: &str = "a@example.com";
const OTHER: &str = "b@example.com";

/// The fake remote: refresh tokens by account (read), plus the write side and Gmail sync with
/// every call recorded and failures scripted by refresh token.
#[derive(Default)]
struct FakeAccounts {
    tokens: Mutex<Vec<&'static str>>,
    fail_sync: HashSet<String>,
    fail_write: bool,
    calls: Mutex<Vec<String>>,
}

impl FakeAccounts {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn note(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }
    fn set_tokens(&self, tokens: Vec<&'static str>) {
        *self.tokens.lock().unwrap() = tokens;
    }
}

impl MailRemote for FakeAccounts {
    fn refresh_token(&self, account_id: &str) -> Option<String> {
        self.tokens
            .lock()
            .unwrap()
            .contains(&account_id)
            .then(|| format!("rt-{account_id}"))
    }
    fn modify_labels(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &[String],
        _: &[&str],
        _: &[&str],
    ) -> Result<(), String> {
        unreachable!("the accounts group never changes labels remotely")
    }
    fn fetch_full(&self, _: &str, _: &str, _: &str, _: &[String]) -> Result<SyncOutcome, String> {
        unreachable!("the accounts group never fetches full messages")
    }
    fn send_message(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<String, String> {
        unreachable!("the accounts group never sends")
    }
    fn fetch_metadata(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Result<SyncOutcome, String> {
        unreachable!("the accounts group fetches no metadata")
    }
    fn save_draft(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<(String, Option<String>), String> {
        unreachable!("the accounts group saves no draft")
    }
    fn list_drafts(&self, _: &str, _: &str, _: &str) -> Result<Vec<(String, String)>, String> {
        unreachable!("the accounts group lists no drafts")
    }
    fn delete_draft(&self, _: &str, _: &str, _: &str, _: &str) -> Result<(), String> {
        unreachable!("the accounts group deletes no draft")
    }
    fn write_refresh_token(&self, account_id: &str, token: &str) -> Result<(), String> {
        self.note(format!("write {account_id} {token}"));
        if self.fail_write {
            Err("store refused".into())
        } else {
            Ok(())
        }
    }
    fn delete_refresh_token(&self, account_id: &str) -> Result<(), String> {
        self.note(format!("delete {account_id}"));
        Ok(())
    }
    fn clear_attachment_cache(&self, account_id: &str) -> Result<usize, String> {
        self.note(format!("cache {account_id}"));
        Ok(0)
    }
    fn forget_access_token(&self, client_id: &str, _: &str, refresh_token: &str) {
        self.note(format!("forget {client_id} {refresh_token}"));
    }
    fn fetch_sync(
        &self,
        _: &str,
        _: &str,
        refresh: &str,
        start: Option<&str>,
    ) -> Result<SyncWork, String> {
        self.note(format!("sync {refresh} start={start:?}"));
        if self.fail_sync.contains(refresh) {
            return Err(format!("gmail down for {refresh}"));
        }
        Ok(SyncWork::Delta(DeltaOutcome {
            changed: Vec::new(),
            deleted: Vec::new(),
            new_history_id: Some("h2".into()),
            latest_history_id: Some("h2".into()),
            stale: false,
            failed: 0,
            failed_ids: Vec::new(),
            throttled_ids: Vec::new(),
        }))
    }
    fn fetch_older(
        &self,
        _: &str,
        _: &str,
        refresh: &str,
        page: &OlderPage<'_>,
    ) -> Result<SyncOutcome, String> {
        self.note(format!(
            "older {refresh} {:?} {} {} {}",
            page.label_ids, page.q, page.include_spam_trash, page.limit
        ));
        Ok(SyncOutcome {
            messages: Vec::new(),
            skipped: Vec::new(),
        })
    }
}

/// An engine with two connected accounts. Keep the folder while the engine is in use.
fn ctx_with(
    lock: AppLockRuntime,
    remote: Arc<FakeAccounts>,
    creds: bool,
) -> (tempfile::TempDir, EngineCtx) {
    let (dir, conn, _) = open_db();
    crate::agent::migrate_grants(&conn);
    let mut ctx = engine_ctx(AppLockRuntime::unlocked(), Some(conn));
    ctx.remote = remote;
    ctx.write(|c| {
        crate::db::upsert_account(c, ACCT)?;
        crate::db::upsert_account(c, OTHER)?;
        if creds {
            crate::db::set_setting(c, CLIENT_ID_KEY, "cid")?;
            crate::db::set_setting(c, CLIENT_SECRET_KEY, "secret")?;
        }
        Ok(())
    })
    .unwrap();
    *ctx.state().app_lock.lock().unwrap() = lock;
    (dir, ctx)
}

fn setup(fake: FakeAccounts) -> (tempfile::TempDir, EngineCtx, Arc<FakeAccounts>) {
    fake.set_tokens(vec![ACCT, OTHER]);
    let fake = Arc::new(fake);
    let (dir, ctx) = ctx_with(AppLockRuntime::unlocked(), fake.clone(), true);
    (dir, ctx, fake)
}

/// Give both accounts a sync cursor, so a refresh asks Gmail for the changes since it.
fn mark_synced(ctx: &EngineCtx) {
    ctx.write(|c| {
        crate::db::set_history_id(c, ACCT, "h1")?;
        crate::db::set_history_id(c, OTHER, "h1")
    })
    .unwrap();
}

fn call(ctx: &EngineCtx, method: &str, params: Value) -> Result<Value, EngineError> {
    let mut table = HashMap::new();
    register(&mut table);
    let handler = table.get(method).expect("method registered");
    handler(ctx, params)
}

fn failed(msg: &str) -> EngineError {
    EngineError::Failed(msg.into())
}

fn audits(ctx: &EngineCtx) -> Vec<(String, String)> {
    ctx.write(|c| {
        let mut st = c
            .prepare("SELECT kind, detail FROM audit_log ORDER BY rowid")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    })
    .unwrap()
}

fn account_ids(ctx: &EngineCtx) -> Vec<String> {
    ctx.write(crate::db::list_accounts)
        .unwrap()
        .into_iter()
        .map(|a| a.id)
        .collect()
}

fn last_error(ctx: &EngineCtx, id: &str) -> Option<String> {
    ctx.write(crate::db::list_accounts)
        .unwrap()
        .into_iter()
        .find(|a| a.id == id)
        .and_then(|a| a.last_error)
}

#[test]
fn add_begin_returns_creds_or_the_command_error() {
    let (_dir, ctx, _) = setup(FakeAccounts::default());
    assert_eq!(
        call(&ctx, ADD_BEGIN, json!({})),
        Ok(json!({ "client_id": "cid", "client_secret": "secret" }))
    );
    // The test host embeds no Google client.
    let (_dir, bare) = ctx_with(
        AppLockRuntime::unlocked(),
        Arc::new(FakeAccounts::default()),
        false,
    );
    assert_eq!(
        call(&bare, ADD_BEGIN, json!({})),
        Err(failed("no Google credentials configured"))
    );
}

#[test]
fn add_complete_stores_the_token_adds_the_row_and_audits() {
    let (_dir, ctx, fake) = setup(FakeAccounts::default());
    let row = call(
        &ctx,
        ADD_COMPLETE,
        json!({ "email": "new@example.com", "refresh_token": "s3cr3t-value" }),
    )
    .unwrap();
    assert_eq!(row["id"], "new@example.com");
    assert_eq!(
        fake.calls(),
        vec!["write new@example.com s3cr3t-value".to_string()]
    );
    assert!(audits(&ctx).contains(&("oauth".into(), "account connected".into())));
    let flag = ctx
        .write(|c| crate::db::get_setting(c, "download_all_active:new@example.com"))
        .unwrap();
    assert_eq!(flag.as_deref(), Some("1"));
    // The audit trail never carries the token.
    assert!(audits(&ctx)
        .iter()
        .all(|(_, d)| !d.contains("s3cr3t-value")));
}

#[test]
fn add_complete_leaves_no_row_when_the_store_refuses_the_token() {
    let (_dir, ctx, _) = setup(FakeAccounts {
        fail_write: true,
        ..Default::default()
    });
    let r = call(
        &ctx,
        ADD_COMPLETE,
        json!({ "email": "new@example.com", "refresh_token": "tok" }),
    );
    assert_eq!(r, Err(failed("store refused")));
    assert!(!account_ids(&ctx).contains(&"new@example.com".to_string()));
}

#[test]
fn reauth_begin_refuses_an_unknown_account() {
    let (_dir, ctx, _) = setup(FakeAccounts::default());
    assert_eq!(
        call(
            &ctx,
            REAUTH_BEGIN,
            json!({ "account_id": "nobody@example.com" })
        ),
        Err(failed("account is not connected locally"))
    );
    assert_eq!(
        call(&ctx, REAUTH_BEGIN, json!({ "account_id": "A@Example.com" })),
        Ok(json!({ "client_id": "cid", "client_secret": "secret" }))
    );
}

#[test]
fn reauth_complete_rejects_another_google_account_without_writing() {
    let (_dir, ctx, fake) = setup(FakeAccounts::default());
    let r = call(
        &ctx,
        REAUTH_COMPLETE,
        json!({ "account_id": ACCT, "email": OTHER, "refresh_token": "tok" }),
    );
    assert_eq!(
        r,
        Err(failed(
            "Google returned b@example.com, but this reconnect is for a@example.com. No local data was changed."
        ))
    );
    assert!(fake.calls().is_empty());
    assert!(audits(&ctx).is_empty());
}

#[test]
fn reauth_complete_swaps_the_token_and_forgets_the_old_access_token() {
    let (_dir, ctx, fake) = setup(FakeAccounts::default());
    let row = call(
        &ctx,
        REAUTH_COMPLETE,
        json!({ "account_id": ACCT, "email": "A@example.com", "refresh_token": "new" }),
    )
    .unwrap();
    assert_eq!(row["id"], ACCT);
    assert_eq!(
        fake.calls(),
        vec![format!("write {ACCT} new"), format!("forget cid rt-{ACCT}")]
    );
    assert!(audits(&ctx).contains(&("oauth".into(), "account reauthorized".into())));
}

#[test]
fn remove_account_drops_rows_token_cache_and_cached_access_token() {
    let (_dir, ctx, fake) = setup(FakeAccounts::default());
    assert_eq!(
        call(&ctx, REMOVE_ACCOUNT, json!({ "account_id": ACCT })),
        Ok(Value::Null)
    );
    assert_eq!(account_ids(&ctx), vec![OTHER.to_string()]);
    assert_eq!(
        fake.calls(),
        vec![
            format!("delete {ACCT}"),
            format!("cache {ACCT}"),
            format!("forget cid rt-{ACCT}")
        ]
    );
}

#[test]
fn sync_account_applies_the_delta_and_clears_the_error() {
    let (_dir, ctx, fake) = setup(FakeAccounts::default());
    ctx.write(|c| crate::db::set_account_error(c, ACCT, Some("old")))
        .unwrap();
    assert_eq!(
        call(&ctx, SYNC_ACCOUNT, json!({ "account_id": ACCT })),
        Ok(json!(0))
    );
    assert_eq!(fake.calls(), vec![format!("sync rt-{ACCT} start=None")]);
    assert_eq!(last_error(&ctx, ACCT), None);
}

#[test]
fn sync_account_records_a_fetch_failure_on_the_account() {
    let (_dir, ctx, _) = setup(FakeAccounts {
        fail_sync: HashSet::from([format!("rt-{ACCT}")]),
        ..Default::default()
    });
    let r = call(&ctx, SYNC_ACCOUNT, json!({ "account_id": ACCT }));
    assert_eq!(r, Err(failed("gmail down for rt-a@example.com")));
    assert_eq!(
        last_error(&ctx, ACCT).as_deref(),
        Some("gmail down for rt-a@example.com")
    );
}

#[test]
fn sync_account_without_a_token_calls_nothing() {
    let (_dir, ctx, fake) = setup(FakeAccounts::default());
    fake.set_tokens(vec![]);
    assert_eq!(
        call(&ctx, SYNC_ACCOUNT, json!({ "account_id": ACCT })),
        Err(failed("no stored refresh token for account"))
    );
    assert!(fake.calls().is_empty());
}

#[test]
fn sync_all_continues_past_a_failing_account() {
    let (_dir, ctx, fake) = setup(FakeAccounts {
        fail_sync: HashSet::from([format!("rt-{ACCT}")]),
        ..Default::default()
    });
    mark_synced(&ctx);
    let out = call(&ctx, SYNC_ALL, json!({})).unwrap();
    assert!(out.is_array());
    assert_eq!(fake.calls().len(), 2, "both accounts attempted");
    assert_eq!(
        last_error(&ctx, ACCT).as_deref(),
        Some("gmail down for rt-a@example.com")
    );
    assert_eq!(last_error(&ctx, OTHER), None);
}

#[test]
fn sync_all_skips_accounts_without_a_token() {
    let (_dir, ctx, fake) = setup(FakeAccounts::default());
    mark_synced(&ctx);
    fake.set_tokens(vec![ACCT]);
    call(&ctx, SYNC_ALL, json!({})).unwrap();
    assert_eq!(
        fake.calls(),
        vec![format!("sync rt-{ACCT} start=Some(\"h1\")")]
    );
}

#[test]
fn load_older_maps_scopes_and_clamps_the_limit() {
    let (_dir, ctx, fake) = setup(FakeAccounts::default());
    let go = |label: &str, limit: u32| {
        call(
            &ctx,
            LOAD_OLDER,
            json!({ "account_id": ACCT, "label": label, "before_ms": 5000, "limit": limit }),
        )
        .unwrap()
    };
    assert_eq!(go("ALL_MAIL", 0), json!(0));
    go("TRASH", 500);
    go("Label_9", 50);
    assert_eq!(
        fake.calls(),
        vec![
            "older rt-a@example.com [] -in:trash -in:spam before:5 false 1".to_string(),
            "older rt-a@example.com [\"TRASH\"] before:5 true 100".to_string(),
            "older rt-a@example.com [\"Label_9\"] before:5 false 50".to_string(),
        ]
    );
}

#[test]
fn a_locked_app_refuses_every_database_method() {
    let fake = Arc::new(FakeAccounts::default());
    fake.set_tokens(vec![ACCT]);
    let (_dir, ctx) = ctx_with(AppLockRuntime::locked(None), fake.clone(), true);
    for (method, params) in [
        (LIST_ACCOUNTS, json!({})),
        (REMOVE_ACCOUNT, json!({ "account_id": ACCT })),
    ] {
        let reply = call(&ctx, method, params);
        assert!(matches!(reply, Err(EngineError::Failed(_))), "{reply:?}");
    }
    assert!(
        !fake.calls().iter().any(|c| c.starts_with("delete")),
        "token kept while locked"
    );
}
