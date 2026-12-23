//! Native evidence for the concealed clipboard (orthic#88, RP-C87): runs against the real OS
//! clipboard on the macOS and Windows CI hosts, unconditionally. Disposable test data only.
//! One test function: the clipboard is a single process-wide resource, so the steps run in order.
#![cfg(any(target_os = "macos", windows))]

use rightkit_clipboard::{
    clear_if_matches, concealed_content, formats, read, write, write_concealed, Board,
    ClipboardContent,
};

#[test]
fn concealed_write_markers_clear_if_unchanged_and_newer_content_survives() {
    let board = Board::General;
    let secret = "rightkit-clipboard-native-test-secret-0001";
    let newer = "rightkit-clipboard-native-test-newer-0002";

    // 1. Write a concealed secret and read it back, with the markers present on the real clipboard.
    write_concealed(&board, secret).expect("write_concealed");
    let back = read(&board).expect("read after write_concealed");
    assert_eq!(back.text.as_deref(), Some(secret), "text read back");
    let present = formats(&board).expect("formats after write_concealed");
    let expected: Vec<String> = concealed_content(secret).custom.keys().cloned().collect();
    assert!(
        !expected.is_empty(),
        "this host defines concealment markers"
    );
    for marker in &expected {
        assert!(
            present.iter().any(|f| f.eq_ignore_ascii_case(marker)),
            "marker {marker} missing from {present:?}"
        );
    }
    eprintln!("native test: markers present {expected:?} in formats {present:?}");

    // 2. Clear-if-unchanged on unchanged content clears it.
    assert!(
        clear_if_matches(&board, secret).expect("clear unchanged"),
        "unchanged content must be cleared"
    );
    let after = read(&board).expect("read after clear");
    assert!(
        after.text.as_deref().unwrap_or("").is_empty(),
        "text must be gone after a successful clear, got {:?}",
        after.text
    );
    eprintln!("native test: unchanged secret cleared");

    // 3. Newer content written after the secret survives a later clear-if-unchanged.
    write_concealed(&board, secret).expect("write_concealed again");
    write(
        &board,
        &ClipboardContent {
            text: Some(newer.to_owned()),
            ..ClipboardContent::default()
        },
    )
    .expect("write newer content");
    assert!(
        !clear_if_matches(&board, secret).expect("clear after newer write"),
        "a changed clipboard must not be cleared"
    );
    let kept = read(&board).expect("read newer content");
    assert_eq!(kept.text.as_deref(), Some(newer), "newer content survives");
    eprintln!("native test: newer content preserved");

    // Leave the disposable host clipboard empty.
    let _ = clear_if_matches(&board, newer);

    // Runs inside this test because the clipboard cannot be shared between parallel tests.
    #[cfg(windows)]
    windows_backend::owner_window_open_close_and_custom_format();
}

/// The Windows backend's `unsafe` blocks, observed from outside the crate through Win32: the owner
/// window is gone after each call, the clipboard is closed on success and error paths, and an
/// app-defined format reads back.
#[cfg(windows)]
mod windows_backend {
    use std::sync::mpsc;
    use std::time::Duration;

    use rightkit_clipboard::{
        clear_if_matches, formats, platform_snapshot, read, write, Board, ClipboardContent,
        ClipboardOptions,
    };
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, GetClipboardOwner, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    fn message_window() -> HWND {
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR::null(),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .expect("create a message-only window")
    }

    fn is_ours(window: HWND) -> bool {
        let mut process = 0u32;
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        process == std::process::id()
    }

    /// Message-only `STATIC` windows this process still holds.
    fn message_windows() -> usize {
        let mut count = 0;
        let mut after = None;
        while let Ok(window) =
            unsafe { FindWindowExW(Some(HWND_MESSAGE), after, w!("STATIC"), PCWSTR::null()) }
        {
            count += usize::from(is_ours(window));
            after = Some(window);
        }
        count
    }

