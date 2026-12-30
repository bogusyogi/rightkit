//! A mailbox for one owner's computers and cloud sessions, as a Cloudflare Worker with one Durable Object.

mod circle;
mod limits;
mod mailbox;

pub use circle::{Circle, FixedList, Member};
pub use limits::Limits;
pub use mailbox::Mailbox;

use worker::{event, Context, Env, Method, Request, Response, Result};

#[event(fetch)]
async fn fetch(request: Request, env: Env, _context: Context) -> Result<Response> {
    match (request.method(), request.path().as_str()) {
        (Method::Get, "/ping") => Response::ok("pong"),
        (Method::Get, "/mailbox") => {
            let upgrade = request.headers().get("upgrade")?.unwrap_or_default();
            if !upgrade.eq_ignore_ascii_case("websocket") {
                return Response::error("expected a websocket", 426);
            }
            let circle = env.var("CIRCLE").map(|v| v.to_string()).unwrap_or_default();
            if FixedList::parse(&circle).is_none() {
                return Response::error("no computer is in the circle", 503);
            }
            let mailbox = env.durable_object("MAILBOX")?.get_by_name("mailbox")?;
            mailbox.fetch_with_request(request).await
        }
        _ => Response::error("not found", 404),
    }
}
