//! The mailbox itself: one Durable Object that holds the messages and every connection.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use rightkit_chat_mailbox::protocol::{
    is_id, Envelope, FromClient, FromMailbox, Reason, State as MessageState, Who, MAX_FRAME_BYTES,
};
use rightkit_circle_key::{Checker, Signed};
use rightkit_circle_list::host::{Host, Setup};
use serde::{Deserialize, Serialize};
use worker::{
    durable_object, Date, DurableObject, Env, Error, Request, Response, ResponseBuilder, Result,
    SqlStorageValue, State, WebSocket, WebSocketIncomingMessage, WebSocketPair,
};

use crate::circle::{chain_digest, Circle, FixedList, Listed, Member};
use crate::limits::Limits;

const MAX_SOCKETS: usize = 256;
const MAX_WAITING: usize = 32;
const SIGN_IN_SECS: u64 = 10;
/// How often a circle list is looked at again while anyone is connected, as at the relay.
const CHECK_SECS: u64 = 60;
const POLICY: u16 = 1008;
/// The most a receiver is sent before it has confirmed some.
const WINDOW_BYTES: i64 = 1024 * 1024;

/// The indexes and the running totals, so that one message costs a handful of rows however many are kept.
/// `totals` has one row for each quota and one, `*`, for everybody.
const SCHEMA: &[&str] = &[
    "CREATE INDEX IF NOT EXISTS messages_waiting ON messages (receiver, state, seq)",
    "CREATE INDEX IF NOT EXISTS messages_quota ON messages (quota, state)",
    "CREATE INDEX IF NOT EXISTS messages_due ON messages (state, at)",
    "CREATE INDEX IF NOT EXISTS messages_age ON messages (at)",
    "CREATE INDEX IF NOT EXISTS messages_untold ON messages (sender, seq) WHERE told = 0 AND state != 'held'",
    "CREATE TABLE IF NOT EXISTS totals (quota TEXT PRIMARY KEY, held INTEGER NOT NULL DEFAULT 0, \
     held_bytes INTEGER NOT NULL DEFAULT 0, records INTEGER NOT NULL DEFAULT 0)",
    "CREATE TRIGGER IF NOT EXISTS messages_added AFTER INSERT ON messages BEGIN \
     INSERT OR IGNORE INTO totals (quota) VALUES (NEW.quota), ('*'); \
     UPDATE totals SET records = records + 1, held = held + (NEW.state = 'held'), \
     held_bytes = held_bytes + NEW.bytes * (NEW.state = 'held') WHERE quota IN (NEW.quota, '*'); END",
    "CREATE TRIGGER IF NOT EXISTS messages_done AFTER UPDATE OF state ON messages \
     WHEN OLD.state = 'held' AND NEW.state != 'held' BEGIN \
     UPDATE totals SET held = held - 1, held_bytes = held_bytes - OLD.bytes WHERE quota IN (OLD.quota, '*'); END",
    "CREATE TRIGGER IF NOT EXISTS messages_forgotten AFTER DELETE ON messages BEGIN \
     UPDATE totals SET records = records - 1, held = held - (OLD.state = 'held'), \
     held_bytes = held_bytes - OLD.bytes * (OLD.state = 'held') WHERE quota IN (OLD.quota, '*'); END",
];

/// What the runtime keeps with a connection while the object sleeps.
#[derive(Clone, Serialize, Deserialize)]
struct Seat {
    host: String,
    since: u64,
    /// Unanswered until the party signs in; one try.
    nonce: Option<String>,
    member: Option<Member>,
    /// The newest message sent on this connection, and the bytes of those still unconfirmed.
    cursor: i64,
    in_flight: i64,
}

#[derive(Deserialize)]
struct Row {
    digest: String,
    state: String,
    why: Option<String>,
}

#[derive(Deserialize)]
struct Session {
    address: String,
    granted_by: String,
}

#[derive(Deserialize)]
struct Gone {
    id: String,
    value: i64,
}

#[derive(Deserialize)]
struct Held {
    seq: i64,
    bytes: i64,
    envelope: String,
}

/// A message about to stop waiting.
#[derive(Deserialize)]
struct Waiting {
    seq: i64,
    bytes: i64,
    sender: String,
    id: String,
    receiver: String,
}

