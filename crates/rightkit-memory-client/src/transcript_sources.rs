//! The transcript source manifest the engine's ledger reads: which folders on this computer hold
//! transcripts, written into the engine's state folder while the host keeps it switched on.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{json, Value};

pub const MANIFEST_SCHEMA: &str = "ledger.transcript-sources.v1";
pub const MANIFEST_FILE: &str = "ledger-transcript-sources.json";

/// Where this computer's transcripts are.
pub struct TranscriptFolders {
    pub codex_sessions: PathBuf,
    /// The `sessions` folder of every Claude profile; `projects` sits beside each.
    pub claude_sessions: Vec<PathBuf>,
    pub chatgpt_export: PathBuf,
    /// One folder per peer whose history is mirrored here.
    pub peer_mirrors: Option<PathBuf>,
}

/// What [`TranscriptSources::sync`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum ManifestChange {
    None,
    /// `left_out`: known sources beyond [`MAX_SOURCES`], not listed and not forgotten.
    Written {
        left_out: usize,
    },
    SwitchedOff,
    Failed(String),
}

fn manifest(folders: &TranscriptFolders) -> Value {
    let device = if cfg!(windows) { "windows" } else { "mac" };
    let mut sources = Vec::new();
    if let Some(root) = folders.codex_sessions.to_str() {
        sources.push(json!({
            "id": format!("codex-{device}"), "device": device, "provider": "codex",
            "root": root, "scope": format!("codex-{device}"),
        }));
    }
    for sessions in &folders.claude_sessions {
        let Some(projects) = sessions.parent().map(|config| config.join("projects")) else {
            continue;
        };
        if let Some(root) = projects.to_str().filter(|_| projects.is_dir()) {
            let id = format!(
                "claude-{device}-{}",
                &rightkit_fs::digest::sha256_bytes(root.as_bytes())[..12]
            );
            sources.push(json!({
                "id": id, "device": device, "provider": "claude",
                "root": root, "scope": id,
            }));
        }
    }
    let export = &folders.chatgpt_export;
    if let Some(root) = export.to_str().filter(|_| export.is_dir()) {
        sources.push(json!({
            "id": "chatgpt-export", "device": "account", "provider": "chatgpt",
            "root": root, "scope": "chatgpt",
        }));
    }
    if let Some((mirrors, entries)) = folders.peer_mirrors.as_ref().and_then(|mirrors| {
        std::fs::read_dir(mirrors)
            .ok()
            .map(|entries| (mirrors, entries))
    }) {
        let mut labels: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .collect();
        labels.sort();
        for label in labels {
            if let Some(root) = mirrors.join(&label).to_str() {
                sources.push(json!({
                    "id": format!("peer-{label}"), "device": label, "provider": "codex",
                    "root": root, "scope": format!("peer-{label}"),
                }));
            }
        }
    }
    json!({ "schema": MANIFEST_SCHEMA, "enabled": true, "sources": sources })
}

/// The most sources one manifest may name; the engine refuses a longer one.
pub const MAX_SOURCES: usize = 64;

/// What this computer knows beside the manifest: every source it ever listed, and the revoked ones
/// the engine has not finished deleting.
const KNOWN_FILE: &str = "ledger-transcript-known.json";
/// `lastSeenMs` is only rewritten when it is older than this.
const SEEN_EVERY_MS: u64 = 60 * 60 * 1000;
/// How often the engine is asked whether it has finished a revocation.
const ASK_EVERY_MS: u64 = 2 * 60 * 1000;
const PEER_PREFIX: &str = "peer-";

/// What the host says at one [`TranscriptSources::sync`].
#[derive(Clone, Copy)]
pub struct SyncInput<'a> {
    /// The host keeps the transcript lane switched on.
    pub on: bool,
    pub now_ms: u64,
    /// How the peer with a mirror label stands, `None` when the registry could not be read; then no
    /// peer that is not already known is listed.
    pub pairing: Option<&'a dyn Fn(&str) -> Pairing>,
}

/// How a peer's mirror label stands in the device registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pairing {
    /// Paired, or in no record: a mirror that is only absent is not revoked.
    Kept,
    /// Its pairing was revoked, and no paired device goes by this label.
    Ended,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Known {
    /// In the order they were first listed.
    sources: Vec<Value>,
    revoked: Vec<String>,
    /// Revoked ids whose mirror folder a sync has seen absent; only these may be forgotten.
    absent: Vec<String>,
}

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn id_of(source: &Value) -> &str {
    source["id"].as_str().unwrap_or_default()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect()
}

