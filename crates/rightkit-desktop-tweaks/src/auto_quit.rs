//! Asks a listed application to close once its last window has gone. The application supplies the list and the logging.

use rightkit_win_ui::process;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

pub struct Policy {
    /// Whether the person has the feature on.
    pub enabled: fn() -> bool,
    /// Executable names the person listed.
    pub apps: fn() -> Vec<String>,
    /// Executables whose name starts with this are never closed; the application's own processes.
    pub own_prefix: &'static str,
    pub log: fn(&str, &[(&str, &str)]),
    pub win32_error: fn(&str, &windows::core::Error, &str),
}

const DEBOUNCE: Duration = Duration::from_millis(1500);
const TICK: Duration = Duration::from_secs(1);
const RUNNING_CACHE: Duration = Duration::from_secs(5);
const MIN_SIDE: i32 = 40;
const MAX_APPS: usize = 200;
const MAX_ID_BYTES: usize = 128;

const NEVER: [&str; 9] = [
    "explorer.exe",
    "dwm.exe",
    "winlogon.exe",
    "csrss.exe",
    "applicationframehost.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "taskmgr.exe",
];

fn never(policy: &Policy, id: &str) -> bool {
    (!policy.own_prefix.is_empty() && id.starts_with(policy.own_prefix)) || NEVER.contains(&id)
}

pub fn normalize(policy: &Policy, ids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in ids {
        let id = raw.trim().to_ascii_lowercase();
        let plain = !id.is_empty()
            && id.len() <= MAX_ID_BYTES
            && id.ends_with(".exe")
            && !id.contains(['\\', '/', ':', '"', '<', '>', '|', '*', '?'])
            && !id.chars().any(char::is_control);
        if plain && !never(policy, &id) && !out.contains(&id) && out.len() < MAX_APPS {
            out.push(id);
        }
    }
    out
}

fn display_name(id: &str) -> String {
    let stem = id.strip_suffix(".exe").unwrap_or(id);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

struct Win {
    hwnd: HWND,
    owner: HWND,
    pid: u32,
    visible: bool,
    owned: bool,
    tool: bool,
    titled: bool,
    wide: bool,
    ime: bool,
}

impl Win {
    fn counts(&self) -> bool {
        if self.ime {
            return false;
        }
        if self.visible {
            return true;
        }
        !self.owned && self.titled && self.wide && !self.tool
    }
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `Vec` that `windows()` passes and keeps alive for the call.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<Win>) };
    let mut pid = 0u32;
    // SAFETY: `hwnd` is the window being enumerated and `pid` outlives the call.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return BOOL(1);
    }
    let mut class = [0u16; 128];
    // SAFETY: `class` holds the buffer the call is given.
    let length = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class[..length.min(class.len())]).to_ascii_lowercase();
    let mut rect = RECT::default();
    // SAFETY: `rect` outlives the call.
    let sized = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok();
    // SAFETY: plain queries about the enumerated window.
    let (visible, owner, style, title) = unsafe {
        (
            IsWindowVisible(hwnd).as_bool(),
            GetWindow(hwnd, GW_OWNER).ok(),
            GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
            GetWindowTextLengthW(hwnd),
        )
    };
    out.push(Win {
        hwnd,
        owner: owner.unwrap_or_default(),
        pid,
        visible,
        owned: owner.is_some_and(|owner| !owner.0.is_null()),
        tool: style & WS_EX_TOOLWINDOW.0 != 0,
        titled: title > 0,
        wide: sized && rect.right - rect.left >= MIN_SIDE && rect.bottom - rect.top >= MIN_SIDE,
        ime: class == "ime" || class == "msctfime ui",
    });
    BOOL(1)
}

fn windows(policy: &Policy) -> Vec<Win> {
    let mut out: Vec<Win> = Vec::new();
    // SAFETY: `collect` only uses the pointer during this call, and `out` outlives it.
    if let Err(error) = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut out as isize)) } {
        (policy.win32_error)("EnumWindows", &error, "auto_quit");
    }
    out
}

fn image_path(pid: u32) -> Option<String> {
    process::image_path(pid).map(|path| path.to_ascii_lowercase())
}

fn id_of(path: &str) -> Option<&str> {
    path.rsplit('\\').next().filter(|name| !name.is_empty())
}

fn packaged(path: &str) -> bool {
    path.contains("\\windowsapps\\")
}

struct Armed {
    empty_since: Option<Instant>,
    asked: bool,
}

pub fn start(policy: &'static Policy) {
    let spawned = std::thread::Builder::new()
        .name("auto-quit".to_string())
        .spawn(move || run(policy));
    if let Err(error) = spawned {
        (policy.log)(
            "auto_quit",
            &[("result", "no_thread"), ("error", &error.to_string())],
        );
    }
}

/// The list to act on: nothing while the feature is off.
fn wanted(policy: &Policy) -> Vec<String> {
    if (policy.enabled)() {
        (policy.apps)()
    } else {
        Vec::new()
    }
}

