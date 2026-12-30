//! The phone's own vault: create it on the device, open it with the master password so the root key can be sealed under
//! the Android Keystore, and list what is in it for the app's screen. The key derivation, the file format and the
//! password's strength floor are `rightkit-password-vault`'s (contracts C1 and C5); this module only calls them.
//!
//! * [`create`] signs up to (or in to) the level-1 account, makes the vault under that account's id with a recovery
//!   code, and stores the code's wrap beside it. It never replaces a vault.
//! * [`root_key`] opens it with the master password and returns the root key once, for the Keystore to seal.
//! * [`list_items`] is the rows of the app's list: logins, cards and addresses, with no secret.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rightkit_password_vault::{
    check_master_password, normalize, Error as VaultError, ItemKind, KdfParams, RecoveryMethod,
    RootKey, Vault, AGENT_COLLECTION,
};
use rightkit_vault_provider::{ops, Failure, Layout};
use rightkit_vault_sync::recovery::{canonicalize, generate_code};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::account::{Accounts, SignedIn};
use crate::pending_code;

/// Longest password text accepted, in bytes. The vault's own limit is in characters and is lower for plain text.
const MAX_PASSWORD: usize = 4096;
/// The collection a new vault starts with.
const FIRST_COLLECTION: &str = "Personal";

/// One creation at a time, so two calls cannot both pass the "no vault yet" check.
static CREATING: Mutex<()> = Mutex::new(());

/// Where the recovery code's wrap of the root key is kept. It is sealed data: only the code opens it.
pub fn recovery_wrap_path(vault_path: &Path) -> PathBuf {
    let mut name = vault_path.as_os_str().to_os_string();
    name.push(".recovery");
    name.into()
}

fn checked_password(password: &str) -> Result<(), Failure> {
    if password.is_empty() {
        Err(Failure::new("missing", "a password is needed"))
    } else if password.len() > MAX_PASSWORD {
        Err(Failure::malformed("password"))
    } else {
        Ok(())
    }
}

/// What the create screen was given.
pub struct NewVault<'a> {
    pub email: &'a str,
    pub account_password: &'a str,
    /// Sign in to an account that exists, rather than making one.
    pub existing_account: bool,
    pub totp_code: Option<&'a str>,
    pub password: &'a str,
    pub confirmation: &'a str,
}

fn weak() -> Failure {
    Failure::new("weak_password", "the password is too weak")
}

/// Everything that can be refused without the account service or the disk.
fn checked_form(form: &NewVault<'_>) -> Result<(), Failure> {
    if form.email.trim().is_empty() {
        return Err(Failure::new("missing", "an email address is needed"));
    }
    checked_password(form.account_password)?;
    checked_password(form.password)?;
    // Two encodings of one password are one password, as the vault reads them.
    if normalize(form.password) != normalize(form.confirmation) {
        return Err(Failure::new("mismatch", "the two passwords differ"));
    }
    check_master_password(form.password).map_err(|_| weak())?;
    if normalize(form.password) == normalize(form.account_password) {
        return Err(Failure::new(
            "same_password",
            "the account password must differ from the master password",
        ));
    }
    Ok(())
}

fn account_of(form: &NewVault<'_>, accounts: &dyn Accounts) -> Result<String, Failure> {
    let email = form.email.trim();
    if !form.existing_account {
        return accounts.sign_up(email, form.account_password);
    }
    let SignedIn {
        account_id,
        sync_worker_url,
    } = accounts.sign_in(email, form.account_password, form.totp_code)?;
    if sync_worker_url.is_some() {
        return Err(Failure::new(
            "vault_elsewhere",
            "this account already has a vault",
        ));
    }
    Ok(account_id)
}

fn written(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    rightkit_fs::atomic_write_private(path, bytes)
        .map_err(|_| Failure::internal("a vault file could not be written"))
}

