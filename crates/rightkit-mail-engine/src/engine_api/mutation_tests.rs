//! Mutation group. Fakes only: a temp database that serves both the writer and (through the
//! writer fallback) every read, a fake Gmail and credential store, and a recording checkpoint
//! hook. Nothing touches the real data folder, the OS credential store or the network.

use super::creds::{CLIENT_ID_KEY, CLIENT_SECRET_KEY};
use super::remote::OlderPage;
use super::*;
use crate::gmail::{FetchedMessage, SyncOutcome, SyncWork};
use crate::test_support::{engine_ctx, locked_label, open_db};
use rightkit_app_lock::AppLockRuntime;
use serde_json::json;
use std::sync::Mutex;

const ACCT: &str = "a@example.com";

/// Fake Gmail and credential store; records every call.
struct FakeRemote {
    refresh: Option<String>,
    modify_ok: bool,
    fetched: Result<Vec<FetchedMessage>, String>,
    calls: Mutex<Vec<String>>,
}

impl FakeRemote {
    fn new(refresh: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            refresh: refresh.map(str::to_string),
            modify_ok: true,
            fetched: Ok(Vec::new()),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl MailRemote for FakeRemote {
    fn refresh_token(&self, _account_id: &str) -> Option<String> {
        self.refresh.clone()
    }

    fn modify_labels(
        &self,
        client_id: &str,
        _client_secret: &str,
        refresh_token: &str,
        ids: &[String],
        add: &[&str],
        remove: &[&str],
    ) -> Result<(), String> {
        let mut ids = ids.to_vec();
        ids.sort();
        self.calls.lock().unwrap().push(format!(
            "modify {ids:?} +{add:?} -{remove:?} as {client_id}/{refresh_token}"
        ));
        if self.modify_ok {
            Ok(())
        } else {
            Err("gmail down".into())
        }
    }

    fn fetch_full(
        &self,
        _client_id: &str,
        _client_secret: &str,
        _refresh_token: &str,
        ids: &[String],
    ) -> Result<SyncOutcome, String> {
        self.calls.lock().unwrap().push(format!("fetch {ids:?}"));
        self.fetched.clone().map(|messages| SyncOutcome {
            messages,
            skipped: Vec::new(),
        })
    }

    fn write_refresh_token(&self, _: &str, _: &str) -> Result<(), String> {
        unreachable!("mutations store no token")
    }
    fn delete_refresh_token(&self, _: &str) -> Result<(), String> {
        unreachable!("mutations delete no token")
    }
    fn forget_access_token(&self, _: &str, _: &str, _: &str) {
        unreachable!("mutations forget no token")
    }
    fn clear_attachment_cache(&self, _: &str) -> Result<usize, String> {
        unreachable!("mutations clear no cache")
    }
    fn fetch_sync(&self, _: &str, _: &str, _: &str, _: Option<&str>) -> Result<SyncWork, String> {
        unreachable!("mutations never sync")
    }
    fn fetch_older(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &OlderPage<'_>,
    ) -> Result<SyncOutcome, String> {
        unreachable!("mutations page no older mail")
    }
    fn send_message(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<String, String> {
        unreachable!("mutations never send")
    }
    fn fetch_metadata(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Result<SyncOutcome, String> {
        unreachable!("mutations fetch no metadata")
    }
    fn save_draft(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<(String, Option<String>), String> {
        unreachable!("mutations save no draft")
    }
    fn list_drafts(&self, _: &str, _: &str, _: &str) -> Result<Vec<(String, String)>, String> {
        unreachable!("mutations list no drafts")
    }
    fn delete_draft(&self, _: &str, _: &str, _: &str, _: &str) -> Result<(), String> {
        unreachable!("mutations delete no draft")
    }
}

fn msg(thread: &str, id: &str, date: i64, unread: bool, body: Option<&str>) -> FetchedMessage {
    FetchedMessage {
        id: id.into(),
        thread_id: thread.into(),
        from_name: "S".into(),
        from_addr: "s@example.com".into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        reply_to: None,
        list_unsubscribe: None,
        auth_results: None,
        subject: "subj".into(),
        snippet: "snip".into(),
        internal_date: date,
        unread,
        label_ids: if unread {
            vec!["INBOX".into(), "UNREAD".into()]
        } else {
            vec!["INBOX".into()]
        },
        body_plain: body.map(str::to_string),
        body_html: None,
        has_attachments: false,
        attachments: Vec::new(),
        size_estimate: None,
        rfc822_message_id: None,
    }
}

/// An engine over a temp database, with the folder kept while it is in use.
struct Ctx {
    engine: InProcess,
    _dir: tempfile::TempDir,
}

impl Ctx {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        self.engine.call(method, params)
    }
    fn ctx(&self) -> &EngineCtx {
        &self.engine.ctx
    }
}

fn ctx_hooked(
    lock: AppLockRuntime,
    remote: Arc<FakeRemote>,
    with_creds: bool,
    checkpoint: Arc<dyn Fn(u64) + Send + Sync>,
) -> Ctx {
    let (dir, conn, _) = open_db();
    let mut ctx = engine_ctx(AppLockRuntime::unlocked(), Some(conn)).with_checkpoint(checkpoint);
    ctx.remote = remote;
    ctx.write(|c| {
        crate::db::upsert_account(c, ACCT)?;
        crate::db::apply_messages(
            c,
            ACCT,
            &[
                msg("t1", "m1", 10, true, Some("one")),
                msg("t1", "m2", 20, true, Some("two")),
                msg("t2", "m3", 30, false, Some("three")),
                msg("t3", "m9", 40, false, None),
            ],
        )?;
        if with_creds {
            crate::db::set_setting(c, CLIENT_ID_KEY, "cid")?;
            crate::db::set_setting(c, CLIENT_SECRET_KEY, "secret")?;
        }
        Ok(())
    })
    .unwrap();
    // Seeded while unlocked; only then apply the requested lock state.
    *ctx.state().app_lock.lock().unwrap() = lock;
    Ctx {
        engine: InProcess::shared(Arc::new(ctx)),
        _dir: dir,
    }
}

fn ctx_with(lock: AppLockRuntime, remote: Arc<FakeRemote>, with_creds: bool) -> Ctx {
    ctx_hooked(lock, remote, with_creds, Arc::new(|_| {}))
}

fn ctx(remote: Arc<FakeRemote>) -> Ctx {
    ctx_with(AppLockRuntime::unlocked(), remote, true)
}

fn count(e: &Ctx, table: &str) -> i64 {
    e.ctx()
        .write(|c| {
            c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .map_err(|e| e.to_string())
        })
        .unwrap()
}

fn threads_in(e: &Ctx, label: &str) -> usize {
    e.ctx()
        .write(|c| crate::db::list_threads_cat(c, None, label, None).map(|v| v.len()))
        .unwrap()
}

fn t1() -> Value {
    json!({ "account_id": ACCT, "thread_id": "t1" })
}

fn get_thread_params() -> Value {
    json!({ "account_id": ACCT, "thread_id": "t3" })
}

#[test]
fn each_mutation_changes_the_local_labels() {
    let e = ctx(FakeRemote::new(Some("rt")));
    assert_eq!((threads_in(&e, "INBOX"), threads_in(&e, "UNREAD")), (3, 1));
    e.call(mutations::MARK_THREAD_READ, t1()).unwrap();
    assert_eq!(threads_in(&e, "UNREAD"), 0);
    e.call(mutations::MARK_THREAD_UNREAD, t1()).unwrap();
    assert_eq!(threads_in(&e, "UNREAD"), 1);
    e.call(mutations::ARCHIVE_THREAD, t1()).unwrap();
    assert_eq!((threads_in(&e, "INBOX"), threads_in(&e, "TRASH")), (2, 0));

    let e = ctx(FakeRemote::new(Some("rt")));
    e.call(mutations::TRASH_THREAD, t1()).unwrap();
    assert_eq!((threads_in(&e, "INBOX"), threads_in(&e, "TRASH")), (2, 1));

    let e = ctx(FakeRemote::new(Some("rt")));
    e.call(mutations::MUTE_THREAD, t1()).unwrap();
    assert_eq!((threads_in(&e, "INBOX"), threads_in(&e, "MUTED")), (2, 1));
    e.call(mutations::UNMUTE_THREAD, t1()).unwrap();
    assert_eq!((threads_in(&e, "INBOX"), threads_in(&e, "MUTED")), (2, 0));
}

#[test]
fn gmail_gets_the_label_change_for_every_message() {
    let remote = FakeRemote::new(Some("rt"));
    let e = ctx(remote.clone());
    e.call(mutations::ARCHIVE_THREAD, t1()).unwrap();
    e.call(mutations::MARK_THREAD_READ, t1()).unwrap();
    e.call(mutations::TRASH_THREAD, t1()).unwrap();
    assert_eq!(
        remote.calls(),
        vec![
            r#"modify ["m1", "m2"] +[] -["INBOX"] as cid/rt"#,
            r#"modify ["m1", "m2"] +[] -["UNREAD"] as cid/rt"#,
            r#"modify ["m1", "m2"] +["TRASH"] -["INBOX"] as cid/rt"#,
        ]
    );
    assert_eq!(count(&e, "pending_ops"), 0, "no retry on success");
}

#[test]
fn a_local_only_change_makes_no_remote_call() {
    let remote = FakeRemote::new(Some("rt"));
    let e = ctx(remote.clone());
    e.call(mutations::UNMUTE_THREAD, t1()).unwrap();
    assert!(remote.calls().is_empty());
    assert_eq!(count(&e, "pending_ops"), 0);
}

#[test]
fn a_failed_or_unconfigured_remote_queues_a_retry_and_still_applies_locally() {
    let failing = Arc::new(FakeRemote {
        refresh: Some("rt".into()),
        modify_ok: false,
        fetched: Ok(Vec::new()),
        calls: Mutex::new(Vec::new()),
    });
    let no_token = FakeRemote::new(None);
    for remote in [failing, no_token] {
        let e = ctx(remote);
        e.call(mutations::ARCHIVE_THREAD, t1()).unwrap();
        assert_eq!(count(&e, "pending_ops"), 1);
        assert_eq!(
            threads_in(&e, "INBOX"),
            2,
            "t1 left the Inbox locally (t2 and t3 remain)"
        );
    }
    // Mark-read queues its retry without a token too, like every other label change.
    let e = ctx(FakeRemote::new(None));
    e.call(mutations::MARK_THREAD_READ, t1()).unwrap();
    assert_eq!(count(&e, "pending_ops"), 1);
}

#[test]
fn every_mutation_leaves_an_audit_row() {
    let e = ctx(FakeRemote::new(Some("rt")));
    let before = count(&e, "audit_log");
    e.call(mutations::ARCHIVE_THREAD, t1()).unwrap();
    assert_eq!(count(&e, "audit_log"), before + 1);
}

#[test]
fn a_locked_app_refuses_mutations_with_the_gate_message_and_calls_no_remote() {
    let remote = FakeRemote::new(Some("rt"));
    let e = ctx_with(AppLockRuntime::locked(None), remote.clone(), true);
    for method in [
        mutations::GET_THREAD,
        mutations::MARK_THREAD_READ,
        mutations::ARCHIVE_THREAD,
    ] {
        assert_eq!(
            e.call(method, t1()).unwrap_err(),
            EngineError::Failed(locked_label().into()),
            "{method}"
        );
    }
    assert!(remote.calls().is_empty());
}

#[test]
fn get_thread_fetches_missing_bodies_and_asks_for_a_checkpoint() {
    let remote = Arc::new(FakeRemote {
        refresh: Some("rt".into()),
        modify_ok: true,
        fetched: Ok(vec![msg("t3", "m9", 40, false, Some("fetched body"))]),
        calls: Mutex::new(Vec::new()),
    });
    let wal_requests = Arc::new(Mutex::new(Vec::<u64>::new()));
    let seen = wal_requests.clone();
    let e = ctx_hooked(
        AppLockRuntime::unlocked(),
        remote.clone(),
        true,
        Arc::new(move |n| seen.lock().unwrap().push(n)),
    );
    let got = e.call(mutations::GET_THREAD, get_thread_params()).unwrap();
    assert_eq!(got[0]["body"], "fetched body");
    assert_eq!(remote.calls(), vec![r#"fetch ["m9"]"#]);
    assert_eq!(
        *wal_requests.lock().unwrap(),
        vec![AUTO_CHECKPOINT_WAL_THRESHOLD_BYTES]
    );
}

#[test]
fn get_thread_without_a_token_or_with_stored_bodies_never_calls_gmail() {
    let remote = FakeRemote::new(None);
    let e = ctx(remote.clone());
    e.call(mutations::GET_THREAD, get_thread_params()).unwrap();
    assert!(remote.calls().is_empty());

    let complete = FakeRemote::new(Some("rt"));
    let e = ctx(complete.clone());
    e.call(mutations::GET_THREAD, t1()).unwrap();
    assert!(complete.calls().is_empty());
}

#[test]
fn a_gmail_fetch_error_reaches_the_caller_unchanged() {
    let remote = Arc::new(FakeRemote {
        refresh: Some("rt".into()),
        modify_ok: true,
        fetched: Err("boom".into()),
        calls: Mutex::new(Vec::new()),
    });
    let e = ctx(remote);
    let err = e
        .call(mutations::GET_THREAD, get_thread_params())
        .unwrap_err();
    assert_eq!(err, EngineError::Failed("boom".into()));
    assert_eq!(err.into_message(), "boom");
}

#[test]
fn a_change_is_queued_behind_an_older_queued_one_instead_of_overtaking_it() {
    let remote = FakeRemote::new(Some("rt"));
    let e = ctx(remote.clone());
    e.ctx()
        .write(|c| crate::db::pending_ops_enqueue(c, "older", ACCT, "read", "t1", &[], &["UNREAD"]))
        .unwrap();
    e.call(mutations::MARK_THREAD_UNREAD, t1()).unwrap();
    assert!(remote.calls().is_empty());
    assert_eq!(count(&e, "pending_ops"), 2);

    // A selection sends only the threads with nothing queued, and so does its undo.
    let refs = json!([t1(), { "account_id": ACCT, "thread_id": "t2" }]);
    let changes = e
        .call(
            bulk::BULK_ACTION,
            json!({ "action": "archive", "refs": refs }),
        )
        .unwrap();
    e.call(bulk::UNDO_LABELS, json!({ "changes": changes }))
        .unwrap();
    e.call(
        bulk::RELABEL,
        json!({ "refs": [t1()], "add_labels": ["STARRED"], "remove_labels": [] }),
    )
    .unwrap();
    assert_eq!(
        remote.calls(),
        vec![
            r#"modify ["m3"] +[] -["INBOX"] as cid/rt"#,
            r#"modify ["m3"] +["INBOX"] -[] as cid/rt"#,
        ]
    );
    // The older change, mark unread, the undo of the archive and the star.
    assert_eq!(count(&e, "pending_ops"), 4);
}

#[test]
fn a_queued_change_gmail_does_not_take_holds_the_later_ones_of_its_thread() {
    for error in ["http 500: down", "http 400: no"] {
        let e = ctx(FakeRemote::new(Some("rt")));
        e.ctx()
            .write(|c| {
                crate::db::pending_ops_enqueue(c, "a", ACCT, "read", "t1", &[], &["UNREAD"])?;
                crate::db::pending_ops_enqueue(c, "b", ACCT, "unread", "t1", &["UNREAD"], &[])?;
                crate::db::pending_ops_enqueue(c, "c", ACCT, "archive", "t2", &[], &["INBOX"])
            })
            .unwrap();
        let sent = Mutex::new(Vec::new());
        block_on(async {
            crate::sync::drain_pending_ops_with(
                &e.ctx().state,
                |_| Some("rt".into()),
                |_, ids, _, _| {
                    let mut sent = sent.lock().unwrap();
                    sent.push(ids.len());
                    std::future::ready(if sent.len() == 1 {
                        Err(error.to_string())
                    } else {
                        Ok(())
                    })
                },
            )
            .await;
            Ok(())
        })
        .unwrap();
        // The first change of t1, then t2's only one; t1's second one waits.
        assert_eq!(*sent.lock().unwrap(), vec![2, 1], "{error}");
        assert_eq!(count(&e, "pending_ops"), 2, "{error}");
    }
}

#[test]
fn a_change_gmail_never_stops_failing_on_is_given_up_and_the_later_one_goes() {
    let e = ctx(FakeRemote::new(Some("rt")));
    let nearly = (crate::sync::MAX_PENDING_OP_SERVER_FAILURES - 2).to_string();
    e.ctx()
        .write(|c| {
            crate::db::pending_ops_enqueue(c, "a", ACCT, "read", "t1", &[], &["UNREAD"])?;
            crate::db::pending_ops_enqueue(c, "b", ACCT, "unread", "t1", &["UNREAD"], &[])?;
            crate::db::set_setting(c, "pending_op_server_failures:a", &nearly)
        })
        .unwrap();
    let sent = Mutex::new(Vec::new());
    for _ in 0..3 {
        block_on(async {
            crate::sync::drain_pending_ops_with(
                &e.ctx().state,
                |_| Some("rt".into()),
                |_, _, _, remove| {
                    let older = !remove.is_empty();
                    sent.lock().unwrap().push(older);
                    std::future::ready(if older {
                        Err("http 500: down".to_string())
                    } else {
                        Ok(())
                    })
                },
            )
            .await;
            Ok(())
        })
        .unwrap();
    }
    // Two more 5xx for the older change, then only the later one.
    assert_eq!(*sent.lock().unwrap(), vec![true, true, false]);
    // The older one stays in the queue as given up.
    assert_eq!(count(&e, "pending_ops"), 1);
}
