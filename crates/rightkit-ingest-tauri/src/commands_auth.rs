use super::*;

#[tauri::command]
pub fn sign_in(app: tauri::AppHandle, platform: String, url: Option<String>) -> Result<(), String> {
    crate::license::require_pro(|text| text.sign_in_needs_pro)?;
    let (login_url, sub) = match platform.to_ascii_lowercase().as_str() {
        "instagram" => ("https://www.instagram.com/accounts/login/", "instagram"),
        "threads" => ("https://www.threads.com/login/", "threads"),
        "x" | "twitter" => ("https://x.com/i/flow/login", "x"),
        "tiktok" => ("https://www.tiktok.com/login", "tiktok"),
        other => return Err(format!("unknown platform: {other}")),
    };
    let open_url = url
        .as_deref()
        .map(str::trim)
        .filter(|candidate| !candidate.is_empty())
        .map(|candidate| validate_auth_url(candidate, sub))
        .transpose()?
        .unwrap_or(login_url)
        .to_string();
    // macOS: sign in inside the app's own web view; the cookies are exported
    // by `complete_sign_in`. Other platforms keep the external-browser flow until
    // their checkpoint.
    #[cfg(target_os = "macos")]
    {
        let _ = sub;
        crate::inapp_sign_in::open(&app, &open_url)
    }
    #[cfg(not(target_os = "macos"))]
    sign_in_external(app, open_url, sub)
}

/// Export the in-app sign-in session for `platform` to its cookie file and
/// close the window. Returns the number of cookies written.
#[tauri::command]
pub fn complete_sign_in(app: tauri::AppHandle, platform: String) -> Result<usize, String> {
    let sub = auth_subdir(&platform)?;
    let count = crate::inapp_sign_in::export(&app, sub, crate::inapp_sign_in::cookies_path(sub))?;
    crate::inapp_sign_in::close(&app);
    let label = canonical_platform_name(sub).to_string();
    let _ = app.emit("auth-signed-in", label);
    Ok(count)
}

#[cfg(not(target_os = "macos"))]
fn sign_in_external(
    app: tauri::AppHandle,
    open_url: String,
    sub: &'static str,
) -> Result<(), String> {
    let profile = auth::auth_profile_dir(sub)?;
    let platform_label = canonical_platform_name(sub).to_string();
    // Launch the browser OFF the command thread. `open_signin` does blocking
    // process sweeps + ~1.4s of sleeps (closing any prior profile browser); running it inline froze the WebView
    // ("not responding") until it returned. Returning immediately keeps the UI
    // live. Auto-continue: when the user closes the sign-in window the browser
    // process exits — close any lingering profile process (so the cookie DB
    // unlocks) and tell the UI to retry every job waiting on this platform.
    std::thread::spawn(
        move || match crate::auth_cookies::open_signin(&open_url, &profile) {
            Ok(mut child) => {
                let _ = child.wait();
                #[cfg(windows)]
                crate::browser::close_profile_browser_processes(&profile);
                let _ = app.emit("auth-signed-in", platform_label);
            }
            Err(e) => {
                let _ = app.emit("auth-signin-error", e);
            }
        },
    );
    Ok(())
}

