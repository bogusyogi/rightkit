use super::*;

pub(super) fn build_auth_status(platform: &str) -> Result<AuthStatus, String> {
    let sub = auth_subdir(platform)?;
    let profile = auth::auth_profile_dir(sub)?;
    // Every platform's exported cookies file follows `<sub>_cookies.txt` —
    // `exported_cookies_path()` is the same path spelled out for Instagram.
    let cookies = Some(match sub {
        "instagram" => auth::exported_cookies_path(),
        other => auth::auth_root().join(format!("{other}_cookies.txt")),
    });
    Ok(AuthStatus {
        platform: canonical_platform_name(sub).to_string(),
        profile_dir: profile.to_string_lossy().to_string(),
        profile_present: profile.exists(),
        exported_cookies_path: cookies.as_ref().map(|p| p.to_string_lossy().to_string()),
        exported_cookies_present: cookies.as_ref().is_some_and(|p| p.exists()),
        last_error: None,
    })
}

/// Build the engine-facing `AuthStateSnapshot` from the shell's `AuthStatus`
/// and push it through the queue facade. Used by the auth commands
/// (`import_auth_cookies`, `import_auth_from_browser`, `clear_auth`) so the
/// fan-out lives in one place. Mirrors the entitlements helper in `license.rs`.
pub(super) fn push_auth_snapshot_to_engine(queue: &Queue, status: &AuthStatus) {
    let snap: rightkit_ingest_protocol::AuthStateSnapshot = status.into();
    // S-6: `Queue::replace_auth` now returns Result<(), String>; the snapshot
    // is already captured in the supervisor's replay cache so a transient
    // failure (engine mid-restart) is recovered on the next child. We keep
    // the silent fire-and-forget contract for this fan-out helper so
    // auth-commands continue to return success to the UI as before — the
    // supervisor logs the failure and the replay covers it.
    if let Err(error) = queue.replace_auth(snap) {
        tracing::warn!(error = %error, "auth snapshot fan-out to engine failed; engine replay covers it");
    }
}

pub fn auth_state_snapshot(
    platform: &str,
) -> Result<rightkit_ingest_protocol::AuthStateSnapshot, String> {
    let status = build_auth_status(platform)?;
    Ok((&status).into())
}

pub(super) fn auth_subdir(platform: &str) -> Result<&'static str, String> {
    match platform.to_ascii_lowercase().as_str() {
        "instagram" => Ok("instagram"),
        "threads" => Ok("threads"),
        // WS-8: "twitter" aliases to the canonical "x" profile dir.
        "x" | "twitter" => Ok("x"),
        "tiktok" => Ok("tiktok"),
        other => Err(format!("unknown platform: {other}")),
    }
}

pub(super) fn canonical_platform_name(sub: &str) -> &'static str {
    match sub {
        "instagram" => "Instagram",
        "threads" => "Threads",
        // Must match the engine's `needs_auth` labels (SourcePlatform::label)
        // — `useEngineEvents` retries jobs whose `needs_auth` equals the
        // `auth-signed-in` payload built from this name.
        "x" => "X",
        "tiktok" => "TikTok",
        _ => "Unknown",
    }
}

pub(super) fn resolve_browser_executable(browser: &str) -> Result<PathBuf, String> {
    let normalized = browser.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(crate::text().accounts.choose_browser.to_string());
    }
    for candidate in crate::browser::browser_kind_candidates(&normalized) {
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(crate::text()
        .accounts
        .browser_not_found
        .replace("{browser}", &normalized))
}

pub(super) fn validate_auth_url<'a>(url: &'a str, sub: &str) -> Result<&'a str, String> {
    let lower = url.to_ascii_lowercase();
    let allowed = match sub {
        "instagram" => {
            lower.starts_with("https://www.instagram.com/")
                || lower.starts_with("https://instagram.com/")
        }
        "threads" => {
            lower.starts_with("https://www.threads.com/")
                || lower.starts_with("https://threads.com/")
        }
        "x" => {
            lower.starts_with("https://x.com/")
                || lower.starts_with("https://www.x.com/")
                || lower.starts_with("https://twitter.com/")
                || lower.starts_with("https://www.twitter.com/")
        }
        "tiktok" => {
            lower.starts_with("https://www.tiktok.com/") || lower.starts_with("https://tiktok.com/")
        }
        _ => false,
    };
    if allowed {
        Ok(url)
    } else {
        Err(crate::text()
            .accounts
            .url_refused
            .replace("{platform}", canonical_platform_name(sub)))
    }
}

