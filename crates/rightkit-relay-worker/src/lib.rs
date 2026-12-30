//! An iroh relay for one owner's devices, as a Cloudflare Worker with one Durable Object.

mod access;
mod budget;
mod protocol;
mod relay;

use rightkit_circle_list::host::Setup;
use serde_json::json;
use worker::{event, Context, Env, Method, Request, Response, ResponseBuilder, Result};

pub use relay::Relay;

#[event(fetch)]
async fn fetch(request: Request, env: Env, _context: Context) -> Result<Response> {
    let path = request.path();
    match (request.method(), path.as_str()) {
        (Method::Get, "/ping") => {
            return ResponseBuilder::new()
                .with_header("access-control-allow-origin", "*")?
                .with_header("cache-control", "no-store")?
                .ok("pong")
        }
        (Method::Get, "/generate_204") => {
            return Ok(ResponseBuilder::new().with_status(204).empty())
        }
        (Method::Get, "/relay") => {
            let upgrade = request.headers().get("upgrade")?.unwrap_or_default();
            if !upgrade.eq_ignore_ascii_case("websocket") {
                return Response::error("expected a websocket", 426);
            }
        }
        (Method::Get, "/health") => return health(&env),
        (Method::Post, "/access" | "/circle") => {}
        _ => return Response::error("not found", 404),
    }
    match Setup::from_env(&env) {
        Ok(Some(_)) => {}
        Ok(None) if path == "/circle" => return Response::error("no circle is set", 404),
        Ok(None) => {
            if access::owners(&env.var("OWNERS")?.to_string()).is_empty() {
                return Response::error("no owner device is set", 503);
            }
        }
        Err(why) => return Response::error(why, 503),
    }
    if budget::monthly_bytes(&env.var("MONTHLY_GB")?.to_string()).is_none() {
        return Response::error("MONTHLY_GB is not an amount", 503);
    }
    let relay = env.durable_object("RELAY")?.get_by_name("relay")?;
    relay.fetch_with_request(request).await
}

/// How owner devices are admitted, with nothing that names one. `moved` is false while the deployment
/// still admits by `OWNERS`.
fn health(env: &Env) -> Result<Response> {
    let owners = !access::owners(&env.var("OWNERS")?.to_string()).is_empty();
    let answer = match Setup::from_env(env) {
        Ok(Some(_)) => json!({ "admission": "circle", "moved": true }),
        Ok(None) if owners => json!({
            "admission": "owners",
            "moved": false,
            "note": "owner devices are still set by OWNERS; set CIRCLE_ROOT, CIRCLE_ACCOUNT, CIRCLE_APP and CIRCLE_DB to admit by the signed device list",
        }),
        Ok(None) => json!({ "admission": "none", "moved": false }),
        Err(why) => json!({ "admission": "broken", "moved": false, "note": why }),
    };
    Response::from_json(&answer)
}
