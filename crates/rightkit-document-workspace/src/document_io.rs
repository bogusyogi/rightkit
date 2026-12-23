//! Document read/write/copy, sibling-image listing and file watching, with the grant checks the
//! commands apply. Every function is synchronous; the host runs them off its IPC thread.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::documents::{DocumentBackend, FileFingerprint, RawDocument, WriteDocumentResult};
use crate::error::{broker_error, WorkspaceError};
use crate::grants::{authorize_existing_for_read, PathGrants};
use crate::store::Db;
use crate::watch::WorkspaceWatcher;

/// Read a granted document, attach a stream token for binary formats and restore the stored view
/// state.
pub fn read_document(
    db: &Db,
    grants: &dyn PathGrants,
    docs: &dyn DocumentBackend,
    path: &str,
) -> Result<RawDocument, WorkspaceError> {
    let path = authorize_existing_for_read(path, grants)?;
    let format = docs.format_of(&path);
    let mut doc = docs.read(&path).map_err(|e| match format {
        "unknown" => WorkspaceError::UnsupportedFormat(e),
        _ if e.contains("too large") => WorkspaceError::DocumentTooLarge(e),
        _ => WorkspaceError::Io(e),
    })?;
    if matches!(format, "pdf" | "docx" | "image") {
        doc.stream_token = Some(grants.grant_stream_token(&path)?);
    }
    let st = db.view_state(&path)?;
    doc.last_view = st.last_view;
    doc.view_meta = st.view_meta;
    Ok(doc)
}

pub fn write_document(
    grants: &dyn PathGrants,
    docs: &dyn DocumentBackend,
    path: &str,
    content: &str,
    encoding: Option<String>,
    expected_source_sha256: Option<&str>,
) -> Result<WriteDocumentResult, WorkspaceError> {
    let path = grants.require_write_target(path).map_err(broker_error)?;
    let encoding = encoding.unwrap_or_else(|| "UTF-8".to_string());
    let result = docs.write(&path, content, &encoding, expected_source_sha256);
    if result.is_ok() {
        let _ = grants.record_write_target(std::path::Path::new(&path));
    }
    result.map_err(|e| {
        if e.starts_with("write conflict:") {
            WorkspaceError::WriteConflict(e)
        } else if e.to_ascii_lowercase().contains("encod") {
            WorkspaceError::Encoding(e)
        } else {
            WorkspaceError::Io(e)
        }
    })
}

/// Decoded write request payload: the document bytes (raw) or base64 text (legacy).
#[derive(Debug, PartialEq)]
pub enum WritePayload {
    Raw(Vec<u8>),
    Base64(String),
}

/// Decode the hex-encoded UTF-8 target path a raw-body save carries in a request header. Hex keeps
/// the header ASCII-safe for any filesystem path.
pub fn decode_hex_path(hex: &str) -> Result<String, String> {
    rightkit_fs::digest::unhex(hex)
        .filter(|bytes| !bytes.is_empty())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| "invalid write path header".to_string())
}

/// The body of a save request, as the host's IPC layer hands it over.
pub enum WriteBody<'a> {
    Raw(&'a [u8]),
    Json(&'a Value),
}

/// Split a save request into target path and payload. A raw body carries the bytes, so the path
/// comes hex-encoded in the request header `path_header`, looked up with `header`. A JSON
/// `{path, contentBase64}` body is accepted too. The path is not authorized here:
/// [`write_document_payload`] does that.
pub fn parse_write_request<'h>(
    body: WriteBody<'_>,
    path_header: &str,
    header: impl FnOnce(&str) -> Option<&'h str>,
) -> Result<(String, WritePayload), String> {
    match body {
        WriteBody::Raw(bytes) => {
            let hex = header(path_header).ok_or("missing write path header")?;
            Ok((decode_hex_path(hex)?, WritePayload::Raw(bytes.to_vec())))
        }
        WriteBody::Json(value) => {
            let path = value
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or("missing path")?;
            let b64 = value
                .get("contentBase64")
                .and_then(|v| v.as_str())
                .ok_or("missing contentBase64")?;
            Ok((path.to_string(), WritePayload::Base64(b64.to_string())))
        }
    }
}

/// What the host decides about a linked document.
pub struct LinkedDocumentPolicy<'a> {
    /// Names the product in the refusal wording.
    pub app_name: &'a str,
    /// Whether this canonical file may be opened through a link at all.
    pub is_openable: &'a dyn Fn(&Path) -> bool,
    /// The site root of a source document; `None` means its own folder.
    pub site_root: &'a dyn Fn(&Path) -> Option<PathBuf>,
    /// Grant exactly this canonical path (no second resolution) and return its display path.
    pub grant: &'a dyn Fn(PathBuf) -> Result<String, String>,
}

