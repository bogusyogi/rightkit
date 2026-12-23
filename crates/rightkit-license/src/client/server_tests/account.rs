//! The account session against the service: paths and payloads, a sign-out no late answer can
//! undo, and deletion as a typed destructive action.

use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

use serde_json::json;

use super::support::*;
use crate::{
    AccountDeletion, AccountError, AccountRejectReason, AccountSessionClient, AccountStatusView,
    DeleteAccountConfirmation, DeletionRefusal, SecretString, ACCOUNT_SESSION_TTL_SECS,
};

fn code() -> SecretString {
    SecretString::new(SESSION_CODE)
}

fn confirm() -> DeleteAccountConfirmation {
    DeleteAccountConfirmation::confirmed_by_user()
}

fn signed_out() -> AccountStatusView {
    AccountStatusView {
        signed_in: false,
        email: None,
        expires_at: None,
        busy: false,
        unresolved: false,
    }
}

/// Sign in and return the session token the service issued.
fn signed_in(f: &Fixture, account: &AccountSessionClient) -> String {
    let view = account.complete_sign_in(code()).unwrap();
    assert!(view.signed_in, "{view:?}");
    f.service.sessions.lock().unwrap().last().unwrap().clone()
}

fn on_the_wire(f: &Fixture, path: &str, count: usize) {
    assert!(wait_for(Duration::from_secs(5), || {
        f.sent(path).len() == count
    }));
}

#[test]
fn the_account_flow_uses_the_existing_paths_methods_and_payloads() {
    let f = fixture();
    let account = f.account_client();

    account.request_sign_in("  Owner@Example.com ").unwrap();
    assert_eq!(
        f.bodies(SIGN_IN),
        vec![json!({"email": "Owner@Example.com"})]
    );

    let view = account.complete_sign_in(code()).unwrap();
    assert!(view.signed_in);
    assert_eq!(view.email.as_deref(), Some(OWNER_EMAIL));
    assert_eq!(f.bodies(CONSUME), vec![json!({"token": SESSION_CODE})]);
    let estimate = view.expires_at.unwrap();
    assert!((estimate - (now() + ACCOUNT_SESSION_TTL_SECS) * 1000).abs() < 10_000);
    let token = f.service.sessions.lock().unwrap()[0].clone();
    let bearer = Some(format!("Bearer {token}"));

    // The stored item keeps the older field names inside the revisioned envelope.
    let item = f.session_item();
    assert_eq!(item["rkv"], 1);
    assert_eq!(item["state"], "active");
    assert_eq!(item["token"], token.as_str());
    assert_eq!(item["email"], OWNER_EMAIL);
    assert!(item["issuedAtUnix"].as_i64().is_some());

    let devices = account.list_devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, "row-1");
    assert_eq!(devices[0].license_suffix.as_deref(), Some("0002"));
    assert_eq!(devices[0].label.as_deref(), Some("Work Mac"));
    assert_eq!(devices[0].generation, 2);
    let listed = f.sent(DEVICES);
    assert_eq!(listed[0].method, "GET");
    assert_eq!(listed[0].authorization, bearer);

    account.rename_device("row-1", "Studio").unwrap();
    account.remove_device("row-1").unwrap();
    let row = f.sent("/v1/shop/account/devices/row-1");
    assert_eq!(row.len(), 2);
    assert_eq!(row[0].method, "PATCH");
    assert_eq!(row[0].json(), json!({"label": "Studio"}));
    assert_eq!(row[0].authorization, bearer);
    assert_eq!(row[1].method, "DELETE");
    assert!(row[1].body.is_empty());

    assert!(account.refresh().unwrap().signed_in);
    let me = f.sent(ME);
    assert_eq!(me[0].method, "GET");
    assert_eq!(me[0].authorization, bearer);
    assert_ne!(f.session_item()["revision"], item["revision"]);
    assert_eq!(f.session_item()["token"], token.as_str());

    assert_eq!(account.sign_out().unwrap(), signed_out());
    let logout = f.sent(LOGOUT);
    assert_eq!(logout[0].method, "POST");
    assert_eq!(logout[0].json(), json!({}));
    assert_eq!(logout[0].authorization, bearer);
    let tombstone = f.session_item();
    assert_eq!(tombstone["state"], "tombstone");
    assert!(tombstone.get("token").is_none() && tombstone.get("email").is_none());
}

