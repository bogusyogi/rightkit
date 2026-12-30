//! One session: a Durable Object that passes sealed envelopes between a computer and its phone.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use rightkit_circle_list::host::Setup;
use serde::{Deserialize, Serialize};
use worker::{
    durable_object, DurableObject, Env, Error, Request, Response, ResponseBuilder, Result,
    SqlStorageValue, State, WebSocket, WebSocketIncomingMessage, WebSocketPair,
};

use crate::queue::{self, Bucket};
use crate::{auth, now};

const OPEN: u16 = 1;
const CLOSE_NORMAL: u16 = 1000;
const CLOSE_POLICY: u16 = 1008;
/// How often an open session is checked against the circle again.
const CHECK_MS: u64 = 60_000;

/// What the runtime keeps with a connection while the object sleeps.
#[derive(Serialize, Deserialize)]
struct Seat {
    computer: String,
    id: String,
}

impl Seat {
    fn is_computer(&self) -> bool {
        self.id == self.computer
    }
}

#[derive(Deserialize)]
struct Phone {
    id: String,
}

#[derive(Deserialize)]
struct Waiting {
    count: i64,
    bytes: i64,
}

#[derive(Deserialize)]
struct Envelope {
    body: String,
}

/// What the ledger says of a device in this session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Grant {
    Yes,
    No,
    /// No list has been read yet: nothing is ended for it.
    Unknown,
}

#[durable_object]
pub struct Room {
    state: State,
    env: Env,
    buckets: RefCell<HashMap<String, Bucket>>,
}

fn seat(socket: &WebSocket) -> Option<Seat> {
    socket.deserialize_attachment().ok().flatten()
}

fn say(socket: &WebSocket, word: &str) {
    let _ = socket.send_with_str(word);
}

fn close(socket: &WebSocket, code: u16, reason: &str) {
    let _ = socket.close(Some(code), Some(reason));
}

fn is_open(socket: &WebSocket) -> bool {
    let socket: &worker::web_sys::WebSocket = socket.as_ref();
    socket.ready_state() == OPEN
}

impl DurableObject for Room {
    fn new(state: State, env: Env) -> Self {
        Room {
            state,
            env,
            buckets: RefCell::default(),
        }
    }

    async fn fetch(&self, request: Request) -> Result<Response> {
        let path = request.path();
        let Some((computer, _)) = auth::room(&path) else {
            return Response::error("not found", 404);
        };
        let id = request.headers().get("x-signal-key")?.unwrap_or_default();
        let seat = Seat {
            computer: computer.to_owned(),
            id,
        };
        if let Some(no) = self.admit(&seat).await? {
            return Response::error(no.1, no.0);
        }
        let is_computer = seat.is_computer();
        if !is_computer {
            if self.peer(&seat).is_none() {
                return Response::error("host_unavailable", 503);
            }
            self.open()?;
            let rows: Vec<Phone> = self.run("SELECT id FROM phone", vec![])?.to_array()?;
            match rows.first() {
                Some(phone) if phone.id != seat.id => return Response::error("session_taken", 409),
                Some(_) => {}
                None => {
                    self.run(
                        "INSERT INTO phone (id) VALUES (?)",
                        vec![seat.id.as_str().into()],
                    )?;
                }
            }
        }
        for before in self.state.get_websockets() {
            if self::seat(&before).is_some_and(|other| other.id == seat.id) {
                close(&before, CLOSE_POLICY, "replaced");
            }
        }
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        pair.server.serialize_attachment(&seat)?;
        if let Some(peer) = self.peer(&seat) {
            say(&peer, "peer_joined");
            say(&pair.server, "peer_joined");
        }
        if !is_computer {
            self.deliver(&pair.server)?;
        }
        if self.circled() {
            self.wake(CHECK_MS).await?;
        }
        Ok(ResponseBuilder::new()
            .with_status(101)
            .with_websocket(pair.client)
            .empty())
    }

    async fn alarm(&self) -> Result<Response> {
        let circled = self.circled();
        // The next check is set before this one: a check that fails must not be the last.
        if circled {
            self.wake(CHECK_MS).await?;
        }
        if circled && self.recheck().await? {
            return Response::empty();
        }
        self.open()?;
        self.expire()?;
        let rows: Vec<Waiting> = self.waiting()?;
        let open = !self.state.get_websockets().is_empty();
        let waiting = rows.first().is_some_and(|row| row.count > 0);
        if !open && !waiting {
            self.forget().await?;
        } else if waiting {
            self.wake(queue::TTL_MS as u64).await?;
        }
        Response::empty()
    }

