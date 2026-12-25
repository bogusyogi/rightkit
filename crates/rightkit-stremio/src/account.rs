//! The signed-in Stremio account. The session key and its email live in the OS
//! credential store as one item; the account record keeps the email and says that someone is signed in.

use std::sync::Mutex;

use rightkit_credentials::Store;

use crate::{HostError, Result, Storage, StremioError};

/// A signed-in account: the session key and the email it belongs to. It has no `Debug`, so the key reaches no log.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Account {
    /// Empty in the stored record once the key is in the credential store. A record written before that still holds it.
    auth_key: String,
    email: String,
    /// The key is in memory only: the key store could not keep it.
    #[serde(skip)]
    session_only: bool,
}

impl Account {
    pub fn new(auth_key: impl Into<String>, email: impl Into<String>) -> Self {
        Account {
            auth_key: auth_key.into(),
            email: email.into(),
            session_only: false,
        }
    }

    /// The sign-in ends with this run, because the OS credential store could not keep it. For the app to say so.
    pub fn session_only(&self) -> bool {
        self.session_only
    }

    pub fn auth_key(&self) -> &str {
        &self.auth_key
    }

    pub fn email(&self) -> &str {
        &self.email
    }

    fn without_key(&self) -> Account {
        Account {
            auth_key: String::new(),
            email: self.email.clone(),
            session_only: false,
        }
    }
}

/// Keep the session key and its email, as one item, in a durable OS store and read it back; there is no other place
/// to put them. One item, so a sign-in that fails half way cannot pair one account's email with another's key.
fn keep_key(store: &Store, slot: &str, account: &Account) -> Result<()> {
    let failed = |e: String| StremioError::new("storage", e);
    if !store.is_durable() {
        return Err(failed("the OS credential store is not available".into()));
    }
    let item = serde_json::to_string(account).map_err(|e| failed(e.to_string()))?;
    store
        .set_str(slot, &item)
        .map_err(|e| failed(e.to_string()))?;
    match store.get_text(slot).map_err(failed)? {
        Some(kept) if kept == item => Ok(()),
        _ => Err(failed(
            "the OS credential store did not keep the session key".into(),
        )),
    }
}

/// The signed-in account a stored record stands for, and the record to write back when the record still held the key.
/// The key goes to the store; when the store does not take it, the sign-in lasts this run and the record loses the key
/// all the same. A store that cannot be read gives no account and leaves the record in place for the next read.
fn restore(
    mut record: Account,
    store: Option<&Store>,
    slot: &str,
) -> (Option<Account>, Option<Account>) {
    if !record.auth_key.is_empty() {
        record.session_only = !store.is_some_and(|s| keep_key(s, slot, &record).is_ok());
        let rewrite = record.without_key();
        return (Some(record), Some(rewrite));
    }
    let account = store
        .and_then(|s| s.get_text(slot).ok().flatten())
        .and_then(|item| serde_json::from_str::<Account>(&item).ok())
        .filter(|account| !account.auth_key.is_empty());
    (account, None)
}

fn storage_error(e: HostError) -> StremioError {
    StremioError::new("storage", e.message())
}

fn restore_stored(
    storage: &Storage,
    record_key: &str,
    store: Option<&Store>,
    slot: &str,
) -> Result<Option<Account>> {
    let Some(record) = storage.get::<Account>(record_key).map_err(storage_error)? else {
        return Ok(None);
    };
    let (account, rewrite) = restore(record, store, slot);
    if let Some(record) = rewrite {
        // A record that cannot be rewritten still holds the key; the next open tries again.
        let _ = storage.set(record_key, Some(&record));
    }
    Ok(account)
}

/// Who is signed in. The session key and its email are one item in the app's credential store; the record in
/// `storage` keeps the email. The app talks to the account API; this decides what is kept, and in which order.
pub struct AccountKeeper {
    storage: Storage,
    record_key: String,
    credentials: Option<Store>,
    slot: String,
    current: Mutex<Option<Account>>,
}

impl AccountKeeper {
    /// Load the signed-in account, moving a key still held in the record to the store. Fails when the record cannot
    /// be read.
    pub fn open(
        storage: Storage,
        record_key: impl Into<String>,
        credentials: Option<Store>,
        slot: impl Into<String>,
    ) -> Result<Self> {
        let (record_key, slot) = (record_key.into(), slot.into());
        let account = restore_stored(&storage, &record_key, credentials.as_ref(), &slot)?;
        Ok(AccountKeeper {
            storage,
            record_key,
            credentials,
            slot,
            current: Mutex::new(account),
        })
    }

    /// The signed-in account. While there is none, the record and the key are read again, so one failed or
    /// timed-out key read does not sign the user out until restart.
    pub fn current(&self) -> Option<Account> {
        let mut account = self.current.lock().unwrap_or_else(|p| p.into_inner());
        if account.is_none() {
            // A record that cannot be read already failed `open`; here it only means no account for this call.
            *account = restore_stored(
                &self.storage,
                &self.record_key,
                self.credentials.as_ref(),
                &self.slot,
            )
            .ok()
            .flatten();
        }
        account.clone()
    }

