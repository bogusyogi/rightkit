//! The tests of `src/settings_import.rs`, a module of it.

use super::*;
use rightkit_app_settings::{FileFormat, HandleConfig, Schema, StoreOptions};
use rightkit_text_polish::vocabulary_store::VocabularyHost;
use rightkit_transcript_library::history::HistoryRetention;
use serde_json::json;
use std::sync::OnceLock;

fn settings_handle(path: fn() -> PathBuf) -> StoreHandle<SettingsBlob> {
    StoreHandle::new(HandleConfig {
        path,
        options: || {
            StoreOptions::new(Schema::new("settings-import-test", 1)).format(FileFormat::Flat)
        },
        defaults: SettingsBlob::default,
        open_attempts: 1,
        open_retry_delay: std::time::Duration::ZERO,
        event_sink: |_, _| {},
        on_change: None,
    })
}

/// One import over real files in a folder of its own: the sibling app's data is in `source`,
/// this application's beside it. Answers with the import, its store and the folder.
macro_rules! import_in {
    ($name:literal, $keys:expr, $maps:expr) => {{
        fn root() -> PathBuf {
            let process = std::process::id();
            std::env::temp_dir().join(format!("rk-settings-import-{}-{process}", $name))
        }
        fn store() -> &'static StoreHandle<SettingsBlob> {
            static STORE: OnceLock<StoreHandle<SettingsBlob>> = OnceLock::new();
            STORE.get_or_init(|| settings_handle(|| root().join("settings.json")))
        }
        static VOCABULARY: PersistedVocabulary = PersistedVocabulary::new(VocabularyHost {
            path: || root().join("vocabulary.json"),
            write: |path, bytes| std::fs::write(path, bytes),
        });
        static IMPORT: SettingsImport = SettingsImport::new(ImportSpec {
            source_dir: || Some(root().join("source")),
            journal_path: || root().join("undo.json"),
            keys: $keys,
            maps: $maps,
            shortcut_prefix: "hotkey_",
            limits: limits::Limits {
                max_term_len: 64,
                max_aliases: 4,
                max_alias_len: 64,
                max_import_terms: 100,
            },
            store,
            defaults: SettingsBlob::default,
            vocabulary: &VOCABULARY,
            model_installed: |_| true,
            surfaces: DictationSurfaces::new(
                SettingsBlob::default,
                || Ok(()),
                |_| false,
                String::new,
            ),
            write_file: |path, bytes| std::fs::write(path, bytes),
            text: ImportText {
                source_too_new: "too new",
                source_missing: "missing",
                model_missing: "no model",
            },
        });
        let _ = std::fs::remove_dir_all(root());
        std::fs::create_dir_all(root().join("source")).unwrap();
        (&IMPORT, store, root())
    }};
}

/// The application's commit: one patch, over the given revision when there is one.
fn save(
    store: &StoreHandle<SettingsBlob>,
    patch: Value,
    expected: Option<u64>,
) -> Result<(), String> {
    store
        .transact_at(expected, |blob| apply_patch_to(blob, &patch))
        .map(|_| ())
}

/// The same commit for an application that refuses one chord for two actions.
fn save_chords(
    store: &StoreHandle<SettingsBlob>,
    patch: Value,
    expected: Option<u64>,
) -> Result<(), String> {
    store
        .transact_at(expected, |blob| {
            apply_patch_to(blob, &patch)?;
            let chords = [
                &blob.hotkey_toggle,
                &blob.hotkey_cancel,
                &blob.hotkey_open_hub,
            ];
            let mut used = HashSet::new();
            if chords.into_iter().flatten().all(|chord| used.insert(chord)) {
                Ok(())
            } else {
                Err("taken".to_string())
            }
        })
        .map(|_| ())
}

fn pick(items: &[&str], vocabulary: bool) -> ImportSelection {
    ImportSelection {
        items: items.iter().map(|item| item.to_string()).collect(),
        vocabulary,
    }
}

