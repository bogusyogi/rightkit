//! Drafts, outbox and send group. Fakes only: a temp database, and a fake behind `MailRemote` for
//! both the credential store and Gmail. No test can reach a real send.

use super::creds::{CLIENT_ID_KEY, CLIENT_SECRET_KEY};
use super::drafts::{
    register, CANCEL_OUTBOX, DELETE_DRAFTS, FIND_DRAFT_ID, LIST_OUTBOX, SAVE_DRAFT, SCHEDULE_SEND,
    SEND_EMAIL,
};
use super::remote::OlderPage;
use super::*;
use crate::gmail::{FetchedMessage, SyncOutcome, SyncWork};
use crate::test_support::{engine_ctx, open_db};
use rightkit_app_lock::AppLockRuntime;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::Mutex;

const ACCT: &str = "a@example.com";
const ERR_NOTHING_TO_CANCEL: &str = "nothing to cancel (already sent or unknown id)";

fn draft_msg(thread: &str, id: &str, labels: &[&str]) -> FetchedMessage {
    FetchedMessage {
        id: id.into(),
        thread_id: thread.into(),
        from_name: "Me".into(),
        from_addr: ACCT.into(),
        to_addrs: "you@example.com".into(),
        cc_addrs: String::new(),
        reply_to: None,
        list_unsubscribe: None,
        auth_results: None,
        subject: "subj".into(),
        snippet: "snip".into(),
        internal_date: 10,
        unread: false,
        label_ids: labels.iter().map(|s| s.to_string()).collect(),
        body_plain: Some("body".into()),
        body_html: None,
        has_attachments: false,
        attachments: Vec::new(),
        size_estimate: None,
        rfc822_message_id: None,
    }
}

/// The fake remote: a refresh token, full fetches for the draft mirror, and scripted Gmail
/// results (the last send result repeats), every Gmail call recorded.
struct FakeSend {
    refresh: Option<String>,
    full: Vec<FetchedMessage>,
    send: Mutex<VecDeque<Result<String, String>>>,
    metadata: Vec<FetchedMessage>,
    save: Result<(String, Option<String>), String>,
    drafts: Result<Vec<(String, String)>, String>,
    delete: Result<(), String>,
    calls: Mutex<Vec<String>>,
}

