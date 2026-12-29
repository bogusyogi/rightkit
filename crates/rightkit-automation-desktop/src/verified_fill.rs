#![cfg(target_os = "windows")]

//! Verified foreground fill for Windows (feature `desktop-context`): type a credential into the app the
//! user was working in, and only into it.
//!
//! The failure this module exists to prevent compiles and runs fine: a secret typed into the wrong
//! window (the picker, the host app, an app that took the foreground a moment ago). So the contract is
//! deliberately narrow and fail-closed:
//!
//! 1. [`capture_foreground`] runs BEFORE any picker is shown. It pins the foreground process instance
//!    (pid, creation time, image path, package family), the window, and the focused field (UIA runtime
//!    id, password flag, web origin or native), and refuses the host's own process, a frame-hosted
//!    (UWP) app, an elevated target (no privilege bypass), a non-text field, and a field whose origin
//!    cannot be read.
//! 2. [`pick_native`] is a plain Win32 popup menu: no text entry, no webview, no RPC surface. It cannot
//!    receive a secret because it never offers one.
//! 3. [`ForegroundSnapshot::arm`] runs after the picker closed. It brings the SAME window back, re-reads
//!    the identity and the focused field and requires them to equal the snapshot, then anchors the
//!    focus-continuity observer ([`start_focus_observer`](super::start_focus_observer)).
//! 4. [`ArmedTarget`] types in small chunks. Before every chunk it checks that the physical modifiers are
//!    up and that the WinEvent history holds no foreground or same-process focus event since the anchor
//!    (a transient steal that polling would miss is caught). Any doubt is an [`FillRefusal`]; there is
//!    no retry, no fallback to the clipboard and no fallback to another window. A secret is typed only
//!    while the focused field is a password field, and the field after a Tab is read back before the
//!    password goes in.
//!
//! What this does NOT prove (stated, not hidden): the UIA origin is what the app reports, so a caller
//! must also pin the app (the host verifies a browser's Authenticode signer before it trusts a page
//! origin); the signature check covers the file on disk, not the running pages; Windows offers no
//! handle-bound proof of either. UIPI is respected: an elevated target is refused rather than driven.
//! Written, not compiled or run; the real-device proof is listed in the host's work order.

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, POINT};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DestroyMenu, DestroyWindow, GetCursorPos,
    GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, MF_GRAYED, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_NULL, WS_POPUP,
};

use super::windows_focus_continuity::{capture_focus_continuity, validate_focus_continuity};
use rightkit_automation_core::secret::{FieldOrigin, Secret};
use rightkit_automation_core::win::{send_input_batch, RawInput};

/// Longest a UIA read of the focused field may take. A hung target is a refusal, never a wait.
const UIA_READ_DEADLINE: Duration = Duration::from_millis(1500);
/// How long the target may take to become the foreground again after the picker closed.
const RESTORE_FOREGROUND_WAIT: Duration = Duration::from_millis(600);
/// How long the physical modifiers (the hotkey's own) may stay down before the fill is refused.
const MODIFIER_RELEASE_WAIT: Duration = Duration::from_millis(800);
/// How long focus may take to land on the field after a Tab.
const TAB_FOCUS_WAIT: Duration = Duration::from_millis(1500);
/// Let WinEvent callbacks queued by our own foreground change drain before the continuity anchor is
/// taken (the observer's clock is a millisecond tick; an event stamped at or after the anchor aborts).
const ANCHOR_SETTLE: Duration = Duration::from_millis(90);
/// UTF-16 units typed per `SendInput` batch. Foreground is re-proven before each batch.
const CHUNK_UNITS: usize = 8;
/// Longest text typed in one call.
const MAX_TYPED_UNITS: usize = 4096;
const VK_TAB: u16 = 0x09;

