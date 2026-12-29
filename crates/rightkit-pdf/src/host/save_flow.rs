//! The prepare-and-commit save flow a windowed host runs around the engine: read the source,
//! refuse a stale one, compose, verify, stage under a single-use token, then write once.
//!
//! The host keeps what only it knows: which paths a caller may read or write. It authorizes every
//! read path before calling a function here, and hands [`commit_save`] a [`SaveHost`] for the
//! write. Every function blocks; run it off the UI thread. Nothing but [`commit_save`] writes.
//!
//! Diagnostics go to a [`Log`] sink as `(event, JSON detail)`. They carry command shape, byte
//! counts, geometry and digest comparisons, never text or document paths.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::time::Instant;

use base64::Engine;
use serde::Serialize;
use serde_json::json;

use crate::commit::{commit_locked, CommitError};
use crate::compose::{compose_candidate, compose_candidate_on_base, ComposePdfPreviewRequest};
use crate::font::FontCatalog;
use crate::inspect::page_graph_from_bytes;
use crate::model::{document_sha256, PdfEditCommand, PdfEditError, PdfPageGraph};
use crate::save::{
    expected_text_checks, select_compose_base, stage_prepared_save_against_base, ComposedCandidate, PdfCommitResult,
    PdfSaveTokenStore, PreparePdfSaveRequestMeta, PreparedPdfSaveMeta,
};

/// Diagnostic sink: an event name and a JSON detail.
pub type Log<'a> = &'a dyn Fn(&str, &str);

/// A refused tool save. `code` is stable; `message` is plain English.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolFailure {
    pub code: String,
    pub message: String,
}

macro_rules! tool_failure_from {
    ($error:ty) => {
        impl From<$error> for ToolFailure {
            fn from(error: $error) -> Self {
                ToolFailure {
                    code: error.code().to_string(),
                    message: error.to_string(),
                }
            }
        }
    };
}

tool_failure_from!(PdfEditError);
tool_failure_from!(super::searchable_layer::SearchableError);
#[cfg(feature = "forms")]
tool_failure_from!(super::forms_fill::FormsHostError);
#[cfg(feature = "redact")]
tool_failure_from!(crate::redact::RedactError);
#[cfg(feature = "merge")]
tool_failure_from!(super::pages::PageEditError);

/// What the page receives for a staged tool save: the token and hash for the commit, the pages
/// the change touches, and the report. The candidate bytes stay in the store.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedToolSave<R: Serialize> {
    pub token: String,
    pub candidate_sha256: String,
    pub affected_pages: Vec<u32>,
    pub report: R,
}

impl<R: Serialize> StagedToolSave<R> {
    fn new(meta: PreparedPdfSaveMeta, report: R) -> Self {
        StagedToolSave {
            token: meta.token,
            candidate_sha256: meta.candidate_sha256,
            affected_pages: meta.affected_pages,
            report,
        }
    }
}

/// The document a tool edits.
#[derive(Debug, Clone, Copy)]
pub struct SourceFile<'a> {
    /// The path the page names the document by; tokens are staged under it.
    pub path: &'a str,
    /// The same document as the host authorized it for reading.
    pub read_path: &'a Path,
    /// SHA-256 of the bytes the page was editing.
    pub expected_sha256: &'a str,
}

impl SourceFile<'_> {
    /// Reads the file and refuses it when it no longer hashes to what the page edited.
    fn read_current(&self) -> Result<(Vec<u8>, String), ToolFailure> {
        let bytes = read(self.read_path)?;
        let actual = document_sha256(&bytes);
        if actual != self.expected_sha256 {
            return Err(PdfEditError::StaleSource.into());
        }
        Ok((bytes, actual))
    }
}

fn read(path: &Path) -> Result<Vec<u8>, PdfEditError> {
    std::fs::read(path).map_err(|error| PdfEditError::read_failure(&error))
}

