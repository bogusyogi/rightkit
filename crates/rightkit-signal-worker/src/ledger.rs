//! One Durable Object for the owner: the phones each computer lets in, and the relay budget.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use rightkit_circle_list::host::{Host, Setup, MAX_STATEMENT_BYTES};
use rightkit_circle_list::EndpointStatement;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use worker::{
    durable_object, DurableObject, Env, Error, Fetch, Headers, Method, Request, RequestInit,
    Response, Result, SqlStorageValue, State,
};

use crate::auth::{self, Grant, Refusal};
use crate::queue::Bucket;
use crate::turn::{self, Held, Issue};
use crate::{now, refused, signed_by};

const PROVIDER: &str = "https://rtc.live.cloudflare.com/v1/turn/keys";
/// How often live relay credentials are checked against the circle.
const SWEEP_MS: u64 = 60_000;
const KEPT_MS: i64 = 32 * 24 * 60 * 60 * 1000;

#[derive(Deserialize)]
struct Session {
    id: String,
    computer: String,
    phone: String,
    state: String,
    started: i64,
    expires: i64,
    reserved: i64,
    relayed: i64,
    usernames: String,
}

#[derive(Deserialize)]
struct Total {
    bytes: i64,
}

#[derive(Deserialize)]
struct Ask {
    session: String,
    phone: String,
    relayed_bytes: u32,
}

#[derive(Deserialize)]
struct End {
    session: String,
    relayed_bytes: u32,
}

#[derive(Serialize)]
struct Issued {
    #[serde(rename = "iceServers")]
    ice_servers: Value,
    expires: i64,
}

#[durable_object]
pub struct Ledger {
    state: State,
    env: Env,
    /// Owner computers: the circle when one is set, else `OWNERS`.
    circle: Option<Host>,
    joins: RefCell<HashMap<String, Bucket>>,
}

impl DurableObject for Ledger {
    fn new(state: State, env: Env) -> Self {
        let circle = Setup::from_env(&env)
            .expect("the circle's settings were checked before the object was asked")
            .map(|setup| {
                Host::new(setup, env.clone(), &state.storage().sql())
                    .expect("the circle's storage opens")
            });
        Ledger {
            state,
            env,
            circle,
            joins: RefCell::default(),
        }
    }

    async fn alarm(&self) -> Result<Response> {
        self.open()?;
        // The next sweep is set before this one: a sweep that fails must not be the last.
        self.watch().await?;
        self.sweep().await?;
        Response::empty()
    }

    async fn fetch(&self, mut request: Request) -> Result<Response> {
        self.open()?;
        let path = request.path();
        if let Some(rest) = path.strip_prefix("/internal/") {
            return self.internal(rest).await;
        }
        let announced = request.headers().get("content-length")?;
        if announced.and_then(|n| n.parse::<usize>().ok()) > Some(auth::MAX_BODY_BYTES) {
            return refused((413, "too large"));
        }
        let body = request.bytes().await?;
        if body.len() > auth::MAX_BODY_BYTES {
            return refused((413, "too large"));
        }
        if path == "/circle" {
            return self.statement(&body).await;
        }
        let device = match signed_by(&request, &body)? {
            Ok(device) => device,
            Err(no) => return refused(no),
        };
        if !self.is_owner(&device).await? {
            return refused((403, "not an owner device"));
        }
        match (request.method(), path.as_str()) {
            (Method::Post, "/access") => self.access(&device, &body).await,
            (Method::Post, "/turn") => match serde_json::from_slice(&body) {
                Ok(ask) => self.turn(&device, ask).await,
                Err(_) => refused((400, "malformed")),
            },
            (Method::Post, "/turn/revoke") => match serde_json::from_slice::<End>(&body) {
                Ok(end) => self.revoke_route(&device, end).await,
                Err(_) => refused((400, "malformed")),
            },
            _ => refused((404, "not found")),
        }
    }
}

impl Ledger {
    fn run(&self, query: &str, values: Vec<SqlStorageValue>) -> Result<worker::SqlCursor> {
        self.state.storage().sql().exec(query, values)
    }

