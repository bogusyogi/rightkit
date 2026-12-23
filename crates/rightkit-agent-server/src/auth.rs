//! Daemon HTTP auth + LAN rate limiting.
//!
//! The owner listener's Host check, CORS, bearer check for the owner and request-rate limit are
//! the loopback host's (rightkit-daemon). A single `require_token` layer gates every route
//! (applied in `api::build_router`; the loopback host calls the router behind it), with a small,
//! explicit exemption set (`/health`, CORS preflight, and the signed webhook delivery endpoints).
//! It also resolves guest links. This file holds the LAN listener's request-rate limiter.
//! Extracted from `api.rs` so the auth surface, the entire unauthenticated boundary, is
//! auditable in isolation.

use crate::api::lock_recover;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, SystemTime};

// The exact set of GET routes that open an `EventSource`/SSE stream and
// therefore cannot set an `Authorization` header. This is the ONLY route
// family allowed to carry a credential as a `?access_token=` query
// param, and only a guest link (client API R4: the owner token is never read from a URL).
// Enumerated from the router assembly in `api_sessions.rs`
// (`sessions_routes()`), not substring-matched. Keep in sync with that file.

static STRICT_OWNER_AUTH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turns on the strict owner-auth rules of client API revision 2: an empty configured token
/// refuses every request (503), the owner token in a query string is refused (401), the LAN
/// limiter keeps one bucket per guest link and logs refusals, and a not-live event stream
/// answers a typed 404. Off by default: with it off every one of these behaves as before.
pub fn set_strict_owner_auth(on: bool) {
    STRICT_OWNER_AUTH.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// Whether [`set_strict_owner_auth`] is on.
pub fn strict_owner_auth() -> bool {
    STRICT_OWNER_AUTH.load(std::sync::atomic::Ordering::SeqCst)
}

/// Returns true for a request path that is a real SSE stream route (matches
/// the router's actual `/sessions/{id}/events` shape — a path ending in
/// `/events` with no further segments, never `/events/history` or any other
/// suffixed variant).
fn is_sse_route(path: &str) -> bool {
    let segments = path
        .strip_prefix('/')
        .unwrap_or(path)
        .split('/')
        .collect::<Vec<_>>();
    matches!(segments.as_slice(), ["sessions", id, "events"] if !id.is_empty())
}

/// Only these exact POST shapes may reach a handler without the daemon bearer.
/// The handler then requires the trigger-specific HMAC and fails closed. Admin
/// routes and lookalike/suffixed paths remain behind the bearer token.
fn is_signed_trigger_delivery_route(method: &Method, path: &str) -> bool {
    if *method != Method::POST {
        return false;
    }
    let segments = path
        .strip_prefix('/')
        .unwrap_or(path)
        .split('/')
        .collect::<Vec<_>>();
    matches!(
        segments.as_slice(),
        ["triggers", id, "deliver", "github" | "generic"] if !id.is_empty()
    )
}

/// The header the daemon sets on a request that carried the owner bearer; routes that need proof
/// of the owner's identity (`/adapt/proposals/apply`) read it. Never set for a guest or on the
/// LAN. Named in the host's namespace: `x-{app}-authenticated`.
pub(crate) fn authenticated_header() -> Option<axum::http::HeaderName> {
    axum::http::HeaderName::from_bytes(crate::host_identity::header("authenticated").as_bytes())
        .ok()
}

/// The deadline of a guest link or web credential. A renewal moves it. The entry in the
/// credential's table owns the sending half, so it closes when that entry goes: revoked, expired
/// or replaced.
pub(crate) type CredentialLife = tokio::sync::watch::Receiver<std::time::Instant>;

/// Resolves when the credential is over: its entry is gone, its deadline is reached, or the
/// computer's clock reaches `ends`. A deadline and a timer stand still while a Mac or Linux
/// computer sleeps, so `ends` is looked at every few seconds.
async fn ended(mut life: CredentialLife, ends: Option<SystemTime>) {
    const LOOK: Duration = Duration::from_secs(5);
    loop {
        let deadline = tokio::time::Instant::from_std(*life.borrow_and_update());
        let now = tokio::time::Instant::now();
        let left = ends.map(|ends| ends.duration_since(SystemTime::now()).unwrap_or_default());
        if now >= deadline || left == Some(Duration::ZERO) {
            return;
        }
        let next = match left {
            Some(left) => deadline.min(now + left.min(LOOK)),
            None => deadline,
        };
        tokio::select! {
            () = tokio::time::sleep_until(next) => {}
            renewed = life.changed() => {
                if renewed.is_err() {
                    return;
                }
            }
        }
    }
}

/// Ends the response body with the credential that asked for it. The credential is read once,
/// when the request arrives, and an event stream stays open long after that. Here and not in the
/// stream's handler, so every answer is covered, with the events it had already queued. An event
/// stream just ends; any other answer ends in an error, so that a part is not taken for the whole.
/// An upgraded connection would not be covered: no route offers one.
fn until_ended(response: Response, life: CredentialLife, ends: Option<SystemTime>) -> Response {
    let (parts, body) = response.into_parts();
    let event_stream = parts
        .headers
        .get(axum::http::header::CONTENT_TYPE)
        .is_some_and(|value| value.as_bytes().starts_with(b"text/event-stream"));
    let mut data = body.into_data_stream();
    let mut over = Some(Box::pin(ended(life, ends)));
    let body = futures_util::stream::poll_fn(move |cx| {
        let Some(end) = over.as_mut() else {
            return Poll::Ready(None);
        };
        if end.as_mut().poll(cx).is_pending() {
            return data.poll_next_unpin(cx);
        }
        over = None;
        Poll::Ready((!event_stream).then(|| Err(axum::Error::new("the credential has ended"))))
    });
    Response::from_parts(parts, Body::from_stream(body))
}

/// Auth middleware: every API request must carry the daemon's launch token.
/// `Authorization: Bearer <token>` is the canonical HTTP carrier.
/// The only other carrier is the `access_token` query parameter, ONLY on the SSE stream route
///   (`/sessions/{id}/events`), which is opened by `EventSource` and cannot
///   set headers, only for a host that keeps it
///   (`host_options::query_token_on_sse_route`), and only for a guest link. The owner token in
///   a query string is refused with the same 401 as a missing token (client API R4, D11). Every
///   other route is header-only: a query-param token on a non-SSE route is rejected with the
///   same 401 shape as a missing token, because query strings leak into logs/history/proxies.
///
/// Exactly three things pass without the token: CORS preflight (`OPTIONS`, which carries no
/// state), `GET /health` (the readiness probe that runs before a client holds a token) and the
/// two signed trigger delivery paths (the handler then requires the HMAC). `POST /health` and
/// every other method on `/health` need the token. An empty configured token no longer disables
/// the gate: every other request is refused with 503 (client API R2, D20; the real daemon always
/// generates a token before it binds).
///
/// An answer to a guest link or a web credential ends when that credential does
/// ([`until_ended`]), an open event stream included.
///
/// A request that carried the owner bearer is stamped with [`authenticated_header`]. Any stamp a
/// client sent is dropped first, so only this layer can set it. The owner token is refused on the
/// LAN listener, which serves guest links only (`crate::guest_shares`).
pub(crate) async fn require_token(
    State(expected): State<String>,
    mut req: Request,
    next: Next,
) -> Response {
    // A client may never carry the daemon's own "authenticated" stamp: drop it from every
    // request before anything else, then set it again only after the owner bearer check below.
    let stamp = authenticated_header();
    if let Some(name) = &stamp {
        req.headers_mut().remove(name);
    }
    // Strict mode only: with it off an empty token still disables the gate, as before.
    let strict = strict_owner_auth();
    if (!strict && expected.is_empty())
        || req.method() == Method::OPTIONS
        || is_health_probe(req.method(), req.uri().path())
        || is_signed_trigger_delivery_route(req.method(), req.uri().path())
    {
        return next.run(req).await;
    }
    if expected.is_empty() {
        // Fail closed: no token configured is a startup fault, never an open API.
        tracing::error!(
            event = "auth_token_unconfigured",
            "request refused: the daemon has no token configured"
        );
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "the daemon has no token configured",
        )
            .into_response();
    }
    let path_is_sse = is_sse_route(req.uri().path());
    let query_token_allowed = path_is_sse && crate::host_options::query_token_on_sse_route();
    // Extract the token into an owned value so the borrows on `req` end before
    // `req` is moved into `next.run`. The flag says the token came from the query string.
    let provided: Option<(String, bool)> = {
        let headers = req.headers();
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        header("authorization")
            .and_then(|a| a.strip_prefix("Bearer ").map(str::to_owned))
            .map(|token| (token, false))
            .or_else(|| {
                if !query_token_allowed {
                    return None;
                }
                req.uri()
                    .query()
                    .and_then(|q| {
                        q.split('&')
                            .find_map(|kv| kv.strip_prefix("access_token="))
                            .map(str::to_owned)
                    })
                    .map(|token| (token, true))
            })
    };
    let on_lan = req
        .extensions()
        .get::<crate::guest_shares::LanOrigin>()
        .is_some();
    match provided {
        // The owner token is never accepted from a URL (R4, D11): same answer as no token.
        Some((token, true))
            if strict && rightkit_crypto::ct_eq(token.as_bytes(), expected.as_bytes()) =>
        {
            (StatusCode::UNAUTHORIZED, "unauthorized").into_response()
        }
        Some((token, _)) if rightkit_crypto::ct_eq(token.as_bytes(), expected.as_bytes()) => {
            // The owner token never crosses the network in clear text: the LAN
            // listener (`serve --lan`) serves guest links only.
            if on_lan {
                return (
                    StatusCode::FORBIDDEN,
                    "the owner token is refused on the LAN listener; use the loopback address or a guest link",
                )
                    .into_response();
            }
            if let Some(name) = stamp {
                req.headers_mut()
                    .insert(name, axum::http::HeaderValue::from_static("true"));
            }
            next.run(req).await
        }
        // The browser client's credential (rightkit#2109): its own scope, header only, never on
        // the LAN listener, and never the owner stamp.
        Some((token, from_query))
            if crate::host_options::web_scoped_credential()
                && crate::web_credentials::is_live(&token) =>
        {
            if from_query {
                return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
            }
            if on_lan {
                return (
                    StatusCode::FORBIDDEN,
                    "a web credential is refused on the LAN listener",
                )
                    .into_response();
            }
            if !crate::web_credentials::allows(req.method(), req.uri().path()) {
                return (StatusCode::FORBIDDEN, "a web credential cannot do this").into_response();
            }
            let Some(life) = crate::web_credentials::life(&token) else {
                return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
            };
            until_ended(next.run(req).await, life, None)
        }
        // Guest links: one session, read and (if granted) approve, nothing else.
        Some((token, _)) => match crate::guest_shares::resolve(&token) {
            Some(guest) => {
                if !crate::guest_shares::guest_allows(req.method(), req.uri().path(), &guest) {
                    return (StatusCode::FORBIDDEN, "a guest link cannot do this").into_response();
                }
                let (life, ends) = (guest.life.clone(), guest.ends);
                req.extensions_mut().insert(guest);
                until_ended(next.run(req).await, life, Some(ends))
            }
            None => (StatusCode::UNAUTHORIZED, "unauthorized").into_response(),
        },
        None => (StatusCode::UNAUTHORIZED, "unauthorized").into_response(),
    }
}

