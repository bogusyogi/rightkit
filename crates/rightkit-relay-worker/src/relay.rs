//! The relay itself: one Durable Object that holds every connection, the access list and the
//! month's byte count.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rightkit_circle_list::host::{Host, Setup, MAX_STATEMENT_BYTES};
use rightkit_circle_list::EndpointStatement;
use serde::{Deserialize, Serialize};
use worker::{
    console_log, durable_object, Date, DurableObject, Env, Error, Method, Request, Response,
    ResponseBuilder, Result, SqlStorageValue, State, WebSocket, WebSocketIncomingMessage,
    WebSocketPair,
};

use crate::access::{self, Change};
use crate::budget::{self, Bucket};
use crate::protocol::{self as wire, unhex, KEY_BYTES};

const MAX_SOCKETS: usize = 256;
const MAX_WAITING: usize = 32;
const SIGN_IN_MS: i64 = 10_000;
const CHECK_MS: i64 = 60_000;
/// How long a sender's admission is taken as still true before a datagram of theirs asks again.
const ADMITTED_MS: i64 = 5_000;
const SAVE_BYTES: i64 = 16 * 1024 * 1024;
const OPEN: u16 = 1;
const CLOSE_POLICY: u16 = 1008;

/// What the runtime keeps with a connection while the object sleeps.
#[derive(Clone, Serialize, Deserialize)]
struct Seat {
    v2: bool,
    since: i64,
    /// Unanswered until the device signs in; one try.
    challenge: Option<String>,
    id: Option<String>,
}

#[derive(Deserialize)]
struct Entry {
    until: Option<i64>,
    allowed: i64,
    signer: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    bytes: i64,
}

#[derive(Serialize)]
struct Applied {
    applied: usize,
    closed: usize,
}

#[derive(Default)]
struct Live {
    /// The connection each device is reached on.
    active: HashMap<String, WebSocket>,
    /// The devices each device sent to, told when it leaves.
    sent_to: HashMap<String, HashSet<String>>,
    buckets: HashMap<String, Bucket>,
    /// When each sender was last found admitted.
    admitted: HashMap<String, i64>,
    month: String,
    used: i64,
    unsaved: i64,
}

#[durable_object]
pub struct Relay {
    state: State,
    /// Owner devices: the circle when one is set, else `OWNERS`.
    owners: HashSet<String>,
    circle: Option<Host>,
    monthly_bytes: i64,
    live: RefCell<Live>,
}

fn now() -> i64 {
    Date::now().as_millis() as i64
}

fn seat(socket: &WebSocket) -> Option<Seat> {
    socket.deserialize_attachment().ok().flatten()
}

fn close(socket: &WebSocket, reason: &str) {
    let _ = socket.close(Some(CLOSE_POLICY), Some(reason));
}

fn push(socket: &WebSocket, bytes: &[u8]) -> bool {
    socket.send_with_bytes(bytes).is_ok()
}

fn tell(socket: &WebSocket, status: u8) {
    if seat(socket).is_some_and(|seat| seat.v2) {
        push(socket, &wire::frame(wire::STATUS, &[status]));
    }
}

fn deny(socket: &WebSocket, reason: &str) {
    push(socket, &wire::denial(reason));
    close(socket, reason);
}

fn refused((status, reason): access::Refusal) -> Result<Response> {
    Response::error(reason, status)
}

impl DurableObject for Relay {
    fn new(state: State, env: Env) -> Self {
        let var = |name| env.var(name).map(|v| v.to_string()).unwrap_or_default();
        let owners = access::owners(&var("OWNERS"));
        let monthly_bytes = budget::monthly_bytes(&var("MONTHLY_GB")).unwrap_or(0);
        let circle = Setup::from_env(&env)
            .expect("the circle's settings were checked before the object was asked")
            .map(|setup| {
                Host::new(setup, env, &state.storage().sql()).expect("the circle's storage opens")
            });
        let relay = Relay {
            state,
            owners,
            circle,
            monthly_bytes,
            live: RefCell::default(),
        };
        relay.restore().expect("the relay's storage opens");
        relay
    }

