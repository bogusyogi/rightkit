use super::native;
use super::page::Page;
use rightkit_automation::keys::appkit as keys;
use serde_json::Value;
use std::time::Duration;
use tauri::Runtime;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mouse {
    Down,
    Up,
    Move,
    Drag,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum KeyEv {
    Key {
        down: bool,
        code: u16,
        chars: String,
        flags: u64,
    },
    #[cfg(windows)]
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEv {
    pub kind: Mouse,
    pub button: Button,
    pub x: f64,
    pub y: f64,
    pub clicks: i64,
    pub flags: u64,
}

const TYPE_CHUNK_EVENTS: usize = 128;
const MAX_PACE_MS: u64 = 5000;
/// The Return key's virtual key code.
const RETURN: u16 = 0x24;

pub fn pause(ms: u64) {
    if ms == 0 {
        return;
    }
    std::thread::sleep(Duration::from_millis(ms));
}

/// The events that type `c`; a line break is the Return key.
pub fn type_events(c: char) -> Vec<KeyEv> {
    if c == '\n' {
        return [true, false]
            .map(|down| KeyEv::Key {
                down,
                code: RETURN,
                chars: "\r".into(),
                flags: 0,
            })
            .into();
    }
    let s = c.to_string();
    #[cfg(windows)]
    if !c.is_ascii() {
        return vec![KeyEv::Text(s)];
    }
    let code = keys::chord(&s.to_lowercase())
        .map(|(k, _)| k)
        .unwrap_or(0xFF);
    let flags = if c.is_uppercase() {
        keys::FLAG_SHIFT
    } else {
        0
    };
    vec![
        KeyEv::Key {
            down: true,
            code,
            chars: s.clone(),
            flags,
        },
        KeyEv::Key {
            down: false,
            code,
            chars: s,
            flags,
        },
    ]
}

#[cfg(not(target_os = "macos"))]
fn mouse_seq<R: Runtime>(win: &Page<R>, evs: &[MouseEv], pace: u64) -> Result<(), String> {
    if pace == 0 {
        return native::mouse_batch(win, evs);
    }
    for (i, e) in evs.iter().enumerate() {
        if i > 0 {
            pause(pace);
        }
        native::mouse(win, e.kind, e.button, e.x, e.y, e.clicks, e.flags)?;
    }
    Ok(())
}

fn key_seq<R: Runtime>(win: &Page<R>, evs: &[KeyEv], pace: u64) -> Result<(), String> {
    if pace == 0 {
        return native::keys(win, evs);
    }
    for (i, e) in evs.iter().enumerate() {
        if i > 0 {
            pause(pace);
        }
        native::keys(win, std::slice::from_ref(e))?;
    }
    Ok(())
}

/// The DOM event the last of `evs` produces, and how many of them the page must count.
#[cfg(any(target_os = "macos", test))]
fn settle_target(evs: &[MouseEv]) -> Option<(&'static str, usize)> {
    let last = evs.last()?;
    let event = match last.kind {
        Mouse::Down => "mousedown",
        Mouse::Up => "mouseup",
        Mouse::Move | Mouse::Drag => "mousemove",
    };
    let expected = evs
        .iter()
        .filter(|e| {
            e.kind == last.kind
                || (event == "mousemove" && matches!(e.kind, Mouse::Move | Mouse::Drag))
        })
        .count();
    Some((event, expected))
}

/// A pointer move to where the pointer already is may produce no DOM event: do not wait long for it.
#[cfg(any(target_os = "macos", test))]
fn settle_bound(event: &str, expected: usize) -> Duration {
    let base = if event == "mousemove" { 300 } else { 2_000 };
    Duration::from_millis(base + 20 * expected as u64)
}

/// macOS: the time a pointer order has from its start to its last read of the page. The Go client
/// gives up after 20 s, so nothing may be sent once this has passed.
pub(crate) const ORDER_BUDGET: Duration = Duration::from_secs(10);

/// The time since the order started.
pub(crate) type Elapsed<'a> = &'a (dyn Fn() -> Duration + Send + Sync);

fn time_left(elapsed: Elapsed) -> Duration {
    ORDER_BUDGET.saturating_sub(elapsed())
}

/// Locate the target, then send, on the one clock of the order: what `locate` spends of the time it
/// is given is gone for `send`.
pub(crate) fn locate_then_send<P, T, E>(
    elapsed: Elapsed,
    locate: impl FnOnce(Duration) -> Result<P, E>,
    send: impl FnOnce(P, Elapsed) -> Result<T, E>,
) -> Result<T, E> {
    let located = locate(time_left(elapsed))?;
    send(located, elapsed)
}

/// How long a release of an already pressed button may wait for the main thread.
#[cfg(any(target_os = "macos", test))]
const RELEASE_WAIT: Duration = Duration::from_secs(2);

/// Sent to the main thread, which took it and did not answer.
#[cfg(any(target_os = "macos", test))]
const UNANSWERED: &str = "input may have been dispatched, do not retry: webview call timed out";

/// The error of an order of which something has already been sent.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn partly(error: String) -> String {
    let why = error
        .strip_prefix(NOT_DISPATCHED)
        .map_or(error.as_str(), |rest| rest.trim_start_matches(": "));
    format!("input was partly dispatched, do not retry: {why}")
}

/// How long to wait for a dispatch that the main thread has already started.
#[cfg(any(target_os = "macos", test))]
const STARTED_GRACE: Duration = Duration::from_secs(5);

#[cfg(any(target_os = "macos", test))]
const NOT_DISPATCHED: &str = "click or pointer input was not dispatched";

#[cfg(any(target_os = "macos", test))]
fn too_late() -> String {
    format!("{NOT_DISPATCHED}: the order's deadline passed first")
}

/// Read the viewport, then send, each given only the time `left`. Nothing is sent once it is gone.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn dispatch_before<V, T>(
    left: &impl Fn() -> Duration,
    viewport: impl FnOnce(Duration) -> V,
    send: impl FnOnce(V, Duration) -> Result<T, String>,
) -> Result<T, String> {
    let wait = left();
    if wait.is_zero() {
        return Err(too_late());
    }
    let measured = viewport(wait);
    let wait = left();
    if wait.is_zero() {
        return Err(too_late());
    }
    send(measured, wait)
}