pub(super) fn command_output_detail(output: &rightkit_child_process::RunOutput) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout.bytes);
    let stderr = String::from_utf8_lossy(&output.stderr.bytes);
    let raw = [stdout.trim(), stderr.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    // The raw output (profile paths with the OS username, partial cookie or decryption strings)
    // is never logged or returned: the sanitized detail is what the log file and the WebView get.
    let detail = sanitize_subprocess_detail(&raw);
    if !detail.is_empty() {
        tracing::info!(target: "rightkit_ingest_tauri::auth", detail = %detail, "subprocess detail");
    }
    detail
}

/// Strip PII (home-dir paths with the OS username, cookie `name=value` pairs) from subprocess
/// output before it is surfaced to the UI: `rightkit_logs::scrub_text_with`, with its cookie-value
/// rule at 12 characters (below the 32-character opaque-word floor).
pub(super) fn sanitize_subprocess_detail(raw: &str) -> String {
    rightkit_logs::scrub_text_with(
        raw,
        &rightkit_logs::ScrubOptions {
            key_value_min_len: Some(12),
            ..Default::default()
        },
    )
}

/// instagram.com and its subdomains; look-alike hosts such as notinstagram.com are not.
pub(super) fn is_instagram_domain(domain: &str) -> bool {
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    domain == "instagram.com" || domain.ends_with(".instagram.com")
}

/// The rows of a Netscape cookie file that belong to instagram.com. A browser export carries the
/// sign-ins of every site, and only these are kept.
pub(super) fn instagram_rows_only(text: &str) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for line in text.lines() {
        let row = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        if row.starts_with('#') {
            continue;
        }
        let Some((domain, _)) = row.split_once('\t') else {
            continue;
        };
        if is_instagram_domain(domain) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

pub(super) fn cookie_header_from_netscape_file(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("read cookies: {e}"))?;
    let pairs = cookie_pairs_from_netscape(&text);
    if pairs.is_empty() {
        return Err(crate::text().accounts.no_cookies_imported.to_string());
    }
    Ok(format!("Cookie: {}", pairs.join("; ")))
}

pub(super) fn cookie_pairs_from_netscape(text: &str) -> Vec<String> {
    // The owner's parser reads the file (including the `#HttpOnly_` prefix); a malformed file yields no
    // cookies. Only Instagram cookies, one per name, with a non-empty value, are used here.
    let Ok(cookies) = rightkit_browser::cookies::parse_netscape(text) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    cookies
        .iter()
        .filter(|cookie| {
            is_instagram_domain(&cookie.domain)
                && !cookie.name.is_empty()
                && !cookie.value().is_empty()
                && seen.insert(cookie.name.to_ascii_lowercase())
        })
        .map(|cookie| format!("{}={}", cookie.name, cookie.value()))
        .collect()
}

pub(super) fn has_instagram_session_cookie(text: &str) -> bool {
    cookie_pairs_from_netscape(text)
        .iter()
        .any(|pair| pair.starts_with("sessionid="))
}

