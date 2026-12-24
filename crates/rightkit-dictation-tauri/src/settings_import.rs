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
    entries: Vec<JournalEntry>,
    terms: Vec<String>,
}

impl Journal {
    /// Add a later run: the first `before` of a key stays, an entry takes the newer import.
    fn absorb(&mut self, run: &Journal) {
        for (key, value) in &run.before {
            self.before.entry(key.clone()).or_insert(value.clone());
        }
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

/// The offered settings in which `source` differs from `held`. A held value that is not the default
/// is a conflict, and so is a history retention that would delete history that is kept now.
fn setting_differences(
    source: &SettingsBlob,
    held: &SettingsBlob,
    default: &SettingsBlob,
    keys: &[&'static str],
    maps: &[&'static str],
) -> Result<Vec<ImportItem>, String> {
    let shortens_history = source.history_retention_or_default().cutoff_ms(u64::MAX)
        > held.history_retention_or_default().cutoff_ms(u64::MAX);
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
        let deletes_history = key == "history_retention" && shortens_history;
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

/// Add to `rest` each map whose imported entries go back to what they were. An entry the user
/// changed after the import stays as it is.
fn put_back_entries(
    rest: &mut BTreeMap<String, Value>,
    current: &Map<String, Value>,
    entries: &[JournalEntry],
) {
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
            continue;
        }
        if added.before.is_null() {
            map.remove(&added.entry);
        } else {
            map.insert(added.entry.clone(), added.before.clone());
        }
    }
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

    /// Undo every import since the last undo.
    pub fn rollback(&self, commit: &CommitPatch<'_>) -> Result<(), String> {
        let _turn = self.turn();
        let journal =
            read_json::<Journal>(&(self.spec.journal_path)())?.ok_or("there is nothing to undo")?;
        self.undo(&journal, commit)?;
        self.remove_journal()
    }

    fn settings(&self) -> SettingsBlob {
        (self.spec.store)().snapshot()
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
            &self.settings(),
            &(self.spec.defaults)(),
            self.spec.keys,
            self.spec.maps,
        )
    }

    fn new_terms(&self, dir: &Path) -> Result<Vec<(String, Vec<String>)>, String> {
        let Some(source) = read_json::<VocabularyStore>(&dir.join("vocabulary.json"))? else {
            return Ok(Vec::new());
        };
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

        let current = object(&self.settings())?;
        let run = Journal {
            before: plan
                .items
                .iter()
                .filter(|item| item.entry.is_none())
                .map(|item| {
                    let held = current.get(item.key).cloned().unwrap_or(Value::Null);
                    (item.key.to_string(), held)
                })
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
            terms: plan.terms.iter().map(|(term, _)| term.clone()).collect(),
        };
        let previous = read_json::<Journal>(&(self.spec.journal_path)())?;
        let mut saved = previous.clone().unwrap_or_default();
        saved.absorb(&run);
        self.save_journal(&saved)?;

        if let Err(reason) = self.write(plan, &mut result, commit) {
            self.undo(&run, commit).map_err(|undo_reason| {
                format!("{reason}. Undoing the partial import also failed: {undo_reason}")
            })?;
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
        commit: &CommitPatch<'_>,
    ) -> Result<(), String> {
        let current = object(&self.settings())?;
        let mut patch = Map::new();
        let mut shortcuts = Vec::new();
        for item in plan.items {
            if item.key == "asr_backend" {
                if let Some(backend) = item.value.as_str() {
                    if !(self.spec.model_installed)(backend) {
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
                Err(reason) => result.not_imported.push(format!("{}: {reason}", item.key)),
            }
        }
        let vocabulary = self.spec.vocabulary;
        let mut plain = Vec::new();
        for (term, aliases) in plan.terms {
            if aliases.is_empty() {
                plain.push(term);
            } else {
                add_vocabulary(vocabulary, &self.spec.limits, &term, Some(aliases))?;
                result.terms += 1;
            }
        }
        if !plain.is_empty() {
            result.terms += import_vocabulary(vocabulary, &self.spec.limits, plain)?.len();
        }
        Ok(())
    }

    fn undo(&self, journal: &Journal, commit: &CommitPatch<'_>) -> Result<(), String> {
        let mut rest = journal.before.clone();
        let current = object(&self.settings())?;
        for (key, value) in &journal.before {
            if !key.starts_with(self.spec.shortcut_prefix) {
                continue;
            }
            rest.remove(key);
            if current.get(key).unwrap_or(&Value::Null) != value {
                let mut one = Map::new();
                one.insert(key.clone(), value.clone());
                commit(Value::Object(one))?;
            }
        }
        put_back_entries(&mut rest, &current, &journal.entries);
        if !rest.is_empty() {
            (self.spec.store)().restore_keys(&rest)?;
            self.spec.surfaces.after_restore(&rest, "migration_undo");
        }
        let added: HashSet<String> = journal.terms.iter().map(|t| t.to_lowercase()).collect();
        for entry in self.spec.vocabulary.list() {
            if added.contains(&entry.term.to_lowercase()) {
                remove_vocabulary(self.spec.vocabulary, entry.id)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_transcript_library::history::HistoryRetention;

    #[test]
    fn a_second_import_keeps_the_first_values_to_go_back_to() {
        let run = |before: &str, imported: &str, term: &str| Journal {
            before: BTreeMap::from([("push_to_talk_key".to_string(), before.into())]),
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
        put_back_entries(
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
    }
}
