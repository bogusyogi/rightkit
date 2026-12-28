//! The chats of this computer as a paired phone reaches them: the chat part of
//! `rightkit_device_link_core::phone_service::PhoneHost`. The list is cached and built once at a
//! time, reading passes the owner's selection, redaction and a newest-first byte budget, and a
//! send or a typed message answers with a receipt.

use std::time::Duration;

use rightkit_chat_bridge::chat::read::{ReadError, Turn, locate, read_turns};
use rightkit_chat_bridge::chat::store::Store;
use rightkit_chat_bridge::chat::{self, ChatError};
use rightkit_chat_bridge::claude_chats;
use rightkit_device_link_core::phone_service::{
    Caller, ChatTarget as Target, LIST_MAX, PhoneError, READ_BYTES_MAX,
};
use rightkit_device_link_core::phone_typing::Job;
use serde_json::{Value, json};

use super::chat::{Newest, newest_within};
use super::settings::Settings;

const LIST_CACHE: Duration = Duration::from_secs(5);

/// What the host names and supplies.
#[derive(Clone, Copy, Debug)]
pub struct PhoneChat {
    /// The app's name in messages.
    pub app: &'static str,
    /// The names of this computer's Claude accounts, sent with the list.
    pub claude_names: fn() -> Value,
}

impl PhoneChat {
    fn open(&self) -> Result<(Store, chat::Identity), PhoneError> {
        let store = Store::open_default().map_err(|e| {
            PhoneError::retry(
                "chat_unavailable",
                format!("could not open {}'s chat store: {}", self.app, e.kind()),
            )
        })?;
        let me = chat::local_identity(&store)
            .map_err(|e| PhoneError::retry("chat_unavailable", e.to_string()))?;
        Ok((store, me))
    }

    fn open_on(&self) -> Result<(Store, chat::Identity), PhoneError> {
        let (store, me) = self.open()?;
        if !store.chat_enabled() {
            return Err(PhoneError::new(
                "chat_off",
                format!("Chat is off on {}", me.alias),
            ));
        }
        Ok((store, me))
    }

    pub fn computer(&self) -> Result<String, PhoneError> {
        self.open().map(|(_, me)| me.alias)
    }

    pub fn label(&self, text: &str, max: usize) -> String {
        chat::envelope::plain_label(text, max)
    }

    fn parse(chat: &str) -> Result<(Option<&str>, &str), PhoneError> {
        match super::chat::parse(chat) {
            Ok((Some(_), "")) | Err(_) => Err(PhoneError::new(
                "not_local",
                "a phone reaches this computer's chats only (<kind>:<id>)",
            )),
            Ok(split) => Ok(split),
        }
    }

