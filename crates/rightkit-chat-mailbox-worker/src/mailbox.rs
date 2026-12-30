//! The mailbox itself: one Durable Object that holds the messages and every connection.

use std::cell::RefCell;
use std::time::Duration;

use rightkit_chat_mailbox::protocol::{
    is_id, Envelope, FromClient, FromMailbox, Reason, State as MessageState, Who, MAX_FRAME_BYTES,
};
use rightkit_circle_key::{Checker, Signed};
use serde::{Deserialize, Serialize};
use worker::{
    durable_object, Date, DurableObject, Env, Error, Request, Response, ResponseBuilder, Result,
    SqlStorageValue, State, WebSocket, WebSocketIncomingMessage, WebSocketPair,
};

use crate::circle::{chain_digest, Circle, FixedList, Member};
use crate::limits::Limits;

const MAX_SOCKETS: usize = 256;
const MAX_WAITING: usize = 32;
const SIGN_IN_SECS: u64 = 10;
const POLICY: u16 = 1008;

/// What the runtime keeps with a connection while the object sleeps.
#[derive(Clone, Serialize, Deserialize)]
struct Seat {
    host: String,
    since: u64,
    /// Unanswered until the party signs in; one try.
    nonce: Option<String>,
    member: Option<Member>,
}

#[derive(Deserialize)]
struct Row {
    digest: String,
    state: String,
    why: Option<String>,
}

#[derive(Deserialize)]
struct Gone {
    id: String,
    value: i64,
}

#[derive(Deserialize)]
struct Held {
    envelope: String,
}

#[derive(Deserialize)]
struct Done {
    id: String,
    state: String,
    why: Option<String>,
}

#[derive(Deserialize)]
struct Count {
    n: i64,
    bytes: i64,
}

#[derive(Deserialize)]
struct One {
    value: i64,
}

#[derive(Deserialize)]
struct Text {
    value: String,
}

#[durable_object]
pub struct Mailbox {
    state: State,
    circle: Option<FixedList>,
    limits: Limits,
    checker: RefCell<Checker>,
}

fn now() -> u64 {
    Date::now().as_millis() / 1000
}

fn seat(socket: &WebSocket) -> Option<Seat> {
    socket.deserialize_attachment().ok().flatten()
}

fn close(socket: &WebSocket, reason: &str) {
    let _ = socket.close(Some(POLICY), Some(reason));
}

fn say(socket: &WebSocket, message: &FromMailbox) -> bool {
    serde_json::to_string(message).is_ok_and(|text| socket.send_with_str(text).is_ok())
}

fn refuse(socket: &WebSocket, reason: Reason, id: Option<&str>, retry_after_secs: Option<u64>) {
    say(
        socket,
        &FromMailbox::Refused {
            reason,
            id: id.map(str::to_owned),
            retry_after_secs,
        },
    );
}

fn reason_of(why: Option<&str>) -> Option<Reason> {
    why.and_then(|why| serde_json::from_value(serde_json::Value::String(why.to_owned())).ok())
}

fn state_of(text: &str) -> MessageState {
    match text {
        "held" => MessageState::Held,
        "delivered" => MessageState::Delivered,
        "expired" => MessageState::Expired,
        "refused" => MessageState::Refused,
        _ => MessageState::Unknown,
    }
}

impl DurableObject for Mailbox {
    fn new(state: State, env: Env) -> Self {
        let var = |name: &str| env.var(name).ok().map(|v| v.to_string());
        let circle = var("CIRCLE").and_then(|text| FixedList::parse(&text));
        let owners = circle.as_ref().map(|c| c.owners()).unwrap_or_default();
        let mailbox = Mailbox {
            state,
            circle,
            limits: Limits::from_settings(var),
            checker: RefCell::new(Checker::new(owners)),
        };
        mailbox.restore().expect("the mailbox's storage opens");
        mailbox
    }

