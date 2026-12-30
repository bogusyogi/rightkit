//! A tiny local control channel from the `<cli> chat` CLI to the running
//! The host app hub.
//!
//! Files in the user's own host app state folder, so only that user can use it:
//! the CLI drops `control/requests/<id>.json` (`{id, op, args, ts}`), the hub
//! claims it by renaming it into `control/claimed/` (it is not deleted until
//! the work is answered) and writes `control/replies/<id>.json` atomically,
//! which the CLI reads and removes. A claim the hub never answered (it died
//! mid-request) is moved back by `recover_stale_claims` after 60 s, so a request
//! is processed at least once; a delivery reaches its chat at most once all the same, since the
//! chat's delivery record answers a repeat with the first receipt (`chat::deliver_local_via`).
//! A caller that stops waiting while the hub holds the claim is told the request was accepted
//! (`ACCEPTED`), not that its outcome is unknown. Same on macOS and Windows; no sockets or pipes.
//!
//! The operations are `deliver` (args `{session, envelope,
//! reply_socket?}`): on macOS a Claude chat accepts posts only from a
//! registered peer, which the hub is (see `hub`); and `receive` (args
//! `{envelope, verdict_ms?}`): a linked computer's post the CLI took, received
//! in the hub, whose chat lookup needs no sweep, or handed back (`local`) when the
//! hub cannot find the chat (`chat::receive_posted`). `peers`,
//! `send` to other computers, `status` and `inbox` need no hub.

use super::ReceiptState;
use super::envelope::now_ms;
use super::store::Store;
pub use rightkit_chat_bridge_core::chat::control::*;
use serde_json::Value;
use serde_json::json;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::SystemTime;

/// Hub side: a request ended in an outcome that kept the message nowhere (the chat closed, the
/// hub busy, a refusal). When the CLI already stopped waiting and told its sender the hub had
/// the message, the message is kept in the chat's inbox, once, so that claim stays true.
/// Otherwise the CLI is still waiting and reports the outcome itself.
pub fn settle_unkept(store: &Store, request: &Request) {
    if !settle(store, &request.id) {
        let value = json!({"op": request.op, "args": request.args});
        if !keep_dropped(store, &value) {
            warn_unkept();
        }
    }
}

// `reply` removes the claim, so nothing tries a request kept nowhere again.
fn warn_unkept() {
    super::sendlog::event(
        rightkit_logs::Level::Warn,
        "chat.request.dropped_unkept",
        json!({}),
    );
}

/// Hub side: a `deliver` request is done, with the receipt state `status` and `kept` when the
/// message reached the chat or its inbox. `None` while its caller still waits: the reply tells it.
/// Else the caller was told `queued`, and this is the state the message ended in, for the sender's
/// update: a message kept nowhere goes to the chat's inbox (`settle_unkept`'s promise) and is
/// `held`; with Chat off it is `refused`.
pub fn settle_delivery(
    store: &Store,
    request: &Request,
    status: &str,
    kept: bool,
) -> Option<ReceiptState> {
    if settle(store, &request.id) {
        return None;
    }
    let status = ReceiptState::parse(status).unwrap_or(ReceiptState::Unknown);
    if kept {
        return Some(status);
    }
    if !store.chat_enabled() {
        return Some(ReceiptState::Refused);
    }
    if keep_dropped(store, &json!({"op": request.op, "args": request.args})) {
        return Some(ReceiptState::Held);
    }
    warn_unkept();
    Some(status)
}

/// Hub side: claim every waiting request by renaming it into `claimed/` (the claim
/// stays until `reply` answers it, or `recover_stale_claims` gives it back). An error reading
/// the requests folder or making the claims folder is returned, never read as "nothing waiting",
/// so the reader is not counted alive while it cannot pick anything up. A folder that does
/// not exist yet means nothing was ever sent.
pub fn take_requests(store: &Store) -> Taken {
    // Each claim stays guarded until the whole pass returns: a panic anywhere in it drops every
    // guard, so no id stays live without a handler (its file is returned by stale recovery).
    let mut claimed = Vec::new();
    let error = claim_into(store, &mut claimed).err();
    let requests = claimed
        .into_iter()
        .map(|(request, mut guard): (Request, ClaimGuard)| {
            guard.kept = true;
            request
        })
        .collect();
    Taken { requests, error }
}

