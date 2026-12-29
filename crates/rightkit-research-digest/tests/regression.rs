use std::collections::BTreeMap;
use std::sync::Mutex;

use rightkit_content_plan::calendar::{
    self, ApprovalWrite, BriefRow, CalendarStore, FailureResolution, StateWrite,
    PLACEHOLDER_CAPTION_PREFIX,
};
use rightkit_content_plan::protocol::calendar::CalendarEntry;
use rightkit_research_digest::protocol::{DigestApplication, DigestRecord, DigestSlotReservation};
use rightkit_research_digest::{DigestConfig, DigestStore, Digests, Fail};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};
use serde_json::json;

#[derive(Default)]
struct State {
    briefs: BTreeMap<(ScopeKey, String), Vec<BriefRow>>,
    entries: BTreeMap<(ScopeKey, String), CalendarEntry>,
    digests: BTreeMap<(ScopeKey, String), DigestRecord>,
    applications: Vec<(ScopeKey, DigestApplication)>,
    reservations: Vec<(ScopeKey, DigestSlotReservation)>,
}

type ScopeKey = (String, String, String);

fn sk(scope: &Scope) -> ScopeKey {
    (
        scope.venture.clone(),
        scope.channel.clone(),
        scope.account.clone(),
    )
}

struct MemoryDigestStore {
    known_scope: Scope,
    state: Mutex<State>,
}

impl MemoryDigestStore {
    fn new(known_scope: Scope) -> Self {
        Self {
            known_scope,
            state: Mutex::new(State::default()),
        }
    }
}

impl ChannelLookup for MemoryDigestStore {
    fn channel_known(
        &self,
        venture: &str,
        channel: &str,
        account: Option<&str>,
    ) -> Result<bool, Fail> {
        Ok(self.known_scope.venture == venture
            && self.known_scope.channel == channel
            && account.is_none_or(|a| self.known_scope.account == a))
    }
}

impl WriteTxn for MemoryDigestStore {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        body()
    }
}

impl CalendarStore for MemoryDigestStore {
    fn brief(
        &self,
        scope: &Scope,
        brief_id: &str,
        revision: Option<i64>,
    ) -> Result<Option<BriefRow>, Fail> {
        let guard = self.state.lock().expect("state lock");
        let Some(rows) = guard.briefs.get(&(sk(scope), brief_id.to_string())) else {
            return Ok(None);
        };
        let found = match revision {
            Some(rev) => rows.iter().find(|r| r.revision == rev).cloned(),
            None => rows.last().cloned(),
        };
        Ok(found)
    }

    fn insert_brief(&self, scope: &Scope, brief_id: &str, brief: &BriefRow) -> Result<(), Fail> {
        let mut guard = self.state.lock().expect("state lock");
        guard
            .briefs
            .entry((sk(scope), brief_id.to_string()))
            .or_default()
            .push(brief.clone());
        Ok(())
    }

    fn load_entry(&self, scope: &Scope, entry_id: &str) -> Result<Option<CalendarEntry>, Fail> {
        let guard = self.state.lock().expect("state lock");
        Ok(guard
            .entries
            .get(&(sk(scope), entry_id.to_string()))
            .cloned())
    }

    fn insert_entry(&self, entry: &CalendarEntry) -> Result<(), Fail> {
        let mut guard = self.state.lock().expect("state lock");
        guard
            .entries
            .insert((sk(&entry.scope), entry.entry_id.clone()), entry.clone());
        Ok(())
    }

    fn update_entry(&self, entry: &CalendarEntry, expected_revision: i64) -> Result<bool, Fail> {
        let mut guard = self.state.lock().expect("state lock");
        let key = (sk(&entry.scope), entry.entry_id.clone());
        let Some(cur) = guard.entries.get_mut(&key) else {
            return Ok(false);
        };
        if cur.revision != expected_revision {
            return Ok(false);
        }
        *cur = entry.clone();
        Ok(true)
    }

