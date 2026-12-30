//! The mailbox itself: one Durable Object that holds the messages and every connection.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Duration;

use rightkit_chat_mailbox::protocol::{
    delivered_bytes, is_id, Envelope, FromClient, FromMailbox, Proof, Reason,
    State as MessageState, Who, FRAME_SPARE_BYTES, MAX_CHAIN_BYTES, MAX_FRAME_BYTES,
    MAX_RETENTION_SECS, VERSION,
};
use rightkit_circle_key::{verify_signature, Checker, Signed, CLOCK_SKEW_SECS};
use rightkit_circle_list::host::{Host, Setup};
use serde::{Deserialize, Serialize};
use worker::{
    durable_object, Date, DurableObject, Env, Error, Request, Response, ResponseBuilder, Result,
    SqlStorageValue, State, WebSocket, WebSocketIncomingMessage, WebSocketPair,
};

use crate::circle::{chain_digest, Challenge, Circle, FixedList, Listed, Member};
use crate::limits::Limits;

const SIGN_IN_SECS: u64 = 10;
/// How often a circle list is looked at again while anyone is connected, as at the relay.
const CHECK_SECS: u64 = 60;
const POLICY: u16 = 1008;
/// Frames between writes of a party's count for the day, so that counting costs few rows.
const DAY_SAVE: i64 = 5;
/// The most a receiver is sent before it has answered some, and the most of that from one sender.
const WINDOW_BYTES: i64 = 1024 * 1024;
const SENDER_BYTES: i64 = WINDOW_BYTES / 4;
/// The longest pause before a message the receiver could not take is offered again.
const LONGEST_PAUSE_SECS: u64 = 3600;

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
    /// Where it connected from, as Cloudflare says.
    from: String,
    /// Names this connection in the messages sent down it.
    conn: String,
    since: u64,
    /// Unanswered until the party signs in; one try.
    nonce: Option<String>,
    member: Option<Member>,
    /// The bytes of the messages sent on this connection and not yet answered.
    in_flight: i64,
    /// Over its day and let in for a removal list only: nothing is sent to it.
    #[serde(default)]
    quiet: bool,
}

#[derive(Deserialize)]
struct Row {
    digest: String,
    state: String,
    why: Option<String>,
    proof: Option<String>,
}

#[derive(Deserialize)]
struct Session {
    address: String,
    granted_by: String,
}

#[derive(Deserialize)]
struct Known {
    expires_at: i64,
    grant_id: String,
}

#[derive(Deserialize)]
struct Gone {
    id: String,
    value: i64,
}

#[derive(Deserialize)]
struct Held {
    seq: i64,
    sender: String,
    bytes: i64,
    accepted: i64,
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
    flight: Option<String>,
    digest: String,
    tries: i64,
}

const WAITING: &str =
    "SELECT seq, bytes, sender, id, receiver, flight, digest, tries FROM messages WHERE state = 'held' AND ";

#[derive(Deserialize)]
struct Done {
    id: String,
    state: String,
    why: Option<String>,
    proof: Option<String>,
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
    /// This mailbox's own id, made once and kept: every message is sealed and signed for it.
    id: String,
    /// Frames each party has sent this minute.
    frames: RefCell<HashMap<String, (u64, i64)>>,
    /// Frames each signed-in party has sent today, written down every [`DAY_SAVE`].
    days: RefCell<HashMap<String, (u64, i64)>>,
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

/// The time to sign in is over, whether or not the alarm that closes the connection has come.
fn too_late(since: u64, now: u64) -> bool {
    now.saturating_sub(since) >= SIGN_IN_SECS
}

fn is_open(socket: &WebSocket) -> bool {
    let socket: &worker::web_sys::WebSocket = socket.as_ref();
    socket.ready_state() == 1
}

fn proof_of(text: Option<&str>) -> Option<Proof> {
    text.and_then(|text| serde_json::from_str(text).ok())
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
        let id = mailbox_id(&state).expect("the mailbox's storage opens");
        let mailbox = Mailbox {
            state,
            circle: RefCell::new(circle),
            list,
            listed: RefCell::default(),
            limits: Limits::from_settings(var),
            id,
            frames: RefCell::default(),
            days: RefCell::default(),
            checker: RefCell::new(Checker::new(owners)),
            reads: Cell::new(0),
            meter: var("METER").is_some(),
        };
        mailbox.restore().expect("the mailbox's storage opens");
        mailbox
    }