    fn open(&self) -> Result<()> {
        self.run("CREATE TABLE IF NOT EXISTS access (computer TEXT NOT NULL, phone TEXT NOT NULL, at INTEGER NOT NULL, until INTEGER, allowed INTEGER NOT NULL, turn INTEGER NOT NULL, PRIMARY KEY (computer, phone))", vec![])?;
        self.run("CREATE TABLE IF NOT EXISTS session (id TEXT PRIMARY KEY, computer TEXT NOT NULL, phone TEXT NOT NULL, state TEXT NOT NULL, started INTEGER NOT NULL, expires INTEGER NOT NULL, month TEXT NOT NULL, reserved INTEGER NOT NULL, relayed INTEGER NOT NULL, usernames TEXT NOT NULL)", vec![])?;
        Ok(())
    }

    async fn is_owner(&self, id: &str) -> Result<bool> {
        match &self.circle {
            Some(circle) => circle.admits(&self.state.storage().sql(), id, now()).await,
            None => Ok(auth::owners(&self.env.var("OWNERS")?.to_string()).contains(id)),
        }
    }

    /// A device's statement of its endpoint. The signature is the authorization.
    async fn statement(&self, body: &[u8]) -> Result<Response> {
        let Some(circle) = &self.circle else {
            return refused((404, "no circle is set"));
        };
        if body.len() > MAX_STATEMENT_BYTES {
            return refused((413, "too large"));
        }
        let Ok(statement) = serde_json::from_slice::<EndpointStatement>(body) else {
            return refused((400, "not a statement"));
        };
        match circle
            .bind(&self.state.storage().sql(), &statement, now())
            .await?
        {
            Ok(()) => Response::from_json(&json!({ "applied": 1 })),
            Err(why) => Response::error(why.to_string(), 403),
        }
    }

    fn grant(&self, computer: &str, phone: &str) -> Result<Option<Grant>> {
        let rows: Vec<Grant> = self
            .run(
                "SELECT at, until, allowed, turn FROM access WHERE computer = ? AND phone = ?",
                vec![computer.into(), phone.into()],
            )?
            .to_array()?;
        Ok(rows.first().copied())
    }

    /// `join/<computer>/<device>`, `granted/<computer>/<device>` and `owner/<computer>/<computer>`,
    /// asked by the Worker and its rooms only.
    async fn internal(&self, path: &str) -> Result<Response> {
        let mut parts = path.split('/');
        let (Some(what), Some(computer), Some(id)) = (parts.next(), parts.next(), parts.next())
        else {
            return refused((404, "not found"));
        };
        let time = now();
        let owner = self.is_owner(computer).await?;
        // No list read since waking: nobody new is let in, and what was stays while the last list taken is young
        // enough and the phone's own grant still stands.
        if self.recently_unread(time)
            && !self.removed(computer)
            && !self.removed(id)
            && (id == computer
                || self
                    .grant(computer, id)?
                    .is_some_and(|grant| grant.lets_in(time)))
        {
            return refused((503, "list_unavailable"));
        }
        if self.circle.is_some() && (!owner || self.removed(id)) {
            self.sweep().await?;
        }
        let allowed = owner
            && (id == computer
                || (!self.removed(id)
                    && self
                        .grant(computer, id)?
                        .is_some_and(|grant| grant.lets_in(time))));
        if !allowed {
            return refused((403, "not_granted"));
        }
        let within = what != "join"
            || self
                .joins
                .borrow_mut()
                .entry(id.to_owned())
                .or_insert_with(|| Bucket::new(time))
                .take(time);
        if !within {
            return refused((429, "rate_limited"));
        }
        Response::empty()
    }

    /// A circle is set, its list has not been read since the object woke, and the last one taken is not too old.
    fn recently_unread(&self, now: i64) -> bool {
        self.circle
            .as_ref()
            .is_some_and(|circle| circle.unread_but_recent(now))
    }

    /// Did a removed device name this id? A removal wins over any grant.
    fn removed(&self, id: &str) -> bool {
        self.circle
            .as_ref()
            .is_some_and(|circle| circle.removed(id))
    }

