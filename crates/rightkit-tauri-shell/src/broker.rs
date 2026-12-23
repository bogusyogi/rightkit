//! Path broker: the renderer never names a file the user did not hand to the app.
//!
//! Mechanism: host `path_broker.rs` (granted file set, save-target grants with a bounded
//! write-target ring, one-shot recent-file tokens, stable per-file stream tokens, per-tab site
//! roots). Differences from the donor: errors are [`ShellError`] values, random ids come straight
//! from the OS entropy call with no extra crate, and the broker is a plain type any app can embed.
//!
//! Grants are made by Rust code (a file dialog result, a drag-drop, the launch argv, a recent-files
//! table). The renderer can only *use* grants: check a path, mint a stream id for a granted file,
//! trade a one-shot recent id. Nothing here lets the renderer grant an arbitrary path.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rightkit_fs::{fold_path_text, is_network_text, links_allowed};

use crate::error::ShellError;

/// Upper bound on live recent-file ids. Old ones are disposable (the renderer re-lists).
pub const KNOWN_TOKEN_CAP: usize = 256;
/// Ring of recently written save targets that `regrant_saved_target` may re-grant.
pub const WRITE_TARGET_RING_CAP: usize = 8;

#[derive(Default)]
struct KnownTokens {
    map: HashMap<String, PathBuf>,
    order: VecDeque<String>,
}

#[derive(Default)]
pub struct PathBroker {
    allowed: Mutex<HashSet<PathBuf>>,
    known: Mutex<KnownTokens>,
    stream_tokens: Mutex<HashMap<String, PathBuf>>,
    site_roots: Mutex<HashMap<String, PathBuf>>,
    recent_writes: Mutex<VecDeque<PathBuf>>,
    /// Name used in denial text ("through {name} first"); empty reads as "the app".
    app_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamTarget {
    pub path: PathBuf,
}

fn poisoned<T>(_: T) -> ShellError {
    ShellError::Other("path broker lock poisoned".into())
}

/// Display form of a normalised path (drops the Windows verbatim prefix).
pub fn path_to_string(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{stripped}");
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return stripped.to_string();
        }
    }
    raw.into_owned()
}

fn display_matches(path: &Path, display: &str) -> bool {
    let normalized = path_to_string(path);
    // Windows and macOS volumes are case-insensitive by default, so a differently-cased display
    // string must still match (a deleted file cannot be re-resolved to its true case).
    #[cfg(any(windows, target_os = "macos"))]
    {
        normalized.to_lowercase() == display.to_lowercase()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        normalized == display
    }
}

/// `path` by its text alone: one kind of slash, the Windows long-form prefix folded away, case
/// folded where [`display_matches`] folds it.
fn text_form(path: &str) -> String {
    let text = fold_path_text(path);
    if cfg!(any(windows, target_os = "macos")) {
        text.to_lowercase()
    } else {
        text
    }
}

/// Whether `path`, by its text alone, is `folder` or lies below it. A part that is only dots and
/// spaces refuses the whole path: Windows reads `.. ` as `..`. Nothing lies below a bare `\\`.
fn text_at_or_below(folder: &str, path: &str) -> bool {
    let climbs = |part: &str| !part.is_empty() && part.trim_matches(['.', ' ']).is_empty();
    let path = text_form(path);
    let folder = text_form(folder);
    let folder = folder.trim_end_matches('\\');
    !folder.is_empty()
        && !path.split('\\').any(climbs)
        && path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// Whether no link on the way to `path` leads to a network place outside `root`. Ask it before
/// `path` is resolved: on Windows that already contacts the server.
pub(crate) fn links_stay_in(root: &Path, path: &Path) -> bool {
    let root = path_to_string(root);
    links_allowed(path, &|target| text_at_or_below(&root, target))
}

/// For a path stored when it was opened, resolved and so free of links: refuse it when a link on it
/// now leads to another computer. Following the link would already contact that computer.
pub fn refuse_new_network_link(path: impl AsRef<Path>) -> Result<(), ShellError> {
    if links_allowed(path.as_ref(), &|_| false) {
        return Ok(());
    }
    Err(ShellError::BrokerDenied(
        "a link on the stored path leads to another computer".into(),
    ))
}

pub fn normalize_existing_file(path: impl AsRef<Path>) -> Result<PathBuf, ShellError> {
    let path = path.as_ref();
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(ShellError::FileNotFound("path is not a file".into()));
    }
    Ok(std::fs::canonicalize(path)?)
}