#[test]
fn account_views_errors_and_debug_output_never_hold_a_secret() {
    let f = fixture();
    let account = f.account_client();
    let view = account.complete_sign_in(code()).unwrap();
    let wrong = account
        .complete_sign_in(SecretString::new("WRONG-CODE-SENTINEL"))
        .unwrap_err();
    let devices = account.list_devices().unwrap();
    f.service.fail(ME, 401);
    let expired = account.refresh().unwrap_err();
    let mut texts = vec![
        format!("{account:?}"),
        serde_json::to_string(&view).unwrap(),
        serde_json::to_string(&devices).unwrap(),
    ];
    for error in [wrong, expired] {
        texts.push(format!("{error:?} {error}"));
        texts.push(serde_json::to_string(&error.to_command_error()).unwrap());
    }
    for text in &texts {
        f.assert_no_secret("an account output", text);
        assert!(!text.contains("WRONG-CODE-SENTINEL"), "{text}");
        assert!(!text.contains("SERVER TEXT"), "{text}");
    }
}

#[test]
fn a_refused_sign_in_is_typed_and_stores_nothing() {
    let f = fixture();
    let account = f.account_client();
    let rejected = |reason| AccountError::Rejected { reason };
    f.service.fail(SIGN_IN, 429);
    assert_eq!(
        account.request_sign_in("a@b.co").unwrap_err(),
        rejected(AccountRejectReason::RateLimited)
    );
    f.service.fail(SIGN_IN, 500);
    assert_eq!(
        account.request_sign_in("a@b.co").unwrap_err(),
        AccountError::Network
    );
    assert_eq!(
        account
            .complete_sign_in(SecretString::new("NOT-THE-CODE"))
            .unwrap_err(),
        rejected(AccountRejectReason::LinkInvalid)
    );
    f.service.fail(CONSUME, 500);
    assert_eq!(
        account.complete_sign_in(code()).unwrap_err(),
        AccountError::Network
    );
    assert!(f.backend.text(SESSION_ACCOUNT).is_none());
}

#[test]
fn a_failed_confirmation_keeps_the_session_and_only_a_401_clears_it() {
    let f = fixture();
    let account = f.account_client();
    signed_in(&f, &account);
    let before = f.backend.text(SESSION_ACCOUNT);

    f.service.fail(ME, 500);
    assert_eq!(account.refresh().unwrap_err(), AccountError::Network);
    f.service.fail(DEVICES, 500);
    assert_eq!(account.list_devices().unwrap_err(), AccountError::Network);
    assert_eq!(
        account.remove_device("gone").unwrap_err(),
        AccountError::Rejected {
            reason: AccountRejectReason::DeviceNotFound
        }
    );
    assert_eq!(f.backend.text(SESSION_ACCOUNT), before);

    f.service.fail(ME, 401);
    assert_eq!(account.refresh().unwrap_err(), AccountError::SessionExpired);
    assert_eq!(account.status(), signed_out());
    assert_eq!(f.session_item()["state"], "tombstone");
    assert_eq!(
        account.list_devices().unwrap_err(),
        AccountError::NotSignedIn
    );
    assert_eq!(f.sent(DEVICES).len(), 1);
}

#[test]
fn a_401_about_an_old_session_does_not_clear_a_newer_one() {
    let f = fixture();
    let account = f.account_client();
    signed_in(&f, &account);
    f.service.fail(ME, 401);
    f.service.delay(ME, 500);
    let old = account.clone();
    let refreshing = std::thread::spawn(move || old.refresh());
    on_the_wire(&f, ME, 1);

    account.sign_out().unwrap();
    let newer = signed_in(&f, &account);
    assert_eq!(
        refreshing.join().unwrap().unwrap_err(),
        AccountError::Superseded
    );
    assert!(account.status().signed_in);
    assert_eq!(f.session_item()["token"], newer.as_str());
}