    fn live_sessions(&self) -> Result<Vec<Session>> {
        self.run(
            "SELECT * FROM session WHERE state != ? AND expires > ?",
            vec![turn::CLOSED.into(), now().into()],
        )?
        .to_array()
    }

    /// Ends the relay credentials whose computer or phone the circle no longer allows.
    async fn sweep(&self) -> Result<()> {
        let mut result = Ok(());
        for session in self.live_sessions()? {
            let owner = self.is_owner(&session.computer).await?;
            let gone = (!owner && !self.recently_unread(now()))
                || self.removed(&session.computer)
                || self.removed(&session.phone);
            if gone {
                // One that fails is tried again in a minute, and does not keep the others alive.
                result = result.and(self.revoke(&session.id).await.map(drop));
            }
        }
        result
    }

    /// Looks again in a minute while any credential lives, so a removal nobody asks about ends it.
    async fn watch(&self) -> Result<()> {
        if self.circle.is_none() || self.live_sessions()?.is_empty() {
            return Ok(());
        }
        let storage = self.state.storage();
        if storage.get_alarm().await?.is_none() {
            storage.set_alarm(Duration::from_millis(SWEEP_MS)).await?;
        }
        Ok(())
    }

    async fn access(&self, computer: &str, body: &[u8]) -> Result<Response> {
        let time = now();
        let changes = match auth::changes(body, time) {
            Ok(changes) => changes,
            Err(no) => return refused(no),
        };
        self.state.storage().transaction_sync(|| {
            changes.iter().try_for_each(|one| {
                let grant = Grant::after(self.grant(computer, &one.id)?, one);
                self.run(
                    "INSERT INTO access (computer, phone, at, until, allowed, turn) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(computer, phone) DO UPDATE SET at = ?3, until = ?4, allowed = ?5, turn = ?6",
                    vec![
                        computer.into(),
                        one.id.as_str().into(),
                        grant.at.into(),
                        grant.until.into(),
                        grant.allowed.into(),
                        grant.turn.into(),
                    ],
                )
                .map(drop)
            })
        })?;
        let mut unresolved = 0;
        let live: Vec<Session> = self
            .run(
                "SELECT * FROM session WHERE computer = ? AND state != ? AND expires > ?",
                vec![computer.into(), turn::CLOSED.into(), time.into()],
            )?
            .to_array()?;
        for session in live {
            let relays = self
                .grant(computer, &session.phone)?
                .is_some_and(|grant| grant.lets_relay(time))
                && !self.removed(&session.phone);
            if !relays && !self.revoke(&session.id).await? {
                unresolved += 1;
            }
        }
        Response::from_json(&json!({ "applied": changes.len(), "unresolved": unresolved }))
    }

    fn session(&self, id: &str) -> Result<Option<Session>> {
        let rows: Vec<Session> = self
            .run("SELECT * FROM session WHERE id = ?", vec![id.into()])?
            .to_array()?;
        Ok(rows.into_iter().next())
    }

    fn secrets(&self) -> Option<(String, String)> {
        let secret = |name| {
            let value = self.env.secret(name).ok()?.to_string();
            (!value.is_empty()).then_some(value)
        };
        Some((secret("TURN_KEY_ID")?, secret("TURN_KEY_API_TOKEN")?))
    }

