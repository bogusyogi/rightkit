//! Cloudflare Workers host: D1 (`DB`), `fetch` for outbound calls, secrets from the environment.
//!
//! Secrets: `TICKET_SIGNING_KEY` (64 hex). Vars: `APP_PROFILE` (`ward` or `prana`), `CF_CLIENT_ID`, `CF_REDIRECT_URIS`, `WEB_ORIGIN`,
//! `GOOGLE_CLIENT_IDS`, `APPLE_CLIENT_IDS` (lists are comma separated), and for shop sign-in
//! `IDENTITY_ORIGIN`, `IDENTITY_STORE`, `IDENTITY_STORE_HOST`, `IDENTITY_COOKIE`.

use std::future::Future;
use std::time::Duration;

use async_trait::async_trait;
use data_encoding::HEXLOWER;
use futures_util::StreamExt;
use serde::Deserialize;
use wasm_bindgen::JsValue;
use worker::{
    event, AbortController, AbortSignal, Context, D1Database, Date, Delay, Env, Fetch, Headers,
    Method, Request, RequestInit, RequestRedirect, Response, Result as WorkerResult,
    ScheduleContext, ScheduledEvent,
};

use crate::error::{Error, Result};
use crate::limit::within;
use crate::provision::Manifest;
use crate::store::{sql, Account, AccountStore};
use crate::{
    cors_headers, AccountConfig, AccountRequest, AccountService, Browser, BundleSource,
    CloudflareSetupProvisioner, HttpCall, HttpReply, OidcProvider, Outbound, SellRightSessions,
    MAX_BODY_BYTES,
};
use rightkit_account_client::AppProfile;
use rightkit_cloudflare_setup::WorkerBundle;

fn storage<E>(_: E) -> Error {
    Error::storage()
}

fn text(value: &str) -> JsValue {
    JsValue::from_str(value)
}

fn optional(value: Option<&str>) -> JsValue {
    value.map_or_else(JsValue::null, JsValue::from_str)
}

fn number(value: i64) -> JsValue {
    JsValue::from_f64(value as f64)
}

#[derive(Deserialize)]
struct AccountRow {
    account_id: String,
    login_identity: String,
    sync_worker_url: Option<String>,
    password_check: Option<String>,
    totp_seed: Option<String>,
}

impl From<AccountRow> for Account {
    fn from(row: AccountRow) -> Self {
        Self {
            account_id: row.account_id,
            login_identity: row.login_identity,
            sync_worker_url: row.sync_worker_url,
            password_check: row.password_check,
            totp_seed: row.totp_seed,
        }
    }
}

#[derive(Deserialize)]
struct Blocked {
    blocked_until: f64,
}

#[derive(Deserialize)]
struct Created {
    created_at: f64,
}

struct D1AccountStore(D1Database);

impl D1AccountStore {
    async fn first<T: serde::de::DeserializeOwned>(
        &self,
        statement: &str,
        values: &[JsValue],
    ) -> Result<Option<T>> {
        self.0
            .prepare(statement)
            .bind(values)
            .map_err(storage)?
            .first(None)
            .await
            .map_err(storage)
    }

    async fn run(&self, statement: &str, values: &[JsValue]) -> Result<()> {
        self.0
            .prepare(statement)
            .bind(values)
            .map_err(storage)?
            .run()
            .await
            .map_err(storage)?;
        Ok(())
    }

    async fn select(&self, column: &str, value: &str) -> Result<Vec<Account>> {
        self.rows(&sql::select_by(column), &[text(value)]).await
    }

    async fn rows(&self, query: &str, values: &[JsValue]) -> Result<Vec<Account>> {
        let rows: Vec<AccountRow> = self
            .0
            .prepare(query)
            .bind(values)
            .map_err(storage)?
            .all()
            .await
            .map_err(storage)?
            .results()
            .map_err(storage)?;
        Ok(rows.into_iter().map(Account::from).collect())
    }
}

#[async_trait(?Send)]
impl AccountStore for D1AccountStore {
    async fn create(&self, account: &Account) -> Result<bool> {
        let written: Option<serde_json::Value> = self
            .first(
                sql::INSERT_ACCOUNT,
                &[
                    text(&account.account_id),
                    text(&account.login_identity),
                    optional(account.sync_worker_url.as_deref()),
                    optional(account.password_check.as_deref()),
                    optional(account.totp_seed.as_deref()),
                ],
            )
            .await?;
        Ok(written.is_some())
    }

