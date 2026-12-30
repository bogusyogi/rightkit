//! Who a browser is, as the shop engine (SellRight) tells it. The browser holds the engine's
//! session cookie; this service asks the engine whose it is and keeps only the customer id.

use async_trait::async_trait;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::{HttpCall, Outbound};

/// The names the engine's customer session cookie may have. Only the configured one is read and forwarded. A browser
/// takes a `__Host-` cookie from the exact host alone, so no other host of the domain can plant one.
const COOKIES: [&str; 2] = ["sr_cust", "__Host-sr_cust"];
const MAX_COOKIE_BYTES: usize = 512;
const MAX_REPLY_BYTES: usize = 16 * 1024;
const TIMEOUT_MS: u64 = 5_000;
const MAX_EMAIL_BYTES: usize = 254;

/// Who a session belongs to: the store's customer id, and the address to show them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Customer {
    pub id: String,
    pub email: String,
}

/// Signed-in customers of one store.
#[async_trait(?Send)]
pub trait Sessions {
    /// The customer a request's `Cookie` header is signed in as. `None` only when nobody is
    /// signed in; not knowing is an error.
    async fn customer(&self, cookie_header: &str) -> Result<Option<Customer>>;
}

/// [`Sessions`] answered by `GET {identity_origin}/v1/shop/auth/me`.
pub struct SellRightSessions<O> {
    outbound: O,
    url: String,
    store: String,
    store_host: String,
    cookie: &'static str,
}

impl<O: Outbound> SellRightSessions<O> {
    /// `None` unless all three settings are present and well formed. `identity_origin` is an
    /// `https` origin, or `http` on this machine. The store's slug and host are these settings
    /// alone, never anything a caller sent. The cookie is `sr_cust` unless [`Self::cookie`] says otherwise.
    pub fn new(outbound: O, identity_origin: &str, store: &str, store_host: &str) -> Option<Self> {
        let origin = url::Url::parse(identity_origin).ok()?;
        let local = matches!(origin.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        let secure = origin.scheme() == "https" || (origin.scheme() == "http" && local);
        let bare = origin.path() == "/"
            && origin.query().is_none()
            && origin.fragment().is_none()
            && origin.username().is_empty()
            && origin.password().is_none();
        let slug = !store.is_empty()
            && store.len() <= 64
            && store
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        let host = !store_host.is_empty()
            && store_host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-.:".contains(&b));
        (secure && bare && slug && host).then(|| Self {
            outbound,
            url: format!("{}/v1/shop/auth/me", origin.origin().ascii_serialization()),
            store: store.to_owned(),
            store_host: store_host.to_owned(),
            cookie: "sr_cust",
        })
    }

    /// Read the session from the cookie `name`; empty keeps the default. `None` for a name the engine does not use.
    pub fn cookie(mut self, name: &str) -> Option<Self> {
        if !name.is_empty() {
            self.cookie = COOKIES.into_iter().find(|known| *known == name)?;
        }
        Some(self)
    }
}

/// The one session cookie of a `Cookie` header. Two different values are no credential: a cookie
/// planted by another host of the same domain must not choose who is signed in.
fn session_cookie<'h>(header: &'h str, cookie: &str) -> Option<&'h str> {
    // The browser's own rules for the name hold only for the bytes it knows: nothing else may pass for them.
    if !header.is_ascii() {
        return None;
    }
    let blank = [' ', '\t'];
    let mut found = None;
    for part in header.split(';') {
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        if name.trim_matches(blank) != cookie {
            continue;
        }
        let value = value.trim_matches(blank);
        if found.is_some_and(|earlier| earlier != value) {
            return None;
        }
        found = Some(value);
    }
    found.filter(|v| {
        !v.is_empty() && v.len() <= MAX_COOKIE_BYTES && v.bytes().all(|b| b.is_ascii_graphic())
    })
}

/// A UUID as the store writes it. The account's name rests on it: the store gives each customer a random one, in no two
/// stores the same and never given again, where a counted id would be another person's in another store.
fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

#[async_trait(?Send)]
impl<O: Outbound> Sessions for SellRightSessions<O> {
    async fn customer(&self, cookie_header: &str) -> Result<Option<Customer>> {
        let Some(token) = session_cookie(cookie_header, self.cookie) else {
            return Ok(None);
        };
        let call = HttpCall {
            method: "GET",
            url: self.url.clone(),
            headers: vec![
                ("accept", "application/json".to_owned()),
                ("cookie", format!("{}={token}", self.cookie)),
                // The engine takes the slug first, then the forwarded host.
                ("x-store-slug", self.store.clone()),
                ("x-forwarded-host", self.store_host.clone()),
            ],
            body: None,
        };
        let reply = self
            .outbound
            .send_bounded(call, MAX_REPLY_BYTES, TIMEOUT_MS)
            .await?;
        match reply.status {
            200 => {}
            401 => return Ok(None),
            _ => return Err(Error::upstream()),
        }
        let me: Value = serde_json::from_slice(&reply.body).map_err(|_| Error::upstream())?;
        let id = me
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| is_uuid(id))
            .ok_or_else(Error::upstream)?;
        // An address nobody has proven can be registered by anyone, and its owner later takes
        // over the same customer id. No vault is tied to such an account.
        if me.get("emailVerified").and_then(Value::as_bool) != Some(true) {
            return Err(Error::new(
                403,
                "email_unverified",
                "confirm your email address first",
            ));
        }
        let email = me
            .get("email")
            .and_then(Value::as_str)
            .filter(|e| {
                !e.is_empty() && e.len() <= MAX_EMAIL_BYTES && !e.chars().any(char::is_control)
            })
            .ok_or_else(Error::upstream)?;
        Ok(Some(Customer {
            id: id.to_owned(),
            email: email.to_owned(),
        }))
    }
}