    /// Reserves the budget and marks the session pending, all or nothing.
    fn reserve(&self, computer: &str, ask: &Ask) -> Result<std::result::Result<i64, Refusal>> {
        let time = now();
        let month = month();
        let allowance = turn::monthly_bytes(&self.env.var("MONTHLY_GB")?.to_string());
        let Some(allowance) = allowance else {
            return Ok(Err((503, "MONTHLY_GB is not an amount")));
        };
        let relays = self
            .grant(computer, &ask.phone)?
            .is_some_and(|grant| grant.lets_relay(time))
            && !self.removed(&ask.phone);
        if !relays {
            return Ok(Err((403, "turn_not_granted")));
        }
        self.run(
            "DELETE FROM session WHERE started < ?",
            vec![(time - KEPT_MS).into()],
        )?;
        let held = self.session(&ask.session)?;
        if held
            .as_ref()
            .is_some_and(|s| s.computer != computer || s.phone != ask.phone)
        {
            return Ok(Err((409, "session_taken")));
        }
        let others: Vec<Total> = self
            .run(
                "SELECT COUNT(*) AS bytes FROM session WHERE id != ? AND state != ? AND expires > ?",
                vec![
                    ask.session.as_str().into(),
                    turn::CLOSED.into(),
                    time.into(),
                ],
            )?
            .to_array()?;
        let used: Vec<Total> = self
            .run(
                "SELECT COALESCE(SUM(MAX(reserved, relayed * 2)), 0) AS bytes FROM session WHERE month = ?",
                vec![month.as_str().into()],
            )?
            .to_array()?;
        let (Some(others), Some(used)) = (others.first(), used.first()) else {
            return Ok(Err((500, "ledger_unreadable")));
        };
        let ttl = match turn::reserve(
            held.as_ref().map(|s| Held {
                state: &s.state,
                started: s.started,
            }),
            held.as_ref().map_or(0, |s| s.expires),
            others.bytes > 0,
            used.bytes,
            allowance,
            time,
        ) {
            Ok(ttl) => ttl,
            Err(no) => return Ok(Err(no)),
        };
        let (started, reserved, relayed, usernames) =
            held.as_ref().map_or((time, 0, 0, "[]"), |s| {
                (s.started, s.reserved, s.relayed, s.usernames.as_str())
            });
        let relayed = relayed.max(ask.relayed_bytes.into());
        let reserved = turn::counted(reserved + turn::RESERVE_BYTES, relayed);
        self.run(
            "INSERT OR REPLACE INTO session (id, computer, phone, state, started, expires, month, reserved, relayed, usernames) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            vec![
                ask.session.as_str().into(),
                computer.into(),
                ask.phone.as_str().into(),
                turn::PENDING.into(),
                started.into(),
                (time + ttl * 1000).into(),
                month.into(),
                reserved.into(),
                relayed.into(),
                usernames.into(),
            ],
        )?;
        Ok(Ok(ttl))
    }

    async fn turn(&self, computer: &str, ask: Ask) -> Result<Response> {
        if auth::unhex::<16>(&ask.session).is_none() || auth::unhex::<32>(&ask.phone).is_none() {
            return refused((400, "malformed"));
        }
        let Some((key, token)) = self.secrets() else {
            return refused((503, "turn_not_configured"));
        };
        let reserved = RefCell::new(Err((500, "ledger_unreadable")));
        self.state.storage().transaction_sync(|| {
            *reserved.borrow_mut() = self.reserve(computer, &ask)?;
            Ok(())
        })?;
        let ttl = match reserved.into_inner() {
            Ok(ttl) => ttl,
            Err(no) => return refused(no),
        };
        self.watch().await?;
        let expires = now() + ttl * 1000;
        let tag = hex::encode(&Sha256::digest(ask.session.as_bytes())[..16]);
        let body = json!({ "ttl": ttl, "customIdentifier": tag }).to_string();
        let url = format!(
            "{PROVIDER}/{}/credentials/generate-ice-servers",
            turn::segment(&key)
        );
        let outcome = match provider(&url, &token, Some(&body)).await {
            Ok((status, text)) => turn::issue(status, &text),
            Err(_) => Issue::Unknown,
        };
        match outcome {
            Issue::Issued {
                ice_servers,
                usernames,
            } => {
                let Some(session) = self.session(&ask.session)? else {
                    return refused((500, "ledger_unreadable"));
                };
                let mut all: Vec<String> = serde_json::from_str(&session.usernames)?;
                all.extend(usernames);
                let revoked = session.state != turn::PENDING;
                self.run(
                    "UPDATE session SET state = ?, usernames = ? WHERE id = ?",
                    vec![
                        if revoked {
                            turn::REVOKING
                        } else {
                            turn::ISSUED
                        }
                        .into(),
                        serde_json::to_string(&all)?.into(),
                        ask.session.as_str().into(),
                    ],
                )?;
                if revoked {
                    self.revoke(&ask.session).await?;
                    return refused((410, "session_over"));
                }
                Response::from_json(&Issued {
                    ice_servers,
                    expires,
                })
            }
            Issue::Quota => self.not_issued(&ask.session, (429, "provider_quota")),
            Issue::Rejected => self.not_issued(&ask.session, (502, "provider_rejected")),
            Issue::Unknown => {
                self.run(
                    "UPDATE session SET state = ? WHERE id = ? AND state = ?",
                    vec![
                        turn::UNKNOWN.into(),
                        ask.session.as_str().into(),
                        turn::PENDING.into(),
                    ],
                )?;
                refused((504, "provider_unknown"))
            }
        }
    }

    /// Gives back the reservation of an issue the provider clearly refused.
    fn not_issued(&self, id: &str, why: Refusal) -> Result<Response> {
        self.run(
            "UPDATE session SET reserved = MAX(reserved - ?, relayed * 2), state = CASE WHEN usernames = '[]' THEN ? ELSE ? END WHERE id = ? AND state = ?",
            vec![
                turn::RESERVE_BYTES.into(),
                turn::CLOSED.into(),
                turn::ISSUED.into(),
                id.into(),
                turn::PENDING.into(),
            ],
        )?;
        refused(why)
    }

    async fn revoke_route(&self, computer: &str, end: End) -> Result<Response> {
        let Some(session) = self
            .session(&end.session)?
            .filter(|s| s.computer == computer)
        else {
            return refused((404, "not found"));
        };
        let relayed = session.relayed.max(end.relayed_bytes.into());
        self.run(
            "UPDATE session SET relayed = ?, reserved = ? WHERE id = ?",
            vec![
                relayed.into(),
                turn::counted(session.reserved, relayed).into(),
                end.session.as_str().into(),
            ],
        )?;
        if self.revoke(&end.session).await? {
            Response::from_json(&json!({ "revoked": true }))
        } else {
            refused((502, "revoke_unresolved"))
        }
    }

    /// Revokes every credential of a session; `false` holds the relay until they end.
    async fn revoke(&self, id: &str) -> Result<bool> {
        let Some(session) = self.session(id)? else {
            return Ok(true);
        };
        if session.state == turn::CLOSED {
            return Ok(true);
        }
        let unanswered = [turn::PENDING, turn::UNKNOWN].contains(&session.state.as_str())
            && session.expires > now();
        self.run(
            "UPDATE session SET state = ? WHERE id = ?",
            vec![turn::REVOKING.into(), session.id.as_str().into()],
        )?;
        let usernames: Vec<String> = serde_json::from_str(&session.usernames)?;
        let secrets = self.secrets();
        let mut confirmed = !unanswered;
        for username in usernames {
            let Some((key, token)) = &secrets else {
                return Ok(false);
            };
            let url = format!(
                "{PROVIDER}/{}/credentials/{}/revoke",
                turn::segment(key),
                turn::segment(&username)
            );
            confirmed &= matches!(provider(&url, token, None).await, Ok((204, _)));
        }
        if confirmed {
            self.run(
                "UPDATE session SET state = ?, usernames = '[]' WHERE id = ?",
                vec![turn::CLOSED.into(), session.id.as_str().into()],
            )?;
        }
        Ok(confirmed)
    }
}

/// One POST to the TURN provider: its status and what it said.
async fn provider(url: &str, token: &str, body: Option<&str>) -> Result<(u16, String)> {
    let headers = Headers::new();
    headers.set("authorization", &format!("Bearer {token}"))?;
    headers.set("content-type", "application/json")?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(body.map(Into::into));
    let request = Request::new_with_init(url, &init)?;
    let mut response = Fetch::Request(request).send().await?;
    let status = response.status_code();
    let text = response
        .text()
        .await
        .map_err(|e| Error::RustError(e.to_string()))?;
    Ok((status, text))
}

/// This month in UTC, `2026-12`.
fn month() -> String {
    let iso: String = worker::js_sys::Date::new_0().to_iso_string().into();
    iso.chars().take(7).collect()
}
