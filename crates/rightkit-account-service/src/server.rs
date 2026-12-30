//! The native host: one program beside the web app, with SQLite for the accounts and its own ticket key.
//!
//! It is reached through the site's own web server only. It listens on this machine by default, reads the caller's
//! address from the one header that server sets, and logs no request, address, cookie or token.

use std::future::Future;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use data_encoding::HEXLOWER;
use rightkit_account_client::AppProfile;
use rightkit_cloudflare_setup::{sha256_hex, WorkerBundle};
use rightkit_db::rusqlite::{params, Connection, OptionalExtension, Params, Row, ToSql};
use rightkit_db::{DbOptions, DurabilityProfile};
use rightkit_http::netpolicy::AddressPolicy;
use rightkit_http::{Client, ClientConfig, Method as HttpMethod, RetryPolicy};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use crate::error::{Error, Result};
use crate::provision::Manifest;
use crate::store::{sql, Account, AccountStore, SCHEMA_SQL};
use crate::{
    cors_headers, AccountConfig, AccountRequest, AccountResponse, AccountService, Browser,
    BundleSource, CloudflareSetupProvisioner, HeldPermissions, HttpCall, HttpReply, OidcProvider,
    Outbound, SellRightSessions, API_PREFIX, MAX_BODY_BYTES,
};

/// Long enough to upload the vault Worker; a call that stalls must not hold a set-up open.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// For the whole body of a request to arrive.
const BODY_TIMEOUT: Duration = Duration::from_secs(10);
/// Requests worked on at once; each may hold a thread while Cloudflare answers.
const MAX_CONCURRENT: usize = 64;
const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);
const SWEEP_EVERY: Duration = Duration::from_secs(60);
const TICKET_KEY_FILE: &str = "ticket.key";
const DATABASE_FILE: &str = "accounts.sqlite";
const APP_FILE: &str = "app";

fn storage<E>(_: E) -> Error {
    Error::storage()
}

/// A setting that is missing or wrong. Never holds its value.
#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError(pub &'static str, pub &'static str);

impl core::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} {}", self.0, self.1)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Clone, Debug)]
pub struct Identity {
    pub origin: String,
    pub store: String,
    pub store_host: String,
    pub cookie: String,
}

/// The settings, by the names the Worker host uses, with where to listen and keep things.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub listen: SocketAddr,
    /// Holds the database and the ticket key. Made private to this user. Back it up: without the key every vault has
    /// to be upgraded before it takes a ticket again.
    pub data_dir: PathBuf,
    /// The `dist` folder of `@rightkit/cloudflare-workers`.
    pub bundle_dir: PathBuf,
    /// The header the site's web server puts the caller's address in, replacing what the caller sent.
    pub client_ip_header: HeaderName,
    pub app: &'static AppProfile,
    pub web_origin: String,
    pub site_sign_in_only: bool,
    pub cf_client_id: String,
    pub cf_redirect_uris: Vec<String>,
    pub google_client_ids: Vec<String>,
    pub apple_client_ids: Vec<String>,
    /// All of it or none: shop sign-in is off without it.
    pub identity: Option<Identity>,
}

