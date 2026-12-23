//! `blueprint commit-check`: whether a commit's graph is fresh, complete, clean and without findings.

use crate::modes::DispatchOutcome;
use rightkit_child_process::{run_command_capture, CaptureOptions, OwnedCommand};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SCHEMA: &str = "membrane.blueprint.commit_check.v1";
pub const EXIT_FAILED: i32 = 1;
const GIT_DEADLINE: Duration = Duration::from_secs(30);
const GIT_OUTPUT_CAP: usize = 64 * 1024 * 1024;
const GIT_ERROR_CAP: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Guarantee {
    Fresh,
    Complete,
    Clean,
    Findings,
}

impl Guarantee {
    pub fn as_str(self) -> &'static str {
        match self {
            Guarantee::Fresh => "fresh",
            Guarantee::Complete => "complete",
            Guarantee::Clean => "clean",
            Guarantee::Findings => "findings",
        }
    }
}

#[derive(Debug)]
pub struct Failure {
    pub guarantee: Guarantee,
    pub reason: String,
}

fn fail(guarantee: Guarantee, reason: impl Into<String>) -> Failure {
    Failure {
        guarantee,
        reason: reason.into(),
    }
}

pub struct Request {
    pub root: PathBuf,
    pub commit: String,
    pub cover: Vec<String>,
}

pub struct Read {
    pub tree: String,
    pub covered: Vec<String>,
    pub store: Option<String>,
    pub generation: Option<String>,
    pub findings: usize,
    pub unanalysed: Vec<(String, String)>,
    pub served: Vec<Value>,
}

pub trait Source {
    fn status(&self, root: &Path) -> Result<Map<String, Value>, String>;
    fn findings(&self, root: &Path) -> Result<Map<String, Value>, String>;
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = OwnedCommand::new("git");
    command
        .command_mut()
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let options = CaptureOptions::new()
        .stdout_cap(GIT_OUTPUT_CAP)
        .stderr_cap(GIT_ERROR_CAP)
        .timeout(GIT_DEADLINE);
    let output = run_command_capture(command, None, &options)
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    if output.timed_out {
        return Err(format!(
            "git {} did not finish in {} s",
            args.join(" "),
            GIT_DEADLINE.as_secs()
        ));
    }
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr.bytes).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout.bytes).into_owned())
}

fn clean_at(root: &Path, commit: &str) -> bool {
    let head = git(root, &["rev-parse", "HEAD"]).map(|text| text.trim().to_owned());
    if head.as_deref() != Ok(commit) {
        return false;
    }
    git(root, &["status", "--porcelain", "--untracked-files=normal"])
        .map(|text| text.trim().is_empty())
        .unwrap_or(false)
}

fn real(path: &str) -> PathBuf {
    let trimmed = path.strip_prefix(r"\\?\").unwrap_or(path);
    std::fs::canonicalize(trimmed).unwrap_or_else(|_| PathBuf::from(trimmed))
}

fn same_folder(a: &str, b: &Path) -> bool {
    real(a) == std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf())
}

fn at<'a>(value: &'a Map<String, Value>, path: &[&str]) -> Option<&'a Value> {
    let mut current = value.get(path[0])?;
    for key in &path[1..] {
        current = current.get(*key)?;
    }
    Some(current)
}

fn text(value: &Map<String, Value>, path: &[&str]) -> String {
    at(value, path)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn yes(value: &Map<String, Value>, path: &[&str]) -> bool {
    at(value, path).and_then(Value::as_bool) == Some(true)
}

fn no(value: &Map<String, Value>, path: &[&str]) -> bool {
    at(value, path).and_then(Value::as_bool) == Some(false)
}

fn zero(value: &Map<String, Value>, path: &[&str]) -> bool {
    at(value, path).and_then(Value::as_i64) == Some(0)
}

fn count(value: &Map<String, Value>, path: &[&str]) -> Option<i64> {
    at(value, path).and_then(Value::as_i64)
}

fn receipt<'a>(path: &[&'a str]) -> Vec<&'a str> {
    let mut full = vec!["freshnessReceipt"];
    full.extend_from_slice(path);
    full
}

