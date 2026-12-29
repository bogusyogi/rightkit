//! Bring forward the terminal (console window or terminal tab) that runs a given process.

use super::uia::variant_i32;
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Console::{
    AttachConsole, GetConsoleTitleW, GetConsoleWindow, SetConsoleTitleW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationSelectionItemPattern, TreeScope_Descendants,
    UIA_ControlTypePropertyId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindowAsync,
    GA_ROOTOWNER, SW_RESTORE,
};

const TAB_WAIT: Duration = Duration::from_secs(2);
const TAB_POLL: Duration = Duration::from_millis(100);
const TITLE_MAX: usize = 4096;
const OUTCOMES: [&str; 6] = [
    "focused",
    "bad_arguments",
    "session_gone",
    "no_console",
    "tab_not_proved",
    "not_raised",
];

/// How a focus attempt ended. A helper process returns it as its exit code (`outcome as u8`).
#[derive(Clone, Copy)]
pub enum Outcome {
    Focused,
    BadArguments,
    SessionGone,
    NoConsole,
    TabNotProved,
    NotRaised,
}

/// The name of the outcome a helper exit code stands for.
pub fn outcome_name(code: i32) -> Option<&'static str> {
    OUTCOMES.get(usize::try_from(code).ok()?).copied()
}

pub struct Hooks<'a> {
    /// Whether the process is still the session the caller meant (pid and start time).
    pub session_alive: &'a dyn Fn() -> bool,
    /// A failed Win32 call: operation, error, context.
    pub win32_error: &'a dyn Fn(&str, &windows::core::Error, &str),
}

/// Shows the terminal that runs `pid`: its console window, or the terminal tab hosting it,
/// proved by a marked title that starts with `marker_prefix`.
///
/// Attaches this process to the target's console, so call it from a short-lived helper process
/// that has none of its own.
pub fn focus(pid: u32, marker_prefix: &str, hooks: &Hooks) -> Outcome {
    if !(hooks.session_alive)() {
        return Outcome::SessionGone;
    }
    // SAFETY: takes a process id only; this helper has no console of its own.
    if unsafe { AttachConsole(pid) }.is_err() {
        return Outcome::NoConsole;
    }
    // SAFETY: a plain query about the attached console.
    let console = unsafe { GetConsoleWindow() };
    if console.is_invalid() {
        return Outcome::NoConsole;
    }
    // SAFETY: a plain query about a window handle.
    if is_real_console(console) && unsafe { IsWindowVisible(console) }.as_bool() {
        return raise(console);
    }
    // SAFETY: a plain query about a window handle.
    let host = unsafe { GetAncestor(console, GA_ROOTOWNER) };
    // SAFETY: a plain query about a window handle.
    if host.is_invalid() || host == console || !unsafe { IsWindowVisible(host) }.as_bool() {
        return Outcome::TabNotProved;
    }
    if select_tab(host, pid, marker_prefix, hooks) {
        raise(host)
    } else {
        Outcome::TabNotProved
    }
}

fn select_tab(host: HWND, pid: u32, marker_prefix: &str, hooks: &Hooks) -> bool {
    let mut original = [0u16; TITLE_MAX];
    // SAFETY: `original` outlives the call; its length goes with it.
    let read = unsafe { GetConsoleTitleW(&mut original) } as usize;
    // A title that fills the buffer is cut short, and restoring it would change the user's title.
    if read >= TITLE_MAX - 1 {
        return false;
    }
    let marker = format!("{marker_prefix}-{pid}-{}", std::process::id());
    // SAFETY: the HSTRING outlives the call.
    if unsafe { SetConsoleTitleW(&HSTRING::from(marker.as_str())) }.is_err() {
        return false;
    }
    let selected = select_named_tab(host, &marker);
    // SAFETY: `original` is zero filled past the title, so it is terminated.
    if let Err(error) = unsafe { SetConsoleTitleW(PCWSTR(original.as_ptr())) } {
        (hooks.win32_error)("SetConsoleTitleW", &error, "terminal_focus");
    }
    selected
}

fn select_named_tab(host: HWND, name: &str) -> bool {
    // SAFETY: COM stays initialised until this short-lived helper exits.
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return false;
    }
    let automation: windows::core::Result<IUIAutomation> =
        // SAFETY: creates the system's UI Automation object in this process.
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) };
    let Ok(automation) = automation else {
        return false;
    };
    let deadline = Instant::now() + TAB_WAIT;
    loop {
        if select_once(&automation, host, name).is_some() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(TAB_POLL);
    }
}

fn select_once(automation: &IUIAutomation, host: HWND, name: &str) -> Option<()> {
    // SAFETY: a COM call on a live object; a gone window only fails.
    let window = unsafe { automation.ElementFromHandle(host) }.ok()?;
    // SAFETY: a COM call on a live object; the VARIANT is an i32 for an i32 property.
    let tabs = unsafe {
        automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &variant_i32(UIA_TabItemControlTypeId.0),
        )
    }
    .ok()?;
    // SAFETY: both arguments are live.
    let all = unsafe { window.FindAll(TreeScope_Descendants, &tabs) }.ok()?;
    // SAFETY: a COM call on the live array.
    let count = unsafe { all.Length() }.ok()?;
    let mut matches = (0..count).filter_map(|index| {
        // SAFETY: `index` is below the array's length.
        let element = unsafe { all.GetElement(index) }.ok()?;
        // SAFETY: a COM call on a live element.
        let kind = unsafe { element.CurrentControlType() }.ok()?;
        if kind != UIA_TabItemControlTypeId {
            return None;
        }
        // SAFETY: a COM call on a live element.
        let title = unsafe { element.CurrentName() }.ok()?;
        (title == name).then_some(element)
    });
    let tab = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    // SAFETY: a COM call on a live element.
    let pattern: IUIAutomationSelectionItemPattern =
        unsafe { tab.GetCurrentPatternAs(UIA_SelectionItemPatternId) }.ok()?;
    // SAFETY: a COM call on a live pattern.
    unsafe { pattern.Select() }.ok()
}

fn is_real_console(window: HWND) -> bool {
    let mut name = [0u16; 64];
    // SAFETY: `name` outlives the call; its length goes with it.
    let length = unsafe { GetClassNameW(window, &mut name) };
    let length = usize::try_from(length).unwrap_or(0).min(name.len());
    name.get(..length)
        .is_some_and(|text| String::from_utf16_lossy(text) == "ConsoleWindowClass")
}

fn raise(window: HWND) -> Outcome {
    // SAFETY: a plain query about a window handle.
    if unsafe { IsIconic(window) }.as_bool() {
        // SAFETY: takes a handle value only; a gone window only fails.
        let _was_visible = unsafe { ShowWindowAsync(window, SW_RESTORE) };
    }
    // SAFETY: takes a handle value only; a gone window only fails.
    if unsafe { SetForegroundWindow(window) }.as_bool() {
        Outcome::Focused
    } else {
        Outcome::NotRaised
    }
}
