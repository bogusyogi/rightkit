//! The guarantees a host relies on for one flat settings file.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_app_settings::{Error, FileFormat, QuarantineName, Schema, Store, StoreOptions};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Default, Serialize, Deserialize)]
struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    close_behavior: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app_theme: Option<String>,
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rk-settings-file-{label}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn open(path: &Path) -> Result<Store<Settings>, Error> {
    let options = StoreOptions::new(Schema::new("example", 1))
        .format(FileFormat::Flat)
        .trailing_newline(true)
        .quarantine_name(QuarantineName::Fixed(".corrupt".to_string()))
        .defaults_provider(|| json!({ "close_behavior": "destroy" }));
    Store::open_path(path, options)
}

#[test]
fn rejected_mutation_changes_nothing() {
    let d = dir("reject");
    let p = d.join("settings.json");
    std::fs::write(&p, br#"{"close_behavior":"minimize"}"#).unwrap();
    let store = open(&p).unwrap();
    let before = std::fs::read(&p).unwrap();
    let result: Result<(), _> = store.update(|b| {
        b.close_behavior = Some("destroy".to_string());
        Err(Error::Invalid("no".into()))
    });
    assert!(result.is_err());
    assert_eq!(std::fs::read(&p).unwrap(), before);
    assert_eq!(store.get().close_behavior.as_deref(), Some("minimize"));
    std::fs::remove_dir_all(d).unwrap();
}

/// A handle that shares reading only lets the store read the file and makes the replace fail.
#[cfg(windows)]
#[test]
fn failed_replace_keeps_old_file_and_in_memory_value() {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_SHARE_READ: u32 = 1;
    let d = dir("replace");
    let p = d.join("settings.json");
    std::fs::write(&p, br#"{"close_behavior":"minimize"}"#).unwrap();
    let store = open(&p).unwrap();
    let before = std::fs::read(&p).unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&p)
        .unwrap();
    let result = store.update(|b| {
        b.close_behavior = Some("destroy".to_string());
        Ok(())
    });
    drop(held);
    assert!(result.is_err());
    assert_eq!(std::fs::read(&p).unwrap(), before);
    assert_eq!(store.get().close_behavior.as_deref(), Some("minimize"));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn missing_file_loads_defaults_and_first_save_creates_it() {
    let d = dir("missing");
    let p = d.join("settings.json");
    let store = open(&p).unwrap();
    assert!(!p.exists());
    store
        .update(|b| {
            b.close_behavior = Some("quit".into());
            Ok(())
        })
        .unwrap();
    let saved: Settings = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    assert_eq!(saved.close_behavior.as_deref(), Some("quit"));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn legacy_flat_file_keeps_values_and_unknown_keys_and_stays_flat() {
    let d = dir("legacy");
    let p = d.join("settings.json");
    std::fs::write(
        &p,
        br#"{"close_behavior":"quit","pill_position_mon_0":{"x":1.0,"y":2.0}}"#,
    )
    .unwrap();
    let store = open(&p).unwrap();
    assert_eq!(store.get().close_behavior.as_deref(), Some("quit"));
    store
        .update(|b| {
            b.app_theme = Some("dark".into());
            Ok(())
        })
        .unwrap();
    let raw: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    assert_eq!(raw["close_behavior"], "quit");
    assert_eq!(raw["app_theme"], "dark");
    assert_eq!(raw["pill_position_mon_0"]["x"], 1.0);
    assert!(raw.get("values").is_none() && raw.get("schemaVersion").is_none());
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn unparseable_file_is_backed_up_to_corrupt_file_then_defaults() {
    let d = dir("corrupt");
    let p = d.join("settings.json");
    std::fs::write(&p, b"{not json").unwrap();
    let store = open(&p).unwrap();
    assert_eq!(store.get().close_behavior.as_deref(), Some("destroy"));
    // The damaged bytes stay in place until the first write, then are quarantined; they are
    // never written over.
    assert_eq!(std::fs::read(&p).unwrap(), b"{not json");
    store
        .update(|b| {
            b.app_theme = Some("dark".into());
            Ok(())
        })
        .unwrap();
    assert_eq!(
        std::fs::read(d.join("settings.json.corrupt")).unwrap(),
        b"{not json"
    );
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn unreadable_file_refuses_open_and_is_left_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("denied");
    let p = d.join("settings.json");
    std::fs::write(&p, br#"{"close_behavior":"quit"}"#).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&p).is_ok() {
        return; // running as a user that bypasses file modes
    }
    assert!(open(&p).is_err());
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), br#"{"close_behavior":"quit"}"#);
    std::fs::remove_dir_all(d).unwrap();
}