    /// `send` asks the account API for a session and is the only place the password goes. When the key store cannot
    /// keep the session key, nothing of it is written: the account is signed in for this run and says so with
    /// [`Account::session_only`].
    pub fn sign_in(&self, send: impl FnOnce() -> Result<Account>) -> Result<Account> {
        let mut account = send()?;
        // Held over both writes, so no sign-out runs between them.
        let mut current = self.current.lock().unwrap_or_else(|p| p.into_inner());
        // `None` when the store cannot be used; else it and the item it held before.
        let kept = self
            .credentials
            .as_ref()
            .filter(|s| s.is_durable())
            .and_then(|store| {
                let before = store.get_text(&self.slot).ok()?;
                keep_key(store, &self.slot, &account).ok()?;
                Some((store, before))
            });
        match kept {
            Some((store, before)) => {
                if let Err(e) = self
                    .storage
                    .set(&self.record_key, Some(&account.without_key()))
                {
                    // The key goes back to what the record on disk goes with, as far as the store allows.
                    let _ = match before {
                        Some(item) => store.set_str(&self.slot, &item).map(|_| ()),
                        None => store.delete(&self.slot).map(|_| ()),
                    };
                    return Err(storage_error(e));
                }
            }
            None => {
                // No record, so that the next start does not bring back the account signed in before.
                self.storage
                    .set::<Account>(&self.record_key, None)
                    .map_err(storage_error)?;
                if let Some(store) = self.credentials.as_ref() {
                    let _ = store.delete(&self.slot);
                }
                account.session_only = true;
            }
        }
        *current = Some(account.clone());
        Ok(account)
    }

    /// Delete the key, then the record. Ending the session on the server is the app's, before this call, with the
    /// account from [`AccountKeeper::current`].
    pub fn sign_out(&self) -> Result<()> {
        // Held over both deletions, so no other call reads the account back between them.
        let mut current = self.current.lock().unwrap_or_else(|p| p.into_inner());
        // The key goes before the record: a failed delete leaves the account signed in, not a key nothing shows.
        let session_only = current.as_ref().is_some_and(|a| a.session_only);
        if let Some(store) = self.credentials.as_ref().filter(|s| s.is_durable()) {
            // A sign-in the store never kept ends even when the store still refuses.
            if let Err(e) = store.delete(&self.slot) {
                if !session_only {
                    return Err(StremioError::new("storage", e.to_string()));
                }
            }
        }
        *current = None;
        self.storage
            .set::<Account>(&self.record_key, None)
            .map_err(storage_error)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use rightkit_credentials::{Backend, Config, Interaction, Namespace, Secret};

    use super::*;

    type Outcome<T> = rightkit_credentials::Result<T>;

    /// A process-local credential store, so the test never reaches the OS one.
    #[derive(Default)]
    struct Memory {
        items: Mutex<HashMap<String, Vec<u8>>>,
        durable: bool,
        fail_next_read: AtomicBool,
        refuse_delete: AtomicBool,
        refuse_write: AtomicBool,
    }

    impl Backend for Memory {
        fn name(&self) -> &'static str {
            "memory-test"
        }
        fn durable(&self) -> bool {
            self.durable
        }
        fn get(&self, _: &Namespace, slot: &str, _: Interaction) -> Outcome<Option<Secret>> {
            if self.fail_next_read.swap(false, Ordering::SeqCst) {
                return Err(rightkit_credentials::Error::Denied);
            }
            let items = self.items.lock().expect("items");
            Ok(items.get(slot).map(|b| Secret::from_bytes(b.clone())))
        }
        fn exists(&self, _: &Namespace, slot: &str, _: Interaction) -> Outcome<bool> {
            Ok(self.items.lock().expect("items").contains_key(slot))
        }
        fn set(&self, _: &Namespace, slot: &str, secret: &Secret, _: Interaction) -> Outcome<()> {
            if self.refuse_write.load(Ordering::SeqCst) {
                return Err(rightkit_credentials::Error::Denied);
            }
            let mut items = self.items.lock().expect("items");
            items.insert(slot.to_owned(), secret.expose_bytes().to_vec());
            Ok(())
        }
        fn add_if_absent(
            &self,
            ns: &Namespace,
            slot: &str,
            secret: &Secret,
            mode: Interaction,
        ) -> Outcome<bool> {
            if self.exists(ns, slot, mode)? {
                return Ok(false);
            }
            self.set(ns, slot, secret, mode).map(|()| true)
        }
        fn delete(&self, _: &Namespace, slot: &str, _: Interaction) -> Outcome<bool> {
            if self.refuse_delete.load(Ordering::SeqCst) {
                return Err(rightkit_credentials::Error::Denied);
            }
            Ok(self.items.lock().expect("items").remove(slot).is_some())
        }
    }

    fn store(durable: bool) -> Store {
        open(&Arc::new(Memory {
            durable,
            ..Memory::default()
        }))
    }

