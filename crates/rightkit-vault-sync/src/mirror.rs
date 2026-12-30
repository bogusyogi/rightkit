//! Keeps one unlocked vault and one [`SyncClient`] in line, on whatever thread holds them: a desktop engine's sync thread
//! (`driver`) or a browser's web worker (`rightkit-vault-wasm`).
//!
//! * vault to sync: collections and their key epochs are registered and wrapped, revisions the vault wrote are queued,
//!   items it deleted become tombstones, and a revocation this device made rotates the collections it owes. A revision
//!   that does not follow the synced heads is held back, never forced.
//! * sync to vault: keys that arrived by wrap are adopted, and verified revisions and tombstones are applied in log
//!   order. What the vault refuses is refused for good; what misses a key waits.
//! * A rollback, a fork and the end of this device's membership halt it until the person acts.
//! * The saved state ([`Mirror::save`]) holds the pins and ciphertext, no key. A damaged state is an error, never a
//!   fresh start: that would forget every rollback protection.
use std::collections::{BTreeMap, BTreeSet};

use rightkit_password_vault::{CollectionKeyExport, Error as VaultError, RevisionEnvelope, Vault};
use serde_json::{json, Value};

use crate::{
    Config as SyncConfig, DeviceId, DeviceKeys, Error as SyncError, KeyWrap, OpKind, RefusalCode,
    SignedOp, Snapshot, SyncClient, SyncReport, SyncServer, TransportError,
};

/// A full reconcile against the vault every this many passes.
const RECONCILE_EVERY: u32 = 10;
/// Exports that could not be queued yet. Past this the oldest is dropped (a reconcile exports the head again).
const MAX_DEFERRED: usize = 512;
/// The vault's local record that says a revocation this device made still owes a root key rotation.
const ROOT_ROTATION_OWED: &str = "root-rotation-owed";

/// Reaches the unlocked vault for one step at a time, so a lock is never held across a request.
pub trait Door {
    fn with<R>(&mut self, step: impl FnOnce(&mut Vault) -> Result<R, Fail>) -> Result<R, Fail>;
}

impl Door for Vault {
    fn with<R>(&mut self, step: impl FnOnce(&mut Vault) -> Result<R, Fail>) -> Result<R, Fail> {
        step(self)
    }
}

/// Why a saved state cannot be used: a code and words.
pub type LoadError = (String, String);

pub(crate) fn load_error(code: &str, message: impl Into<String>) -> LoadError {
    (code.to_string(), message.into())
}

/// Whether the root key is due for a record of [`Mirror::owe_root_rotation`]: a device it names is no longer active,
/// or it is the plain mark of a revocation already seen.
fn rotation_due(record: &[u8], active: impl Fn(&DeviceId) -> bool) -> bool {
    String::from_utf8_lossy(record)
        .split(' ')
        .any(|entry| DeviceId::parse(entry).map_or(true, |id| !active(&id)))
}

pub struct Mirror {
    root_rotation_owed: bool,
    pub(crate) client: SyncClient,
    /// The name of a collection that never leaves this device.
    reserved: Option<&'static str>,
    /// Collections whose key this client has been registered with (and wrapped to the other devices).
    pub(crate) registered: BTreeSet<String>,
    pub(crate) halt: Option<Halt>,
    pub(crate) deferred: Vec<Export>,
    pub(crate) diverged: BTreeSet<String>,
    pub(crate) refused_imports: BTreeSet<String>,
    pub(crate) unsaved: bool,
    import_due: bool,
    purge_due: bool,
    pub(crate) import_waiting: usize,
    passes: u32,
    /// The vault locked under a step: nothing more can be done until it is opened again.
    pub(crate) locked: bool,
    pub(crate) problem: Option<String>,
    pub(crate) last: Last,
    pub(crate) counters: Counters,
}

impl Mirror {
    pub fn new(client: SyncClient, reserved: Option<&'static str>) -> Mirror {
        Mirror {
            root_rotation_owed: false,
            client,
            reserved,
            registered: BTreeSet::new(),
            halt: None,
            deferred: Vec::new(),
            diverged: BTreeSet::new(),
            refused_imports: BTreeSet::new(),
            unsaved: true,
            import_due: true,
            purge_due: false,
            import_waiting: 0,
            passes: 0,
            locked: false,
            problem: None,
            last: Last {
                code: "starting",
                message: "sync is starting".to_string(),
                at: None,
                retry_at: None,
            },
            counters: Counters::default(),
        }
    }

    /// The state [`Mirror::save`] wrote for this account under the same `format`.
    pub fn load(
        bytes: &[u8],
        format: &str,
        account: &str,
        keys: DeviceKeys,
        reserved: Option<&'static str>,
    ) -> Result<Mirror, LoadError> {
        let (client, registered, halt) = load_state(bytes, format, account, keys)?;
        Ok(Mirror {
            registered,
            halt,
            ..Mirror::new(client, reserved)
        })
    }

    pub fn save(&self, format: &str) -> Result<Vec<u8>, String> {
        encode_state(
            format,
            self.client.account(),
            self.halt.and_then(Halt::persisted),
            &self.registered,
            self.client.snapshot(),
        )
    }

    pub fn client(&self) -> &SyncClient {
        &self.client
    }

    /// May a pass run? After a halt only a person's own try goes on, and only when the halt was the server's claim.
    pub fn may_pass(&mut self, manual: bool) -> bool {
        match self.halt {
            None => true,
            Some(Halt::ServerContradictsRoster) if manual => {
                self.halt = None;
                true
            }
            Some(_) => false,
        }
    }

    /// One pass: what the vault wrote goes out, what other devices wrote comes in. Read the outcome from `status`.
    pub fn pass<D: Door>(
        &mut self,
        door: &mut D,
        server: &dyn SyncServer,
        manual: bool,
        now_ms: u64,
    ) {
        if !self.may_pass(manual) {
            return;
        }
        self.problem = None;
        self.passes = self.passes.saturating_add(1);
        if manual || self.passes == 1 || self.passes.is_multiple_of(RECONCILE_EVERY) {
            if let Err(fail) = self.reconcile(door) {
                self.fail(fail);
            }
        }
        if !self.locked {
            if let Err(fail) = self.rotations(door) {
                self.fail(fail);
            }
            self.retry_deferred(door);
            let now = now_ms / 1000;
            match self.client.sync(server, now_ms) {
                Ok(report) => self.accept(report, now),
                Err(error) => self.refused(&error),
            }
            if self.halt.is_none() && (self.import_due || self.purge_due) {
                if let Err(fail) = self.import_remote(door, now) {
                    self.fail(fail);
                }
            }
        }
        self.unsaved = true;
    }