/// Refuse a call issued from an opaque origin (`Origin: null`), which is what a page in a
/// sandboxed preview frame sends.
pub fn refuse_opaque_origin(origin: Option<&str>) -> Result<(), WorkspaceError> {
    if origin.is_some_and(|v| v.trim().eq_ignore_ascii_case("null")) {
        return Err(WorkspaceError::BrokerDenied(
            "a page in the preview cannot open files".into(),
        ));
    }
    Ok(())
}

/// Grant a document the user referenced from inside the app, without offering a general "grant any
/// path" command. `origin` is the request's `Origin` header; an opaque one is refused first.
///
/// With `from`, that source document must already be granted and `target` must lie under its site
/// root (else its folder), so a link never reaches outside the tree the document was granted.
/// Without `from`, `target` is a path the user typed or pasted into the app's own window. In every
/// case `target` must be an existing file that `policy.is_openable` accepts.
pub fn open_linked_document(
    grants: &dyn PathGrants,
    policy: &LinkedDocumentPolicy<'_>,
    origin: Option<&str>,
    from: Option<&str>,
    target: &str,
) -> Result<String, WorkspaceError> {
    refuse_opaque_origin(origin)?;
    let target_path = grants
        .normalize_existing_file(target)
        .map_err(broker_error)?;
    if !(policy.is_openable)(&target_path) {
        return Err(WorkspaceError::UnsupportedFormat(format!(
            "linked file type is not openable in {}",
            policy.app_name
        )));
    }
    if let Some(from) = from {
        let from = grants.normalize_existing_file(from).map_err(broker_error)?;
        grants
            .require_granted_normalized(&from, "source document")
            .map_err(broker_error)?;
        let root = (policy.site_root)(&from)
            .or_else(|| from.parent().map(Path::to_path_buf))
            .ok_or_else(|| {
                WorkspaceError::FileNotFound("source document has no parent directory".into())
            })?;
        if !target_path.starts_with(&root) {
            return Err(WorkspaceError::BrokerDenied(
                "linked document is outside the source document's site root".into(),
            ));
        }
    }
    (policy.grant)(target_path).map_err(broker_error)
}

pub fn write_document_payload(
    grants: &dyn PathGrants,
    docs: &dyn DocumentBackend,
    path: &str,
    payload: WritePayload,
) -> Result<(), WorkspaceError> {
    let path = grants.require_write_target(path).map_err(broker_error)?;
    let result = match payload {
        WritePayload::Raw(bytes) => docs.write_raw_bytes(&path, &bytes),
        WritePayload::Base64(b64) => docs.write_bytes(&path, &b64),
    };
    if result.is_ok() {
        let _ = grants.record_write_target(std::path::Path::new(&path));
    }
    result.map_err(WorkspaceError::Io)
}

pub fn copy_document(
    grants: &dyn PathGrants,
    docs: &dyn DocumentBackend,
    source_path: &str,
    target_path: &str,
) -> Result<(), WorkspaceError> {
    let source = authorize_existing_for_read(source_path, grants).map_err(broker_error)?;
    let target = grants
        .require_write_target(target_path)
        .map_err(broker_error)?;
    docs.copy_document(&source, &target)
        .map_err(WorkspaceError::Io)?;
    grants
        .record_write_target(std::path::Path::new(&target))
        .map_err(broker_error)?;
    Ok(())
}

pub fn revoke_path(grants: &dyn PathGrants, path: &str) -> Result<(), WorkspaceError> {
    grants.revoke_path(path).map_err(broker_error)
}

/// List sibling image files in the same directory as an already-opened image, naturally sorted
/// (so `img2` precedes `img10`), and grant each so the viewer can page through the folder in
/// place. The input must already be authorized, which scopes this to a folder the user chose, and
/// the filter is image-only so this never authorizes arbitrary file types. The returned list
/// includes the current image.
pub fn list_sibling_images(
    grants: &dyn PathGrants,
    docs: &dyn DocumentBackend,
    path: &str,
) -> Result<Vec<String>, WorkspaceError> {
    let current = authorize_existing_for_read(path, grants).map_err(broker_error)?;
    let dir = std::path::Path::new(&current)
        .parent()
        .ok_or_else(|| WorkspaceError::FileNotFound("image has no parent directory".into()))?
        .to_path_buf();
    // Canonical containment root: a sibling is only granted if its REAL path stays inside this
    // folder. read_dir + canonicalize follow symlinks, so without this a symlink in the folder
    // pointing at an image elsewhere on disk would get a grant.
    let dir_canon = std::fs::canonicalize(&dir)?;
    let mut images: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && docs.format_of(&p.to_string_lossy()) == "image")
        .filter_map(|p| std::fs::canonicalize(&p).ok()) // resolve symlinks to their real target
        .filter(|c| c.starts_with(&dir_canon)) // drop anything whose real path escapes the folder
        .collect();
    images.sort_by(|a, b| natural_cmp(&file_name_lossy(a), &file_name_lossy(b)));
    images.dedup(); // a symlink + its target both resolve here: grant the file once
    Ok(grants.grant_existing_files(&images))
}

