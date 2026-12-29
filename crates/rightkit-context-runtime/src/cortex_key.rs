use std::path::Path;
use std::time::Duration;

use rightkit_credentials::{Config, Interaction, Namespace, Secret, Store};
use rightkit_memory_store::db;

use crate::cli::{owner_lock, SERVING_REFUSAL};
use crate::service::EngineOwner;

/// Where a host keeps the main store's key and what turns sealing on.
pub struct KeySettings<'a> {
    /// Credential namespace the key is kept under. Changing it loses a sealed store's key.
    pub service: &'a str,
    /// Environment variable that asks for the store to be encrypted (`on`, `1`, `true`, `yes`).
    pub switch: &'a str,
}

struct HeldKey([u8; 32]);

impl db::StoreKeyProvider for HeldKey {
    fn key_for(&self, label: &str) -> Option<[u8; 32]> {
        (label == db::MAIN_KEY_LABEL).then_some(self.0)
    }
}

fn switched_on(switch: &str) -> bool {
    matches!(
        std::env::var(switch).ok().as_deref(),
        Some("on" | "1" | "true" | "yes")
    )
}

fn account(root: &Path) -> String {
    let digest = rightkit_fs::digest::sha256_bytes(root.to_string_lossy().as_bytes());
    format!("cortex-main-{}", &digest[..32])
}

/// The accounts the key of `state_root` may be under, the one for a new key first. The folder is
/// made before it is named: a missing folder has no canonical spelling, and Windows spells the
/// canonical one differently (`\\?\D:\...`), so a first start used to keep its key under the plain
/// path, where the next start did not look.
fn accounts(state_root: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(state_root)
        .map_err(|error| format!("cortex_state_root_unavailable: {error}"))?;
    let canonical = state_root
        .canonicalize()
        .map_err(|error| format!("cortex_state_root_unavailable: {error}"))?;
    let mut accounts = vec![account(&canonical), account(state_root)];
    accounts.dedup();
    Ok(accounts)
}

