//! The sync host's wipes and revocations over real files, with keys in memory and no sign-in, so nothing reaches the network, the
//! computer's credential store or an account.

use super::*;
use crate::test_backend::MemoryBackend;
use rightkit_credentials::{Config, Namespace, Store};
use rightkit_sync::cipher::ENC_FIELD;
use rightkit_sync::{ChangePage, FieldValue, RawRecord, RecordOutcome, SavePolicy};
use std::collections::HashMap;
use std::sync::atomic::AtomicU32;

const DAY_MS: i64 = 86_400_000;

/// One store for all tests; each computer in them has a namespace of its own.
fn store(namespace: Namespace) -> Result<Store, String> {
    static BACKEND: OnceLock<Arc<MemoryBackend>> = OnceLock::new();
    let backend = BACKEND.get_or_init(Default::default).clone();
    Ok(Store::open(Config::new(namespace).backend(backend)))
}

struct Computer {
    device: &'static str,
    keys: &'static HostKeys,
    dir: PathBuf,
    sync: AtomicBool,
    /// The erase fails while this is set.
    blocked: Arc<AtomicBool>,
    rounds: Arc<AtomicU32>,
    /// A round waits while this is set.
    hold: Arc<AtomicBool>,
    in_round: Arc<AtomicBool>,
    erased_in_a_round: Arc<AtomicBool>,
    peer: Mutex<Option<&'static SyncRuntime>>,
    hosted: Mutex<Option<HostedStore>>,
    /// The facts family syncs, with one row.
    facts: AtomicBool,
    /// The cursor files the journal carriers were made with.
    cursors: Mutex<Vec<PathBuf>>,
    /// The server's list of computers, as this one keeps it. `None`: its store has none.
    list: Mutex<Option<Vec<String>>>,
    /// Runs while this computer puts another one on the list.
    while_listing: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Its version does not know `join`.
    old_version: AtomicBool,
    /// The facts, when they change in the test; else [`OneFact`].
    rows: Mutex<Option<Arc<Rows>>>,
}

struct Data {
    path: PathBuf,
    blocked: Arc<AtomicBool>,
    in_round: Arc<AtomicBool>,
    erased_in_a_round: Arc<AtomicBool>,
}

impl LocalCopy for Data {
    fn name(&self) -> &str {
        "data"
    }

    fn erase(&self) -> std::io::Result<()> {
        if self.in_round.load(Ordering::SeqCst) {
            self.erased_in_a_round.store(true, Ordering::SeqCst);
        }
        if self.blocked.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("in use"));
        }
        DirCopy::new("data", self.path.clone()).erase()
    }
}

struct OneFact;

impl LocalStore<FamilyItem> for OneFact {
    fn all(&self) -> SyncResult<Vec<FamilyItem>> {
        let fact = FamilyItem::new("fact-1", 1, 1, None, 1, b"{}".to_vec());
        Ok(vec![fact.map_err(SyncError::Persistence)?])
    }
    fn remove(&self, _: &str) -> SyncResult<()> {
        Ok(())
    }
    fn apply_remote(&self, items: &[FamilyItem]) -> SyncResult<Vec<rightkit_sync::ApplyOutcome>> {
        Ok(vec![rightkit_sync::ApplyOutcome::Applied; items.len()])
    }
}

/// Facts that change.
#[derive(Default)]
struct Rows(Mutex<std::collections::BTreeMap<String, FamilyItem>>);

impl Rows {
    fn write(&self, id: &str, body: &str, at_ms: i64) {
        let item = FamilyItem::new(id, at_ms, at_ms, None, 1, body.as_bytes().to_vec()).unwrap();
        self.0.lock().unwrap().insert(id.to_owned(), item);
    }
    fn delete(&self, id: &str) {
        assert!(self.0.lock().unwrap().remove(id).is_some());
    }
    fn read(&self) -> Vec<(String, String)> {
        let rows = self.0.lock().unwrap();
        let text = |item: &FamilyItem| String::from_utf8(item.body.clone()).unwrap();
        rows.iter()
            .map(|(id, item)| (id.clone(), text(item)))
            .collect()
    }
}

impl LocalStore<FamilyItem> for Rows {
    fn all(&self) -> SyncResult<Vec<FamilyItem>> {
        Ok(self.0.lock().unwrap().values().cloned().collect())
    }
    fn remove(&self, id: &str) -> SyncResult<()> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
    fn apply_remote(&self, items: &[FamilyItem]) -> SyncResult<Vec<rightkit_sync::ApplyOutcome>> {
        let mut rows = self.0.lock().unwrap();
        for item in items {
            rows.insert(item.id().to_owned(), item.clone());
        }
        Ok(vec![rightkit_sync::ApplyOutcome::Applied; items.len()])
    }
}

struct Carrier {
    rounds: Arc<AtomicU32>,
    hold: Arc<AtomicBool>,
    in_round: Arc<AtomicBool>,
}

impl JournalCarrier for Carrier {
    fn round(&mut self) -> Result<JournalRound, SyncError> {
        self.in_round.store(true, Ordering::SeqCst);
        self.rounds.fetch_add(1, Ordering::SeqCst);
        while self.hold.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.in_round.store(false, Ordering::SeqCst);
        Err(SyncError::Unavailable("no network".into()))
    }
}

impl SyncHost for Computer {
    fn switches(&self) -> Switches {
        Switches {
            sync: self.sync.load(Ordering::SeqCst),
            deadman: true,
            profile: true,
        }
    }
    fn words(&self) -> HostWords {
        HostWords {
            journal_zone: "journal",
            deadman_days: 30,
            drive_scope_needed: "",
            sync_off: "",
        }
    }
    fn keys(&self) -> &'static HostKeys {
        self.keys
    }
    fn access_token(&self) -> Result<(String, String), Failure> {
        Err(fail(SIGN_IN_AGAIN, "signed out"))
    }
    fn hosted(&self) -> Result<Option<HostedStore>, Failure> {
        Ok(self.hosted.lock().unwrap().clone())
    }
    fn device_id(&self) -> Option<String> {
        Some(self.device.to_string())
    }
    fn state_dir(&self) -> PathBuf {
        self.dir.join("state")
    }
    fn wipe_marker(&self) -> PathBuf {
        self.dir.join("wipe-pending")
    }
    fn copies(&self) -> Vec<Box<dyn LocalCopy>> {
        vec![Box::new(Data {
            path: self.dir.join("data"),
            blocked: self.blocked.clone(),
            in_round: self.in_round.clone(),
            erased_in_a_round: self.erased_in_a_round.clone(),
        })]
    }
    fn families(&self) -> &'static [Family] {
        if self.facts.load(Ordering::SeqCst) {
            &[Family::Facts]
        } else {
            &[]
        }
    }
    fn store(&self, _: Family, _: &str) -> Arc<dyn LocalStore<FamilyItem>> {
        match self.rows.lock().unwrap().clone() {
            Some(rows) => rows,
            None => Arc::new(OneFact),
        }
    }
    fn memory_synced(&self) {
        MEMORY_SYNCED.fetch_add(1, Ordering::SeqCst);
    }
    fn journal_carrier(
        &self,
        _: Arc<dyn Backend>,
        _: &str,
        cursor: PathBuf,
    ) -> Option<Box<dyn JournalCarrier>> {
        self.cursors.lock().unwrap().push(cursor);
        Some(Box::new(Carrier {
            rounds: self.rounds.clone(),
            hold: self.hold.clone(),
            in_round: self.in_round.clone(),
        }))
    }
    fn built(&self) -> Value {
        Value::Null
    }
    fn held_back(&self) -> Value {
        Value::Null
    }
    fn on_direct_local_path(&self, _: &str) -> bool {
        true
    }
    fn join(&self, ask: &Ask<'_>) -> Result<(), Failure> {
        ask(json!({ "name": self.device })).map(|_| ())
    }
    fn enrol(&self, device: &str, message: &Value) -> Result<Value, Failure> {
        assert_eq!(message["name"], device);
        if let Some(run) = self.while_listing.lock().unwrap().take() {
            run();
        }
        if self.old_version.load(Ordering::SeqCst) {
            return Ok(json!({ "ready": false }));
        }
        match self.list.lock().unwrap().as_mut() {
            Some(list) => list.push(device.to_owned()),
            None => return Err(fail("sync_server_unreachable", "no answer")),
        }
        Ok(json!({}))
    }
    fn peer_json(&self, _: &str, method: &str, params: &Value) -> Result<Value, (String, String)> {
        match *self.peer.lock().unwrap() {
            Some(peer) => peer.on_peer(self.device, method, params),
            None => Err(("offline".into(), String::new())),
        }
    }
    fn step_failed(&self, _: &str, _: &str) {}
}

