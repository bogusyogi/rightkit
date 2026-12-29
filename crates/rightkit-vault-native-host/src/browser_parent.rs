//! Which program started the host: it must be a browser of the family the command line claims.
//!
//! The command line is written by whoever launched the process, so it is checked against the process that did:
//! * macOS: the running parent satisfies a code requirement naming a browser's signing identifier and team.
//! * Windows: the parent's image has a browser's file name and a trusted Authenticode signature by its vendor. Chromium
//!   starts a host through the system `cmd.exe` unless told otherwise, so for that one parent its own parent is checked.
//! * Linux: the parent's image is a root-owned file at a browser's installed path.
//! * Elsewhere every parent is refused.
//!
//! Nothing here reads stdin, and every question that cannot be answered is a refusal.

use std::fmt;

use crate::identity::Browser;

/// Why the parent process was not accepted. Carries no path or process id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParentRefusal(&'static str);

impl fmt::Display for ParentRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "parent_refused: {}", self.0)
    }
}

/// Require that this process was started by a browser of `browser`'s family.
pub(crate) fn verify(browser: Browser) -> Result<(), ParentRefusal> {
    platform::verify(browser)
}

/// macOS: `(signing identifier, team identifier)` of each accepted browser. An unsigned or ad-hoc signed build, a
/// self-built Chromium included, satisfies none.
#[cfg(any(target_os = "macos", test))]
fn mac_identities(browser: Browser) -> &'static [(&'static str, &'static str)] {
    match browser {
        Browser::Chromium => &[
            ("com.google.Chrome", "EQHXZ8M8AV"),
            ("com.google.Chrome.beta", "EQHXZ8M8AV"),
            ("com.google.Chrome.dev", "EQHXZ8M8AV"),
            ("com.google.Chrome.canary", "EQHXZ8M8AV"),
            ("com.brave.Browser", "KL8N8XSYF4"),
            ("com.microsoft.edgemac", "UBF8T346G9"),
            ("company.thebrowser.Browser", "S6N382Y83G"),
            ("com.vivaldi.Vivaldi", "4XF3XNRN6Y"),
            ("com.operasoftware.Opera", "A2P9LX4JPN"),
        ],
        Browser::Firefox => &[
            ("org.mozilla.firefox", "43AQ936H96"),
            ("org.mozilla.firefoxdeveloperedition", "43AQ936H96"),
            ("org.mozilla.nightly", "43AQ936H96"),
        ],
    }
}

#[cfg(any(target_os = "macos", test))]
fn mac_requirement(identifier: &str, team: &str) -> String {
    format!(
        "anchor apple generic and identifier \"{identifier}\" and certificate leaf[subject.OU] = \"{team}\""
    )
}

/// Windows: the Authenticode common name a browser image of this file name must be signed with.
#[cfg(any(windows, test))]
fn windows_publisher(browser: Browser, file_name: &str) -> Option<&'static str> {
    let name = file_name.to_ascii_lowercase();
    match (browser, name.as_str()) {
        (Browser::Chromium, "chrome.exe") => Some("Google LLC"),
        (Browser::Chromium, "msedge.exe") => Some("Microsoft Corporation"),
        (Browser::Chromium, "brave.exe") => Some("Brave Software, Inc."),
        (Browser::Chromium, "arc.exe") => Some("The Browser Company of New York Inc."),
        (Browser::Chromium, "vivaldi.exe") => Some("Vivaldi Technologies AS"),
        (Browser::Chromium, "opera.exe") => Some("Opera Norway AS"),
        (Browser::Firefox, "firefox.exe") => Some("Mozilla Corporation"),
        _ => None,
    }
}

/// Windows: the product names the signed version resource of a browser image of this file name may carry.
#[cfg(any(windows, test))]
fn windows_products(file_name: &str) -> &'static [&'static str] {
    match file_name.to_ascii_lowercase().as_str() {
        "chrome.exe" => &["Google Chrome"],
        "msedge.exe" => &["Microsoft Edge"],
        "brave.exe" => &["Brave Browser"],
        "arc.exe" => &["Arc"],
        "vivaldi.exe" => &["Vivaldi"],
        "opera.exe" => &["Opera Internet Browser", "Opera GX Internet Browser"],
        "firefox.exe" => &["Firefox"],
        _ => &[],
    }
}

/// Windows: whether the signed version resource says the file is the browser its name says. A vendor signs more than
/// browsers, and any of those files can be renamed.
#[cfg(any(windows, test))]
fn windows_identity(file_name: &str, product: &str, original_name: &str) -> bool {
    windows_products(file_name).contains(&product) && original_name.eq_ignore_ascii_case(file_name)
}