/// The one unauthenticated read: `GET /health`.
fn is_health_probe(method: &Method, path: &str) -> bool {
    *method == Method::GET && path == "/health"
}

struct Bucket {
    tokens: f64,
    last: std::time::Instant,
    /// Stable number for the log line; never derived from a credential.
    client: u64,
    refused: u64,
}

const RATE_PER_SEC: f64 = 200.0;
const BURST: f64 = 400.0;
/// Buckets are dropped once idle this long, when the table has grown past [`PRUNE_ABOVE`].
const IDLE_BUCKET_SECS: u64 = 60;
const PRUNE_ABOVE: usize = 256;
/// A refusal is logged for a client when its count is 1, then once per this many.
const REFUSAL_LOG_EVERY: u64 = 100;

#[derive(Default)]
struct Buckets {
    by_client: std::collections::HashMap<String, Bucket>,
    next_client: u64,
}

/// A coarse token-bucket rate limiter for the LAN listener only: 200 requests per second with a
/// burst of 400 for each client (client API R, D13). A client is the guest link a request
/// presents; requests with no live guest link share one anonymous bucket, so the table is
/// bounded by the number of live shares. A refusal is logged with the client's number. It exists
/// to stop a runaway or hostile network client from pinning the daemon or starving the others.
/// The owner listener's limiter is the loopback host's.
#[derive(Clone)]
pub(crate) struct LanRateLimiter {
    inner: Arc<Mutex<Buckets>>,
}