/// A computer with synced data, for as long as the test process lives. `device` is a name no other test uses.
fn computer(device: &'static str) -> (&'static Computer, &'static SyncRuntime) {
    computer_in(device, store)
}

fn computer_in(
    device: &'static str,
    open: fn(Namespace) -> Result<Store, String>,
) -> (&'static Computer, &'static SyncRuntime) {
    let dir = std::env::temp_dir().join(format!(
        "rightkit-sync-keys-{device}-{}-{}",
        std::process::id(),
        rightkit_time::unix_millis_now()
    ));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("data").join("rows"), b"synced").unwrap();
    let host: &'static Computer = Box::leak(Box::new(Computer {
        device,
        keys: Box::leak(Box::new(HostKeys::in_store(device, "one-account", open))),
        dir,
        sync: AtomicBool::new(true),
        blocked: Arc::default(),
        rounds: Arc::default(),
        hold: Arc::default(),
        in_round: Arc::default(),
        erased_in_a_round: Arc::default(),
        peer: Mutex::new(None),
        hosted: Mutex::new(None),
        facts: AtomicBool::new(false),
        cursors: Mutex::default(),
        list: Mutex::default(),
        while_listing: Mutex::default(),
        old_version: AtomicBool::new(false),
        rows: Mutex::default(),
    }));
    (host, Box::leak(Box::new(SyncRuntime::new(host))))
}

/// Removes the folders of the computers of a finished test.
fn clean(computers: &[&Computer]) {
    for computer in computers {
        let _ = std::fs::remove_dir_all(&computer.dir);
    }
}

fn has_data(host: &Computer) -> bool {
    host.dir.join("data").join("rows").exists()
}

fn error(runtime: &SyncRuntime) -> Option<String> {
    runtime.status.lock().last_error.clone()
}

/// Gives `to` the current key of `from`.
fn share_key(from: &Computer, to: &Computer) {
    from.keys.create().unwrap();
    let key = from.keys.manager().unwrap().require_current().unwrap();
    to.keys.manager().unwrap().install(&key, false).unwrap();
}

fn wipe_notice(from: &Computer, to: &Computer) -> Value {
    let manager = from.keys.manager().unwrap();
    let notice = crate::issue_revoke_notice(&manager, from.device, to.device, 1).unwrap();
    json!({ "notice": b64(&notice) })
}