    /// Did the last pass finish with nothing left to tell the server about the device list?
    pub fn settled(&self) -> bool {
        self.last.code == "ok" && self.client.pending_roster_entries().is_empty()
    }

    /// Takes over the collection keys a recovery code's device holds. Returns the ones it could not
    /// ([`SyncClient::adopt_recovery_wraps`]).
    pub fn adopt_recovery(
        &mut self,
        recovery: &DeviceKeys,
        wraps: &[KeyWrap],
    ) -> crate::Result<BTreeSet<(String, u64)>> {
        self.unsaved = true;
        self.import_due = true;
        self.client.adopt_recovery_wraps(recovery, wraps)
    }

    /// Makes `recovery` the account's one recovery device and rotates what the old one's end owes.
    pub fn replace_recovery<D: Door>(
        &mut self,
        door: &mut D,
        recovery: &DeviceKeys,
    ) -> Result<(), Fail> {
        self.client.enroll_recovery(recovery)?;
        self.unsaved = true;
        self.rotations(door).map(|_| ())
    }

    /// What a window shows of sync, without secrets.
    pub fn status(&self) -> Value {
        let state = if self.halt.is_some() {
            "halted"
        } else {
            match self.last.code {
                "ok" => "idle",
                "starting" => "starting",
                "backoff" => "backoff",
                _ => "error",
            }
        };
        let delete_conflicts = self
            .client
            .conflicts()
            .iter()
            .filter(|view| view.heads.iter().any(|h| h.kind == OpKind::Delete))
            .count();
        json!({
            "root_device": self.client.roster().root().as_str(),
            "state": state,
            "code": self.halt.map_or(self.last.code, Halt::code),
            "message": self.last.message,
            "problem": self.problem,
            "account": self.client.account(),
            "device_id": self.client.id().as_str(),
            "member": self.client.is_member(),
            "last_sync_at": self.last.at,
            "retry_at": self.last.retry_at,
            "head_seq": self.client.applied_seq(),
            "pinned_seq": self.client.pinned_seq(),
            "pending_ops": self.client.pending_ops().len(),
            "conflicts": self.client.conflicts().len(),
            "delete_conflicts": delete_conflicts,
            "refused_ops": self.client.refused_from_log(),
            "missing_items": self
                .client
                .items_without_content()
                .into_iter()
                .map(|(collection, item)| json!({ "collection": collection, "item": item }))
                .collect::<Vec<_>>(),
            "rotation_owed": self.client.rotation_demands().len(),
            // A revocation whose root key rotation waits for the master password (the vault was opened another way).
            // Writes go on; the window asks the person to unlock with the password.
            "root_rotation_owed": self.root_rotation_owed,
            "active_devices": self.client.roster().active_ids().len(),
            "deferred_exports": self.deferred.len(),
            "diverged_exports": self.diverged.len(),
            "dropped_exports": self.counters.overflow,
            "import_waiting": self.import_waiting,
            "import_refused": self.refused_imports.len(),
            "rejected_ops": self.counters.rejected,
            "roster_refused": self.counters.roster_refused,
            "wraps_refused": self.counters.wraps_refused,
            "roster_contention": self.counters.contention,
        })
    }

    pub(crate) fn fail(&mut self, fail: Fail) {
        match fail {
            Fail::Locked => self.locked = true,
            Fail::Other(message) => self.problem = Some(message),
        }
    }

    pub(crate) fn accept(&mut self, report: SyncReport, now: u64) {
        self.counters.rejected += report.rejected.len();
        self.counters.roster_refused += report.roster_refused.len();
        self.counters.wraps_refused += report.wraps_refused;
        self.counters.contention = report.roster_contention;
        if let Some((_, reason)) = report.rejected.first() {
            self.problem = Some(format!(
                "the server refused {} change(s), which stay on this device and are tried again: {reason}",
                report.rejected.len()
            ));
        }
        if report.pulled_ops > 0 || report.wraps_accepted > 0 {
            self.import_due = true;
        }
        if report.purged_items > 0 {
            self.purge_due = true;
        }
        // Refused at the door: nothing of this device can be sent until its enrolment is taken.
        if let Some((_, code)) = report.roster_refused.first() {
            if !self.client.is_member() {
                let another = code == "account_mismatch";
                self.last = Last {
                    code: if another {
                        "account_mismatch"
                    } else {
                        "server_refused"
                    },
                    message: if another {
                        "the sign-in is for another account than this vault's".to_string()
                    } else {
                        format!("the server refused this device: {code}")
                    },
                    at: self.last.at,
                    retry_at: None,
                };
                return;
            }
        }
        let waiting = report.deferred_until_ms;
        self.last = Last {
            code: if waiting.is_some() { "backoff" } else { "ok" },
            message: if waiting.is_some() {
                "sync is waiting out a retry delay".to_string()
            } else {
                "synced".to_string()
            },
            at: if waiting.is_some() {
                self.last.at
            } else {
                Some(now)
            },
            retry_at: waiting.map(|ms| ms / 1000),
        };
    }

    /// A failed pass. A rollback, a fork and the end of this device's membership stop sync until the person acts: a
    /// rollback is never retried. A server that contradicts the roster stops automatic passes; only the person's
    /// `vault.sync.now` tries again.
    pub(crate) fn refused(&mut self, error: &SyncError) {
        self.halt = Halt::from_error(error);
        self.last = Last {
            code: code_for(error),
            message: error.to_string(),
            at: self.last.at,
            retry_at: None,
        };
    }

    pub(crate) fn retry_deferred<D: Door>(&mut self, door: &mut D) {
        for export in std::mem::take(&mut self.deferred) {
            self.enqueue(door, export);
        }
    }

    /// Brings the client in line with the vault: collections and their key epochs, revisions the engine wrote that
    /// never reached the queue, and items the vault deleted.
    pub(crate) fn reconcile<D: Door>(&mut self, door: &mut D) -> Result<(), Fail> {
        let client = &self.client;
        let reserved = self.reserved;
        let facts = door.with(|v| gather(v, client, reserved))?;
        for collection in &facts.collections {
            self.sync_collection(collection);
        }
        for export in facts.exports {
            if !self
                .deferred
                .iter()
                .any(|d| d.vault_revision == export.vault_revision)
            {
                self.enqueue(door, export);
            }
        }
        for (collection, item) in facts.deleted {
            self.delete(&collection, &item);
        }
        if facts.untraced > 0 {
            self.problem = Some(format!(
                "{} synced items have no trace in this vault file, which may be an older copy; nothing was deleted elsewhere",
                facts.untraced
            ));
        }
        Ok(())
    }

