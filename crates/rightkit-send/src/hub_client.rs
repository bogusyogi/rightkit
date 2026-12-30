//! Sending through a running hub from another process: the hub publishes its state to
//! `share-state.json`, takes commands from `share-commands/`, and this side follows the transfer
//! until it ends. The host words every outcome.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

pub(crate) use crate::hub::{COMMANDS_DIR, STATE_FILE};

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

impl SendProgress<'_> {
    /// The `progress` line of a send told to a program.
    pub fn event(&self) -> Value {
        let Self::Moving {
            done,
            total,
            files_done,
            files,
            file,
        } = self;
        json!({"event": "progress", "bytes": done, "total": total,
               "filesDone": files_done, "files": files, "file": file})
    }

    /// Whole percent of the bytes sent; 100 when there are none to send.
    pub fn percent(&self) -> u64 {
        let Self::Moving { done, total, .. } = self;
        done.saturating_mul(100).checked_div(*total).unwrap_or(100)
    }
}

/// The `waiting` line told to a program before the other device has accepted.
pub fn waiting_event(to: &str, files: usize, bytes: u64) -> Value {
    json!({"event": "waiting", "to": to, "files": files, "bytes": bytes})
}

/// The `done` line told to a program.
pub fn done_event(to: &str, files: usize, bytes: u64) -> Value {
    json!({"event": "done", "to": to, "files": files, "bytes": bytes})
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

/// Why this request's send never got a transfer.
fn own_failure(state: &Value, request_id: &str) -> Option<String> {
    state["sendFailures"][request_id]
        .as_str()
        .map(str::to_string)
}

/// A hub that says why each request failed: its notices are for the screen, not for a send.
fn names_failures(state: &Value) -> bool {
    state["sendFailures"].is_object()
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

    /// Writes `body` as a new command file. `tag` marks the sender in the file name.
    pub fn command(&self, tag: &str, body: &Value) -> Result<(), HandOver> {
        let dir = self.state_dir.join(COMMANDS_DIR);
        std::fs::create_dir_all(&dir).map_err(HandOver::Folder)?;
        let micros = nanos() / 1000;
        let stamp = format!("{micros:020}-{tag}{}", std::process::id());
        let bytes = serde_json::to_vec(body)
            .map_err(|e| HandOver::Write(std::io::Error::other(e.to_string())))?;
        write_plain(&dir.join(format!("{stamp}.json")), &bytes).map_err(HandOver::Write)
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
            // A hub that names the transfer of each request is never second-guessed: a new row to
            // the same peer may belong to another send.
            if id.is_none() && !now["sendRequests"].is_object() {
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
                if let Some(why) = own_failure(&now, request_id) {
                    return Err(SendEnd::Notice(Some(why)));
                }
                if let Some((at, end)) = &ended {
                    if at.elapsed() > RETRY_GRACE {
                        if names_failures(&now) {
                            return Err(end.clone());
                        }
                        if notice_id(&now) > notice_before
                            && let Some(text) = now["notice"]["text"].as_str()
                        {
                            return Err(SendEnd::Notice(Some(text.to_string())));
                        }
                        return Err(end.clone());
                    }
                    continue;
                }
                if !names_failures(&now) && notice_id(&now) > notice_before {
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
                if let Some(why) = own_failure(&now, request_id) {
                    return Err(SendEnd::Notice(Some(why)));
                }
                if !names_failures(&now) && notice_id(&now) > notice_before {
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

/// The writer for command files and the small state files beside them: replaced whole, readable by
/// the account, not synced.
pub fn write_plain(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let options = rightkit_fs::AtomicOptions {
        private: false,
        create_parents: false,
        durable: false,
    };
    rightkit_fs::atomic_write_with(path, options, |file| file.write_all(bytes))
        .map_err(|error| std::io::Error::other(error.to_string()))
}

/// Why a send through the hub did not finish.
#[derive(Debug)]
pub enum SendError {
    HandOver(HandOver),
    End(SendEnd),
}

impl SendEnd {
    /// Whether files may already have reached the peer. `uncertain` is how the hub begins the
    /// message of a failure it cannot judge.
    pub fn may_have_started(&self, uncertain: &str) -> bool {
        match self {
            SendEnd::Silent { started } => *started,
            SendEnd::Disappeared => true,
            SendEnd::Failed(Some(message)) => message.starts_with(uncertain),
            _ => false,
        }
    }
}

/// One row per nearby device in the state, for a listing.
pub fn device_rows(state: &Value) -> Vec<Value> {
    state["devices"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|d| {
                    json!({"alias": d["alias"], "deviceType": d["deviceType"],
                           "deviceModel": d["deviceModel"], "ip": d["ip"],
                           "fingerprint": d["fingerprint"]})
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The files and folders a user named, made absolute, with their file count and total size.
#[cfg(feature = "transport")]
#[derive(Clone, Debug)]
pub struct Outgoing {
    pub paths: Vec<String>,
    pub files: usize,
    pub total: u64,
}

#[cfg(feature = "transport")]
pub fn outgoing(args: &[String]) -> Result<Outgoing, crate::Error> {
    let items: Vec<crate::SendItem> = args
        .iter()
        .map(|a| {
            let path = PathBuf::from(a);
            crate::SendItem::Path(if path.is_absolute() {
                path
            } else {
                std::env::current_dir()
                    .map(|d| d.join(&path))
                    .unwrap_or(path)
            })
        })
        .collect();
    let entries = crate::send::expand(&items)?;
    let paths = items
        .iter()
        .filter_map(|i| match i {
            crate::SendItem::Path(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    Ok(Outgoing {
        paths,
        files: entries.len(),
        total: entries.iter().map(|e| e.size).sum(),
    })
}

/// The device a send goes to.
#[cfg(feature = "transport")]
#[derive(Clone, Debug)]
pub struct Target {
    pub alias: String,
    pub fingerprint: String,
    pub lan_fingerprint: String,
    pub blocked: bool,
}

/// What a `send` command line asks for.
#[cfg(feature = "transport")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The nearby devices.
    List,
    Send {
        to: String,
        files: Vec<String>,
    },
}

/// Why a `send` command line was refused.
#[cfg(feature = "transport")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadSend {
    /// `--to` without a value, or twice.
    Option(String),
    ListTakesFiles,
    NoTarget,
    NoFiles,
}

/// Reads `--list`, or `--to <name>` and at least one file or folder.
#[cfg(feature = "transport")]
pub fn parse_send(mut args: Vec<String>) -> Result<Asked, BadSend> {
    let to = rightkit_app_cli::args::take_option(&mut args, "--to").map_err(BadSend::Option)?;
    if rightkit_app_cli::args::take_flag(&mut args, "--list") {
        return if args.is_empty() {
            Ok(Asked::List)
        } else {
            Err(BadSend::ListTakesFiles)
        };
    }
    let to = to.ok_or(BadSend::NoTarget)?;
    if args.is_empty() {
        return Err(BadSend::NoFiles);
    }
    Ok(Asked::Send { to, files: args })
}

/// Why nothing may be sent to the device that was named.
#[cfg(feature = "transport")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoSend {
    /// No device answers to the name; the words [`find_target`] gives.
    NotFound(String),
    /// The owner blocked the device of this name.
    Blocked(String),
}

/// [`find_target`], refusing a device the owner blocked.
#[cfg(feature = "transport")]
pub fn sendable_target(state: &Value, to: &str, none_nearby: &str) -> Result<Target, NoSend> {
    let target = find_target(state, to, none_nearby).map_err(NoSend::NotFound)?;
    if target.blocked {
        return Err(NoSend::Blocked(target.alias));
    }
    Ok(target)
}

/// How the hub begins the message of a transfer whose outcome it cannot tell.
pub const UNCERTAIN: &str = "Uncertain";

/// Whether the owner approved this device: paired with it, or set to Allow for this device itself
/// (a default of Allow is not that).
#[cfg(feature = "transport")]
fn approved(state: &Value, fingerprint: &str) -> bool {
    let is = |row: &&Value| {
        row["fingerprint"]
            .as_str()
            .is_some_and(|f| f.eq_ignore_ascii_case(fingerprint))
    };
    let row = state["devices"].as_array().and_then(|a| a.iter().find(is));
    if fingerprint.starts_with("dev_") {
        return row.is_some_and(|r| r["state"].as_str() != Some("deny"));
    }
    state["trust"]["devices"]
        .as_array()
        .and_then(|a| a.iter().find(is))
        .is_some_and(|record| record["state"].as_str() == Some("allow"))
}

/// Refuses a name typed in part whose only match is a device the owner did not approve: it could
/// be any device that calls itself something like the one meant.
#[cfg(feature = "transport")]
fn refuse_a_guess(state: &Value, devices: &[(String, String)], to: &str) -> Result<(), String> {
    let wanted = to.to_lowercase();
    if devices
        .iter()
        .any(|(name, id)| name.to_lowercase() == wanted || id.eq_ignore_ascii_case(to))
    {
        return Ok(());
    }
    let partial: Vec<&(String, String)> = devices
        .iter()
        .filter(|(name, _)| name.to_lowercase().contains(&wanted))
        .collect();
    match partial.as_slice() {
        [(name, id)] if !approved(state, id) => Err(format!(
            "No device is called \"{to}\". Type the full name of one you have not approved: {name}"
        )),
        _ => Ok(()),
    }
}

/// The device `to` names; `none_nearby` is the answer when there is none at all.
#[cfg(feature = "transport")]
pub fn find_target(state: &Value, to: &str, none_nearby: &str) -> Result<Target, String> {
    let devices: Vec<&Value> = state["devices"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let pairs: Vec<(String, String)> = devices
        .iter()
        .map(|d| {
            (
                d["alias"].as_str().unwrap_or("").to_string(),
                d["fingerprint"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    refuse_a_guess(state, &pairs, to)?;
    let index = rightkit_app_cli::devices::choose(&pairs, to, none_nearby)?;
    let (alias, fingerprint) = pairs[index].clone();
    Ok(Target {
        alias,
        fingerprint,
        lan_fingerprint: devices[index]["lanFingerprint"]
            .as_str()
            .unwrap_or("")
            .to_string(),
        blocked: devices[index]["state"].as_str() == Some("deny"),
    })
}

impl Hub {
    /// Asks the hub to send `paths` to `target` and follows it to the end. `tag` marks the sender
    /// in the command file name.
    #[cfg(feature = "transport")]
    pub fn send(
        &self,
        tag: &str,
        before: &Value,
        target: &Target,
        paths: &[String],
        progress: impl FnMut(SendProgress<'_>),
    ) -> Result<(), SendError> {
        let request_id = request_id();
        let body = send_command(&target.fingerprint, paths, &request_id, json!({}));
        self.command(tag, &body).map_err(SendError::HandOver)?;
        self.follow(
            before,
            &request_id,
            &target.fingerprint,
            &target.lan_fingerprint,
            progress,
        )
        .map_err(SendError::End)
    }

    /// [`Hub::send_to`] for files an agent's chat hands over, named by the chat and its
    /// reference. A failure says whether the files may already have reached the peer, in which case
    /// the send must not be repeated.
    pub fn send_for_agent(
        &self,
        tag: &str,
        before: &Value,
        to: &str,
        paths: &[String],
        chat: &str,
        reference: &str,
    ) -> Result<(), (bool, SendError)> {
        let extra = json!({"agent": {"chat": chat, "ref": reference}});
        self.send_to(tag, before, to, paths, extra)
            .map_err(|failure| {
                let started = match &failure {
                    SendError::HandOver(_) => false,
                    SendError::End(end) => end.may_have_started(UNCERTAIN),
                };
                (started, failure)
            })
    }

    /// Asks for a send by device id, with `extra` fields, and follows it by request id alone.
    pub fn send_to(
        &self,
        tag: &str,
        before: &Value,
        to: &str,
        paths: &[String],
        extra: Value,
    ) -> Result<(), SendError> {
        let request_id = request_id();
        let body = send_command(to, paths, &request_id, extra);
        self.command(tag, &body).map_err(SendError::HandOver)?;
        self.follow_request(before, &request_id)
            .map_err(SendError::End)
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

#[cfg(test)]
mod event_tests {
    use super::*;

    #[test]
    fn each_step_of_a_send_is_one_event_with_a_whole_percent() {
        let (files_done, files, file) = (json!(1), json!(2), json!("a.txt"));
        let step = |done, total| SendProgress::Moving {
            done,
            total,
            files_done: &files_done,
            files: &files,
            file: &file,
        };
        assert_eq!(step(1, 3).percent(), 33);
        assert_eq!(step(0, 0).percent(), 100);
        assert_eq!(step(1, 3).event()["event"], "progress");
        assert_eq!(step(1, 3).event()["filesDone"], 1);
        assert_eq!(waiting_event("box", 2, 3)["event"], "waiting");
        assert_eq!(done_event("box", 2, 3)["bytes"], 3);
    }
}