    async fn fetch(&self, request: Request) -> Result<Response> {
        self.read_list(None).await?;
        let open: Vec<WebSocket> = self.open_sockets().collect();
        let mut waiting: Vec<(u64, &WebSocket)> = open
            .iter()
            .filter_map(|socket| {
                let seat = seat(socket)?;
                seat.member.is_none().then_some((seat.since, socket))
            })
            .collect();
        // The newest is let in: a stranger's idle connections cannot keep the owner out. Room is made at the
        // expense of the address that holds the most, so a flood from one address pushes out only itself.
        let from = request
            .headers()
            .get("cf-connecting-ip")?
            .unwrap_or_default();
        let from = address_group(&from);
        let mut held: HashMap<String, i64> = HashMap::new();
        for (_, socket) in &waiting {
            if let Some(seat) = seat(socket) {
                *held.entry(seat.from).or_default() += 1;
            }
        }
        let full = waiting.len() as i64 >= self.limits.max_waiting
            || open.len() as i64 >= self.limits.max_sockets;
        let crowded = held.get(&from).copied().unwrap_or(0) >= self.limits.waiting_per_address;
        if full || crowded {
            waiting.sort_by_key(|(since, _)| *since);
            let most = held.values().copied().max().unwrap_or(0);
            let oldest = waiting.iter().find(|(_, socket)| {
                seat(socket).is_some_and(|seat| match crowded {
                    true => seat.from == from,
                    false => held.get(&seat.from) == Some(&most),
                })
            });
            match oldest {
                Some((_, oldest)) => close(oldest, "busy"),
                None => return Response::error("busy", 503),
            }
        }
        let url = request.url()?;
        let host = match (url.host_str().unwrap_or_default(), url.port()) {
            (host, Some(port)) => format!("{host}:{port}"),
            (host, None) => host.to_owned(),
        };
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| Error::RustError(e.to_string()))?;
        let nonce = hex::encode(nonce);
        let mut conn = [0u8; 16];
        getrandom::fill(&mut conn).map_err(|e| Error::RustError(e.to_string()))?;
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        pair.server.serialize_attachment(Seat {
            host,
            from,
            conn: hex::encode(conn),
            since: now(),
            nonce: Some(nonce.clone()),
            member: None,
            in_flight: 0,
            quiet: false,
        })?;
        say(
            &pair.server,
            &FromMailbox::Challenge {
                v: VERSION,
                nonce,
                mailbox: self.id.clone(),
            },
        );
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
            if !self.close_if_refused(&socket, now) {
                // What was put off may be due.
                self.pump(&socket)?;
            }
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
        // A connection the server has closed may go on sending.
        if !is_open(&socket) {
            return Ok(());
        }
        let fits = text.len() <= MAX_FRAME_BYTES;
        let parsed = fits
            .then(|| serde_json::from_str::<FromClient>(&text).ok())
            .flatten();
        // A kind of a later version is counted and skipped.
        let later = fits && parsed.is_none() && kind_of(&text).is_some_and(|kind| !known(&kind));
        let (true, Some(seat)) = (parsed.is_some() || later, seat(&socket)) else {
            close(&socket, "invalid frame");
            return Ok(());
        };
        let party = seat
            .member
            .as_ref()
            .map_or_else(|| seat.conn.clone(), quota_of);
        // A removal list is never counted against the day: taking access away must get through.
        let removal = matches!(parsed, Some(FromClient::Removals { .. }));
        let today = match &seat.member {
            Some(_) if !removal => self.over_day(&party, now())?,
            _ => false,
        };
        let fast = self.over_frames(&party, now());
        if fast || today {
            let wait = today.then(|| until_tomorrow(now()));
            refuse(&socket, Reason::TooFast, None, wait);
            close(&socket, "too many frames");
            return Ok(());
        }
        let Some(message) = parsed else {
            return Ok(());
        };
        let Some(member) = seat.member.clone() else {
            if let FromClient::Hello {
                v,
                who,
                signature,
                urgent,
            } = message
            {
                if v != VERSION {
                    refuse(&socket, Reason::UnsupportedVersion, None, None);
                    close(&socket, "another version");
                    return Ok(());
                }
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
                    _ => None,
                };
                self.read_list(wanted).await?;
                // It may have been closed while the list was read.
                if !is_open(&socket) {
                    return Ok(());
                }
                self.sign_in(&socket, seat, &who, &nonce, &signature, urgent)?;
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
            FromClient::Confirm {
                from,
                id,
                signature,
            } => self.confirm(&socket, &member, &from, &id, signature)?,
            FromClient::Later { from, id } => self.later(&socket, &member, &from, &id)?,
            FromClient::Status { id } => self.status(&socket, &member, &id)?,
            // A cloud session takes nothing away, also with a list an owner signed.
            FromClient::Removals { list } if member.cloud => say_refused(&socket, &list),
            FromClient::Removals { list } => self.remove(&socket, &list)?,
            FromClient::Reject { from, id, reason } => {
                self.reject(&socket, &member, &from, &id, reason)?
            }
            FromClient::List => self.send_list(&socket).await?,
            FromClient::Again => {
                self.due_now(&member.address)?;
                self.pump(&socket)?;
            }
            // `FromClient` may grow: what is not handled here is skipped.
            _ => {}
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

    /// The connections that are still open: the runtime goes on listing one the server has closed.
    fn open_sockets(&self) -> impl Iterator<Item = WebSocket> {
        self.state.get_websockets().into_iter().filter(is_open)
    }

    fn over_frames(&self, party: &str, now: u64) -> bool {
        let minute = now / 60;
        let mut frames = self.frames.borrow_mut();
        frames.retain(|_, (at, _)| *at == minute);
        let count = frames.entry(party.to_owned()).or_insert((minute, 0));
        count.1 += 1;
        count.1 > self.limits.frames_per_minute
    }

    /// Counts a frame of a signed-in party against its day. The count is written every [`DAY_SAVE`] frames, so
    /// that sleeping does not start the day again.
    fn over_day(&self, party: &str, now: u64) -> Result<bool> {
        let day = now / 86_400;
        let mut days = self.days.borrow_mut();
        if days.get(party).is_none_or(|(held, _)| *held != day) {
            let kept: Vec<One> = self.rows(
                "SELECT n AS value FROM frames WHERE party = ? AND day = ?",
                vec![party.into(), (day as i64).into()],
            )?;
            let kept = kept.first().map_or(0, |row| row.value);
            days.insert(party.to_owned(), (day, kept));
        }
        let Some((_, n)) = days.get_mut(party) else {
            return Ok(false);
        };
        *n += 1;
        let over = *n > self.limits.frames_per_day;
        if *n % DAY_SAVE == 0 || over {
            self.run(
                "INSERT INTO frames (party, day, n) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(party) DO UPDATE SET day = ?2, n = ?3",
                vec![party.into(), (day as i64).into(), (*n).into()],
            )?;
        }
        Ok(over)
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
            checker.set_computers(
                devices
                    .iter()
                    .flatten()
                    .map(|device| device.id.to_string())
                    .collect(),
            );
        }
        *self.circle.borrow_mut() = circle;
        *self.listed.borrow_mut() = read;
        let mut told = BTreeSet::new();
        if devices.is_some() {
            self.load_removal_lists()?;
            told = self.drop_departed()?;
            // What was put off may be taken now.
            self.run(
                "UPDATE messages SET offer_at = 0, tries = 0 WHERE state = 'held' AND offer_at > 0",
                vec![],
            )?;
        }
        let now = now();
        for socket in self.state.get_websockets() {
            if !self.close_if_refused(&socket, now) {
                told.extend(seat(&socket).and_then(|s| s.member).map(|m| m.address));
            }
        }
        self.send_on(&told)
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
    /// what they left here is dropped. Returns those who now have room for more, to be sent on once all is marked.
    fn drop_departed(&self) -> Result<BTreeSet<String>> {
        let mut freed = BTreeSet::new();
        let circle = self.circle();
        let owners: Vec<String> = circle.owners().iter().map(hex::encode).collect();
        let computers: Vec<Text> = self.rows("SELECT address AS value FROM computers", vec![])?;
        let sessions: Vec<Session> =
            self.rows("SELECT address, granted_by FROM sessions", vec![])?;
        for row in computers {
            if !circle.is_computer(&row.value) {
                freed.extend(self.drop_left_by(&row.value)?);
                self.run(
                    "DELETE FROM computers WHERE address = ?",
                    vec![row.value.into()],
                )?;
            }
        }
        // What a removed computer's grant sent is dropped also after the session it was sent by has ended.
        let granted: Vec<Text> = self.rows(
            "SELECT DISTINCT granted_by AS value FROM messages WHERE state = 'held' AND granted_by IS NOT NULL",
            vec![],
        )?;
        for row in granted {
            if !owners.contains(&row.value) {
                freed.extend(self.drop_where("granted_by = ?1", &row.value)?);
            }
        }
        for session in sessions {
            if !owners.contains(&session.granted_by) {
                freed.extend(self.drop_left_by(&session.address)?);
                self.run(
                    "DELETE FROM sessions WHERE address = ?",
                    vec![session.address.into()],
                )?;
            }
        }
        Ok(freed)
    }

    /// Drops what waits that `id`, an address or a cloud grant, sent.
    fn drop_left_by(&self, id: &str) -> Result<BTreeSet<String>> {
        // A cloud grant's quota has its own prefix, so an id names a sender or a grant and never both.
        self.drop_where("(sender = ?1 OR quota = 'grant:' || ?1)", id)
    }

    /// Marks them and sends nothing: returns their receivers, for [`Mailbox::send_on`].
    fn drop_where(&self, which: &str, value: &str) -> Result<BTreeSet<String>> {
        let left: Vec<Waiting> = self.rows(&format!("{WAITING} {which}"), vec![value.into()])?;
        let mut receivers = BTreeSet::new();
        for message in left {
            receivers.insert(message.receiver.clone());
            self.close_out(&message, MessageState::Refused, Some(Reason::Removed), None)?;
        }
        Ok(receivers)
    }

    fn send_on(&self, receivers: &BTreeSet<String>) -> Result<()> {
        for receiver in receivers {
            for socket in self.connected(receiver) {
                self.pump(&socket)?;
            }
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
             state TEXT NOT NULL, why TEXT, at INTEGER NOT NULL, told INTEGER NOT NULL DEFAULT 0, \
             accepted INTEGER NOT NULL DEFAULT 0, offer_at INTEGER NOT NULL DEFAULT 0, tries INTEGER NOT NULL DEFAULT 0, \
             flight TEXT, granted_by TEXT, proof TEXT, UNIQUE (sender, id))",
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
             granted_by TEXT NOT NULL, grant_id TEXT NOT NULL DEFAULT '')",
            vec![],
        )?;
        self.run(
            "CREATE TABLE IF NOT EXISTS removed (id TEXT PRIMARY KEY, until INTEGER NOT NULL)",
            vec![],
        )?;
        self.run(
            "CREATE TABLE IF NOT EXISTS frames (party TEXT PRIMARY KEY, day INTEGER NOT NULL, n INTEGER NOT NULL)",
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
        urgent: bool,
    ) -> Result<()> {
        if too_late(seat.since, now()) {
            close(socket, "sign-in timed out");
            return Ok(());
        }
        if let Who::Cloud(chain) = who {
            if serde_json::to_vec(chain)?.len() > MAX_CHAIN_BYTES {
                refuse(socket, Reason::NotAdmitted, None, None);
                close(socket, "refused");
                return Ok(());
            }
        }
        let at = Challenge {
            mailbox: &self.id,
            host: &seat.host,
            nonce,
        };
        let admitted = self
            .circle()
            .admit(who, &at, signature, &self.checker.borrow(), now());
        let member = match admitted {
            Ok(member) => member,
            Err(reason) => {
                refuse(socket, reason, None, None);
                close(socket, "refused");
                return Ok(());
            }
        };
        if member.cloud && self.no_place(&member) {
            refuse(socket, Reason::Full, None, None);
            close(socket, "refused");
            return Ok(());
        }
        // The sign-in counts against the day too, or reconnecting would cost nothing.
        let quiet = self.over_day(&quota_of(&member), now())?;
        if quiet && (member.cloud || !urgent) {
            refuse(socket, Reason::TooFast, None, Some(until_tomorrow(now())));
            close(socket, "too many frames");
            return Ok(());
        }
        if !member.cloud {
            self.run(
                "INSERT OR IGNORE INTO computers (address) VALUES (?)",
                vec![member.address.as_str().into()],
            )?;
        }
        if let Some(end) = member.expires_at.filter(|_| member.cloud) {
            self.run(
                "INSERT INTO sessions (address, expires_at, granted_by, grant_id) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(address) DO UPDATE SET expires_at = MAX(expires_at, ?2), granted_by = ?3, grant_id = ?4",
                vec![
                    member.address.as_str().into(),
                    (end as i64).into(),
                    member.granted_by.as_deref().unwrap_or_default().into(),
                    member.grant.as_deref().unwrap_or_default().into(),
                ],
            )?;
        }
        for other in self.connected(&member.address) {
            close(&other, "replaced by a newer connection");
        }
        socket.serialize_attachment(Seat {
            member: Some(member.clone()),
            quiet,
            ..seat
        })?;
        say(
            socket,
            &FromMailbox::Welcome {
                address: member.address.clone(),
            },
        );
        if quiet {
            return Ok(());
        }
        if !member.cloud {
            self.send_removals(socket);
        }
        // Back again, it may take what it could not before.
        self.due_now(&member.address)?;
        self.catch_up(socket, &member.address)
    }

