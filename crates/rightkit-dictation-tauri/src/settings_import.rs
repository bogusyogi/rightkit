//! Taking over the settings and vocabulary of a sibling dictation app that stores them in the same
//! shapes: what differs, what the user picked, and one undo record for everything imported.
//!
//! The application names the folder, the keys it offers and its own wording in [`ImportSpec`], and
//! passes its settings patch command body as [`CommitPatch`]. Every method blocks.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rightkit_app_settings::StoreHandle;
use rightkit_dictation_core::settings::{migrate, SettingsBlob, CURRENT_SCHEMA_VERSION};
use rightkit_text_polish::vocabulary::VocabularyStore;
use rightkit_text_polish::vocabulary_limits as limits;
use rightkit_text_polish::vocabulary_store::PersistedVocabulary;
use rightkit_transcript_library::file_store::AtomicWrite;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::settings_effects::DictationSurfaces;
use crate::vocabulary_commands::{add_vocabulary, import_vocabulary, remove_vocabulary};

/// The application's words.
#[derive(Clone, Copy)]
pub struct ImportText {
    /// The source was written by a newer settings schema.
    pub source_too_new: &'static str,
    pub source_missing: &'static str,
    /// Follows `asr_backend: ` when the chosen speech model is not on disk.
    pub model_missing: &'static str,
}

/// What the application supplies.
#[derive(Clone, Copy)]
pub struct ImportSpec {
    /// The sibling app's data folder, which holds `settings.json` and `vocabulary.json`.
    pub source_dir: fn() -> Option<PathBuf>,
    /// The undo record.
    pub journal_path: fn() -> PathBuf,
    /// The settings offered, in the order shown.
    pub keys: &'static [&'static str],
    /// The settings offered entry by entry.
    pub maps: &'static [&'static str],
    /// A key with this prefix is a shortcut: it is saved alone, and a refused one is reported
    /// instead of failing the import.
    pub shortcut_prefix: &'static str,
    pub limits: limits::Limits,
    pub store: fn() -> &'static StoreHandle<SettingsBlob>,
    pub defaults: fn() -> SettingsBlob,
    pub vocabulary: &'static PersistedVocabulary,
    pub model_installed: fn(&str) -> bool,
    pub surfaces: DictationSurfaces,
    pub write_file: AtomicWrite,
    pub text: ImportText,
}

/// Saves one settings patch with its effects, as the application's settings command does.
pub type CommitPatch<'a> = dyn Fn(Value) -> Result<(), String> + 'a;

#[derive(Serialize)]
pub struct ImportItem {
    id: String,
    key: &'static str,
    entry: Option<String>,
    value: Value,
    current: Value,
    conflict: bool,
    deletes_history: bool,
}

#[derive(Serialize, Default)]
pub struct ImportPreview {
    found: bool,
    can_undo: bool,
    items: Vec<ImportItem>,
    vocabulary: Vec<String>,
    errors: Vec<String>,
}

#[derive(Deserialize)]
pub struct ImportSelection {
    items: Vec<String>,
    vocabulary: bool,
}

#[derive(Serialize, Default)]
pub struct ImportResult {
    settings: usize,
    terms: usize,
    not_imported: Vec<String>,
    rejected_terms: Vec<String>,
}

