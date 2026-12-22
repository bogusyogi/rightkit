// rightkit-mail-store registry consumer, outside the workspace.
//
// Proves, through the public API only:
// - the mutation-class vocabulary, the destructive-action flag name and the schema v13 script;
// - db::open_at on an absent file mints one key in the host's ProtectedKeyStore and reopens with it;
// - db::rekey changes the key, keeps the data and retains the previous key, and a second one that
//   would destroy it is refused;
// - opening the preserved original with the retained key keeps both keys stored;
// - a staged key with no proof it was unused is never discarded;
// - the three interrupted-rotation states (staged only, rekeyed but not promoted, promoted with the
//   marker left) each open and settle;
// - db::hold_carried_over holds every waiting send and label change once, whatever its time stamp
//   (set ahead with SQL, as no public call takes one), and held_list, held_send_again and
//   held_discard act only on held rows;
// - an existing database with no stored key is refused, no key is minted and the file is unchanged.
// State: a temp directory removed on exit and an in-memory key store. No network, no OS keychain.
// Exits 1 on the first failed check.
use rightkit_mail_store::db::{self, store_lock, RekeyOptions};
use rightkit_mail_store::db_schema::SCHEMA_V13;
use rightkit_mail_store::host::{
    set_host, Channel, DirKind, Key, KeyStoreError, MailStoreHost, PendingKey, PendingRevision,
    ProtectedKeySession, ProtectedKeyStore,
};
use rightkit_mail_store::safety::{MutationClass, DESTRUCTIVE_FLAG};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

fn check(ok: bool, what: &str) {
    if ok {
        println!("ok: {what}");
    } else {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
}

#[derive(Default)]
struct Slots {
    primary: Option<String>,
    pending: Option<String>,
    recovery: Option<String>,
}

#[derive(Clone, Default)]
struct MemoryKeys(Arc<Mutex<Slots>>);

impl MemoryKeys {
    fn slots(&self) -> MutexGuard<'_, Slots> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ProtectedKeyStore for MemoryKeys {
    fn lock_rotation(
        &self,
        _timeout: Duration,
    ) -> Result<Box<dyn ProtectedKeySession + Send + 'static>, KeyStoreError> {
        Ok(Box::new(self.clone()))
    }
}

impl ProtectedKeySession for MemoryKeys {
    fn ensure_writable(&mut self) -> Result<(), KeyStoreError> {
        Ok(())
    }
    fn read_primary(&mut self) -> Result<Option<Key>, KeyStoreError> {
        Ok(self.slots().primary.clone().map(Key::new))
    }
    fn read_pending(&mut self) -> Result<Option<PendingKey>, KeyStoreError> {
        Ok(self.slots().pending.clone().map(|key| PendingKey {
            revision: PendingRevision(key.clone()),
            key: Key::new(key),
        }))
    }
    fn write_pending(&mut self, key: &Key) -> Result<PendingRevision, KeyStoreError> {
        self.slots().pending = Some(key.to_string());
        Ok(PendingRevision(key.to_string()))
    }
    fn promote_pending(&mut self, revision: &PendingRevision) -> Result<(), KeyStoreError> {
        let mut slots = self.slots();
        if slots.pending.as_ref() != Some(&revision.0) {
            return Err(KeyStoreError::other("no such pending key"));
        }
        slots.primary = slots.pending.take();
        Ok(())
    }
    fn discard_pending(&mut self, _revision: &PendingRevision) -> Result<(), KeyStoreError> {
        self.slots().pending = None;
        Ok(())
    }
    fn read_legacy_staging(&mut self, _alias: &str) -> Result<Option<Key>, KeyStoreError> {
        Ok(None)
    }
    fn delete_legacy_staging(&mut self, _alias: &str) -> Result<(), KeyStoreError> {
        Ok(())
    }
    fn read_recovery(&mut self) -> Result<Option<Key>, KeyStoreError> {
        Ok(self.slots().recovery.clone().map(Key::new))
    }
    fn write_recovery(&mut self, key: &Key) -> Result<(), KeyStoreError> {
        self.slots().recovery = Some(key.to_string());
        Ok(())
    }
    fn clear_recovery(&mut self) -> Result<(), KeyStoreError> {
        self.slots().recovery = None;
        Ok(())
    }
}

struct Host {
    dir: PathBuf,
    keys: MemoryKeys,
}

impl MailStoreHost for Host {
    fn app_slug(&self) -> &str {
        "consumer"
    }
    fn product_name(&self) -> &str {
        "Consumer"
    }
    fn key_store(&self) -> Result<Arc<dyn ProtectedKeyStore>, KeyStoreError> {
        Ok(Arc::new(self.keys.clone()))
    }
    fn data_dir_checked(&self) -> Result<(PathBuf, DirKind), String> {
        Ok((self.dir.clone(), DirKind::Override))
    }
    fn build(&self) -> (Channel, String) {
        (Channel::Release, "consumer".to_string())
    }
    fn append_rotating_log(&self, _path: &Path, _max: u64, _line: &str) -> std::io::Result<()> {
        Ok(())
    }
}

