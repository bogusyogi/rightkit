//! The Stremio account: sign-in, the add-on collection and the library. The session key and its email live in the OS
//! credential store as one item; the account record keeps the email and says that someone is signed in.

use futures::executor::block_on;
use rightkit_credentials::Store;
use serde_json::{json, Value};
use stremio_core::runtime::EnvError;
use stremio_core::types::api::{
    fetch_api, APIRequest, APIResult, AuthRequest, AuthResponse, CollectionResponse,
    DatastoreCommand, DatastoreRequest, LibraryItemsResponse,
};
use stremio_core::types::profile::AuthKey;

use crate::env::DesktopEnv;
use crate::{addons, map, store_get, store_set, Result, Stremio, StremioError};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Account {
    /// Empty in the stored record once the key is in the credential store. A record written before that still holds it.
    auth_key: String,
    email: String,
}

impl Account {
    fn without_key(&self) -> Account {
        Account {
            auth_key: String::new(),
            email: self.email.clone(),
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

/// The signed-in account a stored record stands for, and the record to write back when its key just moved to the
/// store. A key that cannot be moved stays where it is, so nobody is signed out. A store that cannot be read gives no
/// account and leaves the record in place for the next read.
fn restore(
    record: Account,
    store: Option<&Store>,
    slot: &str,
) -> (Option<Account>, Option<Account>) {
    if !record.auth_key.is_empty() {
        let moved = store.is_some_and(|s| keep_key(s, slot, &record).is_ok());
        let rewrite = moved.then(|| record.without_key());
        return (Some(record), rewrite);
    }
    let account = store
        .and_then(|s| s.get_text(slot).ok().flatten())
        .and_then(|item| serde_json::from_str::<Account>(&item).ok())
        .filter(|account| !account.auth_key.is_empty());
    (account, None)
}

pub(crate) fn restore_stored(
    record_key: &str,
    store: Option<&Store>,
    slot: &str,
) -> Result<Option<Account>> {
    let Some(record) = store_get::<Account>(record_key)? else {
        return Ok(None);
    };
    let (account, rewrite) = restore(record, store, slot);
    if let Some(record) = rewrite {
        // The store already holds the key. A record that cannot be rewritten still holds it too, so the next open
        // moves it again.
        let _ = store_set(record_key, Some(&record));
    }
    Ok(account)
}

impl Stremio {
    // ---- account -------------------------------------------------------------------------------------------

    /// The signed-in account. While there is none, the record and the key are read again, so one failed or timed-out
    /// key read does not sign the user out until restart.
    fn current_account(&self) -> Option<Account> {
        let mut account = self.account.lock().unwrap_or_else(|p| p.into_inner());
        if account.is_none() {
            // A record that cannot be read already failed `open`; here it only means no account for this call.
            *account = restore_stored(
                &self.keys.account,
                self.credentials.as_ref(),
                &self.session_key_slot,
            )
            .ok()
            .flatten();
        }
        account.clone()
    }

    pub fn account_status(&self) -> Value {
        match self.current_account() {
            Some(a) => json!({ "signedIn": true, "email": a.email }),
            None => json!({ "signedIn": false }),
        }
    }

    /// Sign in with email and password. The password is sent to the Stremio API once and never stored; the
    /// session key is kept in the OS credential store. Then the add-on collection is adopted from the account.
    pub fn login(&self, email: &str, password: &str) -> Result<Value> {
        if email.trim().is_empty() || password.is_empty() {
            return Err(StremioError::new(
                "invalid_credentials",
                "email and password are required",
            ));
        }
        // Refused before the password leaves this computer when the session key could not be kept.
        let store = self
            .credentials
            .as_ref()
            .filter(|s| s.is_durable())
            .ok_or_else(|| {
                StremioError::new("storage", "the OS credential store is not available")
            })?;
        let request = APIRequest::Auth(AuthRequest::Login {
            email: email.trim().to_owned(),
            password: password.to_owned(),
            facebook: false,
        });
        let result: APIResult<AuthResponse> = block_on(fetch_api::<DesktopEnv, _, _, _>(&request))?;
        let auth = result
            .into_result()
            .map_err(|e| StremioError::new("sign_in_refused", e.message))?;
        let account = Account {
            auth_key: auth.key.0.clone(),
            email: auth.user.email.clone(),
        };
        keep_key(store, &self.session_key_slot, &account)?;
        store_set(&self.keys.account, Some(&account.without_key()))?;
        *self.account.lock().unwrap_or_else(|p| p.into_inner()) = Some(account.clone());
        // The account's add-ons replace the local list when it has any. A failed pull leaves sign-in in place and is
        // reported as `addonSyncError` so the app can say why the list did not change.
        let mut signed_in = json!({ "signedIn": true, "email": account.email });
        if let Err(e) = self.pull_addons(&account) {
            signed_in["addonSyncError"] = Value::String(e.to_string());
        }
        Ok(signed_in)
    }

    pub fn logout(&self) -> Result<Value> {
        let account = self.current_account();
        let mut out = json!({ "signedIn": false });
        if let Some(account) = account {
            let request = APIRequest::Logout {
                auth_key: AuthKey(account.auth_key),
            };
            // Best effort: the local session ends even if the server cannot be reached. The server's answer is
            // reported as `serverSignedOut` rather than dropped.
            let outcome: std::result::Result<APIResult<Value>, EnvError> =
                block_on(fetch_api::<DesktopEnv, _, _, _>(&request));
            out["serverSignedOut"] = Value::Bool(match outcome {
                Ok(result) => result.into_result().is_ok(),
                Err(_) => false,
            });
        }
        {
            // Held over both deletions, so no other call reads the account back between them.
            let mut current = self.account.lock().unwrap_or_else(|p| p.into_inner());
            // The key goes before the record: a failed delete leaves the account signed in, not a key nothing shows.
            if let Some(store) = self.credentials.as_ref().filter(|s| s.is_durable()) {
                store
                    .delete(&self.session_key_slot)
                    .map_err(|e| StremioError::new("storage", e.to_string()))?;
            }
            *current = None;
            store_set::<Account>(&self.keys.account, None)?;
        }
        store_set::<Vec<Value>>(&self.keys.library, None)?;
        Ok(out)
    }

    fn pull_addons(&self, account: &Account) -> Result<()> {
        let request = APIRequest::AddonCollectionGet {
            auth_key: AuthKey(account.auth_key.clone()),
            update: true,
        };
        let result: APIResult<CollectionResponse> =
            block_on(fetch_api::<DesktopEnv, _, _, _>(&request))?;
        let collection = result
            .into_result()
            .map_err(|e| StremioError::new("sync_failed", e.message))?;
        let synced = addons::adoptable(collection.addons, self.limits.synced_addons);
        if synced.is_empty() {
            return Ok(());
        }
        let mut addons = self.addons.lock().unwrap_or_else(|p| p.into_inner());
        *addons = synced;
        store_set(&self.keys.addons, Some(&*addons))
    }

    /// `{ items: LibraryItem[] }`: the account's library, fetched when signed in, else the last copy (empty when
    /// signed out). Removed and temporary items are left out.
    pub fn library(&self) -> Result<Value> {
        let Some(account) = self.current_account() else {
            return Ok(json!({ "items": [] }));
        };
        let request = DatastoreRequest {
            auth_key: AuthKey(account.auth_key.clone()),
            collection: "libraryItem".to_owned(),
            command: DatastoreCommand::Get {
                ids: vec![],
                all: true,
            },
        };
        let fetched: std::result::Result<APIResult<LibraryItemsResponse>, EnvError> =
            block_on(fetch_api::<DesktopEnv, _, _, _>(&request));
        let items: Vec<Value> = match fetched.map_err(StremioError::from).and_then(|r| {
            r.into_result()
                .map_err(|e| StremioError::new("sync_failed", e.message))
        }) {
            Ok(LibraryItemsResponse(items)) => {
                let views: Vec<Value> = items
                    .iter()
                    .filter(|i| !i.removed && !i.temp)
                    .map(map::library_item)
                    .collect();
                store_set(&self.keys.library, Some(&views))?;
                views
            }
            Err(e) => match store_get::<Vec<Value>>(&self.keys.library)? {
                Some(cached) => cached,
                None => return Err(e),
            },
        };
        Ok(json!({ "items": items }))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;
    use std::path::Path;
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
    fn a_key_that_cannot_be_moved_is_not_lost() {
        let store = store(false);
        let (account, rewrite) = restore(record("secret"), Some(&store), "session");
        assert_eq!(account.expect("signed in").auth_key, "secret");
        assert!(rewrite.is_none());
        let (account, rewrite) = restore(record("secret"), None, "session");
        assert!(account.is_some() && rewrite.is_none());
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

    /// Run by the one test that opens an engine (`streams.rs`): the environment is set once per process. Nothing here
    /// reaches the network, because no sign-out below has an account to report to the server.
    pub(crate) fn account_faults_are_survived(engine: &mut Stremio, data_dir: &Path) {
        let backend = Arc::new(Memory {
            durable: true,
            ..Memory::default()
        });
        engine.credentials = Some(open(&backend));
        let slot = engine.session_key_slot.clone();
        let key = engine.keys.account.clone();
        let stored = || store_get::<Account>(&key).expect("read record");

        // One failed key read does not sign the user out for the rest of the run.
        store_set(&key, Some(&record(""))).expect("record");
        keep_key(&open(&backend), &slot, &record("secret")).expect("kept");
        backend.fail_next_read.store(true, Ordering::SeqCst);
        assert_eq!(engine.account_status()["signedIn"], false);
        assert_eq!(engine.account_status()["signedIn"], true);

        // A key that cannot be deleted keeps its record.
        backend.items.lock().expect("items").clear();
        *engine.account.lock().expect("account") = None;
        backend.refuse_delete.store(true, Ordering::SeqCst);
        assert_eq!(engine.logout().expect_err("refused").code, "storage");
        assert!(stored().is_some());
        backend.refuse_delete.store(false, Ordering::SeqCst);
        engine.logout().expect("signed out");
        assert!(stored().is_none());

        // A record that cannot be rewritten does not fail the restore, and is moved by a later one.
        store_set(&key, Some(&record("secret"))).expect("legacy record");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |bits| {
                std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(bits))
                    .expect("permissions")
            };
            mode(0o500);
            let restored = restore_stored(&key, engine.credentials.as_ref(), &slot);
            mode(0o700);
            assert!(restored.expect("restored").is_some());
        }
        #[cfg(not(unix))]
        let _ = data_dir;
        restore_stored(&key, engine.credentials.as_ref(), &slot).expect("restored");
        assert!(stored().expect("record").auth_key.is_empty());
    }
}