    fn write_approval(&self, write: &ApprovalWrite<'_>) -> Result<(), Fail> {
        let mut guard = self.state.lock().expect("state lock");
        if let Some(cur) = guard
            .entries
            .get_mut(&(sk(write.scope), write.entry_id.to_string()))
        {
            if cur.revision == write.expected_revision {
                cur.approval_state = write.approval_state.to_string();
                cur.approved_entry_revision = write.approved_entry_revision;
                cur.approved_by = write.approved_by.map(str::to_string);
                cur.policy_revision = write.policy_revision;
                cur.rejection_reason = write.rejection_reason.map(str::to_string);
                cur.updated_at = write.updated_at.to_string();
            }
        }
        Ok(())
    }

    fn write_state(&self, write: &StateWrite<'_>) -> Result<bool, Fail> {
        let mut guard = self.state.lock().expect("state lock");
        let Some(cur) = guard
            .entries
            .get_mut(&(sk(write.scope), write.entry_id.to_string()))
        else {
            return Ok(false);
        };
        if cur.revision != write.expected_revision {
            return Ok(false);
        }
        cur.state = write.state.to_string();
        cur.paused_from = write.paused_from.map(str::to_string);
        cur.revision = write.new_revision;
        cur.updated_at = write.updated_at.to_string();
        Ok(true)
    }

    fn list_entries(
        &self,
        scope: &Scope,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<Vec<CalendarEntry>, Fail> {
        let guard = self.state.lock().expect("state lock");
        let key = sk(scope);
        let mut out: Vec<CalendarEntry> = guard
            .entries
            .iter()
            .filter(|((k, _), e)| {
                *k == key
                    && from.is_none_or(|f| e.scheduled_at.as_str() >= f)
                    && to.is_none_or(|t| e.scheduled_at.as_str() < t)
            })
            .map(|(_, e)| e.clone())
            .collect();
        out.sort_by(|a, b| {
            a.scheduled_at
                .cmp(&b.scheduled_at)
                .then_with(|| a.entry_id.cmp(&b.entry_id))
        });
        Ok(out)
    }

    fn spacing_candidates(
        &self,
        _entry: &CalendarEntry,
        _lower: &str,
        _upper: &str,
    ) -> Result<Vec<(String, String)>, Fail> {
        Ok(Vec::new())
    }

    fn put_resolution(&self, _resolution: &FailureResolution<'_>) -> Result<(), Fail> {
        Ok(())
    }
}

impl DigestStore for MemoryDigestStore {
    fn digest(&self, scope: &Scope, digest_id: &str) -> Result<Option<DigestRecord>, Fail> {
        let guard = self.state.lock().expect("state lock");
        Ok(guard
            .digests
            .get(&(sk(scope), digest_id.to_string()))
            .cloned())
    }

    fn entry_times(&self, scope: &Scope) -> Result<Vec<(String, String)>, Fail> {
        let guard = self.state.lock().expect("state lock");
        let key = sk(scope);
        Ok(guard
            .entries
            .iter()
            .filter(|((k, _), _)| *k == key)
            .map(|(_, e)| (e.entry_id.clone(), e.scheduled_at.clone()))
            .collect())
    }

    fn digests(&self, scope: &Scope) -> Result<Vec<DigestRecord>, Fail> {
        let guard = self.state.lock().expect("state lock");
        let key = sk(scope);
        let mut out: Vec<DigestRecord> = guard
            .digests
            .iter()
            .filter(|((k, _), _)| *k == key)
            .map(|(_, d)| d.clone())
            .collect();
        out.sort_by(|a, b| {
            a.digest_date
                .cmp(&b.digest_date)
                .then_with(|| a.digest_id.cmp(&b.digest_id))
        });
        Ok(out)
    }

    fn insert_digest(&self, digest: &DigestRecord) -> Result<(), Fail> {
        let mut guard = self.state.lock().expect("state lock");
        guard.digests.insert(
            (sk(&digest.scope), digest.digest_id.clone()),
            digest.clone(),
        );
        Ok(())
    }

