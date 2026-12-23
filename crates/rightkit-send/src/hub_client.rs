//! Sending through a running hub from another process: the hub publishes its state to
//! `share-state.json`, takes commands from `share-commands/`, and this side follows the transfer
//! until it ends. The host writes the command file and words every outcome.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const STATE_FILE: &str = "share-state.json";
const COMMANDS_DIR: &str = "share-commands";
/// A state not rewritten for this long means the hub stopped.
const STATE_FRESH_MS: u64 = 20_000;
const POLL: Duration = Duration::from_millis(200);
const GIVE_UP: Duration = Duration::from_secs(20);
const RETRY_GRACE: Duration = Duration::from_secs(8);
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// The hub's state folder.
#[derive(Clone, Debug)]
pub struct Hub {
    pub state_dir: PathBuf,
}

/// Why a command could not be handed to the hub.
#[derive(Debug)]
pub enum HandOver {
    Folder(std::io::Error),
    Write(std::io::Error),
}

/// How a followed send ended short of done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendEnd {
    /// The hub stopped publishing; `started` says whether a transfer had appeared.
    Silent {
        started: bool,
    },
    /// The hub's own notice about this send.
    Notice(Option<String>),
    NotPickedUp,
    Disappeared,
    Declined,
    Cancelled,
    Failed(Option<String>),
}

/// What happens while a send is followed.
#[derive(Debug)]
pub enum SendProgress<'a> {
    Moving {
        done: u64,
        total: u64,
        files_done: &'a Value,
        files: &'a Value,
        file: &'a Value,
    },
}

fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}

fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// A new id for one send request.
pub fn request_id() -> String {
    format!("{}-{}", std::process::id(), nanos())
}

