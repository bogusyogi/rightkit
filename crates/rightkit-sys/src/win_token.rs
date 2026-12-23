use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, GetNamedPipeServerSessionId};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, PWSTR};

pub fn process_elevated() -> bool {
    // SAFETY: the token handle is opened for this process, read once, and closed before return;
    // the buffer is one TOKEN_ELEVATION, and the length passed is its size.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        drop(CloseHandle(token));
        read.is_ok() && elevation.TokenIsElevated != 0
    }
}

fn user_sid_of(process: HANDLE) -> Option<String> {
    // SAFETY: `process` is a live handle (see above); the token is opened, read and closed here;
    // the buffer is sized by the first GetTokenInformation call, in u64 units so the TOKEN_USER
    // read is aligned; the SID string Windows allocates is freed with LocalFree after it is copied.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut needed = 0u32;
        drop(GetTokenInformation(token, TokenUser, None, 0, &mut needed));
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        );
        drop(CloseHandle(token));
        read.ok()?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}

pub struct PipeServer {
    pub session: u32,
    pub image: Option<String>,
    pub user_sid: Option<String>,
}

pub fn pipe_server(pipe: &File) -> Option<PipeServer> {
    let handle = HANDLE(pipe.as_raw_handle());
    let mut pid = 0u32;
    let mut session = u32::MAX;
    // SAFETY: `handle` is the live pipe handle borrowed from `pipe` for this call; both
    // out-pointers are valid u32s.
    let known = unsafe {
        GetNamedPipeServerProcessId(handle, &mut pid).is_ok()
            && GetNamedPipeServerSessionId(handle, &mut session).is_ok()
    };
    if !known || session != 0 {
        return None;
    }
    // SAFETY: plain query-only open of a process by id; the handle is closed below.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return None;
    };
    let mut buffer = vec![0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: `process` is the live handle just opened; the buffer holds `length` u16 units.
    let named = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .is_ok();
    let user_sid = user_sid_of(process);
    // SAFETY: `process` is the handle opened above, closed exactly once.
    drop(unsafe { CloseHandle(process) });
    let image = if named {
        buffer.get(..length as usize).map(String::from_utf16_lossy)
    } else {
        None
    };
    Some(PipeServer {
        session,
        image,
        user_sid,
    })
}

pub fn run_elevated_hidden(exe: &Path, arguments: &str) -> bool {
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let args: Vec<u16> = arguments.encode_utf16().chain(Some(0)).collect();
    let verb: Vec<u16> = "runas".encode_utf16().chain(Some(0)).collect();
    // SAFETY: the three wide strings are NUL-terminated and outlive the call; no window handle or
    // working directory is passed.
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        )
    };
    (result.0 as isize) > 32
}
