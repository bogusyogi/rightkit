//! The routes of contract C4, and signing in with a shop session.

use std::collections::BTreeMap;

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use ed25519_dalek::{Signer, SigningKey};
use hmac::{Hmac, KeyInit, Mac};
use rightkit_account_client::AppProfile;
use rightkit_vault_sync_server::{Ticket, TICKET_MAX_LIFETIME_S};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::client::normalize_email;
use crate::cloudflare::{self, Grant};
use crate::error::{Error, Result};
use crate::held::HeldPermissions;
use crate::oidc::{self, OidcProvider};
use crate::provision::{worker_vars, ProvisionRequest, Provisioner, CLEANUP_CRON};
use crate::sellright::Sessions;
use crate::store::{Account, AccountStore};
use crate::totp;
use crate::{HttpCall, Outbound};

pub const API_PREFIX: &str = "/api/account/v1";
pub const MAX_BODY_BYTES: usize = 32 * 1024;
/// A new `workers.dev` route can take a few seconds to answer.
const CLAIM_ATTEMPTS: usize = 3;
/// The browser is back in the app in a moment; a code that is not used by then was lost.
const APP_CODE_LIFETIME_S: u64 = 60;
/// The scope all sign-in routes are counted in.
const SIGN_IN: &str = "signin";
/// Sign-in requests a minute from one network, over all sign-in routes. Many people share an address.
const SIGN_IN_PER_NETWORK: i64 = 60;
/// Accounts a minute one network may ask to create.
const SIGN_UP_PER_NETWORK: i64 = 20;
/// Requests a minute from one IPv6 /48, counted apart for sign-in and for sign-up.
const PER_SITE: i64 = 300;

pub struct AccountConfig {
    /// The app this service signs in for. Its tickets and password checks are no use to another app.
    pub app: &'static AppProfile,
    /// Ed25519 seed the tickets are signed with.
    pub ticket_seed: [u8; 32],
    /// The registered Cloudflare OAuth client.
    pub cf_client_id: String,
    /// Exact redirect URIs a Cloudflare code may have been issued for.
    pub cf_redirect_uris: Vec<String>,
    /// The web app's origin, the only one a vault Worker lets a browser call it from.
    pub web_origin: String,
    /// People sign in at the site and nowhere else: the routes for an address and password or a provider are closed.
    pub site_sign_in_only: bool,
    pub providers: Vec<OidcProvider>,
}

pub struct AccountRequest<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub content_type: Option<&'a str>,
    pub client_ip: Option<&'a str>,
    pub body: &'a [u8],
    pub now_ms: i64,
}

fn origin_refused() -> Error {
    Error::new(403, "origin_refused", "sign in from the web app")
}

/// Response headers that let the web app, on a host of its own, read an answer and send the session cookie. They are
/// the same for every request and every status: the origin is the configured one, never the caller's.
pub fn cors_headers(web_origin: &str) -> [(&'static str, String); 7] {
    [
        ("access-control-allow-origin", web_origin.to_owned()),
        ("access-control-allow-credentials", "true".to_owned()),
        ("access-control-allow-methods", "POST".to_owned()),
        ("access-control-allow-headers", "content-type".to_owned()),
        ("access-control-max-age", "600".to_owned()),
        ("vary", "Origin".to_owned()),
        ("cache-control", "no-store".to_owned()),
    ]
}

/// What a browser sends along by itself, and where it says the request came from.
#[derive(Clone, Copy, Default)]
pub struct Browser<'a> {
    pub origin: Option<&'a str>,
    /// The whole `Cookie` header; only the session cookie leaves this service.
    pub cookie: Option<&'a str>,
}

#[derive(Debug)]
pub struct AccountResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after_s: Option<u64>,
}

pub struct AccountService<S, O, P> {
    store: S,
    outbound: O,
    provisioner: P,
    config: AccountConfig,
    sessions: Option<Box<dyn Sessions>>,
    held: Option<HeldPermissions>,
}

type Body = Map<String, Value>;

fn text<'a>(body: &'a Body, name: &str) -> Result<&'a str> {
    body.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(Error::bad_request)
}

fn optional<'a>(body: &'a Body, name: &str) -> Result<Option<&'a str>> {
    match body.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(Error::bad_request()),
    }
}

/// 32 bytes as lower-case hex (contracts 1.1).
fn bytes32(raw: &str) -> Result<[u8; 32]> {
    HEXLOWER
        .decode(raw.as_bytes())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(Error::bad_request)
}

fn email_of(body: &Body) -> Result<String> {
    normalize_email(text(body, "email")?).ok_or_else(Error::bad_request)
}

/// What one caller is counted as: an IPv4 address, or the /64 an IPv6 caller can pick any address in.
fn network(ip: &str) -> String {
    match ip.parse::<std::net::Ipv6Addr>() {
        Ok(v6) if v6.to_ipv4_mapped().is_none() => {
            let [a, b, c, d, ..] = v6.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
        _ => ip.to_owned(),
    }
}

/// The /48 around an IPv6 caller's network; an IPv4 caller has none.
fn site(ip: &str) -> Option<String> {
    match ip.parse::<std::net::Ipv6Addr>() {
        Ok(v6) if v6.to_ipv4_mapped().is_none() => {
            let [a, b, c, ..] = v6.segments();
            Some(format!("{a:x}:{b:x}:{c:x}::/48"))
        }
        _ => None,
    }
}

/// Where a request came from, as the limits count it.
struct Caller {
    network: String,
    site: Option<String>,
}

fn network_key(scope: &str, from: &Caller) -> String {
    format!("{scope}|net|{}", digest_hex(&[from.network.as_bytes()]))
}

fn site_key(scope: &str, from: &Caller) -> Option<String> {
    let site = from.site.as_ref()?;
    Some(format!("{scope}|site|{}", digest_hex(&[site.as_bytes()])))
}

/// Refuse the request while `until` is ahead of `now_ms`.
fn unblocked(until: i64, now_ms: i64) -> Result<()> {
    if until > now_ms {
        let wait = until.saturating_sub(now_ms).saturating_add(999) / 1000;
        return Err(Error::rate_limited(u64::try_from(wait).unwrap_or(1)));
    }
    Ok(())
}

fn digest_hex(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
        hasher.update([0]);
    }
    HEXLOWER.encode(&hasher.finalize())
}

fn password_mac(app: &AppProfile, salt: &[u8], verifier: &[u8; 32]) -> Result<Vec<u8>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(salt).map_err(|_| Error::storage())?;
    mac.update(app.password_check_domain.as_bytes());
    mac.update(verifier);
    Ok(mac.finalize().into_bytes().to_vec())
}

