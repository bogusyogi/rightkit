//! Privacy permissions: Full Disk Access state, grants left behind by removed apps and their reset
//! (macOS), and the Windows notification and startup switches. The host passes its own identity, so
//! its grants are never offered for reset, and keeps the wording of its permission rows.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// A host's permission rows, each `granted`, `needsApproval`, `off` or `unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionStates {
    pub startup: &'static str,
    pub notifications: &'static str,
    pub firewall: &'static str,
}

/// The last read of the permission rows and whether one of them needs the user.
pub struct PermissionCache {
    cached: Mutex<Option<(Instant, bool, PermissionStates)>>,
    attention: AtomicBool,
}

impl PermissionCache {
    pub const fn new() -> Self {
        Self {
            cached: Mutex::new(None),
            attention: AtomicBool::new(false),
        }
    }

    /// The rows read less than `ttl` ago for the same `nearby` switch, or a fresh `read`.
    pub fn read(
        &self,
        nearby: bool,
        ttl: Duration,
        read: impl FnOnce() -> PermissionStates,
    ) -> PermissionStates {
        {
            let cached = self.cached.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((at, was_nearby, rows)) = *cached
                && was_nearby == nearby
                && at.elapsed() < ttl
            {
                return rows;
            }
        }
        // The read runs outside the lock so a slow read does not hold up other queries.
        let rows = read();
        *self.cached.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((Instant::now(), nearby, rows));
        self.attention.store(
            rows.notifications == "needsApproval" || rows.firewall == "needsApproval",
            Ordering::Relaxed,
        );
        rows
    }

    /// Whether notifications or the firewall needed approval at the last read.
    pub fn needs_attention(&self) -> bool {
        self.attention.load(Ordering::Relaxed)
    }

    /// Whether [`Self::needs_attention`] differs from `seen`, which takes the new answer.
    pub fn attention_changed(&self, seen: &mut bool) -> bool {
        let now = self.needs_attention();
        std::mem::replace(seen, now) != now
    }
}

impl Default for PermissionCache {
    fn default() -> Self {
        Self::new()
    }
}

/// The local-network permission as a sharing service records it under `key` in its state file of
/// at most `max_bytes`: `off` while sharing is off. `bytes_read` gets the size of what was read.
pub fn local_network_state(
    nearby: bool,
    state_file: Option<&Path>,
    key: &str,
    max_bytes: u64,
    bytes_read: impl FnOnce(u64),
) -> &'static str {
    if !nearby {
        return "off";
    }
    let state = state_file
        .filter(|path| {
            std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= max_bytes)
        })
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| {
            bytes_read(bytes.len() as u64);
            rightkit_launcher::json::parse(&bytes, max_bytes as usize)
        });
    match state
        .as_ref()
        .and_then(|root| root.get(key))
        .and_then(rightkit_launcher::json::Value::as_str)
    {
        Some("granted") => "granted",
        Some("blocked") => "needsApproval",
        _ => "unknown",
    }
}

/// The host's own grants, which are never listed or reset. Apple's are always protected.
pub struct OwnGrants<'a> {
    /// Matches this bundle identifier and every identifier below it.
    pub bundle_id: &'a str,
    /// A client path containing this text is the host's, such as `/Name.app`.
    pub app_path_fragment: &'a str,
}

#[derive(Serialize, Clone)]
pub struct StaleService {
    pub service: String,
    pub label: String,
}

#[derive(Serialize, Clone)]
pub struct StaleApp {
    pub id: String,
    pub kind: String,
    pub services: Vec<StaleService>,
}

#[derive(Deserialize)]
pub struct ResetItem {
    pub id: String,
    pub services: Vec<String>,
}

#[derive(Serialize)]
pub struct ResetOutcome {
    pub id: String,
    pub service: String,
    pub ok: bool,
    pub message: String,
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{OwnGrants, ResetItem, ResetOutcome, StaleApp, StaleService};
    use rightkit_db::{DbOptions, rusqlite};
    use std::collections::BTreeMap;
    use std::io::{ErrorKind, Read};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const PANE: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