/// Canonical form of a path that may not exist yet (a save target): the parent must exist.
pub fn normalize_write_target(path: impl AsRef<Path>) -> Result<PathBuf, ShellError> {
    let path = path.as_ref();
    if path.as_os_str().is_empty() {
        return Err(ShellError::Invalid("empty path".into()));
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.is_dir() {
            return Err(ShellError::Invalid("path is a directory".into()));
        }
        return Ok(std::fs::canonicalize(path)?);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = std::fs::canonicalize(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| ShellError::Invalid("path has no file name".into()))?;
    Ok(parent.join(name))
}

fn random_id(prefix: &str) -> Result<String, ShellError> {
    let mut bytes = [0_u8; 16];
    crate::entropy::fill_entropy(&mut bytes)
        .map_err(|e| ShellError::Other(format!("entropy source unavailable: {e}")))?;
    let mut id = String::with_capacity(prefix.len() + 32);
    id.push_str(prefix);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(id, "{b:02x}");
    }
    Ok(id)
}

fn mint_unique<V>(map: &HashMap<String, V>, prefix: &str) -> Result<String, ShellError> {
    loop {
        let t = random_id(prefix)?;
        if !map.contains_key(&t) {
            return Ok(t);
        }
    }
}

/// Strip the macOS quarantine attribute from a file the user explicitly chose to open, so
/// Gatekeeper does not block later opens. Best effort; in-process `removexattr`, no fork.
#[cfg(target_os = "macos")]
fn clear_quarantine(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn removexattr(
            path: *const std::ffi::c_char,
            name: *const std::ffi::c_char,
            options: i32,
        ) -> i32;
    }
    const XATTR_NOFOLLOW: i32 = 0x0001;
    let Ok(p) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    // SAFETY: both pointers are valid NUL-terminated strings for the duration of the call; the
    // result (ENOATTR when the file was never quarantined) is intentionally ignored.
    unsafe {
        removexattr(p.as_ptr(), c"com.apple.quarantine".as_ptr(), XATTR_NOFOLLOW);
    }
}

