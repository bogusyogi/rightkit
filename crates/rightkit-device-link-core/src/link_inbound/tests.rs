use std::sync::{Arc, Mutex};

use super::*;
use crate::link::{ReplayRecord, ReplayStore};
use crate::test_support::{identity, link, parsed, record, temp_dir};

const NOW: u64 = 1_000_000;

#[derive(Default)]
struct Journal {
    rows: Mutex<Vec<ReplayRecord>>,
    bodies: Mutex<Vec<Value>>,
}

impl Journal {
    fn keep(&self, entry: &ReplayEntry, outcome: ReplayOutcome) {
        self.rows.lock().unwrap().push(ReplayRecord {
            entry: entry.clone(),
            outcome,
        });
    }
}

impl ReplayStore for Journal {
    fn lookup(&self, request_id: &str) -> Result<Option<ReplayRecord>, LinkError> {
        let rows = self.rows.lock().unwrap();
        Ok(rows
            .iter()
            .find(|r| r.entry.request_id == request_id)
            .cloned())
    }
}

impl RequestJournal for Journal {
    fn record_refusal(&self, entry: &ReplayEntry, reason: &str) -> Result<(), JournalFailure> {
        let reason = reason.to_string();
        self.keep(entry, ReplayOutcome::Refused { reason });
        Ok(())
    }

    fn submit_request(
        &self,
        body: &Value,
        entry: &ReplayEntry,
    ) -> Result<Submitted, JournalFailure> {
        self.bodies.lock().unwrap().push(body.clone());
        let task_id = "task-1".to_string();
        self.keep(entry, ReplayOutcome::Accepted { task_id });
        Ok(Submitted::Accepted(json!({ "taskId": "task-1" })))
    }
}

struct Host {
    now: u64,
    journal: Arc<Journal>,
}

impl RequestHost for Host {
    fn now_ms(&self) -> u64 {
        self.now
    }

    fn journal(&self) -> Option<&dyn RequestJournal> {
        Some(&*self.journal)
    }

    fn kind(&self, name: &str) -> KindRule {
        KindRule {
            local_only: name == "local",
            effect_free: name == "note" || name == "owner",
            owner_paired_only: name == "owner",
        }
    }

    fn owner_paired(&self, _: &PairedDevice) -> bool {
        false
    }

    fn accepted(&self, _: &str, _: bool) {}

    fn refused(&self, _: &str, _: &str) {}
}

struct Fixture {
    link: DeviceLink,
    host: Host,
    peer: DeviceIdentity,
}

fn fixture(extra: Value) -> Fixture {
    let journal = Arc::new(Journal::default());
    let peer = identity(2);
    let link = link(
        &temp_dir(),
        identity(1),
        &[record(&peer, extra)],
        journal.clone(),
    );
    let host = Host { now: NOW, journal };
    Fixture { link, host, peer }
}

impl Fixture {
    /// What the peer sends: its record of this computer carries the shared pairing id.
    fn request(&self, signer: &DeviceIdentity, effect: EffectClass, kind: &str) -> Value {
        let pairing = format!("pairing-{}", self.peer.device_id());
        let own = parsed(&record(
            self.link.identity(),
            json!({ "pairing_id": pairing }),
        ));
        outgoing_request(signer, &own, effect, &json!({ "kind": kind }), NOW).unwrap()
    }

    fn deliver(&self, params: &Value) -> Result<Value, RequestError> {
        link_request(&self.link, params, &self.host, |id| {
            let registry = self.link.registry().map_err(RequestError::Link)?;
            registry
                .get(id)
                .cloned()
                .ok_or(RequestError::Link(LinkError::UnknownDevice))
        })
    }

    fn submitted(&self) -> usize {
        self.host.journal.bodies.lock().unwrap().len()
    }
}

