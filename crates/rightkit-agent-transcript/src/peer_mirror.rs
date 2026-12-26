//! A local mirror of other devices' chat history, one folder per device, written as Codex rollout
//! files so the ordinary Codex adapter reads them. The host supplies the pull and its deletion
//! rules; a device whose pairing ended, or that refuses, has its mirror removed. A device that is
//! only absent from the lists keeps it: a registry that could not be read looks the same.

use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::Path;

/// How a pull from one device failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullFailure {
    /// The device no longer lets this one read its history; its mirror is removed.
    Refused,
    /// Anything else; the mirror is kept and the pull is tried again later.
    Unavailable,
}

impl PullFailure {
    /// The failure a refused pull answered with `code` means.
    pub fn from_code(code: &str) -> Self {
        if matches!(code, "not_granted" | "forbidden") {
            Self::Refused
        } else {
            Self::Unavailable
        }
    }
}

pub trait MirrorHost {
    /// The next chunks after `cursor` from the device: `chunks`, `cursor`, `sessions`, `more`.
    fn pull(&self, device_id: &str, cursor: &Value) -> Result<Value, PullFailure>;
    fn remove_tree(&self, path: &Path) -> io::Result<()>;
    /// A step whose failure is recorded and otherwise ignored; a missing target is not one.
    fn gone(&self, step: &str, result: io::Result<()>);
    /// This device's history may no longer be kept: it refused, or its pairing ended. Told
    /// before its mirror is removed, so that a host can record it first: the folder being gone does
    /// not say why. When it fails, the mirror stays and the next call tries again.
    fn revoked(&self, label: &str) -> io::Result<()>;
    fn cursor_write_failed(&self, error: String);
}

/// The part of a device id its mirror's label ends in.
fn label_id(device_id: &str) -> String {
    device_id
        .strip_prefix("dev_")
        .unwrap_or(device_id)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(6)
        .collect()
}

/// Whether `label` is the mirror of this device, under its present name or an earlier one.
pub fn label_is_for(label: &str, device_id: &str) -> bool {
    let id = label_id(device_id);
    !id.is_empty() && label.rsplit_once('-').is_some_and(|(_, end)| end == id)
}

/// The label each device's mirror goes by. A device that was renamed keeps the mirror it has: a new
/// label would read as an unpaired device and a new one.
fn labels(root: &Path, peers: &[(String, String)], ended: &[String]) -> Vec<(String, String)> {
    let mut present: Vec<String> = std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .map(|name| {
                    name.strip_suffix(".cursor.json")
                        .unwrap_or(&name)
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    present.sort();
    peers
        .iter()
        .map(|(id, name)| {
            let label = peer_label(id, name);
            // Two devices whose ids start alike are told apart by name only.
            let alone = peers
                .iter()
                .map(|(other, _)| other)
                .chain(ended.iter().filter(|other| *other != id))
                .filter(|other| label_id(other) == label_id(id))
                .count()
                == 1;
            let kept = (alone && !present.contains(&label))
                .then(|| present.iter().find(|have| label_is_for(have, id)))
                .flatten();
            (id.clone(), kept.cloned().unwrap_or(label))
        })
        .collect()
}

/// The folder name of one device's mirror: its cleaned name and the start of its id.
pub fn peer_label(device_id: &str, name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let clean = clean.trim_matches('-');
    let clean: String = clean.chars().take(40).collect();
    let id = label_id(device_id);
    if clean.is_empty() {
        format!("peer-{id}")
    } else {
        format!("{clean}-{id}")
    }
}

fn rollout_uuid(session: &str) -> String {
    if session.len() == 36 && session.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return session.to_ascii_lowercase();
    }
    let hex = rightkit_fs::digest::sha256_bytes(session.as_bytes());
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn purge(host: &dyn MirrorHost, root: &Path, label: &str) {
    host.gone("remove_tree", host.remove_tree(&root.join(label)));
    host.gone(
        "remove_file",
        std::fs::remove_file(root.join(format!("{label}.cursor.json"))),
    );
}

fn revoke(host: &dyn MirrorHost, root: &Path, label: &str) {
    match host.revoked(label) {
        Ok(()) => purge(host, root, label),
        Err(error) => host.gone("revoked", Err(error)),
    }
}

fn mirrored_ids(path: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            if let Some(id) = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|row| row["payload"]["id"].as_str().map(str::to_string))
            {
                ids.insert(id);
            }
        }
    }
    ids
}