    fn rows(store: &Store, me: &chat::Identity) -> Vec<Value> {
        use std::sync::Mutex;
        use std::time::Instant;
        type Cached = Option<(Instant, String, Vec<Value>)>;
        static CACHE: Mutex<Cached> = Mutex::new(None);
        static FLIGHT: Mutex<()> = Mutex::new(());
        let key = format!("{}|{}", store.root().display(), me.alias);
        let cached = || -> Option<Vec<Value>> {
            let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            let (at, cached_key, rows) = cache.as_ref()?;
            (*cached_key == key && at.elapsed() < LIST_CACHE).then(|| rows.clone())
        };
        if let Some(rows) = cached() {
            return rows;
        }
        let _flight = FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rows) = cached() {
            return rows;
        }
        let mut peers: Vec<_> = chat::local_peers(store, me)
            .into_iter()
            .filter(|peer| peer.local)
            .collect();
        peers.sort_by(|a, b| {
            b.updated_ms
                .cmp(&a.updated_ms)
                .then_with(|| a.session.cmp(&b.session))
        });
        let rows: Vec<Value> = peers
            .iter()
            .map(|peer| {
                let folder = std::path::Path::new(&peer.cwd)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                json!({
                    "chat": format!("{}:{}", peer.kind, peer.session),
                    "name": crate::redact::redact(&peer.name).0,
                    "account": peer.account,
                    "kind": peer.kind,
                    "state": peer.status,
                    "liveness": peer.liveness,
                    "updatedMs": peer.updated_ms,
                    "folder": crate::redact::redact(&folder).0,
                })
            })
            .collect();
        *CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((Instant::now(), key, rows.clone()));
        rows
    }

    pub fn list(&self, offset: usize, limit: usize) -> Result<Value, PhoneError> {
        let (store, me) = self.open_on()?;
        let all = Self::rows(&store, &me);
        let total = all.len();
        let page: Vec<Value> = all
            .into_iter()
            .skip(offset)
            .take(limit.min(LIST_MAX))
            .collect();
        let returned = page.len();
        Ok(json!({
            "computer": me.alias,
            "chats": page,
            "returned": returned,
            "total": total,
            "offset": offset,
            "more": offset + returned < total,
            "claudeAccounts": (self.claude_names)(),
        }))
    }

    pub fn read(
        &self,
        chat: &str,
        limit: usize,
        since_ms: Option<u64>,
        all: bool,
    ) -> Result<Value, PhoneError> {
        let (_store, me) = self.open_on()?;
        let (kind, id) = Self::parse(chat)?;
        let selection = (!all).then(Settings::load);
        let off = || {
            PhoneError::new(
                "chat_read_off",
                format!("chat reading is off for this chat on {}", me.alias),
            )
        };
        if let Some(settings) = &selection
            && !super::chat::selected(settings, kind, id)
        {
            return Err(off());
        }
        let map_err = |e: ReadError| match e {
            ReadError::Invalid(why) => PhoneError::invalid(why),
            ReadError::NotFound => PhoneError::new("not_found", "no transcript for that chat here"),
            ReadError::Failed(why) => PhoneError::retry("read_failed", why),
        };
        let (found_kind, path) = locate(kind, id).map_err(map_err)?;
        if let Some(settings) = &selection
            && !super::chat::selected(settings, Some(found_kind.as_str()), id)
        {
            return Err(off());
        }
        let read = read_turns(&found_kind, &path, limit).map_err(map_err)?;
        let first_ms = read.turns.first().and_then(|t| t.ts_ms);
        let gap = since_ms.is_some_and(|since| {
            first_ms.is_none_or(|first| first > since)
                && (read.turns.len() >= limit || read.scan_cut)
        });
        let window: Vec<&Turn> = read
            .turns
            .iter()
            .filter(|t| since_ms.is_none_or(|since| t.ts_ms.is_none_or(|ms| ms >= since)))
            .collect();

        let Newest {
            mut kept,
            redactions,
            truncated,
            ..
        } = newest_within(&window, READ_BYTES_MAX, |turn, text, cut| {
            json!({
                "role": turn.role.as_str(),
                "ts": turn.ts,
                "tsMs": turn.ts_ms,
                "text": text,
                "truncated": cut,
            })
        });
        kept.reverse();
        let returned = kept.len();
        let mut answer = json!({
            "computer": me.alias,
            "chat": format!("{}:{}", found_kind, id),
            "kind": read.kind,
            "turns": kept,
            "returned": returned,
            "truncated": truncated || read.scan_cut || window.len() > returned,
            "redactions": redactions,
        });
        if let Some(since) = since_ms {
            answer["sinceMs"] = json!(since);
            answer["gap"] = json!(gap || window.len() > returned);
        }
        Ok(answer)
    }

    pub fn lookup(&self, chat: &str) -> Result<Target, PhoneError> {
        let (store, me) = self.open_on()?;
        let (kind, id) = Self::parse(chat)?;
        let peers = chat::local_peers(&store, &me);
        let listed = peers
            .iter()
            .filter(|p| p.local)
            .map(|p| (p.kind.as_str(), p.session.as_str(), p.name.as_str()));
        exact_target(listed, kind, id)
    }

    pub fn typing_job(&self, to: &str, name: &str, text: &str) -> Result<Job, String> {
        let (kind, id) = to
            .split_once(':')
            .ok_or_else(|| "the chat is not named by kind".to_string())?;
        if kind != "claude" {
            return Err(format!(
                "typing into {kind} chats is not supported, only Claude Desktop chats"
            ));
        }
        let store = Store::open_default()
            .map_err(|_| format!("{}'s chat store could not be opened", self.app))?;
        let session = chat::roster::local_sessions(&store)
            .into_iter()
            .find(|s| s.kind == "claude" && s.id == id)
            .ok_or_else(|| "the chat is not listed on this computer".to_string())?;
        if session.entrypoint.as_deref() != Some("claude-desktop") {
            return Err(
                "this chat is not in Claude Desktop (a terminal chat has no composer to type into)"
                    .to_string(),
            );
        }
        if session.raw["desktopWakeable"].as_bool() == Some(false) {
            return Err("this chat is in another Claude Desktop profile".to_string());
        }
        let host = session.raw["hostSessionId"]
            .as_str()
            .ok_or_else(|| "Claude Desktop has no record id for this chat".to_string())?;
        let url = claude_chats::deep_link(host)
            .ok_or_else(|| "Claude Desktop's record id for this chat is not usable".to_string())?;
        let record_file = claude_chats::record_file(host)
            .ok_or_else(|| "Claude Desktop's record of this chat was not found".to_string())?;
        Ok(Job {
            app: "claude".to_string(),
            url,
            name: name.to_string(),
            record_file: record_file.to_string_lossy().into_owned(),
            text: text.to_string(),
        })
    }

    pub fn typed_receipt(&self, to: &str) -> Value {
        json!({
            "msgId": format!("typed-{}", chat::envelope::now_ms()),
            "state": "delivered",
            "detail": "Typed into the chat as your own message.",
            "chat": to,
            "computer": self.computer().unwrap_or_default(),
            "typed": true,
        })
    }

    pub fn unknown_receipt(&self, to: &str, why: &str) -> Value {
        json!({
            "msgId": format!("typed-{}", chat::envelope::now_ms()),
            "state": "unknown",
            "detail": format!("It may have been typed into the chat: {why}. Check the chat before sending it again."),
            "chat": to,
            "computer": self.computer().unwrap_or_default(),
            "typed": false,
        })
    }

    pub fn send(&self, caller: &Caller, to: &str, text: &str) -> Result<Value, PhoneError> {
        let (store, me) = self.open_on()?;
        let label = self.label(&caller.name, 40);
        let label = if label.is_empty() {
            "Phone".to_string()
        } else {
            label
        };
        let from = chat::Caller {
            id: chat::CLI_CALLER_ID.to_string(),
            name: format!("{label} (phone)"),
            reply_socket: None,
            detected: false,
        };
        match chat::send_text(&store, &me, &from, to, text) {
            Ok(outcome) => Ok(json!({
                "msgId": outcome.msg_id,
                "state": outcome.status,
                "detail": outcome.detail,
                "chat": to,
                "computer": me.alias,
            })),
            Err(ChatError::NotFound(why)) => Err(PhoneError::new("not_found", why)),
            Err(ChatError::Invalid(why)) => Err(PhoneError::invalid(why)),
            Err(e @ ChatError::Ambiguous { .. }) => Err(PhoneError::invalid(e.to_string())),
            Err(ChatError::Unsupported(why)) => Err(PhoneError::new("unsupported", why)),
            Err(other) => Err(PhoneError::new("send_failed", other.to_string())),
        }
    }
}