    async fn fetch(&self, request: Request) -> Result<Response> {
        if request.method() == Method::Post {
            if request.path() == "/circle" {
                return self.statement(request).await;
            }
            return self.change(request).await;
        }
        let offered = request.headers().get("sec-websocket-protocol")?;
        let Some(version) = wire::pick_version(&offered.unwrap_or_default()) else {
            return Response::error("unsupported relay protocol", 400);
        };
        // One the relay has closed is still listed and holds no place.
        let sockets: Vec<WebSocket> = self
            .state
            .get_websockets()
            .into_iter()
            .filter(is_open)
            .collect();
        let signed_in = |socket: &&WebSocket| seat(socket).is_some_and(|seat| seat.id.is_some());
        let waiting = sockets.len() - sockets.iter().filter(signed_in).count();
        if sockets.len() >= MAX_SOCKETS || waiting >= MAX_WAITING {
            return Response::error("busy", 503);
        }
        let mut challenge = [0u8; 16];
        getrandom::fill(&mut challenge).map_err(|e| Error::RustError(e.to_string()))?;
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        pair.server.serialize_attachment(Seat {
            v2: version == wire::V2,
            since: now(),
            challenge: Some(hex::encode(challenge)),
            id: None,
        })?;
        pair.server
            .send_with_bytes(wire::frame(wire::SERVER_CHALLENGE, &challenge))?;
        self.wake(SIGN_IN_MS).await?;
        Ok(ResponseBuilder::new()
            .with_status(101)
            .with_header("sec-websocket-protocol", version)?
            .with_websocket(pair.client)
            .empty())
    }

    async fn alarm(&self) -> Result<Response> {
        let now = now();
        // The next check before anything that can fail.
        if !self.state.get_websockets().is_empty() {
            self.wake(CHECK_MS).await?;
        }
        if let Err(error) = self.save() {
            console_log!("relay: the count was not saved: {error}");
        }
        let mut next = None;
        for socket in self.state.get_websockets() {
            match self.close_if_refused(&socket, now).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => console_log!("relay: a connection was not checked: {error}"),
            }
            let signed_in = seat(&socket).is_some_and(|seat| seat.id.is_some());
            let wait = if signed_in { CHECK_MS } else { SIGN_IN_MS };
            next = Some(next.map_or(wait, |sooner: i64| sooner.min(wait)));
        }
        if let Some(wait) = next {
            self.wake(wait).await?;
        }
        Response::empty()
    }

    async fn websocket_message(
        &self,
        socket: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        let bytes = match message {
            WebSocketIncomingMessage::Binary(bytes)
                if !bytes.is_empty() && bytes.len() <= wire::MAX_FRAME_BYTES =>
            {
                bytes
            }
            _ => {
                close(&socket, "invalid frame");
                return Ok(());
            }
        };
        // A connection the server has closed may go on sending: nothing is done for it.
        if !is_open(&socket) {
            return Ok(());
        }
        let Some(seat) = seat(&socket) else {
            close(&socket, "invalid frame");
            return Ok(());
        };
        let Some(id) = &seat.id else {
            return self.sign_in(&socket, seat, &bytes).await;
        };
        match bytes[0] {
            wire::CLIENT_DATAGRAM | wire::CLIENT_DATAGRAM_BATCH => {
                if self.still_admitted(&socket, id).await? {
                    self.forward(&socket, id, bytes)?
                }
            }
            wire::PING if bytes.len() == 9 => {
                push(&socket, &wire::frame(wire::PONG, &bytes[1..]));
            }
            wire::PING | wire::PONG => {}
            _ => close(&socket, "invalid frame"),
        }
        Ok(())
    }

    async fn websocket_close(&self, socket: WebSocket, _: usize, _: String, _: bool) -> Result<()> {
        self.leave(&socket);
        Ok(())
    }

    async fn websocket_error(&self, socket: WebSocket, _: Error) -> Result<()> {
        self.leave(&socket);
        Ok(())
    }
}

impl Relay {
    fn run(&self, query: &str, values: Vec<SqlStorageValue>) -> Result<worker::SqlCursor> {
        self.state.storage().sql().exec(query, values)
    }

    /// Opens the storage, and finds the connections again after the object slept.
    fn restore(&self) -> Result<()> {
        self.run("CREATE TABLE IF NOT EXISTS access (id TEXT PRIMARY KEY, at INTEGER NOT NULL, until INTEGER, allowed INTEGER NOT NULL, signer TEXT)", vec![])?;
        // A table made before grants kept their signer.
        if self
            .run("SELECT signer FROM access LIMIT 0", vec![])
            .is_err()
        {
            self.run("ALTER TABLE access ADD COLUMN signer TEXT", vec![])?;
        }
        self.run(
            "CREATE TABLE IF NOT EXISTS usage (month TEXT PRIMARY KEY, bytes INTEGER NOT NULL)",
            vec![],
        )?;
        let month = month();
        let used = self.saved_use(&month)?;
        let mut seated: Vec<_> = self
            .state
            .get_websockets()
            .into_iter()
            .filter(is_open)
            .filter_map(|socket| seat(&socket).map(|seat| (seat, socket)))
            .collect();
        seated.sort_by_key(|(seat, _)| seat.since);
        let mut live = self.live.borrow_mut();
        live.month = month;
        live.used = used;
        for (seat, socket) in seated {
            if let Some(id) = seat.id {
                live.active.insert(id, socket);
            }
        }
        Ok(())
    }

