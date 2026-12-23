//! One agent request the whole way: the pairing key at the service, the gate, the stored approval,
//! the user's click and the production Gmail adapters, against a stand-in for Gmail. Only the
//! account's client is made up; the credential store is never asked.
use super::approval::{self, DraftMailer, MailFailure, SystemClock};
use super::attach_path::FsFiles;
use super::draft_gmail::GmailDrafts;
use super::gmail_accounts::GmailAccounts;
use super::gmail_adapter_tests::{own, Gmail};
use super::send_gmail::GmailMailer;
use super::trash_gmail::GmailTrasher;
use super::{pairing, registry, service};
use crate::engine_api::EngineCtx;
use crate::gmail::FetchedMessage;
use crate::test_support::{engine_ctx, open_db};
use rightkit_app_lock::AppLockRuntime;
use rightkit_daemon::FailLimiter;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const ME: &str = "me@example.com";
const OTHER: &str = "other@example.com";

struct World {
    ctx: EngineCtx,
    gmail: Gmail,
    limiter: Mutex<FailLimiter>,
    agent: String,
    key: String,
    dir: tempfile::TempDir,
}

fn message() -> FetchedMessage {
    FetchedMessage {
        id: "m1".into(),
        thread_id: "t1".into(),
        from_name: "S".into(),
        from_addr: "s@example.com".into(),
        to_addrs: ME.into(),
        cc_addrs: String::new(),
        reply_to: None,
        list_unsubscribe: None,
        auth_results: None,
        subject: "Report".into(),
        snippet: "hello".into(),
        internal_date: 10,
        unread: false,
        label_ids: own(&["INBOX"]),
        body_plain: Some("hello".into()),
        body_html: None,
        has_attachments: false,
        attachments: Vec::new(),
        size_estimate: None,
        rfc822_message_id: None,
    }
}

fn world() -> World {
    let (dir, conn, _) = open_db();
    let ctx = engine_ctx(AppLockRuntime::unlocked(), Some(conn));
    let (agent, key) = ctx
        .write(|c| {
            crate::db::upsert_account(c, ME)?;
            crate::db::upsert_account(c, OTHER)?;
            crate::db::apply_messages(c, ME, &[message()])?;
            super::migrate_grants(c);
            let (agent, key) = registry::create_agent(c, "test agent")?;
            registry::set_accounts(c, &agent, &own(&[ME]))?;
            pairing::set_profile(c, &agent, "send_with_approval")?;
            Ok((agent, key))
        })
        .unwrap();
    World {
        ctx,
        gmail: Gmail::start(),
        limiter: Mutex::new(FailLimiter::new()),
        agent,
        key,
        dir,
    }
}

impl World {
    /// Accounts whose client is the stand-in's; only `ME` has credentials.
    fn accounts(&self) -> GmailAccounts {
        let client = self.gmail.client.clone();
        GmailAccounts {
            app: self.ctx.state_provider(),
            connect: Arc::new(move |_: &crate::AppState, account: &str| {
                if account == ME {
                    Ok(client.clone())
                } else {
                    Err("no credentials".to_string())
                }
            }),
        }
    }

    fn mailer(&self) -> GmailMailer {
        GmailMailer {
            accounts: self.accounts(),
        }
    }

    /// One frame at the agent service.
    fn frame(&self, key: &str, method: &str, params: Value) -> (Value, Option<String>) {
        self.frame_on(1, key, method, params)
    }

    fn frame_on(
        &self,
        conn: u64,
        key: &str,
        method: &str,
        params: Value,
    ) -> (Value, Option<String>) {
        let drafts = GmailDrafts {
            accounts: self.accounts(),
        };
        service::serve_full(
            self.ctx.state(),
            &drafts,
            &self.limiter,
            conn,
            Instant::now(),
            method,
            &json!({"key": key, "params": params}),
        )
    }

    /// A request that must create an approval; its id.
    fn request(&self, method: &str, params: Value) -> String {
        let (reply, approval) = self.frame(&self.key, method, params);
        approval.unwrap_or_else(|| panic!("no approval: {reply}"))
    }

    /// The user opens the card and clicks Approve.
    fn click_approve(&self, id: &str) -> String {
        let files = FsFiles::new(super::export::root_in(self.dir.path()));
        let trasher = GmailTrasher {
            accounts: self.accounts(),
        };
        let state = self.ctx.state();
        let card = approval::card(state, &self.mailer(), &files, &SystemClock, id).unwrap();
        let shown = card.content_hash;
        let done = approval::approve(
            state,
            &self.mailer(),
            &trasher,
            &files,
            &SystemClock,
            id,
            &shown,
        );
        done.unwrap().status.to_string()
    }

    fn lock(&self) {
        *self.ctx.state().app_lock.lock().unwrap() = AppLockRuntime::locked(None);
    }
}

fn draft() -> Value {
    json!({"account": ME, "to": ["to@example.com"], "subject": "Report", "body": "hello"})
}

#[test]
fn an_agents_draft_and_send_reach_no_send_until_the_user_approves() {
    let w = world();
    let (reply, approval) = w.frame(&w.key, "draft", draft());
    assert!(reply.get("error").is_none(), "{reply}");
    assert!(approval.is_none());
    let id = w.request("send", json!({"account": ME, "draft_id": "d1"}));
    let before = w.gmail.calls();
    assert_eq!(before[0], "POST /drafts");
    assert!(!before.iter().any(|c| c.contains("send")), "{before:?}");

    assert_eq!(w.click_approve(&id), "sent");
    let calls = w.gmail.calls();
    // The card reads the draft, the approval reads it again and sends it once.
    assert_eq!(
        calls[before.len()..],
        ["GET /drafts/d1", "GET /drafts/d1", "POST /drafts/send"]
    );
}

