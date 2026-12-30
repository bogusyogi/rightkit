//! Agent inbox records, routing rules, quiet hours and shared state storage.
//! Hosts supply the state directory once through [`configure`].

use serde::{Deserialize, Serialize};

pub mod inbox;

/// Host-specific names the attention routes use. Install once at startup with
/// [`configure`]; until then [`AttentionConfig::default`] applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionConfig {
    /// Hidden per-workspace state directory holding `notifications.json` and
    /// `attention/` (for example `.myapp`).
    pub state_dir: String,
    /// Request header carrying a lowered source trust (`untrusted`,
    /// `remote-agent-untrusted`, `tool-untrusted`); such requests are refused.
    pub source_trust_header: String,
    /// `source` reported for notification rows that do not name one.
    pub default_source: String,
}

impl Default for AttentionConfig {
    fn default() -> Self {
        Self {
            state_dir: ".rightkit".to_string(),
            source_trust_header: "x-rightkit-agent-source-trust".to_string(),
            default_source: "agent".to_string(),
        }
    }
}

static CONFIG: std::sync::OnceLock<AttentionConfig> = std::sync::OnceLock::new();

/// Install the host's [`AttentionConfig`]. Only the first call takes effect;
/// returns `false` if a configuration was already installed or read.
pub fn configure(config: AttentionConfig) -> bool {
    CONFIG.set(config).is_ok()
}

pub fn config() -> &'static AttentionConfig {
    CONFIG.get_or_init(AttentionConfig::default)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuietHoursWindow {
    pub start: String,
    pub end: String,
    pub timezone: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuietHoursResponse {
    pub workspace_root: String,
    pub enabled: bool,
    pub windows: Vec<QuietHoursWindow>,
}

pub fn attention_dir(workspace_root: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(workspace_root)
        .join(&config().state_dir)
        .join("attention")
}

pub fn quiet_hours_path(workspace_root: &str) -> std::path::PathBuf {
    attention_dir(workspace_root).join("quiet-hours.json")
}

/// Reads a JSON state file. A missing file is `None`. A file whose text is not UTF-8 or does not
/// parse is damaged: it is set aside (see `set_aside_damaged`) before `None` is returned
/// (orchestration rules 23, 33). A file the system would not read just now is `None` and stays
/// where it is; a caller that writes afterwards reads through [`read_for_update`].
pub fn read_json<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            if error.kind() == std::io::ErrorKind::InvalidData {
                set_aside_damaged(path);
            }
            return None;
        }
    };
    match serde_json::from_str::<T>(&raw) {
        Ok(value) => Some(value),
        Err(_) => {
            set_aside_damaged(path);
            None
        }
    }
}

/// Moves a damaged state file to `<name>.damaged-<unix seconds>` (with `-1`,
/// `-2`, ... when that name is taken). Best effort: a failed rename leaves the
/// file where it is.
fn set_aside_damaged(path: &std::path::Path) -> Option<std::path::PathBuf> {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file()) {
        return None;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let base = path.file_name()?.to_string_lossy().into_owned();
    for attempt in 0..100u32 {
        let name = if attempt == 0 {
            format!("{base}.damaged-{stamp}")
        } else {
            format!("{base}.damaged-{stamp}-{attempt}")
        };
        let to = path.with_file_name(name);
        if to.exists() {
            continue;
        }
        if std::fs::rename(path, &to).is_ok() {
            return Some(to);
        }
        return None;
    }
    None
}

/// A state file read to be changed and written back: the default when the file is missing, and a
/// damaged file is set aside first. A file that is still there after that (it could not be read or
/// set aside) is an error, so nothing is written over it.
pub fn read_for_update<T: Default + serde::de::DeserializeOwned>(
    path: &std::path::Path,
) -> Result<T, String> {
    match read_json::<T>(path) {
        Some(value) => Ok(value),
        None if path.exists() => Err(format!("'{}' could not be read", path.display())),
        None => Ok(T::default()),
    }
}

static ATTENTION_STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Serialises read-modify-write cycles on the attention files (notifications, snooze map), so two
/// concurrent requests cannot lose each other's update. Hold it across the whole cycle.
pub fn lock_attention_state() -> std::sync::MutexGuard<'static, ()> {
    ATTENTION_STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn write_json<T: Serialize>(path: &std::path::Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create dir '{}': {e}", parent.display()))?;
    }
    rightkit_fs::atomic_write(
        path,
        serde_json::to_string_pretty(value)
            .unwrap_or_default()
            .as_bytes(),
    )
    .map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

pub fn load_quiet_hours(workspace_root: &str) -> QuietHoursResponse {
    let path = quiet_hours_path(workspace_root);
    read_json::<QuietHoursResponse>(&path).unwrap_or_else(|| QuietHoursResponse {
        workspace_root: workspace_root.to_string(),
        enabled: false,
        windows: Vec::new(),
    })
}

/// The offset (seconds, east positive) of a quiet-hours window's zone at `unix`, from
/// `rightkit_time::zones::offset_at`. A window naming no zone is read as UTC. A zone that table
/// does not cover (any zone but UTC, Asia/Kolkata, Europe/London, America/New_York, or a DST
/// zone outside 2026 and 2027) is also read as UTC, as every window was before zones were
/// honoured; this is a fallback, not a guess about the user's zone. Pass it as `offset_for`.
pub fn zone_offset_secs(zone: Option<&str>, unix: i64) -> i32 {
    rightkit_time::zones::offset_at(zone.unwrap_or("UTC"), unix).unwrap_or(0)
}

/// If quiet hours are in force for `workspace_root` at `now_seconds`, the Unix second at which
/// they end (the first instant outside every window), reading each window in its own zone;
/// `None` when they are not enabled, not in force, or never end. Same rules as the inbox's
/// `inbox::quiet_hours_release_at`, over the stored settings.
pub fn quiet_hours_release_for_workspace(workspace_root: &str, now_seconds: u64) -> Option<u64> {
    let qh = load_quiet_hours(workspace_root);
    let now = i64::try_from(now_seconds).ok()?;
    inbox::quiet_hours_release_at(&qh, now, &zone_offset_secs).and_then(|t| u64::try_from(t).ok())
}

pub fn valid_hhmm(value: &str) -> bool {
    let Some((hours, minutes)) = value.split_once(':') else {
        return false;
    };
    hours.len() == 2
        && minutes.len() == 2
        && hours.parse::<u8>().is_ok_and(|hours| hours < 24)
        && minutes.parse::<u8>().is_ok_and(|minutes| minutes < 60)
}
