//! Outcome-level proofs: two devices converge through one shared zone, and
//! the offline / partial-failure / replay paths resume without loss.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use crate::memory::{MemoryBackend, MemoryStorage};
use rightkit_sync::*;

#[derive(Clone, Debug, PartialEq)]
struct Note {
    id: String,
    text: String,
    created: i64,
    updated: i64,
}

struct NoteMapper;
impl RecordMapper for NoteMapper {
    type Item = Note;
    fn record_type(&self) -> &str {
        "Note"
    }
    fn header(&self, n: &Note) -> ItemHeader {
        ItemHeader {
            id: n.id.clone(),
            created_at_ms: n.created,
            updated_at_ms: n.updated,
            origin_device: None,
        }
    }
    fn encode(&self, n: &Note, r: &mut RawRecord) {
        r.set("text", FieldValue::Text(n.text.clone()));
    }
    fn decode(&self, r: &RawRecord) -> Result<Note, String> {
        Ok(Note {
            id: r.text("id").ok_or("no id")?,
            text: r.text("text").ok_or("no text")?,
            created: r.date_ms("createdAt").ok_or("no createdAt")?,
            updated: r.date_ms("updatedAt").ok_or("no updatedAt")?,
        })
    }
}

#[derive(Default, Clone)]
struct Local(Arc<Mutex<BTreeMap<String, Note>>>);
impl Local {
    fn put(&self, id: &str, text: &str, created: i64, updated: i64) {
        self.0.lock().unwrap().insert(
            id.into(),
            Note {
                id: id.into(),
                text: text.into(),
                created,
                updated,
            },
        );
    }
    fn text(&self, id: &str) -> Option<String> {
        self.0.lock().unwrap().get(id).map(|n| n.text.clone())
    }
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}
impl LocalStore<Note> for Local {
    fn all(&self) -> SyncResult<Vec<Note>> {
        Ok(self.0.lock().unwrap().values().cloned().collect())
    }
    fn remove(&self, id: &str) -> SyncResult<()> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
    fn apply_remote(&self, items: &[Note]) -> SyncResult<Vec<ApplyOutcome>> {
        let mut m = self.0.lock().unwrap();
        for n in items {
            m.insert(n.id.clone(), n.clone());
        }
        Ok(items.iter().map(|_| ApplyOutcome::Applied).collect())
    }
}

struct TestClock(AtomicI64);
impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Device {
    local: Local,
    engine: SyncEngine<NoteMapper>,
    storage: MemoryStorage,
    clock: Arc<TestClock>,
}

fn device(backend: &MemoryBackend, infer: bool) -> Device {
    let local = Local::default();
    let storage = MemoryStorage::default();
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000)));
    let engine = build(backend, &local, &storage, &clock, infer);
    Device {
        local,
        engine,
        storage,
        clock,
    }
}

fn build(
    backend: &MemoryBackend,
    local: &Local,
    storage: &MemoryStorage,
    clock: &Arc<TestClock>,
    infer: bool,
) -> SyncEngine<NoteMapper> {
    SyncEngineBuilder::new(
        Arc::new(NoteMapper),
        Arc::new(backend.clone()),
        Arc::new(local.clone()),
        Box::new(storage.clone()),
    )
    .clock(clock.clone())
    .config(SyncConfig {
        infer_local_deletions: infer,
        ..SyncConfig::default()
    })
    .build()
    .unwrap()
}

impl Device {
    fn pass(&mut self) -> PassReport {
        let r = self.engine.run_pass();
        // Step past any backoff window so tests drive passes explicitly.
        self.clock.0.fetch_add(3_600_000, Ordering::SeqCst);
        r
    }
}