impl ServerConfig {
    pub fn from_lookup(
        get: impl Fn(&str) -> Option<String>,
    ) -> core::result::Result<Self, ConfigError> {
        let value = |name: &str| {
            get(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let need = |name: &'static str| value(name).ok_or(ConfigError(name, "is required"));
        let list = |name: &str| -> Vec<String> {
            value(name)
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let origin = |name: &'static str| {
            let raw = need(name)?;
            url::Url::parse(&raw)
                .ok()
                .filter(|u| u.scheme() == "https" && u.origin().ascii_serialization() == raw)
                .map(|_| raw)
                .ok_or(ConfigError(name, "must be a bare https origin"))
        };
        let identity = match ["IDENTITY_ORIGIN", "IDENTITY_STORE", "IDENTITY_STORE_HOST"].map(value)
        {
            [None, None, None] => None,
            [Some(origin), Some(store), Some(store_host)] => {
                let identity = Identity {
                    origin,
                    store,
                    store_host,
                    cookie: value("IDENTITY_COOKIE").unwrap_or_default(),
                };
                // Refused here and not at the first sign-in.
                identity
                    .sessions(Refuses)
                    .ok_or(ConfigError("IDENTITY_ORIGIN", "and its store do not fit"))?;
                Some(identity)
            }
            _ => {
                return Err(ConfigError(
                    "IDENTITY_ORIGIN",
                    "needs IDENTITY_STORE and IDENTITY_STORE_HOST, or none of them",
                ))
            }
        };
        Ok(Self {
            listen: value("LISTEN")
                .unwrap_or_else(|| "127.0.0.1:8790".to_owned())
                .parse()
                .map_err(|_| ConfigError("LISTEN", "must be an address and a port"))?,
            data_dir: need("DATA_DIR")?.into(),
            bundle_dir: need("BUNDLE_DIR")?.into(),
            client_ip_header: need("CLIENT_IP_HEADER")?
                .to_ascii_lowercase()
                .parse()
                .map_err(|_| ConfigError("CLIENT_IP_HEADER", "is not a header name"))?,
            app: AppProfile::by_id(&need("APP_PROFILE")?)
                .ok_or(ConfigError("APP_PROFILE", "is not a known app"))?,
            web_origin: origin("WEB_ORIGIN")?,
            site_sign_in_only: match value("SITE_SIGN_IN_ONLY").as_deref() {
                None => false,
                Some("yes") => true,
                Some(_) => return Err(ConfigError("SITE_SIGN_IN_ONLY", "is `yes` or left out")),
            },
            cf_client_id: need("CF_CLIENT_ID")?,
            cf_redirect_uris: list("CF_REDIRECT_URIS"),
            google_client_ids: list("GOOGLE_CLIENT_IDS"),
            apple_client_ids: list("APPLE_CLIENT_IDS"),
            identity,
        })
    }
}

impl Identity {
    fn sessions<O: Outbound>(&self, outbound: O) -> Option<SellRightSessions<O>> {
        SellRightSessions::new(outbound, &self.origin, &self.store, &self.store_host)
            .and_then(|sessions| sessions.cookie(&self.cookie))
    }
}

/// Makes no call: for checking settings.
struct Refuses;

#[async_trait(?Send)]
impl Outbound for Refuses {
    async fn send(&self, _: HttpCall) -> Result<HttpReply> {
        Err(Error::upstream())
    }
}

/// The accounts in one SQLite file.
#[derive(Clone)]
pub struct SqliteAccountStore(Arc<Mutex<Connection>>);

fn account_of(row: &Row<'_>) -> rightkit_db::rusqlite::Result<Account> {
    Ok(Account {
        account_id: row.get("account_id")?,
        login_identity: row.get("login_identity")?,
        sync_worker_url: row.get("sync_worker_url")?,
        password_check: row.get("password_check")?,
        totp_seed: row.get("totp_seed")?,
    })
}

impl SqliteAccountStore {
    pub fn open(path: &Path) -> Result<Self> {
        let mut options = DbOptions::new(path);
        options.durability = DurabilityProfile::Full;
        let connection = options.open_writer().map_err(storage)?;
        Self::over(connection)
    }

    pub fn in_memory() -> Result<Self> {
        Self::over(Connection::open_in_memory().map_err(storage)?)
    }

    fn over(connection: Connection) -> Result<Self> {
        connection.execute_batch(SCHEMA_SQL).map_err(storage)?;
        Ok(Self(Arc::new(Mutex::new(connection))))
    }

    /// Usable after a panic elsewhere: every write here is one statement, whole or not at all.
    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_empty(&self) -> Result<bool> {
        self.connection()
            .query_row("SELECT NOT EXISTS (SELECT 1 FROM accounts)", [], |row| {
                row.get(0)
            })
            .map_err(storage)
    }

    /// Did the statement write a row?
    fn wrote(&self, statement: &str, values: &[&dyn ToSql]) -> Result<bool> {
        self.connection()
            .query_row(statement, values, |_| Ok(()))
            .optional()
            .map(|row| row.is_some())
            .map_err(storage)
    }

    fn blocked(&self, statement: &str, values: &[&dyn ToSql]) -> Result<Option<i64>> {
        self.connection()
            .query_row(statement, values, |row| row.get("blocked_until"))
            .optional()
            .map_err(storage)
    }

    fn select(&self, column: &str, value: &str) -> Result<Vec<Account>> {
        self.rows(&sql::select_by(column), params![value])
    }

    fn rows(&self, query: &str, values: impl Params) -> Result<Vec<Account>> {
        let connection = self.connection();
        let mut statement = connection.prepare(query).map_err(storage)?;
        let rows = statement.query_map(values, account_of).map_err(storage)?;
        rows.collect::<rightkit_db::rusqlite::Result<_>>()
            .map_err(storage)
    }

    /// Drop expired one-use ids and idle attempt counters.
    pub fn prune(&self, now_ms: i64) -> Result<()> {
        let connection = self.connection();
        connection
            .execute(sql::PRUNE_ONCE, params![now_ms])
            .map_err(storage)?;
        connection
            .execute(
                sql::PRUNE_ATTEMPTS,
                params![now_ms.saturating_sub(86_400_000)],
            )
            .map_err(storage)?;
        Ok(())
    }
}

#[async_trait(?Send)]
impl AccountStore for SqliteAccountStore {
    async fn create(&self, account: &Account) -> Result<bool> {
        self.wrote(
            sql::INSERT_ACCOUNT,
            params![
                account.account_id,
                account.login_identity,
                account.sync_worker_url,
                account.password_check,
                account.totp_seed
            ],
        )
    }

    async fn by_login(&self, login_identity: &str) -> Result<Option<Account>> {
        Ok(self
            .select("login_identity", login_identity)?
            .into_iter()
            .next())
    }

    async fn by_id(&self, account_id: &str) -> Result<Option<Account>> {
        Ok(self.select("account_id", account_id)?.into_iter().next())
    }

    async fn by_worker(&self, url: &str, cloudflare_account: &str) -> Result<Vec<Account>> {
        self.rows(sql::SELECT_WORKER, params![url, cloudflare_account])
    }

    async fn set_login(&self, was: &Account, account: &Account) -> Result<bool> {
        self.wrote(
            sql::SET_LOGIN,
            params![
                account.account_id,
                account.login_identity,
                account.password_check,
                account.totp_seed,
                was.login_identity,
                was.password_check,
                was.totp_seed,
                was.sync_worker_url
            ],
        )
    }

    async fn set_worker(
        &self,
        account_id: &str,
        url: &str,
        cloudflare_account: &str,
    ) -> Result<bool> {
        self.wrote(
            sql::SET_WORKER,
            params![account_id, url, cloudflare_account],
        )
    }

    async fn record_vault_created(&self, account_id: &str, at_s: i64) -> Result<()> {
        self.connection()
            .execute(sql::INSERT_VAULT_CREATED, params![account_id, at_s])
            .map(|_| ())
            .map_err(storage)
    }

    async fn vault_created(&self, account_id: &str) -> Result<Option<i64>> {
        self.connection()
            .query_row(sql::SELECT_VAULT_CREATED, params![account_id], |row| {
                row.get("created_at")
            })
            .optional()
            .map_err(storage)
    }

    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool> {
        self.wrote(sql::INSERT_ONCE, params![id, expires_at_ms])
    }

    async fn count_attempt(&self, key: &str, now_ms: i64) -> Result<i64> {
        self.blocked(sql::COUNT_ATTEMPT, params![key, now_ms])?
            .ok_or_else(Error::storage)
    }

    async fn count_window(&self, key: &str, limit: i64, now_ms: i64) -> Result<i64> {
        self.blocked(sql::COUNT_WINDOW, params![key, now_ms, limit])?
            .ok_or_else(Error::storage)
    }

    async fn blocked_until(&self, key: &str) -> Result<i64> {
        Ok(self.blocked(sql::BLOCKED_UNTIL, params![key])?.unwrap_or(0))
    }
}

/// Outgoing calls over HTTPS to public addresses, without redirects, retries or a proxy.
#[derive(Clone)]
pub struct NativeOutbound(Arc<Client>);

impl NativeOutbound {
    /// `identity_origin` may be `http` on this machine; then that one host is allowed besides the public web.
    pub fn new(identity_origin: Option<&str>) -> Self {
        let local = identity_origin.filter(|origin| origin.starts_with("http://"));
        let mut policy = AddressPolicy::default();
        if let Some(origin) = local {
            policy = policy.allow_host_of(origin);
        }
        Self(Arc::new(Client::new(ClientConfig {
            user_agent: "rightkit-account-service".to_owned(),
            request_timeout: CALL_TIMEOUT,
            response_timeout: Some(CALL_TIMEOUT),
            retry: RetryPolicy::none(),
            address_policy: policy,
            https_only: local.is_none(),
            ..ClientConfig::default()
        })))
    }

    fn call(&self, call: HttpCall, max_bytes: Option<usize>, limit: Duration) -> Result<HttpReply> {
        let method = match call.method {
            "GET" => HttpMethod::Get,
            "POST" => HttpMethod::Post,
            "PUT" => HttpMethod::Put,
            "PATCH" => HttpMethod::Patch,
            "DELETE" => HttpMethod::Delete,
            _ => return Err(Error::upstream()),
        };
        let mut request = rightkit_http::Request::new(method, call.url).deadline(limit);
        for (name, value) in call.headers {
            request = request.secret_header(name, value);
        }
        if let Some(body) = call.body {
            request = request.body(body);
        }
        if let Some(max) = max_bytes {
            request = request.max_response_bytes(max);
        }
        // The error is dropped: it can name the address, and nothing here is logged.
        let reply = self.0.send_any(&request).map_err(|_| Error::upstream())?;
        Ok(HttpReply {
            status: reply.status,
            body: reply.body,
        })
    }
}

#[async_trait(?Send)]
impl Outbound for NativeOutbound {
    async fn send(&self, call: HttpCall) -> Result<HttpReply> {
        self.call(call, None, CALL_TIMEOUT)
    }

    async fn send_bounded(
        &self,
        call: HttpCall,
        max_bytes: usize,
        timeout_ms: u64,
    ) -> Result<HttpReply> {
        self.call(call, Some(max_bytes), Duration::from_millis(timeout_ms))
    }
}

/// The vault Worker in a folder that holds the `dist` of `@rightkit/cloudflare-workers`.
#[derive(Clone)]
struct FolderBundle(Arc<Path>);

impl FolderBundle {
    fn read(&self) -> Result<WorkerBundle> {
        let missing = |_| Error::new(503, "config_error", "the vault bundle is not installed");
        let manifest =
            Manifest::read(&std::fs::read(self.0.join("manifest.json")).map_err(missing)?)?;
        let mut contents = Vec::with_capacity(manifest.files.len());
        for file in &manifest.files {
            let place = Manifest::place(file);
            let path = Path::new(&place);
            // Only files inside the folder.
            if !path.components().all(|c| matches!(c, Component::Normal(_))) {
                return Err(Error::storage());
            }
            contents.push(std::fs::read(self.0.join(path)).map_err(missing)?);
        }
        let bundle = manifest.bundle(contents);
        // Also checked at the start, so that a damaged file does not wait for the first set-up.
        if bundle
            .parts
            .iter()
            .any(|p| sha256_hex(&p.content) != p.sha256)
        {
            return Err(Error::storage());
        }
        Ok(bundle)
    }
}

#[async_trait(?Send)]
impl BundleSource for FolderBundle {
    async fn load(&self) -> Result<WorkerBundle> {
        self.read()
    }
}

/// Write a file whole, or not at all, where none is. A crash part-way leaves no half of one.
fn write_new(dir: &Path, name: &str, content: &[u8]) -> std::io::Result<()> {
    // One for each process: two that start at once must not share a draft.
    let draft = dir.join(format!("{name}.{}.new", std::process::id()));
    match std::fs::remove_file(&draft) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&draft)?;
    file.write_all(content)?;
    file.sync_all()?;
    // Unlike a rename, a link never takes the place of a file that is there.
    let linked = std::fs::hard_link(&draft, dir.join(name));
    std::fs::remove_file(&draft)?;
    linked?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn read_small(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::File::open(path) {
        Ok(file) => {
            let mut text = String::new();
            file.take(128).read_to_string(&mut text)?;
            Ok(Some(text))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A folder belongs to one app for good: another app's accounts and key are no use to it.
fn one_app(data_dir: &Path, app: &AppProfile) -> std::io::Result<()> {
    match read_small(&data_dir.join(APP_FILE))? {
        Some(held) if held.trim() == app.id => Ok(()),
        Some(_) => Err(std::io::Error::other("DATA_DIR belongs to another app")),
        None => write_new(data_dir, APP_FILE, app.id.as_bytes()),
    }
}

/// The key tickets are signed with: made when there is no account yet, and never replaced. A new key would lock every
/// vault out, so a key that is missing beside accounts stops the start.
fn ticket_seed(data_dir: &Path, no_accounts: bool) -> std::io::Result<[u8; 32]> {
    if let Some(text) = read_small(&data_dir.join(TICKET_KEY_FILE))? {
        return HEXLOWER
            .decode(text.trim().as_bytes())
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| std::io::Error::other("ticket.key does not hold a key; restore it"));
    }
    if !no_accounts {
        return Err(std::io::Error::other(
            "ticket.key is missing beside existing accounts; restore it from the backup",
        ));
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(std::io::Error::other)?;
    match write_new(data_dir, TICKET_KEY_FILE, HEXLOWER.encode(&seed).as_bytes()) {
        // Another start was first: its key is the one.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            ticket_seed(data_dir, false)
        }
        written => written.map(|()| seed),
    }
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    std::fs::set_permissions(
        dir,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )?;
    Ok(())
}

struct Host<O> {
    config: ServerConfig,
    seed: [u8; 32],
    store: SqliteAccountStore,
    outbound: O,
    bundle: FolderBundle,
    held: HeldPermissions,
    room: Arc<Semaphore>,
}

/// What a request brought, off the connection.
struct Incoming {
    method: &'static str,
    path: String,
    content_type: Option<String>,
    client_ip: String,
    origin: Option<String>,
    cookie: Option<String>,
    body: Vec<u8>,
}

impl<O: Outbound + Clone + Send + Sync + 'static> Host<O> {
    /// Blocks: SQLite and the outgoing calls do.
    fn answer(&self, incoming: &Incoming) -> AccountResponse {
        let config = &self.config;
        let mut service = AccountService::new(
            self.store.clone(),
            self.outbound.clone(),
            CloudflareSetupProvisioner {
                outbound: self.outbound.clone(),
                bundles: self.bundle.clone(),
            },
            AccountConfig {
                app: config.app,
                ticket_seed: self.seed,
                cf_client_id: config.cf_client_id.clone(),
                cf_redirect_uris: config.cf_redirect_uris.clone(),
                web_origin: config.web_origin.clone(),
                site_sign_in_only: config.site_sign_in_only,
                providers: vec![
                    OidcProvider::google(config.google_client_ids.clone()),
                    OidcProvider::apple(config.apple_client_ids.clone()),
                ],
            },
        )
        .with_held_permissions(self.held.clone());
        if let Some(sessions) = config
            .identity
            .as_ref()
            .and_then(|identity| identity.sessions(self.outbound.clone()))
        {
            service = service.with_sessions(Box::new(sessions));
        }
        // On a blocking thread, where waiting is allowed; the service's futures stay on it.
        tokio::runtime::Handle::current().block_on(service.handle_browser(
            AccountRequest {
                method: incoming.method,
                path: &incoming.path,
                content_type: incoming.content_type.as_deref(),
                client_ip: Some(&incoming.client_ip),
                body: &incoming.body,
                now_ms: now_ms(),
            },
            Browser {
                origin: incoming.origin.as_deref(),
                cookie: incoming.cookie.as_deref(),
            },
        ))
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

/// All `Cookie` headers as one: an HTTP/2 proxy may split them, and a planted second one must be seen.
fn cookies(headers: &HeaderMap) -> Option<String> {
    let all: Vec<_> = headers
        .get_all("cookie")
        .iter()
        // Another site's cookie may hold any byte; it must not hide the session.
        .map(|v| String::from_utf8_lossy(v.as_bytes()))
        .collect();
    (!all.is_empty()).then(|| all.join("; "))
}

fn refusal(status: u16, code: &str, message: &str) -> AccountResponse {
    AccountResponse {
        status,
        body: serde_json::json!({"error": {"code": code, "message": message}})
            .to_string()
            .into_bytes(),
        retry_after_s: None,
    }
}

fn response(web_origin: &str, answer: AccountResponse) -> Response {
    let mut response = Response::new(Body::from(answer.body));
    *response.status_mut() =
        StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let headers = response.headers_mut();
    headers.insert(
        "content-type",
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    if let Some(seconds) = answer.retry_after_s {
        headers.insert("retry-after", HeaderValue::from(seconds));
    }
    for (name, value) in cors_headers(web_origin) {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    }
    response
}

async fn handle<O: Outbound + Clone + Send + Sync + 'static>(
    State(host): State<Arc<Host<O>>>,
    request: Request<Body>,
) -> Response {
    let web_origin = host.config.web_origin.clone();
    let answer = work(host, request).await;
    response(&web_origin, answer)
}

async fn work<O: Outbound + Clone + Send + Sync + 'static>(
    host: Arc<Host<O>>,
    request: Request<Body>,
) -> AccountResponse {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    if parts.method == Method::GET && path == "/healthz" {
        return AccountResponse {
            status: 200,
            body: b"{\"ok\":true}".to_vec(),
            retry_after_s: None,
        };
    }
    if !path.starts_with(API_PREFIX) {
        return refusal(404, "not_found", "unknown route");
    }
    if parts.method == Method::OPTIONS {
        return AccountResponse {
            status: 204,
            body: Vec::new(),
            retry_after_s: None,
        };
    }
    let Ok(room) = Arc::clone(&host.room).try_acquire_owned() else {
        return AccountResponse {
            retry_after_s: Some(1),
            ..refusal(503, "server_busy", "try again in a moment")
        };
    };
    let body = match tokio::time::timeout(BODY_TIMEOUT, to_bytes(body, MAX_BODY_BYTES)).await {
        Ok(Ok(body)) => body.to_vec(),
        Ok(Err(_)) => return refusal(413, "body_too_large", "request body too large"),
        Err(_) => return refusal(408, "body_timeout", "the request did not arrive"),
    };
    // The web server sets it, once. Without it the request did not come through that server.
    let mut given = parts.headers.get_all(&host.config.client_ip_header).iter();
    let client_ip = match (given.next().and_then(|v| v.to_str().ok()), given.next()) {
        (Some(ip), None) if ip.trim().parse::<IpAddr>().is_ok() => ip.trim().to_owned(),
        _ => return refusal(400, "bad_request", "the request is not valid"),
    };
    let incoming = Incoming {
        method: if parts.method == Method::POST {
            "POST"
        } else {
            "OTHER"
        },
        path,
        content_type: header(&parts.headers, "content-type"),
        client_ip,
        origin: header(&parts.headers, "origin"),
        cookie: cookies(&parts.headers),
        body,
    };
    // Goes on when the caller leaves: a set-up under way still gives its Cloudflare permission back.
    tokio::task::spawn_blocking(move || {
        let _room = room;
        host.answer(&incoming)
    })
    .await
    .unwrap_or_else(|_| refusal(500, "internal", "the service failed"))
}

/// A server that is running. Dropping it does not stop it; [`Running::stopped`] waits for it.
pub struct Running {
    pub address: SocketAddr,
    server: JoinHandle<std::io::Result<()>>,
}

impl Running {
    pub async fn stopped(self) -> std::io::Result<()> {
        self.server.await.map_err(std::io::Error::other)?
    }
}

/// Serve until `stop` ends, then finish the requests under way.
pub async fn serve(
    config: ServerConfig,
    stop: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<Running> {
    let outbound = NativeOutbound::new(config.identity.as_ref().map(|i| i.origin.as_str()));
    serve_over(config, outbound, stop).await
}

/// [`serve`] with other outgoing calls, for tests.
pub async fn serve_over<O: Outbound + Clone + Send + Sync + 'static>(
    config: ServerConfig,
    outbound: O,
    stop: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<Running> {
    private_dir(&config.data_dir)?;
    one_app(&config.data_dir, config.app)?;
    let closed = |_| std::io::Error::other("the account database does not open");
    let store = SqliteAccountStore::open(&config.data_dir.join(DATABASE_FILE)).map_err(closed)?;
    let seed = ticket_seed(&config.data_dir, store.is_empty().map_err(closed)?)?;
    let bundle = FolderBundle(Arc::from(config.bundle_dir.as_path()));
    bundle
        .read()
        .map_err(|_| std::io::Error::other("BUNDLE_DIR does not hold a packaged vault Worker"))?;
    let listener = TcpListener::bind(config.listen).await?;
    let address = listener.local_addr()?;

    let pruned = store.clone();
    let prune = tokio::spawn(async move {
        let mut every = tokio::time::interval(PRUNE_EVERY);
        loop {
            every.tick().await;
            let store = pruned.clone();
            let done = tokio::task::spawn_blocking(move || store.prune(now_ms())).await;
            if !matches!(done, Ok(Ok(()))) {
                eprintln!("account-service: the clean-up failed");
            }
        }
    });
    let held = HeldPermissions::default();
    let swept = held.clone();
    let sweep = tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            every.tick().await;
            swept.drop_expired(now_ms());
        }
    });
    let host = Arc::new(Host {
        config,
        seed,
        store,
        outbound,
        bundle,
        held,
        room: Arc::new(Semaphore::new(MAX_CONCURRENT)),
    });
    let routes = Router::new().fallback(handle::<O>).with_state(host);
    let server = tokio::spawn(async move {
        let done = axum::serve(listener, routes)
            .with_graceful_shutdown(stop)
            .await;
        prune.abort();
        sweep.abort();
        done
    });
    Ok(Running { address, server })
}