fn run(policy: &Policy) {
    // SAFETY: takes no arguments and returns this process's id.
    let own = unsafe { GetCurrentProcessId() };
    let mut armed: HashMap<u32, Armed> = HashMap::new();
    let mut paths: HashMap<u32, Option<String>> = HashMap::new();
    loop {
        rightkit_wait::named("the next auto-quit look").settle(TICK);
        let list = normalize(policy, &wanted(policy));
        if list.is_empty() {
            armed.clear();
            paths.clear();
            continue;
        }
        let all = windows(policy);
        let with_window: HashSet<u32> = all.iter().filter(|w| w.counts()).map(|w| w.pid).collect();
        let seen: HashSet<u32> = all.iter().map(|w| w.pid).collect();
        paths.retain(|pid, _| seen.contains(pid) || armed.contains_key(pid));
        let listed = |path: &str| {
            !packaged(path) && id_of(path).is_some_and(|id| list.iter().any(|item| item == id))
        };
        for &pid in &with_window {
            if pid == own {
                continue;
            }
            let path = paths.entry(pid).or_insert_with(|| image_path(pid));
            if path.as_deref().is_some_and(listed) {
                armed.insert(
                    pid,
                    Armed {
                        empty_since: None,
                        asked: false,
                    },
                );
            }
        }
        let now = Instant::now();
        let mut gone: Vec<u32> = Vec::new();
        for (&pid, state) in &mut armed {
            if with_window.contains(&pid) {
                continue;
            }
            let current = image_path(pid);
            if !current.as_deref().is_some_and(listed) {
                gone.push(pid);
                continue;
            }
            let since = *state.empty_since.get_or_insert(now);
            if state.asked || now.duration_since(since) < DEBOUNCE {
                continue;
            }
            state.asked = true;
            let asked = ask_to_close(pid, &all);
            (policy.log)(
                "auto_quit",
                &[
                    ("result", "asked"),
                    ("app", current.as_deref().and_then(id_of).unwrap_or("")),
                    ("windows", &asked.to_string()),
                ],
            );
        }
        for pid in gone {
            armed.remove(&pid);
        }
    }
}

fn ask_to_close(pid: u32, all: &[Win]) -> usize {
    let mut posted = 0;
    let owners: HashSet<isize> = all
        .iter()
        .filter(|w| w.visible && !w.ime)
        .map(|w| w.owner.0 as isize)
        .collect();
    for window in all
        .iter()
        .filter(|w| w.pid == pid && !w.ime && !w.owned && !owners.contains(&(w.hwnd.0 as isize)))
    {
        // SAFETY: posting to a window handle that may have gone is harmless.
        if unsafe { PostMessageW(Some(window.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok() {
            posted += 1;
        }
    }
    posted
}

pub fn listed(ids: &[String]) -> Vec<(String, String)> {
    ids.iter()
        .map(|id| (id.clone(), display_name(id)))
        .collect()
}

type RunningList = (Instant, Vec<(String, String)>);
static RUNNING: Mutex<Option<RunningList>> = Mutex::new(None);

pub fn running(policy: &Policy) -> Vec<(String, String)> {
    let mut cache = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, apps)) = cache.as_ref()
        && at.elapsed() < RUNNING_CACHE
    {
        return apps.clone();
    }
    // SAFETY: takes no arguments and returns this process's id.
    let own = unsafe { GetCurrentProcessId() };
    let mut ids: Vec<String> = Vec::new();
    let mut checked: HashSet<u32> = HashSet::new();
    for window in windows(policy)
        .iter()
        .filter(|w| w.counts() && w.visible && !w.owned && w.pid != own)
    {
        if !checked.insert(window.pid) {
            continue;
        }
        let Some(path) = image_path(window.pid) else {
            continue;
        };
        if let Some(id) = id_of(&path)
            && !packaged(&path)
            && !never(policy, id)
            && !ids.iter().any(|known| known == id)
        {
            ids.push(id.to_string());
        }
    }
    ids.sort();
    let apps = listed(&ids);
    *cache = Some((Instant::now(), apps.clone()));
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        Policy {
            enabled: || true,
            apps: Vec::new,
            own_prefix: "own",
            log: |_, _| {},
            win32_error: |_, _, _| {},
        }
    }

    #[test]
    fn the_list_is_empty_while_the_feature_is_off() {
        let mut policy = policy();
        policy.apps = || vec!["notes.exe".to_string()];
        assert_eq!(wanted(&policy), vec!["notes.exe".to_string()]);
        policy.enabled = || false;
        assert!(wanted(&policy).is_empty());
    }

    #[test]
    fn normalize_keeps_plain_unprotected_executables_once() {
        let ids = [
            " Notes.EXE ",
            "notes.exe",
            "explorer.exe",
            "owner.exe",
            "a\\b.exe",
            "tool",
        ]
        .map(String::from);
        assert_eq!(normalize(&policy(), &ids), vec!["notes.exe".to_string()]);
    }

    #[test]
    fn listed_names_an_app_by_its_capitalised_stem() {
        assert_eq!(
            listed(&["notes.exe".to_string()]),
            vec![("notes.exe".to_string(), "Notes".to_string())]
        );
    }
}
