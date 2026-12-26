//! Browser helpers the shell owns: visible sign-in launch plus auth cookie
//! import into the sign-in profile through `rightkit-browser`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
#[cfg(windows)]
use std::time::Duration;

use rightkit_browser::cookies::{parse_netscape, NetscapeCookie};
use rightkit_browser::{BrowserSession, LaunchOptions};
use rightkit_child_process::OwnedCommand;
#[cfg(windows)]
use rightkit_child_process::{sweep_matching, MatchSweepOptions, ProcessQuery};

pub fn default_browser_executable() -> Option<PathBuf> {
    if let Some(path) = system_browser_candidates()
        .into_iter()
        .find(|path| path.exists())
    {
        return Some(path);
    }
    None
}

/// yt-dlp `--cookies-from-browser` keyword for the browser at `exe`. Selects the
/// cookie-decryption scheme (Keychain service name on macOS; DPAPI on Windows,
/// where all Chromium browsers share it). Defaults to `chrome`.
pub fn browser_cookie_keyword(exe: &Path) -> &'static str {
    let name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.contains("msedge") || name.contains("microsoft edge") {
        "edge"
    } else if name.contains("brave") {
        "brave"
    } else if name.contains("chromium") {
        "chromium"
    } else {
        "chrome"
    }
}

/// Launch the headed sign-in browser and return the child process. The caller
/// watches the child's exit — with a dedicated `--user-data-dir` (and any prior
/// browser on it closed first) the spawned process owns the window, so its exit
/// reliably means "the user closed the sign-in window", the signal used to
/// auto-continue the job.
pub fn open_profile_browser(
    url: &str,
    profile_dir: &Path,
) -> Result<rightkit_child_process::OwnedChild, String> {
    std::fs::create_dir_all(profile_dir).map_err(|e| e.to_string())?;
    // Close any existing browser bound to this profile so the process we spawn
    // becomes the owner (otherwise Chrome hands off to the running instance and
    // our child exits immediately, firing the auto-continue before sign-in).
    #[cfg(windows)]
    close_profile_browser_processes(profile_dir);
    let browser = default_browser_executable().ok_or_else(|| {
        rightkit_ingest_protocol::host::host()
            .text
            .no_sign_in_browser
            .to_string()
    })?;
    // Record which browser created this profile so the engine passes the matching
    // `--cookies-from-browser <kind>:` keyword (the decryption scheme differs by
    // browser on macOS).
    let _ = std::fs::write(
        profile_dir.join(rightkit_ingest_protocol::host::host().browser_marker),
        browser_cookie_keyword(&browser),
    );
    // Owned child: the browser's window stays visible, and the process ends with
    // the app instead of orphaning.
    let mut owned = OwnedCommand::new(browser);
    owned
        .command_mut()
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        // A fresh profile otherwise opens Chrome's first-run / "Sign in to
        // Chrome" page, which swallows the navigation so the user never reaches
        // the platform login (no session cookie is written).
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--new-window")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    owned
        .spawn()
        .map_err(|e| format!("launch sign-in browser: {e}"))
}

/// Cookies parsed from a Netscape `cookies.txt`, limited to `domain` and its subdomains.
fn netscape_cookies(text: &str, domain: &str) -> Result<Vec<NetscapeCookie>, String> {
    let want = domain.trim_start_matches('.').to_ascii_lowercase();
    let subdomain = format!(".{want}");
    Ok(parse_netscape(text)
        .map_err(|e| format!("read cookies: {e}"))?
        .into_iter()
        .filter(|c| c.domain == want || c.domain.ends_with(&subdomain))
        .collect())
}

