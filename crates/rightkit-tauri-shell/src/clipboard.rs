//! Rich clipboard for the shell: the typed "what did the person copy" contract for paste and
//! open-from-clipboard, over the runtime-neutral `rightkit-clipboard` (rightkit#956), which owns the
//! raw transaction API (text, HTML, PNG, file lists and app-defined formats on macOS and Windows).
//!
//! Mechanisms: host `clipboard` + delivery (text/HTML/image, paste-sequence discipline),
//! host file grants (paths, not bytes) and host `commands/clipboard.rs` (typed
//! files/image/text/empty result, CF_DIB to BMP, temp-file grants, one-hour purge).
//!
//! * [`read`] / [`write()`] are the raw transaction API, re-exported from `rightkit-clipboard`.
//! * [`take_item`] is the typed contract the `rk_shell_clipboard_item` command returns. Priority is
//!   files, then a bitmap (written to a granted temp file), then text, then nothing. Files and
//!   temp images are granted through the [`PathBroker`]; nothing else reaches the renderer.
//!   [`item_from_snapshot`] runs the same policy on any snapshot, so it is testable on every host.
//! * [`take_item_from_with`] is [`take_item_with`] for an explicit [`Board`]. A `Board::Named` read
//!   touches only that private pasteboard (macOS); Windows has no private clipboard, so a named
//!   board is rejected there.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::broker::PathBroker;
use crate::error::ShellError;

pub use rightkit_clipboard::{
    clipboard_temp_dir, dib_to_bmp, formats, named_board_refusal, purge_stale, read, read_with,
    write, Board, ClipboardContent, ClipboardImage, ClipboardOptions, ClipboardSnapshot,
    ImagePreference, DEFAULT_PURGE_AFTER,
};
use rightkit_clipboard::{platform_snapshot, ConcealedGuard};

/// The secret the shell last put on the general clipboard, as a keyed hash
/// ([`rightkit_clipboard::ConcealedGuard`]). The shell manages one for the `clipboard_*_secret`
/// commands and clears it at exit, before it stops the engine.
#[derive(Default)]
pub struct SecretClipboard(ConcealedGuard);

impl SecretClipboard {
    pub(crate) fn copy(&self, value: &str) -> Result<(), String> {
        self.0.copy(&Board::General, value)
    }

    /// `false` when nothing was copied here, or something else is on the clipboard now.
    pub(crate) fn clear(&self) -> Result<bool, String> {
        self.0.clear_if_unchanged(&Board::General)
    }
}

/// Typed result of reading the clipboard for an "open" or "paste" action. Serialises as
/// `{"kind": "files" | "image" | "text" | "none", ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ClipboardItem {
    /// Files copied in the file manager. Each path is granted to the broker.
    Files { paths: Vec<String> },
    /// A bitmap, written to a granted temp file (`.png` when the clipboard had PNG, else `.bmp`).
    Image { path: String },
    /// Plain Unicode text.
    Text { text: String },
    /// Nothing usable.
    None,
}

/// Clipboard temp-file policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipboardPolicy {
    /// Temp files older than this are removed before a new one is written.
    pub purge_after: Duration,
}

impl Default for ClipboardPolicy {
    fn default() -> Self {
        Self {
            purge_after: DEFAULT_PURGE_AFTER,
        }
    }
}

/// Read the clipboard and apply the priority policy: files, then a bitmap, then text.
pub fn take_item(
    broker: &PathBroker,
    temp_dir: &Path,
    policy: ClipboardPolicy,
) -> Result<ClipboardItem, ShellError> {
    take_item_with(broker, temp_dir, policy, &ClipboardOptions::default())
}

/// [`take_item`] with explicit [`ClipboardOptions`] (for example `DibFirst` on Windows). Reads the
/// general clipboard: it is [`take_item_from_with`] for `Board::General`.
pub fn take_item_with(
    broker: &PathBroker,
    temp_dir: &Path,
    policy: ClipboardPolicy,
    options: &ClipboardOptions,
) -> Result<ClipboardItem, ShellError> {
    take_item_from_with(&Board::General, broker, temp_dir, policy, options)
}