impl PathBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `path`, by its text alone, is a granted network folder or lies below one. A part that
    /// is only dots and spaces refuses the whole path: Windows reads `.. ` as `..`. It never looks at
    /// the disk.
    pub(crate) fn below_granted_network_folder(&self, path: &str) -> bool {
        self.allowed.lock().is_ok_and(|allowed| {
            allowed.iter().any(|granted| {
                let granted = path_to_string(granted);
                is_network_text(&text_form(&granted)) && text_at_or_below(&granted, path)
            })
        })
    }

    /// Whether `path`, by its text alone, is a granted file or a folder at or above one. It never
    /// looks at the disk, so it can be asked about a network path before anything contacts the
    /// server.
    pub fn granted_at_or_above_by_text(&self, path: &str) -> bool {
        let wanted = text_form(path);
        let wanted = wanted.trim_end_matches('\\');
        let holds = |granted: &PathBuf| {
            text_form(&path_to_string(granted))
                .strip_prefix(wanted)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
        };
        !wanted.is_empty() && self.allowed.lock().is_ok_and(|a| a.iter().any(holds))
    }

    /// A broker whose denial text names the app ("open it through {app_name} first"), taken from
    /// the shell's `app_name` config. An empty name reads as "the app".
    pub fn with_app_name(app_name: &str) -> Self {
        Self {
            app_name: app_name.trim().to_owned(),
            ..Self::default()
        }
    }

    fn app(&self) -> &str {
        if self.app_name.is_empty() {
            "the app"
        } else {
            &self.app_name
        }
    }

    /// Grant an existing file the user chose. Returns the display path.
    pub fn grant_file(&self, path: impl AsRef<Path>) -> Result<String, ShellError> {
        let normalized = normalize_existing_file(path)?;
        #[cfg(target_os = "macos")]
        clear_quarantine(&normalized);
        self.grant_normalized(normalized)
    }

    /// Grant a path the user picked in a save dialog (it need not exist).
    pub fn grant_save_target(&self, path: impl AsRef<Path>) -> Result<String, ShellError> {
        self.grant_normalized(normalize_write_target(path)?)
    }

    pub fn grant_normalized(&self, path: PathBuf) -> Result<String, ShellError> {
        let display = path_to_string(&path);
        self.allowed.lock().map_err(poisoned)?.insert(path);
        Ok(display)
    }

    pub fn is_granted_normalized(&self, path: &Path) -> Result<bool, ShellError> {
        Ok(self.allowed.lock().map_err(poisoned)?.contains(path))
    }

    /// Looking at `\\server\share` on Windows contacts the server and can send it the login, so a
    /// renderer's network path must match by text something already granted or written, and so must
    /// the network place a link on a local path leads to.
    pub(crate) fn refuse_unopened_network(&self, path: &str) -> Result<(), ShellError> {
        let opened = !is_network_text(&text_form(path)) || self.granted_or_written_by_text(path)?;
        if opened && self.links_opened(path) {
            return Ok(());
        }
        Err(ShellError::BrokerDenied(format!(
            "path is not authorized; open it through {} first",
            self.app()
        )))
    }

    /// Whether every link on the way to `path` stays on this computer or leads to a network place the
    /// user opened. It reads the links and follows none.
    pub(crate) fn links_opened(&self, path: &str) -> bool {
        links_allowed(Path::new(path), &|target| {
            self.granted_at_or_above_by_text(target)
                || self.below_granted_network_folder(target)
                || self.granted_or_written_by_text(target).unwrap_or(false)
        })
    }

    /// Whether `path`, by its text alone, is a granted or just written file.
    fn granted_or_written_by_text(&self, path: &str) -> Result<bool, ShellError> {
        let wanted = text_form(path);
        let same = |p: &PathBuf| text_form(&path_to_string(p)) == wanted;
        Ok(self.allowed.lock().map_err(poisoned)?.iter().any(same)
            || self
                .recent_writes
                .lock()
                .map_err(poisoned)?
                .iter()
                .any(same))
    }

    /// Canonicalise `path` and require it to be a granted existing file.
    pub fn require_file(&self, path: &str) -> Result<String, ShellError> {
        self.refuse_unopened_network(path)?;
        let normalized = normalize_existing_file(path)?;
        if self.is_granted_normalized(&normalized)? {
            Ok(path_to_string(&normalized))
        } else {
            Err(ShellError::BrokerDenied(format!(
                "path is not authorized; open it through {} first",
                self.app()
            )))
        }
    }

    pub fn require_write_target(&self, path: &str) -> Result<String, ShellError> {
        self.refuse_unopened_network(path)?;
        let normalized = normalize_write_target(path)?;
        if self.is_granted_normalized(&normalized)? {
            Ok(path_to_string(&normalized))
        } else {
            Err(ShellError::BrokerDenied(format!(
                "path is not authorized; choose it through {} first",
                self.app()
            )))
        }
    }

    /// Record a path the app just wrote; evicts the oldest past [`WRITE_TARGET_RING_CAP`].
    pub fn record_write_target(&self, path: &Path) -> Result<(), ShellError> {
        let mut ring = self.recent_writes.lock().map_err(poisoned)?;
        ring.retain(|p| p != path);
        ring.push_back(path.to_path_buf());
        while ring.len() > WRITE_TARGET_RING_CAP {
            ring.pop_front();
        }
        Ok(())
    }

    pub fn was_recently_written(&self, path: &Path) -> Result<bool, ShellError> {
        Ok(self
            .recent_writes
            .lock()
            .map_err(poisoned)?
            .iter()
            .any(|p| p == path))
    }

    /// Re-grant a save-as target that was just written (so the renderer cannot ask for any
    /// existing path to be granted).
    pub fn regrant_saved_target(&self, path: &str) -> Result<String, ShellError> {
        self.refuse_unopened_network(path)?;
        let normalized = normalize_write_target(path)?;
        if !self.was_recently_written(&normalized)? {
            return Err(ShellError::BrokerDenied(format!(
                "path was not just written by the app; save it through {} first",
                self.app()
            )));
        }
        self.grant_normalized(normalized)
    }

    /// Mint a one-shot recent-file id for a stored path (re-canonicalised: older rows or platform
    /// spelling differences must not grant something later checks reject).
    /// A stored path held no link: one on it now that leads to another computer is refused unread.
    pub fn register_known_path(&self, path: &str) -> Result<String, ShellError> {
        refuse_new_network_link(path)?;
        let normalized = normalize_existing_file(path)?;
        let mut known = self.known.lock().map_err(poisoned)?;
        let id = mint_unique(&known.map, "known:")?;
        known.map.insert(id.clone(), normalized);
        known.order.push_back(id.clone());
        while known.order.len() > KNOWN_TOKEN_CAP {
            if let Some(old) = known.order.pop_front() {
                known.map.remove(&old);
            }
        }
        Ok(id)
    }

    /// Trade a recent-file id for a grant. One shot: replaying it fails.
    pub fn grant_known(&self, id: &str) -> Result<String, ShellError> {
        let normalized = self
            .known
            .lock()
            .map_err(poisoned)?
            .map
            .remove(id)
            .ok_or_else(|| {
                ShellError::BrokerDenied("unknown or already-used recent-file id".into())
            })?;
        self.grant_normalized(normalized)
    }

    /// Revoke a grant (its last tab closed) and every stream id for that file, so old stream URLs
    /// die now and never revive on reopen. Matches by display string, so a file deleted after
    /// opening is still revoked.
    pub fn revoke_path(&self, display: &str) -> Result<(), ShellError> {
        let mut revoked = Vec::new();
        self.allowed.lock().map_err(poisoned)?.retain(|p| {
            let keep = !display_matches(p, display);
            if !keep {
                revoked.push(p.clone());
            }
            keep
        });
        if !revoked.is_empty() {
            self.stream_tokens
                .lock()
                .map_err(poisoned)?
                .retain(|_, p| !revoked.iter().any(|r| r == p));
        }
        Ok(())
    }

    /// Opaque URL id for a granted file. One stable live id per file: re-reading after an atomic
    /// edit overlaps in-flight range requests, and rotating would 403 the URL still loading.
    pub fn grant_stream(&self, path: &str) -> Result<String, ShellError> {
        self.refuse_unopened_network(path)?;
        let normalized = normalize_existing_file(path)?;
        let allowed = self.allowed.lock().map_err(poisoned)?;
        if !allowed.contains(&normalized) {
            return Err(ShellError::BrokerDenied(format!(
                "path is not authorized; open it through {} first",
                self.app()
            )));
        }
        let mut streams = self.stream_tokens.lock().map_err(poisoned)?;
        if let Some((id, _)) = streams.iter().find(|(_, p)| *p == &normalized) {
            return Ok(id.clone());
        }
        let id = mint_unique(&streams, "stream-")?;
        streams.insert(id.clone(), normalized);
        Ok(id)
    }

    pub fn resolve_stream(&self, id: &str) -> Result<StreamTarget, ShellError> {
        let path = self
            .stream_tokens
            .lock()
            .map_err(poisoned)?
            .get(id)
            .cloned()
            .ok_or_else(|| ShellError::BrokerDenied("unknown or revoked stream id".into()))?;
        Ok(StreamTarget { path })
    }

    /// Opaque id for a directory the preview may read subresources from. Authorises only
    /// containment-checked reads through [`PathBroker::resolve_in_site_root`], never general
    /// document access. One id per grant (not deduplicated by directory) so two tabs on the same
    /// project do not revoke each other.
    pub fn grant_site_root(&self, dir: impl AsRef<Path>) -> Result<String, ShellError> {
        let dir = std::fs::canonicalize(dir.as_ref())?;
        if !dir.is_dir() {
            return Err(ShellError::Invalid("site root is not a directory".into()));
        }
        let mut roots = self.site_roots.lock().map_err(poisoned)?;
        let id = mint_unique(&roots, "site-")?;
        roots.insert(id.clone(), dir);
        Ok(id)
    }

    pub fn resolve_site_root(&self, id: &str) -> Result<PathBuf, ShellError> {
        self.site_roots
            .lock()
            .map_err(poisoned)?
            .get(id)
            .cloned()
            .ok_or_else(|| ShellError::BrokerDenied("unknown or revoked site root id".into()))
    }

    /// Resolve `relative` under a site root; refuses anything that escapes it (`..`, symlinks).
    pub fn resolve_in_site_root(&self, id: &str, relative: &str) -> Result<PathBuf, ShellError> {
        let root = self.resolve_site_root(id)?;
        let rel = relative.trim_start_matches('/');
        let escapes = rel.contains('\0')
            || Path::new(rel).components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::Prefix(_)
                        | std::path::Component::RootDir
                )
            });
        if escapes {
            return Err(ShellError::BrokerDenied(
                "path escapes the site root".into(),
            ));
        }
        let full = root.join(rel);
        if !links_stay_in(&root, &full) {
            return Err(ShellError::BrokerDenied(
                "path escapes the site root".into(),
            ));
        }
        let full = std::fs::canonicalize(full)?;
        if !full.starts_with(&root) {
            return Err(ShellError::BrokerDenied(
                "path escapes the site root".into(),
            ));
        }
        Ok(full)
    }

    pub fn revoke_site_root(&self, id: &str) -> Result<(), ShellError> {
        self.site_roots.lock().map_err(poisoned)?.remove(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &tempfile::TempDir, name: &str, body: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, body).unwrap();
        path
    }

    fn canonical(path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap()
    }

    fn has_random_hex_suffix(token: &str, prefix: &str) -> bool {
        let Some(suffix) = token.strip_prefix(prefix) else {
            return false;
        };
        suffix.len() == 32 && suffix.chars().all(|c| c.is_ascii_hexdigit())
    }

    #[test]
    fn known_token_does_not_grant_until_exchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(&dir, "known-token.txt", b"ok");
        let broker = PathBroker::default();

        let token = broker.register_known_path(path.to_str().unwrap()).unwrap();
        assert!(broker.require_file(path.to_str().unwrap()).is_err());

        let granted = broker.grant_known(&token).unwrap();
        assert_eq!(
            broker.require_file(path.to_str().unwrap()).unwrap(),
            granted
        );

        // One shot: replaying the exchanged token fails.
        assert!(broker.grant_known(&token).is_err());
    }

    #[test]
    fn stored_known_paths_are_canonicalized_before_granting() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("known-canonical-dir");
        std::fs::create_dir_all(&sub).unwrap();
        let path = sub.join("known-canonical.txt");
        std::fs::write(&path, "ok").unwrap();
        let non_canonical = sub
            .join("..")
            .join("known-canonical-dir")
            .join("known-canonical.txt");
        let broker = PathBroker::default();

        let token = broker
            .register_known_path(non_canonical.to_str().unwrap())
            .unwrap();
        let granted = broker.grant_known(&token).unwrap();

        assert_eq!(
            broker.require_file(path.to_str().unwrap()).unwrap(),
            granted
        );
    }

    #[test]
    fn stream_token_is_revoked_with_path_and_not_revived_by_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(&dir, "stream-token.pdf", b"%PDF-1.7\n");
        let broker = PathBroker::default();

        let granted = broker.grant_file(&path).unwrap();
        let id = broker.grant_stream(&granted).unwrap();
        assert_eq!(broker.resolve_stream(&id).unwrap().path, canonical(&path));

        broker.revoke_path(&granted).unwrap();
        assert!(broker.resolve_stream(&id).is_err());

        // Reopening the same file grants it again, but the old stream id stays dead.
        broker.grant_file(&path).unwrap();
        assert!(broker.require_file(path.to_str().unwrap()).is_ok());
        assert!(broker.resolve_stream(&id).is_err());
    }

    #[test]
    fn site_root_token_resolves_until_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let broker = PathBroker::default();

        let token = broker.grant_site_root(dir.path()).unwrap();
        assert!(has_random_hex_suffix(&token, "site-"));
        assert_eq!(
            broker.resolve_site_root(&token).unwrap(),
            canonical(dir.path())
        );

        broker.revoke_site_root(&token).unwrap();
        // A closed tab's URLs must die with it: the same token never resolves again.
        assert!(broker.resolve_site_root(&token).is_err());
        broker.revoke_site_root(&token).unwrap(); // idempotent
    }

    #[test]
    fn site_root_grant_is_not_a_file_grant() {
        let dir = tempfile::tempdir().unwrap();
        let secret = fixture(&dir, "secret.txt", b"s");
        let broker = PathBroker::default();

        broker.grant_site_root(dir.path()).unwrap();

        // A site root widens only the containment-checked, MIME-allowlisted site scheme. It must not
        // make arbitrary files in the tree readable through the document commands.
        assert!(broker.require_file(secret.to_str().unwrap()).is_err());
    }

    #[test]
    fn two_tabs_on_one_root_get_independent_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let broker = PathBroker::default();

        let tab_a = broker.grant_site_root(dir.path()).unwrap();
        let tab_b = broker.grant_site_root(dir.path()).unwrap();
        assert_ne!(tab_a, tab_b);

        broker.revoke_site_root(&tab_a).unwrap();

        // Closing one tab must not tear down another tab open on the same project.
        assert!(broker.resolve_site_root(&tab_a).is_err());
        assert!(broker.resolve_site_root(&tab_b).is_ok());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn revoke_ignores_case_on_case_insensitive_platforms() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(&dir, "Case-Revoke.txt", b"ok");
        let broker = PathBroker::default();
        let display = broker.grant_file(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        broker.revoke_path(&display.to_uppercase()).unwrap();
        let normalized = std::fs::canonicalize(dir.path())
            .unwrap()
            .join("Case-Revoke.txt");
        assert!(!broker.is_granted_normalized(&normalized).unwrap());
    }
}

