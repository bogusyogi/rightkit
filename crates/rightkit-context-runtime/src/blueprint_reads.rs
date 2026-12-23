use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_child_process::{run_command_capture, CaptureOptions, OwnedCommand};
use rightkit_repo_graph::analysis_scope::{is_secret_file, RepositoryExclude};
use rightkit_repo_graph::certificate::{
    admit_exact, refusal_value, Basis, Certificate, TRUSTED_ISSUERS,
};
use rightkit_repo_graph::identity::content_digest;
use rightkit_repo_graph::security::is_confined_path;
use serde_json::{json, Map, Value};

pub const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
pub const DEFAULT_LIST_LIMIT: usize = 200;
pub const MAX_LIST_LIMIT: usize = 1000;

/// The receipt schema, named after the host's data folder.
pub fn receipt_schema() -> String {
    format!("{}EvidenceReceiptV1", crate::paths::PRODUCT_DIR_NAME)
}

const GIT_DEADLINE: Duration = Duration::from_secs(5);
const GIT_OUTPUT_CAP: usize = 64 * 1024;

pub fn flag(words: &[String], name: &str) -> Option<String> {
    let inline = format!("{name}=");
    words.iter().enumerate().find_map(|(index, word)| {
        if word == name {
            words.get(index + 1).cloned()
        } else {
            word.strip_prefix(&inline).map(str::to_owned)
        }
    })
}

fn number_flag(words: &[String], name: &str) -> Result<Option<usize>, String> {
    flag(words, name)
        .map(|value| {
            value
                .parse::<usize>()
                .map_err(|_| format!("{name} requires a whole number"))
        })
        .transpose()
}

fn refused(relative: &str, exclude: &RepositoryExclude) -> Option<&'static str> {
    let normalized = relative.replace('\\', "/");
    let mut parts = normalized.split('/').filter(|part| !part.is_empty());
    if parts.clone().any(|part| part == ".git") {
        return Some("blueprint_path_refused: the repository's own git data is outside scope");
    }
    let leaf = parts.next_back().unwrap_or_default();
    if is_secret_file(leaf) {
        return Some("blueprint_path_refused: secret file");
    }
    if exclude.file_excluded(&normalized) {
        return Some("blueprint_path_refused: excluded by .blueprintignore");
    }
    None
}

fn confined(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let candidate = root.join(relative);
    is_confined_path(root, &candidate, true)
        .map_err(|_| format!("blueprint_path_refused: {relative} is outside the repository root"))
}