/// The ids in a stored list; anything but a list of strings is an error.
fn ids(value: &Value) -> io::Result<Vec<String>> {
    value
        .as_array()
        .and_then(|list| {
            list.iter()
                .map(|id| id.as_str().map(str::to_string))
                .collect()
        })
        .ok_or_else(|| invalid("not a list of ids"))
}

fn sources_in(value: &Value) -> io::Result<Vec<Value>> {
    value
        .as_array()
        .cloned()
        .ok_or_else(|| invalid("no list of sources"))
}

/// Whether there is certainly nothing at `path`; a path that cannot be asked about counts as there.
fn is_absent(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// The object in `path`, `None` when there is no such file. A damaged file is an error.
fn read_object(path: &Path) -> io::Result<Option<Value>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .filter(Value::is_object)
            .map(Some)
            .ok_or_else(|| invalid("not a JSON object")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Known {
    /// The record, and whether it still has to be written: where there is none yet, it is taken
    /// from the manifest's sources and revoked ids.
    fn load(state: &Path) -> io::Result<(Known, bool)> {
        let (mut known, seeded) = if let Some(file) = read_object(&state.join(KNOWN_FILE))? {
            let known = Known {
                sources: sources_in(&file["sources"])?,
                revoked: ids(&file["revoked"])?,
                absent: file.get("absent").map(ids).transpose()?.unwrap_or_default(),
            };
            (known, false)
        } else if let Some(manifest) = read_object(&state.join(MANIFEST_FILE))? {
            let known = Known {
                sources: sources_in(&manifest["sources"])?,
                revoked: manifest
                    .get("revoked")
                    .map(ids)
                    .transpose()?
                    .unwrap_or_default(),
                absent: Vec::new(),
            };
            (known, true)
        } else {
            (Known::default(), false)
        };
        let revoked = &known.revoked;
        known
            .sources
            .retain(|source| !revoked.iter().any(|id| id == id_of(source)));
        Ok((known, seeded))
    }

    fn save(&self, state: &Path) -> io::Result<()> {
        std::fs::create_dir_all(state)?;
        let body = json!({
            "sources": self.sources, "revoked": self.revoked, "absent": self.absent,
        });
        rightkit_fs::atomic_write(&state.join(KNOWN_FILE), &serde_json::to_vec_pretty(&body)?)
            .map_err(io::Error::other)
    }

    fn revoke(&mut self, id: &str) {
        self.sources.retain(|source| id_of(source) != id);
        self.absent.retain(|known| known != id);
        if !self.revoked.iter().any(|known| known == id) {
            self.revoked.push(id.to_string());
        }
    }

    /// Notes the revoked peers whose mirror is not in `mirrors`, which has to be there itself.
    fn mark_absent(&mut self, mirrors: &Path) {
        if !mirrors.is_dir() {
            return;
        }
        for id in &self.revoked {
            let gone = id
                .strip_prefix(PEER_PREFIX)
                .is_some_and(|label| is_absent(&mirrors.join(label)));
            if gone && !self.absent.contains(id) {
                self.absent.push(id.clone());
            }
        }
    }

    /// Whether the engine's answer about `id` could let it be forgotten.
    fn forgettable(&self, id: &str, told: &[String]) -> bool {
        told.iter().any(|known| known == id) && self.absent.iter().any(|known| known == id)
    }

    /// Forgets the revoked ids the engine has nothing of any more.
    fn forget(&mut self, told: &[String], pending: &[String]) {
        let done: Vec<String> = self
            .revoked
            .iter()
            .filter(|id| self.forgettable(id, told) && !pending.contains(id))
            .cloned()
            .collect();
        self.revoked.retain(|id| !done.contains(id));
        self.absent.retain(|id| !done.contains(id));
    }

    /// Takes over what is on disk now. A revoked source is not taken, nor is a new peer unless
    /// `new_peers`.
    fn see(&mut self, present: &[Value], now_ms: u64, new_peers: bool) {
        for source in present {
            let id = id_of(source);
            if self.revoked.iter().any(|revoked| revoked == id) {
                continue;
            }
            let mut fresh = source.clone();
            fresh["lastSeenMs"] = json!(now_ms);
            match self.sources.iter_mut().find(|known| id_of(known) == id) {
                Some(known) => {
                    let seen = known["lastSeenMs"].as_u64().unwrap_or(0);
                    let mut same = known.clone();
                    same["lastSeenMs"] = json!(now_ms);
                    if same != fresh || now_ms.saturating_sub(seen) >= SEEN_EVERY_MS {
                        *known = fresh;
                    }
                }
                None if new_peers || !id.starts_with(PEER_PREFIX) => {
                    self.sources.push(fresh);
                }
                None => {}
            }
        }
    }

    /// At most [`MAX_SOURCES`] of the known sources: those on disk in the order they were first
    /// listed, then the missing ones, last seen first. Says how many were left out.
    fn listed(&self, present: &[Value]) -> (Vec<Value>, usize) {
        let (mut listed, mut missing): (Vec<&Value>, Vec<&Value>) = self
            .sources
            .iter()
            .partition(|source| present.iter().any(|here| id_of(here) == id_of(source)));
        missing.sort_by_key(|source| std::cmp::Reverse(source["lastSeenMs"].as_u64().unwrap_or(0)));
        listed.extend(missing);
        let left_out = listed.len().saturating_sub(MAX_SOURCES);
        let listed = listed
            .into_iter()
            .take(MAX_SOURCES)
            .map(|source| {
                let mut source = source.clone();
                if let Some(fields) = source.as_object_mut() {
                    fields.remove("lastSeenMs");
                }
                source
            })
            .collect();
        (listed, left_out)
    }
}

/// The manifest and the record of known and revoked sources in the engine's state folder.
///
/// A source whose folder is only missing stays listed, so its history stays searchable. A source
/// goes to the manifest's `revoked` list when its device refuses or its pairing ended, and stays
/// there until the engine says that nothing of it is stored any more and a sync has seen its mirror
/// folder gone. A record, registry or folder that cannot be read never adds a source.
pub struct TranscriptSources {
    /// Held for every read, change and write of the two files; the value is when the engine was
    /// last asked about revocations.
    asked_ms: Mutex<Option<u64>>,
}

impl TranscriptSources {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            asked_ms: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<u64>> {
        self.asked_ms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records that the mirror `label` under `mirrors` may no longer be kept: every one whose
    /// folder is there, and every one the engine was told of. `true` when this call changed the
    /// record. On an error nothing is recorded and the mirror must stay, so that it is tried again.
    pub fn revoke_peer(&self, state: &Path, mirrors: &Path, label: &str) -> io::Result<bool> {
        let _held = self.lock();
        let id = format!("{PEER_PREFIX}{label}");
        let (mut known, seeded) = Known::load(state)?;
        let listed = |source: &Value| id_of(source) == id;
        let there = !is_absent(&mirrors.join(label));
        if !there && !known.revoked.contains(&id) && !known.sources.iter().any(listed) {
            let manifest = read_object(&state.join(MANIFEST_FILE))?.unwrap_or_default();
            if !manifest["sources"]
                .as_array()
                .is_some_and(|sources| sources.iter().any(listed))
            {
                return Ok(false);
            }
        }
        let before = known.clone();
        // A folder that is there again has to be seen gone again.
        if there || !known.revoked.contains(&id) {
            known.revoke(&id);
        }
        let changed = known != before;
        if changed || seeded {
            known.save(state)?;
        }
        Ok(changed)
    }

    /// Brings the manifest under `state` up to date.
    ///
    /// `folders` is asked only while on. `pending` asks the engine which revoked source ids still
    /// have rows, `None` when it cannot say; it is asked only about ids an earlier manifest already
    /// named and whose mirror was seen gone. `gone` hears how creating the folder went.
    pub fn sync(
        &self,
        state: &Path,
        input: SyncInput<'_>,
        folders: impl FnOnce() -> TranscriptFolders,
        pending: impl FnOnce() -> Option<Vec<String>>,
        gone: impl FnOnce(io::Result<()>),
    ) -> ManifestChange {
        let SyncInput {
            on,
            now_ms,
            pairing,
        } = input;
        let mut asked_ms = self.lock();
        let path = state.join(MANIFEST_FILE);
        let current = read_object(&path);
        let told = match &current {
            Ok(Some(manifest)) => strings(&manifest["revoked"]),
            Ok(None) | Err(_) => Vec::new(),
        };
        let (mut known, seeded) = match Known::load(state) {
            Ok(loaded) => loaded,
            Err(error) if on || current.is_err() => {
                return ManifestChange::Failed(format!("known sources: {error}"))
            }
            // Switched off must take effect, whatever became of the record.
            Err(_) => return write(&path, &current, false, &[], &told, 0),
        };
        let before = known.clone();
        // A revocation the manifest names holds, also where saving it to the record failed.
        for id in &told {
            if !known.revoked.contains(id) {
                known.revoke(id);
            }
        }

        let folders = on.then(folders);
        // Looked at before the folders are listed, so that a mirror seen gone is not listed too.
        if let Some(mirrors) = folders.as_ref().and_then(|f| f.peer_mirrors.as_deref()) {
            known.mark_absent(mirrors);
        }
        let due = asked_ms.is_none_or(|at| now_ms.saturating_sub(at) >= ASK_EVERY_MS);
        if due && known.revoked.iter().any(|id| known.forgettable(id, &told)) {
            *asked_ms = Some(now_ms);
            if let Some(pending) = pending() {
                known.forget(&told, &pending);
            }
        }

        let present = folders
            .as_ref()
            .and_then(|folders| manifest(folders)["sources"].as_array().cloned())
            .unwrap_or_default();
        known.see(&present, now_ms, pairing.is_some());
        if let Some(pairing) = pairing {
            let ended: Vec<String> = known
                .sources
                .iter()
                .map(id_of)
                .filter(|id| {
                    id.strip_prefix(PEER_PREFIX)
                        .is_some_and(|label| pairing(label) == Pairing::Ended)
                })
                .map(str::to_string)
                .collect();
            for id in &ended {
                known.revoke(id);
            }
        }
        if known != before || seeded {
            if let Err(error) = known.save(state) {
                // The record comes first: a revocation the manifest names and the record does not
                // would be forgotten.
                if on {
                    return ManifestChange::Failed(format!("known sources: {error}"));
                }
            }
        }
        if !on {
            return write(&path, &current, false, &[], &known.revoked, 0);
        }
        gone(std::fs::create_dir_all(state));
        let (sources, left_out) = known.listed(&present);
        write(&path, &current, true, &sources, &known.revoked, left_out)
    }
}

impl Default for TranscriptSources {
    fn default() -> Self {
        Self::new()
    }
}

fn write(
    path: &Path,
    current: &io::Result<Option<Value>>,
    on: bool,
    sources: &[Value],
    revoked: &[String],
    left_out: usize,
) -> ManifestChange {
    let mut body = json!({ "schema": MANIFEST_SCHEMA, "enabled": on, "sources": sources });
    if !revoked.is_empty() {
        body["revoked"] = json!(revoked);
    }
    match current {
        // No manifest already means off.
        Ok(None) if !on && revoked.is_empty() => return ManifestChange::None,
        Ok(Some(current)) if *current == body => return ManifestChange::None,
        _ => {}
    }
    let written = serde_json::to_vec_pretty(&body)
        .map_err(|error| error.to_string())
        .and_then(|bytes| rightkit_fs::atomic_write(path, &bytes).map_err(|e| e.to_string()));
    match written {
        Ok(()) if on => ManifestChange::Written { left_out },
        Ok(()) => ManifestChange::SwitchedOff,
        Err(error) => ManifestChange::Failed(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = SEEN_EVERY_MS;

    struct Lane {
        dir: tempfile::TempDir,
        sources: TranscriptSources,
    }

    impl Lane {
        fn new(peers: &[&str]) -> Lane {
            let lane = Lane {
                dir: tempfile::tempdir().unwrap(),
                sources: TranscriptSources::new(),
            };
            for label in peers {
                std::fs::create_dir_all(lane.mirror(label)).unwrap();
            }
            lane
        }

        fn state(&self) -> &Path {
            self.dir.path()
        }

        fn mirror(&self, label: &str) -> PathBuf {
            self.state().join("peers").join(label)
        }

        fn sync(
            &self,
            on: bool,
            now_ms: u64,
            pairing: Option<&dyn Fn(&str) -> Pairing>,
            pending: Option<Vec<String>>,
        ) -> ManifestChange {
            let folders = || TranscriptFolders {
                codex_sessions: self.state().join("codex"),
                claude_sessions: Vec::new(),
                chatgpt_export: self.state().join("no-export"),
                peer_mirrors: Some(self.state().join("peers")),
            };
            let kept = |_: &str| Pairing::Kept;
            let input = SyncInput {
                on,
                now_ms,
                pairing: pairing.or(Some(&kept)),
            };
            self.sources
                .sync(self.state(), input, folders, || pending, |_| {})
        }

        fn refuse(&self, label: &str) -> io::Result<bool> {
            let mirrors = self.state().join("peers");
            self.sources.revoke_peer(self.state(), &mirrors, label)
        }

        fn manifest(&self) -> Value {
            read_object(&self.state().join(MANIFEST_FILE))
                .unwrap()
                .unwrap()
        }

        fn peers(&self) -> Vec<String> {
            self.manifest()["sources"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|source| id_of(source).strip_prefix(PEER_PREFIX).map(str::to_string))
                .collect()
        }

        fn revoked(&self) -> Vec<String> {
            strings(&self.manifest()["revoked"])
        }
    }

    #[test]
    fn a_missing_folder_stays_listed() {
        let lane = Lane::new(&["dell-aa"]);
        lane.sync(true, 1, None, None);
        std::fs::remove_dir(lane.mirror("dell-aa")).unwrap();
        lane.sync(true, 2, Some(&|_| Pairing::Kept), None);
        assert_eq!(lane.peers(), ["dell-aa"]);
        assert!(lane.revoked().is_empty());
    }

    #[test]
    fn an_ended_pairing_is_revoked_until_the_engine_has_nothing_left() {
        let lane = Lane::new(&["dell-aa", "mini-bb"]);
        let ended = |label: &str| match label {
            "dell-aa" => Pairing::Ended,
            _ => Pairing::Kept,
        };
        lane.sync(true, 1, None, None);
        std::fs::remove_dir(lane.mirror("dell-aa")).unwrap();
        lane.sync(true, 2, Some(&ended), Some(vec![]));
        assert_eq!(lane.peers(), ["mini-bb"]);
        assert_eq!(
            lane.revoked(),
            ["peer-dell-aa"],
            "not asked before it was told"
        );

        lane.sync(true, 3, Some(&ended), None);
        assert_eq!(
            lane.revoked(),
            ["peer-dell-aa"],
            "no answer forgets nothing"
        );
        let later = 3 + ASK_EVERY_MS;
        lane.sync(true, later, Some(&ended), Some(vec!["peer-dell-aa".into()]));
        assert_eq!(lane.revoked(), ["peer-dell-aa"]);
        lane.sync(true, later + ASK_EVERY_MS, Some(&ended), Some(vec![]));
        assert!(lane.revoked().is_empty());
        assert_eq!(lane.peers(), ["mini-bb"]);
    }

    #[test]
    fn a_refusal_is_recorded_only_for_a_source_the_engine_knows() {
        let lane = Lane::new(&["dell-aa"]);
        lane.refuse("never-cc").unwrap();
        lane.sync(true, 1, None, None);
        lane.refuse("dell-aa").unwrap();
        lane.sync(true, 2, None, None);
        assert_eq!(lane.revoked(), ["peer-dell-aa"]);
        assert!(lane.peers().is_empty(), "its folder is still there");
    }

    #[test]
    fn switched_off_keeps_the_revocations_and_the_known_sources() {
        let lane = Lane::new(&["dell-aa", "mini-bb"]);
        assert!(matches!(
            lane.sync(false, 1, None, None),
            ManifestChange::None
        ));
        lane.sync(true, 1, None, None);
        lane.refuse("dell-aa").unwrap();
        assert!(matches!(
            lane.sync(false, 2, None, None),
            ManifestChange::SwitchedOff
        ));
        assert_eq!(lane.manifest()["enabled"], false);
        assert!(lane.peers().is_empty());
        assert_eq!(lane.revoked(), ["peer-dell-aa"]);
        std::fs::remove_dir(lane.mirror("mini-bb")).unwrap();
        lane.sync(true, 3, None, None);
        assert_eq!(lane.peers(), ["mini-bb"]);
    }

    #[test]
    fn a_damaged_record_changes_nothing_while_on_and_cannot_keep_the_lane_on() {
        let lane = Lane::new(&["dell-aa"]);
        lane.sync(true, 1, None, None);
        std::fs::write(lane.state().join(KNOWN_FILE), "{").unwrap();
        assert!(lane.refuse("dell-aa").is_err());
        let before = lane.manifest();
        assert!(matches!(
            lane.sync(true, 2, None, None),
            ManifestChange::Failed(_)
        ));
        assert_eq!(lane.manifest(), before);
        lane.sync(false, 3, None, None);
        assert_eq!(lane.manifest()["enabled"], false);
    }

    #[test]
    fn over_the_limit_the_longest_missing_source_is_left_out_and_still_known() {
        let labels: Vec<String> = (0..MAX_SOURCES).map(|n| format!("peer{n:02}-aa")).collect();
        let lane = Lane::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        std::fs::remove_dir(lane.mirror(&labels[1])).unwrap();
        lane.sync(true, 1, None, None);
        std::fs::remove_dir(lane.mirror(&labels[0])).unwrap();
        std::fs::create_dir_all(lane.mirror(&labels[1])).unwrap();
        lane.sync(true, 1 + HOUR, None, None);
        assert_eq!(
            lane.manifest()["sources"].as_array().unwrap().len(),
            MAX_SOURCES
        );
        assert!(!lane.peers().contains(&labels[0]));
        lane.refuse(&labels[0]).unwrap();
        lane.sync(true, 2 + HOUR, None, None);
        assert_eq!(lane.revoked(), [format!("peer-{}", labels[0])]);
    }
}