#[cfg(test)]
mod restored_tests {
    use super::*;

    #[test]
    fn the_broker_works_as_a_plain_library_type_without_any_plugin() {
        // No Tauri app, no plugin: an app that owns its own commands can still use grants, stream ids,
        // site roots and recovery authority directly.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.pdf");
        std::fs::write(&file, b"%PDF").unwrap();
        let broker = PathBroker::new();

        let display = broker.grant_file(&file).unwrap();
        assert!(broker.require_file(&display).is_ok());
        let id = broker.grant_stream(&display).unwrap();
        assert!(broker.resolve_stream(&id).is_ok());
        let root = broker.grant_site_root(dir.path()).unwrap();
        assert!(broker.resolve_site_root(&root).is_ok());
        broker.revoke_path(&display).unwrap();
        assert!(broker.resolve_stream(&id).is_err());
    }
}

#[cfg(test)]
mod network_path_tests {
    use super::*;

    #[test]
    fn a_folder_at_or_above_an_opened_file_is_known_by_text() {
        let broker = PathBroker::new();
        assert!(!broker.granted_at_or_above_by_text(r"\\server"));
        broker
            .allowed
            .lock()
            .unwrap()
            .insert(PathBuf::from(r"\\server\share\docs\a.md"));
        for path in [
            r"\\server\share\docs\a.md",
            "//server/share/docs/",
            r"\\?\UNC\server\share",
        ] {
            assert!(broker.granted_at_or_above_by_text(path), "{path}");
        }
        for path in [
            r"\\server\share\doc",
            r"\\server\share\docs\sub",
            r"\\evil\share",
            r"\\",
            "",
        ] {
            assert!(!broker.granted_at_or_above_by_text(path), "{path}");
        }
    }