    /// Registers a collection's keys with the client, or moves the client to the vault's newer epoch.
    pub(crate) fn sync_collection(&mut self, collection: &CollectionFacts) {
        self.client
            .set_collection_name(&collection.id, &collection.name);
        let first = !self.registered.contains(&collection.id);
        for key in &collection.keys {
            let epoch = key.epoch();
            let have = self.client.key_book().current_epoch(&collection.id);
            let result: Result<(), SyncError> = if first {
                if epoch < collection.current {
                    self.client
                        .load_collection_key(&collection.id, epoch, key.expose())
                } else if epoch == collection.current {
                    match self
                        .client
                        .register_collection_at(&collection.id, epoch, key.expose())
                    {
                        // `Refused`: the collection is already registered (its key arrived by wrap first).
                        Ok(_) | Err(SyncError::Refused(_)) => {
                            self.registered.insert(collection.id.clone());
                            self.unsaved = true;
                            Ok(())
                        }
                        Err(e) => Err(e),
                    }
                } else {
                    Ok(())
                }
            } else {
                match have {
                    None => self
                        .client
                        .load_collection_key(&collection.id, epoch, key.expose()),
                    Some(h) if epoch == h.saturating_add(1) && epoch == collection.current => self
                        .client
                        .rotate_collection_at(&collection.id, epoch, key.expose())
                        .map(|_| ()),
                    Some(h) if epoch > h => {
                        self.client
                            .load_collection_key(&collection.id, epoch, key.expose())
                    }
                    Some(_) => Ok(()),
                }
            };
            if let Err(e) = result {
                self.problem = Some(format!("collection keys: {e}"));
            }
        }
    }

    /// Queues a revision the vault wrote. Held back, never forced, when the vault's parents are not the heads this
    /// client has: queuing it would make a silent last-writer-wins of a fork the vault shows as a conflict.
    pub fn enqueue<D: Door>(&mut self, door: &mut D, export: Export) {
        // A reconcile and a write raced, and the other one queued it. It is a synced head itself now, so it would seem
        // to diverge from the heads and wait for ever.
        if self
            .client
            .revision_map()
            .sync_revision(&export.vault_revision)
            .is_some()
        {
            self.diverged.remove(&export.vault_revision);
            return;
        }
        let export = if self.diverges(&export) {
            // The item was saved again since, and that newer revision is queued: it carries this one's change.
            match self.newest_is_queued(door, &export.item) {
                Ok(true) => {
                    self.diverged.remove(&export.vault_revision);
                    return;
                }
                Ok(false) => {}
                Err(fail) => self.fail(fail),
            }
            match self.supersede(door, &export) {
                Ok(Some(newer)) => newer,
                Ok(None) => export,
                Err(fail) => {
                    self.fail(fail);
                    export
                }
            }
        } else {
            export
        };
        if self.diverges(&export) {
            self.diverged.insert(export.vault_revision.clone());
            self.defer(
                export,
                "the revision does not follow the synced heads".to_string(),
            );
            return;
        }
        let queued = self.client.put_revision(
            &export.collection,
            &export.item,
            &export.vault_revision,
            export.epoch,
            export.bytes.clone(),
        );
        match queued {
            Ok(_) => {
                self.diverged.remove(&export.vault_revision);
                self.unsaved = true;
            }
            Err(e) => self.defer(export, e.to_string()),
        }
    }

    /// Is the vault's one live head of `item` queued or synced already?
    fn newest_is_queued<D: Door>(&self, door: &mut D, item: &str) -> Result<bool, Fail> {
        let map = self.client.revision_map();
        door.with(|v| match v.heads(item).as_deref() {
            Ok([head]) => Ok(!head.tombstone && map.sync_revision(&head.revision).is_some()),
            Err(VaultError::Locked) => Err(Fail::Locked),
            _ => Ok(false),
        })
    }

    /// The vault may have replaced the synced revision more than once since: its one head then goes out naming the
    /// synced heads as its parents, those under collections the item has left included, so that a device holding any
    /// of them takes it. `None` while a synced head of its collection has not reached the vault, while there is none
    /// to name, or when the vault shows a conflict.
    pub(crate) fn supersede<D: Door>(
        &self,
        door: &mut D,
        export: &Export,
    ) -> Result<Option<Export>, Fail> {
        let view = self.client.item(&export.collection, &export.item);
        let map = self.client.revision_map();
        let Some(mut replaced) = view
            .map(|v| v.heads.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|h| map.vault_revision(&h.revision).map(str::to_string))
            .collect::<Option<Vec<String>>>()
        else {
            return Ok(None);
        };
        // A head elsewhere that never reached this vault is another device's change: it is not named.
        replaced.extend(
            self.heads_elsewhere(export)
                .into_iter()
                .filter_map(|head| map.vault_revision(head))
                .map(str::to_string),
        );
        if replaced.is_empty() {
            return Ok(None);
        }
        door.with(|v| {
            match v.heads(&export.item).as_deref() {
                Ok([head]) if !head.tombstone => {}
                Err(VaultError::Locked) => return Err(Fail::Locked),
                _ => return Ok(None),
            }
            match v.export_superseding(&export.item, &replaced) {
                Ok(envelope) => Ok(Some(export_of(&envelope)?)),
                Err(VaultError::Locked) => Err(Fail::Locked),
                Err(_) => Ok(None),
            }
        })
    }

    pub(crate) fn defer(&mut self, export: Export, why: String) {
        self.problem = Some(format!("a change is waiting to be queued: {why}"));
        if self
            .deferred
            .iter()
            .any(|d| d.vault_revision == export.vault_revision)
        {
            return;
        }
        if self.deferred.len() >= MAX_DEFERRED {
            self.deferred.remove(0);
            self.counters.overflow += 1;
        }
        self.deferred.push(export);
    }

    /// The sync heads the item has under other collections: the sync layer keeps each collection an item was in as
    /// an item of its own.
    fn heads_elsewhere(&self, export: &Export) -> BTreeSet<&str> {
        self.client
            .key_book()
            .collections()
            .iter()
            .filter(|collection| **collection != export.collection)
            .filter_map(|collection| self.client.item(collection, &export.item))
            .flat_map(|view| view.heads.iter().map(|h| h.revision.as_str()))
            .collect()
    }