fn new_password_check(app: &AppProfile, verifier: &[u8; 32]) -> Result<String> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|_| Error::storage())?;
    Ok(format!(
        "{}${}",
        HEXLOWER.encode(&salt),
        HEXLOWER.encode(&password_mac(app, &salt, verifier)?)
    ))
}

fn password_matches(app: &AppProfile, check: Option<&str>, verifier: &[u8; 32]) -> bool {
    // An unknown login does the same work against a value nothing matches.
    let (salt, expected) = check
        .and_then(|c| c.split_once('$'))
        .unwrap_or(("00", "00"));
    let (Ok(salt), Ok(expected)) = (
        HEXLOWER.decode(salt.as_bytes()),
        HEXLOWER.decode(expected.as_bytes()),
    ) else {
        return false;
    };
    let Ok(actual) = password_mac(app, &salt, verifier) else {
        return false;
    };
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(&expected)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

/// What a level-1 session is bound to: this service and the account's sign-in as it is now. A changed sign-in ends
/// every session issued before it.
fn session_origin(app: &AppProfile, account: &Account) -> String {
    let login = digest_hex(&[
        account.login_identity.as_bytes(),
        account.password_check.as_deref().unwrap_or("").as_bytes(),
        account.totp_seed.as_deref().unwrap_or("").as_bytes(),
    ]);
    format!("{}#{login}", app.account_origin)
}

/// What a code for an app is bound to: the sign-in as it is now, the address it goes back to and the app that began.
fn app_sign_in(app: &AppProfile, account: &Account, redirect: &str, challenge: &str) -> String {
    let session = session_origin(app, account);
    let bound = digest_hex(&[
        session.as_bytes(),
        redirect.as_bytes(),
        challenge.as_bytes(),
    ]);
    format!("{}#app-{bound}", app.account_origin)
}

/// The phone app's own address, or a port of the person's own computer for a desktop app (RFC 8252).
fn app_may_return_to(app: &AppProfile, redirect: &str) -> bool {
    let port = redirect
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/signed-in"));
    redirect == app.app_return
        || port.is_some_and(|port| {
            !port.starts_with('0')
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|port| port >= 1024)
        })
}

fn url_safe(raw: &str, length: core::ops::RangeInclusive<usize>) -> bool {
    length.contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn random_id() -> Result<[u8; 16]> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::storage())?;
    Ok(bytes)
}

fn sign_in_closed() -> Error {
    Error::new(
        501,
        "provider_not_available",
        "that sign-in is not available",
    )
}

fn not_the_owner() -> Error {
    Error::new(
        403,
        "not_the_owner",
        "sign in to Cloudflare as the owner of the account",
    )
}

fn login_refused() -> Error {
    Error::new(401, "login_refused", "sign-in failed")
}

fn ticket_refused() -> Error {
    Error::new(401, "ticket_refused", "the ticket is not valid")
}

fn seconds(now_ms: i64) -> u64 {
    u64::try_from(now_ms.div_euclid(1000)).unwrap_or(0)
}

/// The Worker's origin: `https`, a host, no path.
fn https_origin(url: &str) -> Result<String> {
    let parsed = url::Url::parse(url).map_err(|_| Error::upstream())?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() || parsed.path() != "/" {
        return Err(Error::upstream());
    }
    Ok(parsed.origin().ascii_serialization())
}

impl<S: AccountStore, O: Outbound, P: Provisioner> AccountService<S, O, P> {
    pub fn new(store: S, outbound: O, provisioner: P, config: AccountConfig) -> Self {
        Self {
            store,
            outbound,
            provisioner,
            config,
            sessions: None,
            held: None,
        }
    }

    /// Accept the shop's signed-in customers, from [`AccountConfig::web_origin`] only.
    pub fn with_sessions(mut self, sessions: Box<dyn Sessions>) -> Self {
        self.sessions = Some(sessions);
        self
    }