/// Linux: whether `path`, the parent's resolved image, is where a browser of this family is installed.
#[cfg(any(target_os = "linux", test))]
fn linux_browser_path(browser: Browser, path: &str) -> bool {
    let installed: &[&str] = match browser {
        Browser::Chromium => &[
            "/opt/google/chrome/chrome",
            "/opt/google/chrome-beta/chrome",
            "/opt/google/chrome-unstable/chrome",
            "/usr/lib/chromium/chromium",
            "/usr/lib/chromium-browser/chromium-browser",
            "/usr/lib64/chromium-browser/chromium-browser",
            "/opt/brave.com/brave/brave",
            "/opt/microsoft/msedge/msedge",
            "/opt/vivaldi/vivaldi-bin",
            "/usr/lib/x86_64-linux-gnu/opera/opera",
        ],
        Browser::Firefox => &[
            "/usr/lib/firefox/firefox",
            "/usr/lib64/firefox/firefox",
            "/usr/lib/firefox-esr/firefox-esr",
            "/opt/firefox/firefox",
        ],
    };
    // A snap is a read-only image under a numbered revision.
    let (snap, inside) = match browser {
        Browser::Chromium => ("/snap/chromium/", "/usr/lib/chromium-browser/chrome"),
        Browser::Firefox => ("/snap/firefox/", "/usr/lib/firefox/firefox"),
    };
    installed.contains(&path)
        || path
            .strip_prefix(snap)
            .and_then(|rest| rest.strip_suffix(inside))
            .is_some_and(|revision| {
                !revision.is_empty() && revision.bytes().all(|b| b.is_ascii_digit())
            })
}

