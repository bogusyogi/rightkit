//! The life of a takeover: a thread that asks for a request, lights the part of the screen it
//! names with [`crate::takeover_window`] until it is answered, moved or gone, and reports the
//! person's answer. A request once answered is not shown again. A question that fails keeps the
//! windows up; a service that stopped cancels the request.

use crate::takeover_layout::Px;
use crate::takeover_request::{self, TakeoverRequest, TargetSource};
use crate::takeover_window::{
    self, TakeoverCopy, TakeoverEnd, TakeoverLook, TakeoverParts, TakeoverPlace, TakeoverTick,
};
use rightkit_automation::screen_methods::{SCREEN_SPOT_CURRENT, SCREEN_SPOT_END};
use rightkit_automation::win::spot_target::{focused_control_rect, front_window_rect};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The words of the card. Templates take `{}` slots in order.
#[derive(Clone, Copy, Debug)]
pub struct TakeoverWords {
    /// The heading for a request that names no place: the label.
    pub your_turn: &'static str,
    /// The place, then the label.
    pub your_turn_in: &'static str,
    /// The seconds left.
    pub waiting_timed: &'static str,
    pub waiting: &'static str,
    pub show_part: &'static str,
    pub show_all: &'static str,
    pub stop: &'static str,
    pub done: &'static str,
}

/// The host's look, words and pace.
#[derive(Clone, Copy)]
pub struct TakeoverPlan {
    pub look: TakeoverLook<'static>,
    pub words: TakeoverWords,
    /// Pixels the lit rectangle is grown by.
    pub margin: i32,
    /// How often to look for a request, and how often while one is shown.
    pub idle_every: Duration,
    pub shown_every: Duration,
    /// A process id's executable path, to find the window a request names.
    pub image_path: fn(u32) -> Option<String>,
}

