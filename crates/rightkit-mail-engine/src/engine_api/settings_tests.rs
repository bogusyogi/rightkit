//! Settings group. Fakes only: a temp database (the writer serves every read through the
//! empty-path fallback) and a fake credential store. Nothing touches the real data folder, the
//! OS credential store or the network; Gmail-side commands are covered up to the point where the
//! network would start (validation, guard audit, credential errors).

use super::creds::{embedded_client_id, embedded_client_secret, CLIENT_ID_KEY, CLIENT_SECRET_KEY};
use super::remote::OlderPage;
use super::*;
use crate::gmail::{SyncOutcome, SyncWork};
use crate::test_support::{engine_ctx, locked_label, open_db};
use rightkit_app_lock::AppLockRuntime;
use serde_json::json;

pub(super) const ACCT: &str = "a@example.com";

/// Credential store only; Gmail is never reached by these tests.
struct TokenRemote(Option<String>);

impl MailRemote for TokenRemote {
    fn refresh_token(&self, _account_id: &str) -> Option<String> {
        self.0.clone()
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
        unreachable!("no gmail call")
    }
    fn fetch_full(&self, _: &str, _: &str, _: &str, _: &[String]) -> Result<SyncOutcome, String> {
        unreachable!("no gmail call")
    }
    fn write_refresh_token(&self, _: &str, _: &str) -> Result<(), String> {
        unreachable!("no credential write")
    }
    fn delete_refresh_token(&self, _: &str) -> Result<(), String> {
        unreachable!("no credential delete")
    }
    fn forget_access_token(&self, _: &str, _: &str, _: &str) {
        unreachable!("no token cache")
    }
    fn clear_attachment_cache(&self, _: &str) -> Result<usize, String> {
        unreachable!("no attachment cache")
    }
    fn fetch_sync(&self, _: &str, _: &str, _: &str, _: Option<&str>) -> Result<SyncWork, String> {
        unreachable!("no gmail call")
    }
    fn fetch_older(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &OlderPage<'_>,
    ) -> Result<SyncOutcome, String> {
        unreachable!("no gmail call")
    }
    fn send_message(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<String, String> {
        unreachable!("never sends")
    }
    fn fetch_metadata(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Result<SyncOutcome, String> {
        unreachable!("no gmail call")
    }
    fn save_draft(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<(String, Option<String>), String> {
        unreachable!("no gmail call")
    }
    fn list_drafts(&self, _: &str, _: &str, _: &str) -> Result<Vec<(String, String)>, String> {
        unreachable!("no gmail call")
    }
    fn delete_draft(&self, _: &str, _: &str, _: &str, _: &str) -> Result<(), String> {
        unreachable!("no gmail call")
    }
}

/// An engine with one account. Keep the folder while the engine is in use.
pub(super) fn ctx_with(
    lock: AppLockRuntime,
    refresh: Option<&str>,
    creds: bool,
) -> (tempfile::TempDir, EngineCtx) {
    let (dir, conn, _) = open_db();
    let mut ctx = engine_ctx(AppLockRuntime::unlocked(), Some(conn));
    ctx.remote = Arc::new(TokenRemote(refresh.map(str::to_string)));
    ctx.write(|c| {
        crate::db::upsert_account(c, ACCT)?;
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

pub(super) fn ctx(refresh: Option<&str>, creds: bool) -> (tempfile::TempDir, EngineCtx) {
    ctx_with(AppLockRuntime::unlocked(), refresh, creds)
}

pub(super) fn audit_rows(ctx: &EngineCtx) -> Vec<String> {
    ctx.write(|c| {
        let mut st = c
            .prepare("SELECT kind || ':' || COALESCE(account_id,'') || ':' || detail FROM audit_log ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    })
    .unwrap()
}

fn engine(ctx: EngineCtx) -> InProcess {
    InProcess::shared(Arc::new(ctx))
}

fn setting(e: &InProcess, key: &str) -> Option<String> {
    e.ctx.write(|c| crate::db::get_setting(c, key)).unwrap()
}

fn failed(msg: &str) -> EngineError {
    EngineError::Failed(msg.to_string())
}

#[test]
fn credential_setters_trim_and_blank_values_are_refused() {
    let (_dir, c) = ctx(None, false);
    let e = engine(c);
    for (method, params, msg) in [
        (
            settings::SET_GOOGLE_CLIENT_ID,
            json!({ "client_id": "  " }),
            "client id is empty",
        ),
        (
            settings::SET_GOOGLE_CLIENT_SECRET,
            json!({ "client_secret": "" }),
            "client secret is empty",
        ),
    ] {
        assert_eq!(e.call(method, params).unwrap_err(), failed(msg));
    }
    assert_eq!(setting(&e, CLIENT_ID_KEY), None);
    assert_eq!(setting(&e, CLIENT_SECRET_KEY), None);

    e.call(
        settings::SET_GOOGLE_CLIENT_ID,
        json!({ "client_id": "  new-id  " }),
    )
    .unwrap();
    e.call(
        settings::SET_GOOGLE_CLIENT_SECRET,
        json!({ "client_secret": " new-secret " }),
    )
    .unwrap();
    assert_eq!(setting(&e, CLIENT_ID_KEY).as_deref(), Some("new-id"));
    assert_eq!(
        setting(&e, CLIENT_SECRET_KEY).as_deref(),
        Some("new-secret")
    );
}

#[test]
fn preference_setters_store_what_the_reads_return() {
    let (_dir, c) = ctx(None, false);
    let e = engine(c);
    let call = |m: &str, p: Value| e.call(m, p).unwrap();
    // Defaults: remote images ask first, trackers are blocked, destructive actions are off.
    assert_eq!(call(settings::GET_IMAGE_POLICY, json!({})), json!(false));
    assert_eq!(call(settings::GET_BLOCK_TRACKERS, json!({})), json!(true));
    assert_eq!(call(settings::DESTRUCTIVE_ENABLED, json!({})), json!(false));
    assert_eq!(
        call(settings::HAS_GOOGLE_CLIENT_ID, json!({})),
        json!(embedded_client_id().is_some())
    );
    assert_eq!(
        call(settings::GET_SIGNATURE, json!({ "account_id": ACCT })),
        json!("")
    );

    call(settings::SET_IMAGE_POLICY, json!({ "show": true }));
    call(settings::SET_BLOCK_TRACKERS, json!({ "enabled": false }));
    call(
        settings::SET_SIGNATURE,
        json!({ "account_id": ACCT, "text": "Regards" }),
    );
    call(
        settings::SET_ACCOUNT_DISPLAY,
        json!({ "account_id": ACCT, "display_name": "Work", "color": "#112233" }),
    );
    assert_eq!(call(settings::GET_IMAGE_POLICY, json!({})), json!(true));
    assert_eq!(call(settings::GET_BLOCK_TRACKERS, json!({})), json!(false));
    assert_eq!(
        call(settings::GET_SIGNATURE, json!({ "account_id": ACCT })),
        json!("Regards")
    );
    let account = e.ctx.write(crate::db::list_accounts).unwrap();
    let account = serde_json::to_string(&account).unwrap();
    assert!(
        account.contains("Work") && account.contains("#112233"),
        "{account}"
    );
}

#[test]
fn a_locked_app_refuses_writes_signature_reads_and_flag_reads() {
    let (_dir, c) = ctx_with(AppLockRuntime::locked(None), None, true);
    let e = engine(c);
    let locked = failed(&locked_label());
    assert_eq!(
        e.call(settings::SET_IMAGE_POLICY, json!({ "show": true }))
            .unwrap_err(),
        locked
    );
    assert_eq!(
        e.call(settings::GET_SIGNATURE, json!({ "account_id": ACCT }))
            .unwrap_err(),
        locked
    );
    // A failed read is an error, never a silent default: a locked app must not turn a
    // preference on by reading "absent".
    assert_eq!(
        e.call(settings::GET_BLOCK_TRACKERS, json!({})).unwrap_err(),
        locked
    );
}

fn gmail_calls() -> Vec<(&'static str, Value, Option<&'static str>)> {
    let a = json!({ "account_id": ACCT });
    let with = |extra: Value| {
        let mut v = a.clone();
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    let filter = json!({ "from": "", "to": "", "subject": "", "query": "q",
        "has_attachment": false, "add_labels": [], "remove_labels": [] });
    let mut replace = with(filter.clone());
    replace["filter_id"] = json!("f1");
    vec![
        (
            settings::BLOCK_SENDER,
            with(json!({ "from_addr": "s@example.com" })),
            Some("block_sender"),
        ),
        (settings::LIST_FILTERS, a.clone(), None),
        (
            settings::DELETE_FILTER,
            with(json!({ "filter_id": "f1" })),
            Some("delete_filter"),
        ),
        (
            settings::FILTER_SKIP_INBOX,
            with(json!({ "from_addr": "s@example.com" })),
            Some("filter_skip_inbox"),
        ),
        (
            settings::CREATE_FILTER_FULL,
            with(filter),
            Some("create_filter_full"),
        ),
        (settings::REPLACE_FILTER, replace, Some("replace_filter")),
        (
            settings::GMAIL_CREATE_LABEL,
            with(json!({ "name": "Work" })),
            Some("create_label"),
        ),
        (
            settings::GMAIL_RENAME_LABEL,
            with(json!({ "label_id": "L1", "new_name": "Home" })),
            Some("rename_label"),
        ),
        (
            settings::GMAIL_DELETE_LABEL,
            with(json!({ "label_id": "L1" })),
            Some("delete_label"),
        ),
        (
            settings::GMAIL_SET_LABEL_COLOR,
            with(json!({ "label_id": "L1", "background": "#000000", "text": "#ffffff" })),
            Some("set_label_color"),
        ),
        (settings::GET_VACATION, a.clone(), None),
        (
            settings::UPDATE_VACATION,
            with(
                json!({ "vacation": { "enableAutoReply": false, "responseSubject": "",
                "responseBodyPlainText": "", "responseBodyHtml": "", "restrictToContacts": false,
                "restrictToDomain": false } }),
            ),
            Some("update_vacation"),
        ),
        (settings::LIST_FORWARDING_ADDRESSES, a, None),
    ]
}

#[test]
fn gmail_commands_stop_at_missing_credentials_and_audit_only_mutations() {
    if embedded_client_id().is_some() && embedded_client_secret().is_some() {
        return; // a host with embedded Google credentials always resolves them
    }
    for (method, params, action) in gmail_calls() {
        // No Google client credentials: refused before any network call.
        let (_dir, c) = ctx(Some("rt"), false);
        assert_eq!(
            engine(c).call(method, params.clone()).unwrap_err(),
            failed("no Google credentials configured"),
            "{method}"
        );
        // Client credentials but no stored refresh token.
        let (_dir, c) = ctx(None, true);
        let e = engine(c);
        assert_eq!(
            e.call(method, params).unwrap_err(),
            failed("no stored refresh token for account"),
            "{method}"
        );
        // The guard audits mutations (before the credential lookup), never reads.
        let rows = audit_rows(&e.ctx);
        match action {
            Some(a) => {
                assert_eq!(rows.len(), 1, "{method}: {rows:?}");
                assert!(rows[0].starts_with("mutation:a@example.com:"), "{rows:?}");
                assert!(rows[0].contains(a), "{method}: {rows:?}");
            }
            None => assert!(rows.is_empty(), "{method}: {rows:?}"),
        }
    }
}

#[test]
fn label_names_are_validated_before_the_guard() {
    let (_dir, c) = ctx(Some("rt"), true);
    let e = engine(c);
    for (method, params) in [
        (
            settings::GMAIL_CREATE_LABEL,
            json!({ "account_id": ACCT, "name": "  " }),
        ),
        (
            settings::GMAIL_RENAME_LABEL,
            json!({ "account_id": ACCT, "label_id": "L", "new_name": "" }),
        ),
    ] {
        assert_eq!(
            e.call(method, params).unwrap_err(),
            failed("label needs a name")
        );
    }
    assert!(audit_rows(&e.ctx).is_empty());
}