    fn probe(home: &Path) -> &'static str {
        for rel in [
            "Library/Application Support/com.apple.TCC/TCC.db",
            "Library/Safari/Bookmarks.plist",
        ] {
            match std::fs::File::open(home.join(rel)) {
                Ok(mut file) => {
                    let mut byte = [0u8; 1];
                    match file.read(&mut byte) {
                        Ok(_) => return "granted",
                        Err(e) if e.kind() == ErrorKind::PermissionDenied => return "needsApproval",
                        Err(_) => continue,
                    }
                }
                Err(e) if e.kind() == ErrorKind::PermissionDenied => return "needsApproval",
                Err(_) => continue,
            }
        }
        "unknown"
    }

    pub(super) fn fda_status(home: &Path) -> String {
        probe(home).to_string()
    }

    pub(super) fn fda_request() -> Result<(), String> {
        rightkit_child_process::open_url(PANE).map_err(|e| e.to_string())
    }

    const USER_DB: &str = "Library/Application Support/com.apple.TCC/TCC.db";
    const SYSTEM_DB: &str = "/Library/Application Support/com.apple.TCC/TCC.db";

    struct TccRow {
        service: String,
        client: String,
        client_type: i64,
    }

    fn short_name(service: &str) -> String {
        service
            .strip_prefix("kTCCService")
            .unwrap_or(service)
            .to_string()
    }

    fn friendly(service: &str) -> String {
        match short_name(service).as_str() {
            "Accessibility" => "Accessibility".into(),
            "SystemPolicyAllFiles" => "Full Disk Access".into(),
            "ListenEvent" => "Input Monitoring".into(),
            "PostEvent" => "Send keystrokes".into(),
            "ScreenCapture" => "Screen Recording".into(),
            "AppleEvents" => "Automation".into(),
            "Camera" => "Camera".into(),
            "Microphone" => "Microphone".into(),
            "Photos" | "PhotosAdd" => "Photos".into(),
            "Calendar" => "Calendars".into(),
            "Reminders" => "Reminders".into(),
            "AddressBook" => "Contacts".into(),
            "SystemPolicyDesktopFolder" => "Desktop folder".into(),
            "SystemPolicyDocumentsFolder" => "Documents folder".into(),
            "SystemPolicyDownloadsFolder" => "Downloads folder".into(),
            "SystemPolicyRemovableVolumes" => "Removable volumes".into(),
            "SystemPolicyNetworkVolumes" => "Network volumes".into(),
            "SystemPolicyAppBundles" => "App data".into(),
            "Willow" => "Home Screen widgets".into(),
            other => other.to_string(),
        }
    }

    fn read_db(path: &str) -> Vec<TccRow> {
        let mut options = DbOptions::new(path);
        options.busy_timeout = Duration::from_millis(250);
        let Ok(conn) = options.open_read_only() else {
            return Vec::new();
        };
        query_rows(&conn).unwrap_or_default()
    }

    fn query_rows(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<TccRow>> {
        let mut statement = conn.prepare("SELECT service, client, client_type FROM access")?;
        let rows = statement.query_map([], |row| {
            Ok(TccRow {
                service: row.get(0)?,
                client: row.get(1)?,
                client_type: row.get(2)?,
            })
        })?;
        rows.collect()
    }

    fn protected(client: &str, own: &OwnGrants<'_>) -> bool {
        client.starts_with("com.apple.")
            || client == own.bundle_id
            || client
                .strip_prefix(own.bundle_id)
                .is_some_and(|rest| rest.starts_with('.'))
            || client.contains(own.app_path_fragment)
    }

    const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

    fn bundle_installed(
        home: &Path,
        id: &str,
        folder_ids: &mut Option<Vec<String>>,
        ls_dump: &mut Option<Option<String>>,
    ) -> bool {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
        {
            return true;
        }
        let ids = folder_ids.get_or_insert_with(|| {
            let mut dirs = vec![
                PathBuf::from("/Applications"),
                home.join("Applications"),
                PathBuf::from("/System/Applications"),
            ];
            let mut ids = Vec::new();
            let mut readable = false;
            while let Some(dir) = dirs.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else {
                    continue;
                };
                readable = true;
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|e| e == "app") {
                        let plist = path.join("Contents/Info.plist");
                        let plist = plist.to_string_lossy().into_owned();
                        if let Ok(o) = rightkit_child_process::run(
                            "/usr/bin/plutil",
                            ["-extract", "CFBundleIdentifier", "raw", "-o", "-", &plist],
                            &rightkit_child_process::RunOptions::new(Duration::from_secs(10)),
                        ) && o.status.success()
                            && !o.timed_out
                        {
                            ids.push(String::from_utf8_lossy(&o.stdout.bytes).trim().to_string());
                        }
                    } else if path.is_dir()
                        && dir.parent().is_some_and(|p| {
                            p == Path::new("/") || p == Path::new("/System") || p == home
                        })
                    {
                        dirs.push(path);
                    }
                }
            }
            if !readable {
                ids.push("*".to_string());
            }
            ids
        });
        if ids.iter().any(|i| i == "*" || i == id) {
            return true;
        }
        let dump = ls_dump.get_or_insert_with(|| {
            let o = rightkit_child_process::run(
                LSREGISTER,
                ["-dump"],
                &rightkit_child_process::RunOptions::new(Duration::from_secs(60))
                    .stdout_cap(64 * 1024 * 1024),
            )
            .ok()
            .filter(|o| !o.timed_out && !o.stdout.truncated)?;
            let text = String::from_utf8_lossy(&o.stdout.bytes).into_owned();
            (o.status.success() && !text.is_empty()).then_some(text)
        });
        match dump {
            Some(text) => text.contains(id),
            None => true,
        }
    }

    /// Whether `path` does not exist. A path behind a folder the account cannot read is not known to be missing.
    pub(super) fn path_missing(path: &str) -> bool {
        std::fs::metadata(path).is_err_and(|e| e.kind() != ErrorKind::PermissionDenied)
    }

    fn stale_grants(home: &Path, own: &OwnGrants<'_>) -> Vec<StaleApp> {
        let mut rows = read_db(&home.join(USER_DB).to_string_lossy());
        rows.extend(read_db(SYSTEM_DB));
        let mut folder_ids: Option<Vec<String>> = None;
        let mut ls_dump: Option<Option<String>> = None;
        let mut verdict: BTreeMap<(String, i64), bool> = BTreeMap::new();
        let mut grouped: BTreeMap<(String, i64), Vec<StaleService>> = BTreeMap::new();
        for row in rows {
            if protected(&row.client, own) || !matches!(row.client_type, 0 | 1) {
                continue;
            }
            let key = (row.client.clone(), row.client_type);
            let stale = *verdict.entry(key.clone()).or_insert_with(|| {
                if row.client_type == 0 {
                    !bundle_installed(home, &row.client, &mut folder_ids, &mut ls_dump)
                } else {
                    row.client.starts_with('/') && path_missing(&row.client)
                }
            });
            if !stale {
                continue;
            }
            let services = grouped.entry(key).or_default();
            let name = short_name(&row.service);
            if !services.iter().any(|s| s.service == name) {
                services.push(StaleService {
                    label: friendly(&row.service),
                    service: name,
                });
            }
        }
        grouped
            .into_iter()
            .map(|((id, kind), services)| StaleApp {
                id,
                kind: if kind == 0 {
                    "bundle".into()
                } else {
                    "path".into()
                },
                services,
            })
            .collect()
    }

    pub(super) fn tcc_stale_scan(home: &Path, own: &OwnGrants<'_>) -> Vec<StaleApp> {
        stale_grants(home, own)
    }

    pub(super) fn tcc_reset(
        home: &Path,
        own: &OwnGrants<'_>,
        items: Vec<ResetItem>,
    ) -> Vec<ResetOutcome> {
        let stale = stale_grants(home, own);
        let mut outcomes = Vec::new();
        for item in items {
            for service in item.services {
                let allowed = stale.iter().any(|app| {
                    app.kind == "bundle"
                        && app.id == item.id
                        && app.services.iter().any(|s| s.service == service)
                });
                let outcome = if !allowed {
                    (
                        false,
                        "Not a removed app's grant any more; skipped.".to_string(),
                    )
                } else {
                    match rightkit_child_process::run(
                        "/usr/bin/tccutil",
                        ["reset", &service, &item.id],
                        &rightkit_child_process::RunOptions::new(Duration::from_secs(30)),
                    ) {
                        Ok(o) if o.status.success() && !o.timed_out => {
                            (true, "Cleared".to_string())
                        }
                        Ok(o) => {
                            let text = String::from_utf8_lossy(&o.stderr.bytes).trim().to_string();
                            (
                                false,
                                if text.is_empty() {
                                    "tccutil failed".into()
                                } else {
                                    text
                                },
                            )
                        }
                        Err(e) => (false, e.to_string()),
                    }
                };
                outcomes.push(ResetOutcome {
                    id: item.id.clone(),
                    service,
                    ok: outcome.0,
                    message: outcome.1,
                });
            }
        }
        outcomes
    }
}