#[derive(Serialize, Default)]
pub struct UndoResult {
    /// What the undo left as it is: settings changed since the import, and a history retention
    /// that going back would shorten. Named as the preview's item ids are.
    kept: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct JournalEntry {
    key: String,
    entry: String,
    before: Value,
    imported: Value,
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Journal {
    before: BTreeMap<String, Value>,
    /// What each key of `before` held after its import. An older record has none.
    #[serde(default)]
    imported: BTreeMap<String, Value>,
    entries: Vec<JournalEntry>,
    terms: Vec<String>,
}

impl Journal {
    /// Add a later run: the first `before` of a key stays, an entry takes the newer import.
    fn absorb(&mut self, run: &Journal) {
        for (key, value) in &run.before {
            self.before.entry(key.clone()).or_insert(value.clone());
        }
        self.imported.extend(run.imported.clone());
        for added in &run.entries {
            match self
                .entries
                .iter_mut()
                .find(|held| held.key == added.key && held.entry == added.entry)
            {
                Some(held) => held.imported = added.imported.clone(),
                None => self.entries.push(added.clone()),
            }
        }
        self.terms.extend(run.terms.iter().cloned());
    }

    /// A setting that was not written leaves the record.
    fn forget(&mut self, key: &str) {
        self.before.remove(key);
        self.imported.remove(key);
    }

    /// Take the imported values from what is stored, which a saved patch may have normalized.
    fn read_back(&mut self, stored: &Map<String, Value>) {
        for (key, value) in &mut self.imported {
            *value = stored.get(key).cloned().unwrap_or(Value::Null);
        }
        for added in &mut self.entries {
            let held = stored.get(&added.key).and_then(|map| map.get(&added.entry));
            added.imported = held.cloned().unwrap_or(Value::Null);
        }
    }
}

struct Plan {
    items: Vec<ImportItem>,
    terms: Vec<(String, Vec<String>)>,
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("read {name}: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("read {name}: {error}")),
    }
}

fn object(blob: &SettingsBlob) -> Result<Map<String, Value>, String> {
    match serde_json::to_value(blob) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err("read voice settings failed".to_string()),
    }
}

/// Whether going from `held` to `next` would delete history that is kept now.
fn shortens_history(next: &SettingsBlob, held: &SettingsBlob) -> bool {
    next.history_retention_or_default().cutoff_ms(u64::MAX)
        > held.history_retention_or_default().cutoff_ms(u64::MAX)
}

/// The offered settings in which `source` differs from `held`. A held value that is not the default
/// is a conflict, and so is a history retention that would delete history that is kept now.
fn setting_differences(
    source: &SettingsBlob,
    held: &SettingsBlob,
    default: &SettingsBlob,
    keys: &[&'static str],
    maps: &[&'static str],
) -> Result<Vec<ImportItem>, String> {
    let shortens = shortens_history(source, held);
    let source = object(source)?;
    let current = object(held)?;
    let default = object(default)?;
    let mut items = Vec::new();
    for key in keys.iter().copied() {
        let value = source.get(key).cloned().unwrap_or(Value::Null);
        let held = current.get(key).cloned().unwrap_or(Value::Null);
        if value.is_null() || value == held {
            continue;
        }
        let deletes_history = key == "history_retention" && shortens;
        let conflict = deletes_history || (!held.is_null() && default.get(key) != Some(&held));
        items.push(ImportItem {
            id: key.to_string(),
            key,
            entry: None,
            value,
            current: held,
            conflict,
            deletes_history,
        });
    }
    for key in maps.iter().copied() {
        let Some(entries) = source.get(key).and_then(Value::as_object) else {
            continue;
        };
        for (entry, value) in entries {
            let held = current
                .get(key)
                .and_then(|map| map.get(entry))
                .cloned()
                .unwrap_or(Value::Null);
            if *value == held {
                continue;
            }
            items.push(ImportItem {
                id: format!("{key}:{entry}"),
                key,
                entry: Some(entry.clone()),
                value: value.clone(),
                conflict: !held.is_null(),
                current: held,
                deletes_history: false,
            });
        }
    }
    Ok(items)
}

/// The keys chosen by `wanted` that still hold what the import wrote, with their earlier values.
/// One the user changed since goes to `kept`.
fn keys_to_put_back(
    journal: &Journal,
    current: &Map<String, Value>,
    wanted: impl Fn(&str) -> bool,
    kept: &mut Vec<String>,
) -> BTreeMap<String, Value> {
    let mut back = BTreeMap::new();
    for (key, before) in journal.before.iter().filter(|(key, _)| wanted(key)) {
        let now = current.get(key).unwrap_or(&Value::Null);
        if now == before {
            continue;
        }
        if journal.imported.get(key).is_some_and(|value| value != now) {
            kept.push(key.clone());
        } else {
            back.insert(key.clone(), before.clone());
        }
    }
    back
}

/// Add to `rest` each map whose imported entries go back to what they were. An entry the user
/// changed after the import stays as it is; the answer names those.
fn put_back_entries(
    rest: &mut BTreeMap<String, Value>,
    current: &Map<String, Value>,
    entries: &[JournalEntry],
) -> Vec<String> {
    let mut kept = Vec::new();
    for added in entries {
        let map = rest.entry(added.key.clone()).or_insert_with(|| {
            current
                .get(&added.key)
                .filter(|value| value.is_object())
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()))
        });
        let Some(map) = map.as_object_mut() else {
            continue;
        };
        if map.get(&added.entry) != Some(&added.imported) {
            if map.get(&added.entry).unwrap_or(&Value::Null) != &added.before {
                kept.push(format!("{}:{}", added.key, added.entry));
            }
            continue;
        }
        if added.before.is_null() {
            map.remove(&added.entry);
        } else {
            map.insert(added.entry.clone(), added.before.clone());
        }
    }
    kept
}

fn with_values(
    current: &Map<String, Value>,
    values: &BTreeMap<String, Value>,
) -> Result<SettingsBlob, String> {
    let mut all = current.clone();
    all.extend(values.clone());
    serde_json::from_value(Value::Object(all)).map_err(|error| format!("restore settings: {error}"))
}

/// Put back in `settings` what the record replaced, shortcuts aside, and answer with the keys
/// written. Without `may_shorten` a history retention that would delete history stays.
fn put_back(
    settings: &mut SettingsBlob,
    journal: &Journal,
    shortcut_prefix: &str,
    may_shorten: bool,
    kept: &mut Vec<String>,
) -> Result<BTreeMap<String, Value>, String> {
    let current = object(settings)?;
    let other = |key: &str| !key.starts_with(shortcut_prefix);
    let mut rest = keys_to_put_back(journal, &current, other, kept);
    kept.extend(put_back_entries(&mut rest, &current, &journal.entries));
    let mut restored = with_values(&current, &rest)?;
    if !may_shorten && shortens_history(&restored, settings) {
        rest.remove("history_retention");
        kept.push("history_retention".to_string());
        restored = with_values(&current, &rest)?;
    }
    *settings = restored;
    Ok(rest)
}

/// The import of one application, for a `static`. Its calls take turns.
pub struct SettingsImport {
    spec: ImportSpec,
    running: Mutex<()>,
}

impl SettingsImport {
    pub const fn new(spec: ImportSpec) -> Self {
        Self {
            spec,
            running: Mutex::new(()),
        }
    }