impl LanRateLimiter {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Buckets::default())),
        }
    }
}

/// The bucket key of a request: the id of the live guest link it presents, else the shared
/// anonymous key (the empty string, which no share id equals).
fn client_key(req: &Request) -> String {
    if !strict_owner_auth() {
        // Off: one bucket for everyone, as before.
        return String::new();
    }
    let bearer = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|a| a.strip_prefix("Bearer "));
    let query = || {
        req.uri()
            .query()
            .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("access_token=")))
    };
    bearer
        .or_else(query)
        .and_then(crate::guest_shares::resolve)
        .map(|guest| guest.share_id)
        .unwrap_or_default()
}

pub(crate) async fn lan_rate_limit(
    State(rl): State<LanRateLimiter>,
    req: Request,
    next: Next,
) -> Response {
    let key = client_key(&req);
    let refusal = {
        let mut table = lock_recover(&rl.inner, "rl.inner");
        let now = std::time::Instant::now();
        if table.by_client.len() > PRUNE_ABOVE {
            table
                .by_client
                .retain(|_, bucket| now.duration_since(bucket.last).as_secs() < IDLE_BUCKET_SECS);
        }
        let next_client = table.next_client;
        let mut created = false;
        let b = table.by_client.entry(key).or_insert_with(|| {
            created = true;
            Bucket {
                tokens: BURST,
                last: now,
                client: next_client,
                refused: 0,
            }
        });
        let elapsed = now.duration_since(b.last).as_secs_f64();
        b.last = now;
        b.tokens = (b.tokens + elapsed * RATE_PER_SEC).min(BURST);
        let outcome = if b.tokens < 1.0 {
            b.refused += 1;
            Some((b.client, b.refused))
        } else {
            b.tokens -= 1.0;
            None
        };
        if created {
            table.next_client += 1;
        }
        outcome
    };
    if let Some((client, count)) = refusal {
        if strict_owner_auth() && count % REFUSAL_LOG_EVERY == 1 {
            tracing::warn!(
                event = "lan_rate_limited",
                client,
                refused_requests = count,
                path = %req.uri().path(),
                "LAN request refused: this client is over its rate limit"
            );
        }
        return (StatusCode::TOO_MANY_REQUESTS, "rate limited").into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod owner_stamp_tests {
    use super::{authenticated_header, require_token};
    use axum::{body::Body, http::Request, middleware, routing::post, Router};
    use tower::ServiceExt;

    /// A route that answers the stamp it saw, behind the real auth layer.
    fn app() -> Router {
        Router::new()
            .route(
                "/stamp",
                post(|headers: axum::http::HeaderMap| async move {
                    let name = authenticated_header().expect("header name");
                    headers
                        .get(name)
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or("none")
                        .to_string()
                }),
            )
            .layer(middleware::from_fn_with_state(
                "owner-token".to_string(),
                require_token,
            ))
    }

    async fn call(token: Option<&str>, spoof: bool) -> (u16, String) {
        let mut request = Request::builder().method("POST").uri("/stamp");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        if spoof {
            request = request.header(authenticated_header().expect("header name"), "true");
        }
        let response = app()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&body).to_string())
    }

    #[tokio::test]
    async fn only_the_owner_bearer_earns_the_authenticated_stamp() {
        assert_eq!(call(None, false).await.0, 401);
        assert_eq!(call(None, true).await.0, 401);
        assert_eq!(call(Some("wrong"), true).await.0, 401);
        assert_eq!(
            call(Some("owner-token"), false).await,
            (200, "true".to_string())
        );
        // A client-supplied stamp is dropped before the check and set again from the real token.
        assert_eq!(
            call(Some("owner-token"), true).await,
            (200, "true".to_string())
        );
    }
}