    async fn by_login(&self, login_identity: &str) -> Result<Option<Account>> {
        Ok(self
            .select("login_identity", login_identity)
            .await?
            .into_iter()
            .next())
    }

    async fn by_id(&self, account_id: &str) -> Result<Option<Account>> {
        Ok(self
            .select("account_id", account_id)
            .await?
            .into_iter()
            .next())
    }

    async fn by_worker(&self, url: &str, cloudflare_account: &str) -> Result<Vec<Account>> {
        self.rows(sql::SELECT_WORKER, &[text(url), text(cloudflare_account)])
            .await
    }

    async fn set_login(&self, was: &Account, account: &Account) -> Result<bool> {
        let written: Option<serde_json::Value> = self
            .first(
                sql::SET_LOGIN,
                &[
                    text(&account.account_id),
                    text(&account.login_identity),
                    optional(account.password_check.as_deref()),
                    optional(account.totp_seed.as_deref()),
                    text(&was.login_identity),
                    optional(was.password_check.as_deref()),
                    optional(was.totp_seed.as_deref()),
                    optional(was.sync_worker_url.as_deref()),
                ],
            )
            .await?;
        Ok(written.is_some())
    }

    async fn set_worker(
        &self,
        account_id: &str,
        url: &str,
        cloudflare_account: &str,
    ) -> Result<bool> {
        let written: Option<serde_json::Value> = self
            .first(
                sql::SET_WORKER,
                &[text(account_id), text(url), text(cloudflare_account)],
            )
            .await?;
        Ok(written.is_some())
    }

    async fn record_vault_created(&self, account_id: &str, at_s: i64) -> Result<()> {
        self.run(sql::INSERT_VAULT_CREATED, &[text(account_id), number(at_s)])
            .await
    }

    async fn vault_created(&self, account_id: &str) -> Result<Option<i64>> {
        let row: Option<Created> = self
            .first(sql::SELECT_VAULT_CREATED, &[text(account_id)])
            .await?;
        Ok(row.map(|r| r.created_at as i64))
    }

    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool> {
        let written: Option<serde_json::Value> = self
            .first(sql::INSERT_ONCE, &[text(id), number(expires_at_ms)])
            .await?;
        Ok(written.is_some())
    }

    async fn count_attempt(&self, key: &str, now_ms: i64) -> Result<i64> {
        let row: Option<Blocked> = self
            .first(sql::COUNT_ATTEMPT, &[text(key), number(now_ms)])
            .await?;
        row.map(|r| r.blocked_until as i64)
            .ok_or_else(Error::storage)
    }

    async fn blocked_until(&self, key: &str) -> Result<i64> {
        let row: Option<Blocked> = self.first(sql::BLOCKED_UNTIL, &[text(key)]).await?;
        Ok(row.map_or(0, |r| r.blocked_until as i64))
    }

    async fn count_window(&self, key: &str, limit: i64, now_ms: i64) -> Result<i64> {
        let row: Option<Blocked> = self
            .first(
                sql::COUNT_WINDOW,
                &[text(key), number(now_ms), number(limit)],
            )
            .await?;
        row.map(|r| r.blocked_until as i64)
            .ok_or_else(Error::storage)
    }
}

struct FetchOutbound;

/// Long enough to upload the vault Worker; a call that stalls must not hold a set-up open.
const CALL_TIMEOUT_MS: u64 = 30_000;

/// Make a call with the signal it gets, and cancel it once it fails or `timeout_ms` has passed.
async fn cancelled_after<T, F: Future<Output = Result<T>>>(
    timeout_ms: u64,
    call: impl FnOnce(AbortSignal) -> F,
) -> Result<T> {
    let controller = AbortController::default();
    let limit = Delay::from(Duration::from_millis(timeout_ms));
    let answer = within(call(controller.signal()), limit).await;
    if answer.is_err() {
        controller.abort();
    }
    answer
}

fn upstream<E>(_: E) -> Error {
    Error::upstream()
}

