//! Durability answers, quarantine naming, overwrite-on-corrupt, trailing newline, and the flat
//! migration hook.
use rightkit_app_settings::{
    Error, FileFormat, OnCorrupt, PublicationDurability, QuarantineName, ReplaceMode, Schema,
    Store, StoreOptions,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
struct Za {
    z: u32,
    a: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
struct Cfg {
    z: u32,
    a: u32,
    new_name: String,
    n: u32,
}

type Migrated = Result<(serde_json::Map<String, Value>, bool), Error>;

fn schema() -> Schema {
    Schema::new("w", 1)
}

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with(".lock"))
        .collect();
    v.sort();
    v
}

#[test]
fn achieved_durability_states_what_the_platform_gives_per_mode() {
    let opts = |mode: ReplaceMode, durable: bool| {
        StoreOptions::new(schema())
            .replace_mode(mode)
            .durable(durable)
    };
    // durable(false) flushes nothing, on any platform and in any mode.
    for mode in [ReplaceMode::Rename, ReplaceMode::MoveWriteThrough] {
        for exists in [false, true] {
            assert_eq!(
                opts(mode, false).achieved_durability(exists),
                PublicationDurability::None,
                "{mode:?} exists={exists}"
            );
        }
    }
    if cfg!(windows) {
        use PublicationDurability::{FileFlushedOnly, WriteThroughMove};
        assert_eq!(
            opts(ReplaceMode::Rename, true).achieved_durability(true),
            FileFlushedOnly
        );
        assert_eq!(
            opts(ReplaceMode::Rename, true).achieved_durability(false),
            FileFlushedOnly
        );
        assert_eq!(
            opts(ReplaceMode::MoveWriteThrough, true).achieved_durability(true),
            WriteThroughMove
        );
        assert_eq!(
            opts(ReplaceMode::MoveWriteThrough, true).achieved_durability(false),
            WriteThroughMove
        );
    } else {
        // Unix and macOS: the directory is flushed after the rename whatever the mode.
        for mode in [ReplaceMode::Rename, ReplaceMode::MoveWriteThrough] {
            for exists in [false, true] {
                assert_eq!(
                    opts(mode, true).achieved_durability(exists),
                    PublicationDurability::DirectoryFlushed,
                    "{mode:?} exists={exists}"
                );
            }
        }
    }
}

#[test]
fn overwrite_never_copies_a_damaged_file_over_a_good_backup() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    let bak = d.path().join("s.json.bak");
    let good = serde_json::to_vec(&json!({
        "schemaVersion": 1, "namespace": "w", "values": {"n": 4}, "revision": 1
    }))
    .unwrap();
    fs::write(&bak, &good).unwrap();
    fs::write(&p, b"{ broken").unwrap();
    let s = Store::<Cfg>::open_path(
        &p,
        StoreOptions::new(schema()).on_corrupt(OnCorrupt::Overwrite),
    )
    .unwrap();
    assert_eq!(s.get().n, 4, "restored from the backup");
    assert_eq!(fs::read(&bak).unwrap(), good, "the good .bak is intact");
}

#[test]
fn overwrite_replaces_a_damaged_file_and_keeps_no_quarantine_copy() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    fs::write(&p, b"{ broken").unwrap();
    let s = Store::<Cfg>::open_path(
        &p,
        StoreOptions::new(schema()).on_corrupt(OnCorrupt::Overwrite),
    )
    .unwrap();
    assert_eq!(s.get(), Cfg::default());
    assert!(serde_json::from_slice::<Value>(&fs::read(&p).unwrap()).is_ok());
    assert!(
        listing(d.path()).iter().all(|n| !n.contains("corrupt")),
        "{:?}",
        listing(d.path())
    );
}

#[test]
fn overwrite_with_keep_copy_copies_the_damaged_bytes_before_the_replace() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    fs::write(&p, b"{ broken").unwrap();
    let opts = StoreOptions::new(schema())
        .on_corrupt(OnCorrupt::Overwrite)
        .keep_corrupt_copy(true)
        .quarantine_name(QuarantineName::Fixed(".corrupt".into()));
    Store::<Cfg>::open_path(&p, opts).unwrap();
    assert_eq!(
        fs::read(d.path().join("s.json.corrupt")).unwrap(),
        b"{ broken"
    );
    assert!(serde_json::from_slice::<Value>(&fs::read(&p).unwrap()).is_ok());
}

