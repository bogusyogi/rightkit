#![cfg(feature = "engine-gate")]
//! A headless engine gate: the shell app's persisted cache and no bearer token. No request is
//! sent, and the base URL is under the reserved `.invalid` domain.

use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::sync::Arc;

use rightkit_license::{
    DenyReason, Enforcement, EngineGate, MemorySubjectCache, SubjectCacheStore,
    SubjectEntitlementConfig, SubjectEntitlementSource, TokenError, Verdict, EXIT_DENIED,
    SUBJECT_OFFLINE_GRACE_SECS,
};

const APP: &str = "cutright";
/// 2026-10-16T00:00:00Z
const T0: i64 = 1_792_108_800;
const DAY: i64 = 86_400;

fn cache(expires_at: Option<i64>) -> Arc<MemorySubjectCache> {
    let store = Arc::new(MemorySubjectCache::new());
    let record = serde_json::json!({
        "v": 1,
        "entitlement": {
            "app": APP, "pro": true, "source": "license",
            "expires_at": expires_at, "checked_at": T0,
        },
        "fetched_at": T0,
    });
    store.save(&record.to_string());
    store
}

fn gate(store: Arc<MemorySubjectCache>, clock: &Arc<AtomicI64>) -> EngineGate {
    let clock = clock.clone();
    let config = SubjectEntitlementConfig::new("https://entitlements.invalid", APP);
    let source = SubjectEntitlementSource::new(config, |_: bool| -> Result<String, TokenError> {
        Err(TokenError::new("no signed-in account"))
    })
    .with_store(store)
    .with_clock(move || clock.load(SeqCst));
    EngineGate::new(source, Enforcement::Enforce)
}

#[test]
fn a_stale_cache_and_no_token_gets_grace_until_it_ends() {
    let clock = Arc::new(AtomicI64::new(T0 + 2 * DAY));
    let gate = gate(cache(None), &clock);
    let outcome = gate.check();
    assert!(
        matches!(outcome.verdict, Verdict::Grace { .. }),
        "{outcome}"
    );
    assert!(outcome.permits() && outcome.must_report());
    clock.store(T0 + SUBJECT_OFFLINE_GRACE_SECS, SeqCst);
    let outcome = gate.check();
    assert!(matches!(
        outcome.verdict,
        Verdict::Denied(DenyReason::SignedOut(_))
    ));
    assert_eq!(outcome.exit_code(), EXIT_DENIED);
}

#[test]
fn no_cache_and_no_token_is_signed_out_online_and_offline() {
    let clock = Arc::new(AtomicI64::new(T0));
    let gate = gate(Arc::new(MemorySubjectCache::new()), &clock);
    for outcome in [gate.check(), gate.check_offline()] {
        assert!(matches!(
            outcome.verdict,
            Verdict::Denied(DenyReason::SignedOut(_))
        ));
        assert!(!outcome.permits());
    }
}

#[test]
fn a_lapsed_cache_and_no_token_is_still_denied() {
    let clock = Arc::new(AtomicI64::new(T0 + 2 * DAY));
    let outcome = gate(cache(Some(T0 + DAY)), &clock).check();
    assert_eq!(
        outcome.verdict,
        Verdict::Denied(DenyReason::Expired {
            expired_at: T0 + DAY
        })
    );
}