#[test]
fn a_sign_out_during_a_slow_refresh_wins() {
    let f = fixture();
    let account = f.account_client();
    let token = signed_in(&f, &account);
    f.service.delay(ME, 600);
    let old = account.clone();
    let refreshing = std::thread::spawn(move || old.refresh());
    on_the_wire(&f, ME, 1);

    let started = Instant::now();
    account.sign_out().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the lock is not held across the server call"
    );
    assert_eq!(
        refreshing.join().unwrap().unwrap_err(),
        AccountError::Superseded
    );
    assert_eq!(f.session_item()["state"], "tombstone");
    assert_eq!(account.status(), signed_out());
    assert_eq!(*f.service.logged_out.lock().unwrap(), vec![token]);
}

#[test]
fn a_sign_in_that_finishes_after_a_sign_out_is_discarded_and_logged_out() {
    let f = fixture();
    let account = f.account_client();
    let first = signed_in(&f, &account);
    f.service.delay(CONSUME, 600);
    let late = account.clone();
    let signing_in = std::thread::spawn(move || late.complete_sign_in(code()));
    on_the_wire(&f, CONSUME, 2);

    account.sign_out().unwrap();
    assert_eq!(
        signing_in.join().unwrap().unwrap_err(),
        AccountError::Superseded
    );
    assert_eq!(f.session_item()["state"], "tombstone");
    let second = f.service.sessions.lock().unwrap()[1].clone();
    assert_eq!(*f.service.logged_out.lock().unwrap(), vec![first, second]);
}

#[test]
fn a_session_write_that_outlives_its_caller_is_unresolved_and_not_logged_out() {
    // The credential store gives up on a call after 300 ms; the write takes 1.4 s.
    let f = fixture_with(Duration::from_millis(300));
    let account = f.account_client_with(|c| c.with_persist_wait(Duration::from_millis(250)));
    f.backend.primary_set_delay_ms.store(1400, SeqCst);

    assert_eq!(
        account.complete_sign_in(code()).unwrap_err(),
        AccountError::Unresolved
    );
    assert!(f.sent(LOGOUT).is_empty(), "the write may still land");
    let during = account.status();
    assert!(during.busy || during.unresolved, "{during:?}");
    assert!(wait_for(Duration::from_secs(10), || {
        let view = account.status();
        !view.busy && view.signed_in
    }));
    assert_eq!(f.session_item()["state"], "active");
}

#[test]
fn a_denied_store_burns_no_code_and_a_denied_write_logs_the_session_out() {
    let f = fixture();
    let account = f.account_client();
    f.backend.deny_get.store(true, SeqCst);
    assert_eq!(
        account.complete_sign_in(code()).unwrap_err(),
        AccountError::Store
    );
    assert!(f.sent(CONSUME).is_empty());
    f.backend.deny_get.store(false, SeqCst);

    f.backend.deny_set.store(true, SeqCst);
    assert_eq!(
        account.complete_sign_in(code()).unwrap_err(),
        AccountError::Store
    );
    let issued = f.service.sessions.lock().unwrap()[0].clone();
    assert_eq!(*f.service.logged_out.lock().unwrap(), vec![issued]);
    assert!(f.backend.text(SESSION_ACCOUNT).is_none());
    f.backend.deny_set.store(false, SeqCst);
    assert!(account.complete_sign_in(code()).unwrap().signed_in);
}

#[test]
fn a_sign_out_that_cannot_be_written_tells_the_service_nothing() {
    let f = fixture();
    let account = f.account_client();
    signed_in(&f, &account);
    let before = f.backend.text(SESSION_ACCOUNT);
    f.backend.deny_set.store(true, SeqCst);
    assert_eq!(account.sign_out().unwrap_err(), AccountError::Store);
    assert!(f.sent(LOGOUT).is_empty());
    assert_eq!(f.backend.text(SESSION_ACCOUNT), before);
    f.backend.deny_set.store(false, SeqCst);
    assert_eq!(account.sign_out().unwrap(), signed_out());
    assert_eq!(f.sent(LOGOUT).len(), 1);
}