/// Why a fill was refused or stopped. The text is safe to show: it never names a value that was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FillRefusal {
    /// No foreground window (secure desktop, lock screen, nothing focused).
    NoForeground,
    /// The foreground window belongs to the host process itself. Never a destination.
    OwnProcess,
    /// A UWP app hosted by `ApplicationFrameHost`: the foreground pid is the frame, not the app.
    FrameHosted,
    /// The target runs elevated and the host does not (UIPI); the host never bypasses it.
    ElevatedTarget,
    /// The target's identity could not be read (process access, image path, process times).
    IdentityUnreadable(&'static str),
    /// The focused field could not be read (UIA unavailable, no provider, Chromium tree not ready).
    FieldUnreadable,
    /// UIA did not answer inside the deadline.
    UiaTimeout,
    /// The field's origin is unknown: a browser page whose URL could not be read.
    OriginUnknown,
    /// The focused element is not a text field.
    NotATextField,
    /// A secret was about to be typed into a field that is not a password field.
    NotPasswordField,
    /// After Tab, focus did not land on a password field of the same page and process.
    NextFieldNotPassword,
    /// The target is no longer what it was when the picker was opened.
    TargetChanged(&'static str),
    /// The focus-continuity observer is not running or has no coverage.
    ObserverNotReady,
    /// Focus moved (foreground or same-process focus event since the anchor).
    FocusChanged,
    /// The user holds Ctrl, Shift, Alt or Win: typed text would become shortcuts.
    ModifierHeld,
    /// Text containing a control character (Tab, Enter and the like) is never typed.
    UnsupportedText,
    /// Text over the per-call limit.
    TextTooLong,
    /// `SendInput` inserted fewer events than asked (UIPI, secure desktop).
    InputRejected,
}

impl std::fmt::Display for FillRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FillRefusal::NoForeground => f.write_str("there is no app in front to fill"),
            FillRefusal::OwnProcess => {
                f.write_str("the app in front is the filling program itself")
            }
            FillRefusal::FrameHosted => {
                f.write_str("this app is hosted by Windows and cannot be identified")
            }
            FillRefusal::ElevatedTarget => {
                f.write_str("the app in front runs as administrator and will not be filled")
            }
            FillRefusal::IdentityUnreadable(why) => {
                write!(f, "the app in front could not be identified ({why})")
            }
            FillRefusal::FieldUnreadable => f.write_str("the focused field could not be read"),
            FillRefusal::UiaTimeout => f.write_str("the app in front did not answer in time"),
            FillRefusal::OriginUnknown => f.write_str("the page address could not be read"),
            FillRefusal::NotATextField => f.write_str("the focused element is not a text field"),
            FillRefusal::NotPasswordField => {
                f.write_str("the focused field is not a password field")
            }
            FillRefusal::NextFieldNotPassword => {
                f.write_str("the next field is not a password field of the same page")
            }
            FillRefusal::TargetChanged(why) => {
                write!(f, "the app in front changed while choosing ({why})")
            }
            FillRefusal::ObserverNotReady => f.write_str("focus tracking is not ready"),
            FillRefusal::FocusChanged => f.write_str("focus moved; nothing more was typed"),
            FillRefusal::ModifierHeld => {
                f.write_str("a modifier key is held; nothing more was typed")
            }
            FillRefusal::UnsupportedText => f.write_str("the text holds a control character"),
            FillRefusal::TextTooLong => f.write_str("the text is too long"),
            FillRefusal::InputRejected => f.write_str("Windows refused the input"),
        }
    }
}

impl std::error::Error for FillRefusal {}

/// Which process instance and window the user was working in. Compared field by field; a title is never
/// part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundIdentity {
    pub pid: u32,
    /// The top-level window (`HWND`).
    pub window: isize,
    /// Process creation time (`FILETIME` as `u64`): the pid alone could be reused.
    pub process_instance: u64,
    /// Full image path as the kernel reports it for the process.
    pub exe_path: String,
    /// Lower-case file name of the image.
    pub exe_name: String,
    /// Package family name of a packaged (MSIX) app; `None` for an unpackaged one.
    pub package_family: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FieldFacts {
    origin: FieldOrigin,
    is_password: bool,
    editable: bool,
    runtime_id: Vec<i32>,
}

/// The foreground as it was when the hotkey fired, before any picker existed.
#[derive(Debug, Clone)]
pub struct ForegroundSnapshot {
    identity: ForegroundIdentity,
    field: FieldFacts,
}