    /// The signed list as the sync server holds it, in pieces a frame holds. Nothing without a list.
    async fn send_list(&self, socket: &WebSocket) -> Result<()> {
        let Some(host) = &self.list else {
            return Ok(());
        };
        let mut piece = Vec::new();
        let mut size = 0;
        for entry in host.entries().await? {
            let entry = serde_json::to_value(&entry)?;
            let length = entry.to_string().len();
            if !piece.is_empty() && size + length > MAX_FRAME_BYTES - FRAME_SPARE_BYTES {
                let entries = std::mem::take(&mut piece);
                say(
                    socket,
                    &FromMailbox::List {
                        entries,
                        more: true,
                    },
                );
                size = 0;
            }
            size += length;
            piece.push(entry);
        }
        say(
            socket,
            &FromMailbox::List {
                entries: piece,
                more: false,
            },
        );
        Ok(())
    }

    fn due_now(&self, receiver: &str) -> Result<()> {
        self.run(
            "UPDATE messages SET offer_at = 0, tries = 0 WHERE receiver = ? AND state = 'held' AND offer_at > 0",
            vec![receiver.into()],
        )?;
        Ok(())
    }

    /// Sessions leave places for computers, and one cloud key holds only a few.
    fn no_place(&self, member: &Member) -> bool {
        let sessions: Vec<Member> = self
            .open_sockets()
            .filter_map(|socket| seat(&socket).and_then(|seat| seat.member))
            .filter(|other| other.cloud && other.address != member.address)
            .collect();
        let of_key = sessions.iter().filter(|o| o.grant == member.grant).count();
        of_key as i64 >= self.limits.sockets_per_key
            || sessions.len() as i64 >= self.limits.max_sockets - self.limits.computer_places
    }

