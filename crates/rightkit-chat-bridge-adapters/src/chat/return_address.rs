//! Return addresses for threads an app owns (an app's own chat UI, not a harness found on disk).
//!
//! The app registers a thread and gets an address it sends as (`OwnedThread::caller`). A chat that
//! receives such a message answers it with `chat reply <id>` as usual, and the reply lands in that
//! thread's inbox (`OwnedThread::inbox_key`) and nowhere else. A revoked, expired or unknown
//! address is refused with the reason, never matched to another chat. A message id already
//! delivered is not delivered again.

use super::Caller;
use super::Identity;
use super::Receipt;
use super::envelope::Envelope;
use super::envelope::now_ms;
use super::random_hex;
use super::roster::LocalSession;
use super::roster::Peer;
use super::store::Store;
pub use rightkit_chat_bridge_core::chat::return_address::*;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io;

pub type Table = BTreeMap<String, OwnedThread>;

/// A registered thread and its return address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedThread {
    pub address: String,
    pub app: String,
    pub session_id: String,
    pub name: String,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub expires_ms: Option<u64>,
    #[serde(default)]
    pub revoked_ms: Option<u64>,
}

impl OwnedThread {
    /// The inbox replies land in (`Store::take_unread`, `Store::ack_inbox`). It follows the app's
    /// thread, not the address, so a replaced address keeps the unread replies.
    pub fn inbox_key(&self) -> String {
        format!("{KIND}.{}.{}", self.app, self.session_id)
    }

    /// The sender the app passes to a send from this thread. It is not marked proven: no harness
    /// transcript stands behind it, so no user words are stamped from one.
    pub fn caller(&self) -> Caller {
        Caller {
            id: self.address.clone(),
            name: self.name.clone(),
            reply_socket: None,
            detected: false,
        }
    }

    pub fn live(&self, now: u64) -> Result<(), Refused> {
        if self.revoked_ms.is_some() {
            Err(Refused::Revoked)
        } else if self.expires_ms.is_some_and(|at| now >= at) {
            Err(Refused::Expired)
        } else {
            Ok(())
        }
    }
}

pub fn table(store: &Store) -> Table {
    store.read_state(STATE).unwrap_or_default()
}

/// Register an app's thread. A thread that already has a live address keeps it, with the new name,
/// scope and lifetime; after a revocation or expiry it gets a new one.
pub fn register(store: &Store, ask: &Registration<'_>) -> io::Result<OwnedThread> {
    if ask.app.trim().is_empty() || ask.session_id.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an owned thread needs an app and a session id",
        ));
    }
    let now = now_ms();
    let mut made = None;
    store.update_state(STATE, |threads: &mut Table| {
        threads.retain(|_, t| {
            let dead = t.revoked_ms.or(t.expires_ms);
            dead.is_none_or(|at| now.saturating_sub(at) < DEAD_KEPT_MS)
        });
        let address = threads
            .values()
            .find(|t| t.app == ask.app && t.session_id == ask.session_id && t.live(now).is_ok())
            .map(|t| t.address.clone())
            .unwrap_or_else(|| format!("{PREFIX}{}", random_hex(16)));
        let thread = OwnedThread {
            address: address.clone(),
            app: ask.app.to_string(),
            session_id: ask.session_id.to_string(),
            name: ask.name.to_string(),
            scope: ask.scope.clone(),
            expires_ms: ask
                .ttl
                .map(|ttl| now.saturating_add(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX))),
            revoked_ms: None,
        };
        threads.insert(address, thread.clone());
        made = Some(thread);
    })?;
    made.ok_or_else(|| io::Error::other("the return address was not stored"))
}

/// Revoke every address of an app's thread. Returns whether one was live.
pub fn revoke(store: &Store, app: &str, session_id: &str) -> io::Result<bool> {
    let now = now_ms();
    let mut was_live = false;
    store.update_state(STATE, |threads: &mut Table| {
        for thread in threads.values_mut() {
            if thread.app == app && thread.session_id == session_id && thread.live(now).is_ok() {
                thread.revoked_ms = Some(now);
                was_live = true;
            }
        }
    })?;
    Ok(was_live)
}

/// The thread behind `address`, if it still takes messages.
pub fn resolve(store: &Store, address: &str) -> Result<OwnedThread, Refused> {
    let thread = table(store).remove(address).ok_or(Refused::Unknown)?;
    thread.live(now_ms())?;
    Ok(thread)
}

/// The live threads `viewer` may see, as peer rows (`Scope`).
pub fn listed(store: &Store, me: &Identity, viewer: Option<&str>) -> Vec<Peer> {
    let now = now_ms();
    table(store)
        .into_values()
        .filter(|t| t.live(now).is_ok() && t.scope.shows(viewer))
        .map(|t| peer(me, &t.address, &t.name))
        .collect()
}

/// The delivery stand-in for a target that is a return address, live or not (`push` decides);
/// `None` for any other target, so an address is never looked up as a chat.
pub fn stand_in(store: &Store, address: &str) -> Option<LocalSession> {
    if !address.starts_with(PREFIX) {
        return None;
    }
    let thread = table(store).remove(address);
    Some(LocalSession {
        id: thread
            .as_ref()
            .map_or_else(|| address.to_string(), OwnedThread::inbox_key),
        kind: KIND.to_string(),
        name: thread.map(|t| t.name).unwrap_or_default(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: None,
        liveness: "live".to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
        raw: serde_json::Value::Null,
    })
}

/// A send target on this computer that is a return address (`return-…` or
/// `<this computer>:return-…`).
pub fn target(store: &Store, me: &Identity, to: &str) -> Option<(Peer, LocalSession)> {
    let to = to.trim();
    let address = match to.split_once(':') {
        Some((device, address)) if device.eq_ignore_ascii_case(&me.alias) => address,
        _ => to,
    };
    let session = stand_in(store, address)?;
    Some((peer(me, address, &session.name), session))
}

/// Put `env` into the thread its target address names: the receipt, and whether it was kept.
pub fn push(store: &Store, env: &Envelope) -> (Receipt, bool) {
    let (receipt, kept) = match resolve(store, &env.to.session) {
        Ok(thread) => match store.append_inbox(&thread.inbox_key(), env) {
            Ok(_) => (Receipt::delivered("Delivered to the app thread."), true),
            Err(e) => (
                Receipt::unknown(format!("could not store the message: {e}")),
                false,
            ),
        },
        Err(why) => (Receipt::refused(why.to_string()), false),
    };
    let receipt = Receipt {
        msg_id: env.id.clone(),
        session: env.to.session.clone(),
        ..receipt
    };
    (receipt, kept)
}
