//! A close request reaches an app's own windows, never the one its event loop wakes itself with.
#![cfg(windows)]

use std::num::NonZeroU32;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use rightkit_child_process::{AdoptedIdentity, CloseRequest};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostQuitMessage,
    RegisterClassW, MSG, WINDOW_EX_STYLE, WM_CLOSE, WNDCLASSW, WS_OVERLAPPED,
};

const READY: &str = "RIGHTKIT_CLOSE_REQUEST_READY";
const MAIN: &str = "RIGHTKIT_CLOSE_REQUEST_MAIN";
const TARGET_CLOSED: i32 = 7;

unsafe extern "system" fn main_window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CLOSE {
        // SAFETY: takes a plain value.
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    // SAFETY: the arguments are the ones the system passed in.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

unsafe extern "system" fn event_target(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CLOSE {
        std::process::exit(TARGET_CLOSED);
    }
    // SAFETY: the arguments are the ones the system passed in.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn window(class: PCWSTR, proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) {
    let description = WNDCLASSW {
        lpfnWndProc: Some(proc),
        lpszClassName: class,
        ..Default::default()
    };
    // SAFETY: the class name is a static string and the window procedure lives as long as the process.
    unsafe {
        assert_ne!(RegisterClassW(&description), 0);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR::null(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .expect("a hidden window");
    }
}

/// The app under test, run as a child of the tests below; on its own it does nothing.
#[test]
fn app() {
    let Some(ready) = std::env::var_os(READY) else {
        return;
    };
    window(w!("Tao Thread Event Target"), event_target);
    if std::env::var_os(MAIN).is_some() {
        window(w!("RightKit Close Request Main"), main_window);
    }
    std::fs::write(ready, b"").expect("the ready mark");
    let mut msg = MSG::default();
    // SAFETY: `msg` is valid for each call.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

fn start(dir: &Path, main: bool) -> (Child, AdoptedIdentity) {
    let ready = dir.join("ready");
    let mut command = Command::new(std::env::current_exe().expect("this test"));
    command.args(["app", "--exact"]).env(READY, &ready);
    if main {
        command.env(MAIN, "1");
    }
    let mut child = command.spawn().expect("the app");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready.exists() {
        assert!(Instant::now() < deadline, "the app never got ready");
        assert!(
            child.try_wait().expect("the app").is_none(),
            "the app ended early"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = NonZeroU32::new(child.id()).expect("a pid");
    let identity = AdoptedIdentity::capture(pid)
        .expect("readable")
        .expect("running");
    (child, identity)
}

#[test]
fn a_close_request_goes_to_the_main_window_and_not_to_the_event_loops() {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut child, identity) = start(dir.path(), true);
    let asked = identity.request_close().expect("a close request");
    let gone = identity
        .wait_confirmed_gone(Duration::from_secs(10))
        .expect("readable");
    if !gone {
        child.kill().expect("ended");
    }
    let code = child.wait().expect("an exit code").code();
    assert!(gone, "the app did not close");
    assert_eq!(code, Some(0));
    assert!(matches!(asked, CloseRequest::Requested { windows } if windows >= 1));
}

#[test]
fn an_app_with_only_an_event_loop_window_has_no_window_to_ask() {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut child, identity) = start(dir.path(), false);
    let asked = identity.request_close();
    let alive = !identity
        .wait_confirmed_gone(Duration::from_secs(1))
        .expect("readable");
    child.kill().expect("ended");
    child.wait().expect("reaped");
    // A test thread may own a system input window ("Default IME"), which may be asked and stays up.
    assert!(matches!(
        asked.expect("a close request"),
        CloseRequest::NoWindow | CloseRequest::Requested { .. }
    ));
    assert!(alive, "the event loop's window was closed");
}