#[cfg(test)]
mod web_credential_tests {
    use super::require_token;
    use axum::{body::Body, http::Request, middleware, routing::get, Router};
    use tower::ServiceExt;

    /// rightkit#2109: through the real auth layer a web credential reaches the page's routes by
    /// header only, and nothing else.
    #[test]
    fn a_web_credential_is_header_only_and_kept_to_its_routes() {
        // The credential table's own tests move its clock forward, which drops live credentials.
        let _serial = crate::web_credentials::serial();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(header_only_and_kept_to_its_routes());
    }

    async fn header_only_and_kept_to_its_routes() {
        crate::host_options::set_web_scoped_credential(true);
        let (token, _) = crate::web_credentials::mint().expect("mint");
        let app = Router::new()
            .route("/sessions/{id}/events", get(|| async {}))
            .route("/clients", get(|| async {}))
            .layer(middleware::from_fn_with_state(
                "owner-token".to_string(),
                require_token,
            ));
        let status = |uri: String, header: bool| {
            let app = app.clone();
            let mut request = Request::builder().uri(uri);
            if header {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            async move {
                app.oneshot(request.body(Body::empty()).unwrap())
                    .await
                    .unwrap()
                    .status()
                    .as_u16()
            }
        };
        assert_eq!(status("/sessions/a/events".into(), true).await, 200);
        assert_eq!(status("/clients".into(), true).await, 403);
        let in_url = format!("/sessions/a/events?access_token={token}");
        assert_eq!(status(in_url, false).await, 401);
    }
}

#[cfg(test)]
mod ended_credential_tests {
    use super::{ended, require_token};
    use axum::body::{Body, Bytes};
    use axum::{middleware, routing::get, Router};
    use std::convert::Infallible;
    use std::future::Future;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const WAIT: Duration = Duration::from_secs(20);