    /// Keep a permission that could not be revoked, so `/cf/cleanup` can try again. Give every request the same
    /// `held`: without it nothing is kept.
    pub fn with_held_permissions(mut self, held: HeldPermissions) -> Self {
        self.held = Some(held);
        self
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    /// The key users' vault Workers check tickets against.
    pub fn ticket_public_key(&self) -> [u8; 32] {
        SigningKey::from_bytes(&self.config.ticket_seed)
            .verifying_key()
            .to_bytes()
    }

    /// A request without cookies, as the apps send it.
    pub async fn handle(&self, request: AccountRequest<'_>) -> AccountResponse {
        self.handle_browser(request, Browser::default()).await
    }

    /// A request with what the browser sent along.
    pub async fn handle_browser(
        &self,
        request: AccountRequest<'_>,
        browser: Browser<'_>,
    ) -> AccountResponse {
        match self.route(&request, browser).await {
            Ok((status, body)) => AccountResponse {
                status,
                body: body.to_string().into_bytes(),
                retry_after_s: None,
            },
            Err(err) => AccountResponse {
                status: err.status,
                body: json!({"error": {"code": err.code, "message": err.message}})
                    .to_string()
                    .into_bytes(),
                retry_after_s: err.retry_after_s,
            },
        }
    }

    async fn route(
        &self,
        request: &AccountRequest<'_>,
        browser: Browser<'_>,
    ) -> Result<(u16, Value)> {
        let path = request.path.strip_prefix(API_PREFIX).ok_or(Error::new(
            404,
            "not_found",
            "unknown route",
        ))?;
        if !matches!(
            path,
            "/signup/email"
                | "/login/bind"
                | "/login/email"
                | "/login/oauth"
                | "/login/app"
                | "/login/again"
                | "/session"
                | "/session/app"
                | "/cf/provision"
                | "/cf/cleanup"
                | "/recover/cf-prove"
        ) {
            return Err(Error::new(404, "not_found", "unknown route"));
        }
        // The apps send no origin. A browser always does, and only the web app may use this service from one.
        if browser
            .origin
            .is_some_and(|origin| origin != self.config.web_origin)
        {
            return Err(origin_refused());
        }
        if request.method != "POST" {
            return Err(Error::new(405, "method_not_allowed", "use POST"));
        }
        if self.config.site_sign_in_only
            && matches!(path, "/signup/email" | "/login/email" | "/login/oauth")
        {
            return Err(sign_in_closed());
        }
        // Requiring JSON keeps a plain cross-site form out. A route that uses the cookie also
        // checks the origin.
        if !request
            .content_type
            .is_some_and(|t| t.starts_with("application/json"))
        {
            return Err(Error::new(415, "bad_content_type", "send application/json"));
        }
        if request.body.len() > MAX_BODY_BYTES {
            return Err(Error::new(413, "body_too_large", "request body too large"));
        }
        let body: Body = match serde_json::from_slice(request.body) {
            Ok(Value::Object(map)) => map,
            _ => return Err(Error::bad_request()),
        };
        let ip = request.client_ip.unwrap_or("unknown");
        let from = Caller {
            network: network(ip),
            site: site(ip),
        };
        let now = request.now_ms;
        match path {
            "/signup/email" => self.signup_email(&body, &from, now).await,
            "/login/email" => self.login_email(&body, &from, now).await,
            "/login/bind" => self.bind_login(&body, browser, &from, now).await,
            "/login/oauth" => self.login_oauth(&body, &from, now).await,
            "/login/app" => self.login_app(&body, &from, now).await,
            "/login/again" => self.login_again(&body, &from, now).await,
            "/session" => self.session(browser, &from, now).await,
            "/session/app" => self.session_for_app(&body, browser, &from, now).await,
            "/cf/provision" => self.provision(&body, &from, now).await,
            "/cf/cleanup" => self.cleanup(&body, &from, now).await,
            _ => self.recover(&body, &from, now).await,
        }
    }

    /// The tight limit: one network's tries at one login identity. Five a minute pass, then the
    /// block doubles. There is no limit on an identity alone, so its owner is not affected from
    /// another network, and a success clears nothing.
    async fn login_limit(
        &self,
        route: &str,
        from: &Caller,
        identity: &str,
        now_ms: i64,
    ) -> Result<()> {
        // A caller at a shared ceiling is refused before a row is kept for the login it names.
        let shared = [Some(network_key(SIGN_IN, from)), site_key(SIGN_IN, from)];
        for key in shared.into_iter().flatten() {
            unblocked(self.store.blocked_until(&key).await?, now_ms)?;
        }
        let digest = digest_hex(&[from.network.as_bytes(), identity.as_bytes()]);
        let key = format!("{route}|{digest}");
        unblocked(self.store.count_attempt(&key, now_ms).await?, now_ms)
    }

    /// The shared ceilings of `scope`: the caller's network, then its IPv6 /48. Each blocks for a
    /// minute without doubling. A route with a tight limit applies it first, so that a request the
    /// tight limit refuses is not counted here.
    async fn ceiling(
        &self,
        scope: &str,
        from: &Caller,
        per_network: i64,
        now_ms: i64,
    ) -> Result<()> {
        let key = network_key(scope, from);
        let until = self.store.count_window(&key, per_network, now_ms).await?;
        unblocked(until, now_ms)?;
        if let Some(key) = site_key(scope, from) {
            let until = self.store.count_window(&key, PER_SITE, now_ms).await?;
            unblocked(until, now_ms)?;
        }
        Ok(())
    }

    async fn sign_in_ceiling(&self, from: &Caller, now_ms: i64) -> Result<()> {
        self.ceiling(SIGN_IN, from, SIGN_IN_PER_NETWORK, now_ms)
            .await
    }

    async fn signup_email(&self, body: &Body, from: &Caller, now_ms: i64) -> Result<(u16, Value)> {
        // Successful sign-ups count too: this bounds how fast one network creates accounts.
        self.ceiling("signup", from, SIGN_UP_PER_NETWORK, now_ms)
            .await?;
        let account = email_account(self.config.app, body, HEXLOWER.encode(&random_id()?))?;
        if !self.store.create(&account).await? {
            return Err(Error::new(
                409,
                "account_exists",
                "that address has an account",
            ));
        }
        Ok((200, json!({"account_id": account.account_id})))
    }

    fn ticket(
        &self,
        domain: &str,
        account_id: &str,
        origin: &str,
        lifetime_s: u64,
        now_ms: i64,
    ) -> Result<(String, u64)> {
        let ticket = Ticket {
            account_id: account_id.to_owned(),
            worker_origin: origin.to_owned(),
            ticket_id: random_id()?,
            expires_at: seconds(now_ms).saturating_add(lifetime_s),
        };
        let signature = SigningKey::from_bytes(&self.config.ticket_seed)
            .sign(&ticket.signed_bytes(domain))
            .to_bytes();
        Ok((ticket.encode(domain, &signature), ticket.expires_at))
    }

    fn signed_in(&self, account: &Account, now_ms: i64) -> Result<(u16, Value)> {
        let origin = account.sync_worker_url.as_deref().unwrap_or("");
        let (access_ticket, expires_at) = self.ticket(
            self.config.app.access_ticket_domain,
            &account.account_id,
            origin,
            TICKET_MAX_LIFETIME_S,
            now_ms,
        )?;
        let (level1_session, session_expires_at) = self.ticket(
            self.config.app.level1_session_domain,
            &account.account_id,
            &session_origin(self.config.app, account),
            TICKET_MAX_LIFETIME_S,
            now_ms,
        )?;
        let mut reply = json!({
            "account_id": account.account_id,
            "access_ticket": access_ticket,
            "ticket_expires_at": expires_at,
            "level1_session": level1_session,
            "session_expires_at": session_expires_at,
        });
        if let (Some(url), Some(map)) = (&account.sync_worker_url, reply.as_object_mut()) {
            map.insert("sync_worker_url".to_owned(), json!(url));
        }
        Ok((200, reply))
    }

    async fn login_email(&self, body: &Body, from: &Caller, now_ms: i64) -> Result<(u16, Value)> {
        let email = email_of(body)?;
        let verifier = bytes32(text(body, "account_pw_verifier")?)?;
        let code = optional(body, "totp_code")?;
        let identity = format!("email:{email}");
        self.login_limit("login", from, &identity, now_ms).await?;
        self.sign_in_ceiling(from, now_ms).await?;
        let account = self.store.by_login(&identity).await?;
        let check = account.as_ref().and_then(|a| a.password_check.as_deref());
        if !password_matches(self.config.app, check, &verifier) {
            return Err(login_refused());
        }
        let account = account.ok_or_else(login_refused)?;
        if let Some(seed) = &account.totp_seed {
            let code = code.ok_or(Error::new(
                401,
                "totp_required",
                "enter the authenticator code",
            ))?;
            let key = totp::decode_seed(seed).ok_or_else(Error::storage)?;
            let step =
                totp::matching_step(&key, code, seconds(now_ms)).ok_or_else(login_refused)?;
            // A code is accepted once.
            let once = format!("totp|{}|{step}", account.account_id);
            if !self
                .store
                .insert_once(&once, now_ms.saturating_add(120_000))
                .await?
            {
                return Err(login_refused());
            }
        }
        self.signed_in(&account, now_ms)
    }

    async fn login_oauth(&self, body: &Body, from: &Caller, now_ms: i64) -> Result<(u16, Value)> {
        // The token names nobody until it is verified, so only the shared ceilings apply.
        self.sign_in_ceiling(from, now_ms).await?;
        let login_identity = self.provider_identity(body, now_ms).await?;
        self.sign_in_as(login_identity, now_ms).await
    }

    /// Sign in the account of a proven login, creating it on first sight.
    async fn sign_in_as(&self, login_identity: String, now_ms: i64) -> Result<(u16, Value)> {
        let account = self.account_of(login_identity).await?;
        self.signed_in(&account, now_ms)
    }

    /// The account of a proven login, made at its first sign-in.
    async fn account_of(&self, login_identity: String) -> Result<Account> {
        if let Some(account) = self.store.by_login(&login_identity).await? {
            return Ok(account);
        }
        let account = Account {
            account_id: HEXLOWER.encode(&random_id()?),
            login_identity: login_identity.clone(),
            sync_worker_url: None,
            password_check: None,
            totp_seed: None,
        };
        if self.store.create(&account).await? {
            return Ok(account);
        }
        // Another request created it between the two calls.
        self.store
            .by_login(&login_identity)
            .await?
            .ok_or_else(Error::storage)
    }

    /// The login of the shop customer this browser is signed in as. The id is the key, never the
    /// address, which the customer can change. Every use of the cookie passes here.
    async fn shop_identity(&self, browser: Browser<'_>) -> Result<(String, String)> {
        let sessions = self.sessions.as_deref().ok_or(Error::new(
            501,
            "provider_not_available",
            "that sign-in is not available",
        ))?;
        // `SameSite` lets other hosts of the same site send the cookie, so the origin decides.
        if browser.origin != Some(self.config.web_origin.as_str()) {
            return Err(origin_refused());
        }
        let customer = sessions
            .customer(browser.cookie.unwrap_or(""))
            .await?
            .ok_or(Error::new(401, "signed_out", "sign in first"))?;
        Ok((
            // The app, not the store's slug: a renamed store keeps its people.
            format!("sellright:{}:{}", self.config.app.id, customer.id),
            customer.email,
        ))
    }

    /// `POST /session`: the same answer as `/login/email`, for a signed-in shop customer, with the `email` to show them.
    async fn session(
        &self,
        browser: Browser<'_>,
        from: &Caller,
        now_ms: i64,
    ) -> Result<(u16, Value)> {
        self.sign_in_ceiling(from, now_ms).await?;
        let (login_identity, email) = self.shop_identity(browser).await?;
        let (status, mut reply) = self.sign_in_as(login_identity, now_ms).await?;
        if let Some(map) = reply.as_object_mut() {
            map.insert("email".to_owned(), json!(email));
        }
        Ok((status, reply))
    }

    /// `POST /session/app`: the person signed in here lets the app that opened this page in. The answer is where to send
    /// the browser: back to the app, with a code that only the app that began can use, once, within a minute. The page
    /// asks the person first: anybody can open it with a link.
    async fn session_for_app(
        &self,
        body: &Body,
        browser: Browser<'_>,
        from: &Caller,
        now_ms: i64,
    ) -> Result<(u16, Value)> {
        let redirect = text(body, "redirect_uri")?;
        let challenge = text(body, "code_challenge")?;
        let state = text(body, "state")?;
        if !app_may_return_to(self.config.app, redirect)
            || !url_safe(challenge, 43..=43)
            || !url_safe(state, 16..=128)
        {
            return Err(Error::bad_request());
        }
        self.sign_in_ceiling(from, now_ms).await?;
        let (login_identity, _) = self.shop_identity(browser).await?;
        let account = self.account_of(login_identity).await?;
        let (code, _) = self.ticket(
            self.config.app.app_sign_in_domain,
            &account.account_id,
            &app_sign_in(self.config.app, &account, redirect, challenge),
            APP_CODE_LIFETIME_S,
            now_ms,
        )?;
        Ok((
            200,
            json!({"return_to": format!("{redirect}?code={code}&state={state}")}),
        ))
    }

    /// `POST /login/app`: the code a sign-in in the browser gave the app, with the secret behind its challenge. The same
    /// answer as `/login/email`.
    async fn login_app(&self, body: &Body, from: &Caller, now_ms: i64) -> Result<(u16, Value)> {
        let verifier = text(body, "code_verifier")?;
        let redirect = text(body, "redirect_uri")?;
        if !cloudflare::valid_code_verifier(verifier) {
            return Err(Error::bad_request());
        }
        self.sign_in_ceiling(from, now_ms).await?;
        let challenge = BASE64URL_NOPAD.encode(&Sha256::digest(verifier.as_bytes()));
        let account = self
            .spend_ticket(
                self.config.app.app_sign_in_domain,
                text(body, "code")?,
                now_ms,
                |account| app_sign_in(self.config.app, account, redirect, &challenge),
            )
            .await?;
        self.signed_in(&account, now_ms)
    }

    /// `POST /login/again`: another access ticket for a sign-in that is still current. A vault's Worker takes a ticket
    /// once, so a person who mistyped the master password needs one more. The session is not spent and not renewed: its
    /// own end stays the end.
    async fn login_again(&self, body: &Body, from: &Caller, now_ms: i64) -> Result<(u16, Value)> {
        self.sign_in_ceiling(from, now_ms).await?;
        let ticket = self.current_ticket(
            self.config.app.level1_session_domain,
            text(body, "level1_session")?,
            now_ms,
        )?;
        let account = self
            .bound_account(&ticket, |account| session_origin(self.config.app, account))
            .await?;
        // The new ticket ends with the session.
        let left = ticket.expires_at.saturating_sub(seconds(now_ms));
        let (access_ticket, expires_at) = self.ticket(
            self.config.app.access_ticket_domain,
            &account.account_id,
            account.sync_worker_url.as_deref().unwrap_or(""),
            left.min(TICKET_MAX_LIFETIME_S),
            now_ms,
        )?;
        let mut reply = json!({
            "account_id": account.account_id,
            "access_ticket": access_ticket,
            "ticket_expires_at": expires_at,
        });
        if let (Some(url), Some(map)) = (&account.sync_worker_url, reply.as_object_mut()) {
            map.insert("sync_worker_url".to_owned(), json!(url));
        }
        Ok((200, reply))
    }

    /// Free a shop login for the vault moving to it: signing in once already made an account for
    /// it. Only an account without a vault is set aside.
    async fn set_aside_empty(&self, login_identity: &str, keeping: &str) -> Result<()> {
        let Some(was) = self.store.by_login(login_identity).await? else {
            return Ok(());
        };
        if was.account_id == keeping || was.sync_worker_url.is_some() {
            return Ok(());
        }
        let mut other = was.clone();
        other.login_identity = format!("retired:{}", other.account_id);
        if !self.store.set_login(&was, &other).await? {
            return Err(Error::storage());
        }
        Ok(())
    }

    /// The login a provider's ID token names. A token is taken once.
    async fn provider_identity(&self, body: &Body, now_ms: i64) -> Result<String> {
        let name = text(body, "provider")?;
        let provider = self
            .config
            .providers
            .iter()
            .find(|p| p.name == name && !p.client_ids.is_empty())
            .ok_or(Error::new(
                501,
                "provider_not_available",
                "that sign-in is not available",
            ))?;
        let token = text(body, "id_token")?;
        let nonce = optional(body, "nonce")?;
        let keys = self
            .outbound
            .send(HttpCall {
                method: "GET",
                url: provider.jwks_url.to_owned(),
                headers: Vec::new(),
                body: None,
            })
            .await?;
        if keys.status != 200 {
            return Err(Error::upstream());
        }
        let identity = oidc::verify(provider, &keys.body, token, nonce, now_ms.div_euclid(1000))?;
        let once = format!("idt|{}", digest_hex(&[token.as_bytes()]));
        if !self
            .store
            .insert_once(&once, identity.expires_at_s.saturating_mul(1000))
            .await?
        {
            return Err(login_refused());
        }
        Ok(format!("{}:{}", provider.name, identity.subject))
    }

    /// `POST /login/bind`: replace how an account signs in, on a current level-1 session
    /// (`level1_session`, Contracts v1.3) or a Cloudflare recovery session (`recovery_session`,
    /// Contracts v1.4), both bound to [`AppProfile::account_origin`]. Worker-scoped tickets
    /// (`access_ticket`, `recovery_ticket`) are refused.
    ///
    /// A `recovery_session` with no new login in the body moves the account to the signed-in shop
    /// customer. A shop session alone never moves one: the `level1_session` it yields is refused
    /// here for a shop account.
    async fn bind_login(
        &self,
        body: &Body,
        browser: Browser<'_>,
        from: &Caller,
        now_ms: i64,
    ) -> Result<(u16, Value)> {
        // An address is known before any check; a provider's subject only after its token is.
        if let Some(email) = body
            .get("email")
            .and_then(Value::as_str)
            .and_then(normalize_email)
        {
            let identity = format!("email:{email}");
            self.login_limit("bind", from, &identity, now_ms).await?;
        }
        self.sign_in_ceiling(from, now_ms).await?;
        let (domain, raw) = match (
            optional(body, "level1_session")?,
            optional(body, "recovery_session")?,
        ) {
            (Some(ticket), None) => (self.config.app.level1_session_domain, ticket),
            (None, Some(ticket)) => (self.config.app.recovery_session_domain, ticket),
            _ => return Err(Error::bad_request()),
        };
        let new_login = [
            "provider",
            "id_token",
            "email",
            "account_pw_verifier",
            "totp_seed",
        ];
        let to_shop = domain == self.config.app.recovery_session_domain
            && !new_login.iter().any(|name| body.contains_key(*name));
        if self.config.site_sign_in_only && !to_shop {
            return Err(sign_in_closed());
        }
        // The new login is checked before the ticket is spent.
        let new = if to_shop {
            Account {
                account_id: String::new(),
                login_identity: self.shop_identity(browser).await?.0,
                sync_worker_url: None,
                password_check: None,
                totp_seed: None,
            }
        } else if body.contains_key("provider") {
            Account {
                account_id: String::new(),
                login_identity: self.provider_identity(body, now_ms).await?,
                sync_worker_url: None,
                password_check: None,
                totp_seed: None,
            }
        } else {
            email_account(self.config.app, body, String::new())?
        };
        let mut account = self.ticket_account(domain, raw, now_ms).await?;
        if domain == self.config.app.level1_session_domain
            && account.login_identity.starts_with("sellright:")
        {
            return Err(Error::new(
                403,
                "recovery_required",
                "prove the Cloudflare account to change this sign-in",
            ));
        }
        if to_shop {
            self.set_aside_empty(&new.login_identity, &account.account_id)
                .await?;
        }
        let was = account.clone();
        account.login_identity = new.login_identity;
        account.password_check = new.password_check;
        account.totp_seed = new.totp_seed;
        if !self.store.set_login(&was, &account).await? {
            let now = self.store.by_id(&was.account_id).await?;
            if now.as_ref() != Some(&was) {
                // Another change came first and ended this session.
                return Err(ticket_refused());
            }
            return Err(Error::new(
                409,
                "account_exists",
                "that sign-in belongs to another account",
            ));
        }
        self.signed_in(&account, now_ms)
    }

    async fn grant(&self, body: &Body) -> Result<Grant> {
        let code = text(body, "oauth_code")?;
        let code_verifier = text(body, "code_verifier")?;
        let redirect_uri = text(body, "redirect_uri")?;
        if !cloudflare::valid_code_verifier(code_verifier)
            || !self
                .config
                .cf_redirect_uris
                .iter()
                .any(|u| u == redirect_uri)
        {
            return Err(Error::bad_request());
        }
        cloudflare::exchange_code(
            &self.outbound,
            &self.config.cf_client_id,
            code,
            code_verifier,
            redirect_uri,
        )
        .await
    }

    /// The account a ticket of `domain` names, for this service and the current sign-in, spending the ticket.
    async fn ticket_account(&self, domain: &str, raw: &str, now_ms: i64) -> Result<Account> {
        self.spend_ticket(domain, raw, now_ms, |account| {
            if domain == self.config.app.level1_session_domain {
                session_origin(self.config.app, account)
            } else {
                self.config.app.account_origin.to_owned()
            }
        })
        .await
    }

    /// The account a ticket of `domain` names, spending the ticket. `bound_to` says what the ticket must carry for it.
    async fn spend_ticket(
        &self,
        domain: &str,
        raw: &str,
        now_ms: i64,
        bound_to: impl FnOnce(&Account) -> String,
    ) -> Result<Account> {
        let ticket = self.current_ticket(domain, raw, now_ms)?;
        let once = format!("t|{domain}|{}", HEXLOWER.encode(&ticket.ticket_id));
        let until = i64::try_from(ticket.expires_at)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000)
            .saturating_add(60_000);
        if !self.store.insert_once(&once, until).await? {
            return Err(ticket_refused());
        }
        self.bound_account(&ticket, bound_to).await
    }

