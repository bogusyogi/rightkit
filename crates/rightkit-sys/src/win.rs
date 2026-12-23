use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(
        id: *const [u8; 16],
        flags: u32,
        token: isize,
        path: *mut *mut u16,
    ) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(block: *mut c_void);
}

pub fn known_folder(id: &[u8; 16]) -> Option<OsString> {
    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: `id` is a 16-byte GUID that lives through the call; on success the shell returns a
    // NUL-terminated wide string that is ours to free with CoTaskMemFree, which is also required
    // (with a null pointer allowed) on failure.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, 0, &mut raw) };
    let value = if hr >= 0 && !raw.is_null() {
        let mut len = 0usize;
        // SAFETY: the shell returned a NUL-terminated string, so every read up to and including
        // the NUL is inside the allocation.
        while unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: the `len` units before the NUL were just read and are initialised.
        let wide = unsafe { std::slice::from_raw_parts(raw, len) };
        Some(OsString::from_wide(wide))
    } else {
        None
    };
    // SAFETY: `raw` came from SHGetKnownFolderPath (or is null).
    unsafe { CoTaskMemFree(raw.cast()) };
    value
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(callback: unsafe extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
    fn GetClassNameW(window: isize, text: *mut u16, max: i32) -> i32;
    fn IsWindowVisible(window: isize) -> i32;
    fn GetWindowThreadProcessId(window: isize, process: *mut u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, process: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(
        process: *mut c_void,
        flags: u32,
        text: *mut u16,
        size: *mut u32,
    ) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const IMAGE_CAPACITY: usize = 1024;

struct Search<'a> {
    class: Vec<u16>,
    accept: &'a dyn Fn(&Path) -> bool,
    hidden_pid: Option<u32>,
    found: Option<(u32, isize)>,
}

fn image_of(process: u32) -> Option<PathBuf> {
    // SAFETY: OpenProcess takes plain values; a process it cannot open answers null, which is refused below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    if handle.is_null() {
        return None;
    }
    let mut text = [0u16; IMAGE_CAPACITY];
    let mut size = IMAGE_CAPACITY as u32;
    // SAFETY: `handle` is the live handle opened above; `text` holds `size` units and `size` is a live u32.
    let read = unsafe { QueryFullProcessImageNameW(handle, 0, text.as_mut_ptr(), &mut size) };
    // SAFETY: `handle` was opened above and is closed once, here.
    unsafe { CloseHandle(handle) };
    if read == 0 {
        return None;
    }
    let length = (size as usize).min(IMAGE_CAPACITY);
    Some(PathBuf::from(OsString::from_wide(&text[..length])))
}

unsafe extern "system" fn visit(window: isize, lparam: isize) -> i32 {
    // SAFETY: `lparam` is the address of the `Search` that `find_window` passed to EnumWindows; it stays live and is
    // used only on this thread for the whole enumeration.
    let search = unsafe { &mut *(lparam as *mut Search) };
    let mut name = [0u16; 64];
    // SAFETY: `name` holds the 64 units the call is told it may write.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    if length <= 0 || name[..length as usize] != search.class[..] {
        return 1;
    }
    // SAFETY: IsWindowVisible takes a window handle value and answers 0 for one that is gone.
    let visible = unsafe { IsWindowVisible(window) } != 0;
    if visible != search.hidden_pid.is_none() {
        return 1;
    }
    let mut process = 0u32;
    // SAFETY: `process` is a live, writable u32.
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    if process == 0
        || search
            .hidden_pid
            .is_some_and(|expected| process != expected)
    {
        return 1;
    }
    if image_of(process).is_some_and(|image| (search.accept)(&image)) {
        search.found = Some((process, window));
        return 0;
    }
    1
}

pub fn find_window(class: &str, accept_image: &dyn Fn(&Path) -> bool) -> Option<(u32, isize)> {
    search_windows(class, None, accept_image)
}

pub fn find_hidden_window(
    class: &str,
    pid: u32,
    accept_image: &dyn Fn(&Path) -> bool,
) -> Option<(u32, isize)> {
    search_windows(class, Some(pid), accept_image)
}

fn search_windows(
    class: &str,
    hidden_pid: Option<u32>,
    accept_image: &dyn Fn(&Path) -> bool,
) -> Option<(u32, isize)> {
    let mut search = Search {
        class: class.encode_utf16().collect(),
        accept: accept_image,
        hidden_pid,
        found: None,
    };
    // SAFETY: `search` outlives the call and `visit` is the only code that reads the address passed here.
    unsafe { EnumWindows(visit, (&mut search as *mut Search) as isize) };
    search.found
}

#[cfg(test)]
mod tests {
    use super::{find_hidden_window, find_window, image_of, known_folder};
    use std::path::Path;

    // FOLDERID_Windows, {F38BF404-1D43-42F2-9305-67DE0B28FC23}, in the in-memory GUID layout
    // (the first three fields little-endian).
    const WINDOWS_FOLDER: [u8; 16] = [
        0x04, 0xF4, 0x8B, 0xF3, 0x43, 0x1D, 0xF2, 0x42, 0x93, 0x05, 0x67, 0xDE, 0x0B, 0x28, 0xFC,
        0x23,
    ];

    #[test]
    fn known_folder_resolves_the_windows_folder_to_system_root() {
        let path = known_folder(&WINDOWS_FOLDER).expect("the Windows folder resolves");
        let system_root = std::env::var_os("SystemRoot").expect("SystemRoot is set");
        assert_eq!(
            path.to_string_lossy().to_ascii_lowercase(),
            system_root.to_string_lossy().to_ascii_lowercase()
        );
    }

    #[test]
    fn known_folder_refuses_an_id_the_shell_does_not_know() {
        assert_eq!(known_folder(&[0u8; 16]), None);
    }

    #[test]
    fn image_of_names_the_executable_of_this_process() {
        let own = image_of(std::process::id()).expect("this process can be opened");
        let exe = std::env::current_exe().expect("test binary path");
        assert_eq!(
            own.to_string_lossy().to_ascii_lowercase(),
            exe.to_string_lossy().to_ascii_lowercase()
        );
    }

    #[test]
    fn image_of_refuses_pid_zero_and_a_pid_that_does_not_exist() {
        assert_eq!(image_of(0), None);
        assert_eq!(image_of(u32::MAX), None);
    }

    #[test]
    fn find_window_finds_nothing_for_a_class_no_window_has() {
        assert_eq!(
            find_window("RightKitSysF10NoSuchClass", &|_: &Path| true),
            None
        );
    }

    #[test]
    fn find_window_applies_the_image_filter_to_a_real_class() {
        // Shell_TrayWnd exists on an interactive desktop; a filter that refuses every image must
        // leave nothing found, whether or not the window exists.
        assert_eq!(find_window("Shell_TrayWnd", &|_: &Path| false), None);
    }

    #[test]
    fn find_hidden_window_finds_nothing_owned_by_this_process() {
        // Shell_TrayWnd belongs to the shell, never to this test process.
        assert_eq!(
            find_hidden_window("Shell_TrayWnd", std::process::id(), &|_: &Path| true),
            None
        );
    }
}