#[test]
fn two_devices_converge_edits_lww_and_tombstone_wins() {
    let zone = MemoryBackend::new();
    zone.set_page_size(2); // force multi-page delta fetches
    let (mut a, mut b) = (device(&zone, false), device(&zone, false));
    for i in 0..5 {
        a.local.put(&format!("n{i}"), "v1", 100 + i, 100 + i);
    }
    assert_eq!(a.pass().outcome, PassOutcome::Synced);
    assert_eq!(b.pass().downloaded, 5);
    assert_eq!(b.local.len(), 5);

    // Concurrent edit of n0: B newer than A. LWW picks B everywhere.
    a.local.put("n0", "from-a", 100, 500);
    b.local.put("n0", "from-b", 100, 600);
    a.pass();
    b.pass();
    a.pass();
    assert_eq!(a.local.text("n0").as_deref(), Some("from-b"));
    assert_eq!(b.local.text("n0").as_deref(), Some("from-b"));

    // A deletes n1 while B concurrently edits it: tombstone wins on both,
    // and B must not re-upload it.
    a.local.0.lock().unwrap().remove("n1");
    a.engine.note_deleted("n1").unwrap();
    b.local.put("n1", "late-edit", 101, 9_999);
    a.pass();
    let before = zone.saved_records();
    b.pass();
    assert!(b.local.text("n1").is_none());
    assert_eq!(
        zone.saved_records(),
        before,
        "blocked id must not be re-uploaded"
    );
    let tomb = zone.record("n1").unwrap();
    assert!(tomb.date_ms("deletedAt").is_some());
    assert!(tomb.get("text").is_none(), "tombstone clears content");
    assert_eq!(a.pass().outcome, PassOutcome::Synced);
}

#[test]
fn offline_queue_partial_batch_and_restart_resume_without_duplicates() {
    let zone = MemoryBackend::new();
    let mut a = device(&zone, false);
    for i in 0..4 {
        a.local.put(&format!("n{i}"), "v", 10 + i, 10 + i);
    }
    // Offline: pass fails, backoff window opens, nothing lost.
    zone.set_offline(true);
    let r = a.engine.run_pass();
    assert!(
        matches!(r.outcome, PassOutcome::Failed(_)),
        "{:?}",
        r.outcome
    );
    assert_eq!(r.retry_after_secs, Some(15.0), "server hint honoured");
    assert!(matches!(
        a.engine.run_pass().outcome,
        PassOutcome::Deferred { .. }
    ));
    a.clock.0.fetch_add(3_600_000, Ordering::SeqCst);

    // Back online but the zone accepts only 2 records: partial success.
    zone.set_offline(false);
    zone.fail_after_saves(Some(2));
    let r = a.pass();
    assert_eq!(r.uploaded, 2);
    assert!(matches!(r.outcome, PassOutcome::Pending(_)));
    assert_eq!(zone.record_count(), 2);

    // "Restart": new engine over the same durable ledger; zone healthy.
    zone.fail_after_saves(None);
    let saves_before = zone.saved_records();
    let mut a2 = build(&zone, &a.local, &a.storage, &a.clock, false);
    let r = a2.run_pass();
    assert_eq!(r.outcome, PassOutcome::Synced);
    assert_eq!(
        zone.saved_records() - saves_before,
        2,
        "only the unacknowledged remainder uploads"
    );
    assert_eq!(zone.record_count(), 4);
    assert!(a2.ledger().change_token.is_some() && a2.ledger().pending_uploads.is_empty());
}

#[test]
fn token_expiry_replays_once_and_bad_records_are_quarantined() {
    let zone = MemoryBackend::new();
    let (mut a, mut b) = (device(&zone, false), device(&zone, false));
    a.local.put("ok", "v", 1, 1);
    a.pass();
    // A malformed record in the zone must not block the page.
    let mut junk = RawRecord::new("Note", "junk");
    junk.set("id", FieldValue::Text("junk".into()));
    zone.put_record(junk);
    b.pass();
    zone.expire_token_once();
    let r = b.pass();
    assert_eq!(r.outcome, PassOutcome::Synced);
    assert_eq!(b.local.len(), 1);
    assert_eq!(
        r.quarantined, 1,
        "replay re-sees the junk record, counted not fatal"
    );
    assert!(b.engine.ledger().quarantined_total >= 2);
}