    /// Whether the revision does not follow the synced heads. Its vault parents, translated to sync revisions, must
    /// name every head of its collection and, beyond those, only heads the item has under other collections. In a
    /// collection that is new to a moved item they must all be synced revisions.
    pub(crate) fn diverges(&self, export: &Export) -> bool {
        let view = self.client.item(&export.collection, &export.item);
        let elsewhere = self.heads_elsewhere(export);
        if view.is_none() && elsewhere.is_empty() {
            return false;
        }
        let Some(parents) = self.client.revision_map().sync_parents(&export.parents) else {
            return true;
        };
        let parents: BTreeSet<&str> = parents.iter().map(String::as_str).collect();
        let Some(view) = view else {
            return parents.is_empty();
        };
        let heads: BTreeSet<&str> = view.heads.iter().map(|h| h.revision.as_str()).collect();
        !heads.is_subset(&parents) || !parents.difference(&heads).all(|p| elsewhere.contains(p))
    }

    pub fn delete(&mut self, collection: &str, item: &str) {
        match self.client.delete(collection, item) {
            Ok(_) => self.unsaved = true,
            Err(SyncError::UnknownItem | SyncError::ItemTombstoned) => {}
            Err(e) => self.problem = Some(format!("a delete could not be queued: {e}")),
        }
    }

    /// The user resolved a conflict in the vault. The merge goes out naming every sync head as a parent; if the
    /// client sees no conflict it falls back to an ordinary write (and the divergence guard).
    pub fn resolve<D: Door>(
        &mut self,
        door: &mut D,
        collection: &str,
        item: &str,
        export: Option<Export>,
    ) {
        match export {
            Some(export) => {
                let merged = self
                    .client
                    .resolve(collection, item, Some(export.bytes.clone()));
                let bound = match merged {
                    Ok(receipt) => self.client.bind_remote(
                        &receipt.revision,
                        &export.vault_revision,
                        export.epoch,
                    ),
                    Err(e) => Err(e),
                };
                match bound {
                    Ok(()) => self.unsaved = true,
                    Err(_) => self.enqueue(door, export),
                }
            }
            None => match self.client.resolve(collection, item, None) {
                Ok(_) => self.unsaved = true,
                Err(_) => self.delete(collection, item),
            },
        }
    }

    /// A device that holds the root key is about to be revoked here, so the root key will be due. Recorded before the
    /// revocation, so that nothing in between can lose it. The record names the device: while it is still on the list
    /// the revocation did not happen, and [`Mirror::rotations`] drops the record without rotating (a rotation for
    /// nothing would end the recovery code, which is made from the root). A collection remembers only the last
    /// revocation it owes a key for: this record also keeps an earlier member's from being lost behind a later sign-in
    /// device's.
    pub(crate) fn owe_root_rotation<D: Door>(
        &mut self,
        door: &mut D,
        device: &DeviceId,
    ) -> Result<(), Fail> {
        door.with(|v| {
            let mut owed = v
                .local_record(ROOT_ROTATION_OWED)?
                .map(|record| record.to_vec())
                .unwrap_or_default();
            if !owed.is_empty() {
                owed.push(b' ');
            }
            owed.extend_from_slice(device.as_str().as_bytes());
            Ok(v.set_local_record(ROOT_ROTATION_OWED, Some(&owed))?)
        })?;
        self.root_rotation_owed = true;
        Ok(())
    }

    /// The revoker rotates: every collection that owes a new epoch because of a revocation this device made gets
    /// one in the vault, and the client wraps it to the devices that remain.
    pub(crate) fn rotations<D: Door>(&mut self, door: &mut D) -> Result<usize, Fail> {
        let me = self.client.id().clone();
        let owed: Vec<_> = self
            .client
            .rotation_demands()
            .into_iter()
            .filter(|d| d.revoked_by == me)
            .collect();
        // Only a device that held the root key makes it due. A replaced recovery code or sign-in device did not, and
        // rotating for one would break the new one, which is made from the root.
        let roster = self.client.roster();
        let mine = owed
            .iter()
            .any(|d| !roster.is_recovery(&d.revoked) && !roster.is_sign_in(&d.revoked));
        let registered: Vec<String> = self.client.key_book().collections();
        let mut waiting = false;
        let fresh = door.with(|v| {
            if mine {
                v.set_local_record(ROOT_ROTATION_OWED, Some(b"1"))?;
            }
            // The revoked device holds the root key too. Rotating it moves every collection to a new epoch, and needs
            // the password's keys: without them the collections rotate now and the root at the next password unlock.
            let mut fresh = Vec::new();
            // Every device the record names is still on the list: none of those revocations happened.
            let stale = v
                .local_record(ROOT_ROTATION_OWED)?
                .is_some_and(|record| !rotation_due(&record, |id| roster.is_active(id)));
            if stale {
                v.set_local_record(ROOT_ROTATION_OWED, None)?;
            }
            if v.local_record(ROOT_ROTATION_OWED)?.is_some() && v.master_keys().is_some() {
                for (collection, epoch) in v.rotate_root()?.epochs {
                    if registered.contains(&collection) {
                        fresh.push(v.export_collection_key(&collection, epoch)?);
                    }
                }
                v.set_local_record(ROOT_ROTATION_OWED, None)?;
                return Ok(fresh);
            }
            waiting = v.local_record(ROOT_ROTATION_OWED)?.is_some();
            for demand in &owed {
                // Already past the epoch the revoked device holds (a reconcile will load it).
                match v.collection_epoch(&demand.collection) {
                    Ok(epoch) if epoch <= demand.from_epoch => {}
                    Ok(_) | Err(VaultError::Unknown(_)) => continue,
                    Err(e) => return Err(e.into()),
                }
                let epoch = v.rotate_collection(&demand.collection)?;
                fresh.push(v.export_collection_key(&demand.collection, epoch)?);
            }
            Ok(fresh)
        })?;
        self.root_rotation_owed = waiting;
        let mut done = 0;
        for key in fresh {
            self.client
                .rotate_collection_at(key.collection(), key.epoch(), key.expose())?;
            self.unsaved = true;
            done += 1;
        }
        Ok(done)
    }

    /// Applies what the pass verified: collection keys that arrived by wrap, then every revision and tombstone
    /// another device wrote, in log order, so a revision's parents are in the vault before it is. A tombstone is
    /// applied only where it is the item's one head, and only after the sync layer verified it.
    pub(crate) fn import_remote<D: Door>(&mut self, door: &mut D, now: u64) -> Result<(), Fail> {
        let client = &self.client;
        door.with(|v| adopt_keys(v, client, &self.registered))?;
        let plan = self.plan_import();
        let purge = self.purge_due;
        let imported = door.with(|v| apply_incoming(v, &plan, purge, now))?;
        for (sync_revision, vault_revision, epoch) in &imported.bound {
            if let Err(e) = self
                .client
                .bind_remote(sync_revision, vault_revision, *epoch)
            {
                self.problem = Some(format!("a revision could not be bound: {e}"));
            }
        }
        self.refused_imports.extend(imported.refused);
        self.import_waiting = imported.waiting;
        self.import_due = imported.waiting > 0;
        self.purge_due = false;
        self.unsaved = true;
        Ok(())
    }