    /// A ticket of `domain` this service signed and whose time has not passed.
    fn current_ticket(&self, domain: &str, raw: &str, now_ms: i64) -> Result<Ticket> {
        let decoded = Ticket::decode(domain, raw).ok_or_else(ticket_refused)?;
        let key = SigningKey::from_bytes(&self.config.ticket_seed).verifying_key();
        key.verify_strict(
            &decoded.signed,
            &ed25519_dalek::Signature::from_bytes(&decoded.signature),
        )
        .map_err(|_| ticket_refused())?;
        let ticket = decoded.ticket;
        if !ticket.is_current(seconds(now_ms)) {
            return Err(ticket_refused());
        }
        Ok(ticket)
    }

    /// The account `ticket` names, if the ticket carries what `bound_to` says it must for it.
    async fn bound_account(
        &self,
        ticket: &Ticket,
        bound_to: impl FnOnce(&Account) -> String,
    ) -> Result<Account> {
        let account = self
            .store
            .by_id(&ticket.account_id)
            .await?
            .ok_or_else(ticket_refused)?;
        if ticket.worker_origin != bound_to(&account) {
            return Err(ticket_refused());
        }
        Ok(account)
    }

    async fn provision(&self, body: &Body, from: &Caller, now_ms: i64) -> Result<(u16, Value)> {
        // The session ticket is the credential itself: there is no identity to count before it.
        self.sign_in_ceiling(from, now_ms).await?;
        let account = self
            .ticket_account(
                self.config.app.level1_session_domain,
                text(body, "level1_session")?,
                now_ms,
            )
            .await?;
        let bundle_hashes: BTreeMap<String, String> = body
            .get("worker_bundle_hashes")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .filter(|m: &BTreeMap<String, String>| !m.is_empty())
            .ok_or_else(Error::bad_request)?;
        let claim = owner_claim(self.config.app, body, &account.account_id)?;
        let grant = self.grant(body).await?;

        // From here the permission is revoked whatever happens.
        let done = self
            .set_up(&account, &grant, bundle_hashes, claim, now_ms)
            .await;
        let revoked = cloudflare::revoke(&self.outbound, &self.config.cf_client_id, &grant).await;
        // A permission left standing is the more urgent thing to say. What became of the set-up goes with it.
        let Err(failed) = revoked else {
            let (url, name) = done?;
            return Ok((200, Value::Object(provisioned(url, name))));
        };
        let mut answer = match done {
            Ok((url, name)) => provisioned(url, name),
            Err(err) => Map::from_iter([("setup_error".to_owned(), json!(err.code))]),
        };
        answer.extend(refusal(&failed));
        if let Some(held) = &self.held {
            let key = account_key(&account.account_id);
            if let Some(until) = held.keep(key, grant, now_ms) {
                answer.insert("cleanup_expires_at".to_owned(), json!(seconds(until)));
            }
        }
        Ok((failed.status, Value::Object(answer)))
    }

