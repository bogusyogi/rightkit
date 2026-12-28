//! Return addresses for threads an app owns (an app's own chat UI, not a harness found on disk).
//!
//! The app registers a thread and gets an address it sends as (`OwnedThread::caller`). A chat that
//! receives such a message answers it with `chat reply <id>` as usual, and the reply lands in that
//! thread's inbox (`OwnedThread::inbox_key`) and nowhere else. A revoked, expired or unknown
//! address is refused with the reason, never matched to another chat. A message id already
//! delivered is not delivered again.

use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::envelope::{Envelope, now_ms};
use super::roster::{LocalSession, Peer};
use super::store::Store;
use super::{Caller, Identity, Receipt, random_hex};

/// The `kind` of an app-owned thread in a peer listing.
pub const KIND: &str = "owned";
/// What every return address starts with; no harness session id does.
const PREFIX: &str = "return-";
const STATE: &str = "return-addresses.json";
/// How long a revoked or expired address is remembered, so its refusal can say which it was.
const DEAD_KEPT_MS: u64 = 30 * 24 * 3600 * 1000;

type Table = BTreeMap<String, OwnedThread>;

/// Who sees a thread in `chat peers`. Holding a message from it is enough to reply in any case.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    /// Listed to no one.
    #[default]
    Hidden,
    /// Listed to chats on this computer.
    Computer,
    /// Listed to chats here and on linked computers.
    Linked,
    /// Listed to these chat session ids only.
    Chats(Vec<String>),
}

impl Scope {
    /// Whether `viewer` sees the thread: a proven chat's session id, or `None` for a caller that
    /// is no chat here (a terminal, a linked computer asking for the listing).
    fn shows(&self, viewer: Option<&str>) -> bool {
        match self {
            Scope::Hidden => false,
            Scope::Computer => viewer.is_some(),
            Scope::Linked => true,
            Scope::Chats(ids) => viewer.is_some_and(|v| ids.iter().any(|id| id == v)),
        }
    }
}

/// What an app registers.
#[derive(Debug, Clone)]
pub struct Registration<'a> {
    /// The owning app, a short fixed word.
    pub app: &'a str,
    /// The app's own id for the thread.
    pub session_id: &'a str,
    /// The thread's title, shown as the sender's name.
    pub name: &'a str,
    pub scope: Scope,
    /// How long the address lives; `None` until revoked.
    pub ttl: Option<Duration>,
}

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

    fn live(&self, now: u64) -> Result<(), Refused> {
        if self.revoked_ms.is_some() {
            Err(Refused::Revoked)
        } else if self.expires_ms.is_some_and(|at| now >= at) {
            Err(Refused::Expired)
        } else {
            Ok(())
        }
    }
}

/// Why an address takes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("no such return address here; nothing was delivered")]
    Unknown,
    #[error("that return address was revoked by its app; nothing was delivered")]
    Revoked,
    #[error("that return address has expired; nothing was delivered")]
    Expired,
}