fn wait_until(what: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !what() {
        assert!(Instant::now() < end, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_wipe_waits_for_the_round_in_progress_and_no_round_follows() {
    let ((owner, _), (target, runtime)) = (computer("wipe-owner"), computer("wipe-target"));
    share_key(owner, target);
    let notice = wipe_notice(owner, target);
    target.hold.store(true, Ordering::SeqCst);
    let round = std::thread::spawn(move || runtime.run_once());
    wait_until(|| target.in_round.load(Ordering::SeqCst));

    let wipe = std::thread::spawn(move || runtime.on_peer("wipe-owner", "sync.wipe", &notice));
    let manager = target.keys.manager().unwrap();
    wait_until(|| manager.wipe_pending().unwrap() && runtime.wiping().load(Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(50));
    assert!(has_data(target), "nothing is erased under a running round");

    target.hold.store(false, Ordering::SeqCst);
    round.join().unwrap();
    assert_eq!(wipe.join().unwrap().unwrap()["outcome"], "wiped");
    assert!(!target.erased_in_a_round.load(Ordering::SeqCst));
    assert!(!has_data(target) && !target.keys.enrolled());
    runtime.run_once();
    assert_eq!(target.rounds.load(Ordering::SeqCst), 1);
    assert_eq!(error(runtime).as_deref(), Some("sync_no_key"));
    clean(&[owner, target]);
}

#[test]
fn no_round_runs_over_a_half_erased_copy_and_the_wipe_is_tried_again() {
    let ((owner, _), (target, runtime)) = (computer("half-owner"), computer("half-target"));
    share_key(owner, target);
    let notice = wipe_notice(owner, target);
    runtime.run_once();
    assert_eq!(target.rounds.load(Ordering::SeqCst), 1);

    target.blocked.store(true, Ordering::SeqCst);
    assert!(runtime.on_peer("half-owner", "sync.wipe", &notice).is_err());
    runtime.run_once();
    // A restart of the application knows it too, and so does one with sync turned off meanwhile.
    let restarted: &'static SyncRuntime = Box::leak(Box::new(SyncRuntime::new(target)));
    restarted.run_once();
    target.sync.store(false, Ordering::SeqCst);
    restarted.run_once();
    assert_eq!(target.rounds.load(Ordering::SeqCst), 1);
    assert_eq!(error(restarted).as_deref(), Some("wipe_unfinished"));
    assert!(has_data(target) && target.keys.enrolled());

    target.blocked.store(false, Ordering::SeqCst);
    restarted.run_once();
    assert!(!has_data(target) && !target.keys.enrolled());
    assert_eq!(error(restarted), None);
    clean(&[owner, target]);
}

#[test]
fn a_computer_revoked_after_another_one_is_wiped_and_only_then_called_told() {
    let ((owner, revoking), (target, runtime)) = (computer("two-owner"), computer("two-target"));
    share_key(owner, target);
    let revoke = |device: &str| {
        revoking
            .call("sync.revoke", &json!({ "device": device }))
            .unwrap()
    };
    assert_eq!(revoke("two-first")["notified"], false);

    // The key was rotated for the first one, and the second has not been approved again. It is off at first.
    assert_eq!(revoke("two-target")["notified"], false);
    assert!(has_data(target));
    *owner.peer.lock().unwrap() = Some(runtime);
    assert_eq!(revoke("two-target")["notified"], true);
    assert!(!has_data(target) && !target.keys.enrolled());
    // It has nothing left, so it does not say that it wiped once more.
    assert_eq!(revoke("two-target")["notified"], false);
    clean(&[owner, target]);
}

#[test]
fn a_computer_with_sync_off_obeys_a_wipe_and_refuses_everything_else() {
    let ((owner, _), (target, runtime)) = (computer("asleep-owner"), computer("asleep-target"));
    share_key(owner, target);
    target.sync.store(false, Ordering::SeqCst);
    let asked = runtime.on_peer("asleep-owner", "sync.key.transfer", &json!({}));
    assert_eq!(asked.unwrap_err().0, "sync_off");
    let notice = wipe_notice(owner, target);
    let told = runtime.on_peer("asleep-owner", "sync.wipe", &notice);
    assert_eq!(told.unwrap()["outcome"], "wiped");
    assert!(!has_data(target) && !target.keys.enrolled());
    clean(&[owner, target]);
}

/// The credential store of one computer, which fails to open while it is locked.
static LOCKED: AtomicBool = AtomicBool::new(false);

fn lockable_store(namespace: Namespace) -> Result<Store, String> {
    if LOCKED.load(Ordering::SeqCst) {
        return Err("locked".into());
    }
    store(namespace)
}

#[test]
fn a_wipe_mark_unreadable_at_start_is_read_again_with_sync_off() {
    let ((owner, _), (target, runtime)) = (
        computer("locked-owner"),
        computer_in("locked-target", lockable_store),
    );
    share_key(owner, target);
    let notice = wipe_notice(owner, target);
    target.blocked.store(true, Ordering::SeqCst);
    assert!(runtime
        .on_peer("locked-owner", "sync.wipe", &notice)
        .is_err());
    target.blocked.store(false, Ordering::SeqCst);
    target.sync.store(false, Ordering::SeqCst);

    // The application starts again while the store is locked.
    let restarted: &'static SyncRuntime = Box::leak(Box::new(SyncRuntime::new(target)));
    LOCKED.store(true, Ordering::SeqCst);
    assert!(!restarted.finish_wipe());
    restarted.run_once();
    assert_eq!(error(restarted), None);
    assert!(has_data(target));

    LOCKED.store(false, Ordering::SeqCst);
    restarted.run_once();
    assert!(!has_data(target) && !target.keys.enrolled());
    clean(&[owner, target]);
}

#[test]
fn a_mistyped_code_can_be_typed_again() {
    let ((owner, approving), (target, runtime)) = (computer("typo-owner"), computer("typo-target"));
    owner.keys.create().unwrap();
    *target.peer.lock().unwrap() = Some(approving);
    let asked = runtime
        .call("sync.key.request", &json!({ "device": "typo-owner" }))
        .unwrap();
    // The approving computer shows its code while the request is pending; approving spends that session.
    let shown = approving.call("sync.key.show", &json!({})).unwrap();
    let typed = json!({ "typedCode": asked["code"] });
    approving.call("sync.key.approve", &typed).unwrap();
    let right = json!({ "typedCode": shown["code"] });

    let digits = shown["code"].as_str().unwrap().replace(' ', "");
    let wrong = (digits.parse::<u32>().unwrap() + 1) % 1_000_000;
    let wrong = json!({ "typedCode": format!("{wrong:06}") });
    assert_eq!(
        runtime.call("sync.key.accept", &wrong).unwrap_err().0,
        "sync_code_refused"
    );
    let join = json!({ "join": { "name": "typo-target" } });
    // The key arrives while the server's list cannot be reached. A second try needs no code.
    let unlisted = runtime.call("sync.key.accept", &right).unwrap_err().0;
    assert_eq!(unlisted, "sync_peer_refused");
    assert!(target.keys.enrolled());
    owner.old_version.store(true, Ordering::SeqCst);
    let too_old = runtime.call("sync.key.accept", &json!({})).unwrap_err().0;
    assert_eq!(too_old, "sync_peer_too_old");
    owner.old_version.store(false, Ordering::SeqCst);
    *owner.list.lock().unwrap() = Some(Vec::new());
    assert_eq!(
        runtime.call("sync.key.accept", &json!({})).unwrap()["installed"],
        true
    );
    let listed = || owner.list.lock().unwrap().clone().unwrap();
    assert_eq!(listed(), ["typo-target"]);

    let stranger = json!({ "join": { "name": "typo-other" } });
    let refused = approving.on_peer("typo-other", "sync.key.transfer", &stranger);
    assert_eq!(refused.unwrap_err().0, "sync_not_approved");
    // A revoke that comes while the computer is being listed ends after the listing, never before it.
    let (ended, wait) = std::sync::mpsc::channel();
    *owner.while_listing.lock().unwrap() = Some(Box::new(move || {
        let revoke = ended.clone();
        std::thread::spawn(move || {
            let _ = approving.call("sync.revoke", &json!({ "device": "typo-target" }));
            revoke.send("revoked").unwrap();
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        ended.send("listed").unwrap();
    }));
    approving
        .on_peer("typo-target", "sync.key.transfer", &join)
        .unwrap();
    assert_eq!(
        [wait.recv().unwrap(), wait.recv().unwrap()],
        ["listed", "revoked"]
    );
    let revoked = approving.on_peer("typo-target", "sync.key.transfer", &join);
    assert_eq!(revoked.unwrap_err().0, "sync_not_approved");
    assert_eq!(listed(), ["typo-target", "typo-target"]);
    clean(&[owner, target]);
}

/// A zone's first listing: missing, empty, or one record behind an empty page.
struct Listing(Option<usize>);

impl Backend for Listing {
    fn prepare(&self) -> SyncResult<()> {
        Ok(())
    }
    fn fetch_changes(&self, since: Option<&[u8]>) -> SyncResult<ChangePage> {
        let Some(records) = self.0 else {
            return Err(SyncError::ZoneMissing);
        };
        let first = since.is_none();
        let record = (!first && records > 0).then(|| RawRecord {
            record_type: "item".into(),
            record_name: "one".into(),
            fields: Default::default(),
            modified_ms: None,
            created_ms: None,
            change_tag: None,
        });
        Ok(ChangePage {
            records: record.into_iter().collect(),
            deleted_record_names: Vec::new(),
            new_token: Some(b"next".to_vec()),
            more_coming: first,
        })
    }
    fn fetch_record(&self, _: &str) -> SyncResult<Option<RawRecord>> {
        unreachable!("only the listing is read")
    }
    fn save_records(&self, _: &[RawRecord], _: SavePolicy) -> SyncResult<Vec<RecordOutcome>> {
        unreachable!("only the listing is read")
    }
}

#[test]
fn a_record_in_any_zone_means_the_account_has_a_key() {
    let holds = |zones: &[Option<usize>]| {
        let zones = zones
            .iter()
            .map(|z| Arc::new(Listing(*z)) as Arc<dyn Backend>);
        holds_records(zones).unwrap()
    };
    assert!(!holds(&[None, Some(0)]));
    assert!(holds(&[None, Some(0), Some(1)]));
}

/// A zone of one page, a record headed as each version seals; `None` is a zone that cannot be read.
struct Headed(Option<Vec<u32>>);

impl Backend for Headed {
    fn prepare(&self) -> SyncResult<()> {
        Ok(())
    }
    fn fetch_changes(&self, _: Option<&[u8]>) -> SyncResult<ChangePage> {
        let Some(versions) = &self.0 else {
            return Err(SyncError::Unavailable("not reached".into()));
        };
        let records = versions.iter().map(|version| {
            let mut sealed = match u8::try_from(*version) {
                Ok(short) => vec![1, short],
                Err(_) => [&[2][..], &version.to_be_bytes(), &[0]].concat(),
            };
            sealed.resize(64, 0);
            RawRecord {
                record_type: "item".into(),
                record_name: version.to_string(),
                fields: [(ENC_FIELD.to_string(), FieldValue::Bytes(sealed))].into(),
                modified_ms: None,
                created_ms: None,
                change_tag: None,
            }
        });
        Ok(ChangePage {
            records: records.collect(),
            deleted_record_names: Vec::new(),
            new_token: None,
            more_coming: false,
        })
    }
    fn fetch_record(&self, _: &str) -> SyncResult<Option<RawRecord>> {
        unreachable!("only the listing is read")
    }
    fn save_records(&self, _: &[RawRecord], _: SavePolicy) -> SyncResult<Vec<RecordOutcome>> {
        unreachable!("only the listing is read")
    }
}

#[test]
fn a_replacement_starts_above_every_version_the_zones_name() {
    let zone = |versions| Arc::new(Headed(versions)) as Arc<dyn Backend>;
    let highest = |zones: Vec<Arc<dyn Backend>>| highest_sealed_version(zones.into_iter());
    let zones = vec![
        Arc::new(Listing(None)) as Arc<dyn Backend>,
        zone(Some(vec![130, 1])),
        zone(Some(vec![300, 2])),
    ];
    assert_eq!(highest(zones).unwrap(), 300);
    assert!(highest(vec![zone(Some(vec![3])), zone(None)]).is_err());
}

#[test]
fn no_key_is_made_while_drive_cannot_say_whether_one_exists() {
    let (host, runtime) = computer("second-key");
    assert_eq!(
        runtime.call("sync.key.create", &json!({})).unwrap_err().0,
        SIGN_IN_AGAIN
    );
    assert!(!host.keys.enrolled());
    clean(&[host]);
}

#[test]
fn the_owner_can_replace_a_lost_key() {
    let (host, runtime) = computer("lost-key");
    let create = |replace: Value| runtime.call("sync.key.create", &json!({ "replace": replace }));
    assert_eq!(create(json!("true")).unwrap_err().0, "invalid_request");
    assert_eq!(create(json!(false)).unwrap_err().0, SIGN_IN_AGAIN);
    // The new key has to start above what Drive holds, so a signed-out computer makes none.
    assert_eq!(create(json!(true)).unwrap_err().0, SIGN_IN_AGAIN);
    assert!(!host.keys.enrolled());

    // A key already held is kept, and Drive is not asked about it.
    host.keys.create_replacement(0).unwrap();
    let key = host.keys.manager().unwrap().require_current().unwrap();
    assert_eq!(create(json!(true)).unwrap()["created"], false);
    let kept = host.keys.manager().unwrap().require_current().unwrap();
    assert_eq!(kept.key_id(), key.key_id());
    clean(&[host]);
}

#[test]
fn the_deadman_does_not_count_the_time_sync_was_off() {
    let (host, runtime) = computer("off");
    host.keys.create().unwrap();
    let now = rightkit_time::unix_millis_now();
    runtime.deadman().record_heard(now - 40 * DAY_MS);
    host.sync.store(false, Ordering::SeqCst);
    runtime.run_once();
    host.sync.store(true, Ordering::SeqCst);
    for _ in 0..=crate::FAILED_ROUNDS {
        runtime.run_once();
    }
    assert!(has_data(host) && host.keys.enrolled());
    clean(&[host]);
}

#[test]
fn the_deadman_wipes_after_hours_of_failed_rounds_and_not_in_the_first() {
    let (host, runtime) = computer("cut-off");
    host.keys.create().unwrap();
    let now = rightkit_time::unix_millis_now();
    runtime.deadman().record_heard(now - 40 * DAY_MS);
    for _ in 1..crate::FAILED_ROUNDS {
        runtime.run_once();
    }
    assert!(has_data(host) && host.keys.enrolled());
    runtime.run_once();
    assert!(!has_data(host) && !host.keys.enrolled());

    // Approved again, it starts anew.
    std::fs::create_dir_all(host.dir.join("data")).unwrap();
    std::fs::write(host.dir.join("data").join("rows"), b"synced again").unwrap();
    host.keys.create().unwrap();
    runtime.run_once();
    assert!(has_data(host) && host.keys.enrolled());
    clean(&[host]);
}

/// The revocation zone of an account, in memory.
#[derive(Default)]
struct Zone(Mutex<HashMap<String, RawRecord>>);

impl Backend for Zone {
    fn prepare(&self) -> SyncResult<()> {
        Ok(())
    }
    fn fetch_changes(&self, _: Option<&[u8]>) -> SyncResult<ChangePage> {
        unreachable!("the zone is read by record")
    }
    fn fetch_record(&self, name: &str) -> SyncResult<Option<RawRecord>> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn save_records(&self, records: &[RawRecord], _: SavePolicy) -> SyncResult<Vec<RecordOutcome>> {
        Ok(records
            .iter()
            .map(|record| {
                let name = record.record_name.clone();
                self.0.lock().unwrap().insert(name.clone(), record.clone());
                RecordOutcome {
                    record_name: name,
                    result: Ok(()),
                    server_record: None,
                }
            })
            .collect())
    }
}

#[test]
fn a_computer_that_was_off_reads_the_notice_under_the_key_it_still_holds() {
    let ((owner, _), (target, _)) = (computer("zone-owner"), computer("zone-target"));
    share_key(owner, target);
    let manager = owner.keys.manager().unwrap();
    manager.rotate().unwrap();
    let account = Arc::new(Zone::default());
    let sealed_under = |of: &Computer, version| {
        let keys = KeysAt {
            manager: of.keys.manager().unwrap(),
            app: "test.rightkit",
            zone: REVOKED_ZONE,
            version,
        };
        EncryptingBackend::new_versioned(
            account.clone(),
            REVOKED_ZONE,
            Arc::new(SyncKeys::new(Arc::new(keys))),
        )
    };
    let ask = || {
        crate::learned_of_revocation(&sealed_under(target, 1), target.device, 1, || {
            let manager = target.keys.manager().unwrap();
            RevokeWipe::new(manager, target.device, target.copies()).ok()
        })
    };
    assert_eq!(ask(), Revocation::NotRevoked);
    let report = crate::revoke_device(
        &manager,
        owner.device,
        target.device,
        1,
        |version, notice| {
            let zone = sealed_under(owner, version);
            crate::publish_revocation(&zone, target.device, version, notice).is_ok()
        },
        |_| Delivery::Unreached,
    )
    .unwrap();
    assert!(report.published && !report.notified);
    assert_eq!(ask(), Revocation::Wiped);
    assert!(!has_data(target) && !target.keys.enrolled());
    clean(&[owner, target]);
}

#[test]
fn a_computer_approved_again_does_not_obey_the_revoke_it_wiped_for() {
    let ((owner, _), (target, runtime)) = (computer("again-owner"), computer("again-target"));
    share_key(owner, target);
    let notice = wipe_notice(owner, target);
    let tell = |notice: &Value| runtime.on_peer("again-owner", "sync.wipe", notice).unwrap();
    assert_eq!(tell(&notice)["outcome"], "wiped");

    share_key(owner, target);
    std::fs::create_dir_all(target.dir.join("data")).unwrap();
    std::fs::write(target.dir.join("data").join("rows"), b"new").unwrap();
    assert_eq!(tell(&notice)["outcome"], "ignored");
    assert!(has_data(target) && target.keys.enrolled());

    // A later revoke is another one.
    let manager = owner.keys.manager().unwrap();
    let later = crate::issue_revoke_notice(&manager, owner.device, target.device, 2).unwrap();
    assert_eq!(tell(&json!({ "notice": b64(&later) }))["outcome"], "wiped");
    assert!(!has_data(target) && !target.keys.enrolled());
    clean(&[owner, target]);
}

#[test]
fn a_paired_computer_gets_the_replacement_version_and_misses_no_older_key() {
    let ((owner, _), (paired, _)) = (computer("new-line-owner"), computer("new-line"));
    owner.keys.create_replacement(0).unwrap();
    share_key(owner, paired);
    let manager = paired.keys.manager().unwrap();
    assert_eq!(manager.require_current().unwrap().version(), 129);
    let report = crate::revoke_device(
        &manager,
        paired.device,
        "gone",
        1,
        |_, _| true,
        |_| Delivery::Unreached,
    )
    .unwrap();
    assert!(report.published && !report.older_keys_missing);
    clean(&[owner, paired]);
}

#[test]
fn a_revoke_without_the_older_keys_says_so_and_tries_every_notice() {
    let ((owner, _), (late, _)) = (computer("late-owner"), computer("late"));
    owner.keys.create().unwrap();
    owner.keys.manager().unwrap().rotate().unwrap();
    share_key(owner, late);
    let revoke = |from: &Computer, works: bool| {
        let mut tried = Vec::new();
        let manager = from.keys.manager().unwrap();
        let publish = |version, _: &[u8]| {
            tried.push(version);
            works
        };
        let report = crate::revoke_device(&manager, from.device, "late-other", 1, publish, |_| {
            Delivery::Unreached
        })
        .unwrap();
        (report.published, report.older_keys_missing, tried)
    };
    assert_eq!(revoke(late, true), (false, true, vec![2]));
    assert_eq!(revoke(owner, false), (false, false, vec![2, 1]));
    assert_eq!(revoke(owner, true), (true, false, vec![3, 2, 1]));
    clean(&[owner, late]);
}

#[test]
fn a_record_sealed_with_a_newer_key_marks_this_computer_out_of_date() {
    let held =
        crate::StaticKeys::new(vec![crate::DataKey::generate(2).unwrap()], "app", "zone").unwrap();
    let keys = NewerKeys {
        keys: SyncKeys::new(Arc::new(held)),
        seen: Arc::default(),
    };
    assert!(keys.key_for_version(1).unwrap().is_none());
    assert!(!keys.seen.load(Ordering::SeqCst));
    assert!(keys.key_for_version(3).unwrap().is_none());
    assert!(keys.seen.load(Ordering::SeqCst));
}

static MEMORY_SYNCED: AtomicU32 = AtomicU32::new(0);

#[test]
fn only_a_memory_pass_is_told_to_confirm() {
    let (host, _) = computer("confirm-memory");
    host.family_synced(Family::Profile);
    assert_eq!(MEMORY_SYNCED.load(Ordering::SeqCst), 0);
    host.family_synced(Family::Memory);
    assert_eq!(MEMORY_SYNCED.load(Ordering::SeqCst), 1);
}

#[test]
fn the_profile_family_is_left_out_while_its_switch_is_off() {
    let switches = |profile| Switches {
        sync: true,
        deadman: true,
        profile,
    };
    assert!(!switches(false).includes(Family::Profile));
    assert!(switches(true).includes(Family::Profile));
    assert!(switches(false).includes(Family::Memory));
}

#[test]
fn a_store_not_open_yet_fails_its_erase_until_it_opens() {
    let open = Arc::new(AtomicBool::new(false));
    let seen = open.clone();
    let copy = LateCopy::new("late", "the store is not open", move || {
        seen.load(Ordering::SeqCst).then_some(Ok(()))
    });
    assert_eq!(copy.name(), "late");
    assert_eq!(
        copy.erase().unwrap_err().to_string(),
        "the store is not open"
    );
    open.store(true, Ordering::SeqCst);
    assert!(copy.erase().is_ok());
}

/// A server on this computer that answers `rightkit-sync-http/1`: every zone is made on request and keeps what it is sent.
struct Server {
    url: String,
    zones: Arc<Mutex<HashMap<String, Vec<Value>>>>,
    requests: Arc<AtomicU32>,
}

impl Server {
    fn start() -> Server {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let zones: Arc<Mutex<HashMap<String, Vec<Value>>>> = Arc::default();
        let requests: Arc<AtomicU32> = Arc::default();
        let (kept, seen) = (zones.clone(), requests.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                seen.fetch_add(1, Ordering::SeqCst);
                let kept = kept.clone();
                std::thread::spawn(move || answer(stream, &kept));
            }
        });
        Server {
            url,
            zones,
            requests,
        }
    }

    fn store(&self, token: Option<&'static str>) -> HostedStore {
        HostedStore {
            client: rightkit_http::Client::new(
                rightkit_http::ClientConfig::default()
                    .https_only(false)
                    .address_policy(rightkit_http::AddressPolicy::default().allow_loopback()),
            ),
            base_url: self.url.clone(),
            tokens: Arc::new(Session(token)),
        }
    }
}

struct Session(Option<&'static str>);

impl TokenSource for Session {
    fn bearer(&self) -> SyncResult<Option<String>> {
        Ok(self.0.map(str::to_owned))
    }
    fn account_scope(&self) -> Option<String> {
        self.0.map(|_| "one-account".to_owned())
    }
}

fn answer(stream: std::net::TcpStream, zones: &Mutex<HashMap<String, Vec<Value>>>) {
    use std::io::{BufRead, Read, Write};
    let mut reader = std::io::BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let (mut length, mut signed_in) = (0, false);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let line = line.trim().to_ascii_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        signed_in |= line == "authorization: bearer session";
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let path = first.split(' ').nth(1).unwrap_or("").to_owned();
    let mut zones = zones.lock().unwrap();
    let rest = path.strip_prefix("/v1/sync/zones/").unwrap_or("");
    let zone = rest.split('/').next().unwrap_or("").to_owned();
    let (status, answer) = if path == "/v1/sync/health" {
        (200, json!({ "protocol": "rightkit-sync-http/1" }))
    } else if !signed_in {
        (401, json!({ "error": "unauthorized" }))
    } else if rest == zone {
        zones.entry(zone).or_default();
        (200, json!({}))
    } else if let Some(records) = zones.get_mut(&zone) {
        if rest.ends_with("/save") {
            let sent: Value = serde_json::from_slice(&body).unwrap();
            let sent = sent["records"].as_array().unwrap().clone();
            let outcomes: Vec<Value> = sent
                .iter()
                .map(|record| json!({ "name": record["name"], "status": "ok" }))
                .collect();
            records.extend(sent);
            (200, json!({ "outcomes": outcomes }))
        } else if let Some((_, name)) = rest.split_once("/records/") {
            let found = records.iter().rev().find(|record| record["name"] == name);
            (200, json!({ "record": found }))
        } else {
            let mut listed = records.clone();
            for record in &mut listed {
                record["change_tag"] = json!("1");
            }
            (
                200,
                json!({ "records": listed, "new_token": "1", "more_coming": false }),
            )
        }
    } else {
        (404, json!({ "error": "zone_missing" }))
    };
    let answer = answer.to_string();
    let _ = write!(
        reader.into_inner(),
        "HTTP/1.1 {status} OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
        answer.len()
    );
}

/// The host has no Google sign-in, so any use of Drive fails these tests.
#[test]
fn a_hosted_store_needs_no_google_sign_in_and_gets_sealed_records_only() {
    let server = Server::start();
    let (host, runtime) = computer("hosted");
    *host.hosted.lock().unwrap() = Some(server.store(Some("session")));
    assert_eq!(runtime.status_json()["backend"], "hosted");
    assert_eq!(
        runtime.call("sync.drive.check", &json!({})).unwrap()["ok"],
        true
    );
    let made = runtime.call("sync.key.create", &json!({})).unwrap();
    assert_eq!(made["created"], true);

    let run = runtime.build().unwrap();
    let mut record = RawRecord::new("Note", "one");
    record.set(rightkit_sync::field::UPDATED_AT, FieldValue::Date(1));
    record.set("text", FieldValue::Text("private words".into()));
    run.journal_zone.prepare().unwrap();
    let saved = run
        .journal_zone
        .save_records(&[record], SavePolicy::IfServerUnchanged)
        .unwrap();
    assert!(saved.iter().all(|outcome| outcome.result.is_ok()));
    let read = run.journal_zone.fetch_changes(None).unwrap();
    assert_eq!(
        read.records[0].get("text"),
        Some(&FieldValue::Text("private words".into()))
    );
    let kept = serde_json::to_string(&server.zones.lock().unwrap()["journal"]).unwrap();
    assert!(kept.contains("\"enc\"") && !kept.contains("private words"));

    // A second computer sees that the account has a key, and makes none of its own.
    let (other, second) = computer("hosted-second");
    *other.hosted.lock().unwrap() = Some(server.store(Some("session")));
    assert_eq!(
        second.call("sync.key.create", &json!({})).unwrap_err().0,
        "sync_key_elsewhere"
    );
    assert!(!other.keys.enrolled());
    clean(&[host, other]);
}

#[test]
fn a_hosted_store_makes_no_key_while_signed_out_or_unreachable() {
    let server = Server::start();
    let (host, runtime) = computer("hosted-out");
    let create = || runtime.call("sync.key.create", &json!({})).unwrap_err().0;
    *host.hosted.lock().unwrap() = Some(server.store(None));
    assert_eq!(create(), "sync_sign_in_again");
    let mut gone = server.store(Some("session"));
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    gone.base_url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    *host.hosted.lock().unwrap() = Some(gone);
    assert_eq!(create(), "sync_server_unreachable");
    assert!(!host.keys.enrolled());
    clean(&[host]);
}

#[test]
fn a_store_change_changes_the_account_scope() {
    let server = Server::start();
    let hosted = Remote::Hosted(server.store(Some("session")));
    let scope = |remote: &Remote| {
        rightkit_sync::AuthProvider::account_scope(&remote.auth(|| Some("key".into()), || true))
    };
    let google = KeyedAuth::new(
        HttpAuth::new(Arc::new(Session(Some("session")))),
        || Some("key".into()),
        || Some("one-account".into()),
        || true,
    );
    assert!(scope(&hosted).is_some());
    assert_ne!(
        scope(&hosted),
        rightkit_sync::AuthProvider::account_scope(&google)
    );
}

/// A session whose server has not named the account.
struct Nameless;

impl TokenSource for Nameless {
    fn bearer(&self) -> SyncResult<Option<String>> {
        Ok(Some("session".to_owned()))
    }
    fn account_scope(&self) -> Option<String> {
        None
    }
}

/// A computer that synced its facts through Drive, and its ledger file.
fn drive_user(device: &'static str) -> (&'static Computer, &'static SyncRuntime, PathBuf) {
    let (host, runtime) = computer(device);
    host.keys.create().unwrap();
    host.facts.store(true, Ordering::SeqCst);
    let ledger = host
        .state_dir()
        .join(format!("{}.ledger.json", Family::Facts.zone()));
    std::fs::create_dir_all(host.state_dir()).unwrap();
    let bound = json!({ "scope": "drive", "has_synced": true, "change_token": [55] });
    std::fs::write(&ledger, bound.to_string()).unwrap();
    (host, runtime, ledger)
}

#[test]
fn a_hosted_store_that_names_no_account_is_not_asked_and_the_ledger_is_kept() {
    let server = Server::start();
    let (host, runtime, ledger) = drive_user("hosted-nameless");
    let before = std::fs::read(&ledger).unwrap();
    let mut store = server.store(Some("session"));
    store.tokens = Arc::new(Nameless);
    *host.hosted.lock().unwrap() = Some(store);
    runtime.run_once();
    let checked = runtime.call("sync.drive.check", &json!({}));
    assert_eq!(checked.unwrap_err().0, "sync_account_unknown");
    assert_eq!(server.requests.load(Ordering::SeqCst), 0);
    assert_eq!(host.rounds.load(Ordering::SeqCst), 0);
    let kept: Value = serde_json::from_slice(&std::fs::read(&ledger).unwrap()).unwrap();
    let before: Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(kept["scope"], before["scope"]);
    assert_eq!(kept["change_token"], before["change_token"]);
    clean(&[host]);
}

#[test]
fn a_move_from_drive_to_a_hosted_store_waits_for_consent_and_then_sends_everything() {
    let server = Server::start();
    let (host, runtime, _) = drive_user("hosted-move");
    *host.hosted.lock().unwrap() = Some(server.store(Some("session")));
    runtime.run_once();
    let zone = Family::Facts.zone();
    assert!(!server.zones.lock().unwrap().contains_key(zone));
    assert_eq!(host.rounds.load(Ordering::SeqCst), 0, "the journal waits");
    let status = runtime.status_json();
    let asked = &status["consent"][0];
    assert_eq!(asked["from"], "drive");

    let yes = json!({ "family": asked["family"], "to": asked["to"] });
    runtime.call("sync.consent", &yes).unwrap();
    runtime.run_once();
    assert_eq!(server.zones.lock().unwrap()[zone].len(), 1);
    assert_eq!(host.rounds.load(Ordering::SeqCst), 1);
    // The journal starts from its beginning: its cursor is not the one it had on Drive.
    let cursors = host.cursors.lock().unwrap().clone();
    assert_eq!(cursors.len(), 1);
    assert!(!cursors[0].ends_with("journal.carrier.json"));
    clean(&[host]);
}

#[test]
fn a_computer_that_was_off_is_told_of_its_revoke_when_it_is_back() {
    let ((owner, revoking), (target, runtime)) = (computer("back-owner"), computer("back-target"));
    share_key(owner, target);
    let gone = revoking.call("sync.revoke", &json!({ "device": "back-target" }));
    assert_eq!(gone.unwrap()["notified"], false);
    revoking.run_once();
    assert!(has_data(target));

    *owner.peer.lock().unwrap() = Some(runtime);
    owner.sync.store(false, Ordering::SeqCst);
    revoking.run_once();
    assert!(!has_data(target) && !target.keys.enrolled());

    // Told once. Approved again, it is left alone.
    let key = owner.keys.manager().unwrap().require_current().unwrap();
    target.keys.manager().unwrap().install(&key, true).unwrap();
    revoking.run_once();
    assert!(target.keys.enrolled());
    assert_eq!(std::fs::read_dir(revoking.untold()).unwrap().count(), 0);
    clean(&[owner, target]);
}

#[test]
fn a_computer_that_was_off_finds_its_revocation_on_the_hosted_store() {
    let server = Server::start();
    let ((owner, revoking), (target, runtime)) = (computer("hosted-owner"), computer("hosted-off"));
    share_key(owner, target);
    for host in [owner, target] {
        *host.hosted.lock().unwrap() = Some(server.store(Some("session")));
    }
    revoking.build().unwrap().revoked.prepare().unwrap();
    let gone = revoking.call("sync.revoke", &json!({ "device": "hosted-off" }));
    assert_eq!(gone.unwrap()["notified"], false);
    assert!(has_data(target));
    runtime.run_once();
    assert!(!has_data(target) && !target.keys.enrolled());
    assert!(server.requests.load(Ordering::SeqCst) > 0);
    clean(&[owner, target]);
}

/// The app's session with the real server: a token of the account, as an account backend makes it.
struct Account(String);

impl TokenSource for Account {
    fn bearer(&self) -> SyncResult<Option<String>> {
        Ok(Some(self.0.clone()))
    }
    fn account_scope(&self) -> Option<String> {
        Some("one-account".to_owned())
    }
}

fn account_token(secret: &str) -> String {
    let now = rightkit_time::unix_millis_now() / 1000;
    let claims = json!({
        "sub": "one-account", "app": "prana", "aud": "rightkit-sync", "scp": "sync", "iat": now, "exp": now + 3600,
    });
    let url = rightkit_crypto::base64url_encode;
    let signed = format!(
        "{}.{}",
        url(br#"{"alg":"HS256","typ":"JWT"}"#),
        url(claims.to_string().as_bytes())
    );
    let mac = rightkit_crypto::hmac_sha256(secret.as_bytes(), signed.as_bytes());
    format!("{signed}.{}", url(&mac))
}

/// Every byte the server keeps on disk.
fn kept(dir: &std::path::Path, into: &mut Vec<u8>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.file_type().unwrap().is_dir() {
            kept(&entry.path(), into);
        } else if entry.file_name() != ".selfhost.lock" {
            into.extend(std::fs::read(entry.path()).unwrap());
        }
    }
}

/// The real server, kept in `dir`, and a store signed in to it.
fn real_server(
    dir: &std::path::Path,
) -> (
    tokio::runtime::Runtime,
    rightkit_vault_sync_server::RunningSelfHost,
    HostedStore,
) {
    let data = dir.join("server");
    let secret = "the-secret-of-this-test-0123456789abcdef";
    let config = rightkit_vault_sync_server::SelfHostConfig::from_env_lookup(|name| {
        Some(match name {
            "SELFHOST_DATA_DIR" => data.to_string_lossy().into_owned(),
            "SELFHOST_HOST" => "127.0.0.1".to_owned(),
            "SELFHOST_PORT" => "0".to_owned(),
            "SELFHOST_PUBLIC_ORIGIN" => "https://sync.example.com".to_owned(),
            "SYNC_JWT_SECRET" => secret.to_owned(),
            "ALLOWED_APPS" => "prana".to_owned(),
            _ => return None,
        })
    });
    let threads = tokio::runtime::Runtime::new().unwrap();
    let server = threads
        .block_on(rightkit_vault_sync_server::serve_selfhost(config.unwrap()))
        .unwrap();
    let store = HostedStore {
        client: rightkit_http::Client::new(
            rightkit_http::ClientConfig::default()
                .https_only(false)
                .address_policy(rightkit_http::AddressPolicy::default().allow_loopback()),
        ),
        base_url: format!("http://{}", server.addr()),
        tokens: Arc::new(Account(account_token(secret))),
    };
    (threads, server, store)
}

/// `host` syncs its facts, the returned rows, through `store`.
fn syncs(host: &Computer, store: &HostedStore) -> Arc<Rows> {
    let rows = Arc::new(Rows::default());
    *host.hosted.lock().unwrap() = Some(store.clone());
    *host.rows.lock().unwrap() = Some(rows.clone());
    host.facts.store(true, Ordering::SeqCst);
    rows
}

#[test]
fn two_computers_share_changes_and_deletions_through_the_real_sync_server() {
    let ((first, one), (second, two)) = (computer("real-first"), computer("real-second"));
    let (threads, server, store) = real_server(&first.dir);
    let (here, there) = (syncs(first, &store), syncs(second, &store));
    let data = first.dir.join("server");
    let row = |id: &str, body: &str| (id.to_owned(), body.to_owned());
    let now = rightkit_time::unix_millis_now();

    // The first computer makes the key and sends; the second makes none, is given it, and receives.
    one.call("sync.key.create", &json!({})).unwrap();
    here.write("tea", "private words", now);
    one.run_once();
    let elsewhere = two.call("sync.key.create", &json!({})).unwrap_err();
    assert_eq!(elsewhere.0, "sync_key_elsewhere");
    share_key(first, second);
    two.run_once();
    assert_eq!(there.read(), [row("tea", "private words")]);

    // A change and a new row travel back.
    there.write("tea", "changed words", now + 1000);
    there.write("milk", "new words", now + 1000);
    two.run_once();
    one.run_once();
    let both = [row("milk", "new words"), row("tea", "changed words")];
    assert_eq!(here.read(), both);

    // Both change one row while apart: the later change wins on both.
    here.write("milk", "earlier words", now + 2000);
    there.write("milk", "later words", now + 3000);
    one.run_once();
    two.run_once();
    one.run_once();
    let both = [row("milk", "later words"), row("tea", "changed words")];
    assert_eq!(here.read(), both);
    assert_eq!(there.read(), both);

    // A deletion travels each way, and nothing comes back.
    here.write("rice", "words that stay", now + 4000);
    here.delete("tea");
    one.run_once();
    two.run_once();
    let left = [row("milk", "later words"), row("rice", "words that stay")];
    assert_eq!(there.read(), left);
    there.delete("milk");
    two.run_once();
    one.run_once();
    two.run_once();
    let left = [row("rice", "words that stay")];
    assert_eq!(here.read(), left);
    assert_eq!(there.read(), left);

    // A computer that lost its whole store deletes nothing on the other.
    here.delete("rice");
    one.run_once();
    two.run_once();
    assert_eq!(there.read(), left);

    threads.block_on(server.shutdown()).unwrap();
    let mut bytes = Vec::new();
    kept(&data, &mut bytes);
    assert!(!bytes.is_empty());
    for words in ["private words", "later words", "words that stay"] {
        let seen = bytes
            .windows(words.len())
            .any(|part| part == words.as_bytes());
        assert!(!seen, "the server holds a row in the clear");
    }
    clean(&[first, second]);
}

fn ids(rows: &Rows) -> Vec<String> {
    rows.read().into_iter().map(|(id, _)| id).collect()
}

/// What a removed computer with the server's help can write: a new row, and the deletion of `victim`.
fn forge_with_the_first_key(from: &Computer, store: &HostedStore, victim: &str) {
    let zone = Family::Facts.zone();
    let keys = KeysAt {
        manager: from.keys.manager().unwrap(),
        app: from.keys.app(),
        zone,
        version: 1,
    };
    let old = Remote::Hosted(store.clone()).sealed(zone, Arc::new(SyncKeys::new(Arc::new(keys))));
    let at = rightkit_time::unix_millis_now() + 3_600_000;
    let item = FamilyItem::new("planted", at, at, None, 1, b"forged".to_vec()).unwrap();
    let mut planted = RawRecord::new(Family::Facts.record_type(), "planted");
    planted.set(field::ID, FieldValue::Text("planted".into()));
    planted.set(field::CREATED_AT, FieldValue::Date(at));
    planted.set(field::UPDATED_AT, FieldValue::Date(at));
    let mapper = FamilyMapper::new(Family::Facts);
    rightkit_sync::RecordMapper::encode(&mapper, &item, &mut planted);
    let mut gone = RawRecord::new(Family::Facts.record_type(), victim);
    rightkit_sync::write_tombstone(&mut gone, victim, at, &[]);
    for saved in old
        .save_records(&[planted, gone], SavePolicy::Overwrite)
        .unwrap()
    {
        saved.result.unwrap();
    }
}

#[test]
fn a_removed_computers_key_is_worth_nothing_and_the_others_lose_nothing() {
    let ((a, ra), (b, rb)) = (computer("cut-a"), computer("cut-b"));
    let (c, rc) = computer("cut-c");
    let (threads, server, store) = real_server(&a.dir);
    let (here, there, late) = (syncs(a, &store), syncs(b, &store), syncs(c, &store));
    let now = rightkit_time::unix_millis_now();
    ra.call("sync.key.create", &json!({})).unwrap();
    for id in ["milk", "rice", "tea"] {
        here.write(id, "words", now);
    }
    ra.run_once();
    share_key(a, b);
    rb.run_once();
    assert_eq!(ids(&there), ["milk", "rice", "tea"]);

    // A deletion made just after the revoke stays one, and no consent is asked for.
    ra.call("sync.revoke", &json!({ "device": "cut-lost" }))
        .unwrap();
    ra.deleting(Family::Facts, || {
        here.delete("tea");
        Ok::<(), ()>(())
    })
    .unwrap();
    ra.run_once();
    ra.run_once();
    assert_eq!(ra.status_json()["consent"], json!([]));
    assert_eq!(ids(&here), ["milk", "rice"]);

    // A computer not approved again sends nothing the removed one could read, and says why.
    there.write("bread", "new words", now + 1000);
    rb.run_once();
    let status = rb.status_json();
    assert_eq!(status["keyOutOfDate"], true);
    assert_eq!(status["lastError"], "sync_key_out_of_date");
    let raw = Remote::Hosted(store.clone()).zone(Family::Facts.zone());
    let sealed = raw.fetch_changes(None).unwrap().records;
    assert!(sealed
        .iter()
        .all(|record| sealed_version(record) == Some(2)));
    assert_eq!(sealed.len(), 3, "two rows and a deletion");

    // One that gets only the new key reads what was written before it.
    share_key(a, c);
    rc.run_once();
    assert_eq!(ids(&late), ["milk", "rice"]);

    forge_with_the_first_key(a, &store, "milk");
    share_key(a, b);
    for _ in 0..2 {
        for each in [ra, rb, rc] {
            each.run_once();
        }
    }
    for rows in [&here, &there, &late] {
        assert_eq!(ids(rows), ["bread", "milk", "rice"]);
    }

    threads.block_on(server.shutdown()).unwrap();
    clean(&[a, b, c]);
}

#[test]
fn what_a_computer_sent_under_the_replaced_key_is_sent_again_and_nothing_else() {
    let ((a, ra), (b, rb)) = (computer("late-a"), computer("late-b"));
    let (threads, server, store) = real_server(&a.dir);
    let (here, there) = (syncs(a, &store), syncs(b, &store));
    let now = rightkit_time::unix_millis_now();
    ra.call("sync.key.create", &json!({})).unwrap();
    for id in ["milk", "rice"] {
        here.write(id, "words", now);
    }
    ra.run_once();
    share_key(a, b);
    rb.run_once();

    // What the second one sends arrives when the first has already sealed the zone again.
    there.write("bread", "new words", now + 1000);
    there.delete("rice");
    rb.run_once();
    let raw = Remote::Hosted(store.clone()).zone(Family::Facts.zone());
    let mut late = raw.fetch_changes(None).unwrap().records;
    late.retain(|record| !record.record_name.contains("milk"));
    assert_eq!(late.len(), 2);
    a.keys.manager().unwrap().rotate().unwrap();
    ra.run_once();
    for saved in raw.save_records(&late, SavePolicy::Overwrite).unwrap() {
        saved.result.unwrap();
    }
    ra.run_once();
    forge_with_the_first_key(a, &store, "milk");
    share_key(a, b);
    for _ in 0..2 {
        rb.run_once();
        ra.run_once();
    }
    for rows in [&here, &there] {
        assert_eq!(ids(rows), ["bread", "milk"]);
    }

    threads.block_on(server.shutdown()).unwrap();
    clean(&[a, b]);
}

/// The session of `inner`, which changes the key just before the request that `at` counts down to.
struct KeyChangesAt {
    inner: Arc<dyn TokenSource>,
    at: Arc<AtomicU32>,
    change: Box<dyn Fn() + Send + Sync>,
}

impl TokenSource for KeyChangesAt {
    fn bearer(&self) -> SyncResult<Option<String>> {
        let next = |left: u32| left.checked_sub(1);
        if self.at.try_update(Ordering::SeqCst, Ordering::SeqCst, next) == Ok(1) {
            (self.change)();
        }
        self.inner.bearer()
    }
    fn account_scope(&self) -> Option<String> {
        self.inner.account_scope()
    }
}

#[test]
fn a_key_changed_while_the_store_is_sealed_again_leaves_every_row_readable() {
    let ((a, ra), (b, rb)) = (computer("twice-a"), computer("twice-b"));
    let (threads, server, store) = real_server(&a.dir);
    let at = Arc::new(AtomicU32::new(0));
    let mut changing = store.clone();
    changing.tokens = Arc::new(KeyChangesAt {
        inner: store.tokens.clone(),
        at: at.clone(),
        change: Box::new(|| {
            a.keys.manager().unwrap().rotate().unwrap();
        }),
    });
    let (here, there) = (syncs(a, &changing), syncs(b, &store));
    let now = rightkit_time::unix_millis_now();
    ra.call("sync.key.create", &json!({})).unwrap();
    for id in ["milk", "rice"] {
        here.write(id, "words", now);
    }
    ra.run_once();

    // The second change comes at each request of the round that seals the store under the first one.
    let raw = Remote::Hosted(store.clone()).zone(Family::Facts.zone());
    let version = || {
        a.keys
            .manager()
            .unwrap()
            .require_current()
            .unwrap()
            .version()
    };
    let mut request = 1;
    loop {
        a.keys.manager().unwrap().rotate().unwrap();
        let first = version();
        at.store(request, Ordering::SeqCst);
        ra.run_once();
        let whole_round_passed = at.swap(0, Ordering::SeqCst) > 0;
        assert_eq!(version(), first + u32::from(!whole_round_passed));
        ra.run_once();
        let sealed = raw.fetch_changes(None).unwrap().records;
        assert_eq!(sealed.len(), 2);
        for record in &sealed {
            assert_eq!(
                sealed_version(record),
                Some(version()),
                "a row was left behind by the change at request {request}"
            );
        }
        if whole_round_passed {
            break;
        }
        request += 1;
    }
    assert!(request > 3, "the change met only {request} requests");

    share_key(a, b);
    rb.run_once();
    assert_eq!(ids(&there), ["milk", "rice"]);

    threads.block_on(server.shutdown()).unwrap();
    clean(&[a, b]);
}

#[test]
fn an_approval_runs_out() {
    let (approving, by) = computer("once-a");
    *approving.list.lock().unwrap() = Some(Vec::new());
    let join = json!({ "join": { "name": "once-x" } });
    let approved = |ago| {
        let at = Instant::now().checked_sub(ago).unwrap();
        *by.approved.lock().unwrap() = Some(("once-x".into(), at));
        by.on_peer("once-x", "sync.key.transfer", &join)
    };
    approved(APPROVED_FOR - Duration::from_secs(60)).unwrap();
    assert_eq!(approved(APPROVED_FOR).unwrap_err().0, "sync_not_approved");
    clean(&[approving]);
}
