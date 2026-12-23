#![cfg(feature = "subject-entitlement")]
//! The limits of a cached Google-subject entitlement. No request is sent: the token provider
//! fails or is never asked, and the base URL is under the reserved `.invalid` domain.

use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::sync::Arc;

use rightkit_license::{
    Freshness, MemorySubjectCache, SubjectCacheStore, SubjectEntitlementConfig,
    SubjectEntitlementError, SubjectEntitlementSource, TokenError, SUBJECT_OFFLINE_GRACE_SECS,
    SUBJECT_RECHECK_SECS,
};

const APP: &str = "heardright";
/// 2026-10-16T00:00:00Z
const T0: i64 = 1_792_108_800;
const DAY: i64 = 86_400;

/// A cache as left by a successful check at `T0`.
fn cache(app: &str, expires_at: Option<i64>) -> Arc<MemorySubjectCache> {
    let store = Arc::new(MemorySubjectCache::new());
    let record = serde_json::json!({
        "v": 1,
        "entitlement": {
            "app": app, "pro": true, "source": "license",
            "expires_at": expires_at, "checked_at": T0,
        },
        "fetched_at": T0,
    });
    store.save(&record.to_string());
    store
}

fn source(
    config: SubjectEntitlementConfig,
    store: &Arc<MemorySubjectCache>,
    clock: &Arc<AtomicI64>,
) -> SubjectEntitlementSource {
    let clock = clock.clone();
    SubjectEntitlementSource::new(config, |_: bool| -> Result<String, TokenError> {
        Err(TokenError::new("no signed-in account"))
    })
    .with_store(store.clone())
    .with_clock(move || clock.load(SeqCst))
}

fn config() -> SubjectEntitlementConfig {
    SubjectEntitlementConfig::new("https://entitlements.invalid", APP)
}

fn at(time: i64) -> Arc<AtomicI64> {
    Arc::new(AtomicI64::new(time))
}

#[test]
fn a_young_cache_serves_without_a_token_and_the_recheck_interval_is_clamped() {
    let mut long = config();
    long.recheck_interval_secs = 365 * DAY;
    let clock = at(T0 + SUBJECT_RECHECK_SECS - 1);
    let source = source(long, &cache(APP, None), &clock);
    let decision = source.entitlement().unwrap();
    assert!(decision.is_pro());
    assert_eq!(decision.freshness, Freshness::Cached);
    // A day later the service must be asked, whatever the configured interval says.
    clock.store(T0 + SUBJECT_RECHECK_SECS, SeqCst);
    assert!(matches!(
        source.entitlement(),
        Err(SubjectEntitlementError::Token(_))
    ));
}

#[test]
fn offline_grace_ends_seven_days_after_the_last_good_check() {
    let mut long = config();
    long.offline_grace_secs = 365 * DAY;
    let clock = at(T0 + SUBJECT_OFFLINE_GRACE_SECS - 1);
    let source = source(long, &cache(APP, None), &clock);
    let decision = source.cached_decision().unwrap();
    assert!(decision.is_pro());
    assert_eq!(
        decision.freshness,
        Freshness::OfflineGrace {
            grace_ends_at: T0 + SUBJECT_OFFLINE_GRACE_SECS
        }
    );
    clock.store(T0 + SUBJECT_OFFLINE_GRACE_SECS, SeqCst);
    assert!(source.cached_decision().is_none());
}

#[test]
fn a_lapsed_answer_is_never_pro_inside_the_recheck_interval_or_the_grace() {
    let source = source(config(), &cache(APP, Some(T0 + 10)), &at(T0 + 10));
    assert!(!source.cached_decision().unwrap().is_pro());
    assert!(!source.is_pro());
}

#[test]
fn a_rolled_back_clock_or_another_apps_cache_is_not_usable() {
    let rolled_back = source(config(), &cache(APP, None), &at(T0 - 1));
    assert!(rolled_back.cached_decision().is_none());
    assert!(!rolled_back.is_pro());
    let other = source(config(), &cache("cutright", None), &at(T0));
    assert!(other.cached_decision().is_none());
    assert!(!other.is_pro());
}

#[test]
fn invalidate_forgets_the_cache_in_memory_and_in_the_store() {
    let store = cache(APP, None);
    let source = source(config(), &store, &at(T0));
    assert!(source.is_pro());
    source.invalidate();
    assert!(source.cached_decision().is_none());
    assert!(store.load().is_none());
}