#[test]
fn desktop_style_local_deletion_inference_writes_one_tombstone() {
    let zone = MemoryBackend::new();
    let (mut a, mut b) = (device(&zone, true), device(&zone, false));
    a.local.put("x", "v", 1, 1);
    a.local.put("y", "v", 2, 2);
    a.pass();
    b.pass();
    assert_eq!(b.local.len(), 2);
    a.local.0.lock().unwrap().remove("x"); // app deleted without telling the engine
    let r = a.pass();
    assert_eq!(r.tombstones_written, 1);
    b.pass();
    assert_eq!(b.local.len(), 1);
}

#[test]
fn a_store_that_lost_every_item_deletes_nothing_elsewhere() {
    let zone = MemoryBackend::new();
    let (mut a, mut b) = (device(&zone, true), device(&zone, true));
    for id in ["x", "y"] {
        a.local.put(id, "v", 1, 1);
    }
    a.pass();
    b.pass();
    // Its own uploads come back in this pass; after it nothing is left to download.
    a.pass();
    a.local.0.lock().unwrap().clear();
    assert_eq!(a.pass().tombstones_written, 0);
    // A new item in the emptied store does not turn the lost ones into deletions later.
    a.local.put("z", "v", 3, 3);
    for _ in 0..2 {
        assert_eq!(a.pass().tombstones_written, 0);
        b.pass();
    }
    assert_eq!(b.local.len(), 3);
    // Said explicitly, the deletion travels.
    a.engine.note_deleted("x").unwrap();
    a.pass();
    b.pass();
    assert_eq!(b.local.text("x"), None);
    assert_eq!(b.local.len(), 2);
}

/// A store that loses everything it held just before downloaded items are written to it.
/// With `fail_next`, the first listing after that fails.
struct LostWhileApplying {
    held: Local,
    fail_next: bool,
    lost: AtomicBool,
}
impl LocalStore<Note> for LostWhileApplying {
    fn all(&self) -> SyncResult<Vec<Note>> {
        if self.fail_next && self.lost.swap(false, Ordering::SeqCst) {
            return Err(SyncError::Persistence("not readable now".into()));
        }
        self.held.all()
    }
    fn remove(&self, id: &str) -> SyncResult<()> {
        LocalStore::remove(&self.held, id)
    }
    fn apply_remote(&self, items: &[Note]) -> SyncResult<Vec<ApplyOutcome>> {
        self.held.0.lock().unwrap().clear();
        self.lost.store(true, Ordering::SeqCst);
        self.held.apply_remote(items)
    }
}

fn store_lost_while_a_known_item_arrives(fail_next: bool) {
    let zone = MemoryBackend::new();
    let (mut a, mut b) = (device(&zone, true), device(&zone, true));
    for id in ["x", "y"] {
        a.local.put(id, "v", 1, 1);
    }
    a.pass();
    b.pass();
    a.pass();
    a.engine = SyncEngineBuilder::new(
        Arc::new(NoteMapper),
        Arc::new(zone.clone()),
        Arc::new(LostWhileApplying {
            held: a.local.clone(),
            fail_next,
            lost: AtomicBool::new(false),
        }),
        Box::new(a.storage.clone()),
    )
    .clock(a.clock.clone())
    .config(SyncConfig {
        infer_local_deletions: true,
        ..SyncConfig::default()
    })
    .build()
    .unwrap();
    b.local.put("x", "edited", 1, 5);
    b.pass();
    assert_eq!(a.pass().downloaded, 1);
    assert_eq!(a.local.len(), 1, "y is lost here");
    assert_eq!(a.pass().tombstones_written, 0);
    b.pass();
    assert_eq!(b.local.len(), 2);
}