/// [`take_item_with`] for an explicit [`Board`].
///
/// `Board::General` is the user's clipboard and behaves exactly as [`take_item_with`].
/// `Board::Named` reads only that private pasteboard (macOS): the AppleScript fallbacks for a file
/// URL without a path and for a PNG coerced from a TIFF are skipped, because AppleScript can only
/// see the general clipboard, and no failure or empty result falls through to it. A missing
/// representation yields [`ClipboardItem::None`] or an error for the named board, never the user's
/// clipboard. A name in the `Apple CFPasteboard ...` family (the system boards, including the
/// general one) is rejected. On Windows and other platforms a named board is rejected with the
/// reader's error, since there is no private clipboard.
pub fn take_item_from_with(
    board: &Board,
    broker: &PathBroker,
    temp_dir: &Path,
    policy: ClipboardPolicy,
    options: &ClipboardOptions,
) -> Result<ClipboardItem, ShellError> {
    let snapshot = platform_snapshot(board, temp_dir, options).map_err(ShellError::from)?;
    item_from_snapshot(&snapshot, broker, temp_dir, policy)
}

/// QA-only control-command helpers for private pasteboards (feature `qa-probes`).
#[cfg(feature = "qa-probes")]
pub mod qa;

/// One clipboard command at a time, so a page cannot replace what is being judged.
static PAGE_CLIPBOARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The format that marks files a page of this app put on the clipboard.
fn page_marker(app_id: &str) -> String {
    format!("com.rightkit.page-written.{app_id}")
}

/// Whether `format` is the mark. Windows keeps the first spelling it saw, in any letter case.
fn is_page_marker(app_id: &str, format: &str) -> bool {
    format.eq_ignore_ascii_case(&page_marker(app_id))
}

/// Mark files a page writes, and custom formats, which can name files too: [`take_page_item`] must
/// not take them for files the person copied.
fn mark_page_content(app_id: &str, content: &mut ClipboardContent) {
    if content.files.is_empty() && content.custom.is_empty() {
        return;
    }
    content
        .custom
        .retain(|name, _| !is_page_marker(app_id, name));
    content.custom.insert(page_marker(app_id), vec![1]);
}

/// [`write()`] for a page, with the mark on what could name files.
pub(crate) fn write_from_page(
    app_id: &str,
    board: &Board,
    mut content: ClipboardContent,
) -> Result<(), String> {
    let _one = PAGE_CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
    mark_page_content(app_id, &mut content);
    write(board, &content)
}

/// [`take_item_with`] for a page: files the page itself put on the clipboard are answered only when
/// they are open already. Otherwise a page could open any file by copying its name.
pub(crate) fn take_page_item(
    app_id: &str,
    broker: &PathBroker,
    temp_dir: &Path,
    policy: ClipboardPolicy,
    options: &ClipboardOptions,
) -> Result<ClipboardItem, ShellError> {
    let _one = PAGE_CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
    // Formats that cannot be read count as marked.
    let marked =
        formats(&Board::General).map_or(true, |all| all.iter().any(|f| is_page_marker(app_id, f)));
    let mut snapshot =
        platform_snapshot(&Board::General, temp_dir, options).map_err(ShellError::from)?;
    if marked {
        keep_open_files(&mut snapshot, broker);
    }
    item_from_snapshot(&snapshot, broker, temp_dir, policy)
}

fn keep_open_files(snapshot: &mut ClipboardSnapshot, broker: &PathBroker) {
    snapshot
        .files
        .retain(|file| broker.require_file(&file.to_string_lossy()).is_ok());
}

