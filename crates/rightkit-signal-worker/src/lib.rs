//! Sealed signaling between one owner's computers and granted phones, as a Cloudflare Worker.

mod auth;
mod ledger;
mod queue;
mod room;
mod turn;

use worker::{event, Context, Date, Env, Method, Request, Response, Result};

pub use ledger::Ledger;
pub use room::Room;

fn now() -> i64 {
    Date::now().as_millis() as i64
}

/// The address the request was sent to, as it is signed.
fn address(request: &Request) -> Result<String> {
    let url = request.url()?;
    Ok(match (url.host_str().unwrap_or_default(), url.port()) {
        (host, Some(port)) => format!("{host}:{port}"),
        (host, None) => host.to_owned(),
    })
}

/// The device that signed the request, its body included.
fn signed_by(request: &Request, body: &[u8]) -> Result<std::result::Result<String, auth::Refusal>> {
    let headers = request.headers();
    let header = |name| headers.get(name).map(Option::unwrap_or_default);
    let signed = auth::Signed {
        key: &header("x-signal-key")?,
        at: &header("x-signal-at")?,
        signature: &header("x-signal-signature")?,
    };
    Ok(auth::device(
        &signed,
        &address(request)?,
        request.method().as_ref(),
        &request.path(),
        body,
        now(),
    ))
}

fn refused((status, reason): auth::Refusal) -> Result<Response> {
    Response::error(reason, status)
}

#[event(fetch)]
async fn fetch(request: Request, env: Env, _context: Context) -> Result<Response> {
    let path = request.path();
    let owners = auth::owners(&env.var("OWNERS")?.to_string());
    if owners.is_empty() {
        return Response::error("no owner device is set", 503);
    }
    match (request.method(), path.as_str()) {
        (Method::Get, _) => {
            if auth::room(&path).is_none_or(|(host, _)| !owners.contains(host)) {
                return Response::error("not found", 404);
            }
            let upgrade = request.headers().get("upgrade")?.unwrap_or_default();
            if !upgrade.eq_ignore_ascii_case("websocket") {
                return Response::error("expected a websocket", 426);
            }
            if let Err(no) = signed_by(&request, &[])? {
                return refused(no);
            }
            let room = env.durable_object("ROOM")?.get_by_name(&path)?;
            room.fetch_with_request(request).await
        }
        (Method::Post, "/access" | "/turn" | "/turn/revoke") => {
            let ledger = env.durable_object("LEDGER")?.get_by_name("ledger")?;
            ledger.fetch_with_request(request).await
        }
        _ => Response::error("not found", 404),
    }
}