    async fn fetch(&self, request: Request) -> Result<Response> {
        let sockets = self.state.get_websockets();
        let waiting = sockets
            .iter()
            .filter(|s| !seat(s).is_some_and(|seat| seat.member.is_some()))
            .count();
        if sockets.len() >= MAX_SOCKETS || waiting >= MAX_WAITING {
            return Response::error("busy", 503);
        }
        let url = request.url()?;
        let host = match (url.host_str().unwrap_or_default(), url.port()) {
            (host, Some(port)) => format!("{host}:{port}"),
            (host, None) => host.to_owned(),
        };
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| Error::RustError(e.to_string()))?;
        let nonce = hex::encode(nonce);
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        pair.server.serialize_attachment(Seat {
            host,
            since: now(),
            nonce: Some(nonce.clone()),
            member: None,
        })?;
        say(&pair.server, &FromMailbox::Challenge { nonce });
        self.schedule().await?;
        Ok(ResponseBuilder::new()
            .with_status(101)
            .with_websocket(pair.client)
            .empty())
    }

    async fn alarm(&self) -> Result<Response> {
        let now = now();
        self.expire(now)?;
        for socket in self.state.get_websockets() {
            self.close_if_refused(&socket, now);
        }
        self.schedule().await?;
        Response::empty()
    }

    async fn websocket_message(
        &self,
        socket: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        let WebSocketIncomingMessage::String(text) = message else {
            close(&socket, "invalid frame");
            return Ok(());
        };
        let parsed = (text.len() <= MAX_FRAME_BYTES)
            .then(|| serde_json::from_str::<FromClient>(&text).ok())
            .flatten();
        let (Some(message), Some(seat)) = (parsed, seat(&socket)) else {
            close(&socket, "invalid frame");
            return Ok(());
        };
        let Some(member) = seat.member.clone() else {
            if let FromClient::Hello { who, signature } = message {
                self.sign_in(&socket, seat, &who, &signature)?;
                return self.schedule().await;
            }
            close(&socket, "sign in first");
            return Ok(());
        };
        if self.close_if_refused(&socket, now()) {
            return Ok(());
        }
        match message {
            FromClient::Hello { .. } => close(&socket, "already signed in"),
            FromClient::Send { envelope } => self.accept(&socket, &member, &envelope)?,
            FromClient::Confirm { from, id } => self.confirm(&socket, &member, &from, &id)?,
            FromClient::Status { id } => self.status(&socket, &member, &id)?,
            FromClient::Removals { list } => self.remove(&socket, &list)?,
            FromClient::Reject { from, id, reason } => {
                self.reject(&socket, &member, &from, &id, reason)?
            }
        }
        self.schedule().await
    }

    async fn websocket_close(&self, _: WebSocket, _: usize, _: String, _: bool) -> Result<()> {
        Ok(())
    }

    async fn websocket_error(&self, _: WebSocket, _: Error) -> Result<()> {
        Ok(())
    }
}

impl Mailbox {
    fn run(&self, query: &str, values: Vec<SqlStorageValue>) -> Result<worker::SqlCursor> {
        self.state.storage().sql().exec(query, values)
    }

    fn rows<T: serde::de::DeserializeOwned>(
        &self,
        query: &str,
        values: Vec<SqlStorageValue>,
    ) -> Result<Vec<T>> {
        self.run(query, values)?.to_array()
    }

    fn restore(&self) -> Result<()> {
        self.run(
            "CREATE TABLE IF NOT EXISTS messages (seq INTEGER PRIMARY KEY AUTOINCREMENT, sender TEXT NOT NULL, \
             id TEXT NOT NULL, receiver TEXT NOT NULL, quota TEXT NOT NULL, digest TEXT NOT NULL, envelope TEXT, bytes INTEGER NOT NULL, \
             state TEXT NOT NULL, why TEXT, at INTEGER NOT NULL, told INTEGER NOT NULL DEFAULT 0, UNIQUE (sender, id))",
            vec![],
        )?;
        self.run(
            "CREATE TABLE IF NOT EXISTS rate (quota TEXT PRIMARY KEY, minute INTEGER NOT NULL, n INTEGER NOT NULL)",
            vec![],
        )?;
        self.run(
            "CREATE TABLE IF NOT EXISTS sessions (address TEXT PRIMARY KEY, expires_at INTEGER NOT NULL)",
            vec![],
        )?;
        self.run(
            "CREATE TABLE IF NOT EXISTS removed (id TEXT PRIMARY KEY, until INTEGER NOT NULL)",
            vec![],
        )?;
        self.run(
            "CREATE TABLE IF NOT EXISTS removal_lists (n INTEGER PRIMARY KEY, value TEXT NOT NULL)",
            vec![],
        )?;
        let removed: Vec<Gone> = self.rows("SELECT id, until AS value FROM removed", vec![])?;
        let lists: Vec<Text> = self.rows("SELECT value FROM removal_lists ORDER BY n", vec![])?;
        let mut checker = self.checker.borrow_mut();
        // The ids count even when the computer that signed for them has left the circle.
        checker.restore(
            &removed
                .into_iter()
                .map(|g| (g.id, g.value as u64))
                .collect(),
        );
        for row in lists {
            if let Ok(list) = serde_json::from_str::<Signed>(&row.value) {
                let _ = checker.apply_removals(&list);
            }
        }
        Ok(())
    }