    fn applications(&self, scope: &Scope, digest_id: &str) -> Result<Vec<DigestApplication>, Fail> {
        let guard = self.state.lock().expect("state lock");
        let key = sk(scope);
        let mut out: Vec<DigestApplication> = guard
            .applications
            .iter()
            .filter(|(k, a)| *k == key && a.digest_id == digest_id)
            .map(|(_, a)| a.clone())
            .collect();
        out.sort_by(|a, b| {
            a.applied_at
                .cmp(&b.applied_at)
                .then_with(|| a.digest_entry_id.cmp(&b.digest_entry_id))
        });
        Ok(out)
    }

    fn insert_application(
        &self,
        scope: &Scope,
        application: &DigestApplication,
    ) -> Result<bool, Fail> {
        let mut guard = self.state.lock().expect("state lock");
        let key = sk(scope);
        let clashes = guard.applications.iter().any(|(k, a)| {
            *k == key
                && ((a.digest_id == application.digest_id
                    && a.digest_entry_id == application.digest_entry_id)
                    || a.entry_id == application.entry_id)
        });
        if clashes {
            return Ok(false);
        }
        guard.applications.push((key, application.clone()));
        Ok(true)
    }

    fn insert_reservation(
        &self,
        scope: &Scope,
        reservation: &DigestSlotReservation,
    ) -> Result<(), Fail> {
        let mut guard = self.state.lock().expect("state lock");
        let key = sk(scope);
        if !guard
            .reservations
            .iter()
            .any(|(k, r)| *k == key && r.scheduled_at == reservation.scheduled_at)
        {
            guard.reservations.push((key, reservation.clone()));
        }
        Ok(())
    }

    fn delete_reservation(
        &self,
        scope: &Scope,
        digest_id: &str,
        digest_entry_id: &str,
    ) -> Result<bool, Fail> {
        let mut guard = self.state.lock().expect("state lock");
        let key = sk(scope);
        let before = guard.reservations.len();
        guard.reservations.retain(|(k, r)| {
            !(*k == key && r.digest_id == digest_id && r.digest_entry_id == digest_entry_id)
        });
        Ok(guard.reservations.len() != before)
    }

    fn reservations(
        &self,
        scope: &Scope,
        digest_id: Option<&str>,
    ) -> Result<Vec<DigestSlotReservation>, Fail> {
        let guard = self.state.lock().expect("state lock");
        let key = sk(scope);
        let mut out: Vec<DigestSlotReservation> = guard
            .reservations
            .iter()
            .filter(|(k, r)| *k == key && digest_id.is_none_or(|id| r.digest_id == id))
            .map(|(_, r)| r.clone())
            .collect();
        out.sort_by(|a, b| {
            a.scheduled_at
                .cmp(&b.scheduled_at)
                .then_with(|| a.digest_entry_id.cmp(&b.digest_entry_id))
        });
        Ok(out)
    }
}

fn scope() -> Scope {
    Scope {
        venture: "v1".into(),
        channel: "ch1".into(),
        account: "acct1".into(),
    }
}

fn config() -> DigestConfig<'static> {
    DigestConfig {
        label: "Research digest",
        brief_type: "research_digest",
    }
}