fn relative_to(root: &Path, path: &Path) -> String {
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    path.strip_prefix(&canonical_root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

pub fn read_exact(root: &Path, words: &[String]) -> Result<Value, String> {
    let relative = flag(words, "--path").ok_or("blueprint read_exact requires --path")?;
    let expected = flag(words, "--hash").ok_or("blueprint read_exact requires --hash")?;
    let start = number_flag(words, "--start")?;
    let end = number_flag(words, "--end")?;
    let exclude = RepositoryExclude::load(root);
    if let Some(reason) = refused(&relative, &exclude) {
        return Err(reason.to_owned());
    }
    let path = confined(root, &relative)?;
    let metadata = std::fs::metadata(&path)
        .map_err(|error| format!("blueprint_read_failed: {relative}: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("blueprint_read_failed: {relative} is not a file"));
    }
    if metadata.len() > MAX_READ_BYTES {
        return Err(format!(
            "blueprint_read_too_large: {relative} is {} bytes, limit {MAX_READ_BYTES}",
            metadata.len()
        ));
    }
    let bytes = std::fs::read(&path)
        .map_err(|error| format!("blueprint_read_failed: {relative}: {error}"))?;
    let actual = content_digest(&bytes);
    if actual != expected {
        return Err(format!(
            "blueprint_hash_mismatch: {relative} hashes to {actual}, expected {expected}; the file changed since it was indexed or listed"
        ));
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    let first = start.unwrap_or(1).max(1);
    let last = end.unwrap_or(lines.len()).min(lines.len());
    let body = if first > last {
        String::new()
    } else {
        lines[first - 1..last].join("\n")
    };
    Ok(json!({
        "operation": "read_exact",
        "path": relative_to(root, &path),
        "hash": actual,
        "bytes": bytes.len(),
        "lineCount": lines.len(),
        "start": first,
        "end": last,
        "text": body,
    }))
}

pub fn list(root: &Path, words: &[String]) -> Result<Value, String> {
    let relative = flag(words, "--path").unwrap_or_default();
    let limit = number_flag(words, "--limit")?
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT);
    let exclude = RepositoryExclude::load(root);
    let directory = confined(root, &relative)?;
    let reader = std::fs::read_dir(&directory)
        .map_err(|error| format!("blueprint_list_failed: {relative}: {error}"))?;
    let mut names: Vec<_> = reader.filter_map(Result::ok).collect();
    names.sort_by_key(std::fs::DirEntry::file_name);
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in names {
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = if relative.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", relative.trim_end_matches(['/', '\\']))
        };
        if refused(&child, &exclude).is_some() {
            continue;
        }
        if entries.len() >= limit {
            truncated = true;
            break;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            entries.push(json!({"name": name, "path": child, "kind": "dir"}));
            continue;
        }
        let declared = entry.metadata().map_or(0, |metadata| metadata.len());
        let (size, hash) = if declared <= MAX_READ_BYTES {
            match std::fs::read(entry.path()) {
                Ok(bytes) if bytes.len() as u64 <= MAX_READ_BYTES => {
                    (bytes.len() as u64, Some(content_digest(&bytes)))
                }
                Ok(bytes) => (bytes.len() as u64, None),
                Err(_) => (declared, None),
            }
        } else {
            (declared, None)
        };
        entries.push(
            json!({"name": name, "path": child, "kind": "file", "bytes": size, "hash": hash}),
        );
    }
    Ok(json!({
        "operation": "list",
        "path": relative,
        "count": entries.len(),
        "truncated": truncated,
        "entries": entries,
    }))
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Option<String> {
    let mut command = OwnedCommand::new("git");
    // A read that is killed at its deadline must not leave `.git/index.lock` behind.
    command
        .command_mut()
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(args)
        .current_dir(root);
    let options = CaptureOptions::new()
        .stdout_cap(GIT_OUTPUT_CAP)
        .stderr_cap(0)
        .timeout(GIT_DEADLINE);
    let output = run_command_capture(command, None, &options).ok()?;
    if output.timed_out || !output.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&output.stdout.bytes)
            .trim()
            .to_owned(),
    )
}

fn extractor_versions(status: &Value) -> BTreeMap<String, String> {
    let layers = [
        "/providerComposition/layers",
        "/manifest/providerComposition/layers",
        "/generation/manifest/providerComposition/layers",
    ]
    .iter()
    .find_map(|pointer| status.pointer(pointer).and_then(Value::as_array));
    layers
        .into_iter()
        .flatten()
        .filter_map(|layer| {
            let id = layer.get("id").and_then(Value::as_str)?;
            let version = layer.get("version").and_then(Value::as_str)?;
            Some((id.to_owned(), version.to_owned()))
        })
        .collect()
}

struct Observed {
    commit: Option<String>,
    tree: Option<String>,
    clean: bool,
    generation: Option<String>,
    graph_complete: bool,
    versions: BTreeMap<String, String>,
    status: Value,
}

fn observe(root: &Path) -> Observed {
    let status = crate::cli::blueprint_query_value(&["status".to_owned()], Some(root))
        .unwrap_or(Value::Null);
    Observed {
        commit: git(root, &["rev-parse", "HEAD"]),
        tree: git(root, &["rev-parse", "HEAD^{tree}"]),
        clean: git(root, &["status", "--porcelain", "--untracked-files=no"])
            .is_some_and(|text| text.is_empty()),
        generation: status
            .get("generationId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        graph_complete: status.get("complete").and_then(Value::as_bool) == Some(true),
        versions: extractor_versions(&status),
        status,
    }
}

fn basis_of(observed: &Observed) -> Basis {
    let digest = |pointer: &str| {
        observed
            .status
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Basis {
        generation_id: observed.generation.clone().unwrap_or_default(),
        inventory_digest: digest("/inventoryDigest"),
        dependency_config_digest: digest("/dependencyConfigDigest"),
        analysis_scope_digest: digest("/analysisScopeDigest"),
        provider_versions: observed.versions.clone(),
        pending_events: observed
            .status
            .get("pendingEvents")
            .and_then(Value::as_u64)
            .unwrap_or(u64::MAX),
        unresolved_references: observed
            .status
            .get("unresolvedReferences")
            .and_then(Value::as_u64)
            .unwrap_or(u64::MAX),
    }
}

fn seal_of(body: &Map<String, Value>) -> String {
    content_digest(
        serde_json::to_string(&Value::Object(body.clone()))
            .unwrap_or_default()
            .as_bytes(),
    )
}

fn admission(
    certificate_path: Option<&str>,
    operation: &str,
    subject: &str,
    observed: &Observed,
) -> Result<Value, String> {
    let Some(path) = certificate_path else {
        return Ok(json!({
            "completeness": "lower_bound",
            "certificate": null,
            "admitted": false,
            "refusal": {"admitted": false, "code": "no_certificate", "voided": []},
        }));
    };
    let bytes = std::fs::read(path).map_err(|error| format!("read certificate {path}: {error}"))?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse certificate {path}: {error}"))?;
    let certificate = Certificate::from_value(&value);
    match admit_exact(
        certificate.as_ref(),
        operation,
        subject,
        &basis_of(observed),
        TRUSTED_ISSUERS,
    ) {
        Ok(()) => Ok(json!({
            "completeness": "exact",
            "certificate": value,
            "admitted": true,
            "refusal": null,
        })),
        Err(refusal) => Ok(json!({
            "completeness": "lower_bound",
            "certificate": value,
            "admitted": false,
            "refusal": refusal_value(&refusal),
        })),
    }
}

pub fn issue_receipt(root: &Path, words: &[String]) -> Result<Value, String> {
    let operation = flag(words, "--operation").unwrap_or_default();
    let subject = flag(words, "--subject").unwrap_or_default();
    let observed = observe(root);
    let (Some(commit), Some(tree)) = (observed.commit.clone(), observed.tree.clone()) else {
        return Err(
            "blueprint evidence issue: the repository has no readable commit and tree".into(),
        );
    };
    let Some(generation) = observed.generation.clone() else {
        return Err("blueprint evidence issue: the graph reports no generation".into());
    };
    let admission = admission(
        flag(words, "--certificate").as_deref(),
        &operation,
        &subject,
        &observed,
    )?;
    let mut body = Map::new();
    body.insert("schema".into(), json!(receipt_schema()));
    body.insert("repository".into(), json!(root.to_string_lossy()));
    body.insert("commit".into(), json!(commit));
    body.insert("tree".into(), json!(tree));
    body.insert("workingTreeClean".into(), json!(observed.clean));
    body.insert("generationId".into(), json!(generation));
    body.insert("extractorVersions".into(), json!(observed.versions));
    body.insert("operation".into(), json!(operation));
    body.insert("subject".into(), json!(subject));
    body.insert(
        "coverage".into(),
        json!({
            "completeness": admission["completeness"],
            "graphComplete": observed.graph_complete,
        }),
    );
    body.insert("admission".into(), admission);
    let seal = seal_of(&body);
    body.insert("seal".into(), json!(seal));
    Ok(Value::Object(body))
}

pub fn verify_receipt(root: &Path, words: &[String]) -> Result<Value, String> {
    let path = flag(words, "--receipt").ok_or("blueprint evidence verify requires --receipt")?;
    let needs = flag(words, "--needs").unwrap_or_else(|| "lower_bound".into());
    if needs != "exact" && needs != "lower_bound" {
        return Err("--needs requires exact or lower_bound".into());
    }
    let bytes = std::fs::read(&path).map_err(|error| format!("read receipt {path}: {error}"))?;
    let receipt: Value =
        serde_json::from_slice(&bytes).map_err(|error| format!("parse receipt {path}: {error}"))?;
    let Value::Object(mut body) = receipt else {
        return Err("receipt_malformed: the receipt is not an object".into());
    };
    if body.get("schema").and_then(Value::as_str) != Some(receipt_schema().as_str()) {
        return Err("receipt_malformed: unknown schema".into());
    }
    let stored = body
        .remove("seal")
        .and_then(|seal| seal.as_str().map(str::to_owned))
        .unwrap_or_default();
    if stored != seal_of(&body) {
        return Err("receipt_seal_broken: a bound field was altered".into());
    }
    let observed = observe(root);
    let text = |name: &str| body.get(name).and_then(Value::as_str).map(str::to_owned);
    let mut voided: Vec<&str> = Vec::new();
    if text("commit") != observed.commit {
        voided.push("commit");
    }
    if text("tree") != observed.tree {
        voided.push("tree");
    }
    if text("generationId") != observed.generation {
        voided.push("generation");
    }
    let stored_versions: BTreeMap<String, String> = body
        .get("extractorVersions")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    if stored_versions != observed.versions {
        voided.push("extractor_versions");
    }
    if !voided.is_empty() {
        return Err(format!("receipt_voided: {}", voided.join(", ")));
    }
    let completeness = body
        .get("coverage")
        .and_then(|coverage| coverage.get("completeness"))
        .and_then(Value::as_str)
        .unwrap_or("lower_bound")
        .to_owned();
    if needs == "exact" {
        let operation = text("operation").unwrap_or_default();
        let subject = text("subject").unwrap_or_default();
        let certificate = body
            .get("admission")
            .and_then(|admission| admission.get("certificate"))
            .and_then(Certificate::from_value);
        if completeness != "exact" {
            return Err(format!(
                "receipt_insufficient_coverage: a {completeness} receipt cannot satisfy a gate that needs exact"
            ));
        }
        if let Err(refusal) = admit_exact(
            certificate.as_ref(),
            &operation,
            &subject,
            &basis_of(&observed),
            TRUSTED_ISSUERS,
        ) {
            return Err(format!(
                "receipt_insufficient_coverage: exact is refused: {}",
                refusal.code()
            ));
        }
    }
    Ok(json!({
        "operation": "evidence_verify",
        "admitted": true,
        "needs": needs,
        "completeness": completeness,
        "commit": observed.commit,
        "tree": observed.tree,
        "generationId": observed.generation,
    }))
}

pub fn evidence(root: &Path, words: &[String]) -> Result<Value, String> {
    match words.first().map(String::as_str) {
        Some("issue") => issue_receipt(root, &words[1..]),
        Some("verify") => verify_receipt(root, &words[1..]),
        _ => Err("blueprint evidence requires issue or verify".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_flag_reads_both_spellings() {
        assert_eq!(flag(&words("--path a"), "--path").as_deref(), Some("a"));
        assert_eq!(flag(&words("--path=b"), "--path").as_deref(), Some("b"));
        assert_eq!(flag(&words("--paths=b"), "--path"), None);
        assert!(number_flag(&words("--limit x"), "--limit").is_err());
    }

    #[test]
    fn git_data_is_never_readable() {
        let exclude = RepositoryExclude::load(Path::new("."));
        assert!(refused(".git/config", &exclude).is_some());
        assert!(refused("a\\.git\\HEAD", &exclude).is_some());
    }
}