pub fn claim_into(store: &Store, out: &mut Vec<(Request, ClaimGuard)>) -> io::Result<()> {
    let listing = match fs::read_dir(requests_dir(store)) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in listing {
        let path = entry?.path();
        if path.extension().is_some_and(|x| x == "json") {
            files.push(path);
        }
    }
    files.sort();
    let claims = claimed_dir(store);
    if !files.is_empty() {
        rightkit_fs::private_cached::ensure_private_dir_repairing(&claims)
            .map_err(io::Error::other)?;
    }
    for file in files {
        let Some(name) = file.file_name() else {
            continue;
        };
        let claim = claims.join(name);
        // The rename is the claim: only one claimer wins, and the CLI's own
        // withdrawal (a delete) loses cleanly to it or beats it.
        // Losing the race (the CLI withdrew it, or it is already claimed) is normal; any other
        // failure is an error the reader reports, never an empty pass.
        // Registered as live before the rename; the guard drops it again unless the request is run.
        let Some(stem) = claim.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };
        let Some(guard) = ClaimGuard::register(stem) else {
            return Err(io::Error::other("claim list poisoned"));
        };
        // Losing the race (the CLI withdrew it, or it is already claimed) is normal; any other
        // failure is an error the reader reports, never an empty pass.
        if let Err(error) = rightkit_fs::rename_exclusive(&file, &claim) {
            match error.kind() {
                Some(io::ErrorKind::NotFound | io::ErrorKind::AlreadyExists) => continue,
                _ => return Err(io::Error::other(error.to_string())),
            }
        }
        if let Ok(opened) = fs::OpenOptions::new().write(true).open(&claim) {
            let _ = opened.set_modified(SystemTime::now());
        }
        let oversize = fs::metadata(&claim).is_ok_and(|m| m.len() > MAX_REQUEST_BYTES);
        let value: Option<Value> = if oversize {
            None
        } else {
            fs::read(&claim)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
        };
        let id = value
            .as_ref()
            .and_then(|v| v["id"].as_str())
            .unwrap_or("")
            .to_string();
        let stem_matches = claim
            .file_stem()
            .is_some_and(|s| s.to_string_lossy() == id.as_str());
        let safe = !id.is_empty()
            && stem_matches
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let fresh = value.as_ref().is_some_and(|v| {
            v["ts"]
                .as_u64()
                .is_some_and(|ts| now_ms().saturating_sub(ts) < REQUEST_TTL_MS)
        });
        if safe
            && !fresh
            && let Some(value) = &value
            && !keep_dropped(store, value)
        {
            // Left claimed: `recover_stale_claims` tries again.
            continue;
        }
        let Some(value) = value.filter(|_| safe && fresh) else {
            let _ = fs::remove_file(&claim);
            continue;
        };
        if let Some(msg_id) = trace_message_id(&value["args"]) {
            super::trace::resumed(store, &msg_id, "hub_claim_wait", "claimed");
            super::trace::mark(store, &msg_id, "hub_claim", "claimed");
        }
        out.push((
            Request {
                id,
                op: value["op"].as_str().unwrap_or("").to_string(),
                args: value["args"].clone(),
            },
            guard,
        ));
    }
    Ok(())
}

/// A request dropped unanswered (it expired while the hub was stopped or behind): a delivery's
/// message is kept in its chat's inbox, once (`chat::keep_unanswered`), since its sender may
/// have been told the hub had it. Nothing is kept while Chat is off. False when the message
/// could not be kept, so its request must stay.
pub fn keep_dropped(store: &Store, value: &Value) -> bool {
    if value["op"] != "deliver" || !store.chat_enabled() {
        return true;
    }
    let Some(session) = value["args"]["session"].as_str().filter(|s| !s.is_empty()) else {
        return true;
    };
    let Some(env) = value["args"]["envelope"]
        .as_str()
        .and_then(|text| super::links::decode_envelope_local(text).ok())
    else {
        return true;
    };
    super::keep_unanswered(store, session, &env)
}

/// Hub side, once per tick: give back every request claimed more than 60 s ago that
/// has no reply (the hub that claimed it died or hung), drop claims that are answered
/// or past their time to live, and sweep replies nobody collected.
pub fn recover_stale_claims(store: &Store) {
    if let Ok(listing) = fs::read_dir(claimed_dir(store)) {
        for entry in listing.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|x| x == "settled") && older_than(&path, REPLY_KEEP) {
                let _ = fs::remove_file(&path);
                continue;
            }
            if path.extension().is_none_or(|x| x != "json") || !older_than(&path, CLAIM_STALE) {
                continue;
            }
            let Some(name) = path.file_name() else {
                continue;
            };
            // A claim this process is still handling is not stale, however old.
            if path
                .file_stem()
                .is_some_and(|stem| is_live(&stem.to_string_lossy()))
            {
                continue;
            }
            let answered = replies_dir(store).join(name).exists();
            let value = fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
            let expired = value
                .as_ref()
                .and_then(|v| v["ts"].as_u64())
                .is_none_or(|ts| now_ms().saturating_sub(ts) >= REQUEST_TTL_MS);
            if answered || expired {
                if !answered
                    && let Some(value) = &value
                    && !keep_dropped(store, value)
                {
                    static LOGGED: std::sync::Once = std::sync::Once::new();
                    LOGGED.call_once(|| {
                        super::sendlog::event(
                            rightkit_logs::Level::Warn,
                            "chat.request.unkept",
                            json!({}),
                        );
                    });
                    // Kept for another try, a claim's age (`CLAIM_STALE`) from now.
                    if let Ok(opened) = fs::OpenOptions::new().write(true).open(&path) {
                        let _ = opened.set_modified(SystemTime::now());
                    }
                    continue;
                }
                let _ = fs::remove_file(&path);
            } else {
                let _ = rightkit_fs::rename_exclusive(&path, &requests_dir(store).join(name));
            }
        }
    }
    if let Ok(listing) = fs::read_dir(replies_dir(store)) {
        for entry in listing.flatten() {
            if older_than(&entry.path(), REPLY_KEEP) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}