    pub(crate) fn plan_import(&self) -> Vec<Incoming> {
        let refused: BTreeSet<String> = self
            .client
            .refused()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let me = self.client.id().clone();
        let map = self.client.revision_map();
        let ops = self.client.snapshot().ops;
        // Verified puts whose content compaction removed: only their signed parents are left of them.
        let emptied: BTreeMap<String, Vec<String>> = ops
            .iter()
            .map(|stored| &stored.op)
            .filter(|op| {
                op.kind == OpKind::Put && op.ciphertext.is_empty() && !refused.contains(&op.op_id)
            })
            .map(|op| (op.revision.clone(), op.parents.clone()))
            .collect();
        let mut plan: Vec<Incoming> = ops
            .into_iter()
            .filter_map(|stored| {
                let seq = stored.server_seq?;
                let op = stored.op;
                if op.device == me
                    || op.account != self.client.account()
                    || refused.contains(&op.op_id)
                    || self.refused_imports.contains(&op.revision)
                {
                    return None;
                }
                match op.kind {
                    // Superseded rows emptied by server compaction carry no ciphertext to import.
                    OpKind::Put if op.ciphertext.is_empty() => return None,
                    OpKind::Put if map.vault_revision(&op.revision).is_some() => return None,
                    OpKind::Delete if !self.is_clean_delete(&op) => return None,
                    _ => {}
                }
                // A parent that was emptied before this vault got it stands for its own parents, over any number.
                let mut walk = op.parents;
                let mut seen = BTreeSet::new();
                let mut parents = Vec::new();
                let mut compacted = false;
                while let Some(parent) = walk.pop() {
                    if !seen.insert(parent.clone()) {
                        continue;
                    }
                    let vault = map.vault_revision(&parent).map(str::to_string);
                    match emptied.get(&parent) {
                        Some(before) if vault.is_none() => {
                            compacted = true;
                            walk.extend(before.iter().cloned());
                        }
                        _ => parents.push((parent, vault)),
                    }
                }
                Some(Incoming {
                    parents,
                    compacted,
                    seq,
                    sync_revision: op.revision,
                    kind: op.kind,
                    collection: op.collection,
                    item: op.item,
                    epoch: op.key_epoch,
                    ciphertext: op.ciphertext,
                })
            })
            .collect();
        plan.sort_by_key(|incoming| incoming.seq);
        plan
    }

    /// The tombstone is the item's one head: nothing concurrent with it, so the vault may delete.
    pub(crate) fn is_clean_delete(&self, op: &SignedOp) -> bool {
        self.client
            .item(&op.collection, &op.item)
            .is_some_and(|view| {
                view.heads.len() == 1 && view.heads.iter().all(|h| h.revision == op.revision)
            })
    }
}

/// The status code of a sync error. `rollback`, `fork`, `self_revoked` and `server_contradicts_roster` are distinct
/// on purpose: each needs a different reaction from the person.
pub(crate) fn code_for(error: &SyncError) -> &'static str {
    match error {
        SyncError::Rollback => "rollback",
        SyncError::Fork => "fork",
        SyncError::SelfRevoked => "self_revoked",
        SyncError::ServerContradictsRoster => "server_contradicts_roster",
        SyncError::NonContiguous | SyncError::CheckpointMismatch => "inconsistent",
        SyncError::Transport(TransportError::Unavailable { .. }) => "offline",
        SyncError::Transport(TransportError::Refused {
            code: RefusalCode::Auth(_),
            ..
        }) => "auth",
        SyncError::Transport(TransportError::Refused { .. })
        | SyncError::Transport(TransportError::Rejected(_)) => "server_refused",
        _ => "error",
    }
}

/// Why a step could not finish. `Locked` ends the actor: the vault locked under it.
pub enum Fail {
    Locked,
    Other(String),
}

impl From<VaultError> for Fail {
    fn from(error: VaultError) -> Fail {
        match error {
            VaultError::Locked => Fail::Locked,
            other => Fail::Other(other.to_string()),
        }
    }
}

impl From<SyncError> for Fail {
    fn from(error: SyncError) -> Fail {
        Fail::Other(error.to_string())
    }
}

/// One vault revision, exported right after the vault wrote it.
pub struct Export {
    pub(crate) collection: String,
    pub(crate) item: String,
    pub(crate) vault_revision: String,
    pub(crate) epoch: u64,
    /// The vault ids of the revision's parents (`RevisionEnvelope::parents`).
    pub(crate) parents: Vec<String>,
    /// `RevisionEnvelope::to_bytes`: ciphertext only.
    pub(crate) bytes: Vec<u8>,
}

/// The single live head of `item`, exported. `None` when the item is absent, deleted or in conflict, and (with
/// `client`) when the head is already bound to a sync revision.
pub fn export_head(
    vault: &mut Vault,
    item: &str,
    client: Option<&SyncClient>,
) -> Result<Option<Export>, Fail> {
    let heads = match vault.heads(item) {
        Ok(heads) => heads,
        Err(VaultError::Unknown(_)) => return Ok(None),
        Err(other) => return Err(other.into()),
    };
    let head = match heads.as_slice() {
        [only] if !only.tombstone => only,
        _ => return Ok(None),
    };
    if client.is_some_and(|c| c.revision_map().sync_revision(&head.revision).is_some()) {
        return Ok(None);
    }
    let envelope = vault.export_revision(item, &head.revision)?;
    export_of(&envelope).map(Some)
}

pub(crate) fn export_of(envelope: &RevisionEnvelope) -> Result<Export, Fail> {
    Ok(Export {
        collection: envelope.collection().to_string(),
        item: envelope.item().to_string(),
        vault_revision: envelope.revision().to_string(),
        epoch: envelope.epoch(),
        parents: envelope.parents().to_vec(),
        bytes: envelope.to_bytes()?,
    })
}

/// Why the actor stopped syncing by itself. The first three are never retried, and survive a restart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Halt {
    Rollback,
    Fork,
    SelfRevoked,
    ServerContradictsRoster,
}