    /// Open the clipboard for `window`, waiting out other processes that hold it briefly.
    fn open(window: HWND) {
        for _ in 0..50 {
            if unsafe { OpenClipboard(Some(window)) }.is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the clipboard stayed open: a call did not close it");
    }

    /// The last call closed the clipboard and destroyed its owner window.
    fn assert_released(windows_before: usize, step: &str) {
        // Another thread with its own window cannot open a clipboard this process still holds.
        std::thread::spawn(|| {
            let window = message_window();
            open(window);
            unsafe { CloseClipboard() }.expect("close the probe");
            unsafe { DestroyWindow(window) }.expect("destroy the probe window");
        })
        .join()
        .unwrap_or_else(|_| panic!("{step}: clipboard not closed"));
        assert_eq!(message_windows(), windows_before, "{step}: window leaked");
        let owned_by_us = unsafe { GetClipboardOwner() }.is_ok_and(is_ours);
        assert!(!owned_by_us, "{step}: owner window survived");
    }

    fn raw_format(name: &str) -> Vec<u8> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let format = unsafe { RegisterClipboardFormatW(PCWSTR(wide.as_ptr())) };
        assert_ne!(format, 0, "register {name}");
        let window = message_window();
        open(window);
        let bytes = unsafe {
            let handle = GetClipboardData(format).expect("custom format on the clipboard");
            let global = HGLOBAL(handle.0);
            let size = GlobalSize(global);
            let pointer = GlobalLock(global) as *const u8;
            assert!(!pointer.is_null(), "lock the custom format");
            let bytes = std::slice::from_raw_parts(pointer, size).to_vec();
            let _ = GlobalUnlock(global);
            bytes
        };
        unsafe { CloseClipboard() }.expect("close after raw read");
        unsafe { DestroyWindow(window) }.expect("destroy the reader window");
        bytes
    }

    pub fn owner_window_open_close_and_custom_format() {
        let board = Board::General;
        let before = message_windows();
        let text = "rightkit-clipboard-native-test-windows-0003";
        let name = "rightkit-clipboard-native-test-format";
        let payload = vec![1u8, 2, 0, 3, 255];
        let mut content = ClipboardContent {
            text: Some(text.to_owned()),
            ..ClipboardContent::default()
        };
        content.custom.insert(name.to_owned(), payload.clone());

        write(&board, &content).expect("write with a custom format");
        assert_released(before, "write");
        // `GlobalSize` may round the allocation up, so compare the written prefix.
        assert!(
            raw_format(name).starts_with(&payload),
            "custom format bytes"
        );

        assert_eq!(read(&board).expect("read").text.as_deref(), Some(text));
        assert_released(before, "read");
        assert!(formats(&board).expect("formats").iter().any(|f| f == name));
        assert_released(before, "formats");
        platform_snapshot(&board, &std::env::temp_dir(), &ClipboardOptions::default())
            .expect("snapshot");
        assert_released(before, "snapshot");
        assert!(!clear_if_matches(&board, "something else").expect("refused clear"));
        assert_released(before, "refused clear");

        // Error before the clipboard is opened: a format name too long to register.
        let mut unregistrable = ClipboardContent::default();
        unregistrable.custom.insert("x".repeat(300), vec![0]);
        write(&board, &unregistrable).expect_err("an unregistrable format must fail");
        assert_released(before, "failed registration");
        assert_eq!(read(&board).expect("read").text.as_deref(), Some(text));

        // Error after the owner window exists: another window holds the clipboard.
        let (held, is_held) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let window = message_window();
            open(window);
            held.send(()).expect("report the hold");
            let _ = released.recv();
            unsafe { CloseClipboard() }.expect("release the hold");
            unsafe { DestroyWindow(window) }.expect("destroy the holder window");
        });
        is_held.recv().expect("clipboard held");
        let busy_write = write(&board, &content);
        let busy_read = read(&board);
        let windows_while_held = message_windows();
        release.send(()).expect("release");
        holder.join().expect("holder thread");
        busy_write.expect_err("write while held");
        busy_read.expect_err("read while held");
        assert_eq!(
            windows_while_held,
            before + 1,
            "only the holder's window may remain after a busy write"
        );
        assert_released(before, "busy clipboard");

        assert!(clear_if_matches(&board, text).expect("clear"));
        assert_released(before, "clear");
        eprintln!("native test: owner window, open/close and custom format verified");
    }
}
