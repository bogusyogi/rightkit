//! A mailbox for one owner's computers and cloud sessions, as a Cloudflare Worker with one Durable Object.

mod circle;
mod limits;
mod mailbox;

pub use circle::{Challenge, Circle, FixedList, Listed, Member};
pub use limits::Limits;
pub use mailbox::Mailbox;

use rightkit_circle_list::host::Setup;
use serde_json::json;
use worker::{event, Context, Env, Method, Request, Response, Result};

#[event(fetch)]
async fn fetch(request: Request, env: Env, _context: Context) -> Result<Response> {
    match (request.method(), request.path().as_str()) {
        (Method::Get, "/ping") => Response::ok("pong"),
        (Method::Get, "/health") => health(&env),
        (Method::Get, "/mailbox") => {
            let upgrade = request.headers().get("upgrade")?.unwrap_or_default();
            if !upgrade.eq_ignore_ascii_case("websocket") {
                return Response::error("expected a websocket", 426);
            }
            match Setup::from_env(&env) {
                Ok(Some(_)) => {}
                Ok(None) if fixed(&env).is_some() => {}
                Ok(None) => return Response::error("no computer is in the circle", 503),
                Err(why) => return Response::error(why, 503),
            }
            let mailbox = env.durable_object("MAILBOX")?.get_by_name("mailbox")?;
            mailbox.fetch_with_request(request).await
        }
        _ => Response::error("not found", 404),
    }
}

fn fixed(env: &Env) -> Option<FixedList> {
    FixedList::parse(&env.var("CIRCLE").map(|v| v.to_string()).unwrap_or_default())
}

/// Which list admits computers, with nothing that names one. `moved` is true with the signed circle list.
fn health(env: &Env) -> Result<Response> {
    let answer = match Setup::from_env(env) {
        Ok(Some(_)) => json!({ "admission": "circle", "moved": true }),
        Ok(None) if fixed(env).is_some() => json!({
            "admission": "fixed",
            "moved": false,
            "note": "computers are still set by CIRCLE; set CIRCLE_ROOT, CIRCLE_ACCOUNT, CIRCLE_APP and CIRCLE_DB to admit by the signed device list",
        }),
        Ok(None) => json!({ "admission": "none", "moved": false }),
        Err(why) => json!({ "admission": "broken", "moved": false, "note": why }),
    };
    Response::from_json(&answer)
}