    fn send_removals(&self, socket: &WebSocket) {
        for list in self.checker.borrow().removals() {
            say(socket, &FromMailbox::Removals { list: list.clone() });
        }
    }

    /// Drops what a removed key left here, and says so to whoever sent it.
    fn drop_removed(&self) -> Result<()> {
        let ids: Vec<String> = self.checker.borrow().removed().keys().cloned().collect();
        let mut freed = BTreeSet::new();
        for id in ids {
            freed.extend(self.drop_left_by(&id)?);
        }
        self.send_on(&freed)
    }

    /// What waited for this party: the messages to it, then the receipts for what it sent.
    fn catch_up(&self, socket: &WebSocket, address: &str) -> Result<()> {
        self.pump(socket)?;
        let done: Vec<Done> = self.rows(
            "SELECT id, state, why, proof FROM messages WHERE sender = ? AND state != 'held' AND told = 0 ORDER BY seq",
            vec![address.into()],
        )?;
        for row in done {
            self.tell(
                socket,
                address,
                &row.id,
                state_of(&row.state),
                reason_of(row.why.as_deref()),
                proof_of(row.proof.as_deref()),
            )?;
        }
        Ok(())
    }

    /// Sends the receiver what is due to it, oldest first: up to the window, and no one sender more than its share
    /// of it, so a sender whose messages are not answered holds back nobody else.
    fn pump(&self, socket: &WebSocket) -> Result<()> {
        let Some(mut seat) = seat(socket) else {
            return Ok(());
        };
        let Some(address) = seat.member.as_ref().map(|member| member.address.clone()) else {
            return Ok(());
        };
        if !is_open(socket) || seat.quiet {
            return Ok(());
        }
        let now = now();
        let mut after = 0;
        // Senders whose next message must wait: a later one must not pass it.
        let mut waits = BTreeSet::new();
        while seat.in_flight < WINDOW_BYTES {
            let rows: Vec<Held> = self.rows(
                "SELECT seq, sender, bytes, accepted, envelope FROM messages WHERE receiver = ?1 AND state = 'held' \
                 AND seq > ?2 AND offer_at <= ?3 AND COALESCE(flight, '') != ?4 ORDER BY seq LIMIT 16",
                vec![
                    address.as_str().into(),
                    after.into(),
                    (now as i64).into(),
                    seat.conn.as_str().into(),
                ],
            )?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                after = row.seq;
                if waits.contains(&row.sender) {
                    continue;
                }
                let theirs: Vec<One> = self.rows(
                    "SELECT COALESCE(SUM(bytes), 0) AS value FROM messages \
                     WHERE receiver = ?1 AND state = 'held' AND flight = ?2 AND sender = ?3",
                    vec![
                        address.as_str().into(),
                        seat.conn.as_str().into(),
                        row.sender.as_str().into(),
                    ],
                )?;
                let theirs = theirs.first().map_or(0, |one| one.value);
                if (theirs > 0 && theirs + row.bytes > SENDER_BYTES)
                    || (seat.in_flight > 0 && seat.in_flight + row.bytes > WINDOW_BYTES)
                {
                    waits.insert(row.sender);
                    continue;
                }
                if let Ok(envelope) = serde_json::from_str::<Envelope>(&row.envelope) {
                    say(
                        socket,
                        &FromMailbox::Deliver {
                            envelope: Box::new(envelope),
                            accepted_at: row.accepted as u64,
                        },
                    );
                    seat.in_flight += row.bytes;
                    self.run(
                        "UPDATE messages SET flight = ? WHERE seq = ?",
                        vec![seat.conn.as_str().into(), row.seq.into()],
                    )?;
                    socket.serialize_attachment(&seat)?;
                }
            }
        }
        Ok(())
    }

    /// The room a message took in its receiver's window is free again.
    fn release(&self, message: &Waiting) -> Result<()> {
        for socket in self.connected(&message.receiver) {
            if let Some(mut seat) = seat(&socket) {
                if message.flight.as_deref() == Some(seat.conn.as_str()) {
                    seat.in_flight = (seat.in_flight - message.bytes).max(0);
                    socket.serialize_attachment(&seat)?;
                }
            }
        }
        Ok(())
    }

    /// Takes a waiting message off the queue without delivering it, or as delivered, and says so.
    fn finish(&self, message: Waiting, state: MessageState, why: Option<Reason>) -> Result<()> {
        self.close_out(&message, state, why, None)?;
        for socket in self.connected(&message.receiver) {
            self.pump(&socket)?;
        }
        Ok(())
    }

    /// As [`Mailbox::finish`], sending nothing more.
    fn close_out(
        &self,
        message: &Waiting,
        state: MessageState,
        why: Option<Reason>,
        proof: Option<Proof>,
    ) -> Result<()> {
        let why_text = why.map(serde_json::to_value).transpose()?;
        let why_text = why_text.as_ref().and_then(|v| v.as_str());
        let state_text = serde_json::to_value(state)?;
        let proof_text = proof.as_ref().map(serde_json::to_string).transpose()?;
        self.run(
            "UPDATE messages SET state = ?, why = ?, proof = ?, envelope = NULL, bytes = 0, flight = NULL, at = ? \
             WHERE seq = ?",
            vec![
                state_text.as_str().unwrap_or_default().into(),
                why_text.into(),
                proof_text.into(),
                (now() as i64).into(),
                message.seq.into(),
            ],
        )?;
        self.release(message)?;
        if let Some(sender) = self.connected(&message.sender).first() {
            self.tell(sender, &message.sender, &message.id, state, why, proof)?;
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
        proof: Option<Proof>,
    ) -> Result<()> {
        if say(
            socket,
            &FromMailbox::Receipt {
                id: id.to_owned(),
                state,
                reason,
                proof,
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
        self.open_sockets()
            .filter(|socket| {
                seat(socket)
                    .and_then(|seat| seat.member)
                    .is_some_and(|member| member.address == address)
            })
            .collect()
    }

    fn accept(&self, socket: &WebSocket, member: &Member, envelope: &Envelope) -> Result<()> {
        let id = envelope.id.as_str();
        if envelope.mailbox != self.id {
            refuse(socket, Reason::OtherMailbox, Some(id), None);
            return Ok(());
        }
        let sender_key = hex::decode(&member.sign_key)
            .ok()
            .and_then(|key| <[u8; 32]>::try_from(key).ok());
        let chain_matches = envelope.chain.as_ref().map(chain_digest) == member.chain_digest;
        let now = now();
        // Only what every receiver would take: a time it believes, and a frame it can read with room to spare.
        let believable = envelope.sent_at <= now + CLOCK_SKEW_SECS
            && now.saturating_sub(envelope.sent_at) <= MAX_RETENTION_SECS;
        let deliverable = serde_json::to_string(&FromMailbox::Deliver {
            envelope: Box::new(envelope.clone()),
            accepted_at: now,
        })
        .is_ok_and(|frame| frame.len() <= MAX_FRAME_BYTES - FRAME_SPARE_BYTES);
        if envelope.v != VERSION {
            refuse(socket, Reason::UnsupportedVersion, Some(id), None);
            return Ok(());
        }
        let good = envelope.from == member.address
            && chain_matches
            && deliverable
            && sender_key.is_some_and(|key| envelope.is_well_formed(&key));
        if !good {
            refuse(socket, Reason::Malformed, Some(id), None);
            return Ok(());
        }
        let sender = member.address.as_str();
        let digest = envelope.digest();
        let known: Vec<Row> = self.rows(
            "SELECT digest, state, why, proof FROM messages WHERE sender = ? AND id = ?",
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
                        proof: proof_of(row.proof.as_deref()),
                    },
                );
            } else {
                refuse(socket, Reason::IdTaken, Some(id), None);
            }
            return Ok(());
        }
        // Only now: a repeat is answered however old it is.
        if !believable {
            refuse(socket, Reason::Malformed, Some(id), None);
            return Ok(());
        }
        let text = serde_json::to_string(envelope)?;
        let bytes = text.len() as i64;
        // Every session of a cloud key counts against that key: a holder can make as many sessions as it likes.
        let quota = quota_of(member);
        let quota = quota.as_str();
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
            "INSERT INTO messages (sender, id, receiver, quota, digest, envelope, bytes, state, at, accepted, granted_by) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 'held', ?, ?, ?)",
            vec![
                sender.into(),
                id.into(),
                envelope.to.as_str().into(),
                quota.into(),
                digest.into(),
                text.into(),
                bytes.into(),
                (now as i64).into(),
                (now as i64).into(),
                member.granted_by.clone().into(),
            ],
        )?;
        say(
            socket,
            &FromMailbox::Receipt {
                id: id.to_owned(),
                state: MessageState::Held,
                reason: None,
                proof: None,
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
        let rows: Vec<Known> = self.rows(
            "SELECT expires_at, grant_id FROM sessions WHERE address = ?",
            vec![address.into()],
        )?;
        Ok(rows.first().is_some_and(|row| {
            row.expires_at > now as i64 && !self.checker.borrow().is_removed(&row.grant_id)
        }))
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

    /// Delivered, on the receiver's signature only, which the sender checks itself.
    fn confirm(
        &self,
        socket: &WebSocket,
        member: &Member,
        from: &str,
        id: &str,
        signature: String,
    ) -> Result<()> {
        let Some(message) = self.waiting(socket, member, from, id)? else {
            return Ok(());
        };
        let signed = delivered_bytes(&self.id, from, &member.address, id, &message.digest);
        let key = hex::decode(&member.sign_key)
            .ok()
            .and_then(|key| <[u8; 32]>::try_from(key).ok());
        let good = key.is_some_and(|key| {
            hex::decode(&signature).is_ok_and(|sig| verify_signature(&key, &signed, &sig))
        });
        if !good {
            refuse(socket, Reason::BadSignature, Some(id), None);
            return Ok(());
        }
        let proof = Proof::new(&member.address, &message.digest, signature);
        self.close_out(&message, MessageState::Delivered, None, Some(proof))?;
        self.pump(socket)
    }

    /// The receiver cannot take it now: it is kept, its room is freed, and it is offered again after a pause.
    fn later(&self, socket: &WebSocket, member: &Member, from: &str, id: &str) -> Result<()> {
        let Some(message) = self.waiting(socket, member, from, id)? else {
            return Ok(());
        };
        let pause = 1u64
            .checked_shl(message.tries as u32)
            .unwrap_or(LONGEST_PAUSE_SECS)
            .min(LONGEST_PAUSE_SECS);
        self.run(
            "UPDATE messages SET flight = NULL, tries = tries + 1, offer_at = ? WHERE seq = ?",
            vec![((now() + pause) as i64).into(), message.seq.into()],
        )?;
        self.release(&message)?;
        self.pump(socket)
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
        // A sender the receiver does not know yet is never refused for good.
        if reason == Reason::UnknownSender {
            return self.later(socket, member, from, id);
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
            "SELECT digest, state, why, proof FROM messages WHERE sender = ? AND id = ?",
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
                proof: rows.first().and_then(|row| proof_of(row.proof.as_deref())),
            },
        );
        Ok(())
    }

    fn remove(&self, socket: &WebSocket, list: &Signed) -> Result<()> {
        let applied = self.checker.borrow_mut().apply_removals(list, now());
        if applied.is_err() {
            say_refused(socket, list);
            return Ok(());
        }
        let taken = FromMailbox::Removed {
            signature: list.signature.clone(),
        };
        // A list that says nothing new writes nothing.
        if applied != Ok(true) {
            say(socket, &taken);
            return Ok(());
        }
        self.save_removals()?;
        say(socket, &taken);
        let now = now();
        for other in self.state.get_websockets() {
            self.close_if_refused(&other, now);
        }
        // The list goes out before anything else does.
        for other in self.open_sockets() {
            if seat(&other)
                .and_then(|s| s.member)
                .is_some_and(|m| !m.cloud)
            {
                self.send_removals(&other);
            }
        }
        self.drop_removed()
    }

    /// Closes a connection whose credential ended or was removed, or that never signed in.
    fn close_if_refused(&self, socket: &WebSocket, now: u64) -> bool {
        if !is_open(socket) {
            return true;
        }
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
        // All are marked before any is sent on, or one sent meanwhile would keep its room in the window.
        let mut freed = BTreeSet::new();
        for message in late {
            freed.insert(message.receiver.clone());
            self.close_out(&message, MessageState::Expired, None, None)?;
        }
        self.send_on(&freed)?;
        // While the list cannot be read nothing is forgotten.
        if self.list.is_some() && *self.listed.borrow() == Listed::default() {
            return Ok(());
        }
        self.run(
            "DELETE FROM messages WHERE state IN ('delivered', 'expired', 'refused') AND at <= ?",
            vec![oldest.into()],
        )?;
        self.run(
            "DELETE FROM frames WHERE day < ?",
            vec![((now / 86_400) as i64).into()],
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
        // While the list cannot be read nothing is forgotten, so an old record is no reason to wake soon.
        let unread = self.list.is_some() && *self.listed.borrow() == Listed::default();
        let soonest = if unread { now + CHECK_SECS } else { 0 };
        let mut next = oldest
            .first()
            .filter(|row| row.value > 0)
            .map(|row| (row.value as u64 + self.limits.retention_secs).max(soonest));
        for socket in self.open_sockets() {
            let Some(seat) = seat(&socket) else { continue };
            let due = match seat.member {
                None => Some(seat.since + SIGN_IN_SECS),
                Some(member) => {
                    let again: Vec<One> = self.rows(
                        "SELECT COALESCE(MIN(offer_at), 0) AS value FROM messages \
                         WHERE receiver = ? AND state = 'held' AND offer_at > ?",
                        vec![member.address.as_str().into(), (now as i64).into()],
                    )?;
                    let again = again.first().filter(|row| row.value > 0);
                    match (member.expires_at, again.map(|row| row.value as u64)) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    }
                }
            };
            next = match (next, due) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        if self.list.is_some() && self.open_sockets().next().is_some() {
            next = Some(next.map_or(now + CHECK_SECS, |at| at.min(now + CHECK_SECS)));
        }
        let storage = self.state.storage();
        match next {
            Some(at) => {
                // Written only when it must come earlier: one that fires too soon sets the next itself.
                let wait = at.saturating_sub(now).max(1);
                let set = storage.get_alarm().await?;
                if set.is_some_and(|set| set <= ((now + wait) * 1000) as i64) {
                    return Ok(());
                }
                storage.set_alarm(Duration::from_secs(wait)).await
            }
            None => Ok(()),
        }
    }
}

/// What a party's allowances are counted under: its address, or the cloud key all its sessions share.
fn quota_of(member: &Member) -> String {
    match &member.grant {
        Some(grant) => format!("grant:{grant}"),
        None => member.address.clone(),
    }
}

/// Seconds until the day's counts start again.
fn until_tomorrow(now: u64) -> u64 {
    86_400 - now % 86_400
}

/// The address places are held by: an IPv6 one by its first 64 bits, which one party holds as a whole.
fn address_group(text: &str) -> String {
    match text.parse::<std::net::Ipv6Addr>() {
        Ok(address) => match address.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let part = address.segments();
                format!(
                    "{:x}:{:x}:{:x}:{:x}::/64",
                    part[0], part[1], part[2], part[3]
                )
            }
        },
        Err(_) => text.to_string(),
    }
}

