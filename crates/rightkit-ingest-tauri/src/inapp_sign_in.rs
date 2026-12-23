//! In-app sign-in: an app-owned web view (WebKit on macOS, WebView2 on
//! Windows) loads the platform login page. When the user finishes, the session
//! cookies for that platform are exported to `auth/<platform>_cookies.txt`
//! (Netscape format). The engine already reads that file for yt-dlp and the
//! scraping paths, so no external browser or browser-profile cookie store is
//! needed.

use std::path::PathBuf;

use rightkit_tauri_shell::lifecycle::RevealSource;
use rightkit_tauri_shell::windows;
use tauri::webview::NewWindowResponse;
use tauri::{Manager, Url, WebviewUrl};

/// Window label for the sign-in view; there is at most one at a time.
pub const SIGN_IN_LABEL: &str = "sign-in";

/// Cookie domains exported for a platform. Each entry is matched against the
/// cookie's domain (suffix match, leading dot ignored).
pub fn cookie_domains(sub: &str) -> &'static [&'static str] {
    match sub {
        "instagram" => &["instagram.com"],
        "threads" => &["threads.com", "threads.net"],
        "x" => &["x.com", "twitter.com"],
        "tiktok" => &["tiktok.com"],
        _ => &[],
    }
}

/// Whether a popup the login page opens (a "continue with Google/Apple/Facebook" window, an OAuth
/// consent window) may open in place. The owner's `windows::builder` sends every such popup that
/// is not from a trusted in-app opener to the system browser (`nav::decide_window_open`), which
/// would strand the sign-in: the session cookies would land in the user's browser, not in this
/// window. The sign-in window therefore decides for itself: only an `https` popup to a known
/// OAuth/login origin (the registrable domains below and their subdomains) is allowed; any other
/// scheme or host is refused.
const LOGIN_POPUP_DOMAINS: &[&str] = &[
    "google.com",
    "facebook.com",
    "apple.com",
    "instagram.com",
    "x.com",
    "twitter.com",
    "tiktok.com",
    "threads.net",
    "threads.com",
];

fn allow_login_popup(url: &Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    LOGIN_POPUP_DOMAINS
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// Open the sign-in window at `login_url`. Re-opening replaces the existing one.
pub fn open(app: &tauri::AppHandle, login_url: &str) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(SIGN_IN_LABEL) {
        let _ = existing.close();
    }
    let url: Url = login_url
        .parse()
        .map_err(|e| format!("invalid sign-in url: {e}"))?;
    // The owner's builder carries the shell policy (popup handling, chrome, hidden until
    // revealed); `windows::open` takes app-relative paths only, so the external login page goes
    // through `windows::builder` with an external URL.
    windows::builder(app, SIGN_IN_LABEL, WebviewUrl::External(url))
        // Replaces the builder's popup policy for this window only (the handler is the one
        // `windows::builder` installed; the setter keeps the last one). Navigations inside the
        // window are not filtered: the app runs the shell without its navigation-policy module.
        .on_new_window(|url, _features| {
            if allow_login_popup(&url) {
                NewWindowResponse::Allow
            } else {
                NewWindowResponse::Deny
            }
        })
        .title("Sign in")
        .inner_size(960.0, 720.0)
        .center()
        .build()
        .map_err(|e| format!("open sign-in window: {e}"))?;
    windows::reveal_with(app, Some(SIGN_IN_LABEL), RevealSource::OpenWindow);
    Ok(())
}

/// Read the sign-in window's cookies for `sub` and write the Netscape file.
/// Returns the number of cookies exported. The window stays open so the caller
/// can close it after the user confirms. The domain filter, the file format and the
/// private atomic publish are the owner's `CookieExport`; the platform allowlist is
/// `cookie_domains`. A failed or empty export leaves the previous file untouched.
pub fn export(app: &tauri::AppHandle, sub: &str, cookies_path: PathBuf) -> Result<usize, String> {
    use rightkit_browser::cookie_export::{CookieExport, CookieExportError};
    use rightkit_browser::cookies::NetscapeCookie;

    let window = app
        .get_webview_window(SIGN_IN_LABEL)
        .ok_or_else(|| "sign-in window is not open".to_string())?;
    let all = window
        .cookies()
        .map_err(|e| format!("read sign-in cookies: {e}"))?;
    // A cookie the file format cannot carry (a tab or line break, an empty name) is left out, as before.
    let offered: Vec<NetscapeCookie> = all
        .iter()
        .filter_map(|cookie| {
            let domain = cookie
                .domain()
                .unwrap_or("")
                .trim_start_matches('.')
                .to_ascii_lowercase();
            let expires = cookie
                .expires_datetime()
                .map(|t| t.unix_timestamp())
                .filter(|seconds| *seconds > 0);
            NetscapeCookie::new(&domain, cookie.name(), cookie.value())
                .ok()?
                .with_include_subdomains(true)
                .with_secure(cookie.secure().unwrap_or(false))
                .with_path(cookie.path().unwrap_or("/"))
                .ok()?
                .with_expires(expires)
                .ok()
        })
        .collect();
    let no_cookies = || "no session cookies yet: finish signing in, then confirm again".to_string();
    let export = CookieExport::new(cookie_domains(sub).iter().copied())
        .map_err(|_| no_cookies())?
        .skip_invalid(true);
    match export.export_to(&cookies_path, &offered) {
        Ok(report) => Ok(report.exported),
        Err(CookieExportError::NothingToExport { .. }) => Err(no_cookies()),
        Err(error) => Err(error.to_string()),
    }
}

/// Close the sign-in window if it is open.
pub fn close(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(SIGN_IN_LABEL) {
        let _ = window.close();
    }
}

/// Export path used by the engine for `sub`: `<app data>/auth/<sub>_cookies.txt`.
pub fn cookies_path(sub: &str) -> PathBuf {
    crate::auth::auth_root().join(format!("{sub}_cookies.txt"))
}