/// Work handed to another thread.
#[cfg(any(target_os = "macos", test))]
pub(crate) type Job<A> = Box<dyn FnOnce(A) + Send>;

/// `post` `f` to the thread that runs it and wait. A job that has not started within `wait` is
/// cancelled and never runs `f`, so a late main thread cannot send after the order has failed.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn run_before<A: 'static, T: Send + 'static>(
    wait: Duration,
    post: impl FnOnce(Job<A>) -> Result<(), String>,
    f: impl FnOnce(A) -> T + Send + 'static,
) -> Result<T, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let claimed = std::sync::Arc::new(AtomicBool::new(false));
    let theirs = claimed.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    post(Box::new(move |arg| {
        if !theirs.swap(true, Ordering::SeqCst) {
            let _ = tx.send(f(arg));
        }
    }))?;
    match rx.recv_timeout(wait) {
        Ok(done) => Ok(done),
        Err(_) if !claimed.swap(true, Ordering::SeqCst) => Err(too_late()),
        Err(_) => rx
            .recv_timeout(STARTED_GRACE)
            .map_err(|_| UNANSWERED.to_string()),
    }
}

/// Ask `seen` until the page has counted `expected` events (true) or `bound`, cut to the time
/// `left`, has passed (false). `seen` is told how much of that is left, so one read of a stalled
/// page cannot outlast it. A count that cannot be read (the page navigated away) is not the
/// expected count.
#[cfg(any(target_os = "macos", test))]
fn await_count(
    left: &impl Fn() -> Duration,
    mut seen: impl FnMut(Duration) -> Option<usize>,
    expected: usize,
    bound: Duration,
) -> bool {
    let floor = left().saturating_sub(bound);
    loop {
        let wait = left().saturating_sub(floor);
        if wait.is_zero() {
            return false;
        }
        if seen(wait).is_some_and(|n| n >= expected) {
            return true;
        }
        pause(5);
    }
}

