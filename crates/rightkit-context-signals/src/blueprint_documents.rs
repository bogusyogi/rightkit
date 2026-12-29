//! Read-only check of a repository's Markdown documents against its files and each other.
//!
//! Nothing is moved, edited or archived. A document is `superseded` only when it, or its own
//! opening lines, name a replacement that exists; every weaker sign is left to the owner.

use crate::ledger::link_projection::{
    is_external_target, normalize_relative_target, percent_decode, split_fragment,
};
use comrak::nodes::NodeValue;
use rightkit_child_process::{run_git_read, CaptureOptions};
use rightkit_repo_graph::doc_claims::document_references;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

const GIT_TIMEOUT: Duration = Duration::from_secs(30);
const GIT_OUTPUT_CAP: usize = 16 * 1024 * 1024;
const MAX_DOCUMENTS: usize = 20_000;
const MAX_DOCUMENT_BYTES: u64 = 1_048_576;
const OPENING_LINES: usize = 10;

/// File names a checkout or the agents working in it read; these stay in Git.
const ENTRY_DOCUMENTS: [&str; 8] = [
    "readme.md",
    "agents.md",
    "claude.md",
    "contributing.md",
    "changelog.md",
    "security.md",
    "license.md",
    "skill.md",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentVerdictV1 {
    Current,
    Superseded,
    MissingReference,
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingReferenceV1 {
    pub line: usize,
    pub target: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckedDocumentV1 {
    pub path: String,
    pub verdict: DocumentVerdictV1,
    /// The replacement document, only for `superseded`.
    pub replacement: Option<String>,
    pub missing: Vec<MissingReferenceV1>,
    /// Why the owner has to look, only for `uncertain`.
    pub reasons: Vec<String>,
    pub tracked_in_git: bool,
    /// An entry document, or one a current entry document leads to. It is always kept in Git.
    pub checkout_critical: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentCheckV1 {
    pub schema: &'static str,
    pub documents: Vec<CheckedDocumentV1>,
    /// Documents that were not read, with the reason.
    pub skipped: Vec<(String, &'static str)>,
}

struct Read {
    checked: CheckedDocumentV1,
    links_to: BTreeSet<String>,
    title: Option<String>,
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let options = CaptureOptions::new()
        .timeout(GIT_TIMEOUT)
        .stdout_cap(GIT_OUTPUT_CAP)
        .stderr_cap(4096);
    let output = run_git_read(root, args, &options)
        .map_err(|error| format!("blueprint_documents_git: {error}"))?;
    if output.timed_out || output.stdout.truncated || !output.status.success() {
        return Err("blueprint_documents_git: not a readable Git repository".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout.bytes).into_owned())
}

fn listed(root: &Path, args: &[&str]) -> Result<BTreeSet<String>, String> {
    Ok(git(root, args)?
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

fn is_markdown(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".md", ".mdx", ".markdown"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

fn is_entry_document(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    ENTRY_DOCUMENTS.contains(&name.as_str()) || path.starts_with(".github/")
}

/// Every link and image target of a document with its line.
fn links(text: &str) -> Vec<(usize, String)> {
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, text, &comrak::Options::default());
    root.descendants()
        .filter_map(|node| {
            let data = node.data.borrow();
            match &data.value {
                NodeValue::Link(link) | NodeValue::Image(link) => {
                    Some((data.sourcepos.start.line, link.url.clone()))
                }
                _ => None,
            }
        })
        .collect()
}

/// The repository path a relative link names, or `None` for a URL, an anchor or an escape.
fn link_path(document: &str, url: &str) -> Option<String> {
    let (target, _) = split_fragment(url);
    if target.is_empty() || is_external_target(target) || target.starts_with("//") {
        return None;
    }
    normalize_relative_target(document, &percent_decode(target))
}

fn says_replaced(line: &str) -> bool {
    let plain = line
        .trim_start_matches(['>', '*', '_', '#', ' ', '\u{feff}'])
        .to_ascii_lowercase();
    let plain = plain.strip_prefix("status:").unwrap_or(&plain).trim_start();
    plain.starts_with("superseded by") || plain.starts_with("replaced by")
}

fn read_document(root: &Path, path: &str, text: &str, files: &BTreeSet<String>) -> Read {
    let exists = |candidate: &str| root.join(candidate).exists();
    let found = document_references(path, text, &|candidate| root.join(candidate).is_file());
    let parent = path.rsplit_once('/').map(|(parent, _)| parent);
    let resolve = |written: &str| {
        let beside = parent.map(|parent| format!("{parent}/{written}"));
        if let Some(beside) = beside.filter(|candidate| exists(candidate)) {
            return Some(beside);
        }
        if exists(written) {
            return Some(written.to_owned());
        }
        let suffix = format!("/{written}");
        files
            .iter()
            .find(|file| file.ends_with(&suffix) && exists(file))
            .cloned()
    };
    let mut missing = Vec::new();
    let mut links_to = BTreeSet::new();
    for (line, written) in &found.paths {
        match resolve(written) {
            Some(target) => {
                links_to.insert(target);
            }
            None => missing.push(MissingReferenceV1 {
                line: *line,
                target: written.clone(),
            }),
        }
    }
    let document_links = links(text);
    for (line, url) in &document_links {
        let Some(target) = link_path(path, url) else {
            continue;
        };
        if exists(&target) {
            links_to.insert(target);
        } else {
            missing.push(MissingReferenceV1 {
                line: *line,
                target,
            });
        }
    }
    missing.sort_by(|a, b| (a.line, &a.target).cmp(&(b.line, &b.target)));
    missing.dedup();

    let mut replacement = found.superseded_by.clone();
    let mut reasons = Vec::new();
    let opening = text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .take(OPENING_LINES)
        .find(|(_, line)| says_replaced(line));
    if let (None, Some((index, _))) = (&replacement, opening) {
        replacement = document_links
            .iter()
            .filter(|(line, _)| *line == index + 1)
            .filter_map(|(_, url)| link_path(path, url))
            .find(|target| target != path && is_markdown(target) && exists(target));
        if replacement.is_none() {
            reasons.push("says it is replaced, with no link to an existing document".into());
        }
    }
    if replacement.is_none() {
        if let Some(reason) = found.invalid_marker {
            reasons.push(format!("supersession marker not accepted: {reason}"));
        }
        match found.status {
            "superseded" => reasons.push("superseded, with no replacement named".into()),
            "archived" => reasons.push("in an archive folder, with no replacement named".into()),
            _ => {}
        }
    }
    let title = text
        .lines()
        .find_map(|line| line.strip_prefix("# "))
        .map(|title| title.trim().to_lowercase());
    Read {
        checked: CheckedDocumentV1 {
            path: path.to_owned(),
            verdict: DocumentVerdictV1::Current,
            replacement,
            missing,
            reasons,
            tracked_in_git: false,
            checkout_critical: false,
        },
        links_to,
        title,
    }
}

/// Doubts that only another document can raise: a "supersedes" line naming this one, or a shared
/// title. Both are for the owner; neither marks a document superseded.
fn compare_peers(documents: &mut [Read], claims: &[(String, String)]) {
    let mut titles: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for document in documents.iter() {
        let checked = &document.checked;
        if checked.replacement.is_none() && !is_entry_document(&checked.path) {
            if let Some(title) = &document.title {
                titles
                    .entry(title.clone())
                    .or_default()
                    .push(checked.path.clone());
            }
        }
    }
    for document in documents.iter_mut() {
        if document.checked.replacement.is_some() {
            continue;
        }
        let path = document.checked.path.clone();
        for (by, target) in claims {
            if *target == path && *by != path {
                document
                    .checked
                    .reasons
                    .push(format!("{by} says it supersedes this"));
            }
        }
        if let Some(same) = document.title.as_ref().and_then(|title| titles.get(title)) {
            for other in same.iter().filter(|other| **other != path) {
                document
                    .checked
                    .reasons
                    .push(format!("same title as {other}"));
            }
        }
    }
}

/// The documents each "supersedes" line of a document names, by link or written path.
fn supersedes_claims(path: &str, text: &str) -> Vec<(String, String)> {
    let linked = links(text);
    let written = document_references(path, text, &|_| false).paths;
    text.lines()
        .enumerate()
        .filter(|(_, line)| line.to_ascii_lowercase().contains("supersedes"))
        .flat_map(|(index, _)| {
            let by_link = linked
                .iter()
                .filter(move |(line, _)| *line == index + 1)
                .filter_map(|(_, url)| link_path(path, url));
            let by_path = written
                .iter()
                .filter(move |(line, _)| *line == index + 1)
                .map(|(_, target)| target.clone());
            by_link.chain(by_path).collect::<Vec<_>>()
        })
        .map(|target| (path.to_owned(), target))
        .collect()
}

fn mark_checkout_critical(documents: &mut [Read]) {
    let index: BTreeMap<String, usize> = documents
        .iter()
        .enumerate()
        .map(|(at, document)| (document.checked.path.clone(), at))
        .collect();
    let mut queue: Vec<usize> = (0..documents.len())
        .filter(|at| is_entry_document(&documents[*at].checked.path))
        .collect();
    while let Some(at) = queue.pop() {
        if std::mem::replace(&mut documents[at].checked.checkout_critical, true) {
            continue;
        }
        if documents[at].checked.replacement.is_none() {
            queue.extend(
                documents[at]
                    .links_to
                    .iter()
                    .filter_map(|target| index.get(target)),
            );
        }
    }
}

/// Check every tracked or unignored Markdown document of the Git repository holding `folder`.
pub fn check_documents(folder: &Path) -> Result<DocumentCheckV1, String> {
    let top = git(folder, &["rev-parse", "--show-toplevel"])?;
    let root = Path::new(top.trim_end_matches(['\n', '\r']));
    let tracked = listed(root, &["ls-files", "-z", "--cached"])?;
    let mut files = listed(root, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    files.extend(tracked.iter().cloned());
    let mut documents = Vec::new();
    let mut claims = Vec::new();
    let mut skipped = Vec::new();
    for path in files.iter().filter(|path| is_markdown(path)) {
        let full = root.join(path);
        let reason = match std::fs::symlink_metadata(&full) {
            Err(_) => Some("not on disk"),
            Ok(metadata) if !metadata.is_file() => Some("not a regular file"),
            Ok(metadata) if metadata.len() > MAX_DOCUMENT_BYTES => Some("too large"),
            Ok(_) if documents.len() >= MAX_DOCUMENTS => Some("document ceiling"),
            Ok(_) => None,
        };
        if let Some(reason) = reason {
            skipped.push((path.clone(), reason));
            continue;
        }
        let Ok(bytes) = std::fs::read(&full) else {
            skipped.push((path.clone(), "unreadable"));
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        claims.extend(supersedes_claims(path, &text));
        let mut read = read_document(root, path, &text, &files);
        read.checked.tracked_in_git = tracked.contains(path);
        documents.push(read);
    }
    compare_peers(&mut documents, &claims);
    mark_checkout_critical(&mut documents);
    let documents = documents
        .into_iter()
        .map(|read| {
            let mut checked = read.checked;
            checked.verdict = if checked.replacement.is_some() {
                DocumentVerdictV1::Superseded
            } else if !checked.missing.is_empty() {
                DocumentVerdictV1::MissingReference
            } else if !checked.reasons.is_empty() {
                DocumentVerdictV1::Uncertain
            } else {
                DocumentVerdictV1::Current
            };
            checked
        })
        .collect();
    Ok(DocumentCheckV1 {
        schema: "membrane.blueprint.document_check.v1",
        documents,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn each_document_gets_its_verdict_and_nothing_changes() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let write = |path: &str, text: &str| {
            let full = root.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        };
        write("README.md", "# Tool\nSee [the guide](docs/guide.md).\n");
        write("docs/guide.md", "# Guide\nThe code is `src/main.rs`.\n");
        write(
            "docs/old.md",
            "# Old\nSuperseded by [the guide](guide.md).\n",
        );
        write(
            "docs/gone.md",
            "# Gone\nRead `src/removed.rs` and [this](lost.md).\n",
        );
        write("docs/vague.md", "# Vague\nReplaced by the new design.\n");
        write("src/main.rs", "fn main() {}\n");
        for args in [&["init", "-q"][..], &["add", "-A"]] {
            let status = Command::new("git").args(args).current_dir(root).status();
            assert!(status.unwrap().success());
        }
        let report = check_documents(&root.join("docs")).unwrap();
        let by_path: BTreeMap<&str, &CheckedDocumentV1> = report
            .documents
            .iter()
            .map(|document| (document.path.as_str(), document))
            .collect();
        use DocumentVerdictV1::*;
        for (path, verdict, critical) in [
            ("README.md", Current, true),
            ("docs/guide.md", Current, true),
            ("docs/old.md", Superseded, false),
            ("docs/gone.md", MissingReference, false),
            ("docs/vague.md", Uncertain, false),
        ] {
            let document = by_path[path];
            assert_eq!(
                (document.verdict, document.checkout_critical),
                (verdict, critical),
                "{path}: {document:?}"
            );
        }
        assert_eq!(
            by_path["docs/old.md"].replacement.as_deref(),
            Some("docs/guide.md")
        );
        let missing: Vec<&str> = by_path["docs/gone.md"]
            .missing
            .iter()
            .map(|missing| missing.target.as_str())
            .collect();
        assert_eq!(missing, ["docs/lost.md", "src/removed.rs"]);
        assert!(root.join("docs/old.md").is_file());
    }
}