#[test]
fn a_store_lost_while_a_known_item_arrives_deletes_nothing_elsewhere() {
    store_lost_while_a_known_item_arrives(false);
    store_lost_while_a_known_item_arrives(true);
}

#[test]
fn an_item_deleted_right_after_it_arrived_is_deleted_everywhere() {
    let zone = MemoryBackend::new();
    let (mut a, mut b) = (device(&zone, true), device(&zone, true));
    a.local.put("x", "v", 1, 1);
    a.local.put("y", "v", 2, 2);
    a.pass();
    b.pass();
    b.local.0.lock().unwrap().remove("x");
    assert_eq!(b.pass().tombstones_written, 1);
    a.pass();
    assert_eq!(a.local.text("x"), None);
    assert_eq!(a.local.len(), 1);
}

/// Answers each unseen "Req" record with one "Resp" record and remembers the
/// answered names in the ledger extras.
struct ReqHooks;
impl PassHooks for ReqHooks {
    fn on_foreign_records(&self, records: &[RawRecord], extras: &mut Extras) -> Vec<RawRecord> {
        let mut out = Vec::new();
        let answered = extras
            .entry("answered".into())
            .or_insert_with(|| serde_json::json!([]));
        for r in records.iter().filter(|r| r.record_type == "Req") {
            let seen = answered
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == r.record_name.as_str());
            if seen {
                continue;
            }
            answered
                .as_array_mut()
                .unwrap()
                .push(r.record_name.clone().into());
            let mut resp = RawRecord::new("Resp", &format!("resp-{}", r.record_name));
            resp.set("answer", FieldValue::Text("ok".into()));
            out.push(resp);
        }
        out
    }
}

#[test]
fn failed_foreign_response_write_replays_the_request_instead_of_acknowledging_it() {
    let zone = MemoryBackend::new();
    let local = Local::default();
    let storage = MemoryStorage::default();
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000)));
    let mut engine = SyncEngineBuilder::new(
        Arc::new(NoteMapper),
        Arc::new(zone.clone()),
        Arc::new(local.clone()),
        Box::new(storage.clone()),
    )
    .clock(clock.clone())
    .hooks(Arc::new(ReqHooks))
    .build()
    .unwrap();
    zone.put_record(RawRecord::new("Req", "req-1"));

    zone.fail_after_saves(Some(0));
    let r = engine.run_pass();
    assert!(
        matches!(r.outcome, PassOutcome::Failed(_)),
        "{:?}",
        r.outcome
    );
    assert!(
        engine.ledger().change_token.is_none(),
        "feed position advanced past an unanswered request"
    );
    assert!(
        !engine.ledger().extras.contains_key("answered"),
        "request marked answered without a response"
    );
    assert!(zone.record("resp-req-1").is_none());

    zone.fail_after_saves(None);
    clock.0.fetch_add(3_600_000, Ordering::SeqCst);
    let r = engine.run_pass();
    assert_eq!(r.outcome, PassOutcome::Synced);
    let resp = zone
        .record("resp-req-1")
        .expect("response must land after retry");
    assert_eq!(resp.text("answer").as_deref(), Some("ok"));
    assert!(engine.ledger().change_token.is_some());
}

fn full_drive() -> SyncError {
    SyncError::Unavailable("drive full".into())
}