#[test]
fn put_validates_entries_sources_immutability_and_idempotency() {
    let sc = scope();
    let store = MemoryDigestStore::new(sc.clone());
    let digests = Digests::new(&store, config());

    let missing_source = digests
        .put(json!({
            "scope": sc,
            "digest_id": "d_01",
            "digest_date": "2026-12-01",
            "now": "2026-12-01T10:00:00Z",
            "entries": [{
                "entry_id": "e1",
                "topic": "Topic",
                "finding": "Finding",
                "fetched_on": "2026-12-01",
                "platform": "instagram",
                "format": "reel"
            }]
        }))
        .expect_err("missing source must fail");
    assert_eq!(missing_source.0, "bad_input");
    assert!(missing_source.1.contains("e1"));

    let zero_line = digests
        .put(json!({
            "scope": sc,
            "digest_id": "d_01",
            "digest_date": "2026-12-01",
            "now": "2026-12-01T10:00:00Z",
            "entries": [{
                "entry_id": "e1",
                "topic": "Topic",
                "finding": "Finding",
                "source": "notes.md:0",
                "fetched_on": "2026-12-01",
                "platform": "instagram",
                "format": "reel"
            }]
        }))
        .expect_err("line 0 source must fail");
    assert_eq!(zero_line.0, "bad_input");

    let valid_input = json!({
        "scope": sc,
        "digest_id": "d_01",
        "digest_date": "2026-12-01",
        "now": "2026-12-01T10:00:00Z",
        "entries": [
            {
                "entry_id": "e1",
                "topic": "Hook pacing",
                "finding": "First 2s visual change improves hold.",
                "source": "https://example.com/study-1",
                "fetched_on": "2026-12-01",
                "platform": "instagram",
                "format": "reel"
            },
            {
                "entry_id": "e2",
                "topic": "Caption length",
                "finding": "Concise captions outperform walls of text.",
                "source": "research/notes.md:42",
                "fetched_on": "2026-12-01",
                "platform": "youtube",
                "format": "short"
            }
        ]
    });

    let first = digests.put(valid_input.clone()).expect("first put");
    assert_eq!(first["unchanged"], false);
    assert_eq!(first["entry_count"], 2);

    let replay = digests.put(valid_input).expect("identical replay");
    assert_eq!(replay["unchanged"], true);

    let mismatch = digests
        .put(json!({
            "scope": sc,
            "digest_id": "d_01",
            "digest_date": "2026-12-01",
            "now": "2026-12-01T11:00:00Z",
            "entries": [{
                "entry_id": "e1",
                "topic": "Altered topic",
                "finding": "Changed",
                "source": "https://example.com/study-1",
                "fetched_on": "2026-12-01",
                "platform": "instagram",
                "format": "reel"
            }]
        }))
        .expect_err("mutating existing digest must fail");
    assert_eq!(mismatch.0, "digest_mismatch");

    let fetched = digests
        .get(json!({"scope": sc, "digest_id": "d_01"}))
        .expect("get stored digest");
    assert_eq!(fetched["entries"].as_array().expect("entries").len(), 2);
}