impl ForegroundSnapshot {
    pub fn identity(&self) -> &ForegroundIdentity {
        &self.identity
    }
    /// Where the focused field lives: a web page origin (`https://host`) or a native control.
    pub fn origin(&self) -> &FieldOrigin {
        &self.field.origin
    }
    /// Whether the focused field is a password field (a password-only fill) or not (username, Tab, password).
    pub fn field_is_password(&self) -> bool {
        self.field.is_password
    }
}

fn hwnd_of(window: isize) -> HWND {
    window as HWND
}

fn foreground_window() -> HWND {
    unsafe { GetForegroundWindow() }
}

fn window_pid(hwnd: HWND) -> Option<u32> {
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (tid != 0 && pid != 0).then_some(pid)
}

/// `Some(true)` elevated, `Some(false)` not, `None` when the token cannot be read (a protected or other
/// user's process: treated as a refusal by the caller).
fn process_is_elevated(pid: u32) -> Option<bool> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut token: HANDLE = std::ptr::null_mut();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        if opened == 0 || token.is_null() {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        let _ = CloseHandle(token);
        (read != 0).then_some(elevation.TokenIsElevated != 0)
    }
}

/// `Ok(Some(family))` packaged, `Ok(None)` unpackaged, `Err(())` unreadable.
fn package_family_of(pid: u32) -> Result<Option<String>, ()> {
    const APPMODEL_ERROR_NO_PACKAGE: u32 = 15700;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(());
        }
        let mut length = 0u32;
        let first = GetPackageFamilyName(process, &mut length, std::ptr::null_mut());
        let result = if first == APPMODEL_ERROR_NO_PACKAGE {
            Ok(None)
        } else if first == ERROR_INSUFFICIENT_BUFFER && length > 0 {
            let mut buffer = vec![0u16; length as usize];
            let second = GetPackageFamilyName(process, &mut length, buffer.as_mut_ptr());
            if second == 0 && length > 0 {
                let used = (length as usize - 1).min(buffer.len());
                Ok(Some(String::from_utf16_lossy(&buffer[..used])))
            } else {
                Err(())
            }
        } else {
            Err(())
        };
        let _ = CloseHandle(process);
        result
    }
}

/// Read and vet the identity of the process behind `hwnd`. Refuses the host's own process, a frame host,
/// and an elevated target when the host is not elevated.
fn read_identity(hwnd: HWND) -> Result<ForegroundIdentity, FillRefusal> {
    if hwnd.is_null() {
        return Err(FillRefusal::NoForeground);
    }
    let pid = window_pid(hwnd).ok_or(FillRefusal::IdentityUnreadable("window process"))?;
    if pid == unsafe { GetCurrentProcessId() } {
        return Err(FillRefusal::OwnProcess);
    }
    let exe_path = super::windows::process_path_for_pid(pid)
        .ok_or(FillRefusal::IdentityUnreadable("image path"))?;
    let exe_name = std::path::Path::new(&exe_path)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or(FillRefusal::IdentityUnreadable("image name"))?;
    if exe_name == "applicationframehost.exe" {
        return Err(FillRefusal::FrameHosted);
    }
    let process_instance = super::windows::process_creation_time(pid)
        .ok_or(FillRefusal::IdentityUnreadable("process start time"))?;
    match process_is_elevated(pid) {
        None => return Err(FillRefusal::ElevatedTarget),
        Some(true) if process_is_elevated(unsafe { GetCurrentProcessId() }) != Some(true) => {
            return Err(FillRefusal::ElevatedTarget);
        }
        Some(_) => {}
    }
    let package_family =
        package_family_of(pid).map_err(|()| FillRefusal::IdentityUnreadable("package identity"))?;
    Ok(ForegroundIdentity {
        pid,
        window: hwnd as isize,
        process_instance,
        exe_path,
        exe_name,
        package_family,
    })
}

fn same_identity(a: &ForegroundIdentity, b: &ForegroundIdentity) -> bool {
    a.pid == b.pid
        && a.window == b.window
        && a.process_instance == b.process_instance
        && a.exe_path.eq_ignore_ascii_case(&b.exe_path)
        && a.package_family == b.package_family
}

