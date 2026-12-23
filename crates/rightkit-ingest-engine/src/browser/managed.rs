//! The engine's browser backend: rightkit-browser (Chrome DevTools Protocol) behind the
//! synchronous `HeadlessBrowser` trait.
//!
//! One `ManagedBrowser` owns one tokio runtime and, once `open` runs, one rightkit-browser
//! session with one page. Every trait call spawns its work on that runtime and waits for it
//! from the calling thread, polling the caller's cancel flag, so a cancelled or timed-out call
//! aborts the in-flight CDP work. `close` shuts Chrome down (its whole process tree) and drops
//! the runtime; the next `open` starts again from scratch.
//!
//! Network safety is rightkit-browser's own: its default policy blocks loopback, link-local,
//! private and non-http(s) targets, and every connection Chrome makes goes through its pinning
//! proxy. Name resolution comes from the engine (`pin::browser_network_policy`), so the page
//! host connects to the address the engine already vetted.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rightkit_browser::{
    BrowserError, BrowserPage, BrowserSession, InterceptDecision, InterceptFailure, InterceptStage,
    InterceptedRequest, LaunchOptions, ProfileSpec, RequestInterceptor, Target,
};
use serde_json::Value;

use super::pin::browser_network_policy;
use super::{BrowserConfig, HeadMode, HeadlessBrowser, COMMAND_TIMEOUT};

/// How often a waiting caller samples its cancel flag.
const POLL: Duration = Duration::from_millis(100);
/// Cold Chrome start: first launch can include sandbox-access grants.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(180);
/// Graceful Chrome shutdown wait in `close`.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(15);
/// Extra time the outer wait gets over the selector poll's own deadline.
const WAIT_SLACK: Duration = Duration::from_secs(5);
const SELECTOR_POLL: Duration = Duration::from_millis(250);
/// CDP resource types dropped when resource blocking is on.
const BLOCKED_RESOURCE_TYPES: [&str; 4] = ["Image", "Media", "Font", "Stylesheet"];
/// Marks the element a `click` resolved, so the unique-selector click API can reach it.
const CLICK_MARK: &str = "data-sr-click";

type DecisionFuture = Pin<Box<dyn Future<Output = InterceptDecision> + Send>>;

struct Live {
    session: Arc<BrowserSession>,
    page: Arc<BrowserPage>,
}

#[derive(Default)]
struct State {
    runtime: Option<tokio::runtime::Runtime>,
    live: Option<Live>,
}

/// Stealth values applied to the page: identity and headers an article site expects.
#[derive(Clone)]
struct PageSetup {
    user_agent: Option<String>,
    headers: Vec<(String, String)>,
    block_resources: bool,
}

pub struct ManagedBrowser {
    config: BrowserConfig,
    stealth: bool,
    state: Mutex<State>,
}