fn first_key(
    accounts: &[String],
    mut read: impl FnMut(&str) -> Result<Option<[u8; 32]>, String>,
) -> Result<Option<[u8; 32]>, String> {
    for account in accounts {
        if let Some(key) = read(account)? {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

fn credentials(service: &str) -> Result<Store, String> {
    let namespace =
        Namespace::new(service).map_err(|error| format!("cortex key namespace: {error}"))?;
    Ok(Store::open(
        Config::new(namespace).interaction(Interaction::NonInteractive),
    ))
}

fn decode(secret: &Secret) -> Option<[u8; 32]> {
    let text = secret.expose_str().ok()?;
    if text.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (index, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(key)
}

fn read_key(store: &Store, account: &str) -> Result<Option<[u8; 32]>, String> {
    match store.get(account) {
        Ok(Some(secret)) => decode(&secret).map(Some).ok_or_else(|| {
            "cortex_key_corrupt: the stored Cortex key is not a 256-bit key".to_owned()
        }),
        Ok(None) => Ok(None),
        Err(error) => Err(format!("cortex_key_unavailable: {error}")),
    }
}

fn mint_key(store: &Store, account: &str) -> Result<[u8; 32], String> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|_| "cortex_key_entropy_unavailable".to_owned())?;
    let text = rightkit_fs::digest::hex(&key);
    store
        .add_if_absent(account, &Secret::from_string(text))
        .map_err(|error| format!("cortex_key_unavailable: {error}"))?;
    read_key(store, account)?
        .ok_or_else(|| "cortex_key_unavailable: the minted key did not read back".to_owned())
}

const STAYS_PLAIN: &str = concat!(
    "the Cortex store stays unencrypted for now, because it is in use: quit ",
    env!("RIGHTKIT_CONTEXT_HOST_TITLE"),
    " and run this again"
);

/// The owner lock, when this start has to seal the store or settle an unfinished seal; `None` when
/// there is nothing to do. Sealing replaces the file, and a resident that has it open would go on
/// writing the old one, so while a resident holds the lock the seal is refused.
fn claim_store(
    on: bool,
    state_root: &Path,
    main_store: &Path,
) -> Result<Option<EngineOwner>, String> {
    let unfinished = db::seal_unfinished(main_store);
    let plain = main_store.exists() && !db::store_is_sealed(main_store);
    if !unfinished && !(on && plain) {
        return Ok(None);
    }
    // The lock may be that of a process that is sealing now: one that is at it is waited for, and
    // one that has just started shows itself within a second.
    let claim = |seconds| owner_lock(state_root.to_path_buf(), Duration::from_secs(seconds));
    let mut claimed = claim(if unfinished { 30 } else { 1 });
    if !unfinished && claimed.is_err() && db::seal_unfinished(main_store) {
        claimed = claim(30);
    }
    match claimed {
        Ok(owner) => Ok(Some(owner)),
        Err(error) if error != SERVING_REFUSAL => Err(error),
        Err(_) if on && !db::store_is_sealed(main_store) => Err(STAYS_PLAIN.to_owned()),
        Err(_) => Ok(None),
    }
}

/// Give the memory store its key before any store is opened. Nothing happens while the switch is
/// off and the store is plain; a sealed store whose key is missing is an error, never a new key.
pub fn install(
    settings: &KeySettings<'_>,
    state_root: &Path,
    main_store: &Path,
) -> Result<(), String> {
    let on = switched_on(settings.switch);
    let owner = claim_store(on, state_root, main_store)?;
    // Read after the claim: the process that was waited for may have sealed the store.
    let sealed = db::store_is_sealed(main_store);
    if !on && !sealed {
        return match owner {
            Some(_owner) => db::settle_interrupted_seal(main_store, None),
            None => Ok(()),
        };
    }
    let store = credentials(settings.service)?;
    let accounts = accounts(state_root)?;
    let key = match first_key(&accounts, |account| read_key(&store, account))? {
        Some(key) => key,
        None if sealed => {
            return Err(
                "cortex_key_missing: the Cortex store is encrypted and its key is not in the OS credential store; nothing was opened and no key was made"
                    .to_owned(),
            )
        }
        None => mint_key(&store, &accounts[0])?,
    };
    db::install_key_provider(Box::new(HeldKey(key)));
    if let Some(_owner) = owner {
        if on {
            db::seal_plaintext_store(main_store, &key)?;
        } else {
            db::settle_interrupted_seal(main_store, Some(&key))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_64_digit_hex_secret_is_a_key() {
        let key = decode(&Secret::from_string("0a".repeat(32))).unwrap();
        assert_eq!(key, [10u8; 32]);
        assert!(decode(&Secret::from_string("0a".repeat(31))).is_none());
        assert!(decode(&Secret::from_string("zz".repeat(32))).is_none());
    }

    #[test]
    fn a_state_root_keeps_its_account_once_it_exists() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("home").join("state");
        let first_start = accounts(&root).unwrap();
        assert_eq!(accounts(&root).unwrap(), first_start);
        assert!(first_start[0].starts_with("cortex-main-"));
        assert_eq!(first_start[0], account(&root.canonicalize().unwrap()));
    }

    #[test]
    fn a_key_kept_under_the_plain_path_is_still_found() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("state");
        let plain = account(&root);
        let found = first_key(&accounts(&root).unwrap(), |name| {
            Ok((name == plain).then_some([7u8; 32]))
        });
        assert_eq!(found, Ok(Some([7u8; 32])));
        assert_eq!(first_key(&accounts(&root).unwrap(), |_| Ok(None)), Ok(None));
    }

    const RESIDENT_STATE: &str = "CORTEX_KEY_TEST_RESIDENT_STATE";

    fn write(conn: &rightkit_db::rusqlite::Connection, id: &str) {
        conn.execute("INSERT INTO memories VALUES (?1, 'text')", [id])
            .unwrap();
    }

    /// The resident of the test below, in a process of its own: it owns the store, has it open and
    /// writes once more when its standard input closes. Does nothing in a normal run.
    #[test]
    fn a_resident_for_the_seal_test() {
        let Some(state) = std::env::var_os(RESIDENT_STATE).map(std::path::PathBuf::from) else {
            return;
        };
        let _owner = owner_lock(state.clone(), Duration::ZERO).unwrap();
        let conn = rightkit_db::DbOptions::new(state.join("cortex.db"))
            .open_writer()
            .unwrap();
        conn.execute_batch("CREATE TABLE memories (id TEXT, content TEXT)")
            .unwrap();
        write(&conn, "before");
        std::fs::write(state.join("ready"), "").unwrap();
        std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).unwrap();
        write(&conn, "after");
    }

    #[test]
    fn a_store_is_claimed_for_sealing_only_once_the_resident_has_stopped() {
        let scratch = tempfile::tempdir().unwrap();
        let (state, store) = (scratch.path(), scratch.path().join("cortex.db"));
        let mut resident = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["cortex_key::tests::a_resident_for_the_seal_test", "--exact"])
            .env(RESIDENT_STATE, state)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        while !state.join("ready").exists() {
            assert!(resident.try_wait().unwrap().is_none(), "the resident ended");
            std::thread::sleep(Duration::from_millis(20));
        }

        let refused = claim_store(true, state, &store).err();
        assert_eq!(refused.as_deref(), Some(STAYS_PLAIN));
        assert!(claim_store(false, state, &store).unwrap().is_none());
        drop(resident.stdin.take());
        assert!(resident.wait().unwrap().success());

        let _owner = claim_store(true, state, &store).unwrap().unwrap();
        let conn = rightkit_db::DbOptions::new(&store).open_writer().unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM memories", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2);
    }
}