/// Makes the vault under the account's id and returns its recovery code (`RPR1-...`), which is shown once and stored
/// nowhere. Refuses `missing`, `mismatch`, `weak_password` (the vault package's floor), `same_password`,
/// `vault_exists`, `vault_elsewhere` and whatever the account service refuses; nothing is written on a refusal.
pub fn create(
    vault_path: &Path,
    form: &NewVault<'_>,
    kdf: KdfParams,
    accounts: &dyn Accounts,
) -> Result<Zeroizing<String>, Failure> {
    checked_form(form)?;
    let _one = CREATING.lock().unwrap_or_else(PoisonError::into_inner);
    if vault_path.exists() {
        return Err(Failure::new("vault_exists", "there is already a vault"));
    }
    let account = account_of(form, accounts)?;
    let vault = Vault::create_in_memory_for_account(&account, form.password, FIRST_COLLECTION, kdf)
        .map_err(|error| match error {
            VaultError::Invalid {
                what: "password", ..
            } => weak(),
            other => Failure::from(other),
        })?;
    let code = generate_code().map_err(|_| Failure::internal("recovery code"))?;
    let canonical = canonicalize(&code).map_err(|_| Failure::internal("recovery code"))?;
    let wrap = vault.recovery_wrap(RecoveryMethod::Code, canonical.as_bytes())?;
    let wrap = serde_json::to_vec(&wrap).map_err(|_| Failure::internal("recovery wrap"))?;
    let bytes = vault.to_bytes()?;
    let dir = vault_path
        .parent()
        .ok_or(Failure::malformed("vault path"))?;
    rightkit_fs::ensure_private_dir(dir).map_err(|_| Failure::internal("vault directory"))?;
    let root = vault.export_root_key()?;
    pending_code::store(vault_path, root.expose(), &code)?;
    // The vault file is what says there is a vault, so it is written last.
    written(&recovery_wrap_path(vault_path), &wrap)?;
    written(vault_path, &bytes)?;
    Ok(code)
}

/// The recovery code the person has not yet said they wrote down, for the vault this root key opens.
pub fn pending_recovery_code(vault_path: &Path, root_key: &[u8]) -> Option<Zeroizing<String>> {
    pending_code::load(vault_path, root_key)
}

/// The person has written the code down: the sealed copy goes.
pub fn recovery_code_kept(vault_path: &Path) -> Result<(), Failure> {
    pending_code::discard(vault_path)
}

/// Opens the vault with the master password and returns its 32-byte root key, in a buffer that zeroes itself. The host
/// seals it under a Keystore key and wipes its copy. A wrong password and an altered file both answer `unlock_failed`.
pub fn root_key(vault_path: &Path, password: &str) -> Result<Zeroizing<Vec<u8>>, Failure> {
    checked_password(password)?;
    let mut vault = Vault::open(vault_path)?;
    vault.unlock(password)?;
    let root = vault.export_root_key()?;
    Ok(Zeroizing::new(root.expose().to_vec()))
}