#[test]
fn a_settings_file_freed_after_a_refused_open_keeps_the_users_entries() {
    let (import, store, root) = import_in!("refused", &[], &["snippets"]);
    let theirs = json!({ "snippets": { "theirs": "imported" } });
    std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
    // A directory where the file belongs: the open is refused, as for a locked file.
    std::fs::create_dir(root.join("settings.json")).unwrap();
    assert!(!import.preview().unwrap().errors.is_empty());

    std::fs::remove_dir(root.join("settings.json")).unwrap();
    let mine = json!({ "snippets": { "mine": "kept" } });
    std::fs::write(root.join("settings.json"), mine.to_string()).unwrap();
    let commit = |patch: Value, expected: Option<u64>| save(store(), patch, expected);
    import
        .apply(pick(&["snippets:theirs"], false), &commit)
        .unwrap();

    assert_eq!(
        serde_json::to_value(store().snapshot().snippets).unwrap(),
        json!({ "mine": "kept", "theirs": "imported" })
    );
}

#[test]
fn undo_neither_replaces_a_later_choice_nor_shortens_history() {
    let (import, store, root) = import_in!("retention", &["history_retention"], &[]);
    let commit = |patch: Value, expected: Option<u64>| save(store(), patch, expected);
    let held = || store().snapshot().history_retention;
    let theirs = json!({ "history_retention": "30_days" });
    std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
    commit(json!({ "history_retention": "7_days" }), None).unwrap();
    import
        .apply(pick(&["history_retention"], false), &commit)
        .unwrap();
    commit(json!({ "history_retention": "forever" }), None).unwrap();

    let undone = import.rollback(&commit).unwrap();
    assert_eq!(undone.kept, ["history_retention"]);
    assert_eq!(held(), Some(HistoryRetention::Forever));

    // An older record has no imported value. It still reads, and still shortens nothing.
    let older = json!({ "before": { "history_retention": "7_days" }, "entries": [], "terms": [] });
    std::fs::write(root.join("undo.json"), older.to_string()).unwrap();
    let undone = import.rollback(&commit).unwrap();
    assert_eq!(undone.kept, ["history_retention"]);
    assert_eq!(held(), Some(HistoryRetention::Forever));
}