    fn saved_use(&self, month: &str) -> Result<i64> {
        let rows: Vec<Usage> = self
            .run(
                "SELECT bytes FROM usage WHERE month = ?",
                vec![month.into()],
            )?
            .to_array()?;
        Ok(rows.first().map_or(0, |row| row.bytes))
    }

    fn save(&self) -> Result<()> {
        let mut live = self.live.borrow_mut();
        if live.unsaved > 0 {
            self.run(
                "INSERT INTO usage (month, bytes) VALUES (?1, ?2) ON CONFLICT(month) DO UPDATE SET bytes = ?2",
                vec![live.month.as_str().into(), live.used.into()],
            )?;
            live.unsaved = 0;
        }
        Ok(())
    }

    async fn owner(&self, id: &str, now: i64) -> Result<bool> {
        match &self.circle {
            Some(circle) => circle.admits(&self.state.storage().sql(), id, now).await,
            None => Ok(self.owners.contains(id)),
        }
    }

    async fn allows(&self, id: &str, now: i64) -> Result<bool> {
        if self.owner(id, now).await? {
            return Ok(true);
        }
        // A removal from the device list wins over the access list.
        if self
            .circle
            .as_ref()
            .is_some_and(|circle| circle.removed(id))
        {
            return Ok(false);
        }
        let rows: Vec<Entry> = self
            .run(
                "SELECT until, allowed, signer FROM access WHERE id = ?",
                vec![id.into()],
            )?
            .to_array()?;
        let Some(row) = rows
            .first()
            .filter(|row| row.allowed == 1 && row.until.is_none_or(|until| until > now))
        else {
            return Ok(false);
        };
        // With a circle a grant counts only while the device that signed it is admitted.
        match (&self.circle, &row.signer) {
            (None, _) => Ok(true),
            (Some(circle), Some(signer)) => {
                let admitted = circle
                    .has_device(&self.state.storage().sql(), signer, now)
                    .await?;
                // Seen removed, its grants are over for good.
                if circle.is_removed_device(signer) {
                    self.run(
                        "UPDATE access SET allowed = 0 WHERE signer = ?",
                        vec![signer.as_str().into()],
                    )?;
                }
                Ok(admitted)
            }
            (Some(_), None) => Ok(false),
        }
    }

    /// Is this sender still admitted? Asked again every few seconds; a refused one is closed.
    async fn still_admitted(&self, socket: &WebSocket, id: &str) -> Result<bool> {
        let now = now();
        let checked = self.live.borrow().admitted.get(id).copied();
        if checked.is_some_and(|at| now - at < ADMITTED_MS) {
            return Ok(true);
        }
        if self.close_if_refused(socket, now).await? {
            return Ok(false);
        }
        self.live.borrow_mut().admitted.insert(id.to_owned(), now);
        Ok(true)
    }

    async fn wake(&self, after: i64) -> Result<()> {
        let storage = self.state.storage();
        if storage
            .get_alarm()
            .await?
            .is_none_or(|at| at > now() + after)
        {
            storage
                .set_alarm(Duration::from_millis(after as u64))
                .await?;
        }
        Ok(())
    }

    async fn change(&self, mut request: Request) -> Result<Response> {
        let headers = request.headers();
        let header = |name| headers.get(name).map(Option::unwrap_or_default);
        let key = header("x-relay-key")?;
        let owner = self.owner(&key, now()).await?;
        let signer = match access::signer(&key, &header("x-relay-signature")?, owner) {
            Ok(signer) => signer,
            Err(no) => return refused(no),
        };
        let announced = header("content-length")?.parse::<usize>().unwrap_or(0);
        if announced > access::MAX_BODY_BYTES {
            return refused((413, "too large"));
        }
        let url = request.url()?;
        let host = match (url.host_str().unwrap_or_default(), url.port()) {
            (host, Some(port)) => format!("{host}:{port}"),
            (host, None) => host.to_owned(),
        };
        let body = request.bytes().await?;
        let now = now();
        let changes = match access::signed_changes(&signer, &host, &body, now) {
            Ok(changes) => changes,
            Err(no) => return refused(no),
        };
        // Kept by the device and not by its endpoint, which may change.
        let grantor = self
            .circle
            .as_ref()
            .and_then(|circle| circle.device_of(&key))
            .map_or_else(|| key.clone(), |device| device.as_str().to_owned());
        self.state
            .storage()
            .transaction_sync(|| changes.iter().try_for_each(|one| self.apply(one, &grantor)))?;
        self.live.borrow_mut().admitted.clear();
        let closed = self.close_refused(now).await?;
        Response::from_json(&Applied {
            applied: changes.len(),
            closed,
        })
    }