    /// `POST /cf/cleanup`: try again to revoke a permission that was not. It does nothing else. `removed` is
    /// `false` when nothing was kept (done before, too late, or the service started again): the permission may still be
    /// there then.
    async fn cleanup(&self, body: &Body, from: &Caller, now_ms: i64) -> Result<(u16, Value)> {
        self.sign_in_ceiling(from, now_ms).await?;
        let key = match (
            optional(body, "level1_session")?,
            optional(body, "cleanup_token")?,
        ) {
            // Not spent: the set-up spent it already, and all it can do here is take a permission away.
            (Some(raw), None) => {
                let ticket =
                    self.current_ticket(self.config.app.level1_session_domain, raw, now_ms)?;
                let account = self
                    .bound_account(&ticket, |account| session_origin(self.config.app, account))
                    .await?;
                account_key(&account.account_id)
            }
            (None, Some(token)) => recovery_key(token),
            _ => return Err(Error::bad_request()),
        };
        let Some(held) = &self.held else {
            return Ok((200, json!({ "removed": false })));
        };
        let mut removed = false;
        let mut failure = None;
        for (grant, until) in held.get(&key, now_ms) {
            match cloudflare::revoke(&self.outbound, &self.config.cf_client_id, &grant).await {
                Ok(()) => {
                    held.release(&key, &grant);
                    removed = true;
                }
                Err(failed) => failure = Some((failed, until)),
            }
        }
        if let Some((failed, until)) = failure {
            let mut answer = refusal(&failed);
            answer.insert("cleanup_expires_at".to_owned(), json!(seconds(until)));
            return Ok((failed.status, Value::Object(answer)));
        }
        Ok((200, json!({ "removed": removed })))
    }