async fn fetch_call(call: HttpCall, signal: &AbortSignal) -> Result<Response> {
    let headers = Headers::new();
    for (name, value) in &call.headers {
        headers.set(name, value).map_err(upstream)?;
    }
    let mut init = RequestInit::new();
    // The set-up also uses PUT, PATCH and DELETE.
    init.with_method(Method::from(call.method.to_owned()))
        .with_headers(headers)
        // A redirect would carry the token, code or cookie elsewhere.
        .with_redirect(RequestRedirect::Manual);
    if let Some(body) = call.body {
        init.with_body(Some(js_sys::Uint8Array::from(body.as_slice()).into()));
    }
    let request = Request::new_with_init(&call.url, &init).map_err(upstream)?;
    Fetch::Request(request)
        .send_with_signal(signal)
        .await
        .map_err(upstream)
}

/// The status, and the body of a `200` read no further than `max_bytes`.
async fn fetch_capped(call: HttpCall, max_bytes: usize, signal: AbortSignal) -> Result<HttpReply> {
    let mut response = fetch_call(call, &signal).await?;
    let status = response.status_code();
    let mut body = Vec::new();
    if status == 200 {
        let mut stream = response.stream().map_err(upstream)?;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(upstream)?;
            if body.len().saturating_add(chunk.len()) > max_bytes {
                return Err(Error::upstream());
            }
            body.extend_from_slice(&chunk);
        }
    }
    Ok(HttpReply { status, body })
}

#[async_trait(?Send)]
impl Outbound for FetchOutbound {
    async fn send(&self, call: HttpCall) -> Result<HttpReply> {
        cancelled_after(CALL_TIMEOUT_MS, |signal| async move {
            let mut response = fetch_call(call, &signal).await?;
            Ok(HttpReply {
                status: response.status_code(),
                body: response.bytes().await.map_err(upstream)?,
            })
        })
        .await
    }

    async fn send_bounded(
        &self,
        call: HttpCall,
        max_bytes: usize,
        timeout_ms: u64,
    ) -> Result<HttpReply> {
        cancelled_after(timeout_ms, |signal| fetch_capped(call, max_bytes, signal)).await
    }
}

/// The vault Worker in the `BUNDLE` bucket, which holds the `dist` of `@rightkit/cloudflare-workers`.
struct R2Bundle(Env);

impl R2Bundle {
    async fn object(&self, key: &str) -> Result<Vec<u8>> {
        let missing = || Error::new(503, "config_error", "the vault bundle is not installed");
        let bucket = self.0.bucket("BUNDLE").map_err(|_| missing())?;
        let object = bucket.get(key).execute().await.map_err(storage)?;
        let body = object.ok_or_else(missing)?;
        body.body()
            .ok_or_else(missing)?
            .bytes()
            .await
            .map_err(storage)
    }
}

#[async_trait(?Send)]
impl BundleSource for R2Bundle {
    async fn load(&self) -> Result<WorkerBundle> {
        let manifest = Manifest::read(&self.object("manifest.json").await?)?;
        let mut contents = Vec::with_capacity(manifest.files.len());
        for file in &manifest.files {
            contents.push(self.object(&Manifest::place(file)).await?);
        }
        Ok(manifest.bundle(contents))
    }
}