impl Halt {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Halt::Rollback => "rollback",
            Halt::Fork => "fork",
            Halt::SelfRevoked => "self_revoked",
            Halt::ServerContradictsRoster => "server_contradicts_roster",
        }
    }

    /// Kept in the state file. A server that contradicts the roster is a claim the next pass re-checks; the
    /// other three are findings that need the person.
    pub(crate) fn persisted(self) -> Option<&'static str> {
        match self {
            Halt::ServerContradictsRoster => None,
            other => Some(other.code()),
        }
    }

    pub(crate) fn parse(code: &str) -> Option<Halt> {
        [Halt::Rollback, Halt::Fork, Halt::SelfRevoked]
            .into_iter()
            .find(|h| h.code() == code)
    }

    pub(crate) fn from_error(error: &SyncError) -> Option<Halt> {
        match error {
            SyncError::Rollback => Some(Halt::Rollback),
            SyncError::Fork => Some(Halt::Fork),
            SyncError::SelfRevoked => Some(Halt::SelfRevoked),
            SyncError::ServerContradictsRoster => Some(Halt::ServerContradictsRoster),
            _ => None,
        }
    }
}

pub(crate) struct Last {
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) at: Option<u64>,
    pub(crate) retry_at: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Counters {
    pub(crate) rejected: usize,
    pub(crate) roster_refused: usize,
    pub(crate) wraps_refused: usize,
    pub(crate) contention: bool,
    pub(crate) overflow: usize,
}

pub(crate) struct CollectionFacts {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) current: u64,
    /// Every epoch the vault holds, oldest first.
    pub(crate) keys: Vec<CollectionKeyExport>,
}

#[derive(Default)]
pub(crate) struct Facts {
    pub(crate) collections: Vec<CollectionFacts>,
    pub(crate) exports: Vec<Export>,
    /// Synced items the vault no longer has.
    pub(crate) deleted: Vec<(String, String)>,
    /// Synced items the vault file has no trace of.
    pub(crate) untraced: usize,
}

/// A revision or tombstone another device wrote, not yet applied to the vault.
pub(crate) struct Incoming {
    pub(crate) seq: u64,
    pub(crate) sync_revision: String,
    pub(crate) kind: OpKind,
    pub(crate) collection: String,
    pub(crate) item: String,
    pub(crate) epoch: u64,
    pub(crate) ciphertext: Vec<u8>,
    /// The operation's parents: each sync revision, with its vault revision when already bound. An emptied parent
    /// this vault never got is replaced by its nearest ancestors that were not.
    pub(crate) parents: Vec<(String, Option<String>)>,
    /// Whether any parent was replaced that way.
    pub(crate) compacted: bool,
}

#[derive(Default)]
pub(crate) struct Imported {
    /// (sync revision, vault revision, epoch) to bind.
    pub(crate) bound: Vec<(String, String, u64)>,
    /// Sync revisions the vault refused for good.
    pub(crate) refused: Vec<String>,
    /// Not importable yet (a key or collection is missing).
    pub(crate) waiting: usize,
}

/// The state file's bytes: the client's snapshot, which collections are registered, and any halt.
pub(crate) fn encode_state(
    format: &str,
    account: &str,
    halt: Option<&str>,
    registered: &BTreeSet<String>,
    snapshot: Snapshot,
) -> Result<Vec<u8>, String> {
    let snapshot = serde_json::to_value(snapshot)
        .map_err(|e| format!("the sync state could not be encoded: {e}"))?;
    let document = json!({
        "format": format,
        "account": account,
        "halt": halt,
        "registered": registered.iter().collect::<Vec<_>>(),
        "snapshot": snapshot,
    });
    serde_json::to_vec(&document).map_err(|e| format!("the sync state could not be encoded: {e}"))
}

/// Reads the state file. A file that is damaged, or belongs to another vault account, stops sync: starting again
/// from nothing would reset every rollback and fork protection the file carries.
pub(crate) fn load_state(
    bytes: &[u8],
    format: &str,
    account: &str,
    keys: DeviceKeys,
) -> Result<(SyncClient, BTreeSet<String>, Option<Halt>), LoadError> {
    let unreadable = || load_error("state", "the sync state file is not readable");
    let doc: Value = serde_json::from_slice(bytes).map_err(|_| unreadable())?;
    if doc.get("format").and_then(Value::as_str) != Some(format) {
        return Err(unreadable());
    }
    if doc.get("account").and_then(Value::as_str) != Some(account) {
        return Err(load_error(
            "state",
            "the sync state belongs to another vault account",
        ));
    }
    let snapshot: Snapshot =
        serde_json::from_value(doc.get("snapshot").cloned().unwrap_or(Value::Null))
            .map_err(|_| unreadable())?;
    let registered: BTreeSet<String> = doc
        .get("registered")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let halt = doc
        .get("halt")
        .and_then(Value::as_str)
        .and_then(Halt::parse);
    let client = SyncClient::restore(account, keys, SyncConfig::default(), &snapshot)
        .map_err(|e| load_error(code_for(&e), e.to_string()))?;
    Ok((client, registered, halt))
}

/// Reads what sync needs from the vault in one piece: collections with their keys, unbound heads exported, and the
/// synced items the vault has deleted. The reserved collection is never synced.
pub(crate) fn gather(
    vault: &mut Vault,
    client: &SyncClient,
    reserved: Option<&str>,
) -> Result<Facts, Fail> {
    let all = vault.collections()?;
    let agent = all
        .iter()
        .find(|c| Some(c.name.as_str()) == reserved)
        .map(|c| c.id.clone());
    let mut facts = Facts::default();
    for collection in all
        .iter()
        .filter(|c| agent.as_deref() != Some(c.id.as_str()))
    {
        let current = vault.collection_epoch(&collection.id)?;
        let mut keys = Vec::new();
        for epoch in vault.collection_epochs(&collection.id)? {
            keys.push(vault.export_collection_key(&collection.id, epoch)?);
        }
        facts.collections.push(CollectionFacts {
            id: collection.id.clone(),
            name: collection.name.clone(),
            current,
            keys,
        });
    }
    let trashed = vault.trashed()?.into_iter().map(|t| t.summary);
    for summary in vault.list()?.into_iter().chain(trashed) {
        if agent.as_deref() == Some(summary.collection.as_str()) {
            continue;
        }
        if let Some(export) = export_head(vault, &summary.id, Some(client))? {
            facts.exports.push(export);
        }
    }
    for view in client.items() {
        let Some(head) = view.heads.first() else {
            continue;
        };
        let live_and_bound = view.heads.len() == 1
            && head.kind == OpKind::Put
            && client
                .revision_map()
                .vault_revision(&head.revision)
                .is_some();
        // A collection the vault does not hold is away or not adopted yet: nothing was deleted.
        if !live_and_bound || !all.iter().any(|c| c.id == view.collection) {
            continue;
        }
        // A delete leaves its mark in the file. No trace at all means the file is older than this state (a copy put
        // back by hand): sending that on as a delete would destroy what the other devices still have.
        if !vault.has_record(&view.item) {
            facts.untraced += 1;
            continue;
        }
        match vault.heads(&view.item) {
            Err(VaultError::Unknown(_)) => facts
                .deleted
                .push((view.collection.clone(), view.item.clone())),
            Err(VaultError::Locked) => return Err(Fail::Locked),
            _ => {}
        }
    }
    // A moved item has a synced entry in each collection it was in. The delete of where it last was goes first: a
    // device that has the move applies it, and then finds nothing to refuse in the older ones.
    facts.deleted.sort_by_key(|(collection, item)| {
        vault.collection_of(item).ok().as_ref() != Some(collection)
    });
    Ok(facts)
}