    async fn set_up(
        &self,
        account: &Account,
        grant: &Grant,
        bundle_hashes: BTreeMap<String, String>,
        claim: Value,
        now_ms: i64,
    ) -> Result<(String, Option<String>)> {
        let claim_secret = cloudflare::random_secret()?;
        // Decided before anything is written: only an account's owner can prove a vault later, so nobody else sets one
        // up in it.
        let owned = cloudflare::owned_accounts(&self.outbound, grant).await?;
        let mut owned = owned.into_iter();
        let (cloudflare_account, account_name) = match (owned.next(), owned.next()) {
            (Some(only), None) => only,
            (None, _) => return Err(not_the_owner()),
            _ => {
                return Err(Error::new(
                    409,
                    "choose_cloudflare_account",
                    "allow one Cloudflare account only",
                ))
            }
        };
        let request = ProvisionRequest {
            bundle_hashes,
            app: self.config.app,
            cloudflare_account,
            vars: worker_vars(
                self.config.app,
                &HEXLOWER.encode(&self.ticket_public_key()),
                &self.config.web_origin,
            ),
            claim_secret: claim_secret.clone(),
            crons: vec![CLEANUP_CRON.to_owned()],
            now_ms,
        };
        let url = https_origin(
            &self
                .provisioner
                .provision(&grant.access_token, &request)
                .await?,
        )?;
        // A vault already recorded stays where it is: a stolen login cannot point it elsewhere.
        if account
            .sync_worker_url
            .as_deref()
            .is_some_and(|old| old != url)
        {
            return Err(Error::new(
                409,
                "vault_exists",
                "this account already has a vault at another address",
            ));
        }
        // An address is recorded only after its claim, so a recorded vault is already owned: this run
        // was an upgrade.
        if account.sync_worker_url.is_none() {
            self.claim(&account.account_id, &url, &claim_secret, &claim, now_ms)
                .await?;
        }
        if !self
            .store
            .set_worker(&account.account_id, &url, &request.cloudflare_account)
            .await?
        {
            return Err(Error::new(
                409,
                "vault_exists",
                "this account already has a vault at another address",
            ));
        }
        if account.sync_worker_url.is_none() {
            // Only a label to choose by: a vault that is set up is not refused for want of it.
            let _ = self
                .store
                .record_vault_created(&account.account_id, now_ms.div_euclid(1000))
                .await;
        }
        Ok((url, account_name))
    }

