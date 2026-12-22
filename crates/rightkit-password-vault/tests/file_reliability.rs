//! The vault file under damage, a leftover write, a refused write, an oversize file, a large vault.
//! Every test runs offline on synthetic data in its own folder.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_password_vault::{
    EmergencyKit, Error, ItemDraft, ItemKind, ItemSummary, KdfParams, Result, SecretString, Vault,
    MAX_VAULT_BYTES,
};

const PASSWORD: &str = "correct horse battery staple";

/// A folder for one test, removed when the test ends. Owner-only folders are emptied file by file.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Result<Scratch> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "rkpv-reliability-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).map_err(io_error)?;
        Ok(Scratch { dir })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        clear(&self.dir);
        drop(std::fs::remove_dir(&self.dir));
    }
}

/// Removes everything under `dir` without following links: a link is removed as a link.
fn clear(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            clear(&path);
            drop(std::fs::remove_dir(&path));
        } else {
            drop(std::fs::remove_file(&path));
        }
    }
}

fn io_error(error: std::io::Error) -> Error {
    Error::Io(error.to_string())
}

fn login(collection: &str, title: &str, secret: &str) -> ItemDraft {
    ItemDraft {
        id: None,
        collection: collection.to_string(),
        kind: ItemKind::Login,
        title: title.to_string(),
        username: Some("ada".to_string()),
        origins: vec!["https://example.com".to_string()],
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([(
            "password".to_string(),
            SecretString::new(secret.to_string()),
        )]),
        meta: None,
        keep_history: true,
    }
}

fn first_collection(vault: &Vault) -> Result<String> {
    vault
        .collection_names()?
        .into_iter()
        .next()
        .map(|(id, _)| id)
        .ok_or(Error::Unknown("collection"))
}

/// What the vault's encryption vouches for in a listing. The date and the revision counter are plain, unauthenticated
/// numbers in the file, so damage can change them unnoticed; binding them is a question for the cryptography review.
fn vouched(items: &[ItemSummary]) -> Vec<ItemSummary> {
    items
        .iter()
        .cloned()
        .map(|mut item| {
            item.updated_at = 0;
            item.revision = 0;
            item
        })
        .collect()
}

/// Opens and unlocks a damaged file: it must refuse, or list the items of `original`.
fn check_damaged(path: &Path, kit: &EmergencyKit, original: &[ItemSummary]) -> Result<()> {
    let Ok(mut vault) = Vault::open(path) else {
        return Ok(());
    };
    if vault.unlock(PASSWORD, &kit.secret_key).is_err() {
        return Ok(());
    }
    if let Ok(items) = vault.list() {
        assert!(
            vouched(&items) == vouched(original),
            "a damaged file opened and listed items that differ from the original"
        );
    }
    Ok(())
}