/// `home` is the account's home folder; only macOS reads it.
pub fn fda_status(home: &std::path::Path) -> String {
    #[cfg(target_os = "macos")]
    {
        mac::fda_status(home)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = home;
        "granted".to_string()
    }
}

pub fn fda_request() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        mac::fda_request()
    }
    #[cfg(windows)]
    {
        rightkit_child_process::open_url("ms-settings:privacy-broadfilesystemaccess")
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Err("Not needed on this system.".to_string())
    }
}

pub fn tcc_stale_scan(home: &std::path::Path, own: &OwnGrants<'_>) -> Vec<StaleApp> {
    #[cfg(target_os = "macos")]
    {
        mac::tcc_stale_scan(home, own)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (home, own);
        Vec::new()
    }
}

pub fn tcc_reset(
    home: &std::path::Path,
    own: &OwnGrants<'_>,
    items: Vec<ResetItem>,
) -> Vec<ResetOutcome> {
    #[cfg(target_os = "macos")]
    {
        mac::tcc_reset(home, own, items)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (home, own, items);
        Vec::new()
    }
}

#[cfg(windows)]
mod win {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const PUSH_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\PushNotifications";
    const APP_NOTIFICATIONS: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";

    fn user() -> RegKey {
        RegKey::predef(HKEY_CURRENT_USER)
    }