#[tauri::command]
pub fn open_auth_url_in_browser(
    platform: String,
    browser: String,
    url: String,
) -> Result<(), String> {
    let sub = auth_subdir(&platform)?;
    let open_url = validate_auth_url(url.trim(), sub)?;
    let browser = resolve_browser_executable(&browser)?;
    if !browser.is_absolute() {
        return Err("installed browser path is not absolute".to_string());
    }
    // The user's own browser: detached so dropping the handle never closes it.
    let mut owned = rightkit_child_process::OwnedCommand::new(browser);
    owned
        .command_mut()
        .arg(open_url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    owned
        .spawn_uncontained_detached()
        .map(|_| ())
        .map_err(|e| format!("open browser: {e}"))
}

/// Force-close the headed sign-in browser bound to a platform's auth profile so
/// yt-dlp's `--cookies-from-browser` can copy the (Windows-mandatory-locked)
/// cookie DB on the next run. No-op where the OS uses advisory file locks.
#[tauri::command]
pub async fn release_auth_browser(platform: String) -> Result<(), String> {
    super::run_blocking_free(move || release_auth_browser_blocking(platform)).await
}

fn release_auth_browser_blocking(platform: String) -> Result<(), String> {
    let sub = auth_subdir(&platform)?;
    #[cfg(windows)]
    crate::browser::close_profile_browser_processes(&auth::auth_profile_dir(sub)?);
    #[cfg(not(windows))]
    let _ = sub;
    Ok(())
}

#[tauri::command]
pub async fn import_auth_cookies(
    platform: String,
    cookies_text: String,
    queue: tauri::State<'_, Queue>,
) -> Result<AuthStatus, String> {
    super::run_blocking(&queue, move |queue| {
        import_auth_cookies_blocking(platform, cookies_text, queue)
    })
    .await
}

fn import_auth_cookies_blocking(
    platform: String,
    cookies_text: String,
    queue: &Queue,
) -> Result<AuthStatus, String> {
    crate::license::require_pro(|text| text.cookie_import_needs_pro)?;
    let sub = auth_subdir(&platform)?;
    if sub != "instagram" {
        return Err(crate::text()
            .accounts
            .cookie_import_instagram_only
            .to_string());
    }
    let trimmed = cookies_text.trim();
    if trimmed.is_empty() {
        return Err(crate::text().accounts.paste_cookies_first.to_string());
    }

    // Cookie files hold the Instagram sessionid — write them 0600/owner-only via
    // the shared hardened helper, never plain fs::write (world-readable).
    let netscape = normalize_instagram_cookies(trimmed)?;
    let exported_path = auth::exported_cookies_path();
    if let Some(parent) = exported_path.parent() {
        rightkit_fs::ensure_private_dir(parent).map_err(|e| format!("create auth dir: {e}"))?;
    }
    rightkit_fs::atomic_write_private(&exported_path, netscape.as_bytes())
        .map_err(|e| format!("write exported cookies: {e}"))?;

    let profile_cookie_header = cookie_header_from_netscape_file(&exported_path)?;
    let profile_cookie_path = auth::instagram_profile_cookie_header_path();
    if let Some(parent) = profile_cookie_path.parent() {
        rightkit_fs::ensure_private_dir(parent).map_err(|e| format!("create auth dir: {e}"))?;
    }
    rightkit_fs::atomic_write_private(&profile_cookie_path, profile_cookie_header.as_bytes())
        .map_err(|e| format!("write profile cookie header: {e}"))?;
    crate::browser::import_cookies_to_profile(
        &auth::auth_profile_dir("instagram")?,
        &exported_path,
        "instagram.com",
    )?;
    let status = build_auth_status(&platform)?;
    push_auth_snapshot_to_engine(queue, &status);
    Ok(status)
}

#[tauri::command]
pub async fn import_auth_from_browser(
    platform: String,
    browser: String,
    queue: tauri::State<'_, Queue>,
) -> Result<AuthStatus, String> {
    super::run_blocking(&queue, move |queue| {
        import_auth_from_browser_blocking(platform, browser, queue)
    })
    .await
}

/// Removes a temporary file however the function that made it ends.
struct RemoveOnDrop<'a>(&'a std::path::Path);

impl Drop for RemoveOnDrop<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