pub fn status_problem(status: &Map<String, Value>, root: &Path, commit: &str) -> Option<Failure> {
    if text(status, &["schema"]) != "membrane.blueprint.v1"
        || text(status, &["operation"]) != "status"
    {
        return Some(fail(
            Guarantee::Fresh,
            "its status answer is not in the form this check knows",
        ));
    }
    if text(status, &["state"]) != "fresh"
        || !yes(status, &["fresh"])
        || text(status, &receipt(&["freshness"])) != "fresh"
        || text(status, &receipt(&["schema"])) != "BlueprintFreshnessReceiptV1"
    {
        return Some(fail(Guarantee::Fresh, "its graph is stale"));
    }
    if !yes(status, &["complete"])
        || !zero(status, &["truncationReasonCount"])
        || !zero(status, &["truncationReasonsOmitted"])
    {
        return Some(fail(Guarantee::Complete, "its graph is incomplete"));
    }
    let generation = text(status, &["generationId"]);
    if generation.is_empty()
        || text(status, &["sourceHash"]).is_empty()
        || text(status, &receipt(&["generationId"])) != generation
    {
        return Some(fail(
            Guarantee::Fresh,
            "its answer names no graph generation",
        ));
    }
    let repo_root = text(status, &["repoRoot"]);
    if repo_root.is_empty() || !same_folder(&repo_root, root) {
        return Some(fail(Guarantee::Fresh, "its graph is of another folder"));
    }
    if text(status, &["sourceObservation", "head"]) != commit
        || text(status, &receipt(&["current", "vcs_revision"])) != commit
        || text(status, &receipt(&["generation", "indexed_revision"])) != commit
    {
        return Some(fail(Guarantee::Fresh, "its graph is of another commit"));
    }
    if !no(status, &["sourceObservation", "dirty"])
        || !no(status, &receipt(&["current", "dirty"]))
        || !yes(status, &receipt(&["current", "available"]))
    {
        return Some(fail(
            Guarantee::Clean,
            "it saw files that differ from the commit",
        ));
    }
    if text(status, &receipt(&["observationMode"])) != "live_observation"
        || !yes(status, &receipt(&["liveSourceObserved"]))
    {
        return Some(fail(
            Guarantee::Fresh,
            "it did not look at the files themselves",
        ));
    }
    None
}

pub fn findings_problem(
    found: &Map<String, Value>,
    root: &Path,
    generation: &str,
    paths: &[String],
) -> Option<Failure> {
    let findings = found.get("findings").and_then(Value::as_array);
    let omissions = found.get("omissions").and_then(Value::as_array);
    let parsed = count(found, &["coverage", "filesParsed"]);
    let scanned = count(found, &["coverage", "filesScanned"]);
    let omitted = count(found, &["coverage", "omissionCount"]);
    let (Some(_), Some(omissions), Some(parsed), Some(scanned), Some(omitted)) =
        (findings, omissions, parsed, scanned, omitted)
    else {
        return Some(fail(
            Guarantee::Findings,
            "its findings answer is not in the form this check knows, or leaves a part out",
        ));
    };
    if text(found, &["schema"]) != "membrane.blueprint.v1"
        || text(found, &["kind"]) != "findings.get"
    {
        return Some(fail(
            Guarantee::Findings,
            "its findings answer is not in the form this check knows, or leaves a part out",
        ));
    }
    if text(found, &["freshness"]) != "current" || text(found, &["generationId"]) != generation {
        return Some(fail(
            Guarantee::Fresh,
            "its findings are not of the graph it reported",
        ));
    }
    let found_root = text(found, &["root"]);
    if found_root.is_empty() || !same_folder(&found_root, root) {
        return Some(fail(Guarantee::Fresh, "its findings are of another folder"));
    }
    let hashes: BTreeMap<String, String> = found
        .get("perFileContentHashes")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(path, hash)| (path.clone(), hash.as_str().unwrap_or_default().to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let unanalysed = omissions
        .iter()
        .filter(|omission| {
            omission.get("reason").and_then(Value::as_str) == Some("unsupported_language")
                && omission
                    .get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|path| paths.iter().any(|covered| covered == path))
        })
        .count() as i64;
    if omitted != omissions.len() as i64
        || scanned != hashes.len() as i64
        || parsed < paths.len() as i64 - unanalysed
    {
        return Some(fail(
            Guarantee::Complete,
            "its coverage numbers do not add up",
        ));
    }
    let needed: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    for path in paths {
        if hashes.get(path).is_none_or(String::is_empty) {
            return Some(fail(
                Guarantee::Complete,
                format!("it did not cover {path}"),
            ));
        }
    }
    for omission in omissions {
        let path = omission
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let reason = omission
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(reason, "package_specifier" | "unsupported_language") {
            continue;
        }
        if path.is_empty() || needed.contains(path.replace('\\', "/").as_str()) {
            return Some(fail(
                Guarantee::Complete,
                format!("it left out {path} ({reason})"),
            ));
        }
    }
    None
}