fn file_name_lossy(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Case-insensitive natural ordering: letter runs compare lexically (lowercased), digit runs compare
/// by numeric value so `2` sorts before `10`. Ties on value fall back to raw length then bytes for a
/// stable, deterministic order (e.g. `img02` vs `img2`). Shared with `explorer` for its tree sort.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ac), Some(bc)) => {
                if ac.is_ascii_digit() && bc.is_ascii_digit() {
                    let an = take_digits(&mut ai);
                    let bn = take_digits(&mut bi);
                    let at = an.trim_start_matches('0');
                    let bt = bn.trim_start_matches('0');
                    let ord = at
                        .len()
                        .cmp(&bt.len())
                        .then_with(|| at.cmp(bt))
                        .then_with(|| an.len().cmp(&bn.len()));
                    if ord != Ordering::Equal {
                        return ord;
                    }
                } else {
                    let ord = ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase());
                    if ord != Ordering::Equal {
                        return ord;
                    }
                    ai.next();
                    bi.next();
                }
            }
        }
    }
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut s = String::new();
    while let Some(&c) = it.peek() {
        if !c.is_ascii_digit() {
            break;
        }
        s.push(c);
        it.next();
    }
    s
}

pub fn file_fingerprint(
    grants: &dyn PathGrants,
    docs: &dyn DocumentBackend,
    path: &str,
) -> Result<FileFingerprint, WorkspaceError> {
    let path = grants.require_existing_file(path).map_err(broker_error)?;
    docs.fingerprint(&path).map_err(WorkspaceError::Io)
}

pub fn watch_file(
    grants: &dyn PathGrants,
    watcher: &dyn WorkspaceWatcher,
    path: &str,
) -> Result<(), WorkspaceError> {
    let path = grants.require_existing_file(path).map_err(broker_error)?;
    watcher.watch_files(&[path]).map_err(WorkspaceError::Watch)
}