#[test]
fn fixed_quarantine_name_overwrites_the_previous_quarantine() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    let opts =
        || StoreOptions::new(schema()).quarantine_name(QuarantineName::Fixed(".corrupt".into()));
    fs::write(&p, b"{ first").unwrap();
    Store::<Cfg>::open_path(&p, opts()).unwrap();
    fs::write(&p, b"{ second").unwrap();
    Store::<Cfg>::open_path(&p, opts()).unwrap();
    assert_eq!(
        fs::read(d.path().join("s.json.corrupt")).unwrap(),
        b"{ second"
    );
    let corrupt: Vec<_> = listing(d.path())
        .into_iter()
        .filter(|n| n.contains("corrupt"))
        .collect();
    assert_eq!(corrupt, vec!["s.json.corrupt".to_string()]);
}

#[test]
fn timestamped_quarantine_is_the_default() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    fs::write(&p, b"{ first").unwrap();
    Store::<Cfg>::open_path(&p, StoreOptions::new(schema())).unwrap();
    assert!(listing(d.path())
        .iter()
        .any(|n| n.starts_with("s.json.corrupt-")));
}

#[test]
fn a_bad_quarantine_suffix_is_refused_at_open() {
    for bad in ["", "a/b", "a\\b"] {
        let d = tempfile::tempdir().unwrap();
        let r = Store::<Cfg>::open_path(
            d.path().join("s.json"),
            StoreOptions::new(schema()).quarantine_name(QuarantineName::Fixed(bad.into())),
        );
        assert!(matches!(r, Err(Error::BadSchema(_))), "{bad:?}");
    }
}

#[test]
fn trailing_newline_does_not_sort_keys_or_rewrite_an_unchanged_file() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    let original = "{\n  \"z\": 1,\n  \"a\": 2\n}";
    fs::write(&p, original).unwrap();
    let opts = |nl: bool| {
        StoreOptions::new(schema())
            .format(FileFormat::Flat)
            .trailing_newline(nl)
    };
    let s = Store::<Za>::open_path(&p, opts(true)).unwrap();
    // Nothing changed: the bytes stay exactly as they were.
    s.patch(&json!({"a": 2}), None).unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), original);
    // A real change keeps key order and adds the newline.
    s.patch(&json!({"a": 3}), None).unwrap();
    assert_eq!(
        fs::read_to_string(&p).unwrap(),
        "{\n  \"z\": 1,\n  \"a\": 3\n}\n"
    );
    // Off (default): the file stays without one.
    let d2 = tempfile::tempdir().unwrap();
    let p2 = d2.path().join("s.json");
    fs::write(&p2, original).unwrap();
    let s2 = Store::<Za>::open_path(&p2, opts(false)).unwrap();
    s2.patch(&json!({"a": 3}), None).unwrap();
    assert!(!fs::read(&p2).unwrap().ends_with(b"\n"));
}

#[test]
fn trailing_newline_on_a_new_flat_file_and_on_the_envelope() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("flat.json");
    Store::<Cfg>::open_path(
        &p,
        StoreOptions::new(schema())
            .format(FileFormat::Flat)
            .trailing_newline(true),
    )
    .unwrap()
    .update(|v| {
        v.n = 1;
        Ok(())
    })
    .unwrap();
    let text = fs::read_to_string(&p).unwrap();
    assert!(text.ends_with("}\n") && text.contains("\n  \""), "{text:?}");
    let q = d.path().join("env.json");
    Store::<Cfg>::open_path(&q, StoreOptions::new(schema()).trailing_newline(true))
        .unwrap()
        .update(|v| {
            v.n = 1;
            Ok(())
        })
        .unwrap();
    assert!(fs::read(&q).unwrap().ends_with(b"\n"));
    // Default: unchanged, no newline.
    let r = d.path().join("plain.json");
    Store::<Cfg>::open_path(&r, StoreOptions::new(schema()).format(FileFormat::Flat))
        .unwrap()
        .update(|v| {
            v.n = 1;
            Ok(())
        })
        .unwrap();
    assert!(!fs::read(&r).unwrap().ends_with(b"\n"));
}