/// Write the Netscape cookies in `cookie_file` for `domain` into the persistent sign-in
/// profile at `profile_dir`: launch a headless rightkit-browser session on that profile
/// and set them with the owner's `import_cookies`. The session uses the same system browser
/// that created the profile, so the cookie store stays readable by it.
pub fn import_cookies_to_profile(
    profile_dir: &Path,
    cookie_file: &Path,
    domain: &str,
) -> Result<(), String> {
    std::fs::create_dir_all(profile_dir).map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(cookie_file).map_err(|e| format!("read cookies: {e}"))?;
    let cookies = netscape_cookies(&text, domain)?;
    if cookies.is_empty() {
        return Err(crate::text()
            .accounts
            .no_site_cookies
            .replace("{site}", domain));
    }
    let root = profile_dir
        .parent()
        .ok_or_else(|| "auth profile has no parent folder".to_string())?
        .to_path_buf();
    let name = profile_dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "auth profile has no name".to_string())?
        .to_string();
    // A visible sign-in browser still holding the profile would block the launch.
    #[cfg(windows)]
    close_profile_browser_processes(profile_dir);
    let mut options = LaunchOptions::default()
        .named_profile(root, name)
        .system_chrome();
    if let Some(exe) = default_browser_executable() {
        options.chrome_path = Some(exe);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("start cookie import runtime: {e}"))?;
    runtime.block_on(async move {
        let session = BrowserSession::launch(options)
            .await
            .map_err(|e| format!("launch cookie import browser: {e}"))?;
        let result = async {
            let page = session
                .new_page("about:blank")
                .await
                .map_err(|e| format!("open cookie import page: {e}"))?;
            page.import_cookies(&cookies)
                .await
                .map(|_| ())
                .map_err(|e| format!("set cookies: {e}"))
        }
        .await;
        session.shutdown().await;
        result
    })
}

/// Candidate executable paths for one browser family, most-preferred first.
/// Single source of truth shared by the sign-in launcher
/// (`system_browser_candidates`) and the manual "open in browser" cookie-import
/// path (`commands.rs::resolve_browser_executable`). Recognized kinds:
/// `chrome`, `edge`, `brave`, `chromium`, `firefox`.
#[cfg(windows)]
pub(crate) fn browser_kind_candidates(kind: &str) -> Vec<PathBuf> {
    let join = |var: &str, fallback: &str, parts: &[&str]| -> PathBuf {
        let mut p = std::env::var(var)
            .ok()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(fallback));
        for part in parts {
            p.push(part);
        }
        p
    };
    let mut out = Vec::new();
    match kind {
        "chrome" => {
            out.push(join(
                "PROGRAMFILES",
                r"C:\Program Files",
                &["Google", "Chrome", "Application", "chrome.exe"],
            ));
            out.push(join(
                "PROGRAMFILES(X86)",
                r"C:\Program Files (x86)",
                &["Google", "Chrome", "Application", "chrome.exe"],
            ));
            if let Some(path) = std::env::var("LOCALAPPDATA").ok().map(|root| {
                let mut p = PathBuf::from(root);
                p.extend(["Google", "Chrome", "Application", "chrome.exe"]);
                p
            }) {
                out.push(path);
            }
        }
        "edge" => {
            out.push(join(
                "PROGRAMFILES",
                r"C:\Program Files",
                &["Microsoft", "Edge", "Application", "msedge.exe"],
            ));
            out.push(join(
                "PROGRAMFILES(X86)",
                r"C:\Program Files (x86)",
                &["Microsoft", "Edge", "Application", "msedge.exe"],
            ));
        }
        "brave" => {
            out.push(join(
                "PROGRAMFILES",
                r"C:\Program Files",
                &["BraveSoftware", "Brave-Browser", "Application", "brave.exe"],
            ));
            if let Some(path) = std::env::var("LOCALAPPDATA").ok().map(|root| {
                let mut p = PathBuf::from(root);
                p.extend(["BraveSoftware", "Brave-Browser", "Application", "brave.exe"]);
                p
            }) {
                out.push(path);
            }
        }
        "firefox" => {
            out.push(join(
                "PROGRAMFILES",
                r"C:\Program Files",
                &["Mozilla Firefox", "firefox.exe"],
            ));
            out.push(join(
                "PROGRAMFILES(X86)",
                r"C:\Program Files (x86)",
                &["Mozilla Firefox", "firefox.exe"],
            ));
        }
        // No standard Windows Chromium install path.
        _ => {}
    }
    out
}