fn write_chunk(
    folder: &Path,
    chunk: &Value,
    known: &mut HashMap<String, HashSet<String>>,
) -> io::Result<()> {
    let session = chunk["session"].as_str().unwrap_or("");
    let text = chunk["text"].as_str().unwrap_or("");
    let role = match chunk["role"].as_str() {
        Some("assistant") => "assistant",
        Some("user") => "user",
        _ => return Ok(()),
    };
    if session.is_empty() || text.is_empty() {
        return Ok(());
    }
    let (Some(turn), Some(part)) = (chunk["turn"].as_str(), chunk["part"].as_u64()) else {
        return Ok(());
    };
    if turn.is_empty()
        || turn.len() > 64
        || !turn.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Ok(());
    }
    let uuid = rollout_uuid(session);
    let path = folder.join(format!("rollout-peer-{uuid}.jsonl"));
    let ids = known
        .entry(uuid.clone())
        .or_insert_with(|| mirrored_ids(&path));
    let id = format!("peer:{turn}:{part}");
    if !ids.insert(id.clone()) {
        return Ok(());
    }
    let stamp = chunk["ts"].as_str().unwrap_or("1970-01-01T00:00:00Z");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    if file.metadata()?.len() == 0 {
        let meta = json!({
            "timestamp": stamp, "type": "session_meta",
            "payload": { "id": session, "timestamp": stamp },
        });
        writeln!(file, "{meta}")?;
    }
    let block = if role == "user" {
        "input_text"
    } else {
        "output_text"
    };
    let line = json!({
        "timestamp": stamp, "type": "response_item",
        "payload": {
            "type": "message", "id": id, "role": role,
            "content": [{ "type": block, "text": text }],
        },
    });
    writeln!(file, "{line}")
}

/// [`mirror`] only when both are known: `switch`, the host's held value of the lane's switch (off
/// unless `true`), and `pairings`, the paired computers and the revoked device ids. With either
/// unknown nothing is removed or pulled.
pub fn mirror_known(
    host: &dyn MirrorHost,
    root: &Path,
    switch: Option<&Value>,
    pairings: impl FnOnce() -> Option<(Vec<(String, String)>, Vec<String>)>,
    rounds: usize,
) {
    let Some(switch) = switch else {
        return;
    };
    let Some((peers, ended)) = pairings() else {
        return;
    };
    let on = switch.as_bool().unwrap_or(false);
    mirror(host, root, &peers, &ended, on, rounds);
}