#[test]
fn plan_apply_replay_and_release_preserve_slots_and_placeholder_drafts() {
    let sc = scope();
    let store = MemoryDigestStore::new(sc.clone());
    let digests = Digests::new(&store, config());

    digests
        .put(json!({
            "scope": sc,
            "digest_id": "wk49",
            "digest_date": "2026-12-01",
            "now": "2026-12-01T08:00:00Z",
            "entries": [
                {
                    "entry_id": "e1",
                    "topic": "Topic one",
                    "finding": "Finding one",
                    "source": "https://example.com/1",
                    "fetched_on": "2026-12-01",
                    "platform": "instagram",
                    "format": "reel"
                },
                {
                    "entry_id": "e2",
                    "topic": "Topic two",
                    "finding": "Finding two",
                    "source": "notes.md:12",
                    "fetched_on": "2026-12-01",
                    "platform": "instagram",
                    "format": "reel"
                }
            ]
        }))
        .expect("put digest");

    // Slot outside the 7-day window starting 2026-12-01 is rejected before any write.
    let outside = digests
        .plan(json!({
            "scope": sc,
            "digest_id": "wk49",
            "week_start": "2026-12-01",
            "slots": [
                {"timezone": "UTC", "local_time": "2026-12-08T09:00"}
            ]
        }))
        .expect_err("slot on day 8 must fail");
    assert_eq!(outside.0, "bad_input");

    // Duplicate slot instants collapse to one free slot, leaving e2 unplaced.
    let plan_1 = digests
        .plan(json!({
            "scope": sc,
            "digest_id": "wk49",
            "week_start": "2026-12-01",
            "slots": [
                {"timezone": "UTC", "local_time": "2026-12-02T09:00"},
                {"timezone": "UTC", "local_time": "2026-12-02T09:00"}
            ]
        }))
        .expect("plan with one unique slot");
    assert_eq!(plan_1["items"].as_array().expect("items").len(), 1);
    assert_eq!(plan_1["items"][0]["digest_entry_id"], "e1");
    assert_eq!(plan_1["unplaced"], json!(["e2"]));

    // Apply e1 onto 2026-12-02T09:00Z; verify placeholder caption blocks approval.
    let apply_1 = digests
        .apply(json!({
            "scope": sc,
            "digest_id": "wk49",
            "week_start": "2026-12-01",
            "slots": [
                {"timezone": "UTC", "local_time": "2026-12-02T09:00"}
            ],
            "now": "2026-12-01T09:00:00Z"
        }))
        .expect("apply first entry");
    assert_eq!(apply_1["diff"].as_array().expect("diff").len(), 1);
    assert_eq!(apply_1["unplaced"], json!(["e2"]));
    let created_entry_id = apply_1["diff"][0]["entry_id"]
        .as_str()
        .expect("entry_id")
        .to_string();
    let stored_entry = store
        .load_entry(&sc, &created_entry_id)
        .expect("load entry")
        .expect("entry exists");
    assert!(stored_entry.caption.starts_with(PLACEHOLDER_CAPTION_PREFIX));

    // Replaying apply with the same single slot creates nothing new.
    let apply_replay = digests
        .apply(json!({
            "scope": sc,
            "digest_id": "wk49",
            "week_start": "2026-12-01",
            "slots": [
                {"timezone": "UTC", "local_time": "2026-12-02T09:00"}
            ],
            "now": "2026-12-01T09:05:00Z"
        }))
        .expect("replay apply");
    assert!(apply_replay["diff"].as_array().expect("diff").is_empty());
    assert_eq!(
        apply_replay["already_applied"]
            .as_array()
            .expect("already_applied")
            .len(),
        1
    );

    // Release frees the reservation (idempotently) without deleting the calendar entry.
    let rel_1 = digests
        .release(json!({
            "scope": sc,
            "digest_id": "wk49",
            "digest_entry_id": "e1"
        }))
        .expect("release reservation");
    assert_eq!(rel_1["released"], true);
    let rel_2 = digests
        .release(json!({
            "scope": sc,
            "digest_id": "wk49",
            "digest_entry_id": "e1"
        }))
        .expect("second release is false");
    assert_eq!(rel_2["released"], false);
    assert!(
        store
            .load_entry(&sc, &created_entry_id)
            .expect("load after release")
            .is_some(),
        "release must leave calendar entry untouched"
    );

    let reserved = digests
        .reserved(json!({"scope": sc, "digest_id": "wk49"}))
        .expect("reserved list");
    assert!(reserved["reservations"]
        .as_array()
        .expect("reservations")
        .is_empty());

    let applied = digests
        .applied(json!({"scope": sc, "digest_id": "wk49"}))
        .expect("applied list");
    assert_eq!(
        applied["applications"]
            .as_array()
            .expect("applications")
            .len(),
        1
    );

    // Draft with placeholder caption cannot be approved through calendar::calendar_approve.
    let approve_err = calendar::calendar_approve(
        &store,
        json!({
            "scope": sc,
            "entry_id": created_entry_id,
            "expected_revision": 1,
            "approved_by": "adrian",
            "policy_revision": 1,
            "now": "2026-12-01T10:00:00Z"
        }),
    )
    .expect_err("placeholder draft caption must be refused by calendar.approve");
    assert_eq!(approve_err.0, "placeholder_caption");
}