pub fn watch_files(
    grants: &dyn PathGrants,
    watcher: &dyn WorkspaceWatcher,
    paths: &[String],
) -> Result<(), WorkspaceError> {
    // Authorize each path independently; skip any no longer granted/existing rather than failing
    // the whole arm (a navigated sub-page may have been deleted or had its grant revoked).
    let authorized: Vec<String> = paths
        .iter()
        .filter_map(|p| grants.require_existing_file(p).ok())
        .collect();
    if authorized.is_empty() {
        // Nothing left to watch (last tab closed, or every grant revoked): drop the previous
        // watcher instead of leaving it armed on files no open tab owns anymore.
        watcher.clear_files();
        return Ok(());
    }
    watcher
        .watch_files(&authorized)
        .map_err(WorkspaceError::Watch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashSet;

    #[test]
    fn a_raw_save_takes_its_path_from_the_named_header() {
        let got = parse_write_request(WriteBody::Raw(b"abc"), "x-path", |name| {
            (name == "x-path").then_some("2f61")
        })
        .unwrap();
        assert_eq!(got, ("/a".to_string(), WritePayload::Raw(b"abc".to_vec())));
    }

    #[test]
    fn a_json_save_and_every_refusal() {
        let parse = |body: WriteBody<'_>, hex: Option<&'static str>| {
            parse_write_request(body, "x-path", |_| hex)
        };
        let ok = serde_json::json!({ "path": "/a", "contentBase64": "YWJj" });
        assert_eq!(
            parse(WriteBody::Json(&ok), None).unwrap(),
            ("/a".to_string(), WritePayload::Base64("YWJj".to_string()))
        );
        assert_eq!(
            parse(WriteBody::Raw(b""), None).unwrap_err(),
            "missing write path header"
        );
        assert_eq!(
            parse(WriteBody::Raw(b""), Some("zz")).unwrap_err(),
            "invalid write path header"
        );
        let no_path = serde_json::json!({ "contentBase64": "" });
        assert_eq!(
            parse(WriteBody::Json(&no_path), None).unwrap_err(),
            "missing path"
        );
        let no_content = serde_json::json!({ "path": "/a" });
        assert_eq!(
            parse(WriteBody::Json(&no_content), None).unwrap_err(),
            "missing contentBase64"
        );
    }

    /// A small in-memory broker: real canonicalization, a set of granted paths.
    #[derive(Default)]
    struct Grants(RefCell<HashSet<PathBuf>>);

    impl PathGrants for Grants {
        fn normalize_existing_file(&self, path: &str) -> Result<PathBuf, String> {
            let canon = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
            canon
                .is_file()
                .then_some(canon)
                .ok_or_else(|| "not a file".to_string())
        }
        fn path_to_string(&self, path: &Path) -> String {
            path.to_string_lossy().into_owned()
        }
        fn require_granted_normalized(&self, path: &Path, what: &str) -> Result<(), String> {
            self.0
                .borrow()
                .contains(path)
                .then_some(())
                .ok_or_else(|| format!("{what} is not authorized"))
        }
        fn require_existing_file(&self, _: &str) -> Result<String, String> {
            unreachable!()
        }
        fn require_write_target(&self, _: &str) -> Result<String, String> {
            unreachable!()
        }
        fn record_write_target(&self, _: &Path) -> Result<(), String> {
            unreachable!()
        }
        fn grant_existing_file_path(&self, _: &Path) -> Result<String, String> {
            unreachable!()
        }
        fn register_known_stored_path(&self, _: &str) -> Result<String, String> {
            unreachable!()
        }
        fn grant_stream_token(&self, _: &str) -> Result<String, String> {
            unreachable!()
        }
        fn revoke_path(&self, _: &str) -> Result<(), String> {
            unreachable!()
        }
    }

    fn open(
        grants: &Grants,
        origin: Option<&str>,
        from: Option<&Path>,
        target: &Path,
    ) -> Result<String, WorkspaceError> {
        let policy = LinkedDocumentPolicy {
            app_name: "Viewer",
            is_openable: &|path| path.extension().is_some_and(|ext| ext == "md"),
            site_root: &|_| None,
            grant: &|path| {
                let shown = path.to_string_lossy().into_owned();
                grants.0.borrow_mut().insert(path);
                Ok(shown)
            },
        };
        open_linked_document(
            grants,
            &policy,
            origin,
            from.map(|p| p.to_str().unwrap()),
            target.to_str().unwrap(),
        )
    }

    #[test]
    fn a_link_opens_only_inside_a_granted_documents_tree() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("site").join("sub")).unwrap();
        let from = root.join("site").join("a.md");
        let inside = root.join("site").join("sub").join("b.md");
        let outside = root.join("out.md");
        let binary = root.join("site").join("c.bin");
        for file in [&from, &inside, &outside, &binary] {
            std::fs::write(file, "x").unwrap();
        }
        // Real canonical spellings, so grant lookups compare equal on every platform.
        let [from, inside, outside] =
            [from, inside, outside].map(|p| std::fs::canonicalize(p).unwrap());
        let grants = Grants::default();

        let denied = open(&grants, None, Some(&from), &inside).unwrap_err();
        assert!(matches!(denied, WorkspaceError::BrokerDenied(_)));

        open(&grants, None, None, &from).unwrap();
        open(&grants, Some("tauri://localhost"), Some(&from), &inside).unwrap();
        assert!(grants.0.borrow().contains(&inside));

        let error = open(&grants, None, Some(&from), &outside).unwrap_err();
        assert!(matches!(error, WorkspaceError::BrokerDenied(_)));
        let kind = open(&grants, None, None, &binary).unwrap_err();
        assert!(matches!(kind, WorkspaceError::UnsupportedFormat(_)));
        for origin in ["null", " NULL "] {
            let error = open(&grants, Some(origin), None, &outside).unwrap_err();
            assert!(matches!(error, WorkspaceError::BrokerDenied(_)));
        }
        assert!(!grants.0.borrow().contains(&outside));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_that_leaves_the_tree_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("site")).unwrap();
        let from = root.join("site").join("a.md");
        let outside = root.join("out.md");
        std::fs::write(&from, "x").unwrap();
        std::fs::write(&outside, "x").unwrap();
        let link = root.join("site").join("link.md");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let grants = Grants::default();
        open(&grants, None, None, &from).unwrap();

        let error = open(&grants, None, Some(&from), &link).unwrap_err();
        assert!(matches!(error, WorkspaceError::BrokerDenied(_)));
        assert!(!grants.0.borrow().contains(&outside));
    }
}