    pub(super) fn starts_with_windows(run_value: &str) -> &'static str {
        match user().open_subkey_with_flags(RUN_KEY, KEY_READ) {
            Ok(run) => {
                if run.get_value::<String, _>(run_value).is_ok() {
                    "granted"
                } else {
                    "off"
                }
            }
            Err(_) => "unknown",
        }
    }

    pub(super) fn notifications(name_fragment: &str) -> &'static str {
        let account_off = user()
            .open_subkey_with_flags(PUSH_KEY, KEY_READ)
            .ok()
            .and_then(|key| key.get_value::<u32, _>("ToastEnabled").ok())
            == Some(0);
        let app_off = user()
            .open_subkey_with_flags(APP_NOTIFICATIONS, KEY_READ)
            .map(|settings| {
                settings.enum_keys().flatten().any(|name| {
                    name.to_lowercase().contains(name_fragment)
                        && settings
                            .open_subkey_with_flags(&name, KEY_READ)
                            .ok()
                            .and_then(|key| key.get_value::<u32, _>("Enabled").ok())
                            == Some(0)
                })
            })
            .unwrap_or(false);
        if account_off || app_off {
            "needsApproval"
        } else {
            "granted"
        }
    }
}

/// `granted` when the user's Run key holds `run_value`, `off` when it does not, else `unknown`.
#[cfg(windows)]
pub fn starts_with_windows(run_value: &str) -> &'static str {
    win::starts_with_windows(run_value)
}

/// `needsApproval` when notifications are off for the account, or for a sender whose lower-cased
/// name contains `name_fragment` (given in lower case).
#[cfg(windows)]
pub fn windows_notifications(name_fragment: &str) -> &'static str {
    win::notifications(name_fragment)
}

#[cfg(windows)]
pub fn open_windows_permission(id: &str) -> Result<(), String> {
    let uri = match id {
        "notifications" => "ms-settings:notifications",
        "startup" => "ms-settings:startupapps",
        _ => return Err("Unknown permission.".to_string()),
    };
    rightkit_child_process::open_url(uri).map_err(|e| e.to_string())
}

/// Open the system page for local network access (macOS) or the firewall (Windows).
pub fn open_local_network_settings() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        rightkit_child_process::open_url(
            "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork",
        )
        .map_err(|e| e.to_string())
    }
    #[cfg(windows)]
    {
        let mut command = rightkit_child_process::OwnedCommand::new("control.exe");
        command
            .command_mut()
            .arg("firewall.cpl")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command
            .spawn_uncontained_detached()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Err("Not needed on this system.".to_string())
    }
}

#[cfg(test)]
mod attention_tests {
    use super::{PermissionCache, PermissionStates};
    use std::sync::atomic::Ordering;

    #[test]
    fn a_change_of_attention_is_reported_once() {
        let cache = PermissionCache::new();
        let mut seen = false;
        assert!(!cache.attention_changed(&mut seen));
        cache.attention.store(true, Ordering::Relaxed);
        assert!(cache.attention_changed(&mut seen));
        assert!(seen);
        assert!(!cache.attention_changed(&mut seen));
        cache.attention.store(false, Ordering::Relaxed);
        assert!(cache.attention_changed(&mut seen));
        assert!(!seen);
    }

    fn rows(notifications: &'static str) -> PermissionStates {
        PermissionStates {
            startup: "off",
            notifications,
            firewall: "off",
        }
    }

    #[test]
    fn a_slow_read_does_not_block_another_query() {
        use std::sync::mpsc;
        use std::time::Duration;
        let cache = &PermissionCache::new();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(move || {
                cache.read(false, Duration::from_secs(60), || {
                    let _ = started_tx.send(());
                    let _ = release_rx.recv();
                    rows("granted")
                })
            });
            let _ = started_rx.recv();
            s.spawn(move || {
                let got = cache.read(true, Duration::from_secs(60), || rows("off"));
                let _ = done_tx.send(got);
            });
            let got = done_rx.recv_timeout(Duration::from_secs(5)).ok();
            let _ = release_tx.send(());
            assert_eq!(got, Some(rows("off")));
        });
    }
}

#[cfg(all(test, target_os = "macos"))]
mod stale_tests {
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_path_behind_an_unreadable_folder_is_not_reported_missing() {
        let root = std::env::temp_dir().join(format!("rightkit-perm-{}", std::process::id()));
        let locked = root.join("locked");
        let app = locked.join("App.app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let missing = super::mac::path_missing(&app.to_string_lossy());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!missing);
    }
}