    /// Keeps the union and the signed lists that prove it.
    fn save_removals(&self) -> Result<()> {
        let checker = self.checker.borrow();
        for (id, until) in checker.removed() {
            self.run(
                "INSERT INTO removed (id, until) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET until = ?2",
                vec![id.as_str().into(), (*until as i64).into()],
            )?;
        }
        self.run("DELETE FROM removal_lists", vec![])?;
        for list in checker.removals() {
            self.run(
                "INSERT INTO removal_lists (value) VALUES (?)",
                vec![serde_json::to_string(list)?.into()],
            )?;
        }
        Ok(())
    }

    fn sign_in(&self, socket: &WebSocket, seat: Seat, who: &Who, signature: &str) -> Result<()> {
        let admitted = match (&self.circle, &seat.nonce) {
            (Some(circle), Some(nonce)) => circle.admit(
                who,
                &seat.host,
                nonce,
                signature,
                &self.checker.borrow(),
                now(),
            ),
            _ => Err(Reason::NotAdmitted),
        };
        let member = match admitted {
            Ok(member) => member,
            Err(reason) => {
                socket.serialize_attachment(Seat {
                    nonce: None,
                    ..seat
                })?;
                refuse(socket, reason, None, None);
                close(socket, "refused");
                return Ok(());
            }
        };
        if let Some(end) = member.expires_at.filter(|_| member.cloud) {
            self.run(
                "INSERT INTO sessions (address, expires_at) VALUES (?1, ?2) \
                 ON CONFLICT(address) DO UPDATE SET expires_at = MAX(expires_at, ?2)",
                vec![member.address.as_str().into(), (end as i64).into()],
            )?;
        }
        for other in self.connected(&member.address) {
            close(&other, "replaced by a newer connection");
        }
        socket.serialize_attachment(Seat {
            nonce: None,
            member: Some(member.clone()),
            ..seat
        })?;
        say(
            socket,
            &FromMailbox::Welcome {
                address: member.address.clone(),
            },
        );
        if !member.cloud {
            self.send_removals(socket);
        }
        self.catch_up(socket, &member.address)
    }

    fn send_removals(&self, socket: &WebSocket) {
        for list in self.checker.borrow().removals() {
            say(socket, &FromMailbox::Removals { list: list.clone() });
        }
    }

    /// Drops what a removed key left here, and says so to whoever sent it.
    fn drop_removed(&self) -> Result<()> {
        let now = now() as i64;
        let ids: Vec<String> = self.checker.borrow().removed().keys().cloned().collect();
        for id in ids {
            let dropped: Vec<Dead> = self.rows(
                "UPDATE messages SET state = 'refused', why = 'removed', envelope = NULL, bytes = 0, at = ?1 \
                 WHERE state = 'held' AND (sender = ?2 OR quota = ?2) RETURNING sender, id",
                vec![now.into(), id.into()],
            )?;
            for row in dropped {
                if let Some(sender) = self.connected(&row.sender).first() {
                    self.tell(
                        sender,
                        &row.sender,
                        &row.id,
                        MessageState::Refused,
                        Some(Reason::Removed),
                    )?;
                }
            }
        }
        Ok(())
    }

    /// What waited for this party: the messages to it, then the receipts for what it sent.
    fn catch_up(&self, socket: &WebSocket, address: &str) -> Result<()> {
        let held: Vec<Held> = self.rows(
            "SELECT envelope FROM messages WHERE receiver = ? AND state = 'held' ORDER BY seq",
            vec![address.into()],
        )?;
        for row in held {
            if let Ok(envelope) = serde_json::from_str::<Envelope>(&row.envelope) {
                say(
                    socket,
                    &FromMailbox::Deliver {
                        envelope: Box::new(envelope),
                    },
                );
            }
        }
        let done: Vec<Done> = self.rows(
            "SELECT id, state, why FROM messages WHERE sender = ? AND state != 'held' AND told = 0 ORDER BY seq",
            vec![address.into()],
        )?;
        for row in done {
            self.tell(
                socket,
                address,
                &row.id,
                state_of(&row.state),
                reason_of(row.why.as_deref()),
            )?;
        }
        Ok(())
    }