/// Brings the mirror under `root` up to date with `peers` (device id and name). Mirrors of
/// `ended`, the ids of devices whose pairing was revoked, are removed even when `on` is false;
/// nothing is pulled then. A mirror that belongs to neither is kept. One call takes at most
/// `rounds` pulls from each device.
pub fn mirror(
    host: &dyn MirrorHost,
    root: &Path,
    peers: &[(String, String)],
    ended: &[String],
    on: bool,
    rounds: usize,
) {
    let labels = labels(root, peers, ended);
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let label = name.strip_suffix(".cursor.json").unwrap_or(&name);
            // The folder and its cursor file are two entries; the first one removes both.
            if !labels.iter().any(|(_, wanted)| wanted == label)
                && ended.iter().any(|id| label_is_for(label, id))
                && entry.path().exists()
            {
                revoke(host, root, label);
            }
        }
    }
    if !on {
        return;
    }
    for (device_id, label) in labels {
        let cursor_file = root.join(format!("{label}.cursor.json"));
        let mut cursor: Map<String, Value> = std::fs::read(&cursor_file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        for _ in 0..rounds {
            let answer = match host.pull(&device_id, &Value::Object(cursor.clone())) {
                Ok(answer) => answer,
                Err(PullFailure::Refused) => {
                    // Told also when nothing of the mirror is left here: a host may still keep
                    // what was read from it.
                    revoke(host, root, &label);
                    break;
                }
                Err(PullFailure::Unavailable) => break,
            };
            let folder = root.join(&label);
            let chunks = answer["chunks"].as_array().cloned().unwrap_or_default();
            if !chunks.is_empty() && std::fs::create_dir_all(&folder).is_err() {
                break;
            }
            let mut known = HashMap::new();
            if chunks
                .iter()
                .any(|chunk| write_chunk(&folder, chunk, &mut known).is_err())
            {
                break;
            }
            if let Some(allowed) = answer["sessions"].as_array() {
                let keep: HashSet<String> = allowed
                    .iter()
                    .filter_map(|id| id.as_str())
                    .map(|id| format!("rollout-peer-{}.jsonl", rollout_uuid(id)))
                    .collect();
                if let Ok(entries) = std::fs::read_dir(&folder) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if name.starts_with("rollout-peer-") && !keep.contains(&name) {
                            host.gone("remove_file", std::fs::remove_file(entry.path()));
                        }
                    }
                }
                cursor.retain(|session, _| allowed.iter().any(|id| id.as_str() == Some(session)));
            }
            if let Some(next) = answer["cursor"].as_object() {
                for (session, upto) in next {
                    cursor.insert(session.clone(), upto.clone());
                }
            }
            host.gone("create_dir_all", std::fs::create_dir_all(root));
            if let Ok(body) = serde_json::to_vec(&cursor) {
                if let Err(error) = rightkit_fs::atomic_write(&cursor_file, &body) {
                    host.cursor_write_failed(error.to_string());
                }
            }
            if chunks.is_empty() || answer["more"].as_bool() != Some(true) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// The host's side, with real folders: every pull is refused or finds nothing new.
    #[derive(Default)]
    struct Host {
        refuse: Cell<bool>,
        record_fails: Cell<bool>,
        revoked: RefCell<Vec<String>>,
    }

    impl MirrorHost for Host {
        fn pull(&self, _: &str, _: &Value) -> Result<Value, PullFailure> {
            Err(if self.refuse.get() {
                PullFailure::Refused
            } else {
                PullFailure::Unavailable
            })
        }
        fn remove_tree(&self, path: &Path) -> io::Result<()> {
            assert!(
                !self.revoked.borrow().is_empty(),
                "the revocation is recorded before anything is removed"
            );
            std::fs::remove_dir_all(path)
        }
        fn gone(&self, _: &str, _: io::Result<()>) {}
        fn revoked(&self, label: &str) -> io::Result<()> {
            if self.record_fails.get() {
                return Err(io::Error::other("disk full"));
            }
            self.revoked.borrow_mut().push(label.to_string());
            Ok(())
        }
        fn cursor_write_failed(&self, error: String) {
            panic!("{error}");
        }
    }

    fn mirrored(root: &Path, label: &str) {
        std::fs::create_dir_all(root.join(label)).unwrap();
        std::fs::write(root.join(format!("{label}.cursor.json")), "{}").unwrap();
    }

    fn peers(name: &str) -> Vec<(String, String)> {
        vec![("dev_abcdef99".to_string(), name.to_string())]
    }

    fn ended() -> Vec<String> {
        vec!["dev_abcdef99".to_string()]
    }

    #[test]
    fn an_unknown_switch_or_registry_removes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        mirrored(dir.path(), "dell-abcdef");
        let host = Host::default();
        mirror_known(&host, dir.path(), None, || Some((Vec::new(), ended())), 1);
        mirror_known(&host, dir.path(), Some(&Value::Bool(true)), || None, 1);
        assert!(dir.path().join("dell-abcdef").is_dir());
        mirror_known(
            &host,
            dir.path(),
            Some(&Value::Bool(false)),
            || Some((Vec::new(), ended())),
            1,
        );
        assert!(!dir.path().join("dell-abcdef").exists());
    }

    #[test]
    fn a_renamed_device_keeps_its_mirror() {
        let dir = tempfile::tempdir().unwrap();
        mirrored(dir.path(), "dell-abcdef");
        let host = Host::default();
        mirror(&host, dir.path(), &peers("Office PC"), &[], true, 1);
        assert!(host.revoked.borrow().is_empty());
        assert!(dir.path().join("dell-abcdef").is_dir());
        assert!(label_is_for("dell-abcdef", "dev_abcdef99"));
        assert!(!label_is_for("dell-abcdef", "dev_123456"));
    }

    #[test]
    fn a_device_in_neither_list_keeps_its_mirror() {
        let dir = tempfile::tempdir().unwrap();
        mirrored(dir.path(), "dell-abcdef");
        let host = Host::default();
        for on in [true, false] {
            // What a missing or unreadable registry looks like.
            mirror(&host, dir.path(), &[], &[], on, 1);
            mirror(&host, dir.path(), &[], &["dev_123456".into()], on, 1);
        }
        assert!(host.revoked.borrow().is_empty());
        assert!(dir.path().join("dell-abcdef").is_dir());
    }

    #[test]
    fn a_device_does_not_take_over_the_mirror_of_an_ended_one_with_a_like_id() {
        let dir = tempfile::tempdir().unwrap();
        mirrored(dir.path(), "dell-abcdef");
        let host = Host::default();
        let other = [("dev_abcdef11".to_string(), "Studio".to_string())];
        mirror(&host, dir.path(), &other, &ended(), true, 1);
        assert_eq!(*host.revoked.borrow(), ["dell-abcdef"]);
        assert!(!dir.path().join("dell-abcdef").exists());
    }

    #[test]
    fn a_refusing_device_is_told_also_when_nothing_of_its_mirror_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::default();
        host.refuse.set(true);
        mirror(&host, dir.path(), &peers("Dell"), &[], true, 1);
        assert_eq!(*host.revoked.borrow(), ["dell-abcdef"]);
    }

    #[test]
    fn an_unpaired_and_a_refusing_device_are_recorded_and_removed() {
        for (listed, ended, on) in [
            (vec![], ended(), true),
            (vec![], ended(), false),
            (peers("Dell"), vec![], true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            mirrored(dir.path(), "dell-abcdef");
            let host = Host::default();
            host.refuse.set(true);
            for _ in 0..2 {
                mirror(&host, dir.path(), &listed, &ended, on, 1);
            }
            // A device that refuses is told again on every pull; an ended one only once.
            let told = if listed.is_empty() { 1 } else { 2 };
            assert_eq!(*host.revoked.borrow(), vec!["dell-abcdef"; told]);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_revocation_that_cannot_be_recorded_removes_nothing_and_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        mirrored(dir.path(), "dell-abcdef");
        let host = Host::default();
        host.record_fails.set(true);
        mirror(&host, dir.path(), &[], &ended(), true, 1);
        assert!(dir.path().join("dell-abcdef").is_dir());
        host.record_fails.set(false);
        mirror(&host, dir.path(), &[], &ended(), true, 1);
        assert_eq!(*host.revoked.borrow(), ["dell-abcdef"]);
        assert!(!dir.path().join("dell-abcdef").exists());
    }
}
