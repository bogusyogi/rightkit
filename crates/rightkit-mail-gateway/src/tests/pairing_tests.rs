//! Pairing and the audit page as the app's Settings use them.

use super::*;
use crate::audit::{self, Entry};
use crate::pairing::{self, KeyStore, MAX_PAGE};
use crate::registry::Verified;

/// In-memory stand-in for the OS credential store.
struct FakeKeys {
    key: Mutex<Option<String>>,
    fail_store: AtomicBool,
}

impl FakeKeys {
    fn new() -> Self {
        FakeKeys {
            key: Mutex::new(None),
            fail_store: AtomicBool::new(false),
        }
    }
    fn stored(&self) -> Option<String> {
        self.key.lock().unwrap().clone()
    }
}

impl KeyStore for FakeKeys {
    fn store(&self, key: &str) -> Result<(), String> {
        if self.fail_store.load(Ordering::SeqCst) {
            return Err("boom".into());
        }
        *self.key.lock().unwrap() = Some(key.to_string());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        *self.key.lock().unwrap() = None;
        Ok(())
    }
}

fn accounts() -> TestAccess {
    let acc = TestAccess::new();
    acc.raw(|c| {
        db::upsert_account(c, ALLOWED).unwrap();
        db::upsert_account(c, OTHER).unwrap();
    });
    acc
}

fn names(acc: &TestAccess) -> Vec<(String, bool)> {
    acc.raw(|c| pairing::list(c).unwrap())
        .into_iter()
        .map(|a| (a.name, a.revoked_at.is_some()))
        .collect()
}

#[test]
fn pair_stores_a_working_key_and_returns_only_the_row() {
    let acc = accounts();
    let keys = FakeKeys::new();
    let view = acc.raw(|c| pairing::pair(c, &keys, "bot", &[ALLOWED.to_string()]).unwrap());
    assert_eq!(view.profile, "read_only");
    assert_eq!(view.scopes, vec![ALLOWED.to_string()]);
    assert!(view.revoked_at.is_none());
    let key = keys.stored().expect("key stored");
    let hash = registry::hash_key(&key);
    let shown = format!("{view:?}");
    assert!(!shown.contains(&key) && !shown.contains(&hash));
    let v = acc.raw(|c| registry::verify_key(c, &key).unwrap());
    assert!(matches!(v, Verified::Agent(a) if a.id == view.id));
}

#[test]
fn pair_then_revoke_leaves_no_active_agent_and_no_key() {
    let acc = accounts();
    let keys = FakeKeys::new();
    let view = acc.raw(|c| pairing::pair(c, &keys, "bot", &[ALLOWED.to_string()]).unwrap());
    let key = keys.stored().unwrap();
    acc.raw(|c| pairing::revoke_agent(c, &keys, &view.id).unwrap());
    assert!(keys.stored().is_none());
    assert_eq!(names(&acc), vec![("bot".to_string(), true)]);
    let v = acc.raw(|c| registry::verify_key(c, &key).unwrap());
    assert!(matches!(v, Verified::Revoked { .. }));
    // Revoking again is harmless and an unknown id is refused.
    acc.raw(|c| pairing::revoke_agent(c, &keys, &view.id).unwrap());
    assert!(acc
        .raw(|c| pairing::revoke_agent(c, &keys, "nobody"))
        .is_err());
}

#[test]
fn pairing_twice_revokes_the_first_and_replaces_the_key() {
    let acc = accounts();
    let keys = FakeKeys::new();
    let first = acc.raw(|c| pairing::pair(c, &keys, "one", &[ALLOWED.to_string()]).unwrap());
    let key1 = keys.stored().unwrap();
    let second = acc.raw(|c| pairing::pair(c, &keys, "two", &[OTHER.to_string()]).unwrap());
    let key2 = keys.stored().unwrap();
    assert_ne!(key1, key2);
    assert_ne!(first.id, second.id);
    assert_eq!(
        names(&acc),
        vec![("one".to_string(), true), ("two".to_string(), false)]
    );
    let v1 = acc.raw(|c| registry::verify_key(c, &key1).unwrap());
    assert!(matches!(v1, Verified::Revoked { .. }));
    let v2 = acc.raw(|c| registry::verify_key(c, &key2).unwrap());
    assert!(matches!(v2, Verified::Agent(a) if a.id == second.id));
}