/// Open, require the marker table to be readable, close and drop the shared lock.
fn reopen(path: &Path, what: &str) {
    match db::open_at(path.to_path_buf()) {
        Ok(opened) => check(
            opened
                .conn
                .execute_batch("SELECT v FROM consumer_marker;")
                .is_ok(),
            what,
        ),
        Err(error) => check(false, &format!("{what}: {error}")),
    }
    store_lock::release();
}

fn encrypted_lifecycle(dir: &Path, keys: &MemoryKeys) -> Result<(), String> {
    let path = dir.join("consumer.sqlite");
    let opened = db::open_at(path.clone())?;
    opened
        .conn
        .execute_batch("CREATE TABLE consumer_marker(v); INSERT INTO consumer_marker VALUES (1);")
        .map_err(|e| e.to_string())?;
    let first = keys.slots().primary.clone();
    check(
        first.is_some() && keys.slots().pending.is_none(),
        "creating the database mints one primary key",
    );

    // A preserved copy of the database under the first key.
    let original = dir.join("original.sqlite");
    opened
        .conn
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(|e| e.to_string())?;
    std::fs::copy(&path, &original).map_err(|e| e.to_string())?;

    let mut writer = Some(opened.conn);
    db::rekey(&mut writer, &path, RekeyOptions::default())?;
    let second = keys.slots().primary.clone();
    check(second.is_some() && second != first, "rekey changes the key");
    check(
        keys.slots().recovery == first && keys.slots().pending.is_none(),
        "rekey retains the previous key and leaves no marker",
    );
    check(
        writer
            .as_ref()
            .is_some_and(|conn| conn.execute_batch("SELECT v FROM consumer_marker;").is_ok()),
        "the writer is reopened with the new key",
    );
    check(
        db::rekey(&mut writer, &path, RekeyOptions::default()).is_err()
            && keys.slots().primary == second
            && keys.slots().recovery == first
            && writer.is_some(),
        "a second rekey that would destroy the retained key is refused",
    );
    drop(writer);
    store_lock::release();

    // The preserved original goes back in place: it opens with the retained key, and the key of
    // the database moved aside stays stored.
    let aside = dir.join("aside.sqlite");
    std::fs::rename(&path, &aside).map_err(|e| e.to_string())?;
    std::fs::copy(&original, &path).map_err(|e| e.to_string())?;
    reopen(&path, "the preserved original opens with the retained key");
    check(
        keys.slots().primary == first
            && keys.slots().recovery == second
            && keys.slots().pending.is_none(),
        "the displaced primary key moves to the recovery slot",
    );
    reopen(&path, "the preserved original opens again");
    check(
        keys.slots().recovery == second,
        "a later open keeps the displaced key",
    );
    std::fs::rename(&aside, &path).map_err(|e| e.to_string())?;
    reopen(&path, "the database moved aside opens again");
    check(
        keys.slots().primary == second && keys.slots().recovery == first,
        "the two keys trade places and neither is lost",
    );

    let staged = Some("c3RhZ2VkLW9ubHk=".to_string());
    keys.slots().pending = staged.clone();
    reopen(&path, "a staged key that was never applied opens");
    check(
        keys.slots().primary == second
            && keys.slots().pending == staged
            && keys.slots().recovery == first,
        "with no free slot the staged key stays pending",
    );
    keys.slots().recovery = None;
    reopen(&path, "a staged key with a free recovery slot opens");
    check(
        keys.slots().primary == second
            && keys.slots().pending.is_none()
            && keys.slots().recovery == staged,
        "a staged key without proof it was unused is retained, not discarded",
    );
    keys.slots().recovery = first.clone();

    keys.slots().pending = second.clone();
    keys.slots().primary = first.clone();
    reopen(&path, "a rekeyed database with an unpromoted key opens");
    check(
        keys.slots().primary == second && keys.slots().pending.is_none(),
        "the staged key is promoted",
    );

    keys.slots().pending = second.clone();
    reopen(&path, "a promoted key with its marker left opens");
    check(
        keys.slots().pending.is_none(),
        "the leftover marker is removed",
    );

    *keys.slots() = Slots::default();
    let before = std::fs::read(&path).map_err(|e| e.to_string())?;
    check(
        db::open_at(path.clone()).is_err(),
        "an existing database with no stored key is refused",
    );
    check(
        keys.slots().primary.is_none(),
        "no replacement key is minted",
    );
    check(
        std::fs::read(&path).map_err(|e| e.to_string())? == before,
        "the refused database is unchanged",
    );
    Ok(())
}