/// Stages a tool's candidate under the source's token. `base` is the source for a page-by-page
/// check; `None` when the pages are renumbered and cannot be compared with it.
fn stage_tool_save(
    store: &PdfSaveTokenStore,
    source: SourceFile<'_>,
    actual: &str,
    base: Option<&[u8]>,
    candidate: (Vec<u8>, Vec<u32>),
    expected_text: Vec<crate::save::ExpectedTextCheck>,
    restrict: bool,
) -> Result<PreparedPdfSaveMeta, ToolFailure> {
    let (bytes, pages) = candidate;
    let meta = match base {
        Some(base) => stage_prepared_save_against_base(
            store,
            ComposedCandidate {
                source_path: source.path,
                expected_source_sha256: source.expected_sha256,
                actual_source_sha256: actual,
                base_bytes: base,
                candidate_bytes: bytes,
                affected_pages: pages,
                expected_text,
            },
        )?,
        None => crate::save::stage_prepared_save(
            store,
            source.path,
            source.expected_sha256,
            actual,
            bytes,
            pages,
            expected_text,
        )?,
    };
    if restrict && !store.restrict_to_new_file(&meta.token) {
        return Err(PdfEditError::WriteConflict.into());
    }
    Ok(meta)
}

fn record(log: Log<'_>, event: &str, detail: serde_json::Value) {
    log(event, &detail.to_string());
}

/// Byte count and elapsed milliseconds only.
fn record_timing(log: Log<'_>, event: &str, bytes: usize, started: Instant, ok: bool) {
    record(
        log,
        event,
        json!({"bytes": bytes, "ok": ok, "durationMs": started.elapsed().as_millis() as u64}),
    );
}

fn edit_command_diagnostics(
    commands: &[PdfEditCommand],
    actual_source_sha256: Option<&str>,
) -> Vec<serde_json::Value> {
    commands
        .iter()
        .map(|command| match command {
            PdfEditCommand::ReplaceSourceText {
                locator,
                before,
                after,
                available_bounds,
                ..
            } => json!({
                "kind": "replaceSourceText",
                "page": locator.page,
                "spanCount": locator.spans.len(),
                "locatorShaMatches": actual_source_sha256
                    .map(|sha| locator.document_sha256 == sha)
                    .unwrap_or(false),
                "beforeBytes": before.text.len(),
                "afterBytes": after.text.len(),
                "appearanceUnchanged": before.appearance == after.appearance,
                "availableBounds": [
                    available_bounds.x,
                    available_bounds.y,
                    available_bounds.width,
                    available_bounds.height
                ]
            }),
            PdfEditCommand::AddText {
                page, text, anchor, ..
            } => json!({
                "kind": "addText",
                "page": page,
                "textBytes": text.len(),
                "anchor": [anchor.x, anchor.y]
            }),
            PdfEditCommand::CorrectOcrLine {
                page, text, rect, ..
            } => json!({
                "kind": "correctOcrText",
                "page": page,
                "textBytes": text.len(),
                "rect": [rect.x, rect.y, rect.width, rect.height]
            }),
            PdfEditCommand::AddMarkup { page, quads, .. } => json!({
                "kind": "addMarkup",
                "page": page,
                "quadValues": quads.len()
            }),
        })
        .collect()
}

/// The source graph of one page of the file at `read_path`.
pub fn inspect_page_file(
    read_path: &Path,
    page: u32,
    log: Log<'_>,
) -> Result<PdfPageGraph, PdfEditError> {
    let started = Instant::now();
    let bytes = read(read_path)?;
    let result = page_graph_from_bytes(&bytes, page);
    record_timing(
        log,
        "pdf:inspect:timing",
        bytes.len(),
        started,
        result.is_ok(),
    );
    result
}

/// Recomposes the unsaved edits against the file's current bytes, in memory only: no token, no
/// retained candidate, no write. Refuses a source that changed since the edit started.
pub fn compose_preview(
    read_path: &Path,
    request: &ComposePdfPreviewRequest,
    log: Log<'_>,
) -> Result<Vec<u8>, PdfEditError> {
    let bytes = read(read_path)?;
    let actual_sha256 = document_sha256(&bytes);
    record(
        log,
        "pdf:save:preview-input",
        json!({
            "sourceBytes": bytes.len(),
            "expectedShaMatches": actual_sha256 == request.expected_source_sha256,
            "commands": edit_command_diagnostics(&request.source_commands, Some(&actual_sha256))
        }),
    );
    if actual_sha256 != request.expected_source_sha256 {
        record(
            log,
            "pdf:save:preview-stale",
            json!({"sourceBytes": bytes.len()}),
        );
        return Err(PdfEditError::StaleSource);
    }
    let candidate = match compose_candidate(&bytes, &request.source_commands, FontCatalog::shared())
    {
        Ok(candidate) => candidate,
        Err(error) => {
            record(
                log,
                "pdf:save:preview-compose-error",
                json!({"errorCode": error.code()}),
            );
            return Err(error);
        }
    };
    record(
        log,
        "pdf:save:preview-composed",
        json!({
            "candidateBytes": candidate.bytes.len(),
            "affectedPages": candidate.affected_pages
        }),
    );
    Ok(candidate.bytes)
}

