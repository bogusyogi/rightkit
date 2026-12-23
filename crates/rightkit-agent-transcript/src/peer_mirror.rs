//! A local mirror of other devices' chat history, one folder per device, written as Codex rollout
//! files so the ordinary Codex adapter reads them. The host supplies the pull and its deletion
//! rules; a device that is no longer listed, or that refuses, has its mirror removed.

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

pub trait MirrorHost {
    /// The next chunks after `cursor` from the device: `chunks`, `cursor`, `sessions`, `more`.
    fn pull(&self, device_id: &str, cursor: &Value) -> Result<Value, PullFailure>;
    fn remove_tree(&self, path: &Path) -> io::Result<()>;
    /// A step whose failure is recorded and otherwise ignored; a missing target is not one.
    fn gone(&self, step: &str, result: io::Result<()>);
    /// The mirror of a refusing device was removed.
    fn revoked(&self, label: &str);
    fn cursor_write_failed(&self, error: String);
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
    let id = device_id.strip_prefix("dev_").unwrap_or(device_id);
    let id: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(6)
        .collect();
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

/// Brings the mirror under `root` up to date with `peers` (device id and name). Mirrors of devices
/// not listed are removed even when `on` is false; nothing is pulled then. One call takes at most
/// `rounds` pulls from each device.
pub fn mirror(
    host: &dyn MirrorHost,
    root: &Path,
    peers: &[(String, String)],
    on: bool,
    rounds: usize,
) {
    let labels: Vec<(String, String)> = peers
        .iter()
        .map(|(id, name)| (id.clone(), peer_label(id, name)))
        .collect();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let label = name.strip_suffix(".cursor.json").unwrap_or(&name);
            if !labels.iter().any(|(_, wanted)| wanted == label) {
                purge(host, root, label);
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
                    if root.join(&label).exists() || cursor_file.exists() {
                        purge(host, root, &label);
                        host.revoked(&label);
                    }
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

    #[test]
    fn a_label_keeps_letters_digits_and_the_start_of_the_id() {
        assert_eq!(peer_label("dev_ab12cd34", "My Mac!"), "my-mac-ab12cd");
        assert_eq!(peer_label("dev_ab12cd34", "--"), "peer-ab12cd");
    }

    #[test]
    fn a_session_that_is_not_a_uuid_gets_a_stable_one() {
        let uuid = "0199a213-81c0-7800-8aa1-bbab2a035a53";
        assert_eq!(rollout_uuid(&uuid.to_uppercase()), uuid);
        assert_eq!(rollout_uuid("chat one"), rollout_uuid("chat one"));
        assert_eq!(rollout_uuid("chat one").len(), 36);
    }
}