    async fn websocket_message(
        &self,
        socket: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        // A connection the server has closed may go on sending: nothing is done for it.
        if !is_open(&socket) {
            return Ok(());
        }
        let Some(seat) = seat(&socket) else {
            close(&socket, CLOSE_POLICY, "invalid frame");
            return Ok(());
        };
        let envelope = match message {
            WebSocketIncomingMessage::Binary(bytes) => bytes,
            WebSocketIncomingMessage::String(word) if word == "close" => return self.end().await,
            WebSocketIncomingMessage::String(_) => {
                close(&socket, CLOSE_POLICY, "invalid frame");
                return Ok(());
            }
        };
        if envelope.len() > queue::MAX_ENVELOPE_BYTES {
            say(&socket, "too_large");
            return Ok(());
        }
        let time = now();
        let within = self
            .buckets
            .borrow_mut()
            .entry(seat.id.clone())
            .or_insert_with(|| Bucket::new(time))
            .take(time);
        if !within {
            say(&socket, "rate_limited");
            return Ok(());
        }
        let phone = if seat.is_computer() {
            self.open()?;
            let rows: Vec<Phone> = self.run("SELECT id FROM phone", vec![])?.to_array()?;
            rows.into_iter().next().map(|phone| phone.id)
        } else {
            Some(seat.id.clone())
        };
        // A sender no longer admitted loses its own connection; a computer's ends the session with it.
        if self.granted(&seat.computer, &seat.id).await? == Grant::No {
            say(&socket, "not_granted");
            if seat.is_computer() {
                return self.end().await;
            }
            close(&socket, CLOSE_POLICY, "not_granted");
            return Ok(());
        }
        // Nothing is passed or kept for a phone that was removed, and the computer's session goes on.
        if let Some(phone) = phone.filter(|_| seat.is_computer()) {
            if self.granted(&seat.computer, &phone).await? == Grant::No {
                self.close_device(&phone, "not_granted");
                say(&socket, "not_granted");
                return Ok(());
            }
        }
        match self.peer(&seat) {
            Some(peer) => peer.send_with_bytes(&envelope)?,
            None if seat.is_computer() => {
                if !self.keep(&envelope).await? {
                    say(&socket, "queue_full");
                }
            }
            None => say(&socket, "host_unavailable"),
        }
        Ok(())
    }

    async fn websocket_close(&self, socket: WebSocket, _: usize, _: String, _: bool) -> Result<()> {
        self.leave(&socket).await
    }

    async fn websocket_error(&self, socket: WebSocket, _: Error) -> Result<()> {
        self.leave(&socket).await
    }
}

impl Room {
    fn run(&self, query: &str, values: Vec<SqlStorageValue>) -> Result<worker::SqlCursor> {
        self.state.storage().sql().exec(query, values)
    }

    /// Makes the tables, which `delete_all` takes away.
    fn open(&self) -> Result<()> {
        self.run(
            "CREATE TABLE IF NOT EXISTS phone (id TEXT PRIMARY KEY)",
            vec![],
        )?;
        self.run(
            "CREATE TABLE IF NOT EXISTS envelope (n INTEGER PRIMARY KEY, at INTEGER NOT NULL, size INTEGER NOT NULL, body TEXT NOT NULL)",
            vec![],
        )?;
        Ok(())
    }

    /// Asks the ledger whether this device may join, which also counts its joins.
    async fn admit(&self, seat: &Seat) -> Result<Option<auth::Refusal>> {
        let status = self.ask("join", &seat.computer, &seat.id).await?;
        Ok(match status {
            200 => None,
            429 => Some((429, "rate_limited")),
            _ => Some((403, "not_granted")),
        })
    }

    async fn granted(&self, computer: &str, phone: &str) -> Result<Grant> {
        Ok(match self.ask("granted", computer, phone).await? {
            200 => Grant::Yes,
            503 => Grant::Unknown,
            _ => Grant::No,
        })
    }

    fn close_device(&self, id: &str, reason: &str) {
        for socket in self.state.get_websockets() {
            if is_open(&socket) && seat(&socket).is_some_and(|seat| seat.id == id) {
                say(&socket, reason);
                close(&socket, CLOSE_POLICY, reason);
            }
        }
    }