    fn open(backend: &Arc<Memory>) -> Store {
        let namespace = Namespace::new("stremio-test").expect("namespace");
        Store::open(Config::new(namespace).backend(backend.clone()))
    }

    fn record(auth_key: &str) -> Account {
        Account {
            auth_key: auth_key.into(),
            email: "a@example.org".into(),
            session_only: false,
        }
    }

    // rk-test: pure
    #[test]
    fn a_stored_key_moves_to_the_credential_store() {
        let store = store(true);
        let (account, rewrite) = restore(record("secret"), Some(&store), "session");
        assert_eq!(account.expect("signed in").auth_key, "secret");
        let rewrite = rewrite.expect("record is rewritten");
        assert!(!serde_json::to_string(&rewrite)
            .expect("json")
            .contains("secret"));
        let (account, again) = restore(rewrite, Some(&store), "session");
        assert_eq!(account.expect("still signed in").auth_key, "secret");
        assert!(again.is_none());
    }

    // rk-test: pure
    #[test]
    fn a_key_the_store_does_not_take_lasts_this_run_and_leaves_the_record() {
        let store = store(false);
        for store in [Some(&store), None] {
            let (account, rewrite) = restore(record("secret"), store, "session");
            let account = account.expect("signed in");
            assert!(account.session_only() && account.auth_key == "secret");
            assert!(rewrite.expect("record is rewritten").auth_key.is_empty());
        }
        let (account, rewrite) = restore(record(""), None, "session");
        assert!(account.is_none() && rewrite.is_none());
    }

    // rk-test: pure
    #[test]
    fn the_email_and_the_key_of_a_sign_in_stay_together() {
        let store = store(true);
        let second = Account {
            auth_key: "second".into(),
            email: "b@example.org".into(),
            session_only: false,
        };
        keep_key(&store, "session", &second).expect("kept");
        // The record still names the first account, as after a sign-in whose record write failed.
        let (account, _) = restore(record(""), Some(&store), "session");
        let account = account.expect("signed in");
        assert_eq!(
            (account.email.as_str(), account.auth_key.as_str()),
            ("b@example.org", "second")
        );
    }

    fn keeper(dir: &std::path::Path, credentials: Option<Store>) -> AccountKeeper {
        let storage = Storage::open(dir.join("stremio")).expect("storage");
        AccountKeeper::open(storage, "account", credentials, "session").expect("keeper")
    }

    // rk-test: contract
    #[test]
    fn a_sign_in_the_store_cannot_keep_is_for_this_run_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let refusing = Arc::new(Memory {
            durable: true,
            ..Memory::default()
        });
        refusing.refuse_write.store(true, Ordering::SeqCst);
        refusing.refuse_delete.store(true, Ordering::SeqCst);
        for credentials in [None, Some(store(false)), Some(open(&refusing))] {
            let accounts = keeper(dir.path(), credentials);
            let account = accounts
                .sign_in(|| Ok(record("secret")))
                .expect("signed in");
            assert!(account.session_only());
            assert!(accounts.current().is_some_and(|a| a.session_only()));
            let written = accounts.storage.get::<Account>("account").expect("read");
            assert!(written.is_none());
            accounts.sign_out().expect("signed out");
            assert!(accounts.current().is_none());
        }
    }

    // rk-test: contract
    #[test]
    fn account_faults_are_survived() {
        let dir = tempfile::tempdir().expect("temp dir");
        let backend = Arc::new(Memory {
            durable: true,
            ..Memory::default()
        });
        let accounts = keeper(dir.path(), Some(open(&backend)));
        let stored = || {
            accounts
                .storage
                .get::<Account>("account")
                .expect("read record")
        };
        accounts
            .sign_in(|| Ok(record("secret")))
            .expect("signed in");
        assert!(stored().expect("record").auth_key.is_empty());

        // One failed key read does not sign the user out for the rest of the run.
        *accounts.current.lock().expect("account") = None;
        backend.fail_next_read.store(true, Ordering::SeqCst);
        assert!(accounts.current().is_none());
        assert!(accounts.current().is_some());

        // A key that cannot be deleted keeps its record and stays signed in.
        backend.refuse_delete.store(true, Ordering::SeqCst);
        assert_eq!(accounts.sign_out().expect_err("refused").code, "storage");
        assert!(stored().is_some() && accounts.current().is_some());
        backend.refuse_delete.store(false, Ordering::SeqCst);
        accounts.sign_out().expect("signed out");
        assert!(stored().is_none() && accounts.current().is_none());

        // A record that cannot be rewritten does not fail the restore, and is moved by a later one.
        let restored = || {
            restore_stored(
                &accounts.storage,
                "account",
                accounts.credentials.as_ref(),
                "session",
            )
            .expect("restored")
        };
        accounts
            .storage
            .set("account", Some(&record("secret")))
            .expect("legacy record");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let data_dir = dir.path().join("stremio");
            let mode = |bits| {
                std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(bits))
                    .expect("permissions")
            };
            mode(0o500);
            let account = restored();
            mode(0o700);
            assert!(account.is_some());
        }
        restored();
        assert!(stored().expect("record").auth_key.is_empty());
    }
}