/// The `type` of a frame.
fn kind_of(text: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Kind {
        r#type: String,
    }
    serde_json::from_str::<Kind>(text).ok().map(|k| k.r#type)
}

/// A kind this version knows: a frame of one that does not parse is malformed, not of a later version.
fn known(kind: &str) -> bool {
    [
        "hello", "send", "confirm", "later", "reject", "status", "removals", "again", "list",
    ]
    .contains(&kind)
}

fn say_refused(socket: &WebSocket, list: &Signed) {
    say(
        socket,
        &FromMailbox::RemovalRefused {
            signature: list.signature.clone(),
            reason: Reason::NotAdmitted,
        },
    );
}

/// The id of this mailbox, made the first time and kept.
fn mailbox_id(state: &State) -> Result<String> {
    #[derive(Deserialize)]
    struct Id {
        id: String,
    }
    let sql = state.storage().sql();
    sql.exec(
        "CREATE TABLE IF NOT EXISTS mailbox (one INTEGER PRIMARY KEY, id TEXT NOT NULL)",
        None,
    )?;
    let mut fresh = [0u8; 16];
    getrandom::fill(&mut fresh).map_err(|e| Error::RustError(e.to_string()))?;
    sql.exec(
        "INSERT OR IGNORE INTO mailbox (one, id) VALUES (1, ?)",
        vec![hex::encode(fresh).into()],
    )?;
    let kept: Vec<Id> = sql.exec("SELECT id FROM mailbox", None)?.to_array()?;
    kept.into_iter()
        .next()
        .map(|row| row.id)
        .ok_or_else(|| Error::RustError("the mailbox has no id".into()))
}

#[cfg(test)]
mod tests {
    use super::{address_group, too_late, SIGN_IN_SECS};

    #[test]
    fn m2_an_ipv6_address_holds_places_by_its_64_bit_prefix() {
        assert_eq!(
            address_group("2001:db8:1:2:aaaa::1"),
            address_group("2001:db8:1:2:bbbb::2")
        );
        assert_ne!(
            address_group("2001:db8:1:2::1"),
            address_group("2001:db8:1:3::1")
        );
        assert_eq!(address_group("::ffff:192.0.2.7"), "192.0.2.7");
        assert_eq!(address_group("192.0.2.7"), "192.0.2.7");
    }

    #[test]
    fn l7_a_hello_after_ten_seconds_is_too_late() {
        assert!(!too_late(100, 100 + SIGN_IN_SECS - 1));
        assert!(too_late(100, 100 + SIGN_IN_SECS));
    }
}