#[test]
fn an_agents_delete_changes_nothing_until_the_user_approves() {
    let w = world();
    let id = w.request("delete", json!({"account": ME, "thread_id": "t1"}));
    assert!(w.gmail.calls().is_empty());
    assert_eq!(w.click_approve(&id), "trashed");
    assert_eq!(w.gmail.calls(), ["POST /messages/batchModify"]);
    assert_eq!(
        w.gmail.bodies()[0],
        json!({"ids": ["m1"], "addLabelIds": ["TRASH"], "removeLabelIds": ["INBOX"]})
    );
}

#[test]
fn a_forward_with_an_attachment_fetches_it_makes_a_draft_and_sends_nothing() {
    let w = world();
    w.ctx
        .write(|c| {
            c.execute(
                "INSERT INTO attachments(account_id, message_id, attachment_id, filename, mime_type, size)
                 VALUES(?1, 'm1', 'att-1', 'plan.txt', 'text/plain', 5)",
                [ME],
            )
            .map_err(|e| e.to_string())?;
            c.execute(
                "UPDATE messages SET has_attachments = 1 WHERE account_id = ?1 AND id = 'm1'",
                [ME],
            )
            .map_err(|e| e.to_string())
        })
        .unwrap();
    w.request(
        "forward",
        json!({"account": ME, "message_id": "m1", "to": ["to@example.com"]}),
    );
    assert_eq!(
        w.gmail.calls(),
        [
            "GET /messages/m1/attachments/att-1",
            "POST /drafts",
            "GET /drafts/d1"
        ]
    );
    // The fetched file is in the draft: its name, and "hello" as base64.
    let body = &w.gmail.bodies()[1];
    let raw = body["message"]["raw"].as_str().unwrap();
    let mime = rightkit_crypto::base64url_decode(raw.trim_end_matches('=')).unwrap();
    let mime = String::from_utf8(mime).unwrap();
    assert!(
        mime.contains("plan.txt") && mime.contains("aGVsbG8="),
        "{mime}"
    );
}

#[test]
fn a_locked_app_and_an_account_without_credentials_reach_nothing() {
    let w = world();
    let mailer = w.mailer();
    let refused = |account: &str| mailer.fetch(account, "d1").err();
    assert_eq!(refused(OTHER), Some(MailFailure::NoCredentials));
    w.lock();
    assert_eq!(refused(ME), Some(MailFailure::NoCredentials));
    let (reply, approval) = w.frame(&w.key, "draft", draft());
    assert!(reply.get("error").is_some(), "{reply}");
    assert!(approval.is_none());
    assert!(w.gmail.calls().is_empty());
}

#[test]
fn wrong_keys_are_blocked_but_never_the_paired_agent() {
    let w = world();
    let code = |key: &str| {
        let (reply, _) = w.frame(key, "accounts", json!({}));
        reply["error"]["code"].as_str().map(str::to_string)
    };
    let codes: Vec<_> = (0..30).filter_map(|_| code("wrong")).collect();
    assert_eq!(codes.len(), 30, "a wrong key was answered");
    assert_ne!(codes[0], "rate_limited");
    assert_eq!(codes[29], "rate_limited");
    // Another caller's failures cannot lock the paired agent out.
    assert_eq!(code(&w.key), None);
    assert_eq!(code("wrong").as_deref(), Some("rate_limited"));
}

#[test]
fn wrong_keys_from_many_connections_block_every_unpaired_caller() {
    let w = world();
    let code = |conn: u64, key: &str| {
        let (reply, _) = w.frame_on(conn, key, "accounts", json!({}));
        reply["error"]["code"].as_str().map(str::to_string)
    };
    // One failure each, up to the limit of all callers together: no connection comes near its own.
    let last = 30;
    for conn in 1..=last {
        assert_eq!(
            code(conn, "wrong").as_deref(),
            Some("unauthorised"),
            "{conn}"
        );
    }
    assert_eq!(code(last + 1, "wrong").as_deref(), Some("rate_limited"));
    assert_eq!(code(last + 2, &w.key), None, "the paired agent was refused");
}

#[test]
fn a_reply_over_the_limit_becomes_an_error() {
    let long = json!({"text": "a".repeat(100)});
    assert_eq!(service::cap_response(long.clone(), 200), long);
    let refused = service::cap_response(long, 50);
    assert_eq!(refused["error"]["code"], "internal");
    assert!(refused.get("text").is_none());
}

#[test]
fn a_removed_account_leaves_every_agents_grant() {
    let w = world();
    let scopes = || {
        let read = |c: &rightkit_db::rusqlite::Connection| registry::get_agent(c, &w.agent);
        let mut scopes = w.ctx.write(read).unwrap().unwrap().scopes;
        scopes.sort();
        scopes
    };
    w.ctx
        .write(|c| registry::set_accounts(c, &w.agent, &own(&[ME, OTHER])))
        .unwrap();
    assert_eq!(scopes(), own(&[ME, OTHER]));
    w.ctx
        .write(|c| super::drop_account_from_grants(c, ME))
        .unwrap();
    assert_eq!(scopes(), own(&[OTHER]));
}