#[test]
fn a_device_whose_drive_is_full_still_receives_and_sends_the_rest_later() {
    let zone = MemoryBackend::new();
    let (mut a, mut b) = (device(&zone, false), device(&zone, false));
    for id in ["edited", "deleted"] {
        a.local.put(id, "v1", 100, 100);
    }
    a.pass();
    b.pass();
    a.local.put("deleted", "v2", 100, 200);
    a.local.put("theirs", "new", 300, 300);
    a.pass();
    b.local.put("edited", "from-b", 100, 500);
    b.local.put("mine", "new", 400, 400);
    b.local.0.lock().unwrap().remove("deleted");
    b.engine.note_deleted("deleted").unwrap();

    zone.refuse_saves(Some((0, full_drive())));
    let refused = b.pass();
    assert_eq!(
        refused.outcome,
        PassOutcome::Unavailable("drive full".into())
    );
    assert_eq!(refused.downloaded, 1);
    assert_eq!(b.local.text("theirs").as_deref(), Some("new"));
    assert_eq!(b.local.text("edited").as_deref(), Some("from-b"));
    assert_eq!(b.local.text("deleted"), None);
    assert!(zone.record("mine").is_none());

    zone.refuse_saves(None);
    assert_eq!(b.pass().outcome, PassOutcome::Synced);
    a.pass();
    assert_eq!(a.local.text("edited").as_deref(), Some("from-b"));
    assert_eq!(a.local.text("mine").as_deref(), Some("new"));
    assert_eq!(a.local.text("deleted"), None);
}

#[test]
fn a_drive_that_fills_up_while_a_conflict_is_settled_still_receives() {
    let zone = MemoryBackend::new();
    let (mut a, mut b) = (device(&zone, false), device(&zone, false));
    a.local.put("edited", "v1", 100, 100);
    a.pass();
    b.pass();
    a.local.put("theirs", "new", 300, 300);
    a.pass();
    b.local.put("edited", "from-b", 100, 500);
    // Another device writes the same item just before; then there is no room for the second try.
    let mut other = zone.record("edited").unwrap();
    other.set("text", FieldValue::Text("older".into()));
    other.set("updatedAt", FieldValue::Date(200));
    zone.concurrent_write_before_next_save(other);
    zone.refuse_saves(Some((1, full_drive())));
    let refused = b.pass();
    assert!(matches!(refused.outcome, PassOutcome::Unavailable(_)));
    assert_eq!(b.local.text("theirs").as_deref(), Some("new"));
    assert_eq!(b.local.text("edited").as_deref(), Some("from-b"));

    zone.refuse_saves(None);
    assert_eq!(b.pass().outcome, PassOutcome::Synced);
    a.pass();
    assert_eq!(a.local.text("edited").as_deref(), Some("from-b"));
}

/// Sends the local text whenever it differs, whatever the dates say.
struct LocalTextWins;
impl ConflictPolicy<Note> for LocalTextWins {
    fn upload_local_over_remote(
        &self,
        _: &ItemHeader,
        local: &Note,
        _: &ItemHeader,
        remote: &Note,
    ) -> bool {
        local.text != remote.text
    }
    fn accept_remote_over_local(&self, _: &ItemHeader, _: &ItemHeader) -> bool {
        false
    }
}

#[test]
fn an_upload_the_full_drive_refused_is_sent_later_also_when_the_dates_are_equal() {
    let zone = MemoryBackend::new();
    let mut a = device(&zone, false);
    a.local.put("n", "from-a", 100, 100);
    a.pass();
    let local = Local::default();
    local.put("n", "from-b", 100, 100);
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000)));
    let mut engine = SyncEngineBuilder::new(
        Arc::new(NoteMapper),
        Arc::new(zone.clone()),
        Arc::new(local),
        Box::new(MemoryStorage::default()),
    )
    .clock(clock.clone())
    .policy(Box::new(LocalTextWins))
    .build()
    .unwrap();
    zone.refuse_saves(Some((0, full_drive())));
    let refused = engine.run_pass();
    assert!(matches!(refused.outcome, PassOutcome::Unavailable(_)));

    zone.refuse_saves(None);
    clock.0.fetch_add(3_600_000, Ordering::SeqCst);
    assert_eq!(engine.run_pass().outcome, PassOutcome::Synced);
    let sent = zone.record("n").unwrap();
    assert_eq!(sent.text("text").as_deref(), Some("from-b"));
}