    fn tell(
        &self,
        socket: &WebSocket,
        sender: &str,
        id: &str,
        state: MessageState,
        reason: Option<Reason>,
    ) -> Result<()> {
        if say(
            socket,
            &FromMailbox::Receipt {
                id: id.to_owned(),
                state,
                reason,
            },
        ) {
            self.run(
                "UPDATE messages SET told = 1 WHERE sender = ? AND id = ?",
                vec![sender.into(), id.into()],
            )?;
        }
        Ok(())
    }

    fn connected(&self, address: &str) -> Vec<WebSocket> {
        self.state
            .get_websockets()
            .into_iter()
            .filter(|socket| {
                seat(socket)
                    .and_then(|seat| seat.member)
                    .is_some_and(|member| member.address == address)
            })
            .collect()
    }

    fn accept(&self, socket: &WebSocket, member: &Member, envelope: &Envelope) -> Result<()> {
        let id = envelope.id.as_str();
        let sender_key = hex::decode(&member.sign_key)
            .ok()
            .and_then(|key| <[u8; 32]>::try_from(key).ok());
        let chain_matches = envelope.chain.as_ref().map(chain_digest) == member.chain_digest;
        let good = envelope.from == member.address
            && chain_matches
            && sender_key.is_some_and(|key| envelope.is_well_formed(&key));
        if !good {
            refuse(socket, Reason::Malformed, Some(id), None);
            return Ok(());
        }
        let sender = member.address.as_str();
        let digest = envelope.digest();
        let known: Vec<Row> = self.rows(
            "SELECT digest, state, why FROM messages WHERE sender = ? AND id = ?",
            vec![sender.into(), id.into()],
        )?;
        if let Some(row) = known.first() {
            if row.digest == digest {
                say(
                    socket,
                    &FromMailbox::Receipt {
                        id: id.to_owned(),
                        state: state_of(&row.state),
                        reason: reason_of(row.why.as_deref()),
                    },
                );
            } else {
                refuse(socket, Reason::IdTaken, Some(id), None);
            }
            return Ok(());
        }
        let text = serde_json::to_string(envelope)?;
        let bytes = text.len() as i64;
        let now = now();
        // Every session of a cloud key counts against that key: a holder can make as many sessions as it likes.
        let quota = member.grant.as_deref().unwrap_or(sender);
        if !self.knows(&envelope.to, now)? {
            refuse(socket, Reason::UnknownReceiver, Some(id), None);
            return Ok(());
        }
        if let Some(wait) = self.over_rate(quota, now)? {
            refuse(socket, Reason::TooFast, Some(id), Some(wait));
            return Ok(());
        }
        if self.is_full(quota, bytes)? {
            refuse(socket, Reason::Full, Some(id), None);
            return Ok(());
        }
        self.run(
            "INSERT INTO messages (sender, id, receiver, quota, digest, envelope, bytes, state, at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 'held', ?)",
            vec![
                sender.into(),
                id.into(),
                envelope.to.as_str().into(),
                quota.into(),
                digest.into(),
                text.into(),
                bytes.into(),
                (now as i64).into(),
            ],
        )?;
        say(
            socket,
            &FromMailbox::Receipt {
                id: id.to_owned(),
                state: MessageState::Held,
                reason: None,
            },
        );
        for receiver in self.connected(&envelope.to) {
            say(
                &receiver,
                &FromMailbox::Deliver {
                    envelope: Box::new(envelope.clone()),
                },
            );
        }
        Ok(())
    }

    /// A computer of the circle, or a session that signed in and has not ended.
    fn knows(&self, address: &str, now: u64) -> Result<bool> {
        if self.checker.borrow().is_removed(address) {
            return Ok(false);
        }
        if self.circle.as_ref().is_some_and(|c| c.is_computer(address)) {
            return Ok(true);
        }
        let rows: Vec<One> = self.rows(
            "SELECT expires_at AS value FROM sessions WHERE address = ?",
            vec![address.into()],
        )?;
        Ok(rows.first().is_some_and(|row| row.value > now as i64))
    }