#[test]
fn the_standard_lists_offer_the_shared_settings_and_nothing_else() {
    let (import, _store, root) = import_in!("standard", STANDARD_IMPORT_KEYS, STANDARD_IMPORT_MAPS);
    let theirs = json!({
        "schema_version": CURRENT_SCHEMA_VERSION,
        "dictation_language": "fr",
        "app_theme": "ember",
        "snippets": { "theirs": "imported" },
    });
    std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
    let offered: Vec<String> = import
        .preview()
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(offered, ["dictation_language", "snippets:theirs"]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_unreadable_vocabulary_is_neither_imported_into_nor_forgotten_by_undo() {
    let (import, store, root) = import_in!("vocabulary", &[], &[]);
    let commit = |patch: Value, expected: Option<u64>| save(store(), patch, expected);
    let theirs = json!({
        "entries": [{ "id": 1, "term": "Kubernetes", "created_at_ms": 0 }],
        "next_id": 2
    });
    std::fs::write(root.join("source/vocabulary.json"), theirs.to_string()).unwrap();
    std::fs::write(root.join("vocabulary.json"), "not json").unwrap();

    assert!(import.apply(pick(&[], true), &commit).is_err());
    assert!(!root.join("undo.json").exists());

    let record = json!({ "before": {}, "entries": [], "terms": ["Kubernetes"] });
    std::fs::write(root.join("undo.json"), record.to_string()).unwrap();
    assert!(import.rollback(&commit).is_err());
    assert!(root.join("undo.json").exists());
}

#[test]
fn undo_puts_shortcuts_back_in_one_patch() {
    let (import, store, root) = import_in!("shortcuts", &["hotkey_cancel", "hotkey_open_hub"], &[]);
    let commit = |patch: Value, expected: Option<u64>| save_chords(store(), patch, expected);
    let theirs = json!({ "hotkey_cancel": "Alt+Y", "hotkey_open_hub": "Alt+X" });
    std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
    commit(json!({ "hotkey_cancel": "Alt+X" }), None).unwrap();
    let picked = pick(&["hotkey_cancel", "hotkey_open_hub"], false);
    import.apply(picked, &commit).unwrap();
    assert_eq!(store().snapshot().hotkey_open_hub.as_deref(), Some("Alt+X"));

    assert!(import.rollback(&commit).unwrap().kept.is_empty());
    let held = store().snapshot();
    assert_eq!(held.hotkey_cancel.as_deref(), Some("Alt+X"));
    assert_eq!(held.hotkey_open_hub, None);
}

#[test]
fn a_later_import_goes_back_to_what_the_user_had_set_in_between() {
    let run = |before: &str, imported: &str, term: &str| Journal {
        before: BTreeMap::from([("push_to_talk_key".to_string(), before.into())]),
        imported: BTreeMap::from([("push_to_talk_key".to_string(), imported.into())]),
        entries: vec![JournalEntry {
            key: "snippets".into(),
            entry: "sig".into(),
            before: before.into(),
            imported: imported.into(),
        }],
        terms: vec![JournalTerm::Named(term.to_string())],
    };
    let mut saved = run("first", "one", "alpha");
    // Nothing changed in between: the first values stay.
    saved.absorb(&run("one", "two", "beta"));
    assert_eq!(saved.before["push_to_talk_key"], Value::from("first"));
    assert_eq!(saved.entries[0].before, Value::from("first"));
    // The user set their own in between: that is what an undo goes back to.
    saved.absorb(&run("mine", "three", "gamma"));
    assert_eq!(saved.before["push_to_talk_key"], Value::from("mine"));
    assert_eq!(saved.imported["push_to_talk_key"], Value::from("three"));
    assert_eq!(saved.entries.len(), 1);
    assert_eq!(saved.entries[0].before, Value::from("mine"));
    assert_eq!(saved.entries[0].imported, Value::from("three"));
    let names: Vec<&str> = saved.terms.iter().map(JournalTerm::name).collect();
    assert_eq!(names, ["alpha", "beta", "gamma"]);
}

#[test]
fn undo_keeps_a_term_the_user_added_again() {
    let (import, store, root) = import_in!("readded", &[], &[]);
    let commit = |patch: Value, expected: Option<u64>| save(store(), patch, expected);
    let vocabulary = import.spec.vocabulary;
    let imported = vocabulary.add("Kubernetes").unwrap();
    let record = json!({ "before": {}, "entries": [], "terms": [
        { "id": imported.id, "term": "Kubernetes", "sounds_like": [] },
        "Parakeet"
    ]});
    std::fs::write(root.join("undo.json"), record.to_string()).unwrap();
    assert!(JournalTerm::added(imported.clone()).is(&imported));

    vocabulary.remove(imported.id).unwrap();
    let aliases = vec!["cube net ease".to_string()];
    vocabulary
        .add_with_aliases("Kubernetes", aliases.clone())
        .unwrap();
    // The older record names this one only, so its aliases may be the user's.
    vocabulary.add_with_aliases("Parakeet", aliases).unwrap();

    let undone = import.rollback(&commit).unwrap();
    assert_eq!(
        undone.kept,
        ["vocabulary:Kubernetes", "vocabulary:Parakeet"]
    );
    assert_eq!(vocabulary.list().len(), 2);
}

#[test]
fn an_imported_swap_of_shortcuts_is_not_lost() {
    let (import, store, root) = import_in!("swap", &["hotkey_cancel", "hotkey_open_hub"], &[]);
    let commit = |patch: Value, expected: Option<u64>| save_chords(store(), patch, expected);
    let held = json!({ "hotkey_cancel": "Alt+X", "hotkey_open_hub": "Alt+Y" });
    commit(held, None).unwrap();
    let theirs = json!({ "hotkey_cancel": "Alt+Y", "hotkey_open_hub": "Alt+X" });
    std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
    let picked = pick(&["hotkey_cancel", "hotkey_open_hub"], false);
    let result = import.apply(picked, &commit).unwrap();

    assert!(result.not_imported.is_empty());
    assert_eq!(store().snapshot().hotkey_cancel.as_deref(), Some("Alt+Y"));
    assert_eq!(store().snapshot().hotkey_open_hub.as_deref(), Some("Alt+X"));
}

#[test]
fn a_refused_shortcut_is_kept_and_the_undo_goes_on() {
    const KEYS: &[&str] = &["hotkey_cancel", "hotkey_open_hub", "history_retention"];
    let (import, store, root) = import_in!("taken", KEYS, &[]);
    let commit = |patch: Value, expected: Option<u64>| save_chords(store(), patch, expected);
    let held = json!({
        "hotkey_cancel": "Alt+X",
        "hotkey_open_hub": "Alt+H",
        "history_retention": "30_days"
    });
    commit(held, None).unwrap();
    let theirs = json!({
        "hotkey_cancel": "Alt+Y",
        "hotkey_open_hub": "Alt+I",
        "history_retention": "forever"
    });
    std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
    import.apply(pick(KEYS, false), &commit).unwrap();
    commit(json!({ "hotkey_toggle": "Alt+X" }), None).unwrap();

    let undone = import.rollback(&commit).unwrap();
    // The retention in the answer shows that the settings step still ran.
    assert_eq!(undone.kept, ["hotkey_cancel", "history_retention"]);
    assert_eq!(store().snapshot().hotkey_cancel.as_deref(), Some("Alt+Y"));
    assert_eq!(store().snapshot().hotkey_open_hub.as_deref(), Some("Alt+H"));
}

#[test]
fn the_planned_terms_are_on_record_before_anything_is_saved() {
    let (import, _, root) = import_in!("planned", &["history_retention"], &[]);
    let theirs = json!({ "history_retention": "30_days" });
    std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
    let words = json!({
        "entries": [{ "id": 1, "term": "Kubernetes", "created_at_ms": 0 }],
        "next_id": 2
    });
    std::fs::write(root.join("source/vocabulary.json"), words.to_string()).unwrap();
    // What a crash during the first save would leave behind.
    let left = std::cell::RefCell::new(String::new());
    let commit = |_: Value, _: Option<u64>| -> Result<(), String> {
        *left.borrow_mut() = std::fs::read_to_string(root.join("undo.json")).unwrap();
        Err("stopped".to_string())
    };

    assert!(import
        .apply(pick(&["history_retention"], true), &commit)
        .is_err());
    assert!(left.borrow().contains("Kubernetes"));
    assert!(!root.join("undo.json").exists());
}

#[test]
fn an_entry_edited_during_an_import_is_not_overwritten() {
    let (import, store, root) = import_in!("stale", &[], &["snippets"]);
    let theirs = json!({ "snippets": { "sig": "theirs" } });
    std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
    save(store(), json!({ "snippets": { "mine": "kept" } }), None).unwrap();
    // The user saves an edit between the import's read and its save.
    let commit = |patch: Value, expected: Option<u64>| {
        save(store(), json!({ "snippets": { "mine": "edited" } }), None)?;
        save(store(), patch, expected)
    };

    assert!(import
        .apply(pick(&["snippets:sig"], false), &commit)
        .is_err());
    assert_eq!(
        serde_json::to_value(store().snapshot().snippets).unwrap(),
        json!({ "mine": "edited" })
    );
    assert!(!root.join("undo.json").exists());
}

#[test]
fn a_preview_leaves_the_vocabulary_file_alone() {
    let (import, _, root) = import_in!("preview", &[], &[]);
    let theirs = json!({
        "entries": [{ "id": 1, "term": "Kubernetes", "created_at_ms": 0 }],
        "next_id": 2
    });
    std::fs::write(root.join("source/vocabulary.json"), theirs.to_string()).unwrap();

    assert_eq!(import.preview().unwrap().vocabulary, ["Kubernetes"]);
    assert!(!root.join("vocabulary.json").exists());
}

#[test]
fn a_shorter_retention_is_flagged_even_over_the_default() {
    let keep = |retention| SettingsBlob {
        history_retention: Some(retention),
        ..SettingsBlob::default()
    };
    let differ = |source, held| {
        let items = setting_differences(
            &keep(source),
            &keep(held),
            &keep(HistoryRetention::Forever),
            &["history_retention"],
            &[],
        )
        .unwrap();
        (items[0].conflict, items[0].deletes_history)
    };
    use HistoryRetention::{Forever, SevenDays, ThirtyDays};
    assert_eq!(differ(SevenDays, Forever), (true, true));
    assert_eq!(differ(SevenDays, ThirtyDays), (true, true));
    assert_eq!(differ(ThirtyDays, SevenDays), (true, false));
    assert_eq!(differ(Forever, SevenDays), (true, false));
}

#[test]
fn undo_leaves_an_entry_the_user_changed_since() {
    let entry = |name: &str, before: Value| JournalEntry {
        key: "snippets".into(),
        entry: name.into(),
        before,
        imported: "imported".into(),
    };
    let current = Map::from_iter([(
        "snippets".to_string(),
        serde_json::json!({ "new": "imported", "old": "imported", "edited": "mine" }),
    )]);
    let mut rest = BTreeMap::new();
    let kept = put_back_entries(
        &mut rest,
        &current,
        &[
            entry("new", Value::Null),
            entry("old", "earlier".into()),
            entry("edited", "earlier".into()),
        ],
    );
    assert_eq!(
        rest["snippets"],
        serde_json::json!({ "old": "earlier", "edited": "mine" })
    );
    assert_eq!(kept, ["snippets:edited"]);
}
