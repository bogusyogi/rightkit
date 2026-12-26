//! Type into a desktop chat app's shown conversation without taking the computer from its owner:
//! wait until they are idle, open the link that shows the conversation, wait for the app's own
//! record to confirm it is shown, run the caller's send step, and give the foreground back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::chat_send::{self, ChatApp, SendOutcome};
use super::WinPlatform;
use crate::{Automation, Policy};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, GW_OWNER,
};

/// The app and conversation to show.
pub struct ShownChat<'a> {
    /// Lowercase executable file name of the chat app.
    pub exe: &'a str,
    /// The app's name, as the reasons state it.
    pub label: &'a str,
    /// The link that makes the app show the conversation.
    pub url: &'a str,
    /// The app's JSON record of the conversation; its `lastFocusedAt` (Unix milliseconds) proves
    /// the conversation is shown.
    pub record_file: &'a str,
    /// How long the owner must have been idle before and while typing.
    pub quiet: Duration,
}

/// Why nothing was typed.
pub enum NotShown {
    /// The owner was using the computer.
    Busy(String),
    /// The app cannot be driven; the message says why.
    Unavailable(String),
}

/// A message another device asked to have typed into a shown conversation.
pub struct TypingRequest {
    pub url: String,
    pub name: String,
    pub record_file: String,
    pub text: String,
}

impl TypingRequest {
    /// Reads the fields `app`, `url`, `name`, `recordFile` and `text` through `field`. `None`
    /// unless the request is for `app`, its link starts with `url_prefix` and it has text.
    pub fn read<'a>(
        field: impl Fn(&str) -> Option<&'a str>,
        app: &str,
        url_prefix: &str,
    ) -> Option<Self> {
        let url = field("url")?;
        let text = field("text")?;
        if field("app") != Some(app) || !url.starts_with(url_prefix) || text.is_empty() {
            return None;
        }
        Some(Self {
            url: url.to_string(),
            name: field("name").unwrap_or("").trim().to_string(),
            record_file: field("recordFile").unwrap_or("").to_string(),
            text: text.to_string(),
        })
    }
}

/// What became of a [`TypingRequest`].
pub enum TypingOutcome {
    Typed,
    /// The composer holds a draft; try again later.
    Waiting(String),
    /// The owner is using the computer; try again later.
    Busy(String),
    /// It cannot be typed; deliver it another way.
    Fallback(String),
    /// It may or may not have been sent.
    Unknown(String),
}

impl TypingOutcome {
    /// The state name and reason to report.
    pub fn parts(&self) -> (&'static str, &str) {
        match self {
            TypingOutcome::Typed => ("typed", ""),
            TypingOutcome::Waiting(why) => ("waiting", why),
            TypingOutcome::Busy(why) => ("busy", why),
            TypingOutcome::Fallback(why) => ("fallback", why),
            TypingOutcome::Unknown(why) => ("unknown", why),
        }
    }
}

/// Where typing requests come from and where their outcomes go.
pub trait TypingQueue: Send + 'static {
    /// Typing is switched on and the service that holds the requests runs.
    fn allowed(&self) -> bool;
    /// The service's answer to "what is next": `{"request": {..}}`; `None` when it could not be
    /// asked.
    fn next(&self) -> Option<serde_json::Value>;
    /// Reports `{requestId, state, reason}`; `false` when it was not taken.
    fn done(&self, body: &serde_json::Value) -> bool;
    /// Opens a conversation link.
    fn open(&self, url: &str) -> bool;
}

/// Which requests [`serve_typing`] takes and how fast.
#[derive(Clone, Copy, Debug)]
pub struct TypingPlan {
    pub app: ChatApp<'static>,
    /// The `app` field a request must carry.
    pub family: &'static str,
    /// How the request's link must start.
    pub link_prefix: &'static str,
    pub poll: Duration,
    pub quiet: Duration,
    /// The reason reported for a request that cannot be read.
    pub not_understood: &'static str,
}

impl TypingPlan {
    /// Claude Desktop's shown conversation, named by its continue link.
    pub const CLAUDE_DESKTOP: Self = Self {
        app: ChatApp {
            exe: "claude.exe",
            label: "Claude Desktop",
        },
        family: "claude",
        link_prefix: "claude://code/continue?session=local_",
        poll: Duration::from_millis(1500),
        quiet: Duration::from_millis(1500),
        not_understood: "the typing request was not understood",
    };
}

