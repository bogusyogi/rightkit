//! Taking over the settings and vocabulary of a sibling dictation app that stores them in the same
//! shapes: what differs, what the user picked, and one undo record for everything imported.
//!
//! The application names the folder, the keys it offers and its own wording in [`ImportSpec`], and
//! passes its settings patch command body as [`CommitPatch`]. Every method blocks.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rightkit_app_settings::{StoreHandle, REVISION_CONFLICT_PREFIX};
use rightkit_dictation_core::settings::{
    apply_patch_to, migrate, SettingsBlob, CURRENT_SCHEMA_VERSION,
};
use rightkit_text_polish::vocabulary::{VocabularyEntry, VocabularyStore};
use rightkit_text_polish::vocabulary_limits as limits;
use rightkit_text_polish::vocabulary_store::PersistedVocabulary;
use rightkit_transcript_library::file_store::AtomicWrite;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::settings_effects::DictationSurfaces;
use crate::vocabulary_commands::{add_vocabulary, import_vocabulary, remove_vocabulary};

/// The settings a dictation app takes over from a sibling, in the order shown ([`ImportSpec::keys`]).
pub const STANDARD_IMPORT_KEYS: &[&str] = &[
    "dictation_language",
    "asr_backend",
    "delivery_method",
    "push_to_talk",
    "push_to_talk_key",
    "middle_mouse_recording",
    "history_retention",
    "hotkey_toggle",
    "hotkey_cancel",
    "hotkey_open_hub",
    "input_device",
    "sound_effects_on",
    "sound_effects_volume",
    "media_ducking_on",
    "audio_conditioning",
    "asr_compute_profile",
    "transcript_cleanup",
    "screenshot_destination",
    "streaming_insertion",
];

/// The settings taken over entry by entry ([`ImportSpec::maps`]).
pub const STANDARD_IMPORT_MAPS: &[&str] = &["snippets", "replacements"];

/// The prefix of a shortcut's key ([`ImportSpec::shortcut_prefix`]).
pub const STANDARD_SHORTCUT_PREFIX: &str = "hotkey_";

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
    /// A key with this prefix is a shortcut: shortcuts are saved together, or each alone when
    /// that is refused, and a refused one is reported instead of failing the import or the undo.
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

/// Saves one settings patch with its effects, as the application's settings command does. With a
/// revision it saves only over the settings of that revision, and passes on the store's refusal.
pub type CommitPatch<'a> = dyn Fn(Value, Option<u64>) -> Result<(), String> + 'a;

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
    /// What the undo left as it is: settings and terms changed since the import, shortcuts that
    /// were refused, and a history retention that going back would shorten. Settings are named as
    /// the preview's item ids are, terms as `vocabulary:<term>`.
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
    terms: Vec<JournalTerm>,
}

/// A term the import added, or is about to add.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
enum JournalTerm {
    /// An older record names the term only.
    Named(String),
    Entry {
        /// None until the term is added.
        id: Option<u64>,
        term: String,
        sounds_like: Vec<String>,
    },
}

impl JournalTerm {
    fn added(entry: VocabularyEntry) -> Self {
        Self::Entry {
            id: Some(entry.id),
            term: entry.term,
            sounds_like: entry.sounds_like,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Named(term) | Self::Entry { term, .. } => term,
        }
    }

    /// Whether `held` is still what the import added. An older record cannot tell imported
    /// aliases from the user's, so an entry with any is not taken for its own.
    fn is(&self, held: &VocabularyEntry) -> bool {
        match self {
            Self::Named(term) => held.term == *term && held.sounds_like.is_empty(),
            Self::Entry {
                id,
                term,
                sounds_like,
            } => {
                id.is_none_or(|id| id == held.id)
                    && held.term == *term
                    && held.sounds_like == *sounds_like
            }
        }
    }
}