/// Listen in the page, read the viewport, send, wait until the page has counted the events, stop
/// listening; all within the time `left`. Nothing is sent when the listener cannot be installed or
/// the time is gone. The reply's `effect` says whether the page counted what was sent. The page is
/// reached only through the arguments: `install` listens for the named DOM event, `count` reads how
/// many it has seen, `remove` stops listening.
#[cfg(any(target_os = "macos", test))]
fn send_and_settle<V>(
    evs: &[MouseEv],
    left: &impl Fn() -> Duration,
    install: impl FnOnce(&'static str, Duration) -> Result<(), String>,
    viewport: impl FnOnce(Duration) -> V,
    send: impl FnOnce(V, Duration) -> Result<(), String>,
    count: impl FnMut(Duration) -> Option<usize>,
    remove: impl FnOnce(Duration),
) -> Result<Value, String> {
    let Some((event, expected)) = settle_target(evs) else {
        return Ok(serde_json::json!({"ok": true}));
    };
    let wait = left();
    if wait.is_zero() {
        return Err(too_late());
    }
    install(event, wait).map_err(|e| {
        if left().is_zero() {
            too_late()
        } else {
            format!("{NOT_DISPATCHED}: {e}")
        }
    })?;
    let sent = dispatch_before(left, viewport, send);
    let confirmed =
        sent.is_ok() && await_count(left, count, expected, settle_bound(event, expected));
    remove(left().min(Duration::from_secs(1)));
    sent?;
    let effect = if confirmed {
        "confirmed"
    } else {
        "unconfirmed"
    };
    Ok(serde_json::json!({"ok": true, "effect": effect}))
}

/// macOS with `paceMs`: one event at a time, under the same deadline, moved back by the pauses the
/// caller asked for. A drag or release of a button this order already pressed goes through
/// `finish` whatever the time, with the viewport already read and `RELEASE_WAIT`. When a drag
/// fails, or a press may have been sent, the release is tried once. After anything was sent the
/// error says so.
#[cfg(any(target_os = "macos", test))]
fn send_paced<V: Copy>(
    evs: &[MouseEv],
    pace: u64,
    elapsed: &impl Fn() -> Duration,
    mut rest: impl FnMut(u64),
    mut viewport: impl FnMut(Duration) -> V,
    mut send: impl FnMut(&MouseEv, V, Duration) -> Result<(), String>,
    mut finish: impl FnMut(&MouseEv, V, Duration) -> Result<(), String>,
) -> Result<(), String> {
    let mut held = false;
    let mut sent = false;
    let mut measured = None;
    let mut paused = Duration::ZERO;
    for (i, e) in evs.iter().enumerate() {
        if i > 0 {
            rest(pace);
            paused += Duration::from_millis(pace);
        }
        let done = match measured {
            Some(v) if held && matches!(e.kind, Mouse::Drag | Mouse::Up) => {
                finish(e, v, RELEASE_WAIT)
            }
            _ => {
                let left = || (ORDER_BUDGET + paused).saturating_sub(elapsed());
                dispatch_before(&left, &mut viewport, |v, wait| {
                    measured = Some(v);
                    send(e, v, wait)
                })
            }
        };
        if let Err(error) = done {
            let pressed =
                (held && e.kind == Mouse::Drag) || (e.kind == Mouse::Down && error == UNANSWERED);
            let release = evs[i + 1..]
                .iter()
                .find(|up| pressed && up.kind == Mouse::Up && up.button == e.button);
            if let (Some(up), Some(v)) = (release, measured) {
                // The first error is the order's; this one adds nothing to it.
                let _ = finish(up, v, RELEASE_WAIT);
            }
            return Err(if sent { partly(error) } else { error });
        }
        sent = true;
        held = match e.kind {
            Mouse::Down => true,
            Mouse::Up => false,
            Mouse::Move | Mouse::Drag => held,
        };
    }
    Ok(())
}

/// Pointer events, returning the order's reply. WKWebView queues them and handles each in a
/// web-process round trip, so a read right after dispatch would see the old page. On macOS without
/// `pace` this counts, in the page, the DOM event the last native event produces; the queue is
/// FIFO, so that proves the earlier ones were handled, and `effect` is `confirmed`. A count that
/// does not arrive in time gives `unconfirmed`: the input was sent. Elsewhere, and with `pace`, the
/// events are only dispatched and the reply has no `effect`.
pub fn mouse_settled<R: Runtime>(
    win: &Page<R>,
    evs: &[MouseEv],
    pace: u64,
    elapsed: Elapsed,
) -> Result<Value, String> {
    if evs.is_empty() {
        return Ok(serde_json::json!({"ok": true}));
    }
    #[cfg(target_os = "macos")]
    {
        let viewport = |wait| native::read_viewport(win, wait).ok();
        if pace > 0 {
            let one = |e: &MouseEv, measured, wait| {
                native::dispatch_batch(win, measured, std::slice::from_ref(e), wait)
            };
            send_paced(evs, pace, &elapsed, pause, viewport, one, one)?;
            return Ok(serde_json::json!({"ok": true}));
        }
        send_and_settle(
            evs,
            &|| time_left(elapsed),
            |event, wait| {
                native::eval_with_timeout(
                    win,
                    &format!("(function(){{window.__rkEvN=0;if(window.__rkEvH)removeEventListener(window.__rkEvT,window.__rkEvH,true);window.__rkEvT='{event}';window.__rkEvH=function(){{window.__rkEvN++}};addEventListener('{event}',window.__rkEvH,true);return '1'}})()"),
                    wait,
                )
                .map(drop)
            },
            viewport,
            |measured, wait| native::dispatch_batch(win, measured, evs, wait),
            |wait| {
                native::eval_with_timeout(win, "String(window.__rkEvN)", wait)
                    .ok()?
                    .parse()
                    .ok()
            },
            |wait| {
                // With no time left the script is still queued; the next order replaces a listener.
                let _ = native::eval_with_timeout(
                    win,
                    "(function(){if(window.__rkEvH){removeEventListener(window.__rkEvT,window.__rkEvH,true);window.__rkEvH=null}return '1'})()",
                    wait,
                );
            },
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = elapsed;
        mouse_seq(win, evs, pace)?;
        Ok(serde_json::json!({"ok": true}))
    }
}

pub fn keys_settled<R: Runtime>(win: &Page<R>, evs: &[KeyEv], pace: u64) -> Result<(), String> {
    if pace > 0 {
        return key_seq(win, evs, pace);
    }
    // All chunks share the order's time.
    #[cfg(target_os = "macos")]
    {
        let deadline = std::time::Instant::now() + ORDER_BUDGET;
        for (i, chunk) in evs.chunks(TYPE_CHUNK_EVENTS).enumerate() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            native::keys_within(win, chunk, left).map_err(|error| match i {
                0 => error,
                _ => partly(error),
            })?;
        }
    }
    #[cfg(not(target_os = "macos"))]
    for chunk in evs.chunks(TYPE_CHUNK_EVENTS) {
        key_seq(win, chunk, 0)?;
    }
    Ok(())
}

pub fn pace_ms(params: &Value) -> Result<u64, String> {
    match params.get("paceMs") {
        None | Some(Value::Null) => Ok(0),
        Some(v) => v
            .as_u64()
            .filter(|n| *n <= MAX_PACE_MS)
            .ok_or_else(|| format!("'paceMs' must be an integer in 0..={MAX_PACE_MS}")),
    }
}

pub fn pointer_button(params: &Value) -> Result<Button, String> {
    match params.get("button").and_then(Value::as_str) {
        None if params.get("button").is_none() => Ok(Button::Left),
        Some("left") => Ok(Button::Left),
        Some("right") => Ok(Button::Right),
        _ => Err("button must be 'left' or 'right'".into()),
    }
}

pub fn pointer_flags(params: &Value) -> Result<u64, String> {
    let Some(value) = params.get("modifiers") else {
        return Ok(0);
    };
    let modifiers = value.as_array().ok_or("modifiers must be an array")?;
    let mut flags = 0;
    for modifier in modifiers {
        let modifier = modifier.as_str().ok_or("modifier must be a string")?;
        flags |= match modifier.to_ascii_lowercase().as_str() {
            "shift" => keys::FLAG_SHIFT,
            "cmd" | "command" | "meta" => keys::FLAG_CMD,
            "alt" | "option" => keys::FLAG_ALT,
            "ctrl" | "control" => keys::FLAG_CTRL,
            _ => return Err(format!("unknown modifier '{modifier}'")),
        };
    }
    Ok(flags)
}

pub fn pointer_phase(params: &Value) -> Result<Mouse, String> {
    match params.get("phase").and_then(Value::as_str) {
        Some("down") => Ok(Mouse::Down),
        Some("drag") => Ok(Mouse::Drag),
        Some("up") => Ok(Mouse::Up),
        Some("move") => Ok(Mouse::Move),
        _ => Err("phase must be 'down', 'drag', 'up' or 'move'".into()),
    }
}

pub fn key_char(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "return" | "enter" => "\r".into(),
        "tab" => "\t".into(),
        "space" => " ".into(),
        "escape" | "esc" => "\u{1b}".into(),
        "delete" | "backspace" => "\u{7f}".into(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn key_char_names() {
        assert_eq!(key_char("Enter"), "\r");
        assert_eq!(key_char("return"), "\r");
        assert_eq!(key_char("TAB"), "\t");
        assert_eq!(key_char("space"), " ");
        assert_eq!(key_char("esc"), "\u{1b}");
        assert_eq!(key_char("Backspace"), "\u{7f}");
        assert_eq!(key_char("F13"), "");
    }

    #[test]
    fn type_events_are_a_key_down_up_pair() {
        let evs = type_events('a');
        assert_eq!(evs.len(), 2);
        assert!(matches!(&evs[0], KeyEv::Key { down: true, chars, .. } if chars == "a"));
        assert!(matches!(&evs[1], KeyEv::Key { down: false, .. }));
    }

    #[test]
    fn a_line_break_in_typed_text_is_the_return_key() {
        let evs = type_events('\n');
        assert_eq!(evs.len(), 2);
        assert!(evs
            .iter()
            .all(|e| matches!(e, KeyEv::Key { code: 0x24, chars, flags: 0, .. } if chars == "\r")));
    }

    #[test]
    fn pace_defaults_to_zero_and_is_bounded() {
        assert_eq!(pace_ms(&json!({})).unwrap(), 0);
        assert_eq!(pace_ms(&json!({"paceMs": null})).unwrap(), 0);
        assert_eq!(pace_ms(&json!({"paceMs": 40})).unwrap(), 40);
        for bad in [json!(-1), json!(5001), json!("8"), json!(1.5)] {
            assert!(pace_ms(&json!({"paceMs": bad})).is_err(), "{bad}");
        }
    }

    fn pointer(kind: Mouse) -> MouseEv {
        MouseEv {
            kind,
            button: Button::Left,
            x: 1.0,
            y: 1.0,
            clicks: 1,
            flags: 0,
        }
    }

    #[test]
    fn settle_waits_for_the_last_events_dom_event() {
        use Mouse::{Down, Drag, Move, Up};
        let target = |kinds: &[Mouse]| {
            let evs: Vec<MouseEv> = kinds.iter().map(|k| pointer(*k)).collect();
            settle_target(&evs)
        };
        assert_eq!(target(&[]), None);
        assert_eq!(target(&[Move, Down, Up, Down, Up]), Some(("mouseup", 2)));
        assert_eq!(target(&[Down]), Some(("mousedown", 1)));
        assert_eq!(target(&[Move, Down, Drag, Drag]), Some(("mousemove", 3)));
        assert_eq!(settle_bound("mousemove", 1), Duration::from_millis(320));
        assert_eq!(settle_bound("mouseup", 2), Duration::from_millis(2_040));
    }

    /// How long each step of the stand-in page takes, on a stand-in clock.
    #[derive(Clone, Copy)]
    struct Takes {
        install: Duration,
        viewport: Duration,
        read: Duration,
    }

    const QUICK: Takes = Takes {
        install: Duration::ZERO,
        viewport: Duration::ZERO,
        read: Duration::from_millis(500),
    };

    /// Run `send_and_settle` for a click against a stand-in page. Returns its result and, in order,
    /// what was asked of the page.
    fn settle_click(
        takes: Takes,
        install: Result<(), String>,
        send: Result<(), String>,
        mut counts: impl Iterator<Item = Option<usize>>,
    ) -> (Result<Value, String>, Vec<String>) {
        let calls = std::cell::RefCell::new(Vec::new());
        let note = |call: String| calls.borrow_mut().push(call);
        let now = std::cell::Cell::new(Duration::ZERO);
        let spend = |d: Duration| now.set(now.get() + d);
        let click = [Mouse::Down, Mouse::Up, Mouse::Down, Mouse::Up].map(pointer);
        let result = send_and_settle(
            &click,
            &|| ORDER_BUDGET.saturating_sub(now.get()),
            |event, _| {
                note(format!("install {event}"));
                spend(takes.install);
                install
            },
            |_| spend(takes.viewport),
            |(), _| {
                note("send".into());
                send
            },
            |wait| {
                assert!(wait <= ORDER_BUDGET.saturating_sub(now.get()));
                spend(takes.read);
                let n = counts.next().flatten();
                note(format!("read {n:?}"));
                n
            },
            |_| note("remove".into()),
        );
        (result, calls.into_inner())
    }

    #[test]
    fn a_counted_click_is_confirmed() {
        let counts = [Some(0), None, Some(1), Some(2), Some(3)];
        let (result, calls) = settle_click(QUICK, Ok(()), Ok(()), counts.into_iter());
        assert_eq!(result, Ok(json!({"ok": true, "effect": "confirmed"})));
        assert_eq!(
            calls,
            [
                "install mouseup",
                "send",
                "read Some(0)",
                "read None",
                "read Some(1)",
                "read Some(2)",
                "remove",
            ]
        );
    }

    #[test]
    fn a_click_the_page_never_counts_is_sent_but_unconfirmed() {
        let (result, calls) = settle_click(QUICK, Ok(()), Ok(()), std::iter::empty());
        assert_eq!(result, Ok(json!({"ok": true, "effect": "unconfirmed"})));
        // The bound for two mouseups is 2040 ms: five reads of 500 ms, then no more.
        assert_eq!(calls.iter().filter(|c| c.starts_with("read")).count(), 5);
        assert_eq!(calls.last().unwrap(), "remove");
    }

    #[test]
    fn nothing_is_sent_when_the_deadline_passes_during_installation() {
        let slow = Takes {
            install: ORDER_BUDGET,
            ..QUICK
        };
        for install in [Ok(()), Err("eval timed out".to_string())] {
            let (result, calls) = settle_click(slow, install, Ok(()), std::iter::empty());
            assert_eq!(result, Err(too_late()));
            assert!(!calls.contains(&"send".to_string()), "{calls:?}");
        }
    }

    #[test]
    fn nothing_is_sent_when_the_deadline_passes_during_the_viewport_read() {
        let slow = Takes {
            viewport: ORDER_BUDGET,
            ..QUICK
        };
        let (result, calls) = settle_click(slow, Ok(()), Ok(()), std::iter::empty());
        assert_eq!(result, Err(too_late()));
        assert_eq!(calls, ["install mouseup", "remove"]);
    }

    #[test]
    fn a_failed_send_is_not_waited_for_and_the_listener_is_removed() {
        let (result, calls) =
            settle_click(QUICK, Ok(()), Err("no view".into()), std::iter::empty());
        assert_eq!(result, Err("no view".into()));
        assert_eq!(calls, ["install mouseup", "send", "remove"]);
    }

    #[test]
    fn nothing_is_sent_when_the_listener_cannot_be_installed() {
        let (result, calls) =
            settle_click(QUICK, Err("no page".into()), Ok(()), std::iter::empty());
        assert_eq!(result, Err(format!("{NOT_DISPATCHED}: no page")));
        assert_eq!(calls, ["install mouseup"]);
    }

    #[test]
    fn a_job_the_main_thread_starts_late_does_nothing() {
        let mut held = None::<Job<()>>;
        let (tx, rx) = std::sync::mpsc::channel();
        let result = run_before(
            Duration::ZERO,
            |job| {
                held = Some(job);
                Ok(())
            },
            move |()| tx.send(()).is_ok(),
        );
        assert_eq!(result, Err(too_late()));
        held.unwrap()(());
        assert!(rx.try_recv().is_err(), "sent after the order failed");
    }

    #[test]
    fn a_paced_click_is_not_started_late_but_a_pressed_button_is_released() {
        let paced = |stall_at: Mouse| {
            let now = std::cell::Cell::new(Duration::ZERO);
            let sent = std::cell::RefCell::new(Vec::new());
            let result = send_paced(
                &[Mouse::Move, Mouse::Down, Mouse::Up].map(pointer),
                1,
                &|| now.get(),
                |_| {},
                |_| (),
                |e, (), _| {
                    sent.borrow_mut().push(e.kind);
                    if e.kind == stall_at {
                        now.set(ORDER_BUDGET * 2);
                    }
                    Ok(())
                },
                |e, (), _| {
                    sent.borrow_mut().push(e.kind);
                    Ok(())
                },
            );
            (result, sent.into_inner())
        };
        assert_eq!(
            paced(Mouse::Move),
            (Err(partly(too_late())), vec![Mouse::Move])
        );
        assert_eq!(
            paced(Mouse::Down),
            (Ok(()), vec![Mouse::Move, Mouse::Down, Mouse::Up])
        );
    }

    #[test]
    fn a_slow_locator_leaves_nothing_to_send() {
        let now = std::sync::Mutex::new(Duration::ZERO);
        let elapsed = || *now.lock().unwrap();
        let result: Result<Value, String> = locate_then_send(
            &elapsed,
            |wait| {
                assert_eq!(wait, ORDER_BUDGET);
                *now.lock().unwrap() = wait;
                Ok(())
            },
            |(), elapsed: Elapsed| {
                send_and_settle(
                    &[pointer(Mouse::Down), pointer(Mouse::Up)],
                    &|| time_left(elapsed),
                    |_, _| panic!("listened"),
                    |_| (),
                    |(), _| panic!("sent"),
                    |_| None,
                    |_| {},
                )
            },
        );
        assert_eq!(result, Err(too_late()));
    }

    /// The viewport and the wait each release was given.
    type Releases = Vec<(u32, Duration)>;

    /// A paced drag in which the `failing`th event sent (counted from 0) returns `error`. Returns
    /// the result and every event tried, with the viewport and wait each release was given.
    fn failed_drag(failing: usize, error: &str) -> (Result<(), String>, Vec<Mouse>, Releases) {
        let tried = std::cell::RefCell::new(Vec::new());
        let releases = std::cell::RefCell::new(Vec::new());
        let mut reads = 0;
        let attempt = |kind| {
            tried.borrow_mut().push(kind);
            if tried.borrow().len() == failing + 1 {
                Err(error.to_string())
            } else {
                Ok(())
            }
        };
        let result = send_paced(
            &[
                Mouse::Move,
                Mouse::Down,
                Mouse::Drag,
                Mouse::Drag,
                Mouse::Up,
            ]
            .map(pointer),
            1,
            &|| Duration::ZERO,
            |_| {},
            |_| {
                reads += 1;
                reads
            },
            |e, _, _| attempt(e.kind),
            |e, viewport, wait| {
                releases.borrow_mut().push((viewport, wait));
                attempt(e.kind)
            },
        );
        (result, tried.into_inner(), releases.into_inner())
    }

    #[test]
    fn a_failed_drag_or_unanswered_press_tries_the_release_once() {
        use Mouse::{Down, Drag, Move, Up};
        let (result, tried, releases) = failed_drag(2, "no view");
        assert_eq!(result, Err(partly("no view".into())));
        assert_eq!(tried, [Move, Down, Drag, Up]);
        // The viewport read for the press, not a new one.
        assert_eq!(releases, [(2, RELEASE_WAIT), (2, RELEASE_WAIT)]);

        let (result, tried, _) = failed_drag(1, UNANSWERED);
        assert_eq!(result, Err(partly(UNANSWERED.into())));
        assert_eq!(tried, [Move, Down, Up]);
    }

    #[test]
    fn a_press_known_not_sent_is_not_released() {
        let (result, tried, _) = failed_drag(1, &too_late());
        assert_eq!(result, Err(partly(too_late())));
        assert_eq!(tried, [Mouse::Move, Mouse::Down]);
    }

    #[test]
    fn pointer_fields_validate_before_dispatch() {
        for (phase, expected) in [
            ("down", Mouse::Down),
            ("drag", Mouse::Drag),
            ("up", Mouse::Up),
            ("move", Mouse::Move),
        ] {
            assert_eq!(pointer_phase(&json!({"phase": phase})).unwrap(), expected);
        }
        assert!(pointer_phase(&json!({"phase": "click"})).is_err());
        assert_eq!(pointer_button(&json!({})).unwrap(), Button::Left);
        assert_eq!(
            pointer_button(&json!({"button": "right"})).unwrap(),
            Button::Right
        );
        assert!(pointer_button(&json!({"button": "middle"})).is_err());
        assert_eq!(
            pointer_flags(&json!({"modifiers": ["SHIFT", "meta", "option", "control"]})).unwrap(),
            keys::FLAG_SHIFT | keys::FLAG_CMD | keys::FLAG_ALT | keys::FLAG_CTRL
        );
        assert!(pointer_flags(&json!({"modifiers": "shift"})).is_err());
        assert!(pointer_flags(&json!({"modifiers": [false]})).is_err());
        assert!(pointer_flags(&json!({"modifiers": ["unknown"]})).is_err());
    }
}