fn covered_paths(root: &Path, commit: &str, cover: &[String]) -> Result<Vec<String>, String> {
    let listing = git(root, &["ls-tree", "-r", "-z", "--name-only", commit])?;
    Ok(listing
        .split('\0')
        .filter(|path| !path.is_empty())
        .filter(|path| cover.iter().any(|ext| path.ends_with(ext.as_str())))
        .map(str::to_owned)
        .collect())
}

pub fn check(request: &Request, source: &dyn Source) -> (Read, Option<Failure>) {
    let root = request.root.as_path();
    let commit = request.commit.as_str();
    let mut read = Read {
        tree: String::new(),
        covered: Vec::new(),
        store: None,
        generation: None,
        findings: 0,
        unanalysed: Vec::new(),
        served: Vec::new(),
    };
    match git(root, &["rev-parse", &format!("{commit}^{{tree}}")]) {
        Ok(tree) => read.tree = tree.trim().to_owned(),
        Err(error) => {
            return (
                read,
                Some(fail(
                    Guarantee::Clean,
                    format!("the commit cannot be read: {error}"),
                )),
            )
        }
    }
    match covered_paths(root, commit, &request.cover) {
        Ok(paths) => read.covered = paths,
        Err(error) => {
            return (
                read,
                Some(fail(
                    Guarantee::Complete,
                    format!("the commit's files cannot be listed: {error}"),
                )),
            )
        }
    }
    if read.covered.is_empty() {
        return (
            read,
            Some(fail(
                Guarantee::Complete,
                "the commit has no file with the extensions Blueprint must cover",
            )),
        );
    }
    if !clean_at(root, commit) {
        return (
            read,
            Some(fail(
                Guarantee::Clean,
                "the folder is not a clean checkout of the commit",
            )),
        );
    }
    let status = match source.status(root) {
        Ok(status) => status,
        Err(error) => {
            return (
                read,
                Some(fail(
                    Guarantee::Fresh,
                    format!("'status' gave no answer: {error}"),
                )),
            )
        }
    };
    read.store = at(&status, &["storePath"])
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(problem) = status_problem(&status, root, commit) {
        return (read, Some(problem));
    }
    let generation = text(&status, &["generationId"]);
    read.generation = Some(generation.clone());
    read.served
        .push(status.get("servedBy").cloned().unwrap_or(Value::Null));
    let found = match source.findings(root) {
        Ok(found) => found,
        Err(error) => {
            return (
                read,
                Some(fail(
                    Guarantee::Findings,
                    format!("'findings' gave no answer: {error}"),
                )),
            )
        }
    };
    read.served
        .push(found.get("servedBy").cloned().unwrap_or(Value::Null));
    if read.served[0] != read.served[1] {
        return (
            read,
            Some(fail(
                Guarantee::Fresh,
                "its status and findings were answered by different engines",
            )),
        );
    }
    read.unanalysed = unanalysed(&found, &read.covered);
    if let Some(problem) = findings_problem(&found, root, &generation, &read.covered) {
        return (read, Some(problem));
    }
    if !clean_at(root, commit) {
        return (
            read,
            Some(fail(
                Guarantee::Clean,
                "the files changed while it was answering",
            )),
        );
    }
    read.findings = found
        .get("findings")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if read.findings > 0 {
        let reason = format!("{} finding(s)", read.findings);
        return (read, Some(fail(Guarantee::Findings, reason)));
    }
    (read, None)
}

fn unanalysed(found: &Map<String, Value>, covered: &[String]) -> Vec<(String, String)> {
    let mut paths: Vec<(String, String)> = found
        .get("omissions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|omission| {
            let reason = omission.get("reason").and_then(Value::as_str)?;
            let path = omission.get("path").and_then(Value::as_str)?;
            (reason == "unsupported_language" && covered.iter().any(|c| c == path))
                .then(|| (path.to_owned(), reason.to_owned()))
        })
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