    async fn ask(&self, what: &str, computer: &str, id: &str) -> Result<u16> {
        let ledger = self.env.durable_object("LEDGER")?.get_by_name("ledger")?;
        let url = format!("https://ledger/internal/{what}/{computer}/{id}");
        Ok(ledger.fetch_with_str(&url).await?.status_code())
    }

    /// The open connection of the other end.
    fn peer(&self, of: &Seat) -> Option<WebSocket> {
        self.state.get_websockets().into_iter().find(|socket| {
            is_open(socket)
                && seat(socket).is_some_and(|other| other.is_computer() != of.is_computer())
        })
    }

    fn expire(&self) -> Result<()> {
        self.run(
            "DELETE FROM envelope WHERE at <= ?",
            vec![(now() - queue::TTL_MS).into()],
        )?;
        Ok(())
    }

    fn waiting(&self) -> Result<Vec<Waiting>> {
        self.run(
            "SELECT COUNT(*) AS count, COALESCE(SUM(size), 0) AS bytes FROM envelope",
            vec![],
        )?
        .to_array()
    }

    async fn keep(&self, envelope: &[u8]) -> Result<bool> {
        self.open()?;
        self.expire()?;
        let waiting = self.waiting()?;
        let fits = waiting
            .first()
            .is_some_and(|row| queue::fits(row.count, row.bytes, envelope.len()));
        if fits {
            self.run(
                "INSERT INTO envelope (at, size, body) VALUES (?, ?, ?)",
                vec![
                    now().into(),
                    (envelope.len() as i64).into(),
                    hex::encode(envelope).into(),
                ],
            )?;
            self.wake(queue::TTL_MS as u64).await?;
        }
        Ok(fits)
    }

    fn deliver(&self, phone: &WebSocket) -> Result<()> {
        self.expire()?;
        let rows: Vec<Envelope> = self
            .run("SELECT body FROM envelope ORDER BY n", vec![])?
            .to_array()?;
        for row in rows {
            let bytes = hex::decode(row.body).map_err(|e| Error::RustError(e.to_string()))?;
            phone.send_with_bytes(bytes)?;
        }
        self.run("DELETE FROM envelope", vec![])?;
        Ok(())
    }

    fn circled(&self) -> bool {
        matches!(Setup::from_env(&self.env), Ok(Some(_)))
    }

    /// Ends what the circle no longer allows; `true` when the whole session ended.
    async fn recheck(&self) -> Result<bool> {
        for socket in self.state.get_websockets().into_iter().filter(is_open) {
            let Some(seat) = seat(&socket) else {
                continue;
            };
            if self.granted(&seat.computer, &seat.id).await? == Grant::No {
                if seat.is_computer() {
                    self.end().await?;
                    return Ok(true);
                }
                close(&socket, CLOSE_POLICY, "not_granted");
            }
        }
        Ok(false)
    }

    /// Sets the alarm no later than `after` ms from now.
    async fn wake(&self, after: u64) -> Result<()> {
        let storage = self.state.storage();
        let at = now() + after as i64;
        if storage.get_alarm().await?.is_none_or(|set| set > at) {
            storage.set_alarm(Duration::from_millis(after)).await?;
        }
        Ok(())
    }

    /// Ends the session: both connections and every row.
    async fn end(&self) -> Result<()> {
        for socket in self.state.get_websockets() {
            close(&socket, CLOSE_NORMAL, "session closed");
        }
        self.forget().await
    }

    /// Every row goes, and the alarm with them, or an empty room would wake for ever.
    async fn forget(&self) -> Result<()> {
        let storage = self.state.storage();
        storage.delete_alarm().await?;
        storage.delete_all().await
    }

    async fn leave(&self, socket: &WebSocket) -> Result<()> {
        let Some(seat) = seat(socket) else {
            return Ok(());
        };
        let replaced = self.state.get_websockets().iter().any(|other| {
            other != socket && is_open(other) && self::seat(other).is_some_and(|o| o.id == seat.id)
        });
        if replaced {
            return Ok(());
        }
        let peer = self.peer(&seat);
        if seat.is_computer() {
            if let Some(phone) = peer {
                say(&phone, "host_unavailable");
            }
            return self.end().await;
        }
        if let Some(computer) = peer {
            say(&computer, "peer_left");
        }
        Ok(())
    }
}