/// A store that defers every download while it is busy.
struct BusyStore(Local, Arc<AtomicBool>);
impl LocalStore<Note> for BusyStore {
    fn all(&self) -> SyncResult<Vec<Note>> {
        self.0.all()
    }
    fn remove(&self, id: &str) -> SyncResult<()> {
        self.0.remove(id)
    }
    fn apply_remote(&self, items: &[Note]) -> SyncResult<Vec<ApplyOutcome>> {
        if self.1.load(Ordering::SeqCst) {
            let busy = |_: &Note| ApplyOutcome::Deferred("busy".into());
            return Ok(items.iter().map(busy).collect());
        }
        self.0.apply_remote(items)
    }
}

#[test]
fn a_deferred_download_does_not_replace_a_newer_edit_the_full_drive_refused() {
    let zone = MemoryBackend::new();
    let mut a = device(&zone, false);
    a.local.put("n", "from-a", 100, 100);
    a.pass();
    let (local, busy) = (Local::default(), Arc::new(AtomicBool::new(true)));
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000)));
    let mut engine = SyncEngineBuilder::new(
        Arc::new(NoteMapper),
        Arc::new(zone.clone()),
        Arc::new(BusyStore(local.clone(), busy.clone())),
        Box::new(MemoryStorage::default()),
    )
    .clock(clock.clone())
    .build()
    .unwrap();
    let mut pass = || {
        clock.0.fetch_add(3_600_000, Ordering::SeqCst);
        engine.run_pass().outcome
    };
    assert!(matches!(pass(), PassOutcome::Pending(_)));

    busy.store(false, Ordering::SeqCst);
    local.put("n", "from-b", 100, 500);
    zone.refuse_saves(Some((0, full_drive())));
    assert!(matches!(pass(), PassOutcome::Unavailable(_)));
    assert_eq!(local.text("n").as_deref(), Some("from-b"));

    zone.refuse_saves(None);
    assert_eq!(pass(), PassOutcome::Synced);
    let sent = zone.record("n").unwrap();
    assert_eq!(sent.text("text").as_deref(), Some("from-b"));
}

#[test]
fn an_upload_the_full_drive_refused_never_replaces_a_newer_version_in_the_zone() {
    let zone = MemoryBackend::new();
    let mut a = device(&zone, false);
    a.local.put("n", "v1", 100, 100);
    a.pass();
    let (local, busy) = (Local::default(), Arc::new(AtomicBool::new(false)));
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000)));
    let mut engine = SyncEngineBuilder::new(
        Arc::new(NoteMapper),
        Arc::new(zone.clone()),
        Arc::new(BusyStore(local.clone(), busy.clone())),
        Box::new(MemoryStorage::default()),
    )
    .clock(clock.clone())
    .build()
    .unwrap();
    let mut pass = || {
        clock.0.fetch_add(3_600_000, Ordering::SeqCst);
        engine.run_pass().outcome
    };
    assert_eq!(pass(), PassOutcome::Synced);
    local.put("n", "older", 100, 500);
    zone.refuse_saves(Some((0, full_drive())));
    assert!(matches!(pass(), PassOutcome::Unavailable(_)));

    // The other device writes a later version, which this store cannot take yet.
    zone.refuse_saves(None);
    a.local.put("n", "newer", 100, 600);
    a.pass();
    busy.store(true, Ordering::SeqCst);
    for _ in 0..2 {
        assert!(matches!(pass(), PassOutcome::Pending(_)));
        let kept = zone.record("n").unwrap();
        assert_eq!(kept.text("text").as_deref(), Some("newer"));
    }
    busy.store(false, Ordering::SeqCst);
    assert_eq!(pass(), PassOutcome::Synced);
    assert_eq!(local.text("n").as_deref(), Some("newer"));
}

