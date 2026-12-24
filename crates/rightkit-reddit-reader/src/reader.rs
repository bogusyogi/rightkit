//! The reader's rules: input checks, the one anonymous listing GET, the per-thread checks, and the order of
//! the checks. The store and the endpoint settings are reached only through [`ReaderPort`].
use rightkit_http::{HttpError, Method, Request, RetryPolicy};
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::http::{self, RetryAfter};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{bad, parse_input, require_channel, to_value};
use serde_json::Value;

use crate::port::ReaderPort;
use crate::protocol::{
    RedditFetchInput, RedditFetchOutput, RedditListInput, RedditListOutput, RedditThread,
};
use crate::Fail;

/// Longest subreddit name Reddit allows.
const SUBREDDIT_MAX: usize = 21;
/// Longest thread id accepted. Reddit ids are short base-36 strings.
const THREAD_ID_MAX: usize = 20;
/// Largest epoch second a created time may name (9999-12-31T23:59:59Z).
const EPOCH_MAX: f64 = 253_402_300_799.0;
/// The host every stored permalink names. A fact of the platform, not of any host app.
const PERMALINK_HOST: &str = "https://www.reddit.com";

/// What the host app names for the reader. Both are the host's product values, passed in, never built here.
#[derive(Debug, Clone, Copy)]
pub struct ReaderConfig<'a> {
    /// The platform key: the host's endpoint setting name for the reader. It is also the first path segment
    /// of the listing URL (`{base}/{platform}/r/{subreddit}/new.json`), as the loopback listing route expects.
    pub platform: &'a str,
    /// Sent on the one anonymous request. It names the reader; it is not a credential.
    pub user_agent: &'a str,
}

/// The reader over a host port. Build one per call with the host's port and config.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a, P: ReaderPort> {
    port: &'a P,
    config: ReaderConfig<'a>,
}

impl<'a, P: ReaderPort> Reader<'a, P> {
    pub fn new(port: &'a P, config: ReaderConfig<'a>) -> Self {
        Self { port, config }
    }

    /// `reddit_reader.fetch`. The host checks its gate before calling this. The checks then run in this order,
    /// and the first failure stores nothing: input, subreddit, `now`, channel in scope, base URL, the listing
    /// read, every thread parsed, the store.
    pub fn fetch(&self, input: Value) -> Result<Value, Fail> {
        let req: RedditFetchInput = parse_input(input, "reddit_reader.fetch")?;
        subreddit_ok(&req.subreddit)?;
        let raw_now = req
            .now
            .as_deref()
            .ok_or_else(|| bad("now is required: the reader takes its clock from the input"))?;
        let fetched_at = time::format_instant(time::parse_instant(raw_now, "now")?);

        require_channel(self.port, &req.scope)?;
        let base = self
            .port
            .base_url(self.config.platform, req.base_url.as_deref())?;
        let url = format!(
            "{base}/{}/r/{}/new.json",
            self.config.platform, req.subreddit
        );
        let listing = self.get_listing(&url)?;
        let threads = parse_listing(&listing, &req.scope, &req.subreddit, &fetched_at)?;
        let seen = threads.len() as i64;
        let stored = self.port.store_threads(&req.scope, &threads)?;

        to_value(&RedditFetchOutput {
            scope: req.scope,
            subreddit: req.subreddit,
            fetched_at,
            seen,
            stored,
            already_stored: seen - stored,
        })
    }

    /// `reddit_reader.list`: every stored thread in scope, newest first. Makes no network call.
    pub fn list(&self, input: Value) -> Result<Value, Fail> {
        let req: RedditListInput = parse_input(input, "reddit_reader.list")?;
        require_channel(self.port, &req.scope)?;
        let threads = self.port.list_threads(&req.scope)?;
        to_value(&RedditListOutput {
            scope: req.scope,
            threads,
        })
    }

