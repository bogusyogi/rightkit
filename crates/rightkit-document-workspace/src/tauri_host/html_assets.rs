//! Site-root grants and the capped relative reads of an HTML preview. The containment rules are
//! `rightkit_tauri_shell::site`; which files mark a root and which names are denied are the host's
//! [`DocumentHost::site_policy`] and `asset_policy`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rightkit_tauri_shell::site::{self, SitePolicy};
use tauri::{AppHandle, Manager, State};

use super::path_broker::{self, PathBroker};
use super::{blocking, DocumentHost};
use crate::inline_assets::{self, InlineAsset};
use crate::{broker_error, WorkspaceError};
use rightkit_docs::files as documents;

#[derive(serde::Serialize)]
pub struct SiteRootGrant {
    token: String,
    root: String,
    #[serde(rename = "markerFound")]
    marker_found: bool,
}

/// Shared site containment for a relative reference, `..` folded below `containment_dir`.
fn resolve_contained_asset(
    base_dir: &std::path::Path,
    rel: &str,
    containment_dir: &std::path::Path,
    policy: &SitePolicy,
) -> Result<std::path::PathBuf, String> {
    site::resolve_relative_in_root(containment_dir, base_dir, rel, policy)
        .map_err(|e| e.message().to_string())
}

/// Authorize a relative link/script/asset reference: confirm the doc is broker-granted and
/// return the (base_dir, root_dir) pair used by the per-kind resolvers.
fn authorize_relative_doc(
    doc_path: &str,
    root_path: Option<&str>,
    site_token: Option<&str>,
    broker: &PathBroker,
    app_name: &str,
) -> Result<(std::path::PathBuf, std::path::PathBuf), WorkspaceError> {
    site::authorize_relative_document(broker.upstream(), app_name, doc_path, root_path, site_token)
        .map_err(|e| broker_error(e.message().to_string()))
}

/// The open document `doc_path` names. The broker refuses a network path that is not open by its
/// text, before anything looks at it and so contacts its server.
fn granted_document(
    broker: &PathBroker,
    doc_path: &str,
) -> Result<std::path::PathBuf, WorkspaceError> {
    broker
        .require_existing_file(doc_path)
        .map(std::path::PathBuf::from)
        .map_err(broker_error)
}

/// The nearest enclosing directory the site policy marks as a project root, else the document's
/// own folder; the flag is true when a marker was found.
pub(crate) fn infer_site_root(policy: &SitePolicy, doc_path: &Path) -> Option<(PathBuf, bool)> {
    site::infer_site_root_report(doc_path, policy).map(|found| (found.root, found.marker_found))
}

/// Infer and grant this tab's site root, returning an opaque token plus the granted directory for
/// display. Called once when an HTML tab opens; the token backs both site-scheme URLs and
/// the widened containment used by the relative-read commands below.
/// Runs off the IPC thread: the grant walks the disk for a marker file.
#[tauri::command]
pub async fn grant_site_root(
    doc_path: String,
    app: AppHandle,
) -> Result<SiteRootGrant, WorkspaceError> {
    blocking(move || {
        let broker = app.state::<PathBroker>();
        let host = app.state::<DocumentHost>();
        let html = granted_document(&broker, &doc_path)?;
        let (root, marker_found) = infer_site_root(&host.site_policy, &html).ok_or_else(|| {
            WorkspaceError::FileNotFound("document has no parent directory".into())
        })?;
        let token = broker.grant_site_root(&root).map_err(broker_error)?;
        Ok(SiteRootGrant {
            token,
            root: path_broker::path_to_string(&root),
            marker_found,
        })
    })
    .await
}

/// Grant a user-chosen directory as this document's site root. Shared by `choose_site_root` after
/// the native picker returns; refuses any directory that does not contain the (already brokered)
/// document, so the grant can never cover folders unrelated to the open file.
pub(crate) fn grant_chosen_site_root(
    broker: &PathBroker,
    doc_path: &str,
    chosen: &std::path::Path,
) -> Result<SiteRootGrant, WorkspaceError> {
    let html = granted_document(broker, doc_path)?;
    // The document rule keeps the picker from widening access to unrelated folders.
    let root = site::validate_site_root_for_document(chosen, &html)
        .map_err(|e| WorkspaceError::BrokerDenied(e.message().to_string()))?;
    let token = broker.grant_site_root(&root).map_err(broker_error)?;
    Ok(SiteRootGrant {
        token,
        root: path_broker::path_to_string(&root),
        marker_found: true,
    })
}

/// Release a site-root grant when its tab closes. Best-effort and idempotent.
#[tauri::command]
pub fn revoke_site_root(token: String, broker: State<PathBroker>) -> Result<(), WorkspaceError> {
    broker.revoke_site_root(&token).map_err(broker_error)
}

/// The containment policy of relative links, assets and scripts: the shared credential deny list
/// plus the repository dotfiles a document link never opens.
pub(crate) fn asset_policy() -> &'static SitePolicy {
    static POLICY: OnceLock<SitePolicy> = OnceLock::new();
    POLICY.get_or_init(|| {
        SitePolicy::default()
            .deny(".gitignore")
            .deny(".gitattributes")
            .deny(".editorconfig")
    })
}