impl Journal {
    /// Add a later run. The first `before` of a setting stays, unless the user changed the
    /// setting since it was imported: then this run's `before` is the one to go back to.
    fn absorb(&mut self, run: &Journal) {
        for (key, value) in &run.before {
            let changed = self.imported.get(key).is_some_and(|held| held != value);
            if changed || !self.before.contains_key(key) {
                self.before.insert(key.clone(), value.clone());
            }
        }
        self.imported.extend(run.imported.clone());
        for added in &run.entries {
            match self
                .entries
                .iter_mut()
                .find(|held| held.key == added.key && held.entry == added.entry)
            {
                Some(held) => {
                    if added.before != held.imported {
                        held.before = added.before.clone();
                    }
                    held.imported = added.imported.clone();
                }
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

    /// Take the imported values of the keys in `patch` from `saved`, the settings as the patch
    /// stores them, which may normalize what was sent.
    fn take_stored(&mut self, saved: &Map<String, Value>, patch: &Value) {
        for (key, value) in &mut self.imported {
            if patch.get(key).is_some() {
                *value = saved.get(key).cloned().unwrap_or(Value::Null);
            }
        }
        for added in &mut self.entries {
            if patch.get(&added.key).is_some() {
                let held = saved.get(&added.key).and_then(|map| map.get(&added.entry));
                added.imported = held.cloned().unwrap_or(Value::Null);
            }
        }
    }
}

struct Plan {
    items: Vec<ImportItem>,
    terms: Vec<(String, Vec<String>)>,
    /// `terms` as the vocabulary will hold them.
    planned: Vec<JournalTerm>,
}

/// Save shortcuts in one patch, so that two can trade chords. When that is refused, save each
/// alone, again while one more goes through. Answers with the refused keys and why.
fn commit_shortcuts(
    mut left: Map<String, Value>,
    commit: &CommitPatch<'_>,
) -> Vec<(String, String)> {
    if left.is_empty() || commit(Value::Object(left.clone()), None).is_ok() {
        return Vec::new();
    }
    loop {
        let tried = left.len();
        let mut refused = Vec::new();
        for (key, value) in std::mem::take(&mut left) {
            let one = Map::from_iter([(key.clone(), value.clone())]);
            if let Err(reason) = commit(Value::Object(one), None) {
                refused.push((key.clone(), reason));
                left.insert(key, value);
            }
        }
        if left.is_empty() || left.len() == tried {
            return refused;
        }
    }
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
        self.spec.vocabulary.check_loaded()?;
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
            planned: Vec::new(),
        };
        plan.items.retain(|item| selection.items.contains(&item.id));
        if selection.vocabulary {
            // A store of its own, to learn the form each term and its aliases are held in.
            let mut form = VocabularyStore::default();
            for (term, aliases) in self.new_terms(&dir)? {
                if limits::validate_term(&term, &self.spec.limits).is_ok() {
                    if let Ok(trimmed) = limits::validate_aliases(&aliases, &self.spec.limits) {
                        if let Ok(entry) = form.add_with_aliases(&term, trimmed, 0) {
                            plan.planned.push(JournalTerm::Entry {
                                id: None,
                                term: entry.term,
                                sounds_like: entry.sounds_like,
                            });
                        }
                        plan.terms.push((term, aliases));
                        continue;
                    }
                }
                result.rejected_terms.push(term);
            }
            if !plan.terms.is_empty() {
                self.check_vocabulary()?;
            }
        }

        // One read for what the undo goes back to and for the revision the save must still find.
        let (held, revision) = (self.spec.store)().snapshot_with_revision()?;
        let current = object(&held)?;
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
                        before: current
                            .get(item.key)
                            .and_then(|map| map.get(entry))
                            .cloned()
                            .unwrap_or(Value::Null),
                        imported: item.value.clone(),
                    })
                })
                .collect(),
            terms: Vec::new(),
        };
        let previous = read_json::<Journal>(&(self.spec.journal_path)())?;
        let record = |run: &Journal| {
            let mut all = previous.clone().unwrap_or_default();
            all.absorb(run);
            all
        };
        // Saved with the planned terms first, so that an undo after a crash still finds them.
        let mut intended = done.clone();
        intended.terms = plan.planned.clone();
        self.save_journal(&record(&intended))?;

        let mut tried = Vec::new();
        let base = (held, revision);
        let written = self.write(plan, base, &mut result, &mut done, &mut tried, commit);
        if let Err(reason) = written.and_then(|()| self.save_journal(&record(&done))) {
            // A term whose save failed is still in the list in memory.
            let mut attempted = done.clone();
            attempted.terms.extend(tried);
            let not_undone = match self.undo(&attempted, commit, true) {
                Ok(kept) if kept.is_empty() => None,
                Ok(kept) => Some(format!("Not undone: {}", kept.join(", "))),
                Err(error) => Some(format!("Undoing the partial import also failed: {error}")),
            };
            if let Some(not_undone) = not_undone {
                // Best effort: the record saved before the write is still there.
                let _ = self.save_journal(&record(&done));
                return Err(format!("{reason}. {not_undone}"));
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
        (held, revision): (SettingsBlob, u64),
        result: &mut ImportResult,
        done: &mut Journal,
        tried: &mut Vec<JournalTerm>,
        commit: &CommitPatch<'_>,
    ) -> Result<(), String> {
        let current = object(&held)?;
        let mut patch = Map::new();
        let mut shortcuts = Map::new();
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
                shortcuts.insert(item.key.to_string(), item.value);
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
            let patch = Value::Object(patch);
            let mut saved = held;
            if apply_patch_to(&mut saved, &patch).is_ok() {
                done.take_stored(&object(&saved)?, &patch);
            }
            if let Err(reason) = commit(patch, Some(revision)) {
                // The settings changed since they were read: nothing was saved, and what they
                // hold now is the user's.
                if reason.starts_with(REVISION_CONFLICT_PREFIX) {
                    *done = Journal::default();
                }
                return Err(reason);
            }
        }
        let count = shortcuts.len();
        let refused = commit_shortcuts(shortcuts, commit);
        result.settings += count - refused.len();
        for (key, reason) in refused {
            done.forget(&key);
            result.not_imported.push(format!("{key}: {reason}"));
        }
        *tried = plan.planned;
        let vocabulary = self.spec.vocabulary;
        let mut plain = Vec::new();
        for (term, aliases) in plan.terms {
            if aliases.is_empty() {
                plain.push(term);
            } else {
                let added = add_vocabulary(vocabulary, &self.spec.limits, &term, Some(aliases))?;
                done.terms.push(JournalTerm::added(added));
                result.terms += 1;
            }
        }
        if !plain.is_empty() {
            let added = import_vocabulary(vocabulary, &self.spec.limits, plain)?;
            result.terms += added.len();
            done.terms.extend(added.into_iter().map(JournalTerm::added));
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
        // A refused shortcut stays as it is; the settings and terms still go back.
        let shortcut = |key: &str| key.starts_with(prefix);
        let shortcuts = keys_to_put_back(journal, &current, shortcut, &mut kept);
        let refused = commit_shortcuts(shortcuts.into_iter().collect(), commit);
        kept.extend(refused.into_iter().map(|(key, _)| key));
        // Compared and restored in one transaction, so a change made meanwhile is seen.
        let rest = (self.spec.store)()
            .transact(|settings| put_back(settings, journal, prefix, may_shorten, &mut kept))?;
        if !rest.is_empty() {
            self.spec.surfaces.after_restore(&rest, "migration_undo");
        }
        kept.extend(self.remove_terms(&journal.terms)?);
        Ok(kept)
    }

    /// Remove the terms that are still what the import added, and answer with those that share a
    /// name with one but are not. Fails when the vocabulary could not be read at load, where its
    /// list does not show them.
    fn remove_terms(&self, terms: &[JournalTerm]) -> Result<Vec<String>, String> {
        let mut kept = Vec::new();
        if terms.is_empty() {
            return Ok(kept);
        }
        let mut failure = None;
        for held in self.spec.vocabulary.list() {
            let name = held.term.to_lowercase();
            let mut named = terms
                .iter()
                .filter(|term| term.name().to_lowercase() == name)
                .peekable();
            if named.peek().is_none() {
                continue;
            }
            if !named.any(|term| term.is(&held)) {
                kept.push(format!("vocabulary:{}", held.term));
            } else if let Err(reason) = remove_vocabulary(self.spec.vocabulary, held.id) {
                failure.get_or_insert(reason);
            }
        }
        match failure {
            Some(reason) => Err(reason),
            None => self.check_vocabulary().map(|()| kept),
        }
    }
}

#[cfg(test)]
mod tests {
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
        let older =
            json!({ "before": { "history_retention": "7_days" }, "entries": [], "terms": [] });
        std::fs::write(root.join("undo.json"), older.to_string()).unwrap();
        let undone = import.rollback(&commit).unwrap();
        assert_eq!(undone.kept, ["history_retention"]);
        assert_eq!(held(), Some(HistoryRetention::Forever));
    }

    #[test]
    fn the_standard_lists_offer_the_shared_settings_and_nothing_else() {
        let (import, _store, root) =
            import_in!("standard", STANDARD_IMPORT_KEYS, STANDARD_IMPORT_MAPS);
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
        let (import, store, root) =
            import_in!("shortcuts", &["hotkey_cancel", "hotkey_open_hub"], &[]);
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
}