    #[test]
    fn unopened_network_paths_are_refused_by_text() {
        let broker = PathBroker::new();
        for path in [
            r"\\server\share\a.md",
            "//server/share/a.md",
            r"\/server/share/a.md",
            r"/\server\share\a.md",
            r"\\?\UNC\server\share\a.md",
            r"\\.\pipe\x",
            "//?/C:/../UNC/server/share/a.md",
            r"\\?\::{208D2C60-3AEA-1069-A2D7-08002B30309D}\\\evil\share",
        ] {
            // A disk look would answer with a not-found or I/O error instead.
            for result in [
                broker.require_file(path),
                broker.require_write_target(path),
                broker.regrant_saved_target(path),
                broker.grant_stream(path),
            ] {
                assert!(
                    matches!(result, Err(ShellError::BrokerDenied(_))),
                    "{path}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn a_granted_network_path_passes_the_text_check_and_cannot_be_climbed_from() {
        let broker = PathBroker::new();
        broker
            .grant_normalized(PathBuf::from(r"\\?\UNC\server\share\docs\a.md"))
            .unwrap();
        for path in [r"\\server\share\docs\a.md", "//server/share/docs/a.md"] {
            assert!(broker.refuse_unopened_network(path).is_ok(), "{path}");
        }
        for path in [
            r"\\server\share\docs\..\a.md",
            r"\\server\share\docs\a.md\..\..\b.md",
            r"\\server\share\other.md",
        ] {
            assert!(broker.refuse_unopened_network(path).is_err(), "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_an_unopened_share_is_refused_before_it_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        // A link to a share is told apart by its text on every system.
        std::os::unix::fs::symlink("//evil/share", dir.path().join("x")).unwrap();
        let path = dir.path().join("x/a.md");
        let path = path.to_str().unwrap();
        let broker = PathBroker::new();
        let token = broker.grant_site_root(dir.path()).unwrap();
        // Following the link would answer with a not-found error instead.
        for result in [
            broker.require_file(path),
            broker.require_write_target(path),
            broker.regrant_saved_target(path),
            broker.grant_stream(path),
            broker.register_known_path(path),
            broker
                .resolve_in_site_root(&token, "x/a.md")
                .map(|p| path_to_string(&p)),
        ] {
            assert!(
                matches!(result, Err(ShellError::BrokerDenied(_))),
                "{result:?}"
            );
        }
        broker
            .grant_normalized(PathBuf::from("//evil/share/a.md"))
            .unwrap();
        assert!(broker.refuse_unopened_network(path).is_ok());
    }

    #[test]
    fn a_local_path_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.md");
        std::fs::write(&file, "x").unwrap();
        let broker = PathBroker::new();
        let granted = broker.grant_file(&file).unwrap();
        assert_eq!(broker.require_file(&granted).unwrap(), granted);
    }
}