fn list(env: &Env, name: &str) -> Vec<String> {
    env.var(name)
        .map(|v| v.to_string())
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn config(env: &Env) -> Result<AccountConfig> {
    let missing = || Error::new(503, "config_error", "the service is not configured");
    let ticket_seed = env
        .secret("TICKET_SIGNING_KEY")
        .ok()
        .and_then(|s| HEXLOWER.decode(s.to_string().trim().as_bytes()).ok())
        .and_then(|b| b.try_into().ok())
        .ok_or_else(missing)?;
    let one = |name: &str| {
        env.var(name)
            .ok()
            .map(|v| v.to_string())
            .filter(|v| !v.is_empty())
            .ok_or_else(missing)
    };
    Ok(AccountConfig {
        app: AppProfile::by_id(&one("APP_PROFILE")?).ok_or_else(missing)?,
        ticket_seed,
        cf_client_id: one("CF_CLIENT_ID")?,
        cf_redirect_uris: list(env, "CF_REDIRECT_URIS"),
        web_origin: one("WEB_ORIGIN")?,
        // Anything but the one word is a mistake that would leave the other routes open.
        site_sign_in_only: match one("SITE_SIGN_IN_ONLY").ok().as_deref() {
            None | Some("") => false,
            Some("yes") => true,
            Some(_) => return Err(missing()),
        },
        providers: vec![
            OidcProvider::google(list(env, "GOOGLE_CLIENT_IDS")),
            OidcProvider::apple(list(env, "APPLE_CLIENT_IDS")),
        ],
    })
}

fn respond(status: u16, body: Vec<u8>, retry_after_s: Option<u64>) -> WorkerResult<Response> {
    let headers = Headers::new();
    headers.set("content-type", "application/json; charset=utf-8")?;
    headers.set("cache-control", "no-store")?;
    headers.set("x-content-type-options", "nosniff")?;
    if let Some(seconds) = retry_after_s {
        headers.set("retry-after", &seconds.to_string())?;
    }
    Ok(Response::from_bytes(body)?
        .with_status(status)
        .with_headers(headers))
}

fn refuse(err: &Error) -> WorkerResult<Response> {
    let body = serde_json::json!({"error": {"code": err.code, "message": err.message}});
    respond(err.status, body.to_string().into_bytes(), err.retry_after_s)
}

#[event(fetch)]
pub async fn fetch(req: Request, env: Env, _ctx: Context) -> WorkerResult<Response> {
    let web_origin = env
        .var("WEB_ORIGIN")
        .map(|v| v.to_string())
        .unwrap_or_default();
    let mut response = if req.method() == Method::Options {
        // A preflight reads nothing and is the same for everyone; the browser compares the origin.
        Response::empty()?.with_status(204)
    } else {
        answer(req, env).await?
    };
    let headers = response.headers_mut();
    for (name, value) in cors_headers(&web_origin) {
        headers.set(name, &value)?;
    }
    Ok(response)
}

async fn answer(mut req: Request, env: Env) -> WorkerResult<Response> {
    let config = match config(&env) {
        Ok(config) => config,
        Err(err) => return refuse(&err),
    };
    let declared = req
        .headers()
        .get("content-length")?
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|len| len > MAX_BODY_BYTES) {
        return refuse(&Error::new(413, "body_too_large", "request body too large"));
    }
    let method = match req.method() {
        Method::Post => "POST",
        _ => "OTHER",
    };
    let path = req.url()?.path().to_owned();
    let content_type = req.headers().get("content-type")?;
    let client_ip = req.headers().get("cf-connecting-ip")?;
    let origin = req.headers().get("origin")?;
    let cookie = req.headers().get("cookie")?;
    // Read with a limit: a chunked request declares no length.
    let mut body = Vec::new();
    if method == "POST" {
        if let Ok(mut stream) = req.stream() {
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
                    return refuse(&Error::new(413, "body_too_large", "request body too large"));
                }
                body.extend_from_slice(&chunk);
            }
        }
    }
    let setting = |name: &str| env.var(name).map(|v| v.to_string()).unwrap_or_default();
    let sessions = SellRightSessions::new(
        FetchOutbound,
        &setting("IDENTITY_ORIGIN"),
        &setting("IDENTITY_STORE"),
        &setting("IDENTITY_STORE_HOST"),
    )
    .and_then(|sessions| sessions.cookie(&setting("IDENTITY_COOKIE")));
    let mut service = AccountService::new(
        D1AccountStore(env.d1("DB")?),
        FetchOutbound,
        CloudflareSetupProvisioner {
            outbound: FetchOutbound,
            bundles: R2Bundle(env),
        },
        config,
    );
    if let Some(sessions) = sessions {
        service = service.with_sessions(Box::new(sessions));
    }
    let response = service
        .handle_browser(
            AccountRequest {
                method,
                path: &path,
                content_type: content_type.as_deref(),
                client_ip: client_ip.as_deref(),
                body: &body,
                now_ms: i64::try_from(Date::now().as_millis()).unwrap_or(0),
            },
            Browser {
                origin: origin.as_deref(),
                cookie: cookie.as_deref(),
            },
        )
        .await;
    respond(response.status, response.body, response.retry_after_s)
}

/// Drop expired one-use ids and idle attempt counters.
#[event(scheduled)]
pub async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    let Ok(db) = env.d1("DB") else {
        return;
    };
    let store = D1AccountStore(db);
    let now = i64::try_from(Date::now().as_millis()).unwrap_or(0);
    for (statement, before) in [
        (sql::PRUNE_ONCE, now),
        (sql::PRUNE_ATTEMPTS, now.saturating_sub(86_400_000)),
    ] {
        if store.run(statement, &[number(before)]).await.is_err() {
            worker::console_error!("account-service clean-up failed");
        }
    }
}