/// Decodes the annotation payload of a save request. Cheap enough to run before the host
/// authorizes the path; an unreadable or empty payload is refused.
pub fn decode_annotation(
    request: &PreparePdfSaveRequestMeta,
    log: Log<'_>,
) -> Result<Vec<u8>, PdfEditError> {
    let annotation_bytes = base64::engine::general_purpose::STANDARD
        .decode(&request.annotation_pdf_base64)
        .map_err(|_| PdfEditError::AnnotationSerializationFailed)?;
    if annotation_bytes.is_empty() {
        return Err(PdfEditError::AnnotationSerializationFailed);
    }
    record(
        log,
        "pdf:save:prepare-wire-input",
        json!({
            "annotationBytes": annotation_bytes.len(),
            "commands": edit_command_diagnostics(&request.source_commands, None)
        }),
    );
    Ok(annotation_bytes)
}

/// Composes the request's edits on the annotation bytes or the source, verifies the candidate
/// against those base bytes and stages it. `annotation_bytes` comes from [`decode_annotation`].
pub fn prepare_save(
    store: &PdfSaveTokenStore,
    read_path: &Path,
    request: &PreparePdfSaveRequestMeta,
    annotation_bytes: &[u8],
    log: Log<'_>,
) -> Result<PreparedPdfSaveMeta, PdfEditError> {
    let started = Instant::now();
    let source_bytes = read(read_path)?;
    let actual_source_sha256 = document_sha256(&source_bytes);

    record(
        log,
        "pdf:save:prepare-input",
        json!({
            "sourceBytes": source_bytes.len(),
            "annotationBytes": annotation_bytes.len(),
            "expectedShaMatches": request.expected_source_sha256 == actual_source_sha256,
            "commands": edit_command_diagnostics(&request.source_commands, Some(&actual_source_sha256))
        }),
    );

    if request.expected_source_sha256 != actual_source_sha256 {
        return Err(PdfEditError::StaleSource);
    }

    let base_kind = if annotation_bytes.len() <= 1 {
        "source"
    } else if annotation_bytes.len() > source_bytes.len()
        && annotation_bytes.starts_with(&source_bytes)
    {
        "incremental-annotation"
    } else {
        "invalid-annotation"
    };
    let base = match select_compose_base(&source_bytes, annotation_bytes) {
        Ok(base) => base,
        Err(error) => {
            record(
                log,
                "pdf:save:prepare-base-error",
                json!({"baseKind": base_kind, "errorCode": error.code()}),
            );
            return Err(error);
        }
    };
    record(
        log,
        "pdf:save:prepare-base",
        json!({"baseKind": base_kind, "baseBytes": base.len()}),
    );
    let composed = match compose_candidate_on_base(
        &actual_source_sha256,
        base,
        &request.source_commands,
        FontCatalog::shared(),
    ) {
        Ok(composed) => composed,
        Err(error) => {
            record(
                log,
                "pdf:save:prepare-compose-error",
                json!({"errorCode": error.code()}),
            );
            return Err(error);
        }
    };
    let expected_text = expected_text_checks(&request.source_commands);

    record(
        log,
        "pdf:save:prepare-composed",
        json!({
            "candidateBytes": composed.bytes.len(),
            "candidateSha256": document_sha256(&composed.bytes),
            "affectedPages": composed.affected_pages,
            "expectedChecks": expected_text
                .iter()
                .map(|check| json!({"page": check.page, "textBytes": check.text.len()}))
                .collect::<Vec<_>>()
        }),
    );

    let staged = stage_prepared_save_against_base(
        store,
        ComposedCandidate {
            source_path: &request.source_path,
            expected_source_sha256: &request.expected_source_sha256,
            actual_source_sha256: &actual_source_sha256,
            base_bytes: base,
            candidate_bytes: composed.bytes,
            affected_pages: composed.affected_pages,
            expected_text,
        },
    );
    if let Err(error) = &staged {
        record(
            log,
            "pdf:save:prepare-stage-error",
            json!({"errorCode": error.code()}),
        );
    } else {
        record(log, "pdf:save:prepare-staged", json!({"ok": true}));
    }
    record_timing(
        log,
        "pdf:save:prepare-timing",
        source_bytes.len(),
        started,
        staged.is_ok(),
    );
    staged
}