/// Apply the priority policy to a snapshot: grant the files that exist, write a bitmap to a granted
/// temp file, otherwise return non-empty text. Old temp files are purged first.
pub fn item_from_snapshot(
    snapshot: &ClipboardSnapshot,
    broker: &PathBroker,
    temp_dir: &Path,
    policy: ClipboardPolicy,
) -> Result<ClipboardItem, ShellError> {
    if temp_dir.is_dir() {
        purge_stale(temp_dir, policy.purge_after);
    }
    let granted: Vec<String> = snapshot
        .files
        .iter()
        .filter_map(|p| broker.grant_file(p).ok())
        .collect();
    if !granted.is_empty() {
        return Ok(ClipboardItem::Files { paths: granted });
    }
    if let Some(image) = snapshot.image.as_ref().filter(|i| !i.bytes.is_empty()) {
        let path = write_temp(temp_dir, &image.extension, &image.bytes)?;
        return match broker.grant_file(&path) {
            Ok(display) => Ok(ClipboardItem::Image { path: display }),
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                Err(e)
            }
        };
    }
    match snapshot.text.as_deref() {
        Some(text) if !text.is_empty() => Ok(ClipboardItem::Text {
            text: text.to_owned(),
        }),
        _ => Ok(ClipboardItem::None),
    }
}