fn serve(plan: TypingPlan, queue: impl TypingQueue) {
    loop {
        rightkit_wait::named("the next phone typing request").settle(plan.poll);
        if !queue.allowed() {
            continue;
        }
        let Some(answer) = queue.next() else {
            continue;
        };
        let request = &answer["request"];
        let Some(id) = request["requestId"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let field = |key: &str| request[key].as_str();
        let outcome = match TypingRequest::read(field, plan.family, plan.link_prefix) {
            Some(job) => type_request(plan.app, &job, plan.quiet, |url| queue.open(url)),
            None => TypingOutcome::Fallback(plan.not_understood.to_string()),
        };
        let (state, reason) = outcome.parts();
        let body = serde_json::json!({ "requestId": id, "state": state, "reason": reason });
        // One more try after half a second, so an outcome is not lost to a busy service.
        for attempt in 0..2 {
            if queue.done(&body) {
                break;
            }
            if attempt == 0 {
                rightkit_wait::named("the engine to take the typing answer again")
                    .settle(Duration::from_millis(500));
            }
        }
    }
}

static SERVING: AtomicBool = AtomicBool::new(false);

/// Starts the thread that takes typing requests, types them and reports how each went, once per
/// process.
pub fn serve_typing(
    thread_name: &str,
    plan: TypingPlan,
    queue: impl TypingQueue,
) -> std::io::Result<()> {
    if SERVING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || serve(plan, queue))?;
    Ok(())
}

/// Shows the request's conversation in `app` and sends its text there while the owner stays idle.
pub fn type_request(
    app: ChatApp<'_>,
    request: &TypingRequest,
    quiet: Duration,
    open: impl FnOnce(&str) -> bool,
) -> TypingOutcome {
    let automation = Automation::new(WinPlatform::new(), Policy::new([app.exe]));
    let chat = ShownChat {
        exe: app.exe,
        label: app.label,
        url: &request.url,
        record_file: &request.record_file,
        quiet,
    };
    let sent = send_into_shown_chat(&chat, open, |quiet| {
        chat_send::send_message(&automation, app, &request.name, &request.text, quiet)
    });
    match sent {
        Ok(SendOutcome::Sent) => TypingOutcome::Typed,
        Ok(SendOutcome::NotSent(why)) if why == chat_send::HOLDS_DRAFT => {
            TypingOutcome::Waiting(why)
        }
        Ok(SendOutcome::NotSent(why)) if why == chat_send::OWNER_STARTED => {
            TypingOutcome::Busy(why)
        }
        Ok(SendOutcome::NotSent(why)) => TypingOutcome::Fallback(why),
        Ok(SendOutcome::Unknown(why)) => TypingOutcome::Unknown(why),
        Err(NotShown::Busy(why)) => TypingOutcome::Busy(why),
        Err(NotShown::Unavailable(why)) => TypingOutcome::Fallback(why),
    }
}