#[cfg(target_os = "macos")]
pub(crate) fn browser_kind_candidates(kind: &str) -> Vec<PathBuf> {
    let app = match kind {
        "chrome" => "Google Chrome",
        "edge" => "Microsoft Edge",
        "brave" => "Brave Browser",
        "chromium" => "Chromium",
        "firefox" => "Firefox",
        _ => return Vec::new(),
    };
    vec![PathBuf::from(format!(
        "/Applications/{app}.app/Contents/MacOS/{app}"
    ))]
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn browser_kind_candidates(kind: &str) -> Vec<PathBuf> {
    let bin = match kind {
        "chrome" => "google-chrome",
        "edge" => "microsoft-edge",
        "brave" => "brave-browser",
        "chromium" => "chromium",
        "firefox" => "firefox",
        _ => return Vec::new(),
    };
    find_on_path(bin, std::env::var_os("PATH").as_deref())
        .into_iter()
        .collect()
}
/// First file named `bin` in the `PATH` directories, as a full path that `exists()`.
#[cfg(all(unix, not(target_os = "macos")))]
fn find_on_path(bin: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .map(|dir| dir.join(bin))
        .find(|candidate| candidate.is_file())
}

// Chromium-family browsers only, Chrome first so the auth profile is Chrome when
// available — keeping the yt-dlp `--cookies-from-browser chrome:<dir>` keyword
// correct in the common case. Safari is intentionally absent: it is not Chromium
// and uses neither the profile layout nor the cookie-decryption scheme these
// paths expect. Firefox is excluded here (it is a manual cookie-import source,
// not a sign-in/cookies-from-browser target).
fn system_browser_candidates() -> Vec<PathBuf> {
    ["chrome", "edge", "brave", "chromium"]
        .into_iter()
        .flat_map(browser_kind_candidates)
        .collect()
}

/// Sweep every process `query` matches. Failures are ignored: the sweep is a
/// best-effort cleanup before a fresh launch, and an unmatched query is fine.
#[cfg(windows)]
fn sweep_processes(query: &ProcessQuery) {
    let _ = sweep_matching(
        query,
        &MatchSweepOptions::new().grace(Duration::from_millis(500)),
    );
}

/// Queries for browser processes bound to `profile_dir` (Chrome and Edge). The
/// profile path is the needle, so only browsers started on that profile match.
#[cfg(windows)]
fn profile_browser_queries(profile_dir: &Path) -> Vec<ProcessQuery> {
    let needle = profile_dir.to_string_lossy().replace('/', "\\");
    if needle.trim().is_empty() {
        return Vec::new();
    }
    ["chrome.exe", "msedge.exe"]
        .into_iter()
        .map(|exe| {
            ProcessQuery::new()
                .arg_containing(exe)
                .arg_containing(needle.clone())
        })
        .collect()
}

#[cfg(windows)]
pub fn close_profile_browser_processes(profile_dir: &Path) {
    let queries = profile_browser_queries(profile_dir);
    if queries.is_empty() {
        return;
    }
    for query in &queries {
        sweep_processes(query);
    }
    // Gives the ended processes time to let go of the profile files.
    std::thread::park_timeout(Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netscape_cookies_keep_only_the_domain_and_map_fields() {
        let text = "# Netscape HTTP Cookie File\n\
#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t1893456000\tsessionid\tabc\n\
www.instagram.com\tFALSE\t/p\tFALSE\t0\tcsrftoken\txyz\n\
.example.com\tTRUE\t/\tFALSE\t0\tother\tno\n\
.notinstagram.com\tTRUE\t/\tFALSE\t0\tfake\tno\n";
        let cookies = netscape_cookies(text, "instagram.com").unwrap();
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0].name, "sessionid");
        assert_eq!(cookies[0].domain, "instagram.com");
        assert!(cookies[0].include_subdomains);
        assert!(cookies[0].http_only);
        assert!(cookies[0].secure);
        assert_eq!(cookies[0].expires, Some(1893456000));
        assert_eq!(cookies[1].name, "csrftoken");
        assert_eq!(cookies[1].path, "/p");
        assert_eq!(cookies[1].expires, None);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn bare_browser_names_resolve_to_a_file_on_path() {
        let dir = tempfile::tempdir().expect("temp dir");
        let bin = dir.path().join("google-chrome");
        std::fs::write(&bin, b"").expect("write browser stub");
        let path = std::env::join_paths([dir.path()]).expect("join path");
        assert_eq!(
            find_on_path("google-chrome", Some(path.as_os_str())),
            Some(bin)
        );
        assert_eq!(find_on_path("firefox", Some(path.as_os_str())), None);
        assert_eq!(find_on_path("google-chrome", None), None);
    }

    // The profile queries use the Windows process table, so this case runs on Windows only.
    #[cfg(windows)]
    #[test]
    fn profile_queries_need_a_profile_path_and_normalize_slashes() {
        assert!(profile_browser_queries(Path::new("")).is_empty());
        let queries = profile_browser_queries(Path::new("C:/data/auth/instagram"));
        assert_eq!(queries.len(), 2);
        assert_eq!(
            queries[0],
            ProcessQuery::new()
                .arg_containing("chrome.exe")
                .arg_containing(r"C:\data\auth\instagram")
        );
        assert_eq!(
            queries[1],
            ProcessQuery::new()
                .arg_containing("msedge.exe")
                .arg_containing(r"C:\data\auth\instagram")
        );
    }
}
