#![cfg(unix)]

use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn scratch(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "rightkit-key-ring-{}-{}-{}",
        std::process::id(),
        n,
        label
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn init_creates_ring_with_owner_only_permissions() {
    let root = scratch("init");
    let dir = root.join("arcane-keys");
    let out = KeyRing::init_ring(&dir, &[9u8; 32], "2026-10-30T00:00:00Z").unwrap();
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&out.key_path), 0o600);
    assert_eq!(mode(&dir.join(format!("{INIT_KEY_ID}.json"))), 0o600);
    let ring = KeyRing::load_dir(&dir).unwrap();
    assert_eq!(ring.active_key_id().unwrap(), INIT_KEY_ID);
    assert!(ring.get(INIT_KEY_ID).is_ok());
}

#[test]
fn second_init_refuses_and_keeps_existing_key() {
    let root = scratch("twice");
    let dir = root.join("arcane-keys");
    let first = KeyRing::init_ring(&dir, &[1u8; 32], "t1").unwrap();
    let before = std::fs::read_to_string(&first.key_path).unwrap();
    let error = KeyRing::init_ring(&dir, &[2u8; 32], "t2").unwrap_err();
    assert!(error.to_string().contains("already initialized"));
    assert_eq!(std::fs::read_to_string(&first.key_path).unwrap(), before);
}

#[test]
fn init_refuses_symlinked_directory() {
    let root = scratch("symlink-dir");
    let target = root.join("elsewhere");
    std::fs::create_dir_all(&target).unwrap();
    let dir = root.join("arcane-keys");
    symlink(&target, &dir).unwrap();
    let error = KeyRing::init_ring(&dir, &[3u8; 32], "t").unwrap_err();
    assert!(error.to_string().contains("symlink"));
    assert!(std::fs::read_dir(&target).unwrap().next().is_none());
}

#[test]
fn init_refuses_dangling_symlink_key_path() {
    let root = scratch("symlink-key");
    let dir = root.join("arcane-keys");
    std::fs::create_dir_all(&dir).unwrap();
    let victim = root.join("victim");
    symlink(
        &victim,
        dir.join(format!("{INIT_KEY_ID}.key"))
            .with_extension("json"),
    )
    .unwrap();
    assert!(KeyRing::init_ring(&dir, &[4u8; 32], "t").is_err());
    assert!(!victim.exists());
}

#[test]
fn init_rejects_short_key_material() {
    let root = scratch("short");
    assert!(KeyRing::init_ring(&root.join("k"), &[1u8; 8], "t").is_err());
}

#[test]
fn loader_refuses_group_or_world_readable_key() {
    let root = scratch("loose");
    let dir = root.join("arcane-keys");
    KeyRing::init_ring(&dir, &[5u8; 32], "t").unwrap();
    let key = dir.join(format!("{INIT_KEY_ID}.key"));
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
    let message = KeyRing::load_dir(&dir).err().unwrap().to_string();
    assert!(message.contains("chmod 600"), "{message}");
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(KeyRing::load_dir(&dir).is_ok());
}

#[test]
fn loader_refuses_symlinked_key_file_and_directory() {
    let root = scratch("loader-symlink");
    let real = root.join("real");
    KeyRing::init_ring(&real, &[6u8; 32], "t").unwrap();
    let link = root.join("link");
    symlink(&real, &link).unwrap();
    assert!(KeyRing::load_dir(&link)
        .err()
        .unwrap()
        .to_string()
        .contains("symlink"));
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    symlink(real.join(format!("{INIT_KEY_ID}.key")), other.join("x.key")).unwrap();
    assert!(KeyRing::load_dir(&other).is_err());
}

#[test]
fn missing_ring_message_names_init_command() {
    let root = scratch("missing");
    let message = KeyRing::load_dir(&root.join("absent"))
        .err()
        .unwrap()
        .to_string();
    assert!(message.contains(keys_init_command()), "{message}");
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let message = KeyRing::load_dir(&empty).err().unwrap().to_string();
    assert!(message.contains(keys_init_command()), "{message}");
}

#[test]
fn explicit_key_dir_wins_over_canonical() {
    let (path, source) = resolve_key_dir(Some(Path::new("/x/y"))).unwrap();
    assert_eq!(path, PathBuf::from("/x/y"));
    assert_eq!(source, KeyDirSource::Explicit);
}