/// A name for a collection that arrived by key distribution: only its id and keys travel, not its name.
pub(crate) fn placeholder_name(collection: &str) -> String {
    let short: String = collection
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    format!("Synced vault {short}")
}

/// Collections and key epochs the client holds that the vault does not: adopt the collection, or import the key.
pub(crate) fn adopt_keys(
    vault: &mut Vault,
    client: &SyncClient,
    registered: &BTreeSet<String>,
) -> Result<(), Fail> {
    let book = client.key_book();
    for collection in book.collections() {
        let epochs = book.epochs(&collection);
        match vault.collection_epochs(&collection) {
            Ok(have) => {
                for epoch in epochs.iter().filter(|e| !have.contains(e)) {
                    if let Some(key) = book.key(&collection, *epoch) {
                        vault.import_collection_key(&collection, *epoch, key)?;
                    }
                }
            }
            // This vault had it and it left (travel): it comes back from its file, not from here.
            Err(VaultError::Unknown(_)) if registered.contains(&collection) => {}
            Err(VaultError::Unknown(_)) => {
                let mut ordered = epochs.iter();
                if let Some(first) = ordered.next() {
                    if let Some(key) = book.key(&collection, *first) {
                        let name = book
                            .collection_name(&collection)
                            .map(str::to_owned)
                            .unwrap_or_else(|| placeholder_name(&collection));
                        vault.adopt_collection(&collection, &name, *first, key)?;
                    }
                    for epoch in ordered {
                        if let Some(key) = book.key(&collection, *epoch) {
                            vault.import_collection_key(&collection, *epoch, key)?;
                        }
                    }
                }
            }
            Err(other) => return Err(other.into()),
        }
    }
    Ok(())
}

/// The vault revisions known to come before a put across emptied ones. Empty when none were emptied: its
/// envelope's own parents then say it all.
fn ancestors(incoming: &Incoming, bound: &[(String, String, u64)]) -> Vec<String> {
    if !incoming.compacted {
        return Vec::new();
    }
    let parents = incoming.parents.iter();
    parents
        .filter_map(|(sync, vault)| {
            let now = || bound.iter().find(|b| &b.0 == sync).map(|b| b.1.clone());
            vault.clone().or_else(now)
        })
        .collect()
}

/// Whether `head` is the vault revision of one of the operation's parents, bound before or in this import.
fn follows(incoming: &Incoming, head: &str, bound: &[(String, String, u64)]) -> bool {
    incoming.parents.iter().any(|(sync, vault)| {
        let now = || bound.iter().find(|b| &b.0 == sync).map(|b| b.1.as_str());
        vault.as_deref().or_else(now) == Some(head)
    })
}