    fn turn(&self) -> MutexGuard<'_, ()> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What an import could change.
    pub fn preview(&self) -> Result<ImportPreview, String> {
        let _turn = self.turn();
        self.preview_now()
    }

    /// Import the picked settings and, when asked, the new terms. A failure undoes this run.
    pub fn apply(
        &self,
        selection: ImportSelection,
        commit: &CommitPatch<'_>,
    ) -> Result<ImportResult, String> {
        let _turn = self.turn();
        self.apply_now(selection, commit)
    }

    /// Undo every import since the last undo. What the user changed since stays, and so does a
    /// history retention that going back would shorten: nobody is asked here.
    pub fn rollback(&self, commit: &CommitPatch<'_>) -> Result<UndoResult, String> {
        let _turn = self.turn();
        let journal =
            read_json::<Journal>(&(self.spec.journal_path)())?.ok_or("there is nothing to undo")?;
        let kept = self.undo(&journal, commit, false)?;
        self.remove_journal()?;
        Ok(UndoResult { kept })
    }

    /// The stored settings, never the defaults that stand in for a file that was not opened:
    /// a map saved on top of those would replace the user's.
    fn settings(&self) -> Result<SettingsBlob, String> {
        (self.spec.store)()
            .snapshot_with_revision()
            .map(|(settings, _)| settings)
    }

    /// Fails when the vocabulary file could not be read at load, or cannot be written: the list
    /// is then not what the user has. Importing no terms changes nothing and saves the list.
    fn check_vocabulary(&self) -> Result<(), String> {
        self.spec.vocabulary.import_terms(Vec::new()).map(|_| ())
    }

    fn source(&self) -> Option<PathBuf> {
        (self.spec.source_dir)().filter(|dir| dir.is_dir())
    }

    fn save_journal(&self, journal: &Journal) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(journal)
            .map_err(|error| format!("write the undo record: {error}"))?;
        (self.spec.write_file)(&(self.spec.journal_path)(), &bytes)
            .map_err(|error| format!("write the undo record: {error}"))
    }