/// The one chat of this computer a phone named, out of `listed` (kind, session, name). An id
/// that two kinds hold is refused rather than sent to either.
fn exact_target<'a>(
    listed: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
    kind: Option<&str>,
    id: &str,
) -> Result<Target, PhoneError> {
    let mut found =
        listed.filter(|(k, session, _)| *session == id && kind.is_none_or(|want| *k == want));
    match (found.next(), found.next(), kind) {
        (Some((kind, session, _)), Some((other, ..)), _) if kind != other => {
            Err(PhoneError::invalid(format!(
                "more than one kind of chat has the id {session}; name it <kind>:<id>"
            )))
        }
        (Some((kind, session, name)), _, _) => Ok(Target {
            to: format!("{kind}:{session}"),
            name: name.to_string(),
        }),
        (None, _, Some(kind)) => Ok(Target {
            to: format!("{kind}:{id}"),
            name: id.to_string(),
        }),
        (None, _, None) => Err(PhoneError::new(
            "not_found",
            "no chat on this computer has that id",
        )),
    }
}

/// The stand-in for [`PhoneChat`] in a build without chat: every chat request is refused as not
/// built.
#[derive(Clone, Copy, Debug)]
pub struct NoChat {
    /// The app's name in messages.
    pub app: &'static str,
}

impl NoChat {
    fn why(&self) -> String {
        format!("this build of {} has no chat support", self.app)
    }

    fn not_built(&self) -> PhoneError {
        PhoneError::new("not_built", self.why())
    }

    pub fn computer(&self) -> Result<String, PhoneError> {
        Err(self.not_built())
    }

    /// Letters, digits and spaces only, at most `max` characters.
    pub fn label(&self, text: &str, max: usize) -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric() || *c == ' ')
            .take(max)
            .collect()
    }

    pub fn list(&self, _offset: usize, _limit: usize) -> Result<Value, PhoneError> {
        Err(self.not_built())
    }

    pub fn read(
        &self,
        _chat: &str,
        _limit: usize,
        _since_ms: Option<u64>,
        _all: bool,
    ) -> Result<Value, PhoneError> {
        Err(self.not_built())
    }

    pub fn lookup(&self, _chat: &str) -> Result<Target, PhoneError> {
        Err(self.not_built())
    }

    pub fn typing_job(&self, _to: &str, _name: &str, _text: &str) -> Result<Job, String> {
        Err(self.why())
    }

    pub fn typed_receipt(&self, _to: &str) -> Value {
        Value::Null
    }

    pub fn unknown_receipt(&self, _to: &str, _why: &str) -> Value {
        Value::Null
    }

    pub fn send(&self, _caller: &Caller, _to: &str, _text: &str) -> Result<Value, PhoneError> {
        Err(self.not_built())
    }
}

#[cfg(test)]
mod tests {
    use super::exact_target;

    #[test]
    fn a_phone_send_reaches_exactly_the_named_chat_or_nothing() {
        let listed = [
            ("claude", "a", "first"),
            ("claude", "b", "second"),
            ("codex", "b", "third"),
        ];
        let target = |kind, id| exact_target(listed.into_iter(), kind, id);
        assert_eq!(target(None, "a").expect("one").to, "claude:a");
        assert_eq!(target(Some("codex"), "b").expect("named").name, "third");
        assert!(target(None, "b").is_err());
        assert!(target(None, "c").is_err());
    }
}