#[test]
fn failed_key_store_write_revokes_the_new_row_and_keeps_the_old_agent() {
    let acc = accounts();
    let keys = FakeKeys::new();
    acc.raw(|c| pairing::pair(c, &keys, "one", &[ALLOWED.to_string()]).unwrap());
    let key1 = keys.stored().unwrap();
    keys.fail_store.store(true, Ordering::SeqCst);
    let r = acc.raw(|c| pairing::pair(c, &keys, "two", &[ALLOWED.to_string()]));
    let msg = r.unwrap_err();
    assert!(!msg.contains(&key1));
    assert_eq!(keys.stored().as_deref(), Some(key1.as_str()));
    assert_eq!(
        names(&acc),
        vec![("one".to_string(), false), ("two".to_string(), true)]
    );
}

#[test]
fn pair_rejects_bad_input_without_leaving_an_active_agent() {
    let acc = accounts();
    let keys = FakeKeys::new();
    assert!(acc.raw(|c| pairing::pair(c, &keys, "bot", &[])).is_err());
    assert!(acc
        .raw(|c| pairing::pair(c, &keys, "  ", &[ALLOWED.to_string()]))
        .is_err());
    // An account the app does not have cannot be granted.
    let r = acc.raw(|c| pairing::pair(c, &keys, "bot", &["ghost@example.com".to_string()]));
    assert!(r.is_err());
    assert!(keys.stored().is_none());
    assert!(names(&acc).iter().all(|(_, revoked)| *revoked));
}

fn seed_audit(acc: &TestAccess, n: usize) {
    acc.raw(|c| {
        for i in 0..n {
            audit::record(
                c,
                &Entry {
                    agent_name: Some("bot"),
                    scope: Some(ALLOWED),
                    method: "search",
                    outcome: "ok",
                    detail: Some(&format!("n{i}")),
                    ..Entry::default()
                },
            )
            .unwrap();
        }
    });
}

#[test]
fn audit_pages_newest_first_without_gaps_or_repeats() {
    let acc = accounts();
    seed_audit(&acc, 7);
    let p1 = acc.raw(|c| pairing::audit_page(c, Some(3), None).unwrap());
    assert_eq!(p1.len(), 3);
    assert!(p1.windows(2).all(|w| w[0].id > w[1].id));
    assert_eq!(p1[0].detail.as_deref(), Some("n6"));
    let p2 = acc.raw(|c| pairing::audit_page(c, Some(3), Some(p1[2].id)).unwrap());
    let p3 = acc.raw(|c| pairing::audit_page(c, Some(3), Some(p2[2].id)).unwrap());
    assert_eq!((p2.len(), p3.len()), (3, 1));
    let all: Vec<i64> = p1.iter().chain(&p2).chain(&p3).map(|r| r.id).collect();
    assert_eq!(all.len(), 7);
    assert!(all.windows(2).all(|w| w[0] > w[1]));
    assert_eq!(p1[0].agent_name.as_deref(), Some("bot"));
}

#[test]
fn audit_page_size_is_capped_and_defaulted() {
    let acc = accounts();
    seed_audit(&acc, MAX_PAGE + 5);
    let len =
        |limit: Option<usize>| acc.raw(|c| pairing::audit_page(c, limit, None).unwrap().len());
    assert_eq!(len(Some(10_000)), MAX_PAGE);
    assert_eq!(len(None), pairing::DEFAULT_PAGE);
    assert_eq!(len(Some(0)), 1);
}

#[test]
fn settings_can_set_the_three_profiles_and_nothing_else() {
    let acc = accounts();
    let keys = FakeKeys::new();
    let id = acc.raw(|c| {
        pairing::pair(c, &keys, "bot", &[ALLOWED.to_string()])
            .unwrap()
            .id
    });
    let set = |p: &str| acc.raw(|c| pairing::set_profile(c, &id, p));
    assert_eq!(set("draft").unwrap().profile, "draft");
    assert_eq!(set("read-only").unwrap().profile, "read_only");
    for other in ["admin", "", "send", "SEND_WITH_APPROVAL"] {
        assert!(set(other).is_err(), "{other}");
    }
    assert_eq!(
        set("send-with-approval").unwrap().profile,
        "send_with_approval"
    );
    assert_eq!(
        set("send_with_approval").unwrap().profile,
        "send_with_approval"
    );
    assert_eq!(set("read_only").unwrap().profile, "read_only");
    assert_eq!(
        acc.raw(|c| pairing::list(c).unwrap())[0].profile,
        "read_only"
    );
    assert!(acc
        .raw(|c| pairing::set_profile(c, "nope", "draft"))
        .is_err());
    acc.raw(|c| registry::revoke(c, &id).unwrap());
    assert!(set("draft").is_err(), "revoked agents are fixed");
    let rows: i64 = acc.raw(|c| {
        c.query_row("SELECT COUNT(*) FROM agent_audit", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(rows, 0, "commands add no audit rows");
}