/// Write `bytes` to a fresh `clipboard-<stamp>.<ext>` file in `dir` (created if needed).
fn write_temp(dir: &Path, extension: &str, bytes: &[u8]) -> Result<PathBuf, ShellError> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let ext: String = extension
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    for _ in 0..8 {
        let path = dir.join(format!("clipboard-{}.{ext}", unique_stamp()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(ShellError::Other(
        "could not create a clipboard temp file".into(),
    ))
}

fn unique_stamp() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos}-{}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod secret_tests {
    use super::*;

    #[test]
    fn nothing_copied_here_means_nothing_is_cleared() {
        // The person's own clipboard is never touched: no hash is held, so no board is opened.
        assert_eq!(SecretClipboard::default().clear(), Ok(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    fn named() -> Board {
        Board::Named("rightkit-shell-test-unit".into())
    }

    #[test]
    fn system_pasteboard_names_are_refused() {
        for name in [
            "Apple CFPasteboard general",
            "Apple CFPasteboard find",
            "Apple CFPasteboard drag",
            "apple cfpasteboard general",
            "  Apple CFPasteboard general",
            "",
            "   ",
        ] {
            assert!(named_board_refusal(name).is_some(), "{name:?}");
        }
        assert!(named_board_refusal("rightkit-shell-test-1-0").is_none());
        assert!(named_board_refusal("viewright-paste-test").is_none());
    }

    /// The system-board alias is refused by every raw entry point on every platform, before any
    /// pasteboard is touched (macOS) or because named boards do not exist (elsewhere).
    #[test]
    fn the_general_board_alias_is_unreachable_through_a_name() {
        let alias = Board::Named("Apple CFPasteboard general".into());
        assert!(read(&alias).is_err());
        assert!(formats(&alias).is_err());
        let content = ClipboardContent {
            text: Some("must never be written".into()),
            ..ClipboardContent::default()
        };
        assert!(write(&alias, &content).is_err());
        let dir = std::env::temp_dir().join("rightkit-shell-test-alias-unused");
        assert!(take_item_from_with(
            &alias,
            &PathBroker::new(),
            &dir,
            ClipboardPolicy::default(),
            &ClipboardOptions::default(),
        )
        .is_err());
        assert!(!dir.exists());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_named_board_is_rejected_where_there_is_no_private_clipboard() {
        let dir = std::env::temp_dir().join("rightkit-shell-test-named-unused");
        let result = take_item_from_with(
            &named(),
            &PathBroker::new(),
            &dir,
            ClipboardPolicy::default(),
            &ClipboardOptions::default(),
        );
        assert!(result.is_err(), "{result:?}");
        assert!(!dir.exists());
    }
}

#[cfg(test)]
mod restored_tests {
    use super::*;
    use crate::broker::PathBroker;

    /// A 1x1 24-bit DIB: a 40-byte BITMAPINFOHEADER and one padded pixel row.
    fn one_pixel_dib() -> Vec<u8> {
        let mut dib = vec![0u8; 40];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        dib.extend_from_slice(&[0, 0, 255, 0]);
        dib
    }

    #[test]
    fn files_a_page_writes_are_marked_whatever_formats_it_adds() {
        let own = page_marker("app").to_uppercase();
        assert!(is_page_marker("app", &own));
        for (files, custom) in [
            (vec!["/a.md".to_string()], None),
            (vec!["/a.md".to_string()], Some(own)),
            (Vec::new(), Some("public.file-url".to_string())),
        ] {
            let mut content = ClipboardContent {
                files,
                custom: custom.into_iter().map(|name| (name, vec![0])).collect(),
                ..Default::default()
            };
            mark_page_content("app", &mut content);
            let marks: Vec<&String> = content
                .custom
                .keys()
                .filter(|name| is_page_marker("app", name))
                .collect();
            assert_eq!(marks, [&page_marker("app")]);
        }
        let mut text = ClipboardContent {
            text: Some("x".into()),
            ..Default::default()
        };
        mark_page_content("app", &mut text);
        assert!(text.custom.is_empty());
    }

    #[test]
    fn a_page_cannot_open_a_file_by_copying_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let (open, closed) = (dir.path().join("open.txt"), dir.path().join("closed.txt"));
        std::fs::write(&open, "x").unwrap();
        std::fs::write(&closed, "x").unwrap();
        let broker = PathBroker::default();
        broker.grant_file(&open).unwrap();
        let mut snapshot = ClipboardSnapshot {
            files: vec![closed, r"\\evil\share\a.md".into(), open.clone()],
            ..Default::default()
        };
        keep_open_files(&mut snapshot, &broker);
        assert_eq!(snapshot.files, [open]);
    }

    #[test]
    fn clipboard_priority_is_files_then_image_then_text() {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path().join("temp");
        let file = dir.path().join("note.txt");
        std::fs::write(&file, "hello").unwrap();
        let broker = PathBroker::default();
        let policy = ClipboardPolicy::default();

        let files = ClipboardSnapshot {
            files: vec![file.clone()],
            image: Some(ClipboardImage {
                extension: "png".into(),
                bytes: vec![1, 2, 3],
            }),
            text: Some("ignored".into()),
        };
        match item_from_snapshot(&files, &broker, &temp, policy).unwrap() {
            ClipboardItem::Files { paths } => {
                assert_eq!(paths.len(), 1);
                assert!(
                    broker.require_file(&paths[0]).is_ok(),
                    "file must be granted"
                );
            }
            other => panic!("files must win, got {other:?}"),
        }

        let image_only = ClipboardSnapshot {
            image: Some(ClipboardImage {
                extension: "bmp".into(),
                bytes: one_pixel_dib(),
            }),
            text: Some("ignored".into()),
            ..Default::default()
        };
        let path = match item_from_snapshot(&image_only, &broker, &temp, policy).unwrap() {
            ClipboardItem::Image { path } => path,
            other => panic!("image must beat text, got {other:?}"),
        };
        assert!(path.ends_with(".bmp"));
        assert_eq!(std::fs::read(&path).unwrap(), one_pixel_dib());
        assert!(
            broker.require_file(&path).is_ok(),
            "temp image must be granted"
        );

        let text = ClipboardSnapshot {
            text: Some("hi".into()),
            ..Default::default()
        };
        assert_eq!(
            item_from_snapshot(&text, &broker, &temp, policy).unwrap(),
            ClipboardItem::Text { text: "hi".into() }
        );
        let empty_text = ClipboardSnapshot {
            text: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(
            item_from_snapshot(&empty_text, &broker, &temp, policy).unwrap(),
            ClipboardItem::None
        );
    }

    #[test]
    fn clipboard_items_serialise_with_a_kind_tag() {
        assert_eq!(
            serde_json::to_value(ClipboardItem::None).unwrap(),
            serde_json::json!({"kind": "none"})
        );
        assert_eq!(
            serde_json::to_value(ClipboardItem::Image {
                path: "/tmp/x.png".into()
            })
            .unwrap(),
            serde_json::json!({"kind": "image", "path": "/tmp/x.png"})
        );
    }
}