impl FakeSend {
    fn new() -> Self {
        Self {
            refresh: Some("rt".to_string()),
            full: Vec::new(),
            send: Mutex::new(VecDeque::from([Ok("sent-1".to_string())])),
            metadata: Vec::new(),
            save: Ok(("draft-1".into(), None)),
            drafts: Ok(Vec::new()),
            delete: Ok(()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn sends(&self) -> usize {
        self.calls()
            .iter()
            .filter(|c| c.starts_with("send"))
            .count()
    }

    fn note(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }
}

impl MailRemote for FakeSend {
    fn refresh_token(&self, _account_id: &str) -> Option<String> {
        self.refresh.clone()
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
        panic!("the drafts group never changes labels remotely");
    }

    fn fetch_full(&self, _: &str, _: &str, _: &str, _: &[String]) -> Result<SyncOutcome, String> {
        Ok(SyncOutcome {
            messages: self.full.clone(),
            skipped: Vec::new(),
        })
    }

    fn write_refresh_token(&self, _: &str, _: &str) -> Result<(), String> {
        unreachable!("the drafts group stores no token")
    }
    fn delete_refresh_token(&self, _: &str) -> Result<(), String> {
        unreachable!("the drafts group deletes no token")
    }
    fn forget_access_token(&self, _: &str, _: &str, _: &str) {
        unreachable!("the drafts group forgets no token")
    }
    fn clear_attachment_cache(&self, _: &str) -> Result<usize, String> {
        unreachable!("the drafts group clears no cache")
    }
    fn fetch_sync(&self, _: &str, _: &str, _: &str, _: Option<&str>) -> Result<SyncWork, String> {
        unreachable!("the drafts group never syncs")
    }
    fn fetch_older(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &OlderPage<'_>,
    ) -> Result<SyncOutcome, String> {
        unreachable!("the drafts group pages no older mail")
    }

    fn send_message(
        &self,
        client_id: &str,
        _: &str,
        refresh: &str,
        raw: &str,
        thread_id: Option<&str>,
    ) -> Result<String, String> {
        assert!(
            raw.contains("you@example.com"),
            "built MIME carries the recipient"
        );
        self.note(format!("send {client_id}/{refresh} thread={thread_id:?}"));
        let mut q = self.send.lock().unwrap();
        if q.len() > 1 {
            q.pop_front().unwrap()
        } else {
            q.front().cloned().unwrap()
        }
    }

    fn fetch_metadata(
        &self,
        _: &str,
        _: &str,
        _: &str,
        ids: &[String],
    ) -> Result<SyncOutcome, String> {
        self.note(format!("metadata {ids:?}"));
        Ok(SyncOutcome {
            messages: self.metadata.clone(),
            skipped: Vec::new(),
        })
    }

    fn save_draft(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        draft_id: Option<&str>,
    ) -> Result<(String, Option<String>), String> {
        self.note(format!("save {draft_id:?}"));
        self.save.clone()
    }

    fn list_drafts(&self, _: &str, _: &str, _: &str) -> Result<Vec<(String, String)>, String> {
        self.note("list".into());
        self.drafts.clone()
    }

    fn delete_draft(&self, _: &str, _: &str, _: &str, draft_id: &str) -> Result<(), String> {
        self.note(format!("delete {draft_id}"));
        self.delete.clone()
    }
}

/// The temp folder of the engine's database, kept while the engine is in use.
struct Ctx {
    ctx: EngineCtx,
    _dir: tempfile::TempDir,
}

impl std::ops::Deref for Ctx {
    type Target = EngineCtx;
    fn deref(&self) -> &EngineCtx {
        &self.ctx
    }
}

fn ctx_with(lock: AppLockRuntime, remote: Arc<FakeSend>, creds: bool) -> Ctx {
    let (dir, conn, _) = open_db();
    let mut ctx = engine_ctx(AppLockRuntime::unlocked(), Some(conn));
    ctx.remote = remote;
    ctx.write(|c| {
        crate::db::upsert_account(c, ACCT)?;
        crate::db::apply_messages(
            c,
            ACCT,
            &[
                draft_msg("d1", "dm1", &["DRAFT"]),
                draft_msg("d2", "dm2", &["DRAFT"]),
            ],
        )?;
        if creds {
            crate::db::set_setting(c, CLIENT_ID_KEY, "cid")?;
            crate::db::set_setting(c, CLIENT_SECRET_KEY, "secret")?;
        }
        Ok(())
    })
    .unwrap();
    *ctx.state().app_lock.lock().unwrap() = lock;
    Ctx { ctx, _dir: dir }
}

/// Context plus the fake remote it talks to.
fn setup(fake: FakeSend) -> (Ctx, Arc<FakeSend>) {
    let fake = Arc::new(fake);
    (
        ctx_with(AppLockRuntime::unlocked(), fake.clone(), true),
        fake,
    )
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

fn req(to: &str) -> Value {
    json!({
        "accountId": ACCT, "from": ACCT, "to": to, "subject": "hello", "body": "hi there",
        "threadId": "th1"
    })
}

/// Outbox rows as (status, attempts, last_error, send_at), id and body dropped.
fn outbox(ctx: &EngineCtx) -> Vec<(String, i64, Option<String>, Option<i64>)> {
    ctx.write(|c| {
        let mut st = c
            .prepare(
                "SELECT CASE WHEN status = 'complete' THEN 'sent'
                             WHEN status = 'send_failed' THEN 'failed'
                             WHEN send_at IS NOT NULL THEN 'scheduled'
                             ELSE status END,
                        attempts, json_extract(error_json, '$.message'), send_at
                 FROM outbox ORDER BY created_ms",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    })
    .unwrap()
}

fn outbox_id(ctx: &EngineCtx) -> String {
    ctx.write(|c| {
        c.query_row("SELECT request_id FROM outbox", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    })
    .unwrap()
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

fn count(ctx: &EngineCtx, table: &str) -> i64 {
    ctx.write(|c| {
        c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .map_err(|e| e.to_string())
    })
    .unwrap()
}

fn threads_with(ctx: &EngineCtx, label: &str) -> usize {
    ctx.write(|c| crate::db::list_threads_cat(c, None, label, None).map(|v| v.len()))
        .unwrap()
}

#[test]
fn send_records_one_sent_row_and_makes_one_gmail_send() {
    let (ctx, fake) = setup(FakeSend::new());
    assert_eq!(
        call(&ctx, SEND_EMAIL, json!({ "req": req("you@example.com") })),
        Ok(Value::Null)
    );
    assert_eq!(outbox(&ctx), vec![("sent".to_string(), 1, None, None)]);
    assert!(audits(&ctx).contains(&("send".to_string(), "message sent".to_string())));
    assert_eq!(fake.sends(), 1);
    assert_eq!(fake.calls()[0], "send cid/rt thread=Some(\"th1\")");
}

#[test]
fn a_sent_message_is_mirrored_into_sent() {
    let mut f = FakeSend::new();
    f.metadata = vec![draft_msg("sent-th", "sent-1", &["SENT"])];
    let (ctx, fake) = setup(f);
    call(&ctx, SEND_EMAIL, json!({ "req": req("you@example.com") })).unwrap();
    assert_eq!(fake.calls()[1], "metadata [\"sent-1\"]");
    assert_eq!(threads_with(&ctx, "SENT"), 1);
}

#[test]
fn a_failed_send_is_tracked_once_and_never_resent_by_the_handler() {
    let mut f = FakeSend::new();
    f.send = Mutex::new(VecDeque::from([Err("boom".to_string())]));
    let (ctx, fake) = setup(f);
    assert_eq!(
        call(&ctx, SEND_EMAIL, json!({ "req": req("you@example.com") })),
        Err(failed("boom"))
    );
    assert_eq!(fake.sends(), 1);
    assert_eq!(
        outbox(&ctx),
        vec![("failed".to_string(), 1, Some("boom".to_string()), None)]
    );
    assert!(audits(&ctx).contains(&("send".to_string(), "send failed".to_string())));
}

#[test]
fn an_uncertain_send_is_parked_and_never_picked_up_by_a_retry() {
    use crate::sync::OutboxFilter;
    let uncertain = format!(
        "{}outcome unknown: reset",
        crate::gmail::UNCERTAIN_SEND_PREFIX
    );
    let mut f = FakeSend::new();
    f.send = Mutex::new(VecDeque::from([Err(uncertain.clone())]));
    let (ctx, fake) = setup(f);
    assert_eq!(
        call(&ctx, SEND_EMAIL, json!({ "req": req("you@example.com") })),
        Err(failed(&uncertain))
    );
    assert_eq!(fake.sends(), 1);
    // Parked as `sending` with the unknown-outcome text; not `failed`.
    assert_eq!(
        outbox(&ctx),
        vec![("sending".to_string(), 1, Some(uncertain), None)]
    );
    assert!(audits(&ctx).contains(&("send".to_string(), "send outcome unknown".to_string())));
    // No drain, retry sweep or quit drain matches it, so it is never replayed automatically.
    let rows = ctx.write(crate::db::list_outbox).unwrap();
    assert_eq!(rows.len(), 1);
    for filter in [
        OutboxFilter::DueScheduled,
        OutboxFilter::RetryableFailed,
        OutboxFilter::QuitDrain,
    ] {
        assert!(!filter.matches(&rows[0]));
    }
}

#[test]
fn a_failed_uncertain_park_write_holds_the_id_and_refuses_to_report_a_plain_failure() {
    let uncertain = format!(
        "{}outcome unknown: reset",
        crate::gmail::UNCERTAIN_SEND_PREFIX
    );
    let mut f = FakeSend::new();
    f.send = Mutex::new(VecDeque::from([Err(uncertain)]));
    let (ctx, fake) = setup(f);
    // Every status update fails, as a busy or full database would.
    ctx.write(|c| {
        c.execute_batch(
            "CREATE TRIGGER fail_park BEFORE UPDATE ON outbox WHEN NEW.error_json IS NOT NULL BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .map_err(|e| e.to_string())
    })
    .unwrap();
    let res = call(&ctx, SEND_EMAIL, json!({ "req": req("you@example.com") }));
    let msg = format!("{res:?}");
    assert!(res.is_err());
    let recorded = msg.contains("could not be recorded") && msg.contains("do not resend");
    assert!(recorded, "{msg}");
    assert_eq!(fake.sends(), 1);
    // The pre-send claim already moved the row to `sending`, and the id is held in memory.
    let id = outbox_id(&ctx);
    assert_eq!(outbox(&ctx)[0].0, "sending");
    assert!(crate::db::outbox_send_held(&id));
    // No drain filter may re-send it: the batch skips held ids before sending.
    let rows = ctx.write(crate::db::list_outbox).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows.iter().all(|r| crate::db::outbox_send_held(&r.id)));
}

#[test]
fn a_failed_pre_send_claim_means_no_network_call() {
    let (ctx, fake) = setup(FakeSend::new());
    // Every update fails, so the row cannot be moved to `sending` before the send.
    ctx.write(|c| {
        c.execute_batch(
            "CREATE TRIGGER fail_claim BEFORE UPDATE ON outbox BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .map_err(|e| e.to_string())
    })
    .unwrap();
    let res = call(&ctx, SEND_EMAIL, json!({ "req": req("you@example.com") }));
    assert!(format!("{res:?}").contains("not sent"));
    assert_eq!(fake.sends(), 0);
}

#[test]
fn a_send_or_schedule_that_cannot_take_the_local_copy_queues_and_sends_nothing() {
    use super::drafts::{LOCAL_GET, LOCAL_PUT};
    let (ctx, fake) = setup(FakeSend::new());
    let key = json!({ "account_id": ACCT, "id": "7" });
    let put = json!({ "account_id": ACCT, "id": "7", "draft": "typed text" });
    call(&ctx, LOCAL_PUT, put).unwrap();
    ctx.write(|c| {
        c.execute_batch(
            "CREATE TRIGGER keep_copy BEFORE DELETE ON settings BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .map_err(|e| e.to_string())
    })
    .unwrap();
    let send = json!({ "req": req("you@example.com"), "local_draft_id": "7" });
    let res = call(&ctx, SEND_EMAIL, send);
    assert!(format!("{res:?}").contains("not queued"), "{res:?}");
    let due = crate::db::now_ms() + 60_000;
    let later = json!({ "req": req("you@example.com"), "send_at": due, "local_draft_id": "7" });
    assert!(call(&ctx, SCHEDULE_SEND, later).is_err());
    assert!(outbox(&ctx).is_empty(), "a queued row would go as well");
    assert_eq!(fake.sends(), 0);
    assert_eq!(call(&ctx, LOCAL_GET, key).unwrap(), json!("typed text"));
}

#[test]
fn a_crash_after_the_send_leaves_the_row_sending_and_no_drain_resends_it() {
    use crate::sync::OutboxFilter;
    let (ctx, fake) = setup(FakeSend::new());
    // After the claim, no outcome write can land: the process died after the network send.
    ctx.write(|c| {
        c.execute_batch(
            "CREATE TRIGGER crash_after_send BEFORE UPDATE ON outbox WHEN NEW.status != 'sending' BEGIN SELECT RAISE(ABORT, 'crash'); END;",
        )
        .map_err(|e| e.to_string())
    })
    .unwrap();
    let _ = call(&ctx, SEND_EMAIL, json!({ "req": req("you@example.com") }));
    assert_eq!(fake.sends(), 1);
    assert_eq!(outbox(&ctx)[0].0, "sending");
    let rows = ctx.write(crate::db::list_outbox).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, "sending");
    let last_error = rows[0].last_error.as_deref();
    assert_eq!(last_error.map(|e| e.contains("check Sent")), Some(true));
    for filter in [
        OutboxFilter::DueScheduled,
        OutboxFilter::RetryableFailed,
        OutboxFilter::QuitDrain,
    ] {
        assert!(!filter.matches(&rows[0]));
    }
}

#[test]
fn missing_credentials_or_token_fail_the_row_and_send_nothing() {
    let fake = Arc::new(FakeSend::new());
    let no_creds = ctx_with(AppLockRuntime::unlocked(), fake.clone(), false);
    assert_eq!(
        call(
            &no_creds,
            SEND_EMAIL,
            json!({ "req": req("you@example.com") })
        ),
        Err(failed("no Google credentials configured"))
    );
    assert_eq!(outbox(&no_creds)[0].2.as_deref(), Some("no credentials"));
    let mut tokenless = FakeSend::new();
    tokenless.refresh = None;
    let tokenless = Arc::new(tokenless);
    let no_token = ctx_with(AppLockRuntime::unlocked(), tokenless.clone(), true);
    assert_eq!(
        call(
            &no_token,
            SEND_EMAIL,
            json!({ "req": req("you@example.com") })
        ),
        Err(failed("no stored refresh token for account"))
    );
    assert_eq!(outbox(&no_token)[0].2.as_deref(), Some("no refresh token"));
    assert_eq!(outbox(&no_token)[0].0, "failed");
    assert_eq!(fake.sends(), 0);
    assert_eq!(tokenless.sends(), 0);
}

#[test]
fn an_empty_recipient_and_a_locked_app_send_nothing_and_queue_nothing() {
    let (ctx, fake) = setup(FakeSend::new());
    assert_eq!(
        call(&ctx, SEND_EMAIL, json!({ "req": req("  ") })),
        Err(failed("not queued: a recipient (To) is required"))
    );
    assert_eq!(count(&ctx, "outbox"), 0);
    let locked = ctx_with(AppLockRuntime::locked(None), fake.clone(), true);
    assert_eq!(
        call(
            &locked,
            SEND_EMAIL,
            json!({ "req": req("you@example.com") })
        ),
        Err(failed(
            "not sent: the app locked before the message was accepted"
        ))
    );
    // `count` reads through the gated writer, so open the lock again before looking.
    *locked.state().app_lock.lock().unwrap() = AppLockRuntime::unlocked();
    assert_eq!(count(&locked, "outbox"), 0);
    assert_eq!(fake.sends(), 0);
}

#[test]
fn scheduled_send_waits_for_its_time_and_calls_nothing() {
    let (ctx, fake) = setup(FakeSend::new());
    let due = crate::db::now_ms() + 3_600_000;
    call(
        &ctx,
        SCHEDULE_SEND,
        json!({ "req": req("you@example.com"), "send_at": due }),
    )
    .unwrap();
    assert!(fake.calls().is_empty(), "scheduling never touches Gmail");
    assert_eq!(
        outbox(&ctx),
        vec![("scheduled".to_string(), 0, None, Some(due))]
    );
    let listed = call(&ctx, LIST_OUTBOX, json!({})).unwrap();
    let row = &listed[0];
    assert_eq!(row["status"], "scheduled");
    assert_eq!(row["send_at"], due);
    // The scheduler's due test (`status == scheduled && send_at <= now`) is false.
    assert!(row["send_at"].as_i64().unwrap() > crate::db::now_ms());
    assert!(audits(&ctx).iter().any(|a| a.1.contains("schedule_send")));
}

#[test]
fn undo_cancels_a_scheduled_send_and_refuses_one_already_sent() {
    let (ctx, fake) = setup(FakeSend::new());
    let due = crate::db::now_ms() + 3_600_000;
    call(
        &ctx,
        SCHEDULE_SEND,
        json!({ "req": req("you@example.com"), "send_at": due }),
    )
    .unwrap();
    let id = outbox_id(&ctx);
    assert_eq!(
        call(&ctx, CANCEL_OUTBOX, json!({ "id": id })),
        Ok(Value::Null)
    );
    assert_eq!(count(&ctx, "outbox"), 0);
    assert_eq!(call(&ctx, LIST_OUTBOX, json!({})).unwrap(), json!([]));
    assert_eq!(
        call(&ctx, CANCEL_OUTBOX, json!({ "id": id })),
        Err(failed(ERR_NOTHING_TO_CANCEL))
    );
    // A direct send is already sent when undo arrives: refused, row kept.
    call(&ctx, SEND_EMAIL, json!({ "req": req("you@example.com") })).unwrap();
    let sent_id = outbox_id(&ctx);
    assert_eq!(
        call(&ctx, CANCEL_OUTBOX, json!({ "id": sent_id })),
        Err(failed(ERR_NOTHING_TO_CANCEL))
    );
    assert_eq!(outbox(&ctx).len(), 1);
    assert_eq!(fake.sends(), 1);
}

#[test]
fn save_draft_returns_the_id_mirrors_the_draft_and_passes_errors_through() {
    let mut f = FakeSend::new();
    f.save = Ok(("draft-9".into(), Some("dm9".into())));
    f.full = vec![draft_msg("d9", "dm9", &["DRAFT"])];
    let fake = Arc::new(f);
    let ctx = ctx_with(AppLockRuntime::unlocked(), fake.clone(), true);
    let before = threads_with(&ctx, "DRAFT");
    let p = json!({ "req": req("you@example.com"), "gmail_draft_id": "draft-8" });
    assert_eq!(call(&ctx, SAVE_DRAFT, p), Ok(json!("draft-9")));
    assert_eq!(fake.calls(), vec!["save Some(\"draft-8\")".to_string()]);
    assert_eq!(threads_with(&ctx, "DRAFT"), before + 1);
    assert_eq!(count(&ctx, "outbox"), 0, "a draft never enters the outbox");

    let mut bad = FakeSend::new();
    bad.save = Err("quota".into());
    let failing = ctx_with(AppLockRuntime::unlocked(), Arc::new(bad), true);
    assert_eq!(
        call(
            &failing,
            SAVE_DRAFT,
            json!({ "req": req("you@example.com") })
        ),
        Err(failed("quota"))
    );
}

#[test]
fn find_draft_id_maps_a_message_to_its_draft() {
    let mut f = FakeSend::new();
    f.drafts = Ok(vec![
        ("dr1".into(), "dm1".into()),
        ("dr2".into(), "dm2".into()),
    ]);
    let (ctx, _) = setup(f);
    let find = |mid: &str| {
        call(
            &ctx,
            FIND_DRAFT_ID,
            json!({ "account_id": ACCT, "message_id": mid }),
        )
    };
    assert_eq!(find("dm2"), Ok(json!("dr2")));
    assert_eq!(find("nope"), Ok(Value::Null));
}

#[test]
fn delete_drafts_deletes_remotely_and_drops_the_label() {
    let mut f = FakeSend::new();
    f.drafts = Ok(vec![("dr1".into(), "dm1".into())]);
    let (ctx, fake) = setup(f);
    let refs = json!({ "refs": [{ "account_id": ACCT, "thread_id": "d1" }] });
    assert_eq!(call(&ctx, DELETE_DRAFTS, refs), Ok(Value::Null));
    assert!(fake.calls().contains(&"delete dr1".to_string()));
    assert_eq!(threads_with(&ctx, "DRAFT"), 1, "only d2 keeps DRAFT");
    assert_eq!(count(&ctx, "pending_ops"), 0);
    assert_eq!(
        call(&ctx, DELETE_DRAFTS, json!({ "refs": [] })),
        Ok(Value::Null)
    );
}

#[test]
fn a_draft_gmail_cannot_delete_or_list_stays_and_the_error_is_returned() {
    let mut f = FakeSend::new();
    f.drafts = Ok(vec![("dr1".into(), "dm1".into())]);
    f.delete = Err("503".into());
    let (ctx, _) = setup(f);
    let refs = json!({ "refs": [{ "account_id": ACCT, "thread_id": "d1" }] });
    assert_eq!(
        call(&ctx, DELETE_DRAFTS, refs.clone()),
        Err(failed("draft not deleted, try again: 503"))
    );
    assert_eq!(threads_with(&ctx, "DRAFT"), 2);

    let mut f = FakeSend::new();
    f.drafts = Err("error decoding response body".into());
    let (ctx, fake) = setup(f);
    assert_eq!(
        call(&ctx, DELETE_DRAFTS, refs),
        Err(failed(
            "draft not deleted, try again: error decoding response body"
        ))
    );
    assert_eq!(threads_with(&ctx, "DRAFT"), 2);
    assert!(!fake.calls().iter().any(|c| c.starts_with("delete")));
}