    /// Counts a new message against the sender's minute. `Some(seconds)` when it is over.
    fn over_rate(&self, quota: &str, now: u64) -> Result<Option<u64>> {
        let minute = (now / 60) as i64;
        let rows: Vec<One> = self.rows(
            "SELECT n AS value FROM rate WHERE quota = ? AND minute = ?",
            vec![quota.into(), minute.into()],
        )?;
        let used = rows.first().map_or(0, |row| row.value);
        if used >= self.limits.per_minute {
            return Ok(Some(60 - now % 60));
        }
        self.run(
            "INSERT INTO rate (quota, minute, n) VALUES (?1, ?2, ?3) \
             ON CONFLICT(quota) DO UPDATE SET minute = ?2, n = ?3",
            vec![quota.into(), minute.into(), (used + 1).into()],
        )?;
        Ok(None)
    }

    fn is_full(&self, quota: &str, bytes: i64) -> Result<bool> {
        let count = |query: &str, values: Vec<SqlStorageValue>| -> Result<Count> {
            let mut rows: Vec<Count> = self.rows(query, values)?;
            rows.pop()
                .ok_or_else(|| Error::RustError("no count".into()))
        };
        let held = count(
            "SELECT COUNT(*) AS n, COALESCE(SUM(bytes), 0) AS bytes FROM messages WHERE quota = ? AND state = 'held'",
            vec![quota.into()],
        )?;
        let records = count(
            "SELECT COUNT(*) AS n, 0 AS bytes FROM messages WHERE quota = ?",
            vec![quota.into()],
        )?;
        let all = count(
            "SELECT COUNT(*) AS n, COALESCE(SUM(bytes), 0) AS bytes FROM messages WHERE state = 'held'",
            vec![],
        )?;
        Ok(held.n >= self.limits.held_per_sender
            || held.bytes + bytes > self.limits.held_bytes_per_sender
            || records.n >= self.limits.records_per_sender
            || all.bytes + bytes > self.limits.held_bytes)
    }

    fn confirm(&self, socket: &WebSocket, member: &Member, from: &str, id: &str) -> Result<()> {
        let rows: Vec<Text> = self.rows(
            "SELECT state AS value FROM messages WHERE sender = ? AND id = ? AND receiver = ?",
            vec![from.into(), id.into(), member.address.as_str().into()],
        )?;
        let Some(row) = rows.first() else {
            refuse(socket, Reason::NotYours, Some(id), None);
            return Ok(());
        };
        if row.value != "held" {
            return Ok(());
        }
        self.run(
            "UPDATE messages SET state = 'delivered', envelope = NULL, bytes = 0, at = ? WHERE sender = ? AND id = ?",
            vec![(now() as i64).into(), from.into(), id.into()],
        )?;
        if let Some(sender) = self.connected(from).first() {
            self.tell(sender, from, id, MessageState::Delivered, None)?;
        }
        Ok(())
    }

    /// The receiver will never be able to take it, so it is dropped and the sender told why.
    fn reject(
        &self,
        socket: &WebSocket,
        member: &Member,
        from: &str,
        id: &str,
        reason: Reason,
    ) -> Result<()> {
        if !matches!(
            reason,
            Reason::BadSignature | Reason::UnknownSender | Reason::DoesNotOpen | Reason::Removed
        ) {
            refuse(socket, Reason::Malformed, Some(id), None);
            return Ok(());
        }
        let rows: Vec<Text> = self.rows(
            "SELECT state AS value FROM messages WHERE sender = ? AND id = ? AND receiver = ?",
            vec![from.into(), id.into(), member.address.as_str().into()],
        )?;
        let Some(row) = rows.first() else {
            refuse(socket, Reason::NotYours, Some(id), None);
            return Ok(());
        };
        if row.value != "held" {
            return Ok(());
        }
        let why = serde_json::to_value(reason)?;
        self.run(
            "UPDATE messages SET state = 'refused', why = ?, envelope = NULL, bytes = 0, at = ? \
             WHERE sender = ? AND id = ?",
            vec![
                why.as_str().unwrap_or_default().into(),
                (now() as i64).into(),
                from.into(),
                id.into(),
            ],
        )?;
        if let Some(sender) = self.connected(from).first() {
            self.tell(sender, from, id, MessageState::Refused, Some(reason))?;
        }
        Ok(())
    }

    fn status(&self, socket: &WebSocket, member: &Member, id: &str) -> Result<()> {
        if !is_id(id) {
            close(socket, "invalid frame");
            return Ok(());
        }
        let rows: Vec<Row> = self.rows(
            "SELECT digest, state, why FROM messages WHERE sender = ? AND id = ?",
            vec![member.address.as_str().into(), id.into()],
        )?;
        say(
            socket,
            &FromMailbox::Receipt {
                id: id.to_owned(),
                state: rows
                    .first()
                    .map_or(MessageState::Unknown, |row| state_of(&row.state)),
                reason: rows.first().and_then(|row| reason_of(row.why.as_deref())),
            },
        );
        Ok(())
    }