#[test]
fn a_refused_deletion_keeps_the_session_and_only_a_200_clears_it() {
    let f = fixture();
    let account = f.account_client();
    signed_in(&f, &account);
    let before = f.backend.text(SESSION_ACCOUNT);
    let refused = |reason| AccountDeletion::Refused { reason };
    for (status, expected) in [
        (409, refused(DeletionRefusal::ActiveSubscription)),
        (429, refused(DeletionRefusal::RateLimited)),
        (404, refused(DeletionRefusal::Other)),
        (500, AccountDeletion::Indeterminate),
    ] {
        f.service.fail(DELETE_ACCOUNT, status);
        assert_eq!(
            account.delete_account(confirm()).unwrap(),
            expected,
            "{status}"
        );
        assert_eq!(f.backend.text(SESSION_ACCOUNT), before, "{status}");
    }
    assert!(f
        .sent(DELETE_ACCOUNT)
        .iter()
        .all(|r| r.method == "DELETE" && r.body.is_empty()));

    f.service.restore(DELETE_ACCOUNT);
    assert_eq!(
        account.delete_account(confirm()).unwrap(),
        AccountDeletion::Deleted {
            local_session_cleared: true
        }
    );
    assert_eq!(account.status(), signed_out());
    assert_eq!(f.session_item()["state"], "tombstone");
    assert_eq!(
        account.delete_account(confirm()).unwrap_err(),
        AccountError::NotSignedIn
    );
    assert_eq!(f.sent(DELETE_ACCOUNT).len(), 5);
}

#[test]
fn a_deletion_that_times_out_is_indeterminate_and_keeps_the_session() {
    let f = fixture();
    let account = f.account_client_with(|c| c.with_request_timeout(Duration::from_millis(300)));
    signed_in(&f, &account);
    let before = f.backend.text(SESSION_ACCOUNT);
    f.service.delay(DELETE_ACCOUNT, 1500);
    assert_eq!(
        account.delete_account(confirm()).unwrap(),
        AccountDeletion::Indeterminate
    );
    assert_eq!(f.backend.text(SESSION_ACCOUNT), before);
}

#[test]
fn a_deletion_with_a_dead_session_is_session_expired_and_clears_it() {
    let f = fixture();
    let account = f.account_client();
    let token = signed_in(&f, &account);
    f.service.logged_out.lock().unwrap().push(token);
    assert_eq!(
        account.delete_account(confirm()).unwrap_err(),
        AccountError::SessionExpired
    );
    assert_eq!(account.status(), signed_out());
}

#[test]
fn an_older_session_item_is_used_as_it_is_and_upgraded_by_the_next_write() {
    let f = fixture();
    let account = f.account_client();
    let token = "LEGACY-SESSION-SENTINEL";
    f.service.sessions.lock().unwrap().push(token.to_string());
    f.backend.put_text(
        SESSION_ACCOUNT,
        &format!(
            r#"{{"token":"{token}","email":"{OWNER_EMAIL}","issuedAtUnix":{}}}"#,
            now() - 100
        ),
    );
    assert_eq!(account.list_devices().unwrap().len(), 1);
    assert_eq!(
        f.sent(DEVICES)[0].authorization,
        Some(format!("Bearer {token}"))
    );
    assert!(f.session_item().get("rkv").is_none());

    account.refresh().unwrap();
    let upgraded = f.session_item();
    assert_eq!(upgraded["rkv"], 1);
    assert_eq!(upgraded["token"], token);
    assert_eq!(upgraded["email"], OWNER_EMAIL);
}

#[test]
fn a_sign_in_replaces_an_unreadable_session_item() {
    let f = fixture();
    let account = f.account_client();
    f.backend.put_text(SESSION_ACCOUNT, "not json");
    assert!(account.complete_sign_in(code()).unwrap().signed_in);
    assert_eq!(f.session_item()["state"], "active");
}