    /// Register the owner, the proof key and the salt on the new Worker.
    async fn claim(
        &self,
        account_id: &str,
        url: &str,
        claim_secret: &str,
        claim: &Value,
        now_ms: i64,
    ) -> Result<()> {
        for _ in 0..CLAIM_ATTEMPTS {
            let reply = self
                .outbound
                .send(HttpCall {
                    method: "POST",
                    url: format!("{url}/v2/owner/claim"),
                    headers: vec![
                        ("authorization", format!("Claim {claim_secret}")),
                        ("content-type", "application/json".to_owned()),
                    ],
                    body: Some(claim.to_string().into_bytes()),
                })
                .await;
            match reply {
                Ok(reply) if reply.status == 201 => return Ok(()),
                // Claimed already: by an earlier try of this set-up whose answer or record was
                // lost, or else it is someone else's vault.
                Ok(reply) if reply.status == 409 => {
                    if self.owns_vault(account_id, url, now_ms).await? {
                        return Ok(());
                    }
                    return Err(Error::new(
                        409,
                        "vault_taken",
                        self.config.app.another_vault,
                    ));
                }
                Ok(reply) if reply.status < 500 && reply.status != 404 => break,
                _ => {}
            }
        }
        Err(Error::new(
            502,
            "claim_failed",
            "the new vault did not accept its owner",
        ))
    }

    /// Whether the Worker at `url` was claimed by `account_id`: it gives a challenge only for a
    /// ticket naming its owner (`409` when the owner has no proof key yet).
    async fn owns_vault(&self, account_id: &str, url: &str, now_ms: i64) -> Result<bool> {
        let (ticket, _) = self.ticket(
            self.config.app.access_ticket_domain,
            account_id,
            url,
            TICKET_MAX_LIFETIME_S,
            now_ms,
        )?;
        let reply = self
            .outbound
            .send(HttpCall {
                method: "POST",
                url: format!("{url}/v2/auth/challenge"),
                headers: vec![("authorization", format!("Bearer {ticket}"))],
                body: None,
            })
            .await?;
        Ok(match reply.status {
            200 => true,
            409 => String::from_utf8_lossy(&reply.body).contains("proof_not_configured"),
            _ => false,
        })
    }

    async fn recover(&self, body: &Body, from: &Caller, now_ms: i64) -> Result<(u16, Value)> {
        // Who is recovering is known only once Cloudflare has answered.
        self.sign_in_ceiling(from, now_ms).await?;
        let wanted = optional(body, "account_id")?;
        let grant = self.grant(body).await?;
        let owned = cloudflare::owned_workers(&self.outbound, &grant).await;
        let revoked = cloudflare::revoke(&self.outbound, &self.config.cf_client_id, &grant).await;
        if let Err(failed) = revoked {
            let mut answer = refusal(&failed);
            // Nobody is signed in here, so whoever asked gets a token that can only finish the revocation.
            if let (Some(held), Ok(token)) = (&self.held, cloudflare::random_secret()) {
                if let Some(until) = held.keep(recovery_key(&token), grant, now_ms) {
                    answer.insert("cleanup_token".to_owned(), json!(token));
                    answer.insert("cleanup_expires_at".to_owned(), json!(seconds(until)));
                }
            }
            return Ok((failed.status, Value::Object(answer)));
        }
        let owned = owned?;

        let mut found = Vec::new();
        for worker in &owned {
            let at = self
                .store
                .by_worker(&worker.origin, &worker.cloudflare_account);
            found.extend(at.await?);
        }
        if let Some(wanted) = wanted {
            found.retain(|a| a.account_id == wanted);
        }
        found.sort_by(|a, b| a.account_id.cmp(&b.account_id));
        let account = match found.as_slice() {
            [one] => one,
            [] => {
                return Err(Error::new(
                    403,
                    "not_proven",
                    "that Cloudflare account holds no vault known here",
                ))
            }
            several => {
                let mut vaults = Vec::with_capacity(several.len());
                for account in several {
                    let mut vault = Map::from_iter([("id".to_owned(), json!(account.account_id))]);
                    let created = self.store.vault_created(&account.account_id).await;
                    if let Ok(Some(at)) = created {
                        vault.insert("created_at".to_owned(), json!(at));
                    }
                    if let Some(masked) = masked_email(&account.login_identity) {
                        vault.insert("email_masked".to_owned(), json!(masked));
                    }
                    vaults.push(Value::Object(vault));
                }
                let choose = Error::new(409, "choose_account", "several vaults: send account_id");
                let mut answer = refusal(&choose);
                answer.insert("vaults".to_owned(), Value::Array(vaults));
                return Ok((choose.status, Value::Object(answer)));
            }
        };
        self.recovery_reply(account, now_ms)
    }