fn reason(result: Result<Value, RequestError>) -> String {
    match result {
        Err(RequestError::Refused { code, .. }) => code,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_revoked_device_is_refused() {
    let state = json!({ "state": { "state": "revoked", "at_ms": 2, "by": "local" } });
    let f = fixture(state);
    let request = f.request(&f.peer, EffectClass::Reversible, "note");
    assert!(matches!(
        f.deliver(&request),
        Err(RequestError::Link(LinkError::Revoked))
    ));
    assert_eq!(f.submitted(), 0);
}

#[test]
fn nothing_is_authorized_when_the_connection_is_not_the_caller() {
    let f = fixture(json!({}));
    let request = f.request(&f.peer, EffectClass::Reversible, "note");
    let out: Result<Value, RequestError> = link_request(&f.link, &request, &f.host, |_| {
        Err(RequestError::Link(LinkError::NotAuthorized))
    });
    assert!(matches!(
        out,
        Err(RequestError::Link(LinkError::NotAuthorized))
    ));
    assert_eq!(f.submitted(), 0);
}

#[test]
fn another_key_cannot_sign_for_the_device() {
    let f = fixture(json!({}));
    let mut request = f.request(&identity(3), EffectClass::Reversible, "note");
    request["link_request"]["device_id"] = json!(f.peer.device_id());
    assert!(matches!(
        f.deliver(&request),
        Err(RequestError::Link(LinkError::SignatureInvalid))
    ));
    assert_eq!(f.submitted(), 0);
}

#[test]
fn an_expired_request_or_grant_is_refused() {
    let mut f = fixture(json!({}));
    let request = f.request(&f.peer, EffectClass::Reversible, "note");
    f.host.now = NOW + REQUEST_MAX_WINDOW_MS;
    assert!(matches!(
        f.deliver(&request),
        Err(RequestError::Link(LinkError::Expired))
    ));
    let f = fixture(json!({ "grants_expire_at_ms": NOW }));
    let request = f.request(&f.peer, EffectClass::Reversible, "note");
    assert!(matches!(
        f.deliver(&request),
        Err(RequestError::Link(LinkError::GrantExpired))
    ));
    assert_eq!(f.submitted(), 0);
}

#[test]
fn an_effect_needs_its_grant_and_its_approval() {
    let f = fixture(json!({ "grants": [] }));
    let request = f.request(&f.peer, EffectClass::Reversible, "note");
    assert!(matches!(
        f.deliver(&request),
        Err(RequestError::Link(LinkError::NotGranted))
    ));
    let f = fixture(json!({ "grants": ["spend"] }));
    let request = f.request(&f.peer, EffectClass::Spend, "note");
    assert_eq!(reason(f.deliver(&request)), "owner_approval_required");
    assert_eq!(f.submitted(), 0);
}

#[test]
fn a_replay_is_answered_once_and_a_revoke_still_applies() {
    let f = fixture(json!({}));
    let request = f.request(&f.peer, EffectClass::Reversible, "note");
    f.deliver(&request).unwrap();
    let again = f.deliver(&request).unwrap();
    assert_eq!(again["deduplicated"], json!(true));
    assert_eq!(f.submitted(), 1);

    f.host.journal.rows.lock().unwrap()[0].entry.body_sha256 = [0; 32];
    assert!(matches!(
        f.deliver(&request),
        Err(RequestError::Link(LinkError::Replay))
    ));

    f.link.revoke_local(&f.peer.device_id(), NOW).unwrap();
    assert!(matches!(
        f.deliver(&request),
        Err(RequestError::Link(LinkError::Revoked))
    ));
    assert_eq!(f.submitted(), 1);
}

#[test]
fn a_refused_request_stays_refused() {
    let f = fixture(json!({}));
    let mut request = f.request(&f.peer, EffectClass::Reversible, "note");
    let signed = request["payload"].clone();
    request["payload"] = json!({ "kind": "note", "extra": 1 });
    assert_eq!(reason(f.deliver(&request)), "args_hash_mismatch");
    request["payload"] = signed;
    assert_eq!(reason(f.deliver(&request)), "args_hash_mismatch");
    assert_eq!(f.submitted(), 0);
}

#[test]
fn kinds_a_paired_device_may_not_ask_for() {
    for (kind, code) in [
        ("local", "kind_local_only"),
        ("other", "kind_not_allowed"),
        ("owner", "kind_owner_paired_only"),
    ] {
        let f = fixture(json!({}));
        let request = f.request(&f.peer, EffectClass::Reversible, kind);
        assert_eq!(reason(f.deliver(&request)), code);
        assert_eq!(f.submitted(), 0);
    }
}

#[test]
fn nothing_is_signed_for_a_revoked_record() {
    let peer = identity(2);
    let state = json!({ "state": { "state": "revoked", "at_ms": 2, "by": "local" } });
    let gone = parsed(&record(&peer, state));
    let out = outgoing_request(
        &identity(1),
        &gone,
        EffectClass::Reversible,
        &json!({}),
        NOW,
    );
    assert!(matches!(out, Err(RequestError::Refused { code, .. }) if code == "revoked"));
}