/// Announces the device in every pass, and answers requests as [`ReqHooks`] does.
struct AnnouncingHooks;
impl PassHooks for AnnouncingHooks {
    fn outbound(&self, extras: &mut Extras) -> Vec<RawRecord> {
        extras.insert("announced".into(), true.into());
        vec![RawRecord::new("Device", "device-b")]
    }
    fn on_foreign_records(&self, records: &[RawRecord], extras: &mut Extras) -> Vec<RawRecord> {
        ReqHooks.on_foreign_records(records, extras)
    }
}

#[test]
fn a_full_drive_that_takes_no_announcement_still_receives_and_answers_the_request_later() {
    let zone = MemoryBackend::new();
    let mut a = device(&zone, false);
    a.local.put("theirs", "new", 100, 100);
    a.pass();
    zone.put_record(RawRecord::new("Req", "req-1"));
    let local = Local::default();
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000)));
    let mut engine = SyncEngineBuilder::new(
        Arc::new(NoteMapper),
        Arc::new(zone.clone()),
        Arc::new(local.clone()),
        Box::new(MemoryStorage::default()),
    )
    .clock(clock.clone())
    .hooks(Arc::new(AnnouncingHooks))
    .build()
    .unwrap();

    // No room for the announcement; then room for that one, but not for the answer.
    for calls in [0, 1] {
        zone.refuse_saves(Some((calls, full_drive())));
        let refused = engine.run_pass();
        assert!(matches!(refused.outcome, PassOutcome::Unavailable(_)));
        assert_eq!(local.text("theirs").as_deref(), Some("new"));
        let ledger = engine.ledger();
        assert_eq!(ledger.extras.contains_key("announced"), calls == 1);
        assert!(!ledger.extras.contains_key("answered"));
        assert!(ledger.change_token.is_none(), "the request must come again");
        clock.0.fetch_add(3_600_000, Ordering::SeqCst);
    }

    zone.refuse_saves(None);
    assert_eq!(engine.run_pass().outcome, PassOutcome::Synced);
    assert!(zone.record("device-b").is_some());
    assert!(zone.record("resp-req-1").is_some());
    assert!(engine.ledger().change_token.is_some());
}

struct BumpingAuth(Arc<std::sync::atomic::AtomicU64>);
impl AuthProvider for BumpingAuth {
    fn availability(&self) -> SyncResult<()> {
        Ok(())
    }
    fn generation(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Local store that switches the account while the pass is applying downloads.
struct SwitchOnApply(Local, Arc<std::sync::atomic::AtomicU64>);
impl LocalStore<Note> for SwitchOnApply {
    fn all(&self) -> SyncResult<Vec<Note>> {
        self.0.all()
    }
    fn remove(&self, id: &str) -> SyncResult<()> {
        self.0.remove(id)
    }
    fn apply_remote(&self, items: &[Note]) -> SyncResult<Vec<ApplyOutcome>> {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.apply_remote(items)
    }
}

#[test]
fn account_switch_during_io_never_commits_feed_progress() {
    let zone = MemoryBackend::new();
    let mut other = device(&zone, false);
    other.local.put("n1", "hello", 1, 1);
    other.pass();

    let gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let local = Local::default();
    let storage = MemoryStorage::default();
    let mut engine = SyncEngineBuilder::new(
        Arc::new(NoteMapper),
        Arc::new(zone.clone()),
        Arc::new(SwitchOnApply(local.clone(), gen.clone())),
        Box::new(storage.clone()),
    )
    .auth(Arc::new(BumpingAuth(gen.clone())))
    .build()
    .unwrap();
    let r = engine.run_pass();
    assert_eq!(r.outcome, PassOutcome::Cancelled);
    assert!(
        engine.ledger().change_token.is_none(),
        "stale pass advanced the feed position"
    );
    assert!(!engine.ledger().has_synced);
    let r = engine.run_pass();
    assert_eq!(r.outcome, PassOutcome::Synced);
    assert!(engine.ledger().change_token.is_some());
}