#[cfg(target_os = "macos")]
mod platform {
    use std::os::unix::process::parent_id;

    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };

    use super::{mac_identities, mac_requirement, Browser, ParentRefusal};

    pub(super) fn verify(browser: Browser) -> Result<(), ParentRefusal> {
        let parent = parent_id();
        let pid = i32::try_from(parent)
            .ok()
            .filter(|pid| *pid > 1)
            .ok_or(ParentRefusal("the parent process is gone"))?;
        let mut attributes = GuestAttributes::new();
        attributes.set_pid(pid);
        let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)
            .map_err(|_| ParentRefusal("the parent's code signature could not be read"))?;
        let signed = mac_identities(browser).iter().any(|(identifier, team)| {
            mac_requirement(identifier, team)
                .parse::<SecRequirement>()
                .is_ok_and(|requirement| code.check_validity(Flags::NONE, &requirement).is_ok())
        });
        if !signed {
            return Err(ParentRefusal("the parent is not a signed browser"));
        }
        // Still the same parent: the pid that was checked did not belong to anyone else meanwhile.
        if parent_id() != parent {
            return Err(ParentRefusal("the parent process is gone"));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::parent_id;

    use super::{linux_browser_path, Browser, ParentRefusal};

    pub(super) fn verify(browser: Browser) -> Result<(), ParentRefusal> {
        let parent = parent_id();
        let link = format!("/proc/{parent}/exe");
        let unreadable = ParentRefusal("the parent's image could not be read");
        let path = std::fs::read_link(&link).map_err(|_| unreadable)?;
        if !path
            .to_str()
            .is_some_and(|path| linux_browser_path(browser, path))
        {
            return Err(ParentRefusal("the parent is not an installed browser"));
        }
        // Followed through the link, so this is the running image, not whatever is at the path now.
        if std::fs::metadata(&link).map_err(|_| unreadable)?.uid() != 0 {
            return Err(ParentRefusal(
                "the parent's image is not owned by the system",
            ));
        }
        if parent_id() != parent {
            return Err(ParentRefusal("the parent process is gone"));
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoExW, GetFileVersionInfoSizeExW, VerQueryValueW, FILE_SHARE_READ,
        FILE_VER_GET_NEUTRAL,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    use super::{windows_identity, windows_publisher, Browser, ParentRefusal};

    const GONE: ParentRefusal = ParentRefusal("the parent process is gone");

    /// An ancestor held open, so its pid cannot be given to another process while it is being checked.
    struct Ancestor {
        pid: u32,
        created: u64,
        image: PathBuf,
        _held: OwnedHandle,
    }

    pub(super) fn verify(browser: Browser) -> Result<(), ParentRefusal> {
        let own = std::process::id();
        let started = open(own)?.created;
        let mut parent = parent_of(own, started)?;
        // Held until the check ends, like the browser behind it.
        let _launcher;
        if browser == Browser::Chromium && is_system_cmd(&parent.image) {
            let behind = parent_of(parent.pid, parent.created)?;
            _launcher = std::mem::replace(&mut parent, behind);
        }
        let not_a_browser = ParentRefusal("the parent is not a browser");
        let name = parent
            .image
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(not_a_browser)?;
        let publisher = windows_publisher(browser, name).ok_or(not_a_browser)?;
        // Held without write or delete sharing until the check ends, so the file that is verified cannot be changed,
        // renamed or replaced between the questions asked of it.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&parent.image)
            .map_err(|_| ParentRefusal("the parent's image could not be held"))?;
        // Asked again now that the path is held: it may have been renamed before that.
        if open(parent.pid)?.image != parent.image {
            return Err(GONE);
        }
        rightkit_daemon::verify_held_authenticode(&held, Some(publisher))
            .map_err(|_| ParentRefusal("the parent is not signed by its browser vendor"))?;
        let (product, original_name) = version_names(&parent.image).ok_or(ParentRefusal(
            "the parent's version resource could not be read",
        ))?;
        if !windows_identity(name, &product, &original_name) {
            return Err(not_a_browser);
        }
        Ok(())
    }

    /// `ProductName` and `OriginalFilename` of the image's own version resource. `FILE_VER_GET_NEUTRAL` keeps a
    /// language file beside the image, which its signature does not cover, out of the answer.
    fn version_names(image: &Path) -> Option<(String, String)> {
        let wide = |text: &std::ffi::OsStr| text.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
        let path = wide(image.as_os_str());
        // SAFETY: the path is NUL terminated; the block is as long as the size query says and aligned for the
        // structure; each value pointer is read only within the length returned with it, while the block lives.
        unsafe {
            let mut unused = 0u32;
            let size = GetFileVersionInfoSizeExW(FILE_VER_GET_NEUTRAL, path.as_ptr(), &mut unused);
            if size == 0 {
                return None;
            }
            let mut block = vec![0u32; (size as usize).div_ceil(4)];
            if GetFileVersionInfoExW(
                FILE_VER_GET_NEUTRAL,
                path.as_ptr(),
                0,
                size,
                block.as_mut_ptr().cast(),
            ) == 0
            {
                return None;
            }
            let query = |key: &str| {
                let key = wide(key.as_ref());
                let mut value = std::ptr::null_mut();
                let mut length = 0u32;
                let found =
                    VerQueryValueW(block.as_ptr().cast(), key.as_ptr(), &mut value, &mut length)
                        != 0;
                (found && !value.is_null() && length > 0).then_some((value, length as usize))
            };
            // The first language and code page pair; its length is in bytes, a string's in characters.
            let (pair, bytes) = query("\\VarFileInfo\\Translation")?;
            if bytes < 4 {
                return None;
            }
            let pair = std::slice::from_raw_parts(pair.cast::<u16>(), 2);
            let string = |name: &str| {
                let key = format!("\\StringFileInfo\\{:04x}{:04x}\\{name}", pair[0], pair[1]);
                let (value, length) = query(&key)?;
                let text = std::slice::from_raw_parts(value.cast::<u16>(), length);
                let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
                String::from_utf16(&text[..end]).ok()
            };
            Some((string("ProductName")?, string("OriginalFilename")?))
        }
    }

    /// The process that started `child`. One created after its child has taken over a dead parent's pid.
    fn parent_of(child: u32, child_created: u64) -> Result<Ancestor, ParentRefusal> {
        let parent = open(parent_pid(child)?)?;
        if parent.created > child_created {
            return Err(GONE);
        }
        Ok(parent)
    }

    fn parent_pid(child: u32) -> Result<u32, ParentRefusal> {
        // SAFETY: the snapshot handle is owned from the moment it is known to be valid, and `entry` is a zeroed
        // plain structure with its size set, as the walk functions require.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(GONE);
            }
            let snapshot = OwnedHandle::from_raw_handle(snapshot);
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
            while more != 0 {
                if entry.th32ProcessID == child {
                    return Ok(entry.th32ParentProcessID);
                }
                more = Process32NextW(snapshot.as_raw_handle(), &mut entry);
            }
        }
        Err(GONE)
    }

    fn open(pid: u32) -> Result<Ancestor, ParentRefusal> {
        // SAFETY: the handle is owned as soon as it is non-null; every out pointer is a local of the right type and
        // the image buffer's length goes with it.
        unsafe {
            let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if raw.is_null() {
                return Err(GONE);
            }
            let held = OwnedHandle::from_raw_handle(raw);
            let zero = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
            if GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user) == 0 {
                return Err(GONE);
            }
            let mut buffer = vec![0u16; 32_768];
            let mut length = buffer.len() as u32;
            if QueryFullProcessImageNameW(raw, 0, buffer.as_mut_ptr(), &mut length) == 0 {
                return Err(GONE);
            }
            Ok(Ancestor {
                pid,
                created: (u64::from(created.dwHighDateTime) << 32)
                    | u64::from(created.dwLowDateTime),
                image: PathBuf::from(OsString::from_wide(&buffer[..length as usize])),
                _held: held,
            })
        }
    }

    /// The system's own `cmd.exe`, by full path: `COMSPEC` and the file name alone say nothing.
    fn is_system_cmd(image: &std::path::Path) -> bool {
        let mut buffer = [0u16; 260];
        // SAFETY: the buffer's length goes with it.
        let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
        let Some(folder) = buffer.get(..length as usize).filter(|f| !f.is_empty()) else {
            return false;
        };
        let cmd = PathBuf::from(OsString::from_wide(folder)).join("cmd.exe");
        image.as_os_str().eq_ignore_ascii_case(cmd.as_os_str())
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    use super::{Browser, ParentRefusal};

    pub(super) fn verify(_browser: Browser) -> Result<(), ParentRefusal> {
        Err(ParentRefusal(
            "parent processes are not checked on this platform",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        linux_browser_path, mac_identities, mac_requirement, verify, windows_identity,
        windows_publisher, Browser,
    };

    /// The real check on this machine: a test runner is not a browser, whichever family is claimed.
    #[test]
    fn a_test_runner_parent_is_refused() {
        for browser in [Browser::Chromium, Browser::Firefox] {
            let refused = verify(browser).err().map(|e| e.to_string());
            assert!(
                refused
                    .as_deref()
                    .is_some_and(|e| e.starts_with("parent_refused: ")),
                "{browser:?}: {refused:?}"
            );
        }
    }

    #[test]
    fn a_windows_parent_must_be_a_browser_of_the_claimed_family() {
        assert_eq!(
            windows_publisher(Browser::Chromium, "Chrome.exe"),
            Some("Google LLC")
        );
        assert_eq!(
            windows_publisher(Browser::Firefox, "firefox.exe"),
            Some("Mozilla Corporation")
        );
        for (browser, name) in [
            (Browser::Firefox, "chrome.exe"),
            (Browser::Chromium, "firefox.exe"),
            (Browser::Chromium, "cmd.exe"),
            (Browser::Chromium, "powershell.exe"),
            (Browser::Firefox, "python.exe"),
        ] {
            assert_eq!(windows_publisher(browser, name), None, "{name}");
        }
    }

    #[test]
    fn a_renamed_vendor_binary_is_not_the_browser() {
        assert!(windows_identity(
            "MSEDGE.EXE",
            "Microsoft Edge",
            "msedge.exe"
        ));
        for (product, original_name) in [
            ("Microsoft\u{ae} Build Tools\u{ae}", "MSBuild.exe"),
            ("Microsoft Edge", "msedge_proxy.exe"),
            ("Microsoft Edge WebView2", "msedgewebview2.exe"),
            ("Microsoft Edge", ""),
        ] {
            assert!(
                !windows_identity("msedge.exe", product, original_name),
                "{product} {original_name}"
            );
        }
    }

    #[test]
    fn a_mac_parent_is_named_by_identifier_and_team() {
        assert_eq!(
            mac_requirement("org.mozilla.firefox", "43AQ936H96"),
            "anchor apple generic and identifier \"org.mozilla.firefox\" \
             and certificate leaf[subject.OU] = \"43AQ936H96\""
        );
        let firefox = mac_identities(Browser::Firefox);
        assert!(mac_identities(Browser::Chromium)
            .iter()
            .all(|identity| !firefox.contains(identity)));
    }

    #[test]
    fn a_linux_parent_must_be_at_an_installed_browser_path() {
        for (browser, path) in [
            (Browser::Chromium, "/opt/google/chrome/chrome"),
            (Browser::Firefox, "/usr/lib/firefox/firefox"),
            (
                Browser::Firefox,
                "/snap/firefox/4173/usr/lib/firefox/firefox",
            ),
        ] {
            assert!(linux_browser_path(browser, path), "{path}");
        }
        for (browser, path) in [
            (Browser::Firefox, "/opt/google/chrome/chrome"),
            (Browser::Chromium, "/usr/bin/bash"),
            (Browser::Chromium, "/tmp/chrome"),
            (Browser::Firefox, "/snap/firefox/x/usr/lib/firefox/firefox"),
            (
                Browser::Firefox,
                "/home/u/snap/firefox/1/usr/lib/firefox/firefox",
            ),
        ] {
            assert!(!linux_browser_path(browser, path), "{path}");
        }
    }
}