/// Shows the conversation and runs `send`, which is given the "the owner is still idle" check.
pub fn send_into_shown_chat<T>(
    chat: &ShownChat<'_>,
    open: impl FnOnce(&str) -> bool,
    send: impl FnOnce(&dyn Fn() -> bool) -> T,
) -> Result<T, NotShown> {
    let unavailable = |why: String| Err(NotShown::Unavailable(why));
    if app_window(chat.exe).is_none() {
        return unavailable(format!("{} is not running", chat.label));
    }
    let quiet = chat.quiet;
    if wait_for(Duration::from_secs(4), || idle_for(quiet).then_some(())).is_none() {
        return Err(NotShown::Busy("you were using this computer".to_string()));
    }
    // SAFETY: a plain query.
    let before = unsafe { GetForegroundWindow() };
    let opened = now_ms();
    if !open(chat.url) {
        return unavailable(format!(
            "{} did not take the link that shows this chat",
            chat.label
        ));
    }
    let outcome = if wait_for(Duration::from_secs(5), || {
        chat_shown(chat.record_file, opened - 1500.0).then_some(())
    })
    .is_none()
    {
        unavailable(format!(
            "{} did not confirm that it is showing this chat",
            chat.label
        ))
    } else {
        Ok(send(&|| idle_for(quiet)))
    };
    if let Some(window) = app_window(chat.exe) {
        // SAFETY: a plain query.
        let now = unsafe { GetForegroundWindow() };
        if now == window && !before.0.is_null() && before != window {
            give_foreground_to(before);
        }
    }
    outcome
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// Largest record file that is read; a real record is a few hundred bytes.
const MAX_RECORD_BYTES: u64 = 1 << 20;

fn chat_shown(record_file: &str, since_ms: f64) -> bool {
    if record_file.is_empty() {
        return false;
    }
    // Only a regular file of a plausible size is read: a pipe would block the serve thread.
    let Ok(meta) = std::fs::metadata(record_file) else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_RECORD_BYTES {
        return false;
    }
    std::fs::read(record_file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|record| record["lastFocusedAt"].as_f64())
        .is_some_and(|focused| focused >= since_ms)
}

fn wait_for<T>(within: Duration, mut find: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + within;
    loop {
        if let Some(found) = find() {
            return Some(found);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// Whether the person has left the keyboard and mouse alone for `quiet`.
pub fn idle_for(quiet: Duration) -> bool {
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is sized and outlives the call.
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return false;
    }
    // SAFETY: a plain query.
    let idle = unsafe { GetTickCount() }.wrapping_sub(info.dwTime);
    u128::from(idle) >= quiet.as_millis()
}

fn give_foreground_to(window: HWND) {
    // SAFETY: plain window calls on a handle that may have gone, which only fail; the thread
    // attachment made for the call is undone right after.
    unsafe {
        let front = GetWindowThreadProcessId(window, None);
        let own = GetCurrentThreadId();
        let joined = front != 0 && front != own && AttachThreadInput(own, front, true).as_bool();
        let _brought_forward = SetForegroundWindow(window);
        if joined {
            let _input_attached = AttachThreadInput(own, front, false);
        }
    }
}

struct Candidate {
    hwnd: HWND,
    pid: u32,
    area: i64,
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `Vec` that `app_window` passes and keeps alive for the call.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<Candidate>) };
    // SAFETY: plain queries about the enumerated window.
    let (visible, owner) = unsafe { (IsWindowVisible(hwnd).as_bool(), GetWindow(hwnd, GW_OWNER)) };
    if !visible || owner.is_ok_and(|owner| !owner.0.is_null()) {
        return BOOL(1);
    }
    let mut class = [0u16; 64];
    // SAFETY: `class` holds the buffer the call is given.
    let length = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
    if !String::from_utf16_lossy(&class[..length.min(class.len())])
        .eq_ignore_ascii_case("Chrome_WidgetWin_1")
    {
        return BOOL(1);
    }
    let mut rect = RECT::default();
    // SAFETY: `rect` outlives the call.
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return BOOL(1);
    }
    let area = i64::from(rect.right - rect.left) * i64::from(rect.bottom - rect.top);
    let mut pid = 0u32;
    // SAFETY: `pid` outlives the call.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != 0 && area > 200 * 200 {
        out.push(Candidate { hwnd, pid, area });
    }
    BOOL(1)
}

/// The largest visible, unowned Chromium window of the app.
fn app_window(exe: &str) -> Option<HWND> {
    let mut found: Vec<Candidate> = Vec::new();
    // SAFETY: `collect` only uses the pointer during this call, and `found` outlives it. A failed
    // enumeration leaves what was collected.
    drop(unsafe { EnumWindows(Some(collect), LPARAM(&raw mut found as isize)) });
    found.sort_by_key(|c| std::cmp::Reverse(c.area));
    found
        .into_iter()
        .find(|c| super::app_id_of(c.pid as i32).is_some_and(|id| id.eq_ignore_ascii_case(exe)))
        .map(|c| c.hwnd)
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    #[test]
    fn a_huge_record_file_is_not_read() {
        let path = std::env::temp_dir().join(format!("rk-record-test-{}.json", std::process::id()));
        let mut body = b"{\"lastFocusedAt\": 1e15, \"pad\": \"".to_vec();
        body.resize(2 * 1024 * 1024, b' ');
        body.extend_from_slice(b"\"}");
        std::fs::write(&path, &body).unwrap();
        let shown = chat_shown(path.to_str().unwrap(), 0.0);
        let _ = std::fs::remove_file(&path);
        assert!(!shown);
    }

    #[test]
    fn claude_desktop_takes_only_its_own_continue_links() {
        let plan = TypingPlan::CLAUDE_DESKTOP;
        let read = |url: &'static str| {
            TypingRequest::read(
                |key| match key {
                    "url" => Some(url),
                    "text" => Some("hello"),
                    "app" => Some("claude"),
                    _ => None,
                },
                plan.family,
                plan.link_prefix,
            )
        };
        assert!(read("claude://code/continue?session=local_1").is_some());
        assert!(read("claude://code/continue?session=1").is_none());
        assert!(read("claude://chat/local_1").is_none());
    }
}
