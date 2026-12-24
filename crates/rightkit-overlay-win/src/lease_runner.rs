//! The life of a lease banner: a thread that asks for a lease, shows the banner of
//! [`crate::lease_window`] while there is one and ends the lease when the person presses the
//! button or the host stops allowing it. A question that fails keeps the banner as it is.

use crate::lease_banner::{self, BannerCopy, LeaseStage};
use crate::lease_window::{self, LeaseEnd, LeaseLook, LeaseParts, LeaseTick, LeaseView};
use rightkit_automation::screen_methods::{SCREEN_LEASE_CURRENT, SCREEN_LEASE_END};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// What the application supplies. Every call runs on the banner's thread.
pub trait LeaseHost: Send + 'static {
    /// The person allows it and the service that holds the lease runs.
    fn allowed(&self) -> bool;
    /// Asks the service; `None` when it did not answer.
    fn ask(&self, method: &'static str, params: Value) -> Option<Value>;
    /// Tells the service; the host logs a failure.
    fn tell(&self, method: &'static str, params: Value);
    fn translate(&self, text: &'static str) -> String;
    /// Fills a template's `{}` slots in order, translated.
    fn format(&self, template: &str, args: &[&str]) -> String;
    /// The banner appeared or changed.
    fn shown(&self, view: &LeaseView, parts: &LeaseParts<'_>);
    /// The banner came down.
    fn gone(&self);
    fn error(&self, op: &str, code: u32);
}

static STARTED: AtomicBool = AtomicBool::new(false);

fn view<H: LeaseHost>(host: &H, copy: &BannerCopy<'static>, stage: &LeaseStage) -> LeaseView {
    LeaseView {
        line: lease_banner::banner_line(stage, copy, |template, args| host.format(template, args)),
        button: host.translate(lease_banner::button_label(stage, copy)),
        held: stage.is_held(),
    }
}

fn run<H: LeaseHost>(
    look: LeaseLook<'static>,
    copy: BannerCopy<'static>,
    every: Duration,
    host: H,
) {
    let report = |op: &str, code: u32| host.error(op, code);
    if !lease_window::register(&look, &report) {
        return;
    }
    let current = || {
        host.ask(SCREEN_LEASE_CURRENT, json!({}))
            .map(|reply| LeaseStage::from_reply(&reply))
    };
    loop {
        let asked = if host.allowed() {
            current().flatten()
        } else {
            None
        };
        if let Some(first) = asked {
            let mut shown = first.clone();
            let ended = lease_window::show(
                &look,
                &view(&host, &copy, &first),
                every,
                |view, parts| host.shown(view, parts),
                || {
                    if !host.allowed() {
                        host.tell(SCREEN_LEASE_END, json!({}));
                        return LeaseTick::Over;
                    }
                    match current() {
                        Some(Some(now)) if now != shown => {
                            shown = now;
                            LeaseTick::Keep(Some(view(&host, &copy, &shown)))
                        }
                        Some(Some(_)) | None => LeaseTick::Keep(None),
                        Some(None) => LeaseTick::Over,
                    }
                },
                &report,
            );
            host.gone();
            if ended == LeaseEnd::Pressed {
                host.tell(SCREEN_LEASE_END, json!({}));
            }
            continue;
        }
        rightkit_wait::named("the lease to start").settle(every);
    }
}

/// Starts the banner's thread, once per process. It asks every `every`.
pub fn start<H: LeaseHost>(
    thread_name: &str,
    look: LeaseLook<'static>,
    copy: BannerCopy<'static>,
    every: Duration,
    host: H,
) -> std::io::Result<()> {
    if STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || run(look, copy, every, host))?;
    Ok(())
}
