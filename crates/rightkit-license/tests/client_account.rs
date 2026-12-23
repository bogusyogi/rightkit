#![cfg(feature = "client")]
//! The native account-session client over its credential store, without a server: what is refused
//! before a request, the session item of an older build, junk in the item, and the account lock.
//! A request that did go out would answer `Network`, because the test host resolves nowhere.

mod client_support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use client_support::*;
use rightkit_license::{
    AccountError, AccountRejectReason, AccountSessionClient, AccountStatusView, CrossProcessLock,
    DeleteAccountConfirmation, LicenseClient, LicenseError, LicenseSetup, SecretString,
};

const TOKEN: &str = "LEGACY-SESSION-SENTINEL";

fn code() -> SecretString {
    SecretString::new("CODE-SENTINEL-1111")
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

/// The session item an older build stored.
fn store_session(f: &Fixture) {
    f.backend.put_text(
        SESSION_ACCOUNT,
        &format!(
            r#"{{"token":"{TOKEN}","email":"{OWNER_EMAIL}","issuedAtUnix":{}}}"#,
            now() - 100
        ),
    );
}

#[test]
fn nothing_is_sent_without_a_session() {
    let f = fixture();
    let account = f.account_client_with(|config| config);
    assert_eq!(
        account.list_devices().unwrap_err(),
        AccountError::NotSignedIn
    );
    assert_eq!(
        account.rename_device("row-1", "x").unwrap_err(),
        AccountError::NotSignedIn
    );
    assert_eq!(
        account.remove_device("row-1").unwrap_err(),
        AccountError::NotSignedIn
    );
    assert_eq!(account.refresh().unwrap(), signed_out());
    assert_eq!(account.sign_out().unwrap(), signed_out());
}

#[test]
fn input_that_could_reach_a_path_or_hurt_is_refused_before_anything_is_sent() {
    let f = fixture();
    store_session(&f);
    let account = f.account_client_with(|config| config);
    let invalid = AccountError::Rejected {
        reason: AccountRejectReason::InvalidInput,
    };
    for bad in [
        "",
        "../account",
        "a/b",
        "a b",
        "a?x=1",
        "a#b",
        "a%2fb",
        "a.b",
    ] {
        assert_eq!(
            account.rename_device(bad, "x").unwrap_err(),
            invalid,
            "{bad:?}"
        );
        assert_eq!(account.remove_device(bad).unwrap_err(), invalid, "{bad:?}");
    }
    for label in ["bad\u{7}label".to_string(), "x".repeat(300)] {
        assert_eq!(account.rename_device("row-1", &label).unwrap_err(), invalid);
    }
    for email in ["not-an-email", ""] {
        assert_eq!(account.request_sign_in(email).unwrap_err(), invalid);
    }
    // An empty or oversized sign-in code is a link that is not usable, also unsent.
    for code in ["  ".to_string(), "x".repeat(16 * 1024 + 1)] {
        assert_eq!(
            account
                .complete_sign_in(SecretString::new(code))
                .unwrap_err(),
            AccountError::Rejected {
                reason: AccountRejectReason::LinkInvalid,
            }
        );
    }
}

#[test]
fn a_session_stored_by_an_older_build_is_read_in_place_and_not_shown() {
    let f = fixture();
    store_session(&f);
    let before = f.backend.text(SESSION_ACCOUNT);
    let view = f.account_client_with(|config| config).status();
    assert!(view.signed_in, "{view:?}");
    assert_eq!(view.email.as_deref(), Some(OWNER_EMAIL));
    assert_eq!(f.backend.text(SESSION_ACCOUNT), before);
    let shown = format!("{view:?} {}", serde_json::to_string(&view).unwrap());
    assert!(!shown.contains(TOKEN));
}

#[test]
fn an_unreadable_session_item_is_signed_out_and_a_sign_out_clears_it() {
    let f = fixture();
    let account = f.account_client_with(|config| config);
    // A stored token over 16 KiB is refused unread.
    let oversized = format!(r#"{{"token":"{}"}}"#, "x".repeat(16 * 1024 + 1));
    for junk in [
        "not json",
        "[]",
        r#"{"rkv":9,"revision":"r","state":"active","token":"T"}"#,
        &oversized,
    ] {
        f.backend.put_text(SESSION_ACCOUNT, junk);
        assert_eq!(account.status(), signed_out());
        assert_eq!(
            account.list_devices().unwrap_err(),
            AccountError::NotSignedIn
        );
    }
    account.sign_out().unwrap();
    let item: serde_json::Value =
        serde_json::from_str(&f.backend.text(SESSION_ACCOUNT).unwrap()).unwrap();
    assert_eq!(item["state"], "tombstone");
}

#[test]
fn a_held_account_lock_is_busy_and_bounded_not_a_hang() {
    let f = fixture();
    store_session(&f);
    let account = f.account_client_with(|c| {
        c.with_waits(Duration::from_millis(80), Duration::from_millis(40))
    });
    assert!(account.status().signed_in);

    let held = CrossProcessLock::try_acquire(f.account_lock_path())
        .unwrap()
        .unwrap();
    let started = Instant::now();
    // Status shows the last view this process saw, marked busy.
    let during = account.status();
    assert!(during.busy && during.signed_in, "{during:?}");
    assert_eq!(account.sign_out().unwrap_err(), AccountError::Busy);
    assert_eq!(
        account.complete_sign_in(code()).unwrap_err(),
        AccountError::Busy
    );
    assert_eq!(account.list_devices().unwrap_err(), AccountError::Busy);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the waits are bounded"
    );
    drop(held);
    let after = account.status();
    assert!(!after.busy && after.signed_in, "{after:?}");
}

#[test]
fn a_disabled_account_client_refuses_every_operation() {
    let license = LicenseClient::new(LicenseSetup::Disabled, Arc::new(FixedDevice)).unwrap();
    let account = AccountSessionClient::disabled(license);
    assert!(account.is_disabled());
    assert_eq!(account.status(), signed_out());
    assert_eq!(account.refresh().unwrap_err(), AccountError::Unconfigured);
    assert_eq!(
        account.request_sign_in("a@b.co").unwrap_err(),
        AccountError::Unconfigured
    );
    assert_eq!(
        account.complete_sign_in(code()).unwrap_err(),
        AccountError::Unconfigured
    );
    assert_eq!(account.sign_out().unwrap_err(), AccountError::Unconfigured);
    assert_eq!(
        account.list_devices().unwrap_err(),
        AccountError::Unconfigured
    );
    assert_eq!(
        account
            .delete_account(DeleteAccountConfirmation::confirmed_by_user())
            .unwrap_err(),
        AccountError::Unconfigured
    );
    // The link codes are licence operations: a disabled licence says so.
    assert_eq!(
        account.request_link().unwrap_err(),
        LicenseError::Unconfigured
    );
    assert_eq!(
        account.redeem_link("LINK-1234", None).unwrap_err(),
        LicenseError::Unconfigured
    );
}