    /// Contracts v1.4 `/recover/cf-prove` response: always issues `recovery_session` bound to
    /// [`AppProfile::account_origin`] (for `/login/bind` only); when the account has a provisioned
    /// sync Worker, also issues Worker-bound `recovery_ticket`, `access_ticket`, and `sync_worker_url`.
    /// Never issues `level1_session`.
    fn recovery_reply(&self, account: &Account, now_ms: i64) -> Result<(u16, Value)> {
        let (recovery_session, session_expires_at) = self.ticket(
            self.config.app.recovery_session_domain,
            &account.account_id,
            self.config.app.account_origin,
            TICKET_MAX_LIFETIME_S,
            now_ms,
        )?;
        let mut reply = json!({
            "account_id": account.account_id,
            "recovery_session": recovery_session,
            "session_expires_at": session_expires_at,
        });
        if let (Some(masked), Some(map)) =
            (masked_email(&account.login_identity), reply.as_object_mut())
        {
            map.insert("email_masked".to_owned(), json!(masked));
        }
        if let (Some(origin), Some(map)) = (
            account.sync_worker_url.as_deref().filter(|u| !u.is_empty()),
            reply.as_object_mut(),
        ) {
            let (recovery_ticket, ticket_expires_at) = self.ticket(
                self.config.app.recovery_ticket_domain,
                &account.account_id,
                origin,
                TICKET_MAX_LIFETIME_S,
                now_ms,
            )?;
            let (access_ticket, _) = self.ticket(
                self.config.app.access_ticket_domain,
                &account.account_id,
                origin,
                TICKET_MAX_LIFETIME_S,
                now_ms,
            )?;
            map.insert("sync_worker_url".to_owned(), json!(origin));
            map.insert("recovery_ticket".to_owned(), json!(recovery_ticket));
            map.insert("access_ticket".to_owned(), json!(access_ticket));
            map.insert("ticket_expires_at".to_owned(), json!(ticket_expires_at));
        }
        Ok((200, reply))
    }
}

/// The body of a refusal that says more than the refusal.
fn refusal(err: &Error) -> Body {
    Map::from_iter([(
        "error".to_owned(),
        json!({"code": err.code, "message": err.message}),
    )])
}

fn provisioned(url: String, account_name: Option<String>) -> Body {
    let mut answer = Map::from_iter([("sync_worker_url".to_owned(), json!(url))]);
    if let Some(name) = account_name {
        answer.insert("cloudflare_account_name".to_owned(), json!(name));
    }
    answer
}

fn account_key(account_id: &str) -> String {
    format!("account|{account_id}")
}

fn recovery_key(token: &str) -> String {
    format!("recovery|{}", digest_hex(&[token.as_bytes()]))
}

/// The first character and the domain of an email sign-in, and the domain alone where one character says too much. No
/// other sign-in has an address here.
fn masked_email(login_identity: &str) -> Option<String> {
    let (local, domain) = login_identity.strip_prefix("email:")?.rsplit_once('@')?;
    let mut chars = local.chars();
    let first = chars.next()?;
    Some(match chars.nth(1) {
        Some(_) => format!("{first}...@{domain}"),
        None => format!("...@{domain}"),
    })
}

/// The `/v2/owner/claim` body: the client's root entry with the proof key, salt and cost the
/// request carries (contracts 1.1).
fn owner_claim(app: &AppProfile, body: &Body, account_id: &str) -> Result<Value> {
    let public_key = text(body, "public_key")?;
    bytes32(public_key)?;
    let salt = text(body, "salt")?;
    let kdf = body
        .get("kdf")
        .filter(|v| v.is_object())
        .ok_or_else(Error::bad_request)?;
    let entry = body
        .get("owner_claim")
        .and_then(|claim| claim.get("entry"))
        .filter(|e| e.get("account").and_then(Value::as_str) == Some(account_id))
        .ok_or_else(Error::bad_request)?;
    Ok(json!({
        "app": app.id,
        "entry": entry,
        "worker_auth": {"public_key": public_key, "salt": salt, "kdf": kdf},
    }))
}

/// An account that signs in with the address, verifier and optional authenticator in `body`.
fn email_account(app: &AppProfile, body: &Body, account_id: String) -> Result<Account> {
    let email = email_of(body)?;
    let verifier = bytes32(text(body, "account_pw_verifier")?)?;
    let totp_seed = match optional(body, "totp_seed")? {
        None => None,
        Some(seed) => {
            totp::decode_seed(seed).ok_or_else(Error::bad_request)?;
            Some(seed.to_owned())
        }
    };
    Ok(Account {
        account_id,
        login_identity: format!("email:{email}"),
        sync_worker_url: None,
        password_check: Some(new_password_check(app, &verifier)?),
        totp_seed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provision::ProvisionRequest;
    use crate::store::MemoryAccountStore;
    use crate::HttpReply;
    use rightkit_account_client::WARD;

    struct NoOutbound;

    #[async_trait::async_trait(?Send)]
    impl Outbound for NoOutbound {
        async fn send(&self, _: HttpCall) -> Result<HttpReply> {
            Err(Error::upstream())
        }
    }

    struct NoProvisioner;

    #[async_trait::async_trait(?Send)]
    impl Provisioner for NoProvisioner {
        async fn provision(&self, _: &str, _: &ProvisionRequest) -> Result<String> {
            Err(Error::upstream())
        }
    }

    #[test]
    fn a_masked_address_is_never_the_whole_one() {
        for (login, shown) in [
            ("email:someone@example.com", Some("s...@example.com")),
            ("email:abc@example.com", Some("a...@example.com")),
            ("email:ab@example.com", Some("...@example.com")),
            ("email:a@example.com", Some("...@example.com")),
            ("email:@example.com", None),
            ("shop:12", None),
        ] {
            assert_eq!(super::masked_email(login).as_deref(), shown, "{login}");
        }
    }

    #[test]
    fn recovery_reply_for_account_without_worker_issues_recovery_session_only() {
        let svc = AccountService::new(
            MemoryAccountStore::default(),
            NoOutbound,
            NoProvisioner,
            AccountConfig {
                app: &WARD,
                ticket_seed: [7; 32],
                cf_client_id: "cf".into(),
                cf_redirect_uris: vec![],
                web_origin: "https://web.example".into(),
                site_sign_in_only: false,
                providers: vec![],
            },
        );
        let account = Account {
            account_id: "acct_no_worker".into(),
            login_identity: "email:a@example.com".into(),
            sync_worker_url: None,
            password_check: None,
            totp_seed: None,
        };
        let (status, body) = svc
            .recovery_reply(&account, 1_700_000_000_000)
            .unwrap_or_else(|e| (e.status, json!({})));
        assert_eq!(status, 200);
        assert_eq!(
            body.get("account_id").and_then(Value::as_str),
            Some("acct_no_worker")
        );
        let session = body
            .get("recovery_session")
            .and_then(Value::as_str)
            .unwrap_or("");
        let decoded = Ticket::decode(WARD.recovery_session_domain, session);
        assert_eq!(
            decoded.as_ref().map(|d| d.ticket.worker_origin.as_str()),
            Some(WARD.account_origin)
        );
        assert!(body.get("recovery_ticket").is_none());
        assert!(body.get("access_ticket").is_none());
        assert!(body.get("sync_worker_url").is_none());
        assert!(body.get("level1_session").is_none());
    }
}