/// Applies a page layout (turns, deletions, order, merge) and stages the result. `merge_path` is
/// the host-authorized path of the document the layout merges in. Pages are renumbered here, so
/// staging checks the candidate's structure without the page-by-page comparison with the source.
#[cfg(feature = "merge")]
pub fn prepare_layout_save(
    store: &PdfSaveTokenStore,
    source: SourceFile<'_>,
    layout: &super::pages::PageLayout,
    merge_path: Option<&Path>,
) -> Result<PreparedPdfSaveMeta, ToolFailure> {
    let (bytes, actual) = source.read_current()?;
    let other = merge_path.map(read).transpose()?;
    let candidate = super::pages::prepare_layout(&bytes, layout, other.as_deref())?;
    stage_tool_save(
        store,
        source,
        &actual,
        None,
        (candidate.bytes, candidate.affected_pages),
        Vec::new(),
        false,
    )
}

/// Builds a new document from the selected pages and stages it. The token is restricted to a new
/// file before it is returned, so committing it over the source is refused.
#[cfg(feature = "merge")]
pub fn prepare_split_save(
    store: &PdfSaveTokenStore,
    source: SourceFile<'_>,
    pages: &[u32],
) -> Result<PreparedPdfSaveMeta, ToolFailure> {
    let (bytes, actual) = source.read_current()?;
    let candidate = super::pages::split_pages(&bytes, pages)?;
    stage_tool_save(
        store,
        source,
        &actual,
        None,
        (candidate.bytes, candidate.affected_pages),
        Vec::new(),
        true,
    )
}

/// Lists the fields of the form in the file at `read_path`. Read-only.
#[cfg(feature = "forms")]
pub fn list_form_fields(read_path: &Path) -> Result<Vec<crate::forms::FormField>, ToolFailure> {
    Ok(super::forms_fill::list_fields(&read(read_path)?)?)
}

/// Fills the given fields and stages the result. XFA and signed files are refused by the engine.
#[cfg(feature = "forms")]
pub fn prepare_form_save(
    store: &PdfSaveTokenStore,
    source: SourceFile<'_>,
    inputs: &[super::forms_fill::FormFieldInput],
) -> Result<StagedToolSave<super::forms_fill::FormFillReport>, ToolFailure> {
    let (bytes, actual) = source.read_current()?;
    let outcome = super::forms_fill::fill(&bytes, inputs, &crate::forms::FormOptions::default())?;
    let report = super::forms_fill::FormFillReport::from(&outcome);
    let meta = stage_tool_save(
        store,
        source,
        &actual,
        Some(bytes.as_slice()),
        (outcome.bytes, Vec::new()),
        Vec::new(),
        false,
    )?;
    Ok(StagedToolSave::new(meta, report))
}

/// Removes the content under the areas, verifies the candidate and stages it for a new file only.
/// A candidate that fails verification is never staged.
#[cfg(feature = "redact")]
pub fn prepare_redact_save(
    store: &PdfSaveTokenStore,
    source: SourceFile<'_>,
    areas: &[super::redact_apply::RedactAreaInput],
) -> Result<StagedToolSave<crate::redact::RedactReport>, ToolFailure> {
    let (bytes, actual) = source.read_current()?;
    let outcome = super::redact_apply::apply(&bytes, areas)?;
    super::redact_apply::verify_saved_against(&outcome.bytes, areas, &outcome.removed_text)?;
    super::redact_apply::remember(&outcome.bytes, outcome.removed_text);
    let report = outcome.report;
    let meta = stage_tool_save(
        store,
        source,
        &actual,
        Some(bytes.as_slice()),
        (outcome.bytes, report.pages.clone()),
        Vec::new(),
        true,
    )?;
    Ok(StagedToolSave::new(meta, report))
}