pub(super) fn normalize_instagram_cookies(input: &str) -> Result<String, String> {
    const PASTED_COOKIE_EXPIRES: i64 = 1_893_456_000; // 2030-01-01

    let trimmed = input.trim();
    if trimmed
        .lines()
        .any(|line| line.split('\t').count() >= 7 && !line.trim_start().starts_with('#'))
    {
        let mut out = String::new();
        if !trimmed.starts_with("# Netscape HTTP Cookie File") {
            out.push_str("# Netscape HTTP Cookie File\n");
        }
        out.push_str(trimmed);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        return Ok(out);
    }

    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(items) = value.as_array() {
            let mut out = String::from("# Netscape HTTP Cookie File\n");
            let mut count = 0usize;
            for cookie in items {
                let name = cookie.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let value = cookie.get("value").and_then(|v| v.as_str()).unwrap_or("");
                if name.is_empty() || value.is_empty() {
                    continue;
                }
                let domain = cookie
                    .get("domain")
                    .and_then(|v| v.as_str())
                    .unwrap_or(".instagram.com");
                let path = cookie.get("path").and_then(|v| v.as_str()).unwrap_or("/");
                let secure = cookie
                    .get("secure")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let expires = cookie
                    .get("expires")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0) as i64;
                let include_sub = if domain.starts_with('.') {
                    "TRUE"
                } else {
                    "FALSE"
                };
                out.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                    domain,
                    include_sub,
                    path,
                    if secure { "TRUE" } else { "FALSE" },
                    expires.max(0),
                    name,
                    value
                ));
                count += 1;
            }
            if count > 0 {
                return Ok(out);
            }
        }
    }

    let cookie_header = trimmed
        .strip_prefix("Cookie:")
        .or_else(|| trimmed.strip_prefix("cookie:"))
        .unwrap_or(trimmed);
    let pairs: Vec<(&str, &str)> = cookie_header
        .split(';')
        .filter_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            let name = name.trim();
            let value = value.trim();
            (!name.is_empty() && !value.is_empty()).then_some((name, value))
        })
        .collect();
    if pairs.is_empty() {
        return Err(crate::text().accounts.cookies_not_understood.to_string());
    }
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for (name, value) in pairs {
        out.push_str(&format!(
            ".instagram.com\tTRUE\t/\tTRUE\t{}\t{}\t{}\n",
            PASTED_COOKIE_EXPIRES, name, value
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod netscape_tests {
    use super::*;

    const HEADER: &str = "# Netscape HTTP Cookie File\n";

    #[test]
    fn instagram_cookies_are_read_once_per_name_and_other_hosts_are_ignored() {
        let text = format!(
            "{HEADER}.instagram.com\tTRUE\t/\tTRUE\t1893456000\tcsrftoken\tabc\n\
             .instagram.com\tTRUE\t/\tTRUE\t1893456000\tCSRFTOKEN\tdup\n\
             .example.com\tTRUE\t/\tTRUE\t0\tother\tzzz\n"
        );
        assert_eq!(
            cookie_pairs_from_netscape(&text),
            vec!["csrftoken=abc".to_string()]
        );
    }

    #[test]
    fn look_alike_hosts_are_not_instagram_cookies() {
        let text = format!(
            "{HEADER}.notinstagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tn\n\
             .instagram.com.example.org\tTRUE\t/\tTRUE\t0\tsessionid\te\n"
        );
        assert!(cookie_pairs_from_netscape(&text).is_empty());
        assert!(!has_instagram_session_cookie(&text));
    }

    #[test]
    fn the_http_only_prefix_is_read_not_dropped() {
        let text =
            format!("{HEADER}#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tsecret\n");
        assert!(has_instagram_session_cookie(&text));
    }

    #[test]
    fn a_malformed_file_yields_no_cookies() {
        assert!(cookie_pairs_from_netscape("instagram.com\tTRUE\tnot-enough-fields\n").is_empty());
        assert!(!has_instagram_session_cookie("not a cookie file"));
    }
}

#[cfg(test)]
mod instagram_rows_tests {
    use super::instagram_rows_only;

    #[test]
    fn only_instagram_rows_are_kept() {
        let export = "# Netscape HTTP Cookie File\n\
.github.com\tTRUE\t/\tTRUE\t0\tuser_session\tg\n\
#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\ti\n\
.notinstagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tn\n";
        let kept = instagram_rows_only(export);
        assert!(kept.contains("#HttpOnly_.instagram.com"), "{kept}");
        assert!(!kept.contains("github.com"), "{kept}");
        assert!(!kept.contains("notinstagram.com"), "{kept}");
    }
}