const WAITING: &str =
    "SELECT seq, bytes, sender, id, receiver FROM messages WHERE state = 'held' AND ";

#[derive(Deserialize)]
struct Done {
    id: String,
    state: String,
    why: Option<String>,
}

#[derive(Deserialize)]
struct Total {
    held: i64,
    held_bytes: i64,
    records: i64,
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
    /// Who the computers are: the `CIRCLE` setting, or the signed list as last read.
    circle: RefCell<Rc<dyn Circle>>,
    /// The signed list, when one is set.
    list: Option<Host>,
    /// The devices of the list as last read, to see a change.
    listed: RefCell<Listed>,
    limits: Limits,
    checker: RefCell<Checker>,
    /// Rows read since a frame came in. Written to the `meter` table when the `METER` setting is on.
    reads: Cell<usize>,
    meter: bool,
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
        let list = Setup::from_env(&env)
            .expect("the circle's settings were checked before the object was asked")
            .map(|setup| {
                Host::new(setup, env.clone(), &state.storage().sql())
                    .expect("the circle's storage opens")
            });
        // With a list, nobody is a computer until it has been read.
        let fixed = var("CIRCLE").and_then(|text| FixedList::parse(&text));
        let circle: Rc<dyn Circle> = match fixed.filter(|_| list.is_none()) {
            Some(fixed) => Rc::new(fixed),
            None => Rc::new(Listed::default()),
        };
        let owners = circle.owners();
        let mailbox = Mailbox {
            state,
            circle: RefCell::new(circle),
            list,
            listed: RefCell::default(),
            limits: Limits::from_settings(var),
            checker: RefCell::new(Checker::new(owners)),
            reads: Cell::new(0),
            meter: var("METER").is_some(),
        };
        mailbox.restore().expect("the mailbox's storage opens");
        mailbox
    }

    async fn fetch(&self, request: Request) -> Result<Response> {
        self.read_list(None).await?;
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
            cursor: 0,
            in_flight: 0,
        })?;
        say(&pair.server, &FromMailbox::Challenge { nonce });
        self.schedule().await?;
        Ok(ResponseBuilder::new()
            .with_status(101)
            .with_websocket(pair.client)
            .empty())
    }

    async fn alarm(&self) -> Result<Response> {
        self.read_list(None).await?;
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
                let Some(nonce) = seat.nonce.clone() else {
                    close(&socket, "sign in first");
                    return Ok(());
                };
                // One try, taken before the list may be read: another frame finds no nonce.
                let seat = Seat {
                    nonce: None,
                    ..seat
                };
                socket.serialize_attachment(&seat)?;
                let wanted = match &who {
                    Who::Device(address) => Some(address.as_str()),
                    Who::Cloud(_) => None,
                };
                self.read_list(wanted).await?;
                self.sign_in(&socket, seat, &who, &nonce, &signature)?;
                return self.schedule().await;
            }
            close(&socket, "sign in first");
            return Ok(());
        };
        let wanted = match &message {
            FromClient::Send { envelope } => Some(envelope.to.as_str()),
            _ => None,
        };
        self.read_list(wanted).await?;
        if self.close_if_refused(&socket, now()) {
            return Ok(());
        }
        self.reads.set(0);
        let sending = matches!(message, FromClient::Send { .. });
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
        self.schedule().await?;
        if self.meter && sending {
            self.state.storage().sql().exec(
                "INSERT INTO meter (one, reads) VALUES (1, ?1) ON CONFLICT(one) DO UPDATE SET reads = ?1",
                vec![(self.reads.get() as i64).into()],
            )?;
        }
        Ok(())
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
        let cursor = self.state.storage().sql().exec(query, values)?;
        self.reads.set(self.reads.get() + cursor.rows_read());
        Ok(cursor)
    }

    fn rows<T: serde::de::DeserializeOwned>(
        &self,
        query: &str,
        values: Vec<SqlStorageValue>,
    ) -> Result<Vec<T>> {
        let cursor = self.state.storage().sql().exec(query, values)?;
        let rows = cursor.to_array();
        self.reads.set(self.reads.get() + cursor.rows_read());
        rows
    }

    fn circle(&self) -> Rc<dyn Circle> {
        self.circle.borrow().clone()
    }

    /// Reads the circle list, when one is set, and acts on a change. A list that cannot be vouched for admits
    /// nobody and drops nothing.
    async fn read_list(&self, wanted: Option<&str>) -> Result<()> {
        let Some(host) = &self.list else {
            return Ok(());
        };
        let sql = self.state.storage().sql();
        let now_ms = Date::now().as_millis() as i64;
        let devices = host.devices(&sql, now_ms, wanted).await?;
        // Nothing of a list that cannot be vouched for.
        let ever = devices
            .as_ref()
            .map(|_| host.ever_sign_keys())
            .unwrap_or_default();
        let read = Listed::new(devices.as_deref().unwrap_or_default(), ever.clone());
        if *self.listed.borrow() == read {
            return Ok(());
        }
        let circle: Rc<dyn Circle> =
            Rc::new(Listed::new(devices.as_deref().unwrap_or_default(), ever));
        {
            let mut checker = self.checker.borrow_mut();
            checker.set_owners(circle.owners());
            checker.set_former(circle.former());
        }
        *self.circle.borrow_mut() = circle;
        *self.listed.borrow_mut() = read;
        if devices.is_some() {
            self.load_removal_lists()?;
            self.drop_departed()?;
        }
        let now = now();
        for socket in self.state.get_websockets() {
            self.close_if_refused(&socket, now);
        }
        Ok(())
    }

    /// The signed removal lists kept, checked against the owners as they are now.
    fn load_removal_lists(&self) -> Result<()> {
        let lists: Vec<Text> = self.rows("SELECT value FROM removal_lists ORDER BY n", vec![])?;
        let mut checker = self.checker.borrow_mut();
        for row in lists {
            if let Ok(list) = serde_json::from_str::<Signed>(&row.value) {
                let _ = checker.apply_removals(&list, now());
            }
        }
        Ok(())
    }

    /// A computer no longer on the list is as a removed key, and so are the sessions of the grants it signed:
    /// what they left here is dropped.
    fn drop_departed(&self) -> Result<()> {
        let circle = self.circle();
        let owners: Vec<String> = circle.owners().iter().map(hex::encode).collect();
        let computers: Vec<Text> = self.rows("SELECT address AS value FROM computers", vec![])?;
        let sessions: Vec<Session> =
            self.rows("SELECT address, granted_by FROM sessions", vec![])?;
        for row in computers {
            if !circle.is_computer(&row.value) {
                self.drop_left_by(&row.value)?;
                self.run(
                    "DELETE FROM computers WHERE address = ?",
                    vec![row.value.into()],
                )?;
            }
        }
        for session in sessions {
            if !owners.contains(&session.granted_by) {
                self.drop_left_by(&session.address)?;
                self.run(
                    "DELETE FROM sessions WHERE address = ?",
                    vec![session.address.into()],
                )?;
            }
        }
        Ok(())
    }

    /// Drops what waits that `id`, an address or a cloud grant, sent.
    fn drop_left_by(&self, id: &str) -> Result<()> {
        let left: Vec<Waiting> = self.rows(
            &format!("{WAITING} (sender = ?1 OR quota = ?1)"),
            vec![id.into()],
        )?;
        for message in left {
            self.finish(message, MessageState::Refused, Some(Reason::Removed))?;
        }
        Ok(())
    }

    fn restore(&self) -> Result<()> {
        if self.meter {
            self.run(
                "CREATE TABLE IF NOT EXISTS meter (one INTEGER PRIMARY KEY, reads INTEGER NOT NULL)",
                vec![],
            )?;
        }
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
            "CREATE TABLE IF NOT EXISTS computers (address TEXT PRIMARY KEY)",
            vec![],
        )?;
        for statement in SCHEMA {
            self.run(statement, vec![])?;
        }
        self.run(
            "CREATE TABLE IF NOT EXISTS sessions (address TEXT PRIMARY KEY, expires_at INTEGER NOT NULL, \
             granted_by TEXT NOT NULL)",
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
        // The ids count even when the computer that signed for them has left the circle.
        self.checker.borrow_mut().restore(
            &removed
                .into_iter()
                .map(|g| (g.id, g.value as u64))
                .collect(),
        );
        // With a signed list these are checked again once it has been read.
        self.load_removal_lists()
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

    fn sign_in(
        &self,
        socket: &WebSocket,
        seat: Seat,
        who: &Who,
        nonce: &str,
        signature: &str,
    ) -> Result<()> {
        let admitted = self.circle().admit(
            who,
            &seat.host,
            nonce,
            signature,
            &self.checker.borrow(),
            now(),
        );
        let member = match admitted {
            Ok(member) => member,
            Err(reason) => {
                refuse(socket, reason, None, None);
                close(socket, "refused");
                return Ok(());
            }
        };
        if !member.cloud {
            self.run(
                "INSERT OR IGNORE INTO computers (address) VALUES (?)",
                vec![member.address.as_str().into()],
            )?;
        }
        if let Some(end) = member.expires_at.filter(|_| member.cloud) {
            self.run(
                "INSERT INTO sessions (address, expires_at, granted_by) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(address) DO UPDATE SET expires_at = MAX(expires_at, ?2), granted_by = ?3",
                vec![
                    member.address.as_str().into(),
                    (end as i64).into(),
                    member.granted_by.as_deref().unwrap_or_default().into(),
                ],
            )?;
        }
        for other in self.connected(&member.address) {
            close(&other, "replaced by a newer connection");
        }
        socket.serialize_attachment(Seat {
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
        let ids: Vec<String> = self.checker.borrow().removed().keys().cloned().collect();
        for id in ids {
            self.drop_left_by(&id)?;
        }
        Ok(())
    }

    /// What waited for this party: the messages to it, then the receipts for what it sent.
    fn catch_up(&self, socket: &WebSocket, address: &str) -> Result<()> {
        self.pump(socket)?;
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

    /// Sends the receiver what waits for it, oldest first, up to the window.
    fn pump(&self, socket: &WebSocket) -> Result<()> {
        loop {
            let Some(mut seat) = seat(socket) else {
                return Ok(());
            };
            let Some(member) = &seat.member else {
                return Ok(());
            };
            if seat.in_flight >= WINDOW_BYTES {
                return Ok(());
            }
            let rows: Vec<Held> = self.rows(
                "SELECT seq, bytes, envelope FROM messages WHERE receiver = ? AND state = 'held' AND seq > ? \
                 ORDER BY seq LIMIT 8",
                vec![member.address.as_str().into(), seat.cursor.into()],
            )?;
            let mut sent = false;
            for row in rows {
                if seat.in_flight > 0 && seat.in_flight + row.bytes > WINDOW_BYTES {
                    break;
                }
                if let Ok(envelope) = serde_json::from_str::<Envelope>(&row.envelope) {
                    say(
                        socket,
                        &FromMailbox::Deliver {
                            envelope: Box::new(envelope),
                        },
                    );
                    seat.in_flight += row.bytes;
                }
                seat.cursor = row.seq;
                sent = true;
            }
            socket.serialize_attachment(&seat)?;
            if !sent {
                return Ok(());
            }
        }
    }

    /// A message stopped waiting: its receiver's window has that much room again.
    fn release(&self, message: &Waiting) -> Result<()> {
        for socket in self.connected(&message.receiver) {
            if let Some(mut seat) = seat(&socket) {
                if message.seq <= seat.cursor {
                    seat.in_flight = (seat.in_flight - message.bytes).max(0);
                    socket.serialize_attachment(&seat)?;
                }
            }
            self.pump(&socket)?;
        }
        Ok(())
    }

    /// Takes a waiting message off the queue without delivering it, or as delivered, and says so.
    fn finish(&self, message: Waiting, state: MessageState, why: Option<Reason>) -> Result<()> {
        let why_text = why.map(serde_json::to_value).transpose()?;
        let why_text = why_text.as_ref().and_then(|v| v.as_str());
        let state_text = serde_json::to_value(state)?;
        self.run(
            "UPDATE messages SET state = ?, why = ?, envelope = NULL, bytes = 0, at = ? WHERE seq = ?",
            vec![
                state_text.as_str().unwrap_or_default().into(),
                why_text.into(),
                (now() as i64).into(),
                message.seq.into(),
            ],
        )?;
        if let Some(sender) = self.connected(&message.sender).first() {
            self.tell(sender, &message.sender, &message.id, state, why)?;
        }
        self.release(&message)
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
            self.pump(&receiver)?;
        }
        Ok(())
    }

    /// A computer of the circle, or a session that signed in and has not ended.
    fn knows(&self, address: &str, now: u64) -> Result<bool> {
        if self.checker.borrow().is_removed(address) {
            return Ok(false);
        }
        if self.circle().is_computer(address) {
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
        let total = |quota: &str| -> Result<Total> {
            let mut rows: Vec<Total> = self.rows(
                "SELECT held, held_bytes, records FROM totals WHERE quota = ?",
                vec![quota.into()],
            )?;
            Ok(rows.pop().unwrap_or(Total {
                held: 0,
                held_bytes: 0,
                records: 0,
            }))
        };
        let own = total(quota)?;
        Ok(own.held >= self.limits.held_per_sender
            || own.held_bytes + bytes > self.limits.held_bytes_per_sender
            || own.records >= self.limits.records_per_sender
            || total("*")?.held_bytes + bytes > self.limits.held_bytes)
    }

    /// The message `from` sent as `id` to this receiver, while it waits. Refuses when there never was one.
    fn waiting(
        &self,
        socket: &WebSocket,
        member: &Member,
        from: &str,
        id: &str,
    ) -> Result<Option<Waiting>> {
        let mut rows: Vec<Waiting> = self.rows(
            &format!("{WAITING} sender = ? AND id = ? AND receiver = ?"),
            vec![from.into(), id.into(), member.address.as_str().into()],
        )?;
        if let Some(row) = rows.pop() {
            return Ok(Some(row));
        }
        // Done already, or not this receiver's at all.
        let known: Vec<One> = self.rows(
            "SELECT seq AS value FROM messages WHERE sender = ? AND id = ? AND receiver = ?",
            vec![from.into(), id.into(), member.address.as_str().into()],
        )?;
        if known.is_empty() {
            refuse(socket, Reason::NotYours, Some(id), None);
        }
        Ok(None)
    }

    fn confirm(&self, socket: &WebSocket, member: &Member, from: &str, id: &str) -> Result<()> {
        match self.waiting(socket, member, from, id)? {
            Some(message) => self.finish(message, MessageState::Delivered, None),
            None => Ok(()),
        }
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
        match self.waiting(socket, member, from, id)? {
            Some(message) => self.finish(message, MessageState::Refused, Some(reason)),
            None => Ok(()),
        }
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
        let applied = self.checker.borrow_mut().apply_removals(list, now());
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
                // With a signed list, leaving it is removal. The fixed setting cannot change while connected.
                let left = self.list.is_some()
                    && match &member.granted_by {
                        Some(key) => !self
                            .circle()
                            .owners()
                            .iter()
                            .any(|owner| hex::encode(owner) == *key),
                        None => !self.circle().is_computer(&member.address),
                    };
                if left && *self.listed.borrow() == Listed::default() {
                    "the circle list cannot be read"
                } else if removed || left {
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
        let late: Vec<Waiting> = self.rows(&format!("{WAITING} at <= ?"), vec![oldest.into()])?;
        for message in late {
            self.finish(message, MessageState::Expired, None)?;
        }
        self.run(
            "DELETE FROM messages WHERE state IN ('delivered', 'expired', 'refused') AND at <= ?",
            vec![oldest.into()],
        )?;
        self.run(
            "DELETE FROM sessions WHERE expires_at <= ?",
            vec![(now as i64).into()],
        )?;
        let circle = self.circle();
        let ids: Vec<String> = self.checker.borrow().removed().keys().cloned().collect();
        self.checker
            .borrow_mut()
            .forget(now, |id| circle.is_computer(id));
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
        if self.list.is_some() && !self.state.get_websockets().is_empty() {
            next = Some(next.map_or(now + CHECK_SECS, |at| at.min(now + CHECK_SECS)));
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