/// Reads a saved file back and checks that no content remains under any area, and nowhere the
/// removed text. A file that is not the candidate of a redaction prepared by this process cannot be
/// checked and is refused.
#[cfg(feature = "redact")]
pub fn verify_redacted_file(
    read_path: &Path,
    areas: &[super::redact_apply::RedactAreaInput],
) -> Result<(), ToolFailure> {
    let bytes = read(read_path)?;
    let removed_text = super::redact_apply::removed_from(&bytes).ok_or(
        crate::redact::RedactError::VerificationFailed {
            page: areas.first().map_or(1, |area| area.page),
            what: "the removed text of this file is not held, so it cannot be checked",
        },
    )?;
    super::redact_apply::verify_saved_against(&bytes, areas, &removed_text)?;
    super::redact_apply::forget(&bytes);
    Ok(())
}

/// Writes the recognised lines as an invisible text layer and stages the result.
pub fn prepare_searchable_save(
    store: &PdfSaveTokenStore,
    source: SourceFile<'_>,
    pages: &[super::searchable_layer::SearchablePage],
) -> Result<StagedToolSave<super::searchable_layer::SearchableReport>, ToolFailure> {
    let (bytes, actual) = source.read_current()?;
    let outcome = super::searchable_layer::add_text_layer(&bytes, pages)?;
    let report = outcome.report;
    let meta = stage_tool_save(
        store,
        source,
        &actual,
        Some(bytes.as_slice()),
        (outcome.bytes, report.pages.clone()),
        Vec::new(),
        false,
    )?;
    Ok(StagedToolSave::new(meta, report))
}

/// What [`commit_save`] needs from the host: its path grants and its writer.
pub trait SaveHost {
    /// The path to write for `target`, or `None` when the caller may not write it.
    fn authorize_write(&self, target: &str) -> Option<String>;
    /// The current bytes of the source, read under the host's read authorization.
    fn read_source(&self, source_path: &str) -> Result<Vec<u8>, PdfEditError>;
    /// Replaces the file at `path` atomically. `false` when nothing was saved.
    fn write(&self, path: &str, bytes: &[u8]) -> bool;
    /// A save over the source: [`write`](Self::write), refused when the file at `path` no longer
    /// has `expected_sha256`. A host must override this to save over its source; by default the
    /// save is refused, since a plain `write` cannot check the file at the moment of replacement.
    fn write_over(&self, _path: &str, _bytes: &[u8], _expected_sha256: &str) -> bool {
        false
    }
    /// Called after a successful write.
    fn written(&self, path: &Path);
}

/// Consumes `token` and writes its candidate to `target_path`, or back to the source for a save
/// to the same file.
///
/// The order is the safety contract: an explicit target is authorized before the token is
/// consumed (a refused target leaves the candidate for a retry); a save onto the source, by any
/// name of the same file, rechecks the source digest and refuses a new-file-only candidate; the
/// final target is authorized again; other tokens of the source are dropped only after the write
/// succeeded.
pub fn commit_save(
    store: &PdfSaveTokenStore,
    token: &str,
    target_path: Option<String>,
    host: &impl SaveHost,
    log: Log<'_>,
) -> Result<PdfCommitResult, PdfEditError> {
    let started = Instant::now();
    if let Some(target) = target_path.as_deref() {
        if host.authorize_write(target).is_none() {
            return Err(PdfEditError::WriteConflict);
        }
    }
    // Set only for a save onto the source: the digest of the bytes read under the commit lock.
    let replaced: RefCell<Option<String>> = RefCell::new(None);
    let written_bytes = Cell::new(0usize);
    let result = commit_locked(
        store,
        token,
        target_path.as_deref().map(Path::new),
        |source_path| {
            let bytes = host.read_source(source_path)?;
            *replaced.borrow_mut() = Some(document_sha256(&bytes));
            Ok(bytes)
        },
        |_destination, source_path, result, candidate_bytes| {
            let write_path = host
                .authorize_write(&result.target_path)
                .ok_or(PdfEditError::WriteConflict)?;
            let expected: Option<String> = replaced.borrow().clone();
            let written = match expected.as_deref() {
                Some(expected) => host.write_over(&write_path, candidate_bytes, expected),
                None => host.write(&write_path, candidate_bytes),
            };
            if !written {
                // A save over the source is also refused when the file no longer holds what was read.
                let changed = expected.as_deref().is_some_and(|expected| {
                    host.read_source(source_path)
                        .is_ok_and(|now| document_sha256(&now) != expected)
                });
                let error = if changed {
                    PdfEditError::ChangedElsewhere
                } else {
                    PdfEditError::VerificationFailed
                };
                return Err(CommitError::Edit(error));
            }
            host.written(Path::new(&write_path));
            written_bytes.set(candidate_bytes.len());
            Ok(())
        },
    )
    .map_err(save_error)?;
    record_timing(
        log,
        "pdf:save:commit-timing",
        written_bytes.get(),
        started,
        true,
    );
    Ok(result)
}