fn table(store: &Store) -> Table {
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

fn peer(me: &Identity, address: &str, name: &str) -> Peer {
    Peer {
        id: address.to_string(),
        session: address.to_string(),
        name: name.to_string(),
        display: format!("{name} on {}", me.alias),
        device: me.alias.clone(),
        device_alias: me.alias.clone(),
        local: true,
        kind: KIND.to_string(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: Some(now_ms()),
        liveness: "live".to_string(),
        last_seen_ms: None,
        wake: String::new(),
        account: String::new(),
        capability: None,
    }
}

/// The delivery stand-in for a target that is a return address, live or not (`push` decides);
/// `None` for any other target, so an address is never looked up as a chat.
pub(super) fn stand_in(store: &Store, address: &str) -> Option<LocalSession> {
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
pub(super) fn target(store: &Store, me: &Identity, to: &str) -> Option<(Peer, LocalSession)> {
    let to = to.trim();
    let address = match to.split_once(':') {
        Some((device, address)) if device.eq_ignore_ascii_case(&me.alias) => address,
        _ => to,
    };
    let session = stand_in(store, address)?;
    Some((peer(me, address, &session.name), session))
}

/// Put `env` into the thread its target address names: the receipt, and whether it was kept.
pub(super) fn push(store: &Store, env: &Envelope) -> (Receipt, bool) {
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

#[cfg(test)]
mod tests {
    use super::super::{local_identity, send_reply, send_text};
    use super::*;

    fn state_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rk-return-{tag}-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn thread(store: &Store, session_id: &str, scope: Scope) -> OwnedThread {
        let ask = Registration {
            app: "app",
            session_id,
            name: "Thread",
            scope,
            ttl: None,
        };
        register(store, &ask).unwrap()
    }

    fn chat() -> Caller {
        Caller {
            id: "outside-chat".to_string(),
            name: "Outside".to_string(),
            reply_socket: None,
            detected: false,
        }
    }

    #[test]
    fn a_reply_lands_only_in_its_thread_and_a_repeat_is_ignored() {
        let dir = state_dir("reply");
        let store = Store::new(&dir);
        let me = local_identity(&store).unwrap();
        let one = thread(&store, "one", Scope::Hidden);
        let two = thread(&store, "two", Scope::Hidden);

        let sent = send_reply(&store, &me, &chat(), &me.alias, &one.address, "done").unwrap();
        assert_eq!(sent.status, "delivered", "{}", sent.detail);
        let again = Store::new(&dir);
        assert_eq!(again.read_inbox(&one.inbox_key()).len(), 1);
        assert!(again.read_inbox(&two.inbox_key()).is_empty());

        let env = again.read_inbox(&one.inbox_key())[0].env.clone();
        let replay = super::super::deliver_local_via(
            &again,
            &stand_in(&again, &one.address).unwrap(),
            &env,
            None,
        );
        assert!(replay.detail.contains("not delivered again"), "{replay:?}");
        assert_eq!(again.read_inbox(&one.inbox_key()).len(), 1);
        // The trace writer keeps its database open for the thread; Windows then refuses the delete.
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn revoked_expired_and_wrong_addresses_are_refused_with_the_reason() {
        let dir = state_dir("refused");
        let store = Store::new(&dir);
        let me = local_identity(&store).unwrap();
        let old = thread(&store, "one", Scope::Hidden);
        assert!(revoke(&store, "app", "one").unwrap());
        let new = thread(&store, "one", Scope::Hidden);
        assert_ne!(old.address, new.address);
        let short = register(
            &store,
            &Registration {
                app: "app",
                session_id: "two",
                name: "Thread",
                scope: Scope::Hidden,
                ttl: Some(Duration::ZERO),
            },
        )
        .unwrap();

        for (address, why) in [
            (old.address.as_str(), "revoked"),
            (short.address.as_str(), "expired"),
            ("return-00", "no such return address"),
        ] {
            let sent = send_text(&store, &me, &chat(), address, "late").unwrap();
            assert_eq!(sent.status, "refused", "{}", sent.detail);
            assert!(sent.detail.contains(why), "{}", sent.detail);
        }
        assert!(store.read_inbox(&new.inbox_key()).is_empty());
        assert!(store.read_inbox(&short.inbox_key()).is_empty());
        // The trace writer keeps its database open for the thread; Windows then refuses the delete.
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_scope_limits_who_is_shown_a_thread() {
        let dir = state_dir("scope");
        let store = Store::new(&dir);
        let me = local_identity(&store).unwrap();
        thread(&store, "hidden", Scope::Hidden);
        thread(&store, "computer", Scope::Computer);
        thread(&store, "linked", Scope::Linked);
        thread(&store, "one", Scope::Chats(vec!["a".to_string()]));

        assert_eq!(listed(&store, &me, None).len(), 1);
        assert_eq!(listed(&store, &me, Some("b")).len(), 2);
        assert_eq!(listed(&store, &me, Some("a")).len(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