/// What the application supplies. Every call runs on the takeover's thread.
pub trait TakeoverHost: Send + 'static {
    /// The service that makes the requests runs.
    fn running(&self) -> bool;
    /// Asks the service; `None` when it did not answer.
    fn ask(&self, method: &'static str, params: Value) -> Option<Value>;
    /// Tells the service; the host logs a failure.
    fn tell(&self, method: &'static str, params: Value);
    fn translate(&self, text: &'static str) -> String;
    /// Fills a template's `{}` slots in order, translated.
    fn format(&self, template: &str, args: &[&str]) -> String;
    fn shown(
        &self,
        request: &TakeoverRequest,
        hole: Px,
        heading: &str,
        parts: &TakeoverParts<'_>,
        toggle: &str,
    );
    /// The windows came down.
    fn gone(&self);
    fn error(&self, op: &str, code: u32);
}

enum Ended {
    Answered,
    Moved,
    Gone,
}

static STARTED: AtomicBool = AtomicBool::new(false);

fn px(l: i32, t: i32, r: i32, b: i32) -> Px {
    Px { l, t, r, b }
}

fn current<H: TakeoverHost>(plan: &TakeoverPlan, host: &H) -> Option<Option<TakeoverRequest>> {
    let reply = host.ask(SCREEN_SPOT_CURRENT, json!({}))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(u64::MAX, |elapsed| elapsed.as_secs());
    Some(takeover_request::read(
        &reply,
        now,
        |app| {
            front_window_rect(app, plan.image_path).map(|(front, hwnd)| {
                (
                    px(front.left, front.top, front.right, front.bottom),
                    (front, hwnd),
                )
            })
        },
        |(front, hwnd), _| {
            focused_control_rect(hwnd, front).map(|r| px(r.left, r.top, r.right, r.bottom))
        },
        takeover_window::primary_screen,
    ))
}

/// The request shape that reports a takeover over, `done` or `cancelled`.
fn end_params(id: &str, outcome: &str) -> Value {
    json!({ "id": id, "outcome": outcome })
}

fn end<H: TakeoverHost>(host: &H, id: &str, outcome: &str) {
    host.tell(SCREEN_SPOT_END, end_params(id, outcome));
}

fn waiting_line<H: TakeoverHost>(
    plan: &TakeoverPlan,
    host: &H,
    seconds_left: Option<u64>,
) -> String {
    match seconds_left {
        Some(seconds) => host.format(plan.words.waiting_timed, &[&seconds.to_string()]),
        None => host.translate(plan.words.waiting),
    }
}

fn show<H: TakeoverHost>(
    plan: &TakeoverPlan,
    host: &H,
    spot: &TakeoverRequest,
    show_all: &mut bool,
) -> Ended {
    let all = takeover_window::virtual_desktop();
    let hole = spot.rect.grow(plan.margin).within(all);
    let showing_all = *show_all;
    let place = match (spot.app.is_empty(), spot.window.is_empty()) {
        (true, _) => String::new(),
        (false, true) => spot.app.clone(),
        (false, false) => format!("{}, {}", spot.app, spot.window),
    };
    let heading = if place.is_empty() {
        host.format(plan.words.your_turn, &[spot.label.as_str()])
    } else {
        host.format(
            plan.words.your_turn_in,
            &[place.as_str(), spot.label.as_str()],
        )
    };
    let toggle_name = host.translate(if showing_all {
        plan.words.show_part
    } else {
        plan.words.show_all
    });
    let waiting = waiting_line(plan, host, spot.seconds_left);
    let stop = host.translate(plan.words.stop);
    let done = host.translate(plan.words.done);
    let copy = TakeoverCopy {
        heading: &heading,
        waiting: &waiting,
        toggle: (spot.source != TargetSource::FullScreen).then_some(toggle_name.as_str()),
        stop: &stop,
        done: &done,
    };
    let ended = takeover_window::show(
        &plan.look,
        &copy,
        TakeoverPlace {
            all,
            hole,
            dim: !showing_all && spot.source != TargetSource::FullScreen,
            every: plan.shown_every,
        },
        |parts| host.shown(spot, hole, &heading, parts, &toggle_name),
        || {
            if !host.running() {
                end(host, &spot.id, "cancelled");
                return TakeoverTick::Gone;
            }
            match current(plan, host) {
                Some(Some(now)) if now.id == spot.id => {
                    if now.rect != spot.rect {
                        TakeoverTick::Moved
                    } else {
                        TakeoverTick::Keep(Some(waiting_line(plan, host, now.seconds_left)))
                    }
                }
                Some(_) => TakeoverTick::Gone,
                None => TakeoverTick::Keep(None),
            }
        },
        &|op, code| host.error(op, code),
    );
    host.gone();
    match ended {
        TakeoverEnd::Done => {
            end(host, &spot.id, "done");
            Ended::Answered
        }
        TakeoverEnd::Stopped => {
            end(host, &spot.id, "cancelled");
            Ended::Answered
        }
        TakeoverEnd::Toggled => {
            *show_all = !*show_all;
            Ended::Moved
        }
        TakeoverEnd::Moved => Ended::Moved,
        TakeoverEnd::Gone => Ended::Gone,
    }
}

fn run<H: TakeoverHost>(plan: TakeoverPlan, host: H) {
    if !takeover_window::register(&plan.look, &|op, code| host.error(op, code)) {
        return;
    }
    let mut answered: Option<String> = None;
    let mut show_all = false;
    loop {
        if host.running() {
            match current(&plan, &host) {
                Some(Some(spot)) if answered.as_deref() != Some(spot.id.as_str()) => {
                    match show(&plan, &host, &spot, &mut show_all) {
                        Ended::Answered => {
                            show_all = false;
                            answered = Some(spot.id);
                        }
                        Ended::Gone => show_all = false,
                        Ended::Moved => {}
                    }
                    continue;
                }
                Some(None) => {
                    answered = None;
                    show_all = false;
                }
                _ => {}
            }
        }
        rightkit_wait::named("the next look for a takeover").settle(plan.idle_every);
    }
}

/// Starts the takeover's thread, once per process.
pub fn start<H: TakeoverHost>(
    thread_name: &str,
    plan: TakeoverPlan,
    host: H,
) -> std::io::Result<()> {
    if STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || run(plan, host))?;
    Ok(())
}

#[cfg(test)]
mod request_tests {
    #[test]
    fn an_ended_takeover_names_the_request_and_outcome() {
        assert_eq!(
            super::end_params("7", "done"),
            serde_json::json!({"id": "7", "outcome": "done"})
        );
    }
}