fn rename_hook(
    calls: Arc<AtomicUsize>,
    seen: Arc<Mutex<Vec<Vec<String>>>>,
) -> impl Fn(serde_json::Map<String, Value>) -> Migrated + Send + Sync + 'static {
    move |mut m| {
        calls.fetch_add(1, Ordering::SeqCst);
        seen.lock().unwrap().push(m.keys().cloned().collect());
        match m.remove("old_name") {
            Some(v) => {
                m.insert("new_name".into(), v);
                Ok((m, true))
            }
            None => Ok((m, false)),
        }
    }
}

#[test]
fn flat_migration_runs_once_on_open_before_defaults_and_commits_once() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    fs::write(&p, "{\n  \"old_name\": \"x\",\n  \"n\": 1\n}").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let opts = StoreOptions::new(schema())
        .format(FileFormat::Flat)
        .defaults_provider(|| json!({"z": 8, "a": 9, "new_name": "dflt", "n": 7}))
        .flat_migration(rename_hook(calls.clone(), seen.clone()));
    let s = Store::<Cfg>::open_path(&p, opts.clone()).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1, "once");
    assert_eq!(
        seen.lock().unwrap()[0],
        vec!["n".to_string(), "old_name".to_string()],
        "the hook sees the stored keys only, no defaults"
    );
    assert_eq!(s.get().new_name, "x");
    let on_disk: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
    assert_eq!(on_disk["new_name"], "x");
    assert!(on_disk.get("old_name").is_none());
    assert_eq!(on_disk["n"], 1);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "get and the commit do not run it again"
    );
    // A second open runs it (once more), finds nothing to change, and writes nothing.
    let bytes = fs::read(&p).unwrap();
    Store::<Cfg>::open_path(&p, opts).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(fs::read(&p).unwrap(), bytes);
}

#[test]
fn flat_migration_runs_before_repair() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    fs::write(&p, r#"{"old_name": "x", "n": 1}"#).unwrap();
    // The hook produces an invalid `n`; repair then takes the default for it.
    let opts = StoreOptions::new(schema())
        .format(FileFormat::Flat)
        .defaults_provider(|| json!({"z": 0, "a": 0, "new_name": "", "n": 7}))
        .flat_migration(|mut m| {
            m.insert("n".into(), json!("bad"));
            Ok((m, true))
        });
    let s = Store::<Cfg>::open_path(&p, opts).unwrap();
    assert_eq!(s.get().n, 7);
}

#[test]
fn flat_migration_is_not_run_read_only_for_missing_files_or_envelopes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mk = |format| {
        StoreOptions::new(schema())
            .format(format)
            .flat_migration(rename_hook(calls.clone(), seen.clone()))
    };
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    fs::write(&p, r#"{"old_name": "x"}"#).unwrap();
    let before = fs::read(&p).unwrap();
    let ro = Store::<Cfg>::open_read_only(&p, mk(FileFormat::Flat)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0, "read-only");
    assert_eq!(ro.get().new_name, "", "the unmigrated file");
    assert_eq!(fs::read(&p).unwrap(), before);
    // Missing file: nothing to migrate.
    Store::<Cfg>::open_path(d.path().join("missing.json"), mk(FileFormat::Flat)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0, "missing file");
    // Envelope format: the hook is for flat files only.
    Store::<Cfg>::open_path(d.path().join("env.json"), mk(FileFormat::Envelope)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0, "envelope");
}

#[test]
fn a_failing_flat_migration_aborts_the_open_and_writes_nothing() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s.json");
    fs::write(&p, r#"{"old_name": "x"}"#).unwrap();
    let before = (fs::read(&p).unwrap(), listing(d.path()));
    let opts = StoreOptions::new(schema())
        .format(FileFormat::Flat)
        .flat_migration(|_| Err(Error::Invalid("nope".into())));
    assert!(matches!(
        Store::<Cfg>::open_path(&p, opts),
        Err(Error::Invalid(_))
    ));
    assert_eq!((fs::read(&p).unwrap(), listing(d.path())), before);
}