/// One UIA read of the focused field, on the bounded security lane (a hung target cannot hang the host).
fn read_field_once(pid: u32) -> Result<FieldFacts, FillRefusal> {
    let read = rightkit_automation_core::win::with_deadline_security(
        UIA_READ_DEADLINE,
        move |_deadline| {
            let element = rightkit_automation_core::win::uia::focused_element()
                .ok_or(FillRefusal::FieldUnreadable)?;
            if element.pid() != Some(pid as i32) {
                return Err(FillRefusal::TargetChanged(
                    "the focused field is in another process",
                ));
            }
            let runtime_id = element.runtime_id().ok_or(FillRefusal::FieldUnreadable)?;
            let is_password = element
                .password_state()
                .ok_or(FillRefusal::FieldUnreadable)?;
            let editable =
                is_password || element.is_editable().ok_or(FillRefusal::FieldUnreadable)?;
            let origin = rightkit_automation_core::win::uia::field_origin(&element);
            if origin == FieldOrigin::Unknown {
                return Err(FillRefusal::OriginUnknown);
            }
            Ok(FieldFacts {
                origin,
                is_password,
                editable,
                runtime_id,
            })
        },
    );
    read.unwrap_or(Err(FillRefusal::UiaTimeout))
}

/// [`read_field_once`] with the re-probe Chromium needs (its tree is built lazily; the first probe often
/// only wakes it). Only "not readable yet" outcomes are retried.
fn read_field(pid: u32) -> Result<FieldFacts, FillRefusal> {
    let mut last = FillRefusal::FieldUnreadable;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(140));
        }
        match read_field_once(pid) {
            Ok(facts) => return Ok(facts),
            Err(
                e @ (FillRefusal::FieldUnreadable
                | FillRefusal::OriginUnknown
                | FillRefusal::UiaTimeout),
            ) => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

fn still_foreground(identity: &ForegroundIdentity) -> bool {
    foreground_window() == hwnd_of(identity.window)
        && window_pid(hwnd_of(identity.window)) == Some(identity.pid)
        && super::windows::process_creation_time(identity.pid) == Some(identity.process_instance)
}

/// Pin the foreground target. Call it first thing when the hotkey fires, before any window of the host is
/// shown, on a thread that may block for about a second. It starts the focus observer if it is not
/// running (it needs a moment before it can anchor; start it at app start too).
pub fn capture_foreground() -> Result<ForegroundSnapshot, FillRefusal> {
    super::start_focus_observer();
    let hwnd = foreground_window();
    let identity = read_identity(hwnd)?;
    let field = read_field(identity.pid)?;
    if !field.editable {
        return Err(FillRefusal::NotATextField);
    }
    // Everything above took time: it only counts if the same window is still in front.
    if !still_foreground(&identity) {
        return Err(FillRefusal::TargetChanged("focus moved while reading"));
    }
    Ok(ForegroundSnapshot { identity, field })
}

fn bring_to_foreground(hwnd: HWND) -> bool {
    unsafe {
        if IsWindow(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return false;
        }
        if GetForegroundWindow() != hwnd {
            let _ = SetForegroundWindow(hwnd);
            if GetForegroundWindow() != hwnd {
                // Foreground lock: borrow the foreground thread's input queue for the call.
                let front = GetForegroundWindow();
                let front_thread = GetWindowThreadProcessId(front, std::ptr::null_mut());
                let this_thread = GetCurrentThreadId();
                if front_thread != 0 && front_thread != this_thread {
                    let _ = AttachThreadInput(this_thread, front_thread, 1);
                    let _ = SetForegroundWindow(hwnd);
                    let _ = AttachThreadInput(this_thread, front_thread, 0);
                }
            }
        }
    }
    let deadline = Instant::now() + RESTORE_FOREGROUND_WAIT;
    loop {
        if foreground_window() == hwnd {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_modifiers_released() -> Result<(), FillRefusal> {
    let deadline = Instant::now() + MODIFIER_RELEASE_WAIT;
    while super::windows::physical_modifiers_held() {
        if Instant::now() >= deadline {
            return Err(FillRefusal::ModifierHeld);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

impl ForegroundSnapshot {
    /// After the picker closed: bring the SAME window back, prove it is the target the snapshot pinned (same
    /// process instance, window, image, package, focused field, page origin and password flag) and anchor
    /// the continuity observer. Anything else is a refusal and nothing has been typed.
    pub fn arm(self) -> Result<ArmedTarget, FillRefusal> {
        let hwnd = hwnd_of(self.identity.window);
        if !bring_to_foreground(hwnd) {
            return Err(FillRefusal::TargetChanged(
                "the window could not be brought back",
            ));
        }
        let now = read_identity(foreground_window())?;
        if !same_identity(&self.identity, &now) {
            return Err(FillRefusal::TargetChanged("identity differs"));
        }
        let field = read_field(now.pid)?;
        if field != self.field {
            return Err(FillRefusal::TargetChanged("the focused field differs"));
        }
        wait_modifiers_released()?;
        // Our own foreground change raises WinEvents; let them land before the anchor is taken.
        std::thread::sleep(ANCHOR_SETTLE);
        if !still_foreground(&now) {
            return Err(FillRefusal::TargetChanged("focus moved while arming"));
        }
        let (anchor_at, anchor_instance) =
            capture_focus_continuity(now.pid, now.window).ok_or(FillRefusal::ObserverNotReady)?;
        if anchor_instance != now.process_instance {
            return Err(FillRefusal::TargetChanged("process instance differs"));
        }
        // The anchor only sees what happens from here on: a move made while waiting for the modifiers
        // or settling shows only in a second read.
        if read_field(now.pid)? != field {
            return Err(FillRefusal::TargetChanged("the focused field differs"));
        }
        Ok(ArmedTarget {
            identity: now,
            field,
            anchor_at,
            anchor_instance,
        })
    }
}

/// A target that was proven and anchored. Typing through it re-proves focus before every chunk.
#[derive(Debug)]
pub struct ArmedTarget {
    identity: ForegroundIdentity,
    field: FieldFacts,
    anchor_at: u64,
    anchor_instance: u64,
}

impl ArmedTarget {
    pub fn identity(&self) -> &ForegroundIdentity {
        &self.identity
    }

    /// The abort check: modifiers up, and the WinEvent history since the anchor holds no foreground or
    /// same-process focus event, and the window and process instance are still the pinned ones.
    fn verify(&self) -> Result<(), FillRefusal> {
        if super::windows::physical_modifiers_held() {
            return Err(FillRefusal::ModifierHeld);
        }
        if !validate_focus_continuity(
            self.identity.pid,
            self.identity.window,
            self.anchor_at,
            self.anchor_instance,
            None,
        ) {
            return Err(FillRefusal::FocusChanged);
        }
        Ok(())
    }

    fn send_chunk(&self, batch: &mut Vec<RawInput>) -> Result<(), FillRefusal> {
        self.verify()?;
        let sent = send_input_batch(batch);
        // The batch holds code units of what was typed: overwrite before it is dropped (best effort).
        for event in batch.iter_mut() {
            *event = RawInput::key_up(0);
        }
        batch.clear();
        sent.map_err(|_| FillRefusal::InputRejected)
    }

    fn type_units(&self, text: &str) -> Result<(), FillRefusal> {
        if text.encode_utf16().count() > MAX_TYPED_UNITS {
            return Err(FillRefusal::TextTooLong);
        }
        if text.chars().any(char::is_control) {
            return Err(FillRefusal::UnsupportedText);
        }
        let mut batch: Vec<RawInput> = Vec::with_capacity(CHUNK_UNITS * 4);
        let mut units = 0usize;
        let mut encoded = [0u16; 2];
        for ch in text.chars() {
            let pair = ch.encode_utf16(&mut encoded);
            if units + pair.len() > CHUNK_UNITS {
                self.send_chunk(&mut batch)?;
                units = 0;
            }
            for unit in pair.iter() {
                batch.extend(RawInput::unicode_press(*unit));
            }
            units += pair.len();
        }
        if !batch.is_empty() {
            self.send_chunk(&mut batch)?;
        }
        Ok(())
    }

    /// Type a non-secret value (a username). Control characters are refused, so a value can never inject Tab
    /// or Enter.
    pub fn type_text(&mut self, text: &str) -> Result<(), FillRefusal> {
        self.type_units(text)
    }

    /// Type a secret. Only while the focused field is a password field; anything else is refused before a
    /// key is sent.
    pub fn type_secret(&mut self, secret: &Secret) -> Result<(), FillRefusal> {
        if !self.field.is_password {
            return Err(FillRefusal::NotPasswordField);
        }
        self.type_units(secret.expose())
    }

    /// Press Tab and prove focus landed on a different password field of the same page and process. Only
    /// then is the continuity anchor renewed (the Tab itself is a same-process focus event). On any doubt
    /// nothing further is typed.
    pub fn tab_to_password_field(&mut self) -> Result<(), FillRefusal> {
        self.verify()?;
        send_input_batch(&RawInput::key_press(VK_TAB)).map_err(|_| FillRefusal::InputRejected)?;
        let pid = self.identity.pid;
        let deadline = Instant::now() + TAB_FOCUS_WAIT;
        let landed = loop {
            std::thread::sleep(Duration::from_millis(60));
            match read_field_once(pid) {
                Ok(facts) if facts.runtime_id != self.field.runtime_id => {
                    if facts.is_password && facts.origin == self.field.origin {
                        break facts;
                    }
                    return Err(FillRefusal::NextFieldNotPassword);
                }
                Err(e @ FillRefusal::TargetChanged(_)) => return Err(e),
                Ok(_) | Err(_) => {}
            }
            if Instant::now() >= deadline {
                return Err(FillRefusal::NextFieldNotPassword);
            }
        };
        std::thread::sleep(ANCHOR_SETTLE);
        if !still_foreground(&self.identity) {
            return Err(FillRefusal::FocusChanged);
        }
        let (anchor_at, anchor_instance) =
            capture_focus_continuity(self.identity.pid, self.identity.window)
                .ok_or(FillRefusal::FocusChanged)?;
        if anchor_instance != self.identity.process_instance {
            return Err(FillRefusal::FocusChanged);
        }
        if read_field(pid)? != landed {
            return Err(FillRefusal::FocusChanged);
        }
        self.anchor_at = anchor_at;
        self.anchor_instance = anchor_instance;
        self.field = landed;
        Ok(())
    }
}

/// One line of the native picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerEntry {
    pub label: String,
    /// A disabled entry is information (a reason, a count) and cannot be chosen.
    pub enabled: bool,
}

/// Show the entries as a native Win32 popup menu at the pointer and return the chosen index, or `None` when
/// it was dismissed. The menu has no text entry and no webview: it cannot be typed into, and it is not an
/// RPC surface. Call it on a worker thread (it runs a modal menu loop). Labels are shown as plain text
/// (`&` is escaped, control characters are dropped, long labels are cut).
pub fn pick_native(entries: &[PickerEntry]) -> Option<usize> {
    const MAX_LABEL_CHARS: usize = 96;
    if entries.is_empty() {
        return None;
    }
    unsafe {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let owner = CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if owner.is_null() {
            return None;
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            let _ = DestroyWindow(owner);
            return None;
        }
        for (index, entry) in entries.iter().enumerate() {
            let label: String = entry
                .label
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_LABEL_CHARS)
                .flat_map(|c| if c == '&' { vec!['&', '&'] } else { vec![c] })
                .collect();
            let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
            let flags = if entry.enabled {
                MF_STRING
            } else {
                MF_STRING | MF_GRAYED
            };
            let _ = AppendMenuW(menu, flags, index + 1, wide.as_ptr());
        }
        let mut at = POINT { x: 0, y: 0 };
        let _ = GetCursorPos(&mut at);
        // The menu must be owned by the foreground window or it never dismisses on an outside click.
        let _ = SetForegroundWindow(owner);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            0,
            owner,
            std::ptr::null(),
        );
        // Documented companion of TrackPopupMenu: lets the menu close cleanly.
        let _ = PostMessageW(owner, WM_NULL, 0, 0);
        let _ = DestroyMenu(menu);
        let _ = DestroyWindow(owner);
        let index = usize::try_from(chosen).ok()?.checked_sub(1)?;
        entries
            .get(index)
            .filter(|entry| entry.enabled)
            .map(|_| index)
    }
}