fn import_auth_from_browser_blocking(
    platform: String,
    browser: String,
    queue: &Queue,
) -> Result<AuthStatus, String> {
    crate::license::require_pro(|text| text.cookie_import_needs_pro)?;
    let sub = auth_subdir(&platform)?;
    if sub != "instagram" {
        return Err(crate::text()
            .accounts
            .browser_import_instagram_only
            .to_string());
    }
    let browser = match browser.trim().to_ascii_lowercase().as_str() {
        "chrome" | "edge" | "firefox" | "brave" | "chromium" => browser.trim().to_ascii_lowercase(),
        other => {
            return Err(crate::text()
                .accounts
                .browser_not_supported
                .replace("{browser}", other))
        }
    };

    let exported_path = auth::exported_cookies_path();
    if let Some(parent) = exported_path.parent() {
        rightkit_fs::ensure_private_dir(parent).map_err(|e| format!("create auth dir: {e}"))?;
    }
    let tmp_path = exported_path.with_extension(format!("{browser}.tmp"));
    let _ = std::fs::remove_file(&tmp_path);
    // The export holds the sign-ins of every site: it goes on every way out.
    let _export = RemoveOnDrop(&tmp_path);

    let cmd = default_ytdlp_cmd();
    let Some((program, preset_args)) = cmd.split_first() else {
        return Err("yt-dlp command is empty".to_string());
    };
    if !std::path::Path::new(program).is_absolute() {
        return Err("installed yt-dlp path is not absolute".to_string());
    }
    let mut owned = rightkit_child_process::OwnedCommand::new(program);
    owned
        .command_mut()
        .args(preset_args)
        .args([
            "--cookies-from-browser",
            &browser,
            "--cookies",
            &tmp_path.to_string_lossy(),
            "--simulate",
            "--skip-download",
            "https://www.instagram.com/",
        ])
        .stdin(std::process::Stdio::null());
    // A locked browser profile or an open Keychain prompt would otherwise hold this thread forever.
    let output = rightkit_child_process::run_command_capture(
        owned,
        None,
        &rightkit_child_process::CaptureOptions::new().timeout(std::time::Duration::from_secs(60)),
    )
    .map_err(|e| format!("run yt-dlp cookie import: {e}"))?;
    if output.timed_out {
        return Err(crate::text()
            .accounts
            .browser_import_failed
            .replace("{browser}", &browser)
            .replace("{error}", "yt-dlp did not finish within 60 s"));
    }

    let tmp_has_cookies = tmp_path.exists()
        && std::fs::metadata(&tmp_path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
    if !tmp_has_cookies {
        let detail = command_output_detail(&output);
        return Err(crate::text()
            .accounts
            .browser_import_failed
            .replace("{browser}", &browser)
            .replace("{error}", &detail));
    }
    let tmp_text =
        std::fs::read_to_string(&tmp_path).map_err(|e| format!("read browser cookies: {e}"))?;
    if !has_instagram_session_cookie(&tmp_text) {
        return Err(crate::text()
            .accounts
            .browser_not_signed_in
            .replace("{browser}", &browser));
    }

    rightkit_fs::atomic_write_private(&exported_path, instagram_rows_only(&tmp_text).as_bytes())
        .map_err(|e| format!("save browser cookies: {e}"))?;

    let profile_cookie_header = cookie_header_from_netscape_file(&exported_path)?;
    let profile_cookie_path = auth::instagram_profile_cookie_header_path();
    if let Some(parent) = profile_cookie_path.parent() {
        rightkit_fs::ensure_private_dir(parent).map_err(|e| format!("create auth dir: {e}"))?;
    }
    rightkit_fs::atomic_write_private(&profile_cookie_path, profile_cookie_header.as_bytes())
        .map_err(|e| format!("write profile cookie header: {e}"))?;
    crate::browser::import_cookies_to_profile(
        &auth::auth_profile_dir("instagram")?,
        &exported_path,
        "instagram.com",
    )?;
    let status = build_auth_status(&platform)?;
    push_auth_snapshot_to_engine(queue, &status);
    Ok(status)
}

#[tauri::command]
pub async fn auth_status(platform: String) -> Result<AuthStatus, String> {
    super::run_blocking_free(move || build_auth_status(&platform)).await
}

#[tauri::command]
pub async fn clear_auth(
    platform: String,
    queue: tauri::State<'_, Queue>,
) -> Result<AuthStatus, String> {
    super::run_blocking(&queue, move |queue| clear_auth_blocking(platform, queue)).await
}

fn clear_auth_blocking(platform: String, queue: &Queue) -> Result<AuthStatus, String> {
    let sub = auth_subdir(&platform)?;
    let profile = auth::auth_profile_dir(sub)?;
    if profile.exists() {
        rightkit_fs::remove_tree(&profile, &rightkit_fs::RemoveOptions::default())
            .and_then(|report| report.require_complete(&profile))
            .map_err(|e| format!("clear auth profile: {e}"))?;
    }
    // Every platform's exported cookies file follows `<sub>_cookies.txt`.
    let cookies = match sub {
        "instagram" => auth::exported_cookies_path(),
        other => auth::auth_root().join(format!("{other}_cookies.txt")),
    };
    if cookies.exists() {
        std::fs::remove_file(cookies).map_err(|e| format!("clear exported cookies: {e}"))?;
    }
    let status = build_auth_status(&platform)?;
    push_auth_snapshot_to_engine(queue, &status);
    Ok(status)
}

#[tauri::command]
pub async fn test_auth(platform: String) -> Result<AuthStatus, String> {
    super::run_blocking_free(move || test_auth_blocking(platform)).await
}

fn test_auth_blocking(platform: String) -> Result<AuthStatus, String> {
    let status = build_auth_status(&platform)?;
    if !status.profile_present && !status.exported_cookies_present {
        return Err(crate::text()
            .accounts
            .not_configured
            .replace("{platform}", &status.platform));
    }
    Ok(status)
}