    fn remove_journal(&self) -> Result<(), String> {
        match std::fs::remove_file((self.spec.journal_path)()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("remove the undo record: {error}"))
            }
            _ => Ok(()),
        }
    }

    fn setting_items(&self, dir: &Path) -> Result<Vec<ImportItem>, String> {
        let Some(mut source) = read_json::<SettingsBlob>(&dir.join("settings.json"))? else {
            return Ok(Vec::new());
        };
        if source
            .schema_version
            .is_some_and(|version| version > CURRENT_SCHEMA_VERSION)
        {
            return Err(self.spec.text.source_too_new.to_string());
        }
        migrate(&mut source);
        setting_differences(
            &source,
            &self.settings()?,
            &(self.spec.defaults)(),
            self.spec.keys,
            self.spec.maps,
        )
    }

    fn new_terms(&self, dir: &Path) -> Result<Vec<(String, Vec<String>)>, String> {
        let Some(source) = read_json::<VocabularyStore>(&dir.join("vocabulary.json"))? else {
            return Ok(Vec::new());
        };
        self.check_vocabulary()?;
        let mut held: HashSet<String> = self
            .spec
            .vocabulary
            .list()
            .into_iter()
            .map(|entry| entry.term.to_lowercase())
            .collect();
        Ok(source
            .entries
            .into_iter()
            .filter(|entry| held.insert(entry.term.trim().to_lowercase()))
            .map(|entry| (entry.term.trim().to_string(), entry.sounds_like))
            .collect())
    }

    fn preview_now(&self) -> Result<ImportPreview, String> {
        let can_undo = (self.spec.journal_path)().is_file();
        let Some(dir) = self.source() else {
            return Ok(ImportPreview {
                can_undo,
                ..ImportPreview::default()
            });
        };
        let mut errors = Vec::new();
        let items = self.setting_items(&dir).unwrap_or_else(|error| {
            errors.push(error);
            Vec::new()
        });
        let terms = self.new_terms(&dir).unwrap_or_else(|error| {
            errors.push(error);
            Vec::new()
        });
        Ok(ImportPreview {
            found: true,
            can_undo,
            items,
            vocabulary: terms.into_iter().map(|(term, _)| term).collect(),
            errors,
        })
    }

    fn apply_now(
        &self,
        selection: ImportSelection,
        commit: &CommitPatch<'_>,
    ) -> Result<ImportResult, String> {
        let dir = self.source().ok_or(self.spec.text.source_missing)?;
        let mut result = ImportResult::default();
        let mut plan = Plan {
            items: if selection.items.is_empty() {
                Vec::new()
            } else {
                self.setting_items(&dir)?
            },
            terms: Vec::new(),
        };
        plan.items.retain(|item| selection.items.contains(&item.id));
        if selection.vocabulary {
            for (term, aliases) in self.new_terms(&dir)? {
                if limits::validate_term(&term, &self.spec.limits).is_ok()
                    && limits::validate_aliases(&aliases, &self.spec.limits).is_ok()
                {
                    plan.terms.push((term, aliases));
                } else {
                    result.rejected_terms.push(term);
                }
            }
        }

        let current = object(&self.settings()?)?;
        let settings = || plan.items.iter().filter(|item| item.entry.is_none());
        let mut done = Journal {
            before: settings()
                .map(|item| {
                    let held = current.get(item.key).cloned().unwrap_or(Value::Null);
                    (item.key.to_string(), held)
                })
                .collect(),
            imported: settings()
                .map(|item| (item.key.to_string(), item.value.clone()))
                .collect(),
            entries: plan
                .items
                .iter()
                .filter_map(|item| {
                    item.entry.as_ref().map(|entry| JournalEntry {
                        key: item.key.to_string(),
                        entry: entry.clone(),
                        before: item.current.clone(),
                        imported: item.value.clone(),
                    })
                })
                .collect(),
            // A term enters the record once it is added: the undo removes what the record names.
            terms: Vec::new(),
        };
        let planned: Vec<String> = plan.terms.iter().map(|(term, _)| term.clone()).collect();
        let previous = read_json::<Journal>(&(self.spec.journal_path)())?;
        let record = |run: &Journal| {
            let mut all = previous.clone().unwrap_or_default();
            all.absorb(run);
            all
        };
        self.save_journal(&record(&done))?;

        let written = self.write(plan, &mut result, &mut done, commit);
        if let Ok(stored) = self.settings().and_then(|settings| object(&settings)) {
            done.read_back(&stored);
        }
        if let Err(reason) = written.and_then(|()| self.save_journal(&record(&done))) {
            // A term whose save failed is still in the list in memory.
            let mut attempted = done.clone();
            attempted.terms = planned;
            if let Err(undo_reason) = self.undo(&attempted, commit, true) {
                // Best effort: the record saved before the write is still there.
                let _ = self.save_journal(&record(&done));
                return Err(format!(
                    "{reason}. Undoing the partial import also failed: {undo_reason}"
                ));
            }
            match &previous {
                Some(journal) => self.save_journal(journal)?,
                None => self.remove_journal()?,
            }
            return Err(reason);
        }
        Ok(result)
    }

    fn write(
        &self,
        plan: Plan,
        result: &mut ImportResult,
        done: &mut Journal,
        commit: &CommitPatch<'_>,
    ) -> Result<(), String> {
        let current = object(&self.settings()?)?;
        let mut patch = Map::new();
        let mut shortcuts = Vec::new();
        for item in plan.items {
            if item.key == "asr_backend" {
                if let Some(backend) = item.value.as_str() {
                    if !(self.spec.model_installed)(backend) {
                        done.forget(item.key);
                        result
                            .not_imported
                            .push(format!("{}: {}", item.key, self.spec.text.model_missing));
                        continue;
                    }
                }
            }
            if item.key.starts_with(self.spec.shortcut_prefix) {
                shortcuts.push(item);
            } else if let Some(entry) = item.entry {
                let map = patch.entry(item.key).or_insert_with(|| {
                    current
                        .get(item.key)
                        .filter(|value| value.is_object())
                        .cloned()
                        .unwrap_or_else(|| Value::Object(Map::new()))
                });
                if let Some(map) = map.as_object_mut() {
                    map.insert(entry, item.value);
                    result.settings += 1;
                }
            } else {
                patch.insert(item.key.to_string(), item.value);
                result.settings += 1;
            }
        }
        if !patch.is_empty() {
            commit(Value::Object(patch))?;
        }
        for item in shortcuts {
            let mut one = Map::new();
            one.insert(item.key.to_string(), item.value);
            match commit(Value::Object(one)) {
                Ok(()) => result.settings += 1,
                Err(reason) => {
                    done.forget(item.key);
                    result.not_imported.push(format!("{}: {reason}", item.key));
                }
            }
        }
        let vocabulary = self.spec.vocabulary;
        let mut plain = Vec::new();
        for (term, aliases) in plan.terms {
            if aliases.is_empty() {
                plain.push(term);
            } else {
                let added = add_vocabulary(vocabulary, &self.spec.limits, &term, Some(aliases))?;
                done.terms.push(added.term);
                result.terms += 1;
            }
        }
        if !plain.is_empty() {
            let added = import_vocabulary(vocabulary, &self.spec.limits, plain)?;
            result.terms += added.len();
            done.terms.extend(added.into_iter().map(|entry| entry.term));
        }
        Ok(())
    }

    /// Put the record's values back and remove its terms; the answer names what stayed.
    fn undo(
        &self,
        journal: &Journal,
        commit: &CommitPatch<'_>,
        may_shorten: bool,
    ) -> Result<Vec<String>, String> {
        let prefix = self.spec.shortcut_prefix;
        let mut kept = Vec::new();
        let current = object(&self.settings()?)?;
        // All shortcuts in one patch: one at a time, an earlier value may still be another's.
        let shortcut = |key: &str| key.starts_with(prefix);
        let shortcuts = keys_to_put_back(journal, &current, shortcut, &mut kept);
        if !shortcuts.is_empty() {
            commit(Value::Object(shortcuts.into_iter().collect()))?;
        }
        // Compared and restored in one transaction, so a change made meanwhile is seen.
        let rest = (self.spec.store)()
            .transact(|settings| put_back(settings, journal, prefix, may_shorten, &mut kept))?;
        if !rest.is_empty() {
            self.spec.surfaces.after_restore(&rest, "migration_undo");
        }
        self.remove_terms(&journal.terms)?;
        Ok(kept)
    }

    /// Remove the named terms. Fails when the vocabulary could not be read at load, where its
    /// list does not show them.
    fn remove_terms(&self, terms: &[String]) -> Result<(), String> {
        if terms.is_empty() {
            return Ok(());
        }
        let named: HashSet<String> = terms.iter().map(|term| term.to_lowercase()).collect();
        let mut failure = None;
        for entry in self.spec.vocabulary.list() {
            if named.contains(&entry.term.to_lowercase()) {
                if let Err(reason) = remove_vocabulary(self.spec.vocabulary, entry.id) {
                    failure.get_or_insert(reason);
                }
            }
        }
        match failure {
            Some(reason) => Err(reason),
            None => self.check_vocabulary(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_app_settings::{FileFormat, HandleConfig, Schema, StoreOptions};
    use rightkit_dictation_core::settings::apply_patch_to;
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

    fn save(store: &StoreHandle<SettingsBlob>, patch: Value) -> Result<(), String> {
        store.transact(|blob| apply_patch_to(blob, &patch))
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
        let commit = |patch: Value| save(store(), patch);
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
        let commit = |patch: Value| save(store(), patch);
        let held = || store().snapshot().history_retention;
        let theirs = json!({ "history_retention": "30_days" });
        std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
        commit(json!({ "history_retention": "7_days" })).unwrap();
        import
            .apply(pick(&["history_retention"], false), &commit)
            .unwrap();
        commit(json!({ "history_retention": "forever" })).unwrap();

        let undone = import.rollback(&commit).unwrap();
        assert_eq!(undone.kept, ["history_retention"]);
        assert_eq!(held(), Some(HistoryRetention::Forever));

        // An older record has no imported value. It still reads, and still shortens nothing.
        let older =
            json!({ "before": { "history_retention": "7_days" }, "entries": [], "terms": [] });
        std::fs::write(root.join("undo.json"), older.to_string()).unwrap();
        let undone = import.rollback(&commit).unwrap();
        assert_eq!(undone.kept, ["history_retention"]);
        assert_eq!(held(), Some(HistoryRetention::Forever));
    }

    #[test]
    fn an_unreadable_vocabulary_is_neither_imported_into_nor_forgotten_by_undo() {
        let (import, store, root) = import_in!("vocabulary", &[], &[]);
        let commit = |patch: Value| save(store(), patch);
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
        let (import, store, root) =
            import_in!("shortcuts", &["hotkey_cancel", "hotkey_open_hub"], &[]);
        // The application's commit refuses one chord for two actions.
        let commit = |patch: Value| {
            store().transact(|blob| {
                apply_patch_to(blob, &patch)?;
                match (&blob.hotkey_cancel, &blob.hotkey_open_hub) {
                    (Some(cancel), Some(hub)) if cancel == hub => Err("taken".to_string()),
                    _ => Ok(()),
                }
            })
        };
        let theirs = json!({ "hotkey_cancel": "Alt+Y", "hotkey_open_hub": "Alt+X" });
        std::fs::write(root.join("source/settings.json"), theirs.to_string()).unwrap();
        commit(json!({ "hotkey_cancel": "Alt+X" })).unwrap();
        let picked = pick(&["hotkey_cancel", "hotkey_open_hub"], false);
        import.apply(picked, &commit).unwrap();
        assert_eq!(store().snapshot().hotkey_open_hub.as_deref(), Some("Alt+X"));

        assert!(import.rollback(&commit).unwrap().kept.is_empty());
        let held = store().snapshot();
        assert_eq!(held.hotkey_cancel.as_deref(), Some("Alt+X"));
        assert_eq!(held.hotkey_open_hub, None);
    }

    #[test]
    fn a_second_import_keeps_the_first_values_to_go_back_to() {
        let run = |before: &str, imported: &str, term: &str| Journal {
            before: BTreeMap::from([("push_to_talk_key".to_string(), before.into())]),
            imported: BTreeMap::from([("push_to_talk_key".to_string(), imported.into())]),
            entries: vec![JournalEntry {
                key: "snippets".into(),
                entry: "sig".into(),
                before: Value::Null,
                imported: imported.into(),
            }],
            terms: vec![term.to_string()],
        };
        let mut saved = run("ralt", "one", "alpha");
        saved.absorb(&run("rctrl", "two", "beta"));
        assert_eq!(saved.before["push_to_talk_key"], Value::from("ralt"));
        assert_eq!(saved.imported["push_to_talk_key"], Value::from("two"));
        assert_eq!(saved.entries.len(), 1);
        assert_eq!(saved.entries[0].imported, Value::from("two"));
        assert_eq!(saved.terms, ["alpha", "beta"]);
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
}