    /// One anonymous GET of the listing: no Authorization header, no cookie, no body. A 429 stops the fetch
    /// with `rate_limited` and the retry-after value. Nothing is parsed or stored on any failure.
    fn get_listing(&self, url: &str) -> Result<Value, Fail> {
        let client = http::client();
        let request = Request::new(Method::Get, url)
            .header("Accept", "application/json")
            .header("User-Agent", self.config.user_agent)
            .retry(RetryPolicy::none());
        match client.send_any(&request) {
            Ok(response) => {
                let status = response.status;
                match status {
                    200..=299 => serde_json::from_slice::<Value>(&response.body)
                        .map_err(|e| bad_response(format!("the listing is not JSON: {e}"))),
                    429 => {
                        let retry = response
                            .header("retry-after")
                            .map_or(RetryAfter::Unspecified, http::parse_retry_after);
                        Err((
                            "rate_limited",
                            format!(
                                "the platform answered 429; nothing was stored; retry_after={}",
                                retry_text(retry)
                            ),
                        ))
                    }
                    500..=599 => {
                        Err(("server_error", format!("HTTP {status}; nothing was stored")))
                    }
                    _ => Err((
                        "platform_rejected",
                        format!("HTTP {status}; nothing was stored"),
                    )),
                }
            }
            Err(HttpError::Transport { message, .. }) => Err(("connection_failed", message)),
            Err(HttpError::Timeout { .. }) => Err((
                "timeout",
                "the listing request timed out; nothing was stored".to_string(),
            )),
            Err(HttpError::InvalidRequest(message)) => Err(("invalid_request", message)),
            Err(other) => Err(("connection_failed", other.to_string())),
        }
    }
}

fn bad_response(msg: impl Into<String>) -> Fail {
    ("bad_response", msg.into())
}

/// The bare subreddit name: 1 to 21 letters, digits or underscores. It becomes a URL path segment, so a
/// slash, a dot, a space or an `r/` prefix is refused.
fn subreddit_ok(name: &str) -> Result<(), Fail> {
    let ok = !name.is_empty()
        && name.len() <= SUBREDDIT_MAX
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(bad(format!(
            "subreddit must be 1 to {SUBREDDIT_MAX} letters, digits or underscores, without the r/ prefix, got {name:?}"
        )))
    }
}

/// The retry-after value as the platform gave it, for the error message.
fn retry_text(retry: RetryAfter) -> String {
    match retry {
        RetryAfter::Seconds(secs) => format!("{secs}s"),
        RetryAfter::At(at) => format!("at {}", time::format_instant(at)),
        RetryAfter::Unspecified => "unspecified".to_string(),
    }
}

/// Every thread of the listing, each field checked. One bad child refuses the whole listing, so a partial
/// listing is never stored.
fn parse_listing(
    body: &Value,
    scope: &Scope,
    subreddit: &str,
    fetched_at: &str,
) -> Result<Vec<RedditThread>, Fail> {
    let children = body
        .get("data")
        .and_then(|data| data.get("children"))
        .and_then(Value::as_array)
        .ok_or_else(|| bad_response("the listing has no data.children array"))?;
    children
        .iter()
        .map(|child| thread_of(child, scope, subreddit, fetched_at))
        .collect()
}

/// One listing child as a thread. The permalink must be a `/r/` path with no whitespace or control
/// characters; it is stored under the fixed reddit.com host.
fn thread_of(
    child: &Value,
    scope: &Scope,
    fallback_subreddit: &str,
    fetched_at: &str,
) -> Result<RedditThread, Fail> {
    let data = child
        .get("data")
        .filter(|data| data.is_object())
        .ok_or_else(|| bad_response("a listing child has no data object"))?;
    let text = |key: &str| -> Result<String, Fail> {
        data.get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| bad_response(format!("thread field {key} is not a string")))
    };

    let thread_id = text("id")?;
    if thread_id.is_empty()
        || thread_id.len() > THREAD_ID_MAX
        || !thread_id.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err(bad_response(format!(
            "thread id {thread_id:?} is not a short alphanumeric id"
        )));
    }
    let path = text("permalink")?;
    if !path.starts_with("/r/") || path.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad_response(format!(
            "thread {thread_id} has a permalink that is not a reddit /r/ path"
        )));
    }
    let created = data
        .get("created_utc")
        .and_then(Value::as_f64)
        .filter(|secs| (0.0..=EPOCH_MAX).contains(secs))
        .ok_or_else(|| bad_response(format!("thread {thread_id} has no valid created_utc")))?;
    let score = data
        .get("score")
        .and_then(Value::as_i64)
        .ok_or_else(|| bad_response(format!("thread {thread_id} has no integer score")))?;
    let comment_count = data
        .get("num_comments")
        .and_then(Value::as_i64)
        .filter(|n| *n >= 0)
        .ok_or_else(|| bad_response(format!("thread {thread_id} has no valid num_comments")))?;

    Ok(RedditThread {
        scope: scope.clone(),
        thread_id,
        subreddit: data
            .get("subreddit")
            .and_then(Value::as_str)
            .unwrap_or(fallback_subreddit)
            .to_string(),
        title: text("title")?,
        author: text("author")?,
        permalink: format!("{PERMALINK_HOST}{path}"),
        created_at: time::format_instant(created.trunc() as i64),
        score,
        comment_count,
        fetched_at: fetched_at.to_string(),
    })
}
