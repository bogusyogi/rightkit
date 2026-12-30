//! `apply` for a host that can only call out asynchronously, such as a Cloudflare Worker.
//!
//! The orchestrator in `setup.rs` is blocking. Rather than keep a second, asynchronous copy of its ownership checks,
//! this runs it against the answers gathered so far: each run stops at the first request that has no answer, the host
//! makes that one call, and the run starts again from the top. No request reaches Cloudflare twice. The clock and the
//! generated secrets are fixed for one drive, so every run asks the same things in the same order.
//!
//! The cost is repeated work proportional to the square of the number of calls (a few dozen), most of it parsing small
//! JSON answers. It has not been measured against a Worker's CPU limit.

use std::future::Future;
use std::sync::{Arc, Mutex};

use crate::api::CloudflareApiClient;
use crate::error::SetupError;
use crate::http::{Request, Response, Secret};
use crate::setup::{CloudflareSetupClient, SetupReport};
use crate::spec::SetupPlan;

/// One HTTPS call for the host to make. `headers` holds the token: do not log them or the body.
pub struct Call {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<Vec<u8>>,
}

pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

const MAX_CALLS: usize = 2000;

#[derive(Default)]
pub(crate) struct Replay {
    /// `METHOD url` of each answered request, with its answer.
    answered: Vec<(String, Response)>,
    cursor: usize,
    pending: Option<(String, Call)>,
}

impl Replay {
    pub(crate) fn answer(&mut self, request: &Request) -> Result<Response, SetupError> {
        // Once a run is waiting for an answer, nothing after that point may be asked: the orchestrator's clean-up on
        // error must not turn into a call.
        if self.pending.is_some() {
            return Err(SetupError::Transport("waiting for an earlier call".into()));
        }
        let call = request.to_call()?;
        let key = format!("{} {}", call.method, call.url);
        match self.answered.get(self.cursor) {
            Some((asked, response)) if *asked == key => {
                self.cursor += 1;
                Ok(response.clone())
            }
            Some(_) => Err(SetupError::Transport(
                "the set-up asked a different question on a second run".into(),
            )),
            None => {
                self.pending = Some((key, call));
                Err(SetupError::Transport("waiting for this call".into()))
            }
        }
    }
}

/// Apply `plan`, making every call through `send`. `now_ms` is the host's clock. The same ownership checks and the same
/// idempotence as [`CloudflareSetupClient::apply`].
pub async fn apply_over<F, Fut>(
    plan: &SetupPlan,
    token: &Secret,
    now_ms: i64,
    send: F,
) -> Result<SetupReport, SetupError>
where
    F: Fn(Call) -> Fut,
    Fut: Future<Output = Result<Reply, String>>,
{
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|_| SetupError::Io("OS random generator failed".into()))?;
    let replay = Arc::new(Mutex::new(Replay::default()));
    let poisoned = || SetupError::Transport("replay state was poisoned".into());
    for _ in 0..MAX_CALLS {
        replay.lock().map_err(|_| poisoned())?.cursor = 0;
        let client =
            CloudflareSetupClient::with_api(CloudflareApiClient::replaying(Arc::clone(&replay)))
                .fixed(now_ms, seed);
        let result = client.apply(token, plan);
        let pending = replay.lock().map_err(|_| poisoned())?.pending.take();
        let Some((key, call)) = pending else {
            return result;
        };
        let reply = send(call).await.map_err(SetupError::Transport)?;
        replay.lock().map_err(|_| poisoned())?.answered.push((
            key,
            Response {
                status: reply.status,
                body: reply.body,
            },
        ));
    }
    Err(SetupError::Transport(
        "the set-up made too many calls".into(),
    ))
}