/// Imports the planned revisions and applies the planned tombstones. A revision whose key or collection is missing
/// waits; one the vault refuses, or whose envelope names another item or epoch than the signed operation, is
/// refused for good. `purge` also drops the tombstones the sync layer collected.
pub(crate) fn apply_incoming(
    vault: &mut Vault,
    plan: &[Incoming],
    purge: bool,
    now: u64,
) -> Result<Imported, Fail> {
    let mut done = Imported::default();
    // Puts of this plan that are still waiting: a delete that follows one waits with it.
    let mut unmet = BTreeSet::new();
    for incoming in plan {
        match incoming.kind {
            OpKind::Put => {
                let envelope = match RevisionEnvelope::from_bytes(&incoming.ciphertext) {
                    Ok(envelope) => envelope,
                    Err(_) => {
                        done.refused.push(incoming.sync_revision.clone());
                        continue;
                    }
                };
                let matches_op = envelope.collection() == incoming.collection
                    && envelope.item() == incoming.item
                    && envelope.epoch() == incoming.epoch
                    && !envelope.is_tombstone();
                if !matches_op {
                    done.refused.push(incoming.sync_revision.clone());
                    continue;
                }
                let before = ancestors(incoming, &done.bound);
                match vault.import_revision_after(&envelope, now, &before) {
                    Ok(_) => done.bound.push((
                        incoming.sync_revision.clone(),
                        envelope.revision().to_string(),
                        envelope.epoch(),
                    )),
                    Err(VaultError::Locked) => return Err(Fail::Locked),
                    Err(VaultError::Unknown(_)) => {
                        unmet.insert(incoming.sync_revision.as_str());
                        done.waiting += 1;
                    }
                    Err(_) => done.refused.push(incoming.sync_revision.clone()),
                }
            }
            OpKind::Delete => match vault.heads(&incoming.item) {
                // Deletes only what its author had seen. A head it had not (the item was moved or changed since)
                // stays, also when the move is later undone and a restart has forgotten this refusal.
                Ok(heads) => match heads.as_slice() {
                    [head] if follows(incoming, &head.revision, &done.bound) => {
                        match vault.delete_at(&incoming.item, now) {
                            Ok(_) => {}
                            Err(VaultError::Locked) => return Err(Fail::Locked),
                            Err(_) => done.refused.push(incoming.sync_revision.clone()),
                        }
                    }
                    _ if incoming
                        .parents
                        .iter()
                        .any(|(p, _)| unmet.contains(p.as_str())) =>
                    {
                        done.waiting += 1
                    }
                    _ => done.refused.push(incoming.sync_revision.clone()),
                },
                // Not in this vault, or already deleted.
                Err(VaultError::Unknown(_)) => {}
                Err(VaultError::Locked) => return Err(Fail::Locked),
                Err(_) => done.refused.push(incoming.sync_revision.clone()),
            },
        }
    }
    if purge {
        vault.purge_tombstones(now)?;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::{ItemDraft, ItemKind, KdfParams};

    type TestRes = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_deleted_moved_item_is_deleted_first_where_it_last_was() -> TestRes {
        let kdf = KdfParams::minimum();
        let mut vault = Vault::create_in_memory("made up words for a test", "Personal", kdf)?;
        vault.add_collection("Work")?;
        let mut ids: Vec<String> = vault.collections()?.into_iter().map(|c| c.id).collect();
        // Deletes are found in id order: the item moves to the later id, so the old place is found first.
        ids.sort();
        let (Some(from), Some(to)) = (ids.first(), ids.last()) else {
            return Err("no collection".into());
        };
        let draft = |id: Option<String>, collection: &str| ItemDraft {
            id,
            collection: collection.into(),
            kind: ItemKind::Note,
            title: "synthetic".into(),
            username: None,
            origins: Vec::new(),
            fields: Default::default(),
            secrets: Default::default(),
            meta: None,
            keep_history: true,
        };
        let saved = vault.save(draft(None, from), 1)?;
        let client = SyncClient::create(
            vault.account(),
            DeviceKeys::generate()?,
            SyncConfig::default(),
        )?;
        let mut mirror = Mirror::new(client, None);
        mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
        vault.save(draft(Some(saved.id.clone()), to), 2)?;
        mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
        vault.delete_at(&saved.id, 3)?;
        let facts = gather(&mut vault, &mirror.client, None).map_err(|_| "gather")?;
        assert_eq!(
            facts.deleted,
            [(to.clone(), saved.id.clone()), (from.clone(), saved.id)]
        );
        Ok(())
    }

    #[test]
    fn a_revision_a_reconcile_already_queued_is_not_held_back() -> TestRes {
        let keys = DeviceKeys::generate()?;
        let kdf = KdfParams::minimum();
        let mut vault = Vault::create_in_memory("made up words for a test", "Personal", kdf)?;
        let collection = vault
            .collections()?
            .first()
            .ok_or("no collection")?
            .id
            .clone();
        let draft = |id: Option<String>, title: &str| ItemDraft {
            id,
            collection: collection.clone(),
            kind: ItemKind::Note,
            title: title.into(),
            username: None,
            origins: Vec::new(),
            fields: Default::default(),
            secrets: Default::default(),
            meta: None,
            keep_history: true,
        };
        let saved = vault.save(draft(None, "synthetic"), 1)?;
        let client = SyncClient::create(vault.account(), keys, SyncConfig::default())?;
        let facts = gather(&mut vault, &client, None).map_err(|_| "gather")?;
        let mut mirror = Mirror::new(client, None);
        mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
        assert_eq!(mirror.client.pending_ops().len(), 1);
        // The write that made it reports it too, late.
        for export in facts.exports {
            mirror.enqueue(&mut vault, export);
        }
        assert!(mirror.deferred.is_empty() && mirror.problem.is_none());
        assert_eq!(mirror.client.pending_ops().len(), 1);

        // Saved twice before a full check queues the newest: the write in between is reported last.
        vault.save(draft(Some(saved.id.clone()), "between"), 2)?;
        let between = gather(&mut vault, &mirror.client, None).map_err(|_| "gather")?;
        vault.save(draft(Some(saved.id), "newest"), 3)?;
        mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
        assert_eq!(mirror.client.pending_ops().len(), 2);
        assert_eq!(between.exports.len(), 1);
        for export in between.exports {
            mirror.enqueue(&mut vault, export);
        }
        assert!(mirror.deferred.is_empty() && mirror.problem.is_none());
        assert_eq!(mirror.client.pending_ops().len(), 2);
        Ok(())
    }

    #[test]
    fn a_rotation_is_owed_from_before_the_revocation_and_only_if_it_happens() -> TestRes {
        let account = "acct_owed_2";
        let mut client =
            SyncClient::create(account, DeviceKeys::generate()?, SyncConfig::default())?;
        let second = DeviceKeys::generate()?;
        let entry = crate::recovery_device::enrollment(
            client.roster(),
            client.device_keys(),
            &second,
            (0, crate::ZERO_HASH),
            crate::PairingProof {
                nonce_new: [1; 16],
                nonce_approver: [2; 16],
            },
        );
        client.finish_enrollment(entry.clone(), entry.subject_signature.clone())?;
        let mut vault = Vault::create_in_memory_for_account(
            account,
            "made up words for a test",
            "Personal",
            KdfParams::minimum(),
        )?;
        let mut mirror = Mirror::new(client, None);
        mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
        let before = *vault.export_root_key()?.expose();

        // Recorded, and then the revocation never happened.
        mirror
            .owe_root_rotation(&mut vault, second.id())
            .map_err(|_| "owe")?;
        mirror.rotations(&mut vault).map_err(|_| "rotations")?;
        assert_eq!(mirror.status()["root_rotation_owed"], false);
        assert_eq!(*vault.export_root_key()?.expose(), before);

        // Recorded, revoked, and the vault locked before the rotation: it is still owed at the next unlock.
        mirror
            .owe_root_rotation(&mut vault, second.id())
            .map_err(|_| "owe")?;
        mirror.client.revoke(second.id())?;
        vault.lock();
        assert!(mirror.rotations(&mut vault).is_err());
        vault.unlock("made up words for a test")?;
        mirror.rotations(&mut vault).map_err(|_| "rotations")?;
        assert_eq!(mirror.status()["root_rotation_owed"], false);
        assert_ne!(*vault.export_root_key()?.expose(), before);
        Ok(())
    }

    /// A revocation on a vault opened without the password: the root key cannot rotate yet, the status says so, and
    /// the next password unlock does it.
    #[test]
    fn a_root_rotation_that_waits_for_the_password_is_reported() -> TestRes {
        let account = "acct_owed_1";
        let mut client =
            SyncClient::create(account, DeviceKeys::generate()?, SyncConfig::default())?;
        let second = DeviceKeys::generate()?;
        let entry = crate::recovery_device::enrollment(
            client.roster(),
            client.device_keys(),
            &second,
            (0, crate::ZERO_HASH),
            crate::PairingProof {
                nonce_new: [1; 16],
                nonce_approver: [2; 16],
            },
        );
        client.finish_enrollment(entry.clone(), entry.subject_signature.clone())?;
        let mut vault = Vault::create_in_memory_for_account(
            account,
            "made up words for a test",
            "Personal",
            KdfParams::minimum(),
        )?;
        let mut mirror = Mirror::new(client, None);
        mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
        let root = vault.export_root_key()?;
        let before = *root.expose();
        vault.lock();
        vault.unlock_with_root_key(root)?;

        mirror.client.revoke(second.id())?;
        mirror.rotations(&mut vault).map_err(|_| "rotations")?;
        assert_eq!(mirror.status()["root_rotation_owed"], true);
        assert_eq!(*vault.export_root_key()?.expose(), before);

        vault.confirm_password("made up words for a test")?;
        mirror.rotations(&mut vault).map_err(|_| "rotations")?;
        assert_eq!(mirror.status()["root_rotation_owed"], false);
        assert_ne!(*vault.export_root_key()?.expose(), before);
        Ok(())
    }
}