/// The provider's card and address rows, plus `logins: [{record_id, title, username}]`. No secret.
pub fn list_items(vault_path: &Path, layout: &Layout, root_key: &[u8]) -> Result<Value, Failure> {
    let mut answer = ops::fill_items(vault_path, layout, root_key)?;
    let bytes =
        Zeroizing::new(<[u8; 32]>::try_from(root_key).map_err(|_| Failure::malformed("root key"))?);
    let mut vault = Vault::open(vault_path)?;
    vault.unlock_with_root_key(RootKey::from_bytes(&bytes))?;
    let agent: Vec<String> = vault
        .collection_names()?
        .into_iter()
        .filter(|(_, name)| name == AGENT_COLLECTION)
        .map(|(id, _)| id)
        .collect();
    let logins: Vec<Value> = vault
        .list()?
        .into_iter()
        .filter(|item| item.kind == ItemKind::Login && !agent.contains(&item.collection))
        .map(|item| {
            json!({
                "record_id": item.id,
                "title": item.title,
                "username": item.username.unwrap_or_default(),
            })
        })
        .collect();
    if let Value::Object(map) = &mut answer {
        map.insert("logins".to_string(), Value::Array(logins));
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use rightkit_password_vault::RecoveryWrap;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const ACCOUNT: &str = "acct_made-up.0001";

    /// The account service is across the network; this stands in for it and counts what reached it.
    #[derive(Default)]
    struct FakeAccounts {
        calls: Cell<usize>,
        sync_url: Option<&'static str>,
    }

    impl Accounts for FakeAccounts {
        fn sign_up(&self, _email: &str, _password: &str) -> Result<String, Failure> {
            self.calls.set(self.calls.get() + 1);
            Ok(ACCOUNT.to_string())
        }

        fn sign_in(
            &self,
            _email: &str,
            _password: &str,
            _totp: Option<&str>,
        ) -> Result<SignedIn, Failure> {
            self.calls.set(self.calls.get() + 1);
            Ok(SignedIn {
                account_id: ACCOUNT.to_string(),
                sync_worker_url: self.sync_url.map(str::to_string),
            })
        }
    }

    fn password() -> String {
        ["made", "up", "phrase", "for", "these", "tests"].join(" ")
    }

    fn account_password() -> String {
        ["another", "made", "up", "one"].join("-")
    }

    fn fresh_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let files = std::env::temp_dir().join(format!(
            "rightkit-android-phone-{}-{nanos}-{name}",
            std::process::id()
        ));
        Layout::standard().vault_path(&files)
    }

    fn code<T>(result: Result<T, Failure>) -> Option<&'static str> {
        result.err().map(|failure| failure.code)
    }

    fn make_with(
        path: &Path,
        master: &str,
        confirmation: &str,
        account: &str,
        existing: bool,
        accounts: &FakeAccounts,
    ) -> Result<Zeroizing<String>, Failure> {
        let form = NewVault {
            email: "pat@example.com",
            account_password: account,
            existing_account: existing,
            totp_code: None,
            password: master,
            confirmation,
        };
        create(path, &form, KdfParams::recommended(), accounts)
    }

    fn make(path: &Path) -> Result<Zeroizing<String>, Failure> {
        let (master, account) = (password(), account_password());
        let accounts = FakeAccounts::default();
        make_with(path, &master, &master, &account, false, &accounts)
    }

    #[test]
    fn a_new_vault_carries_the_account_id_and_lists_a_saved_login() -> TestResult {
        let layout = Layout::standard();
        let path = fresh_path("round-trip");
        make(&path).map_err(|f| f.code)?;
        assert_eq!(Vault::open(&path)?.account(), ACCOUNT);

        let key = root_key(&path, &password()).map_err(|f| f.code)?;
        let target = json!({
            "package": "com.example.app",
            "signer_cert_sha256": ["0123456789abcdef".repeat(4)],
            "web_origin": null,
            "origin_framework_verified": false,
        })
        .to_string();
        let saved = ["saved", "value", "1"].join("-");
        ops::save_login(
            &path,
            &layout,
            &key,
            &target,
            "Example",
            "pat@example.com",
            &saved,
        )
        .map_err(|f| f.code)?;
        let listed = list_items(&path, &layout, &key).map_err(|f| f.code)?;
        assert_eq!(listed["logins"][0]["title"], "Example");
        assert_eq!(listed["logins"][0]["username"], "pat@example.com");
        assert!(!listed.to_string().contains(&saved));
        Ok(())
    }

    #[test]
    fn the_shown_recovery_code_opens_the_vault_without_the_password() -> TestResult {
        let path = fresh_path("recovery");
        let shown = make(&path).map_err(|f| f.code)?;
        assert!(shown.starts_with("RPR1-"));
        let wrap: RecoveryWrap =
            serde_json::from_slice(&std::fs::read(recovery_wrap_path(&path))?)?;
        let mut vault = Vault::open(&path)?;
        vault.unlock_with_recovery(canonicalize(&shown)?.as_bytes(), &wrap)?;
        assert!(vault.is_unlocked());
        let other = generate_code()?;
        let mut again = Vault::open(&path)?;
        assert!(again
            .unlock_with_recovery(canonicalize(&other)?.as_bytes(), &wrap)
            .is_err());
        Ok(())
    }

    #[test]
    fn the_code_can_be_read_back_after_a_restart_until_it_is_kept() -> TestResult {
        let path = fresh_path("pending");
        let shown = make(&path).map_err(|f| f.code)?;
        // A later process has only the files and, after an unlock, the root key.
        let key = root_key(&path, &password()).map_err(|f| f.code)?;
        assert_eq!(pending_recovery_code(&path, &key), Some(shown.clone()));
        assert!(pending_recovery_code(&path, &[0u8; 32]).is_none());
        let on_disk = std::fs::read(path.with_file_name("vault.rkpv.recovery-code"))?;
        assert!(!String::from_utf8_lossy(&on_disk).contains(shown.as_str()));
        recovery_code_kept(&path).map_err(|f| f.code)?;
        assert!(pending_recovery_code(&path, &key).is_none());
        recovery_code_kept(&path).map_err(|f| f.code)?;
        Ok(())
    }

    #[test]
    fn a_second_creation_keeps_the_first_vault_and_asks_no_account() -> TestResult {
        let path = fresh_path("twice");
        make(&path).map_err(|f| f.code)?;
        let before = std::fs::read(&path)?;
        let (master, account) = (password(), account_password());
        let accounts = FakeAccounts::default();
        let again = make_with(&path, &master, &master, &account, false, &accounts);
        assert_eq!(code(again), Some("vault_exists"));
        assert_eq!(accounts.calls.get(), 0);
        assert_eq!(before, std::fs::read(&path)?);
        Ok(())
    }

    #[test]
    fn a_refused_form_reaches_no_account_and_writes_nothing() {
        let path = fresh_path("refused");
        let (long, account) = (password(), account_password());
        let accounts = FakeAccounts::default();
        for (master, confirmation, account, expected) in [
            ("", "", account.as_str(), "missing"),
            (
                long.as_str(),
                "something else entirely",
                account.as_str(),
                "mismatch",
            ),
            // Eleven characters, then a long but repeated pattern: both below the floor.
            (
                "Tr7#qz9!Lm2",
                "Tr7#qz9!Lm2",
                account.as_str(),
                "weak_password",
            ),
            (
                "abababababababab",
                "abababababababab",
                account.as_str(),
                "weak_password",
            ),
            (long.as_str(), long.as_str(), long.as_str(), "same_password"),
        ] {
            let made = make_with(&path, master, confirmation, account, false, &accounts);
            assert_eq!(code(made), Some(expected), "{master}");
        }
        assert_eq!(accounts.calls.get(), 0);
        assert!(!path.exists());
    }

    #[test]
    fn an_account_that_has_a_vault_gets_no_second_one() {
        let path = fresh_path("elsewhere");
        let accounts = FakeAccounts {
            sync_url: Some("https://vault.example.com"),
            ..FakeAccounts::default()
        };
        let (master, account) = (password(), account_password());
        let made = make_with(&path, &master, &master, &account, true, &accounts);
        assert_eq!(code(made), Some("vault_elsewhere"));
        assert!(!path.exists());
    }

    #[test]
    fn two_encodings_of_one_password_are_one_password() -> TestResult {
        let path = fresh_path("nfc");
        // The same phrase with a precomposed and a combining accent.
        let composed = "caf\u{e9} phrase for these tests";
        let combining = "cafe\u{301} phrase for these tests";
        let accounts = FakeAccounts::default();
        make_with(
            &path,
            composed,
            combining,
            &account_password(),
            false,
            &accounts,
        )
        .map_err(|f| f.code)?;
        root_key(&path, combining).map_err(|f| f.code)?;
        Ok(())
    }

    #[test]
    fn a_root_key_of_another_vault_lists_nothing() -> TestResult {
        let (mine, other) = (fresh_path("mine"), fresh_path("other"));
        make(&mine).map_err(|f| f.code)?;
        make(&other).map_err(|f| f.code)?;
        let foreign = root_key(&other, &password()).map_err(|f| f.code)?;
        let listed = list_items(&mine, &Layout::standard(), &foreign);
        assert_eq!(code(listed), Some("unlock_failed"));
        Ok(())
    }

    #[test]
    fn a_wrong_password_gives_no_key() -> TestResult {
        let path = fresh_path("wrong");
        make(&path).map_err(|f| f.code)?;
        let wrong = root_key(&path, "not the password at all");
        assert_eq!(code(wrong), Some("unlock_failed"));
        Ok(())
    }
}