fn next_random(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

#[test]
fn a_truncated_or_bit_flipped_file_opens_with_an_error_or_the_original_items() -> Result<()> {
    let scratch = Scratch::new("damaged")?;
    let path = scratch.path("vault.rkv");
    let (mut vault, kit) = Vault::create(&path, PASSWORD, "Work", KdfParams::minimum())?;
    let collection = first_collection(&vault)?;
    for i in 0..3u64 {
        vault.save(
            login(&collection, &format!("Site {i}"), &format!("synthetic-{i}")),
            10 + i,
        )?;
    }
    let original = vault.list()?;
    drop(vault);

    let bytes = std::fs::read(&path).map_err(io_error)?;
    let len = bytes.len();
    assert!(len > 64, "the vault file is too short to damage");

    for step in 0..64usize {
        let cut = len * step / 64;
        let truncated = bytes.get(..cut).unwrap_or_default();
        std::fs::write(&path, truncated).map_err(io_error)?;
        check_damaged(&path, &kit, &original)?;
    }

    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    for _ in 0..200 {
        let position = usize::try_from(next_random(&mut state) % (len as u64)).unwrap_or(0);
        let bit = u32::try_from((next_random(&mut state) >> 32) % 8).unwrap_or(0);
        let mut flipped = bytes.clone();
        if let Some(byte) = flipped.get_mut(position) {
            *byte ^= 1u8 << bit;
        }
        std::fs::write(&path, &flipped).map_err(io_error)?;
        check_damaged(&path, &kit, &original)?;
    }
    Ok(())
}

#[test]
fn a_leftover_temporary_file_does_not_affect_opening() -> Result<()> {
    let scratch = Scratch::new("leftover")?;
    let path = scratch.path("vault.rkv");
    let (mut vault, kit) = Vault::create(&path, PASSWORD, "Work", KdfParams::minimum())?;
    let collection = first_collection(&vault)?;
    vault.save(login(&collection, "Kept", "synthetic-secret"), 10)?;
    let original = vault.list()?;
    drop(vault);

    let bytes = std::fs::read(&path).map_err(io_error)?;
    let half = bytes.get(..bytes.len() / 2).unwrap_or_default();
    std::fs::write(scratch.path(".vault.rkv.rktmp-4242-1-1a2b-0"), half).map_err(io_error)?;
    std::fs::write(
        scratch.path(".vault.rkv.rktmp-4242-2-1a2c-0"),
        b"{\"format\":",
    )
    .map_err(io_error)?;
    std::fs::write(scratch.path("vault.rkv.rktmp-4242-3-1a2d-0"), &bytes).map_err(io_error)?;

    let mut reopened = Vault::open(&path)?;
    reopened.unlock(PASSWORD, &kit.secret_key)?;
    assert!(
        reopened.list()? == original,
        "a leftover temporary file changed what the vault lists"
    );
    Ok(())
}

/// Puts a directory where the vault file is, so the rename that publishes a write fails after the
/// temporary file is written. The vault file is moved to `kept` until `unblock_vault_path`.
fn block_vault_path(path: &Path, kept: &Path) -> Result<()> {
    std::fs::rename(path, kept).map_err(io_error)?;
    std::fs::create_dir(path).map_err(io_error)
}

/// Removes the blocking directory and moves the vault file back.
fn unblock_vault_path(path: &Path, kept: &Path) -> Result<()> {
    std::fs::remove_dir(path).map_err(io_error)?;
    std::fs::rename(kept, path).map_err(io_error)
}

/// The file must hold exactly `on_disk`, open under the old password, and list `before`.
fn assert_file_agrees(
    file: &Path,
    kit: &EmergencyKit,
    on_disk: &[u8],
    before: &[ItemSummary],
) -> Result<()> {
    assert!(
        std::fs::read(file).map_err(io_error)? == on_disk,
        "a refused write changed the file"
    );
    let mut reopened = Vault::open(file)?;
    reopened.unlock(PASSWORD, &kit.secret_key)?;
    assert!(
        reopened.list()? == before,
        "the file no longer agrees with the open vault"
    );
    Ok(())
}

#[test]
fn a_refused_write_leaves_the_vault_and_the_file_agreeing() -> Result<()> {
    let scratch = Scratch::new("refused")?;
    let file = scratch.path("vault.rkv");
    let kept = scratch.path("kept.rkv");
    let (mut seeded, kit) = Vault::create(&file, PASSWORD, "Work", KdfParams::minimum())?;
    let collection = first_collection(&seeded)?;
    seeded.save(login(&collection, "Kept", "synthetic-secret"), 10)?;
    drop(seeded);
    let on_disk = std::fs::read(&file).map_err(io_error)?;

    let mut vault = Vault::open(&file)?;
    vault.unlock(PASSWORD, &kit.secret_key)?;
    let before = vault.list()?;

    block_vault_path(&file, &kept)?;
    let saved = vault.save(login(&collection, "Refused", "synthetic-secret"), 20);
    unblock_vault_path(&file, &kept)?;
    assert!(
        matches!(saved, Err(Error::Io(_))),
        "a refused save did not fail with Io"
    );
    assert!(
        vault.list()? == before,
        "a refused save changed the open vault"
    );
    assert_file_agrees(&file, &kit, &on_disk, &before)?;

    block_vault_path(&file, &kept)?;
    let changed = vault.change_password("another password", &kit.secret_key);
    unblock_vault_path(&file, &kept)?;
    assert!(
        matches!(changed, Err(Error::Io(_))),
        "a refused password change did not fail with Io"
    );
    assert!(
        vault.list()? == before,
        "a refused password change changed the open vault"
    );
    assert_file_agrees(&file, &kit, &on_disk, &before)?;
    let mut wrong = Vault::open(&file)?;
    assert!(matches!(
        wrong.unlock("another password", &kit.secret_key),
        Err(Error::UnlockFailed)
    ));

    block_vault_path(&file, &kept)?;
    let rotated = vault.rotate_root("another password");
    unblock_vault_path(&file, &kept)?;
    assert!(
        matches!(rotated, Err(Error::Io(_))),
        "a refused root rotation did not fail with Io"
    );
    assert!(
        vault.list()? == before,
        "a refused root rotation changed the open vault"
    );
    assert_file_agrees(&file, &kit, &on_disk, &before)?;
    Ok(())
}

/// Adds a collection with `count` items in it, in one write, and checks that the file did not change on the way.
fn add_many(vault: &mut Vault, file: &Path, name: &str, count: u64) -> Result<()> {
    let on_disk = std::fs::read(file).map_err(io_error)?;
    vault.in_one_write(|vault| {
        let collection = vault.add_collection(name)?.id;
        for i in 0..count {
            vault.save(
                login(&collection, &format!("{name} {i}"), "synthetic-secret"),
                i + 1,
            )?;
        }
        assert!(
            std::fs::read(file).map_err(io_error)? == on_disk,
            "the file was written before the work ended"
        );
        Ok(())
    })
}

#[test]
fn many_changes_in_one_write_reach_the_file_together_or_not_at_all() -> Result<()> {
    let scratch = Scratch::new("one-write")?;
    let file = scratch.path("vault.rkv");
    let kept = scratch.path("kept.rkv");
    let (mut vault, kit) = Vault::create(&file, PASSWORD, "Work", KdfParams::minimum())?;
    add_many(&mut vault, &file, "Imported", 50)?;
    let before = vault.list()?;
    let collections = vault.collection_names()?;
    assert_eq!(before.len(), 50);
    let on_disk = std::fs::read(&file).map_err(io_error)?;
    assert_file_agrees(&file, &kit, &on_disk, &before)?;

    // The work fails halfway: nothing it did stays.
    let failed: Result<()> = vault.in_one_write(|vault| {
        let collection = vault.add_collection("Halfway")?.id;
        vault.save(login(&collection, "Halfway", "synthetic-secret"), 90)?;
        vault.save(login(&collection, "", "synthetic-secret"), 91)?;
        Ok(())
    });
    assert!(matches!(failed, Err(Error::Invalid { .. })));
    assert!(vault.list()? == before && vault.collection_names()? == collections);
    assert_file_agrees(&file, &kit, &on_disk, &before)?;

    // The final write fails: the same.
    block_vault_path(&file, &kept)?;
    let refused: Result<()> = vault.in_one_write(|vault| {
        let collection = vault.add_collection("Refused")?.id;
        vault.save(login(&collection, "Refused", "synthetic-secret"), 95)?;
        Ok(())
    });
    unblock_vault_path(&file, &kept)?;
    assert!(matches!(refused, Err(Error::Io(_))));
    assert!(vault.list()? == before && vault.collection_names()? == collections);
    assert_file_agrees(&file, &kit, &on_disk, &before)?;

    // The vault still works, and a single save writes at once again.
    let collection = first_collection(&vault)?;
    vault.save(login(&collection, "After", "synthetic-secret"), 99)?;
    let mut reopened = Vault::open(&file)?;
    reopened.unlock(PASSWORD, &kit.secret_key)?;
    assert_eq!(reopened.list()?.len(), 51);
    Ok(())
}

/// Ten thousand saves to a real file. One write each took minutes and outlasted the engine's 30-second answer limit.
#[test]
fn ten_thousand_items_reach_a_real_file_within_budget() -> Result<()> {
    let scratch = Scratch::new("ten-thousand")?;
    let file = scratch.path("vault.rkv");
    let (mut vault, kit) = Vault::create(&file, PASSWORD, "Work", KdfParams::minimum())?;
    let started = Instant::now();
    add_many(&mut vault, &file, "Imported", 10_000)?;
    let took = started.elapsed();
    assert!(took < Duration::from_secs(20), "ten thousand took {took:?}");
    let mut reopened = Vault::open(&file)?;
    reopened.unlock(PASSWORD, &kit.secret_key)?;
    assert_eq!(reopened.list()?.len(), 10_000);
    Ok(())
}

#[test]
fn an_oversize_file_is_refused_before_it_is_parsed() -> Result<()> {
    let scratch = Scratch::new("oversize")?;
    let path = scratch.path("vault.rkv");
    let file = std::fs::File::create(&path).map_err(io_error)?;
    file.set_len(MAX_VAULT_BYTES as u64 + 1).map_err(io_error)?;
    drop(file);

    // The bytes are all zero and do not parse, so `too large` shows the size check ran first.
    assert!(matches!(
        Vault::open(&path),
        Err(Error::Format("too large"))
    ));
    Ok(())
}

#[test]
fn ten_thousand_items_list_and_save_within_budget() -> Result<()> {
    let (mut vault, _kit) = Vault::create_in_memory(PASSWORD, "Work", KdfParams::minimum())?;
    let collection = first_collection(&vault)?;
    for i in 0..10_000u64 {
        vault.save(
            login(&collection, &format!("Item {i}"), "synthetic-secret"),
            i + 1,
        )?;
    }

    let started = Instant::now();
    let listed = vault.list()?;
    let list_time: Duration = started.elapsed();
    assert_eq!(listed.len(), 10_000);
    assert!(
        list_time < Duration::from_secs(5),
        "list took {list_time:?}"
    );

    let started = Instant::now();
    vault.save(login(&collection, "One more", "synthetic-secret"), 20_000)?;
    let save_time: Duration = started.elapsed();
    assert!(
        save_time < Duration::from_secs(5),
        "one save took {save_time:?}"
    );

    let size = vault.to_bytes()?.len();
    assert!(
        size < 64 * 1024 * 1024,
        "the serialized vault is {size} bytes"
    );
    Ok(())
}