fn transfer_ids(state: &Value) -> HashSet<String> {
    state["transfers"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn transfers(state: &Value) -> &[Value] {
    state["transfers"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn notice_id(state: &Value) -> u64 {
    state["notice"]["id"].as_u64().unwrap_or(0)
}

fn pause() {
    rightkit_wait::named("the hub to report the send progress").settle(POLL);
}

impl Hub {
    /// The published state, when the hub is running and has written it lately.
    pub fn state(&self) -> Option<Value> {
        let value = self.saved_state()?;
        if value["running"].as_bool() != Some(true) {
            return None;
        }
        let updated = value["updatedAt"].as_u64()?;
        (now_ms()?.saturating_sub(updated) <= STATE_FRESH_MS).then_some(value)
    }

    fn saved_state(&self) -> Option<Value> {
        let text = std::fs::read_to_string(self.state_dir.join(STATE_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The reason the hub last gave for not sharing.
    pub fn error(&self) -> Option<String> {
        self.saved_state()?["error"].as_str().map(str::to_string)
    }

    /// Writes `body` as a new command file with `write`. `tag` marks the sender in the file name.
    pub fn command(
        &self,
        tag: &str,
        body: &Value,
        write: impl FnOnce(&std::path::Path, &[u8]) -> std::io::Result<()>,
    ) -> Result<(), HandOver> {
        let dir = self.state_dir.join(COMMANDS_DIR);
        std::fs::create_dir_all(&dir).map_err(HandOver::Folder)?;
        let micros = nanos() / 1000;
        let stamp = format!("{micros:020}-{tag}{}", std::process::id());
        let bytes = serde_json::to_vec(body)
            .map_err(|e| HandOver::Write(std::io::Error::other(e.to_string())))?;
        write(&dir.join(format!("{stamp}.json")), &bytes).map_err(HandOver::Write)
    }

    /// Follows a send to one peer that is already asked for. `before` is the state read before
    /// asking.
    pub fn follow(
        &self,
        before: &Value,
        request_id: &str,
        fingerprint: &str,
        lan_fingerprint: &str,
        mut progress: impl FnMut(SendProgress<'_>),
    ) -> Result<(), SendEnd> {
        let mut known = transfer_ids(before);
        let notice_before = notice_id(before);
        let begun = Instant::now();
        let mut last_ok = Instant::now();
        let mut reported: Option<Instant> = None;
        let mut id: Option<String> = None;
        let mut seen = false;
        let mut ended: Option<(Instant, SendEnd)> = None;
        loop {
            pause();
            let Some(now) = self.state() else {
                if last_ok.elapsed() > GIVE_UP {
                    return Err(SendEnd::Silent {
                        started: id.is_some(),
                    });
                }
                continue;
            };
            last_ok = Instant::now();
            let rows = transfers(&now);
            if let Some(named) = now["sendRequests"][request_id].as_str()
                && id.as_deref() != Some(named)
                && !known.contains(named)
            {
                if let Some(old) = id.take() {
                    known.insert(old);
                }
                id = Some(named.to_string());
                seen = false;
                ended = None;
            }
            if id.is_none() {
                id = rows
                    .iter()
                    .find(|t| {
                        t["direction"] == "send"
                            && t["peerFingerprint"].as_str().is_some_and(|f| {
                                f.eq_ignore_ascii_case(fingerprint)
                                    || (!lan_fingerprint.is_empty()
                                        && f.eq_ignore_ascii_case(lan_fingerprint))
                            })
                            && t["id"].as_str().is_some_and(|i| !known.contains(i))
                    })
                    .and_then(|t| t["id"].as_str().map(str::to_string));
                if id.is_some() {
                    seen = false;
                    ended = None;
                }
            }
            let Some(current) = id.clone() else {
                if let Some((at, end)) = &ended {
                    if at.elapsed() > RETRY_GRACE {
                        if notice_id(&now) > notice_before
                            && let Some(text) = now["notice"]["text"].as_str()
                        {
                            return Err(SendEnd::Notice(Some(text.to_string())));
                        }
                        return Err(end.clone());
                    }
                    continue;
                }
                if notice_id(&now) > notice_before {
                    return Err(SendEnd::Notice(
                        now["notice"]["text"].as_str().map(str::to_string),
                    ));
                }
                if begun.elapsed() > GIVE_UP {
                    return Err(SendEnd::NotPickedUp);
                }
                continue;
            };
            let Some(t) = rows.iter().find(|t| t["id"] == current.as_str()) else {
                if !seen && begun.elapsed() <= GIVE_UP {
                    continue;
                }
                let end = if seen {
                    SendEnd::Disappeared
                } else {
                    SendEnd::NotPickedUp
                };
                known.insert(current);
                id = None;
                ended = Some((Instant::now(), end));
                continue;
            };
            seen = true;
            match t["state"].as_str().unwrap_or("") {
                "done" => return Ok(()),
                "declined" => return Err(SendEnd::Declined),
                "cancelled" => return Err(SendEnd::Cancelled),
                "failed" => {
                    let message = t["error"].as_str().map(str::to_string);
                    known.insert(current);
                    id = None;
                    ended = Some((Instant::now(), SendEnd::Failed(message)));
                }
                "active" if reported.is_none_or(|at| at.elapsed() >= PROGRESS_EVERY) => {
                    reported = Some(Instant::now());
                    progress(SendProgress::Moving {
                        done: t["doneBytes"].as_u64().unwrap_or(0),
                        total: t["totalBytes"].as_u64().unwrap_or(0),
                        files_done: &t["filesDone"],
                        files: &t["filesTotal"],
                        file: &t["current"],
                    });
                }
                _ => {}
            }
        }
    }

    /// Follows a send by its request id alone, ending at the first failure.
    pub fn follow_request(&self, before: &Value, request_id: &str) -> Result<(), SendEnd> {
        let known = transfer_ids(before);
        let notice_before = notice_id(before);
        let begun = Instant::now();
        let mut last_ok = Instant::now();
        let mut id: Option<String> = None;
        loop {
            pause();
            let Some(now) = self.state() else {
                if last_ok.elapsed() > GIVE_UP {
                    return Err(SendEnd::Silent {
                        started: id.is_some(),
                    });
                }
                continue;
            };
            last_ok = Instant::now();
            if id.is_none() {
                id = now["sendRequests"][request_id]
                    .as_str()
                    .filter(|named| !known.contains(*named))
                    .map(str::to_string);
            }
            let Some(current) = id.as_deref() else {
                if notice_id(&now) > notice_before {
                    return Err(SendEnd::Notice(
                        now["notice"]["text"].as_str().map(str::to_string),
                    ));
                }
                if begun.elapsed() > GIVE_UP {
                    return Err(SendEnd::NotPickedUp);
                }
                continue;
            };
            let Some(t) = transfers(&now).iter().find(|t| t["id"] == current) else {
                if begun.elapsed() > GIVE_UP {
                    return Err(SendEnd::Disappeared);
                }
                continue;
            };
            match t["state"].as_str().unwrap_or("") {
                "done" => return Ok(()),
                "declined" => return Err(SendEnd::Declined),
                "cancelled" => return Err(SendEnd::Cancelled),
                "failed" => return Err(SendEnd::Failed(t["error"].as_str().map(str::to_string))),
                _ => {}
            }
        }
    }
}

/// The command asking the hub to send `paths` to `to`, with `extra` fields added.
pub fn send_command(to: &str, paths: &[String], request_id: &str, extra: Value) -> Value {
    let mut command = json!({"command": "send", "to": to, "paths": paths, "clipboard": false,
                             "requestId": request_id});
    if let (Value::Object(base), Value::Object(more)) = (&mut command, extra) {
        base.extend(more);
    }
    command
}