/// Work waiting at the hold is held until the person sends it again or discards it; work
/// enqueued afterwards, and a send already in flight, are left alone.
fn held_work(dir: &Path) -> Result<(), String> {
    let mut conn = db::open_at(dir.join("held.sqlite"))?.conn;
    let mime = "To: Ann <ann@example.test>\r\nSubject: =?UTF-8?B?SGVsbMO2?=\r\n\r\nbody\r\n";
    let later = db::now_ms() + 3_600_000;
    db::outbox_enqueue(&conn, "queued", "acct", mime)?;
    db::outbox_schedule(&conn, "scheduled", "acct", mime, later)?;
    db::outbox_enqueue(&conn, "failed", "acct", "")?;
    db::outbox_update_status(&conn, "failed", "failed", Some("offline"))?;
    db::outbox_enqueue(&conn, "in-flight", "acct", mime)?;
    db::outbox_begin_send(&conn, "in-flight")?;
    db::pending_ops_enqueue(&conn, "old-op", "acct", "archive", "t1", &[], &["INBOX"])?;
    db::pending_ops_bump_attempt(&conn, "old-op")?;
    // Rows stamped by a clock that ran a day ahead.
    conn.execute_batch(
        "UPDATE outbox SET created_ms = created_ms + 86400000 WHERE request_id = 'queued';
         UPDATE pending_ops SET created_ms = created_ms + 86400000 WHERE request_id = 'old-op';",
    )
    .map_err(|e| e.to_string())?;

    db::hold_carried_over(&mut conn)?;
    db::outbox_enqueue(&conn, "new", "acct", mime)?;
    db::pending_ops_enqueue(&conn, "new-op", "acct", "star", "t2", &["STARRED"], &[])?;

    db::hold_carried_over(&mut conn)?;
    let status = |rows: &[db::OutboxRow], id: &str| {
        rows.iter()
            .find(|r| r.id == id)
            .map(|r| r.status.clone())
            .unwrap_or_default()
    };
    let rows = db::list_outbox(&conn)?;
    check(
        ["queued", "scheduled", "failed"]
            .iter()
            .all(|id| status(&rows, id) == "held"),
        "every waiting send shows as held, one stamped in the future too",
    );
    check(
        status(&rows, "in-flight") == "sending" && status(&rows, "new") == "queued",
        "a send in flight and a later send are left alone, and a second hold does nothing",
    );
    check(
        db::outbox_begin_send(&conn, "queued").is_err(),
        "a held send cannot be claimed by a drain",
    );
    let due = db::pending_ops_due(&conn, "acct", 5, 1)?;
    check(
        due.len() == 1 && due[0].id == "new-op",
        "a held label change is not due and does not fill the replay limit",
    );
    let held = db::held_list(&conn)?;
    check(
        held.messages.len() == 3 && held.changes.len() == 1,
        "the held list has the three sends and the one label change",
    );
    check(
        held.messages
            .iter()
            .any(|m| m.to == "Ann <ann@example.test>" && m.subject == "Hell\u{f6}"),
        "recipient and subject are read from the stored message",
    );
    check(
        held.messages
            .iter()
            .any(|m| m.id == "failed" && m.to.is_empty() && m.subject.is_empty()),
        "a message that cannot be read is still listed",
    );

    check(
        db::held_send_again(&mut conn, "message", "in-flight").is_err()
            && db::held_discard(&mut conn, "message", "new").is_err()
            && db::held_discard(&mut conn, "change", "new-op").is_err(),
        "a row that is not held is neither released nor discarded",
    );
    let send = db::held_send_again(&mut conn, "message", "scheduled")?;
    check(
        send.is_some_and(|s| s.rfc822 == mime && s.account_id == "acct")
            && db::held_send_again(&mut conn, "message", "scheduled").is_err()
            && status(&db::list_outbox(&conn)?, "scheduled") == "sending",
        "send again releases and claims the message once",
    );
    db::outbox_update_status(&conn, "scheduled", "sent", None)?;
    db::held_discard(&mut conn, "message", "queued")?;
    check(
        db::held_list(&conn)?.messages.len() == 1,
        "discard removes only the held row it names",
    );
    check(
        db::held_send_again(&mut conn, "change", "old-op")?.is_none()
            && db::pending_ops_due(&conn, "acct", 1, 10)?
                .iter()
                .any(|op| op.id == "old-op"),
        "a label change sent again is due with its attempts reset",
    );
    drop(conn);
    store_lock::release();
    Ok(())
}

fn main() {
    check(
        MutationClass::SafeMutation != MutationClass::ReversibleMutation,
        "safe and reversible mutations are distinct classes",
    );
    check(
        DESTRUCTIVE_FLAG == "destructive_remote_actions_enabled",
        "the destructive remote-action flag has its reviewed name",
    );
    check(
        !SCHEMA_V13.trim().is_empty(),
        "schema version 13 is a non-empty script",
    );

    let dir = std::env::temp_dir().join(format!("rk-mail-store-consumer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = std::fs::create_dir_all(&dir) {
        check(false, &format!("temp directory: {error}"));
    }
    let keys = MemoryKeys::default();
    check(
        set_host(Box::new(Host {
            dir: dir.clone(),
            keys: keys.clone(),
        })),
        "the host registers once",
    );
    let result = encrypted_lifecycle(&dir, &keys).and_then(|()| held_work(&dir));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        check(false, &error);
    }
    println!("OK rightkit-mail-store (registry consumer)");
}