    fn remove(&self, socket: &WebSocket, list: &Signed) -> Result<()> {
        let applied = self.checker.borrow_mut().apply_removals(list);
        if applied.is_err() {
            refuse(socket, Reason::NotAdmitted, None, None);
            return Ok(());
        }
        let changed = applied == Ok(true);
        self.save_removals()?;
        say(socket, &FromMailbox::Removed {});
        let now = now();
        for other in self.state.get_websockets() {
            self.close_if_refused(&other, now);
        }
        self.drop_removed()?;
        if changed {
            for other in self.state.get_websockets() {
                if seat(&other)
                    .and_then(|s| s.member)
                    .is_some_and(|m| !m.cloud)
                {
                    self.send_removals(&other);
                }
            }
        }
        Ok(())
    }

    /// Closes a connection whose credential ended or was removed, or that never signed in.
    fn close_if_refused(&self, socket: &WebSocket, now: u64) -> bool {
        let Some(seat) = seat(socket) else {
            return false;
        };
        let reason = match seat.member {
            None if now.saturating_sub(seat.since) < SIGN_IN_SECS => return false,
            None => "sign-in timed out",
            Some(member) => {
                let checker = self.checker.borrow();
                let removed = checker.is_removed(&member.address)
                    || member.grant.is_some_and(|grant| checker.is_removed(&grant));
                if removed {
                    "removed"
                } else if member.expires_at.is_some_and(|end| now >= end) {
                    "credential ended"
                } else {
                    return false;
                }
            }
        };
        close(socket, reason);
        true
    }

    /// Drops what waited too long, and forgets what was done long enough ago.
    fn expire(&self, now: u64) -> Result<()> {
        let oldest = now.saturating_sub(self.limits.retention_secs) as i64;
        let late: Vec<Dead> = self.rows(
            "SELECT sender, id FROM messages WHERE state = 'held' AND at <= ?",
            vec![oldest.into()],
        )?;
        for row in late {
            self.run(
                "UPDATE messages SET state = 'expired', envelope = NULL, bytes = 0, at = ? WHERE sender = ? AND id = ?",
                vec![(now as i64).into(), row.sender.as_str().into(), row.id.as_str().into()],
            )?;
            if let Some(sender) = self.connected(&row.sender).first() {
                self.tell(sender, &row.sender, &row.id, MessageState::Expired, None)?;
            }
        }
        self.run(
            "DELETE FROM messages WHERE state != 'held' AND at <= ?",
            vec![oldest.into()],
        )?;
        self.run(
            "DELETE FROM sessions WHERE expires_at <= ?",
            vec![(now as i64).into()],
        )?;
        let circle = self.circle.as_ref();
        let ids: Vec<String> = self.checker.borrow().removed().keys().cloned().collect();
        self.checker
            .borrow_mut()
            .forget(now, |id| circle.is_some_and(|c| c.is_computer(id)));
        for id in ids {
            if !self.checker.borrow().is_removed(&id) {
                self.run("DELETE FROM removed WHERE id = ?", vec![id.into()])?;
            }
        }
        Ok(())
    }

    /// Sets the alarm for the next thing that is due: a message or record to drop, or a connection to close.
    async fn schedule(&self) -> Result<()> {
        let now = now();
        let oldest: Vec<One> =
            self.rows("SELECT COALESCE(MIN(at), 0) AS value FROM messages", vec![])?;
        let mut next = oldest
            .first()
            .filter(|row| row.value > 0)
            .map(|row| row.value as u64 + self.limits.retention_secs);
        for socket in self.state.get_websockets() {
            let Some(seat) = seat(&socket) else { continue };
            let due = match seat.member {
                None => Some(seat.since + SIGN_IN_SECS),
                Some(member) => member.expires_at,
            };
            next = match (next, due) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        let storage = self.state.storage();
        match next {
            Some(at) => {
                let wait = at.saturating_sub(now).max(1);
                storage.set_alarm(Duration::from_secs(wait)).await
            }
            None => Ok(()),
        }
    }
}

#[derive(Deserialize)]
struct Dead {
    sender: String,
    id: String,
}