    /// A device's statement of its endpoint. The signature is the authorization.
    async fn statement(&self, mut request: Request) -> Result<Response> {
        let Some(circle) = &self.circle else {
            return Response::error("no circle is set", 404);
        };
        let announced = request.headers().get("content-length")?;
        if announced.and_then(|n| n.parse::<usize>().ok()) > Some(MAX_STATEMENT_BYTES) {
            return refused((413, "too large"));
        }
        let body = request.bytes().await?;
        if body.len() > MAX_STATEMENT_BYTES {
            return refused((413, "too large"));
        }
        let Ok(statement) = serde_json::from_slice::<EndpointStatement>(&body) else {
            return refused((400, "not a statement"));
        };
        let now = now();
        if let Err(why) = circle
            .bind(&self.state.storage().sql(), &statement, now)
            .await?
        {
            return Response::error(why.to_string(), 403);
        }
        // A device that named a new endpoint leaves the old one.
        let closed = self.close_refused(now).await?;
        Response::from_json(&Applied { applied: 1, closed })
    }

    async fn close_refused(&self, now: i64) -> Result<usize> {
        let mut closed = 0;
        for socket in self.state.get_websockets() {
            closed += usize::from(self.close_if_refused(&socket, now).await?);
        }
        Ok(closed)
    }

    /// The latest change to a device wins, and a refusal wins a tie, so an old one changes nothing.
    /// No entry is ever deleted: without it, an older grant would count as new.
    fn apply(&self, one: &Change, signer: &str) -> Result<()> {
        // A grant as new as the one held takes over its signer, so another owner can vouch for it again.
        self.run(
            "INSERT INTO access (id, at, until, allowed, signer) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET at = ?2, signer = ?5,
               allowed = CASE WHEN ?2 = at THEN MIN(?4, allowed) ELSE ?4 END,
               until = CASE WHEN ?2 = at THEN NULLIF(MIN(COALESCE(?3, 9223372036854775807), COALESCE(until, 9223372036854775807)), 9223372036854775807) ELSE ?3 END
             WHERE ?2 >= at",
            vec![
                one.id.as_str().into(),
                one.at.into(),
                one.until.into(),
                i64::from(one.allowed).into(),
                signer.into(),
            ],
        )?;
        Ok(())
    }

    async fn close_if_refused(&self, socket: &WebSocket, now: i64) -> Result<bool> {
        let reason = match seat(socket) {
            Some(Seat { id: Some(id), .. }) if self.allows(&id, now).await? => return Ok(false),
            // No list has been read yet: nothing is known against a device no removal has named.
            Some(Seat { id: Some(id), .. }) if self.kept_unread(&id, now)? => return Ok(false),
            Some(Seat {
                id: None, since, ..
            }) if now - since < SIGN_IN_MS => return Ok(false),
            Some(Seat { id: Some(_), .. }) => "access removed",
            _ => "sign-in timed out",
        };
        close(socket, reason);
        self.leave(socket);
        Ok(true)
    }

    /// No list since the object woke: what was let in stays while the last list taken is young enough, unless a
    /// removal names it or its own grant has ended or says no.
    fn kept_unread(&self, id: &str, now: i64) -> Result<bool> {
        let Some(circle) = &self.circle else {
            return Ok(false);
        };
        if !circle.unread_but_recent(now) || circle.removed(id) {
            return Ok(false);
        }
        let rows: Vec<Entry> = self
            .run(
                "SELECT until, allowed, signer FROM access WHERE id = ?",
                vec![id.into()],
            )?
            .to_array()?;
        Ok(rows
            .first()
            .is_none_or(|row| row.allowed == 1 && row.until.is_none_or(|until| until > now)))
    }