pub fn report(request: &Request, read: &Read, failure: Option<&Failure>, version: &str) -> Value {
    let mut reads = vec![
        json!({"what": "the commit's tree", "commit": request.commit, "tree": read.tree}),
        json!({"what": "the working folder, to show it is a clean checkout of the commit", "path": request.root}),
    ];
    if let Some(store) = &read.store {
        reads.push(json!({"what": "the Blueprint graph store", "path": store}));
    }
    reads.push(json!({"what": "this membrane binary", "version": version}));
    json!({
        "schema": SCHEMA,
        "pass": failure.is_none(),
        "failed": failure.map(|f| f.guarantee.as_str()),
        "reason": failure.map(|f| f.reason.as_str()),
        "commit": request.commit,
        "repoRoot": request.root,
        "cover": request.cover,
        "coveredFiles": read.covered.len(),
        "generationId": read.generation,
        "findings": read.findings,
        "findingsLanguages": ["TypeScript", "JavaScript"],
        "servedBy": read.served.first().cloned().unwrap_or(Value::Null),
        "unanalysed": read
            .unanalysed
            .iter()
            .map(|(path, reason)| json!({"path": path, "reason": reason}))
            .collect::<Vec<_>>(),
        "reads": reads,
    })
}

pub fn words(request: &Request, read: &Read, failure: Option<&Failure>) -> String {
    match failure {
        None => format!(
            "blueprint commit-check: pass. The graph of {} is fresh, complete, from a clean checkout, with no findings. Findings cover TypeScript and JavaScript only; {} covered file(s) were not analysed for findings (listed in 'unanalysed').",
            request.commit,
            read.unanalysed.len()
        ),
        Some(failure) => format!(
            "blueprint commit-check: FAIL ({}). {}.",
            failure.guarantee.as_str(),
            failure.reason
        ),
    }
}

pub fn parse(repo: Option<PathBuf>, words: &[String]) -> Result<Request, String> {
    let mut commit = None;
    let mut cover = Vec::new();
    let mut iter = words.iter();
    while let Some(word) = iter.next() {
        let mut value = |name: &str| {
            iter.next()
                .cloned()
                .ok_or_else(|| format!("blueprint commit-check: {name} needs a value"))
        };
        match word.as_str() {
            "--commit" => commit = Some(value("--commit")?),
            "--cover" => cover.extend(value("--cover")?.split(',').map(str::to_owned)),
            other => return Err(format!("blueprint commit-check: unknown argument {other}")),
        }
    }
    let commit = commit.ok_or("blueprint commit-check requires --commit <full sha>")?;
    if commit.len() != 40
        || !commit
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(
            "blueprint commit-check: --commit must be a full 40-character lower-case sha".into(),
        );
    }
    if cover.is_empty() {
        return Err("blueprint commit-check requires --cover <.ext[,.ext]>".into());
    }
    let mut seen = BTreeSet::new();
    for ext in &cover {
        if ext.len() < 2
            || !ext.starts_with('.')
            || ext.contains(['/', '\\', '*', '?', '[', ']'])
            || !seen.insert(ext.clone())
        {
            return Err(format!(
                "blueprint commit-check: {ext:?} is not a file extension such as \".ts\""
            ));
        }
    }
    let root = match repo {
        Some(root) => root,
        None => std::env::current_dir()
            .map_err(|error| format!("resolve current directory: {error}"))?,
    };
    Ok(Request {
        root,
        commit,
        cover,
    })
}

pub fn run(
    repo: Option<PathBuf>,
    words_in: &[String],
    source: &dyn Source,
    version: &str,
) -> DispatchOutcome {
    let request = match parse(repo, words_in) {
        Ok(request) => request,
        Err(error) => return DispatchOutcome::UserError(error),
    };
    let (read, failure) = check(&request, source);
    println!("{}", report(&request, &read, failure.as_ref(), version));
    eprintln!("{}", words(&request, &read, failure.as_ref()));
    if failure.is_some() {
        DispatchOutcome::Exit(EXIT_FAILED)
    } else {
        DispatchOutcome::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn parse_requires_a_full_lower_case_sha_and_distinct_extensions() {
        let sha = "a".repeat(40);
        let root = Some(PathBuf::from("."));
        let ok = words(&format!("--commit {sha} --cover .ts,.js"));
        assert_eq!(parse(root.clone(), &ok).unwrap().cover, [".ts", ".js"]);
        for bad in [
            "--commit abc --cover .ts".to_owned(),
            format!("--commit {} --cover .ts", "A".repeat(40)),
            format!("--commit {sha}"),
            format!("--commit {sha} --cover ts"),
            format!("--commit {sha} --cover .ts,.ts"),
            format!("--commit {sha} --cover .*"),
        ] {
            assert!(parse(root.clone(), &words(&bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_status_of_unknown_form_fails_freshness() {
        let failure = status_problem(&Map::new(), Path::new("."), "x").unwrap();
        assert_eq!(failure.guarantee, Guarantee::Fresh);
    }
}