impl ManagedBrowser {
    /// Stealth (blink flag, desktop UA and headers) turns on for any non-default config knob,
    /// as it did for the previous backend.
    pub fn from_config(config: BrowserConfig) -> Self {
        let stealth = config.block_resources
            || config.user_agent.is_some()
            || config.head_mode != HeadMode::default();
        Self {
            config,
            stealth,
            state: Mutex::new(State::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn handle(&self) -> Result<tokio::runtime::Handle, String> {
        let mut state = self.lock();
        if let Some(runtime) = &state.runtime {
            return Ok(runtime.handle().clone());
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ingest-browser")
            .enable_all()
            .build()
            .map_err(|e| format!("browser runtime: {e}"))?;
        let handle = runtime.handle().clone();
        state.runtime = Some(runtime);
        Ok(handle)
    }

    fn live(&self) -> Option<(Arc<BrowserSession>, Arc<BrowserPage>)> {
        self.lock()
            .live
            .as_ref()
            .map(|live| (live.session.clone(), live.page.clone()))
    }

    /// Run `work` on the browser runtime and wait for it here. Cancel aborts the work and
    /// returns `"cancelled"`; `limit` aborts it and returns a timeout message.
    fn run<T, F>(
        &self,
        label: &str,
        limit: Duration,
        should_cancel: &dyn Fn() -> bool,
        work: F,
    ) -> Result<T, String>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        let handle = self.handle()?;
        let (tx, rx) = channel();
        let task = handle.spawn(async move {
            let _ = tx.send(work.await);
        });
        let started = Instant::now();
        loop {
            match rx.recv_timeout(POLL) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => {
                    if should_cancel() {
                        task.abort();
                        return Err("cancelled".to_string());
                    }
                    if started.elapsed() >= limit {
                        task.abort();
                        return Err(format!("{label} timed out after {}s", limit.as_secs()));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("{label} stopped before it answered"));
                }
            }
        }
    }

    /// Start Chrome and the page on first use.
    fn ensure_live(
        &self,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<(Arc<BrowserSession>, Arc<BrowserPage>), String> {
        if let Some(live) = self.live() {
            return Ok(live);
        }
        let config = self.config.clone();
        let setup = self.page_setup();
        let stealth = self.stealth;
        let (session, page) = self.run(
            "browser launch",
            LAUNCH_TIMEOUT,
            should_cancel,
            async move {
                let session = launch_session(&config, stealth).await?;
                let page = match session.new_page("about:blank").await {
                    Ok(page) => page,
                    Err(e) => {
                        session.shutdown().await;
                        return Err(e.to_string());
                    }
                };
                if let Err(e) = prepare_page(&page, &setup).await {
                    session.shutdown().await;
                    return Err(e);
                }
                Ok((Arc::new(session), page))
            },
        )?;
        self.lock().live = Some(Live {
            session: session.clone(),
            page: page.clone(),
        });
        Ok((session, page))
    }

    fn page_setup(&self) -> PageSetup {
        let (default_ua, default_headers) = if self.stealth {
            (Some(article_user_agent().to_string()), article_headers())
        } else {
            (None, Vec::new())
        };
        PageSetup {
            user_agent: self.config.user_agent.clone().or(default_ua),
            headers: if self.config.extra_headers.is_empty() {
                default_headers
            } else {
                self.config.extra_headers.clone()
            },
            block_resources: self.config.block_resources,
        }
    }
}

impl Drop for ManagedBrowser {
    fn drop(&mut self) {
        let _ = HeadlessBrowser::close(&*self);
    }
}

impl HeadlessBrowser for ManagedBrowser {
    fn open(&self, url: &str, should_cancel: &dyn Fn() -> bool) -> Result<(), String> {
        let (_, page) = self.ensure_live(should_cancel)?;
        let url = url.to_string();
        self.run("browser open", COMMAND_TIMEOUT, should_cancel, async move {
            page.goto(&url).await.map_err(|e| e.to_string())
        })
    }

    fn wait_for_selector(
        &self,
        selector: &str,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let (_, page) = self.live_page()?;
        let selector = selector.to_string();
        self.run(
            "browser wait",
            COMMAND_TIMEOUT + WAIT_SLACK,
            should_cancel,
            async move { poll_selector(&page, &selector, COMMAND_TIMEOUT).await },
        )
    }

    fn click(&self, selector: &str, should_cancel: &dyn Fn() -> bool) -> Result<(), String> {
        let (_, page) = self.live_page()?;
        let selector = selector.to_string();
        self.run(
            "browser click",
            COMMAND_TIMEOUT,
            should_cancel,
            async move { click_first_match(&page, &selector).await },
        )
    }

    fn screenshot(&self, path: &Path, should_cancel: &dyn Fn() -> bool) -> Result<(), String> {
        let (_, page) = self.live_page()?;
        let path: PathBuf = path.to_path_buf();
        self.run(
            "browser screenshot",
            COMMAND_TIMEOUT,
            should_cancel,
            async move { page.screenshot_to(&path).await.map_err(|e| e.to_string()) },
        )
    }

    fn eval(&self, js: &str, should_cancel: &dyn Fn() -> bool) -> Result<String, String> {
        let (_, page) = self.live_page()?;
        let js = js.to_string();
        self.run("browser eval", COMMAND_TIMEOUT, should_cancel, async move {
            page.eval(&js)
                .await
                .map(eval_text)
                .map_err(|e| e.to_string())
        })
    }

    fn close(&self) -> Result<(), String> {
        let (runtime, live) = {
            let mut state = self.lock();
            (state.runtime.take(), state.live.take())
        };
        if let (Some(runtime), Some(live)) = (runtime.as_ref(), live) {
            let (tx, rx) = channel();
            runtime.handle().spawn(async move {
                live.session.shutdown().await;
                let _ = tx.send(());
            });
            let _ = rx.recv_timeout(SHUTDOWN_WAIT);
        }
        if let Some(runtime) = runtime {
            runtime.shutdown_background();
        }
        Ok(())
    }
}

impl ManagedBrowser {
    fn live_page(&self) -> Result<(Arc<BrowserSession>, Arc<BrowserPage>), String> {
        self.live().ok_or_else(|| "browser is not open".to_string())
    }
}

/// Launch options for a session: headless or headed, the profile, the network policy, and the
/// automation-flag switch for stealth.
async fn launch_session(config: &BrowserConfig, stealth: bool) -> Result<BrowserSession, String> {
    let options = launch_options(config, stealth);
    match (
        BrowserSession::launch(options.clone()).await,
        &config.profile_dir,
    ) {
        // A profile folder whose name is not a valid RightKit profile name is used as a
        // caller-owned directory instead.
        (Err(BrowserError::Profile(_)), Some(dir))
            if matches!(options.profile, ProfileSpec::Named { .. }) =>
        {
            BrowserSession::launch(options.profile_dir(dir))
                .await
                .map_err(|e| e.to_string())
        }
        (result, _) => result.map_err(|e| e.to_string()),
    }
}

fn launch_options(config: &BrowserConfig, stealth: bool) -> LaunchOptions {
    let mut options = LaunchOptions::default()
        .headless(config.head_mode == HeadMode::Headless)
        .request_timeout(COMMAND_TIMEOUT)
        .network(browser_network_policy(config.host_pin.clone()));
    if stealth {
        options
            .extra_args
            .push("--disable-blink-features=AutomationControlled".to_string());
    }
    if let Some(dir) = config.profile_dir.as_deref() {
        options = match (dir.parent(), dir.file_name().and_then(|n| n.to_str())) {
            (Some(root), Some(name)) if !root.as_os_str().is_empty() => {
                options.named_profile(root, name)
            }
            _ => options.profile_dir(dir),
        };
    }
    options
}

/// User agent and request rules go on before the first navigation.
async fn prepare_page(page: &BrowserPage, setup: &PageSetup) -> Result<(), String> {
    if let Some(user_agent) = setup.user_agent.as_deref() {
        page.set_user_agent(user_agent, None)
            .await
            .map_err(|e| format!("set user agent: {e}"))?;
    }
    if !setup.headers.is_empty() {
        page.set_extra_headers(&setup.headers)
            .await
            .map_err(|e| format!("set headers: {e}"))?;
    }
    if setup.block_resources {
        page.set_request_interceptor(Some(resource_blocker()))
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn resource_blocker() -> RequestInterceptor {
    Arc::new(|request: InterceptedRequest| -> DecisionFuture {
        let blocked = request.stage == InterceptStage::Request
            && BLOCKED_RESOURCE_TYPES.contains(&request.resource_type.as_str());
        Box::pin(std::future::ready(if blocked {
            InterceptDecision::Fail(InterceptFailure::BlockedByClient)
        } else {
            InterceptDecision::Continue
        }))
    })
}

/// Poll `selector` until it matches or `timeout` passes. Evaluation errors (the page is
/// navigating) count as "not yet".
async fn poll_selector(
    page: &BrowserPage,
    selector: &str,
    timeout: Duration,
) -> Result<(), String> {
    let selector_json = serde_json::to_string(selector).map_err(|e| e.to_string())?;
    let js = format!("Boolean(document.querySelector({selector_json}))");
    let started = Instant::now();
    let mut poll = tokio::time::interval(SELECTOR_POLL);
    loop {
        poll.tick().await;
        if let Ok(Value::Bool(true)) = page.eval(&js).await {
            return Ok(());
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "selector not found within {}s: {selector}",
                timeout.as_secs()
            ));
        }
    }
}

/// Click the first element matching `selector`. rightkit-browser clicks only a unique match,
/// so the first match is marked and clicked by that mark.
async fn click_first_match(page: &BrowserPage, selector: &str) -> Result<(), String> {
    let selector_json = serde_json::to_string(selector).map_err(|e| e.to_string())?;
    let mark = format!(
        "(()=>{{const e=document.querySelector({selector_json});if(!e)return false;\
         document.querySelectorAll('[{CLICK_MARK}]').forEach(n=>n.removeAttribute('{CLICK_MARK}'));\
         e.setAttribute('{CLICK_MARK}','1');return true}})()"
    );
    if page.eval(&mark).await.map_err(|e| e.to_string())? != Value::Bool(true) {
        return Err(format!("no element matches selector: {selector}"));
    }
    let clicked = page
        .click(&Target::css(format!("[{CLICK_MARK}=\"1\"]")))
        .await
        .map_err(|e| e.to_string());
    let clear = format!(
        "document.querySelectorAll('[{CLICK_MARK}]').forEach(n=>n.removeAttribute('{CLICK_MARK}'))"
    );
    let _ = page.eval(&clear).await;
    clicked
}

/// A scalar result as text, anything else as its JSON.
fn eval_text(value: Value) -> String {
    match value {
        Value::String(text) => text,
        other => other.to_string(),
    }
}

fn article_user_agent() -> &'static str {
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36"
}

fn article_headers() -> Vec<(String, String)> {
    [
        (
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8",
        ),
        ("Accept-Language", "en-US,en;q=0.9"),
        ("Referer", "https://www.google.com/"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value.to_string()))
    .collect()
}

#[cfg(test)]
mod tests;