    async fn sign_in(&self, socket: &WebSocket, seat: Seat, bytes: &[u8]) -> Result<()> {
        let challenge = seat.challenge.as_deref().and_then(unhex);
        // One try, taken before the circle may be read: another frame finds no challenge.
        socket.serialize_attachment(Seat {
            challenge: None,
            ..seat.clone()
        })?;
        let device = challenge.and_then(|challenge| wire::proven_device(bytes, &challenge));
        let id = device.map(hex::encode);
        let allowed = match &id {
            Some(id) => self.allows(id, now()).await?,
            None => false,
        };
        if !is_open(socket) {
            return Ok(());
        }
        socket.serialize_attachment(Seat {
            challenge: None,
            id: id.clone().filter(|_| allowed),
            ..seat
        })?;
        let Some(id) = id else {
            deny(socket, "signature invalid");
            return Ok(());
        };
        if !allowed {
            deny(socket, "not authorized");
            return Ok(());
        }
        let before = self.live.borrow_mut().active.insert(id, socket.clone());
        if let Some(before) = before.filter(|before| before != socket) {
            tell(&before, wire::STATUS_SAME_ENDPOINT_CONNECTED);
        }
        socket.send_with_bytes([wire::SERVER_CONFIRMS_AUTH])
    }

    fn forward(&self, socket: &WebSocket, from: &str, mut bytes: Vec<u8>) -> Result<()> {
        let Some(to) = unhex::<KEY_BYTES>(from).and_then(|from| wire::restamp(&mut bytes, &from))
        else {
            close(socket, "invalid frame");
            return Ok(());
        };
        let to = hex::encode(to);
        let target = self.live.borrow().active.get(&to).cloned();
        let Some(target) = target else {
            return Ok(());
        };
        if !self.spend(socket, from, bytes.len() as i64)? || !push(&target, &bytes) {
            return Ok(());
        }
        let mut live = self.live.borrow_mut();
        match live.sent_to.get_mut(from) {
            Some(peers) if peers.contains(&to) => {}
            Some(peers) => {
                peers.insert(to);
            }
            None => {
                live.sent_to.insert(from.to_owned(), HashSet::from([to]));
            }
        }
        Ok(())
    }

    fn spend(&self, socket: &WebSocket, id: &str, size: i64) -> Result<bool> {
        let now = now();
        let month = month();
        if self.live.borrow().month != month {
            self.save()?;
            let used = self.saved_use(&month)?;
            let mut live = self.live.borrow_mut();
            live.month = month;
            live.used = used;
        }
        let mut live = self.live.borrow_mut();
        let within = live.used + size <= self.monthly_bytes;
        if !live.buckets.contains_key(id) {
            live.buckets.insert(id.to_owned(), Bucket::new(now));
        }
        let Some(bucket) = live.buckets.get_mut(id) else {
            return Ok(false);
        };
        if !within || !bucket.take(size, now) {
            let first = !std::mem::replace(&mut bucket.told, true);
            drop(live);
            if first {
                tell(socket, wire::STATUS_RATE_LIMITED);
            }
            return Ok(false);
        }
        bucket.told = false;
        live.used += size;
        live.unsaved += size;
        let due = live.unsaved >= SAVE_BYTES;
        drop(live);
        if due {
            self.save()?;
        }
        Ok(true)
    }

    /// Hands the device to its newest other connection, or tells the devices it sent to that it left.
    fn leave(&self, socket: &WebSocket) {
        let Some(id) = seat(socket).and_then(|seat| seat.id) else {
            return;
        };
        if self.live.borrow().active.get(&id) != Some(socket) {
            return;
        }
        let next = self
            .state
            .get_websockets()
            .into_iter()
            .filter(|other| other != socket && is_open(other))
            .filter_map(|other| seat(&other).map(|seat| (seat, other)))
            .filter(|(seat, _)| seat.id.as_ref() == Some(&id))
            .max_by_key(|(seat, _)| seat.since);
        let mut live = self.live.borrow_mut();
        if let Some((_, next)) = next {
            live.active.insert(id, next.clone());
            drop(live);
            tell(&next, wire::STATUS_HEALTHY);
            return;
        }
        live.active.remove(&id);
        live.buckets.remove(&id);
        live.admitted.remove(&id);
        let peers = live.sent_to.remove(&id).unwrap_or_default();
        let there: Vec<WebSocket> = peers
            .iter()
            .filter_map(|peer| live.active.get(peer).cloned())
            .collect();
        drop(live);
        if let Some(key) = unhex::<KEY_BYTES>(&id) {
            for peer in there {
                push(&peer, &wire::frame(wire::ENDPOINT_GONE, &key));
            }
        }
    }
}

fn is_open(socket: &WebSocket) -> bool {
    let socket: &worker::web_sys::WebSocket = socket.as_ref();
    socket.ready_state() == OPEN
}

/// This month in UTC, `2026-12`.
fn month() -> String {
    let iso: String = worker::js_sys::Date::new_0().to_iso_string().into();
    iso.chars().take(7).collect()
}
