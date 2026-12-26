//! Path grants: which file paths the webview may read or write. This is the security boundary of
//! a viewer, so its rules (canonicalized exact-path grants, save-target ring, one-shot recent-file
//! tokens, one stable stream token per file, per-tab site roots, revocation that kills stream
//! tokens for good) live in `rightkit_tauri_shell::broker`, where they are shared and tested.
//!
//! This adapter only keeps the method names, `String` errors and denial wording of the document
//! commands. It adds no rule of its own: every grant, check and revocation is the upstream one.
//! Use [`PathBroker::upstream`] where a `rightkit_tauri_shell` helper wants the shared type.

use std::path::{Path, PathBuf};

use rightkit_tauri_shell::broker as rk;
use rightkit_tauri_shell::ShellError;

use crate::PathGrants;

pub use rk::path_to_string;

/// The upstream broker is built `with_app_name`, so its denials already say
/// "through <app> first".
fn text(error: ShellError) -> String {
    error.message().to_string()
}

/// A denied lookup keeps the "token" wording (upstream says "id"); any other failure
/// (a poisoned lock) passes through unchanged.
fn denied_as(error: ShellError, message: &str) -> String {
    match error {
        ShellError::BrokerDenied(_) => message.to_string(),
        other => text(other),
    }
}

pub fn normalize_existing_file(path: impl AsRef<Path>) -> Result<PathBuf, String> {
    rk::normalize_existing_file(path).map_err(text)
}

pub struct PathBroker {
    upstream: std::sync::Arc<rk::PathBroker>,
    app_name: &'static str,
}

impl PathBroker {
    /// Wraps the broker the shell owns, so shell commands (recovery, clipboard) and the document
    /// commands share one set of grants. `app_name` is the name the upstream broker was built with.
    pub fn shared(upstream: std::sync::Arc<rk::PathBroker>, app_name: &'static str) -> Self {
        Self { upstream, app_name }
    }

    /// The shared broker, for `rightkit_tauri_shell` helpers (site scheme, recovery) that take one.
    pub fn upstream(&self) -> &rk::PathBroker {
        &self.upstream
    }

    pub fn grant_existing_file_path(&self, path: impl AsRef<Path>) -> Result<String, String> {
        self.upstream.grant_file(path).map_err(text)
    }

    pub fn grant_save_target_path(&self, path: impl AsRef<Path>) -> Result<String, String> {
        self.upstream.grant_save_target(path).map_err(text)
    }

    pub fn grant_normalized(&self, path: PathBuf) -> Result<String, String> {
        self.upstream.grant_normalized(path).map_err(text)
    }

    pub fn is_granted_normalized(&self, path: &Path) -> Result<bool, String> {
        self.upstream.is_granted_normalized(path).map_err(text)
    }

    /// The one grant check: `Ok` when the normalized path is granted, else the shared denial
    /// wording (`"<what> is not authorized; ..."`). Callers with `WorkspaceError` map it through
    /// `broker_error`, which classifies it as `BrokerDenied`.
    pub fn require_granted_normalized(&self, path: &Path, what: &str) -> Result<(), String> {
        if self.is_granted_normalized(path)? {
            Ok(())
        } else {
            Err(format!(
                "{what} is not authorized; open it through {} first",
                self.app_name
            ))
        }
    }

    pub fn require_existing_file(&self, path: &str) -> Result<String, String> {
        self.upstream.require_file(path).map_err(text)
    }

    pub fn require_write_target(&self, path: &str) -> Result<String, String> {
        self.upstream.require_write_target(path).map_err(text)
    }

    /// Record a path that was just written by `write_document`/`write_document_base64`.
    /// `regrant_saved_target` is the only reader.
    pub fn record_write_target(&self, path: &Path) -> Result<(), String> {
        self.upstream.record_write_target(path).map_err(text)
    }

    /// Re-grant a path the app just wrote; any other path is refused.
    pub fn regrant_saved_target(&self, path: &str) -> Result<String, String> {
        self.upstream.regrant_saved_target(path).map_err(text)
    }

    /// Register a DB-stored path. It is canonicalized again, so older rows or platform spelling
    /// differences cannot grant a path that later read/write checks reject.
    pub fn register_known_stored_path(&self, path: &str) -> Result<String, String> {
        self.upstream.register_known_path(path).map_err(text)
    }

    /// Revoke a previously-granted path (its last tab closed); stream tokens for it die with it.
    pub fn revoke_path(&self, display: &str) -> Result<(), String> {
        // Upstream matches the display string case-insensitively on macOS and Windows.
        self.upstream.revoke_path(display).map_err(text)
    }

    /// Exchange a recent-file token for a grant. One-shot: the token is consumed on use.
    pub fn grant_known_token(&self, token: &str) -> Result<String, String> {
        self.upstream
            .grant_known(token)
            .map_err(|e| denied_as(e, "unknown or already-used recent-file token"))
    }

    /// Mint (or return the stable) opaque URL token for a granted binary document.
    pub fn grant_stream_token(&self, display: &str) -> Result<String, String> {
        self.upstream.grant_stream(display).map_err(text)
    }

    /// Mint an opaque token for a *directory* the HTML preview may read subresources from. It
    /// authorizes only the containment-checked, MIME-allowlisted site-scheme reads, never
    /// the general document commands.
    pub fn grant_site_root(&self, dir: impl AsRef<Path>) -> Result<String, String> {
        self.upstream.grant_site_root(dir).map_err(text)
    }

    /// Drop a site-root grant when its tab closes. Idempotent.
    pub fn revoke_site_root(&self, token: &str) -> Result<(), String> {
        self.upstream.revoke_site_root(token).map_err(text)
    }
}

impl PathGrants for PathBroker {
    fn normalize_existing_file(&self, path: &str) -> Result<PathBuf, String> {
        normalize_existing_file(path)
    }
    fn path_to_string(&self, path: &Path) -> String {
        path_to_string(path)
    }
    fn require_granted_normalized(&self, path: &Path, what: &str) -> Result<(), String> {
        PathBroker::require_granted_normalized(self, path, what)
    }
    fn require_existing_file(&self, path: &str) -> Result<String, String> {
        PathBroker::require_existing_file(self, path)
    }
    fn require_write_target(&self, path: &str) -> Result<String, String> {
        PathBroker::require_write_target(self, path)
    }
    fn record_write_target(&self, path: &Path) -> Result<(), String> {
        PathBroker::record_write_target(self, path)
    }
    fn grant_existing_file_path(&self, path: &Path) -> Result<String, String> {
        PathBroker::grant_existing_file_path(self, path)
    }
    fn register_known_stored_path(&self, path: &str) -> Result<String, String> {
        PathBroker::register_known_stored_path(self, path)
    }
    fn grant_stream_token(&self, display: &str) -> Result<String, String> {
        PathBroker::grant_stream_token(self, display)
    }
    fn revoke_path(&self, display: &str) -> Result<(), String> {
        PathBroker::revoke_path(self, display)
    }
    fn granted_at_or_above_by_text(&self, path: &str) -> bool {
        self.upstream().granted_at_or_above_by_text(path)
    }
}