    /// Opens an event stream with `token` on a real server, waits for `end` to end the credential,
    /// queues one more event, and returns what the client still received until the server closed
    /// the stream.
    async fn received_after(token: &str, end: impl Future<Output = ()>) -> String {
        let (events, source) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(8);
        let source = Arc::new(Mutex::new(Some(source)));
        let app = Router::new()
            .route(
                "/sessions/{id}/events",
                get(move || {
                    let source = source.lock().unwrap().take().expect("one request");
                    async move {
                        (
                            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                            Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(source)),
                        )
                    }
                }),
            )
            .layer(middleware::from_fn_with_state(
                "owner-token".to_string(),
                require_token,
            ));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await });

        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        let request = format!(
            "GET /sessions/a/events HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await.unwrap();
        events
            .send(Ok(Bytes::from_static(b"first event")))
            .await
            .unwrap();
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("first event") {
            let read = client.read_buf(&mut seen).await.unwrap();
            assert_ne!(read, 0, "closed too early: {seen:?}");
        }

        end.await;
        // Refused when the server has let go of the stream already, which is as good.
        let _ = events.try_send(Ok(Bytes::from_static(b"later event")));
        let mut rest = Vec::new();
        tokio::time::timeout(WAIT, client.read_to_end(&mut rest))
            .await
            .expect("the stream ends with its credential")
            .unwrap();
        tokio::time::timeout(WAIT, events.closed())
            .await
            .expect("the handler's side is released");
        server.abort();
        String::from_utf8_lossy(&rest).into_owned()
    }

    #[tokio::test]
    async fn a_revoked_guest_link_ends_its_open_stream() {
        let (id, token, _) = crate::guest_shares::mint("a", 3600, false).expect("mint");
        let rest = received_after(&token, async {
            assert!(crate::guest_shares::revoke(&id));
        })
        .await;
        assert!(!rest.contains("later event"), "{rest}");
    }

    #[tokio::test]
    async fn an_expired_guest_link_ends_its_open_stream() {
        let life = Duration::from_secs(10);
        let (_, token, _) = crate::guest_shares::mint_for("a", life, false).expect("mint");
        let rest = received_after(&token, tokio::time::sleep(life)).await;
        assert!(!rest.contains("later event"), "{rest}");
    }

    #[test]
    fn a_web_credential_that_is_gone_ends_its_open_stream() {
        let _serial = crate::web_credentials::serial();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async {
                crate::host_options::set_web_scoped_credential(true);
                let (token, _) = crate::web_credentials::mint().expect("mint");
                let rest = received_after(&token, async {
                    crate::web_credentials::forget_all();
                })
                .await;
                assert!(!rest.contains("later event"), "{rest}");
            });
    }

    #[tokio::test(start_paused = true)]
    async fn a_renewal_moves_the_end() {
        let start = tokio::time::Instant::now();
        let minutes = |count: u64| (start + Duration::from_secs(60 * count)).into_std();
        let (deadline, life) = tokio::sync::watch::channel(minutes(1));
        let end = tokio::spawn(async move {
            ended(life, None).await;
            tokio::time::Instant::now()
        });
        tokio::task::yield_now().await;
        deadline.send_replace(minutes(2));
        let lived = end.await.unwrap() - start;
        assert!(lived >= Duration::from_secs(120), "{lived:?}");
        assert!(lived < Duration::from_secs(121), "{lived:?}");
    }

    #[tokio::test]
    async fn the_computers_clock_ends_a_credential_whose_deadline_stood_still() {
        let later = std::time::Instant::now() + Duration::from_secs(3600);
        let (_deadline, life) = tokio::sync::watch::channel(later);
        let soon = std::time::SystemTime::now() + Duration::from_secs(1);
        tokio::time::timeout(WAIT, ended(life, Some(soon)))
            .await
            .expect("over");
    }

    #[tokio::test]
    async fn an_answer_cut_by_its_credentials_end_is_not_taken_for_whole() {
        use tower::ServiceExt;
        let (id, token, _) = crate::guest_shares::mint("a", 3600, false).expect("mint");
        let app = Router::new()
            .route(
                "/sessions/{id}/events/history",
                get(move || async move {
                    assert!(crate::guest_shares::revoke(&id));
                    "the history"
                }),
            )
            .layer(middleware::from_fn_with_state(
                "owner-token".to_string(),
                require_token,
            ));
        let request = axum::extract::Request::builder()
            .uri("/sessions/a/events/history")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let answer = app.oneshot(request).await.unwrap();
        assert!(axum::body::to_bytes(answer.into_body(), 1024)
            .await
            .is_err());
    }
}