pub(crate) fn is_safe_relative_document_link(policy: &SitePolicy, path: &std::path::Path) -> bool {
    site::is_safe_document_link(path, policy, documents::is_openable_format)
}

/// Runs off the IPC thread: the link is resolved and canonicalized on disk before it is granted.
#[tauri::command]
pub async fn grant_relative_file(
    doc_path: String,
    rel: String,
    root_path: Option<String>,
    site_token: Option<String>,
    app: AppHandle,
) -> Result<String, WorkspaceError> {
    blocking(move || {
        let broker = app.state::<PathBroker>();
        let host = app.state::<DocumentHost>();
        let (base_dir, root_dir) = authorize_relative_doc(
            &doc_path,
            root_path.as_deref(),
            site_token.as_deref(),
            &broker,
            host.app_name,
        )?;
        let target = site::resolve_link_in_root(&root_dir, &base_dir, &rel, asset_policy())
            .map_err(|e| broker_error(e.message().to_string()))?;
        if !is_safe_relative_document_link(asset_policy(), &target) {
            return Err(WorkspaceError::UnsupportedFormat(format!(
                "linked file type is not openable in {}",
                host.app_name
            )));
        }
        broker.grant_normalized(target).map_err(broker_error)
    })
    .await
}

#[tauri::command]
pub async fn read_relative_asset(
    doc_path: String,
    rel: String,
    root_path: Option<String>,
    site_token: Option<String>,
    broker: State<'_, PathBroker>,
    host: State<'_, DocumentHost>,
) -> Result<InlineAsset, WorkspaceError> {
    let (base_dir, root_dir) = authorize_relative_doc(
        &doc_path,
        root_path.as_deref(),
        site_token.as_deref(),
        &broker,
        host.app_name,
    )?;
    let policy = asset_policy().clone();
    // Authorization above is a cheap broker/path check; the resolve (canonicalize) + capped read
    // is the heavy part and runs off the IPC thread.
    tauri::async_runtime::spawn_blocking(move || {
        let target =
            resolve_contained_asset(&base_dir, &rel, &root_dir, &policy).map_err(broker_error)?;
        inline_assets::read_inline_asset(&target)
    })
    .await
    .map_err(|e| WorkspaceError::Other(e.to_string()))?
}

#[tauri::command]
pub async fn read_relative_script(
    doc_path: String,
    rel: String,
    root_path: Option<String>,
    site_token: Option<String>,
    broker: State<'_, PathBroker>,
    host: State<'_, DocumentHost>,
) -> Result<String, WorkspaceError> {
    let (base_dir, root_dir) = authorize_relative_doc(
        &doc_path,
        root_path.as_deref(),
        site_token.as_deref(),
        &broker,
        host.app_name,
    )?;
    let policy = asset_policy().clone();
    // Same split as read_relative_asset: authorization stays on the caller, resolve + read moves
    // off the IPC thread.
    tauri::async_runtime::spawn_blocking(move || {
        let target =
            resolve_contained_asset(&base_dir, &rel, &root_dir, &policy).map_err(broker_error)?;
        inline_assets::read_inline_script(&target)
    })
    .await
    .map_err(|e| WorkspaceError::Other(e.to_string()))?
}

#[cfg(test)]
mod network_tests {
    use super::*;

    #[test]
    fn an_unopened_network_document_is_refused_before_the_disk_is_asked() {
        let broker = PathBroker::shared(Default::default(), "the app");
        for path in [r"\\server\share\a.html", "//server/share/a.html"] {
            let refused = granted_document(&broker, path);
            assert!(
                matches!(refused, Err(WorkspaceError::BrokerDenied(_))),
                "{path}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Arc;

    #[test]
    fn a_chosen_site_root_must_hold_the_open_document() {
        let started = std::time::SystemTime::UNIX_EPOCH
            .elapsed()
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("chosen-site-root-{started}"));
        std::fs::create_dir_all(dir.join("site")).unwrap();
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let root = std::fs::canonicalize(&dir).unwrap();
        let site = root.join("site");
        let doc = site.join("a.html");
        std::fs::write(&doc, b"x").unwrap();
        let doc_path = doc.to_string_lossy().to_string();
        let broker = PathBroker::shared(
            Arc::new(rightkit_tauri_shell::broker::PathBroker::with_app_name(
                "the app",
            )),
            "the app",
        );

        assert!(
            grant_chosen_site_root(&broker, &doc_path, &site).is_err(),
            "a document that is not open grants nothing"
        );
        broker.grant_existing_file_path(&doc).unwrap();

        for chosen in [&site, &root] {
            let granted = grant_chosen_site_root(&broker, &doc_path, chosen).unwrap();
            assert_eq!(granted.root, path_broker::path_to_string(chosen));
        }
        for refused in [
            root.join("other").as_path(),
            doc.as_path(),
            site.join("missing").as_path(),
            Path::new("/"),
        ] {
            assert!(
                grant_chosen_site_root(&broker, &doc_path, refused).is_err(),
                "{}",
                refused.display()
            );
        }
    }
}
