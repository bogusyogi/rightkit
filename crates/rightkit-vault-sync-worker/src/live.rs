//! The live line of one account (`GET /v2/sync/live`), as a Durable Object: the one place where a request that waits and
//! the request that ends the wait meet. It holds a counter and the waiting requests, keeps nothing, and is told nothing
//! but that something changed.
use std::cell::{Cell, RefCell};
use std::time::Duration;

use futures_channel::oneshot;
use futures_util::future::{select, Either};
use futures_util::pin_mut;
use rightkit_vault_sync_server::LIVE_WAIT_MS;
use worker::{
    durable_object, Date, Delay, DurableObject, Env, Error, Request, Response, Result, State, Stub,
};

/// The binding a deployment gives the object. A Worker without it answers 404, and clients ask now and then instead.
pub const BINDING: &str = "LIVE";

#[durable_object]
pub struct LiveLine {
    /// Starts at the clock, so that a mark of an earlier life of the object is not taken for one of this.
    mark: Cell<u64>,
    waiting: RefCell<Vec<oneshot::Sender<()>>>,
}

impl DurableObject for LiveLine {
    fn new(_state: State, _env: Env) -> Self {
        Self {
            mark: Cell::new(Date::now().as_millis()),
            waiting: RefCell::new(Vec::new()),
        }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        let url = req.url()?;
        if url.path() == "/changed" {
            self.mark.set(self.mark.get().wrapping_add(1));
            for waiting in self.waiting.take() {
                // One that is gone has asked again, or will.
                let _gone = waiting.send(());
            }
            return Response::ok("");
        }
        if url.query() == Some(self.mark.get().to_string().as_str()) {
            let (tell, told) = oneshot::channel();
            self.waiting.borrow_mut().push(tell);
            let over = Delay::from(Duration::from_millis(LIVE_WAIT_MS));
            pin_mut!(told, over);
            if let Either::Right(_) = select(told, over).await {
                self.waiting.borrow_mut().retain(|w| !w.is_canceled());
            }
        }
        Response::ok(self.mark.get().to_string())
    }
}

fn line(env: &Env, name: &str) -> Result<Stub> {
    env.durable_object(BINDING)?.id_from_name(name)?.get_stub()
}

/// The mark once it differs from `held`, or as it is when the wait is over. `None`: this deployment has no live line.
pub async fn wait(env: &Env, name: &str, held: Option<&str>) -> Option<Result<String>> {
    let line = line(env, name).ok()?;
    let held = held
        .filter(|h| h.bytes().all(|c| c.is_ascii_digit()))
        .unwrap_or("");
    Some(ask(&line, &format!("https://live/wait?{held}")).await)
}

async fn ask(line: &Stub, url: &str) -> Result<String> {
    let mut answer = line.fetch_with_str(url).await?;
    if answer.status_code() != 200 {
        return Err(Error::RustError("the live line did not answer".to_owned()));
    }
    answer.text().await
}

/// Ends every wait of the account. A failure is not one of the write that was just made: the others find it later.
pub async fn changed(env: Env, name: String) {
    if let Ok(line) = line(&env, &name) {
        let _late = line.fetch_with_str("https://live/changed").await;
    }
}