/// The commit's refusal as the page sees it: an edit error as it is, a failed replacement as a
/// failed verification.
fn save_error(error: CommitError) -> PdfEditError {
    match error {
        CommitError::Edit(error) => error,
        _ => {
            PdfEditError::VerificationFailed
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use super::*;

    fn pdf() -> Vec<u8> {
        use lopdf::{dictionary, Document, Object};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).expect("serialize fixture");
        bytes
    }

    fn silent(_: &str, _: &str) {}

    /// A real writer over a scratch directory that only grants the paths in it.
    struct Host {
        root: PathBuf,
        written: RefCell<Vec<PathBuf>>,
        fail_write: bool,
        changed_elsewhere: bool,
    }

    impl SaveHost for Host {
        fn authorize_write(&self, target: &str) -> Option<String> {
            Path::new(target)
                .starts_with(&self.root)
                .then(|| target.to_string())
        }
        fn read_source(&self, source_path: &str) -> Result<Vec<u8>, PdfEditError> {
            read(Path::new(source_path))
        }
        fn write(&self, path: &str, bytes: &[u8]) -> bool {
            if self.fail_write {
                return false;
            }
            // Replaces the file under its name, as the production writer does: hard links keep the old bytes.
            let temp = format!("{path}.{}.tmp", std::process::id());
            std::fs::write(&temp, bytes)
                .and_then(|()| std::fs::rename(&temp, path))
                .is_ok()
        }
        fn write_over(&self, path: &str, bytes: &[u8], expected_sha256: &str) -> bool {
            if self.changed_elsewhere {
                std::fs::write(path, b"theirs").expect("another program writes");
            }
            std::fs::read(path).is_ok_and(|now| document_sha256(&now) == expected_sha256)
                && self.write(path, bytes)
        }
        fn written(&self, path: &Path) {
            self.written.borrow_mut().push(path.to_path_buf());
        }
    }

    struct Fixture {
        host: Host,
        source: PathBuf,
        original: Vec<u8>,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "rightkit-pdf-save-flow-{}-{name}",
                std::process::id()
            ));
            std::fs::create_dir_all(&root).expect("scratch dir");
            let source = root.join("source.pdf");
            let original = pdf();
            std::fs::write(&source, &original).expect("write source");
            Fixture {
                host: Host {
                    root,
                    written: RefCell::new(Vec::new()),
                    fail_write: false,
                    changed_elsewhere: false,
                },
                source,
                original,
            }
        }

        fn request(&self, sha256: &str) -> PreparePdfSaveRequestMeta {
            PreparePdfSaveRequestMeta {
                source_path: self.source.to_string_lossy().into_owned(),
                expected_source_sha256: sha256.to_string(),
                annotation_pdf_base64: "AA==".to_string(),
                source_commands: Vec::new(),
            }
        }

        fn stage(&self, store: &PdfSaveTokenStore) -> PreparedPdfSaveMeta {
            let request = self.request(&document_sha256(&self.original));
            prepare_save(store, &self.source, &request, &[0], &silent).expect("stage")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.host.root);
        }
    }

    #[test]
    fn stale_source_is_refused_at_prepare_and_at_commit() {
        let fixture = Fixture::new("stale");
        let store = PdfSaveTokenStore::default();
        let request = fixture.request("not-the-digest");
        assert!(matches!(
            prepare_save(&store, &fixture.source, &request, &[0], &silent),
            Err(PdfEditError::StaleSource)
        ));
        let staged = fixture.stage(&store);
        std::fs::write(&fixture.source, b"changed outside").expect("change source");
        assert!(matches!(
            commit_save(&store, &staged.token, None, &fixture.host, &silent),
            Err(PdfEditError::WriteConflict)
        ));
        assert_eq!(
            std::fs::read(&fixture.source).expect("read back"),
            b"changed outside"
        );
    }

    #[test]
    fn prepare_then_commit_writes_the_candidate_once() {
        let fixture = Fixture::new("commit");
        let store = PdfSaveTokenStore::default();
        let staged = fixture.stage(&store);
        let result =
            commit_save(&store, &staged.token, None, &fixture.host, &silent).expect("commit");
        assert_eq!(result.document_sha256, staged.candidate_sha256);
        assert_eq!(
            std::fs::read(&fixture.source).expect("read back"),
            staged.candidate_bytes
        );
        assert_eq!(fixture.host.written.borrow().len(), 1);
        assert!(matches!(
            commit_save(&store, &staged.token, None, &fixture.host, &silent),
            Err(PdfEditError::WriteConflict)
        ));
    }

    #[test]
    fn a_token_staged_through_a_hard_link_dies_with_the_first_save() {
        let fixture = Fixture::new("hard-link");
        let store = PdfSaveTokenStore::default();
        let sibling = fixture.source.with_file_name("sibling.pdf");
        std::fs::hard_link(&fixture.source, &sibling).expect("hard link");
        let through_source = fixture.stage(&store);
        let request = PreparePdfSaveRequestMeta {
            source_path: sibling.to_string_lossy().into_owned(),
            expected_source_sha256: document_sha256(&fixture.original),
            annotation_pdf_base64: "AA==".to_string(),
            source_commands: Vec::new(),
        };
        let through_sibling =
            prepare_save(&store, &sibling, &request, &[0], &silent).expect("stage sibling");
        commit_save(
            &store,
            &through_source.token,
            Some(sibling.to_string_lossy().into_owned()),
            &fixture.host,
            &silent,
        )
        .expect("first save");
        assert!(matches!(
            commit_save(
                &store,
                &through_sibling.token,
                Some(fixture.source.to_string_lossy().into_owned()),
                &fixture.host,
                &silent,
            ),
            Err(PdfEditError::WriteConflict)
        ));
        assert_eq!(
            std::fs::read(&fixture.source).expect("read source"),
            fixture.original
        );
    }

    #[test]
    fn a_refused_target_keeps_the_token() {
        let fixture = Fixture::new("target");
        let store = PdfSaveTokenStore::default();
        let staged = fixture.stage(&store);
        let outside = Some("/not-granted/out.pdf".to_string());
        assert!(matches!(
            commit_save(&store, &staged.token, outside, &fixture.host, &silent),
            Err(PdfEditError::WriteConflict)
        ));
        assert!(commit_save(&store, &staged.token, None, &fixture.host, &silent).is_ok());
    }

    #[test]
    fn a_failed_write_leaves_the_source_and_other_tokens() {
        let mut fixture = Fixture::new("write-fails");
        let store = PdfSaveTokenStore::default();
        let first = fixture.stage(&store);
        let second = fixture.stage(&store);
        fixture.host.fail_write = true;
        assert!(matches!(
            commit_save(&store, &first.token, None, &fixture.host, &silent),
            Err(PdfEditError::VerificationFailed)
        ));
        assert_eq!(
            std::fs::read(&fixture.source).expect("read back"),
            fixture.original
        );
        assert!(fixture.host.written.borrow().is_empty());
        fixture.host.fail_write = false;
        assert!(commit_save(&store, &second.token, None, &fixture.host, &silent).is_ok());
    }

    #[cfg(feature = "merge")]
    #[test]
    fn a_split_never_replaces_its_source_under_another_name() {
        let fixture = Fixture::new("split");
        let store = PdfSaveTokenStore::default();
        let path = fixture.source.to_string_lossy().into_owned();
        let expected = document_sha256(&fixture.original);
        let source = SourceFile {
            path: &path,
            read_path: &fixture.source,
            expected_sha256: &expected,
        };
        let staged = prepare_split_save(&store, source, &[1]).expect("split");
        let alias = fixture.host.root.join(".").join("source.pdf");
        let hard = fixture.host.root.join("hard.pdf");
        std::fs::hard_link(&fixture.source, &hard).expect("hard link");
        assert!(matches!(
            commit_save(
                &store,
                &staged.token,
                Some(hard.to_string_lossy().into_owned()),
                &fixture.host,
                &silent
            ),
            Err(PdfEditError::WriteConflict)
        ));
        let staged = prepare_split_save(&store, source, &[1]).expect("split again");
        assert!(matches!(
            commit_save(
                &store,
                &staged.token,
                Some(alias.to_string_lossy().into_owned()),
                &fixture.host,
                &silent
            ),
            Err(PdfEditError::WriteConflict)
        ));
        assert_eq!(
            std::fs::read(&fixture.source).expect("read back"),
            fixture.original
        );
    }

    #[test]
    fn a_save_over_the_source_keeps_a_change_made_during_the_write() {
        let mut fixture = Fixture::new("changed-elsewhere");
        let store = PdfSaveTokenStore::default();
        let staged = fixture.stage(&store);
        fixture.host.changed_elsewhere = true;
        let refusal =
            commit_save(&store, &staged.token, None, &fixture.host, &silent).expect_err("refused");
        assert_eq!(refusal.code(), "write_conflict");
        assert_eq!(
            refusal.to_string(),
            "the file was changed by another program"
        );
        assert_eq!(
            std::fs::read(&fixture.source).expect("read back"),
            b"theirs"
        );
    }

    /// A host that implements only `write`, so it has no checked replacement of its own.
    struct WriteOnlyHost {
        root: PathBuf,
        writes: RefCell<usize>,
    }

    impl SaveHost for WriteOnlyHost {
        fn authorize_write(&self, target: &str) -> Option<String> {
            Path::new(target)
                .starts_with(&self.root)
                .then(|| target.to_string())
        }
        fn read_source(&self, source_path: &str) -> Result<Vec<u8>, PdfEditError> {
            read(Path::new(source_path))
        }
        fn write(&self, path: &str, bytes: &[u8]) -> bool {
            *self.writes.borrow_mut() += 1;
            std::fs::write(path, bytes).is_ok()
        }
        fn written(&self, _path: &Path) {}
    }

    #[test]
    fn a_host_without_a_checked_write_over_cannot_save_over_its_source() {
        let fixture = Fixture::new("write-only");
        let store = PdfSaveTokenStore::default();
        let staged = fixture.stage(&store);
        let host = WriteOnlyHost {
            root: fixture.host.root.clone(),
            writes: RefCell::new(0),
        };
        assert!(commit_save(&store, &staged.token, None, &host, &silent).is_err());
        assert_eq!(*host.writes.borrow(), 0);
        assert_eq!(
            std::fs::read(&fixture.source).expect("read back"),
            fixture.original
        );
    }

    #[test]
    fn tool_saves_refuse_a_stale_source() {
        let fixture = Fixture::new("tool-stale");
        let store = PdfSaveTokenStore::default();
        let source = SourceFile {
            path: "doc",
            read_path: &fixture.source,
            expected_sha256: "not-the-digest",
        };
        let failure = prepare_searchable_save(&store, source, &[]).expect_err("stale");
        assert_eq!(failure.code, "stale_source");
    }

    #[test]
    fn annotation_payload_must_decode_and_not_be_empty() {
        let fixture = Fixture::new("annotation");
        for bad in ["", "%%%"] {
            let mut request = fixture.request("any");
            request.annotation_pdf_base64 = bad.to_string();
            assert!(matches!(
                decode_annotation(&request, &silent),
                Err(PdfEditError::AnnotationSerializationFailed)
            ));
        }
        assert_eq!(
            decode_annotation(&fixture.request("any"), &silent).expect("sentinel"),
            [0]
        );
    }

    #[test]
    fn a_preview_writes_nothing_and_refuses_a_stale_source() {
        let fixture = Fixture::new("preview");
        let request = ComposePdfPreviewRequest {
            source_path: "doc".to_string(),
            expected_source_sha256: "not-the-digest".to_string(),
            source_commands: Vec::new(),
        };
        assert!(matches!(
            compose_preview(&fixture.source, &request, &silent),
            Err(PdfEditError::StaleSource)
        ));
        assert_eq!(
            std::fs::read(&fixture.source).expect("read back"),
            fixture.original
        );
    }

    #[test]
    fn a_missing_source_is_named_as_not_found() {
        let fixture = Fixture::new("missing");
        let store = PdfSaveTokenStore::default();
        let missing = fixture.host.root.join("absent.pdf");
        match prepare_save(&store, &missing, &fixture.request("any"), &[0], &silent) {
            Err(error) => assert_eq!(error.code(), "file_not_found"),
            Ok(_) => panic!("a missing source must not stage a save"),
        }
    }
}
