use super::*;

pub(super) fn observed_diff(
    workspace_root: &str,
    path: &str,
    classification: ChangeClassification,
) -> ObservedDiff {
    let output = match classification {
        ChangeClassification::Untracked => {
            // Containment was validated before this call. Keep Git operands
            // relative so Windows extended canonical paths never reach Git.
            let null_path = if cfg!(windows) { "NUL" } else { "/dev/null" };
            managed_git_bounded_diff(
                workspace_root,
                &["diff", "--no-index", "--no-ext-diff", "--", null_path, path],
                MAX_DIFF_BYTES,
            )
        }
        _ => managed_git_bounded_diff(
            workspace_root,
            &["diff", "--no-ext-diff", "--", path],
            MAX_DIFF_BYTES,
        ),
    };
    match output {
        Some(out) => ObservedDiff {
            diff: out.stdout,
            truncated: out.truncated,
            additions: out.additions,
            deletions: out.deletions,
        },
        None => ObservedDiff {
            diff: String::new(),
            truncated: false,
            additions: 0,
            deletions: 0,
        },
    }
}

pub(super) fn diff_counts(diff: &str) -> (i64, i64) {
    let mut additions = 0;
    let mut deletions = 0;
    for line in diff.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            additions += 1;
        } else if line.starts_with('-') {
            deletions += 1;
        }
    }
    (additions, deletions)
}

pub(super) fn validate_storage_id(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 200
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("run id contains unsafe filename characters".to_string());
    }
    Ok(())
}

pub(super) fn canonical_workspace_root(raw: &str) -> Result<PathBuf, String> {
    let raw_path = Path::new(raw);
    if !raw_path.is_absolute() {
        return Err("workspace root must be absolute".to_string());
    }
    let canonical = raw_path
        .canonicalize()
        .map_err(|error| format!("workspace root is unavailable: {error}"))?;
    if !canonical.is_dir() {
        return Err("workspace root is not a directory".to_string());
    }
    Ok(canonical)
}

pub(super) fn resolve_relative_within(root: &Path, raw: &str) -> Result<PathBuf, String> {
    let relative = Path::new(raw);
    if raw.is_empty()
        || relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(format!("unsafe workspace-relative path: {raw}"));
    }
    let candidate = root.join(relative);
    let mut ancestor = candidate.as_path();
    while !ancestor.exists() {
        ancestor = ancestor
            .parent()
            .ok_or_else(|| format!("path has no existing workspace ancestor: {raw}"))?;
    }
    let canonical_ancestor = ancestor
        .canonicalize()
        .map_err(|error| format!("could not validate workspace path '{raw}': {error}"))?;
    if !canonical_ancestor.starts_with(root) {
        return Err(format!("workspace path escapes through a symlink: {raw}"));
    }
    Ok(candidate)
}

pub(super) fn validate_capture_entry(root: &Path, entry: &ChangeEntry) -> Result<(), String> {
    let entry_root = canonical_workspace_root(&entry.workspace_root)?;
    if entry_root != root {
        return Err("entry workspace does not match capture workspace".to_string());
    }
    resolve_relative_within(root, &entry.path)?;
    if let Some(original) = entry.original_path.as_deref() {
        resolve_relative_within(root, original)?;
    }
    if entry.mutation_id.is_empty() || entry.mutation_id.len() > 500 {
        return Err("mutation id is empty or too long".to_string());
    }
    Ok(())
}

pub(super) fn undo_conflict(entry: &ChangeEntry, reason: String) -> UndoResponse {
    UndoResponse {
        mutation_id: entry.mutation_id.clone(),
        path: entry.path.clone(),
        applied: false,
        new_fingerprint: String::new(),
        conflict_reason: Some(reason),
    }
}

pub(super) fn persist(root: &Path, run_id: &str, record: &RunChangeRecord) -> std::io::Result<()> {
    validate_storage_id(run_id).map_err(std::io::Error::other)?;
    let bytes = bincode_serialize(record).map_err(std::io::Error::other)?;
    let path = root.join(format!("{run_id}.bin"));
    rightkit_fs::write_private_file(&path, &bytes).map_err(std::io::Error::other)?;
    Ok(())
}

pub(super) fn bincode_serialize(record: &RunChangeRecord) -> Result<Vec<u8>, serde_json::Error> {
    // Stable framing is not a wire-format contract here — the file is
    // private to the daemon and is the source of truth for the live
    // process. Using JSON keeps the file inspectable during debugging.
    serde_json::to_vec(record)
}

pub(super) fn bincode_deserialize<T: for<'de> Deserialize<'de>>(
    bytes: &[u8],
) -> Result<T, serde_json::Error> {
    serde_json::from_slice(bytes)
}

pub(super) fn fingerprint_path(path: &Path) -> Option<String> {
    // Streamed, so a large file is hashed whole: a size-only token let an
    // in-place edit that kept the length pass the undo check.
    rightkit_fs::digest::sha256_file(path).ok()
}

pub(super) fn short_hex(value: &str) -> String {
    value.chars().take(8).collect()
}

pub(super) fn ensure_classification(workspace_root: &str, incoming: &ChangeEntry) -> ChangeEntry {
    let mut entry = incoming.clone();
    let path = Path::new(workspace_root).join(&entry.path);
    if entry.classification == ChangeClassification::Renamed && entry.original_path.is_none() {
        entry.classification = ChangeClassification::Tracked;
    }
    if path.exists() {
        if entry.fingerprint.is_empty() {
            entry.fingerprint = fingerprint_path(&path).unwrap_or_default();
        }
        if let Ok(metadata) = std::fs::metadata(&path) {
            entry.size_bytes = metadata.len();
        }
        let bytes = std::fs::read(&path).ok();
        if entry.classification != ChangeClassification::Partial {
            if let Some(ref b) = bytes {
                if looks_like_secret(&path, b) {
                    entry.classification = ChangeClassification::Secret;
                    entry.undo = None;
                } else if looks_binary(b) {
                    entry.classification = ChangeClassification::Binary;
                    entry.diff = String::new();
                    entry.truncated = false;
                } else if metadata_large(&path) {
                    entry.classification = ChangeClassification::TooLarge;
                } else if looks_generated(Path::new(workspace_root), &path) {
                    entry.classification = ChangeClassification::Generated;
                }
            }
        }
    } else if entry.classification == ChangeClassification::Tracked {
        entry.classification = ChangeClassification::Deleted;
        entry.anchor_status = AnchorStatus::Vanished;
    }
    if entry.diff.len() > MAX_DIFF_BYTES {
        if entry.additions == 0 && entry.deletions == 0 {
            let (additions, deletions) = diff_counts(&entry.diff);
            entry.additions = additions;
            entry.deletions = deletions;
        }
        truncate_diff_to_cap(&mut entry.diff, MAX_DIFF_BYTES);
        entry.truncated = true;
    }
    entry
}

pub(super) fn looks_binary(bytes: &[u8]) -> bool {
    let sniff = &bytes[..bytes.len().min(4096)];
    sniff.contains(&0)
}

pub(super) fn looks_like_secret(path: &Path, bytes: &[u8]) -> bool {
    let leaf = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    const SECRET_LEAVES: &[&str] = &[
        ".env",
        ".env.local",
        ".envrc",
        "id_rsa",
        "id_ed25519",
        "secrets.json",
        "secrets.yaml",
        "secrets.yml",
        "secrets.toml",
        ".netrc",
    ];
    if SECRET_LEAVES.iter().any(|s| leaf == *s) || leaf.starts_with(".env") {
        return true;
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "pem" | "key" | "p12" | "pfx" | "crt") {
        return true;
    }
    let sniff = &bytes[..bytes.len().min(512)];
    sniff
        .windows(20)
        .any(|w| w.starts_with(b"-----BEGIN ") || w.starts_with(b"AKIA") || w.starts_with(b"ghp_"))
}

pub(super) fn metadata_large(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.len() > MAX_UNDO_BYTES)
        .unwrap_or(false)
}

/// Whether a file lies in a folder of generated files, or is one by its name. Only its place in the
/// workspace counts: a workspace may itself lie below a folder called `target`.
pub(super) fn looks_generated(workspace_root: &Path, path: &Path) -> bool {
    let inside = path.strip_prefix(workspace_root).unwrap_or(path);
    let name = inside.to_string_lossy();
    inside.parent().is_some_and(|folder| {
        folder.components().any(|part| {
            ["node_modules", "target", ".git"]
                .iter()
                .any(|known| part.as_os_str() == *known)
        })
    }) || name.ends_with(".min.js")
        || name.ends_with(".lock")
}

pub(super) fn git_baseline(workspace_root: &str) -> GitBaselineSummary {
    let root = Path::new(workspace_root);
    if !root.join(".git").exists() && !root.join("../.git").exists() {
        return GitBaselineSummary::default();
    }
    // One launch for both values: `--abbrev-ref` applies to the arguments
    // that follow it, so the output is the full sha then the branch name.
    let (head_sha, branch) = match run_git_cached(
        workspace_root,
        &["rev-parse", "HEAD", "--abbrev-ref", "HEAD"],
        git_head_stamp(root),
    ) {
        Some(out) => {
            let mut lines = out.lines();
            (
                lines.next().map(|l| l.trim().to_string()),
                lines.next().map(|l| l.trim().to_string()),
            )
        }
        None => (None, None),
    };
    let untracked_count = untracked_count(workspace_root).unwrap_or(0);
    let index_fingerprint = run_git_cached(workspace_root, &["write-tree"], git_index_stamp(root));
    GitBaselineSummary {
        present: head_sha.is_some(),
        head_sha: head_sha.filter(|s| !s.is_empty()),
        branch: branch.filter(|s| !s.is_empty()),
        index_fingerprint: index_fingerprint.filter(|s| !s.is_empty()),
        untracked_count,
    }
}

/// The files and folders `git status` calls untracked. Listing them starts no program of the
/// repository's configuration, so it needs none of the containment of [`run_git`], whose launch cost
/// more than the rest of a short task.
pub(crate) fn untracked_count(workspace_root: &str) -> Option<usize> {
    let mut git = std::process::Command::new("git");
    git.args(["-c", "core.fsmonitor=false", "--no-optional-locks"])
        .args(["ls-files", "-z", "--others", "--exclude-standard"])
        .args(["--directory", "--no-empty-directory"])
        .current_dir(workspace_root)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let (done, listing) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("untracked-count".into())
        .spawn(move || done.send(git.output()))
        .ok()?;
    let output = listing
        .recv_timeout(std::time::Duration::from_secs(5))
        .ok()?
        .ok()?;
    output
        .status
        .success()
        .then(|| output.stdout.iter().filter(|byte| **byte == 0).count())
}

/// What `git rev-parse HEAD` depends on: the text of `HEAD`, of the ref it names and the stamp of
/// `packed-refs`. `None` (a linked worktree, or anything unreadable) means "ask git".
fn git_head_stamp(root: &Path) -> Option<String> {
    let git = root.join(".git");
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let named = head
        .strip_prefix("ref: ")
        .map(|name| std::fs::read_to_string(git.join(name.trim())).unwrap_or_default());
    Some(format!(
        "{head}|{named:?}|{:?}",
        file_stamp(&git.join("packed-refs"))
    ))
}

/// What `git write-tree` depends on: the index file.
fn git_index_stamp(root: &Path) -> Option<String> {
    file_stamp(&root.join(".git").join("index"))
}

fn file_stamp(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let changed = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(format!("{}:{}", meta.len(), changed.as_nanos()))
}

/// [`run_git`], answered from the last run while `stamp` is unchanged. An edit of a working file
/// changes neither stamp, so an edit no longer starts these two processes.
fn run_git_cached(workspace_root: &str, args: &[&str], stamp: Option<String>) -> Option<String> {
    type Answers = HashMap<(String, String), (String, Option<String>)>;
    static ANSWERS: std::sync::OnceLock<std::sync::Mutex<Answers>> = std::sync::OnceLock::new();
    let Some(stamp) = stamp else {
        return run_git(workspace_root, args);
    };
    let answers = ANSWERS.get_or_init(Default::default);
    let key = (workspace_root.to_string(), args.join(" "));
    if let Some((seen, answer)) = answers
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
    {
        if *seen == stamp {
            return answer.clone();
        }
    }
    let answer = run_git(workspace_root, args);
    let mut held = answers
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if held.len() >= 64 {
        held.clear();
    }
    held.insert(key, (stamp, answer.clone()));
    answer
}

pub(super) fn run_git(workspace_root: &str, args: &[&str]) -> Option<String> {
    let output = managed_git_output(workspace_root, args)?;
    if !output.success {
        return None;
    }
    Some(output.stdout.trim().to_string())
}

pub(super) fn managed_git_output(
    workspace_root: &str,
    args: &[&str],
) -> Option<crate::api_environments::ManagedProcessOutput> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread {
            return tokio::task::block_in_place(|| {
                handle.block_on(crate::api_environments::run_managed_process_with_timeout(
                    "git",
                    args,
                    workspace_root,
                    std::time::Duration::from_secs(5),
                ))
            })
            .ok();
        }
        // Synchronous mutation capture also runs under current-thread hosts.
        // Drive process IO on a separate runtime instead of nesting block_on
        // or calling block_in_place, which panics on that host. Joining keeps
        // the managed child fully waited before capture returns.
        return std::thread::scope(|scope| {
            scope
                .spawn(|| managed_git_output(workspace_root, args))
                .join()
                .ok()
                .flatten()
        });
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?
        .block_on(crate::api_environments::run_managed_process_with_timeout(
            "git",
            args,
            workspace_root,
            std::time::Duration::from_secs(5),
        ))
        .ok()
}

pub(super) fn managed_git_bounded_diff(
    workspace_root: &str,
    args: &[&str],
    max_stdout_bytes: usize,
) -> Option<crate::api_environments::BoundedManagedDiffOutput> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread {
            return tokio::task::block_in_place(|| {
                handle.block_on(crate::api_environments::run_managed_process_bounded_diff(
                    "git",
                    args,
                    workspace_root,
                    std::time::Duration::from_secs(5),
                    max_stdout_bytes,
                ))
            })
            .ok();
        }
        return std::thread::scope(|scope| {
            scope
                .spawn(|| managed_git_bounded_diff(workspace_root, args, max_stdout_bytes))
                .join()
                .ok()
                .flatten()
        });
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?
        .block_on(crate::api_environments::run_managed_process_bounded_diff(
            "git",
            args,
            workspace_root,
            std::time::Duration::from_secs(5),
            max_stdout_bytes,
        ))
        .ok()
}

/// EFF-003/EFF-007/EFF-008: undo/revert is an ordinary workspace mutation.
///
/// This previously performed raw `std::fs::remove_file`/`rename`/`write`,
/// which bypassed three separate authorities at once: FileService's ordinary
/// mutation lock/revision/receipt authority (EFF-003), the exclusive workspace
/// restore lease (EFF-007), and any expected-revision declaration (EFF-008).
/// It could therefore interleave with a concurrent FileService mutation or a
/// checkpoint restore, and could silently clobber newer user bytes.
///
/// Every reversal now runs through a typed `MutationIntent` under the
/// exclusive restore lease, and declares the revision it expects.
/// What bringing a held change into the project left behind.
pub(super) struct AppliedHeldChange {
    pub(super) undo: Option<UndoBody>,
    pub(super) fingerprint: String,
}

/// Whether the project's copy of `path` is as the last commit has it. A sub-agent's worktree
/// starts from that commit, so a clean path is one the sub-agent's version can replace
/// without losing anything.
pub(super) fn project_path_is_clean(project_root: &Path, path: &str) -> bool {
    managed_git_output(
        &project_root.to_string_lossy(),
        &["status", "--porcelain", "--", path],
    )
    .is_some_and(|out| out.stdout.trim().is_empty())
}

/// Bring one file from a sub-agent's worktree into the project, through the file service.
pub(super) fn apply_held_change(
    files: &rightkit_agent_coding_tools::FileService,
    project_root: &Path,
    source_root: &Path,
    entry: &ChangeEntry,
) -> Result<AppliedHeldChange, String> {
    use rightkit_agent_coding_tools::file_service::{ExpectedPreimage, MutationIntent};

    let destination = resolve_relative_within(project_root, &entry.path)?;
    let source = resolve_relative_within(source_root, &entry.path)?;
    if !project_path_is_clean(project_root, &entry.path) {
        return Err(format!(
            "'{}' has changed in your project since the sub-agent started. Nothing was applied; open the diff and bring it in by hand.",
            entry.path
        ));
    }
    let before = std::fs::read(&destination).ok();
    let preimage = files
        .observe_preimage(&destination)
        .map_err(|error| error.to_string())?;
    match std::fs::read(&source) {
        Ok(bytes) => {
            let intent = match preimage {
                ExpectedPreimage::Revision(expected) => {
                    MutationIntent::restore(&destination, expected)
                }
                ExpectedPreimage::Missing => MutationIntent::create(&destination),
            };
            files
                .apply_byte_intent(intent, &bytes)
                .map_err(|error| error.to_string())?;
        }
        // The sub-agent deleted the file.
        Err(_) => {
            if let ExpectedPreimage::Revision(expected) = preimage {
                files
                    .delete_with_intent(MutationIntent::delete(&destination, expected), false)
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    let fingerprint = fingerprint_path(&destination).unwrap_or_default();
    let undo = match before {
        None => Some(UndoBody {
            fingerprint: fingerprint.clone(),
            body: undo_marker("DELETE"),
            note: "remove the file this proposal added".to_string(),
        }),
        Some(bytes) if bytes.len() <= MAX_UNDO_BYTES as usize => String::from_utf8(bytes)
            .ok()
            .filter(|text| !looks_like_secret(&destination, text.as_bytes()))
            .map(|body| UndoBody {
                fingerprint: fingerprint.clone(),
                body,
                note: "restore the project's copy from before the proposal was kept".to_string(),
            }),
        Some(_) => None,
    };
    Ok(AppliedHeldChange { undo, fingerprint })
}

pub(super) fn apply_undo_with_service(
    files: &rightkit_agent_coding_tools::FileService,
    workspace_root: &Path,
    entry: &ChangeEntry,
    undo: &UndoBody,
) -> Result<(), String> {
    use rightkit_agent_coding_tools::file_service::{ExpectedPreimage, MutationIntent};

    let path = resolve_relative_within(workspace_root, &entry.path)?;

    // EFF-008: the server's own record of what the agent left behind is the
    // authority for "has anything landed since?". The caller-supplied
    // `observed_fingerprint` checked earlier reflects only what the CLIENT
    // last saw, so it cannot by itself protect newer bytes.
    // Taken before the hash: an edit after it makes the mutation below refuse.
    let observed = files.observe_preimage(&path);
    let live_fingerprint = fingerprint_path(&path);
    if let Some(actual) = live_fingerprint.as_deref() {
        if !entry.fingerprint.is_empty() && actual != entry.fingerprint {
            return Err(format!(
                "refusing undo: '{}' changed after the agent wrote it \
                 (recorded {}, live {}); newer changes must not be overwritten",
                entry.path,
                short_hex(&entry.fingerprint),
                short_hex(actual),
            ));
        }
    } else if !entry.fingerprint.is_empty() && undo.body != undo_marker("DELETE") {
        return Err(format!(
            "refusing undo: '{}' no longer exists after the agent wrote it; \
             newer changes must not be overwritten",
            entry.path,
        ));
    }

    // EFF-007 note: undo is an ORDINARY single-path mutation, not a bulk
    // restore, so it must NOT take the exclusive restore lease. Every typed
    // intent below already acquires the shared workspace lease plus the
    // per-path lock, which is precisely what prevents it from interleaving
    // with a checkpoint restore holding the exclusive lease. Nesting an
    // ordinary mutation inside `with_exclusive_workspace_restore` would
    // self-deadlock: that helper holds the workspace gate for WRITE while
    // every FileService mutation takes it for READ, and the lock is not
    // reentrant.
    let result = (|| -> Result<(), String> {
        if undo.body == undo_marker("DELETE") {
            // Reverse of a create: remove the file the agent added.
            return match observed {
                // Already absent: the reversal is a no-op, not a failure.
                Ok(ExpectedPreimage::Missing) => Ok(()),
                Ok(ExpectedPreimage::Revision(expected)) => files
                    .delete_with_intent(MutationIntent::delete(&path, expected), false)
                    .map(|_| ())
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
        }

        if undo.body == undo_marker("RENAME") {
            let original = entry
                .original_path
                .as_deref()
                .ok_or_else(|| "rename undo is missing the original path".to_string())?;
            let destination = resolve_relative_within(workspace_root, original)?;
            let expected_source = match observed {
                Ok(ExpectedPreimage::Revision(revision)) => revision,
                Ok(ExpectedPreimage::Missing) => {
                    return Err(format!(
                        "refusing rename undo: '{}' no longer exists",
                        path.display()
                    ))
                }
                Err(error) => return Err(error.to_string()),
            };
            // The destination must still be free; declaring `Missing`
            // makes FileService reject a racing create rather than
            // overwrite it.
            let expected_destination = match files.observe_preimage(&destination) {
                Ok(ExpectedPreimage::Missing) => ExpectedPreimage::Missing,
                Ok(ExpectedPreimage::Revision(_)) => {
                    return Err(format!(
                        "refusing rename undo because '{}' already exists",
                        destination.display()
                    ))
                }
                Err(error) => return Err(error.to_string()),
            };
            return files
                .move_with_intent(MutationIntent::move_path(
                    &path,
                    &destination,
                    expected_source,
                    expected_destination,
                ))
                .map(|_| ())
                .map_err(|error| error.to_string());
        }

        // Reverse of a modify or a delete: restore the captured pre-image.
        let intent = match observed {
            Ok(ExpectedPreimage::Revision(expected)) => MutationIntent::restore(&path, expected),
            // The agent deleted it; recreating is a create, and Create
            // refuses to overwrite anything that appeared meanwhile.
            Ok(ExpectedPreimage::Missing) => MutationIntent::create(&path),
            Err(error) => return Err(error.to_string()),
        };
        files
            .apply_byte_intent(intent, undo.body.as_bytes())
            .map(|_| ())
            .map_err(|error| error.to_string())
    })();
    result
}

pub(super) fn refresh_anchor(
    workspace_root: &str,
    path: &str,
    captured_offset: u32,
    expected_fingerprint: Option<&str>,
) -> AnchorStatus {
    let live = Path::new(workspace_root).join(path);
    if !live.exists() {
        return AnchorStatus::Vanished;
    }
    if expected_fingerprint
        .is_some_and(|expected| fingerprint_path(&live).as_deref() != Some(expected))
    {
        return AnchorStatus::Stale;
    }
    let bytes = match std::fs::read(&live) {
        Ok(b) => b,
        Err(_) => return AnchorStatus::Stale,
    };
    let text = match std::str::from_utf8(&bytes) {
        Ok(s) => s,
        Err(_) => return AnchorStatus::Stale,
    };
    let lines: Vec<&str> = text.lines().collect();
    let idx = captured_offset as usize;
    if idx >= lines.len() {
        return AnchorStatus::Stale;
    }
    AnchorStatus::Live
}

/// Rows for the review pane. The same rows serve the split and the one-column
/// view (the pane lays them out); `_split` is kept for the request shape.
///
/// Only the `diff --git` line of a file's header is shown: `index`, `---`,
/// `+++` and mode lines carry no content. Lines inside a hunk lose their
/// one-character marker; any other line (such as "\ No newline at end of
/// file") keeps its full text and has no line numbers.
pub(super) fn split_diff_rows(diff: &str, _split: bool) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    let mut old_n: u32 = 0;
    let mut new_n: u32 = 0;
    let mut in_hunk = false;
    for line in diff.lines() {
        if line.starts_with("diff --git") {
            rows.push(DiffRow {
                kind: "file".into(),
                text: line.to_string(),
                old_line: None,
                new_line: None,
            });
            old_n = 0;
            new_n = 0;
            in_hunk = false;
            continue;
        }
        if let Some(caps) = regex_hunk_captures(line) {
            old_n = caps.0;
            new_n = caps.1;
            in_hunk = true;
            rows.push(DiffRow {
                kind: "hunk".into(),
                text: line.to_string(),
                old_line: Some(old_n),
                new_line: Some(new_n),
            });
            continue;
        }
        if !in_hunk {
            if line.starts_with("Binary files ") {
                rows.push(DiffRow {
                    kind: "file".into(),
                    text: line.to_string(),
                    old_line: None,
                    new_line: None,
                });
            }
            continue;
        }
        let mut chars = line.chars();
        let marker = chars.next();
        let rest = chars.as_str().to_string();
        match marker {
            Some('+') => {
                rows.push(DiffRow {
                    kind: "add".into(),
                    text: rest,
                    old_line: None,
                    new_line: Some(new_n),
                });
                new_n += 1;
            }
            Some('-') => {
                rows.push(DiffRow {
                    kind: "del".into(),
                    text: rest,
                    old_line: Some(old_n),
                    new_line: None,
                });
                old_n += 1;
            }
            Some(' ') => {
                rows.push(DiffRow {
                    kind: "ctx".into(),
                    text: rest,
                    old_line: Some(old_n),
                    new_line: Some(new_n),
                });
                old_n += 1;
                new_n += 1;
            }
            None => {
                // An empty line inside a hunk is an empty context line.
                rows.push(DiffRow {
                    kind: "ctx".into(),
                    text: String::new(),
                    old_line: Some(old_n),
                    new_line: Some(new_n),
                });
                old_n += 1;
                new_n += 1;
            }
            Some(_) => {
                rows.push(DiffRow {
                    kind: "ctx".into(),
                    text: line.to_string(),
                    old_line: None,
                    new_line: None,
                });
            }
        }
    }
    rows
}

#[cfg(test)]
mod repeat_edit_tests {
    use super::*;

    fn entry(id: &str, path: &str, diff: &str, before: &str, after_print: &str) -> ChangeEntry {
        ChangeEntry {
            mutation_id: id.to_string(),
            workspace_root: "/ws".to_string(),
            path: path.to_string(),
            original_path: None,
            classification: ChangeClassification::Tracked,
            outcome: ChangeOutcome::Complete,
            stage: ChangeStage::Unstaged,
            additions: diff.matches("\n+").count() as i64,
            deletions: 0,
            diff: diff.to_string(),
            truncated: false,
            anchor_status: AnchorStatus::Live,
            anchor_offset: 0,
            captured_at: id.to_string(),
            fingerprint: after_print.to_string(),
            size_bytes: 1,
            modified_at: None,
            undo: Some(UndoBody {
                fingerprint: after_print.to_string(),
                body: before.to_string(),
                note: String::new(),
            }),
            last_error: None,
            proposal: None,
        }
    }

    #[test]
    fn a_second_edit_of_a_file_updates_its_entry_and_keeps_the_first_undo() {
        let first = entry("r:1:0", "a.py", "@@\n+one", "original", "print-1");
        let second = entry(
            "r:2:0",
            "a.py",
            "@@\n+one\n+two",
            "after first edit",
            "print-2",
        );
        assert!(is_repeat_edit(&first, &second));
        let merged = merge_repeat_edit(&first, second);
        assert_eq!(merged.mutation_id, "r:1:0");
        assert_eq!(merged.diff, "@@\n+one\n+two");
        assert_eq!(merged.additions, 2);
        assert_eq!(merged.fingerprint, "print-2");
        let undo = merged.undo.expect("undo kept");
        assert_eq!(undo.body, "original");
        assert_eq!(undo.fingerprint, "print-2");
    }

    #[test]
    fn another_file_or_a_rename_is_not_a_repeat_edit() {
        let first = entry("r:1:0", "a.py", "", "", "");
        assert!(!is_repeat_edit(&first, &entry("r:2:0", "b.py", "", "", "")));
        assert!(!is_repeat_edit(&first, &entry("r:1:0", "a.py", "", "", "")));
        let mut renamed = entry("r:3:0", "a.py", "", "", "");
        renamed.classification = ChangeClassification::Renamed;
        assert!(!is_repeat_edit(&first, &renamed));
    }

    #[test]
    fn a_file_created_in_the_run_stays_created_and_a_reverted_one_is_live_again() {
        let mut created = entry("r:1:0", "new.py", "", "", "p1");
        created.classification = ChangeClassification::Untracked;
        created.stage = ChangeStage::Reverted;
        let merged = merge_repeat_edit(&created, entry("r:2:0", "new.py", "", "", "p2"));
        assert_eq!(merged.classification, ChangeClassification::Untracked);
        assert_eq!(merged.stage, ChangeStage::Unstaged);
    }

    #[test]
    fn a_sub_agents_change_is_offered_to_the_chat_that_started_it() {
        register_subagent_parent("child-a", "root-chat", "tests", "/ws");
        register_subagent_parent("grandchild", "child-a", "docs", "/elsewhere");
        let same_folder =
            proposal_for("child-a", "/ws").expect("a sub-agent's change is a proposal");
        assert_eq!(same_folder.for_session, "root-chat");
        assert_eq!(same_folder.by_role.as_deref(), Some("tests"));
        assert_eq!(same_folder.state, ProposalState::Proposed);
        assert!(
            same_folder.applied,
            "same folder: the change is already in the project"
        );
        assert!(same_folder.source_root.is_none());
        let held = proposal_for("child-a", "/ws-worktree").expect("proposal");
        assert!(!held.applied, "own worktree: held apart");
        assert_eq!(held.source_root.as_deref(), Some("/ws-worktree"));
        // A sub-agent of a sub-agent still reports to the top-level chat.
        let nested = proposal_for("grandchild", "/ws").expect("proposal");
        assert_eq!(nested.for_session, "root-chat");
        assert!(nested.applied);
        assert!(
            proposal_for("root-chat", "/ws").is_none(),
            "the chat's own change is not a proposal"
        );
    }

    #[test]
    fn a_chats_review_list_includes_its_sub_agents_proposals() {
        let mut own = entry("root-chat--1:call_1:0", "a.py", "", "", "p1");
        own.captured_at = "2026-11-12T10:00:00Z".into();
        let mut proposed = entry("child-a--9:call_1:0", "b.py", "", "", "p2");
        proposed.captured_at = "2026-11-12T10:01:00Z".into();
        proposed.proposal = Some(new_proposal("root-chat", "child-a", "tests", "/ws", "/ws"));
        let mut other = entry("child-z--3:call_1:0", "c.py", "", "", "p3");
        other.proposal = Some(new_proposal(
            "another-chat",
            "child-z",
            "tests",
            "/ws",
            "/ws",
        ));
        let mut records: BTreeMap<String, RunChangeRecord> = BTreeMap::new();
        for (key, e) in [
            ("root-chat--1", own),
            ("child-a--9", proposed),
            ("child-z--3", other),
        ] {
            records
                .entry(key.to_string())
                .or_default()
                .entries
                .insert(e.mutation_id.clone(), e);
        }
        let offered = proposals_for_session(&records, "root-chat");
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].0, "child-a--9");
        assert_eq!(offered[0].1.path, "b.py");
        // Found by the parent's session id or by its run id, and reported with its own record.
        for name in ["root-chat", "root-chat--1"] {
            let (key, found) = find_entry(&records, name, "child-a--9:call_1:0").expect("found");
            assert_eq!(key, "child-a--9");
            assert_eq!(found.path, "b.py");
        }
        assert!(find_entry(&records, "root-chat", "child-z--3:call_1:0").is_none());
        assert_eq!(session_of("root-chat--1", &records), "root-chat");
        assert_eq!(session_of("root-chat", &records), "root-chat");
    }

    #[test]
    fn a_run_key_matches_only_its_own_session() {
        assert!(run_key_is_of_session("abc--0199-7f", "abc"));
        assert!(!run_key_is_of_session("abc--x--0199-7f", "abc"));
        assert!(run_key_is_of_session("abc--x--0199-7f", "abc--x"));
        assert!(!run_key_is_of_session("abc", "abc"));
        assert!(!run_key_is_of_session("abcd--1", "abc"));
    }
}

#[cfg(test)]
mod split_diff_rows_tests {
    use super::split_diff_rows;

    const DIFF: &str = "diff --git a/R.md b/R.md\nindex b528dd5..9347fa5 100644\n--- a/R.md\n+++ b/R.md\n@@ -1,2 +1,3 @@\n keep\n-old\n+new\n+\u{e9}t\u{e9}\n\\ No newline at end of file\n";

    #[test]
    fn header_lines_are_not_rows_and_markers_are_stripped_once() {
        for split in [false, true] {
            let rows = split_diff_rows(DIFF, split);
            let texts: Vec<(&str, &str)> = rows
                .iter()
                .map(|r| (r.kind.as_str(), r.text.as_str()))
                .collect();
            assert_eq!(
                texts,
                vec![
                    ("file", "diff --git a/R.md b/R.md"),
                    ("hunk", "@@ -1,2 +1,3 @@"),
                    ("ctx", "keep"),
                    ("del", "old"),
                    ("add", "new"),
                    ("add", "\u{e9}t\u{e9}"),
                    ("ctx", "\\ No newline at end of file"),
                ],
                "split = {split}"
            );
            assert_eq!((rows[2].old_line, rows[2].new_line), (Some(1), Some(1)));
            assert_eq!((rows[4].old_line, rows[4].new_line), (None, Some(2)));
            assert_eq!((rows[6].old_line, rows[6].new_line), (None, None));
        }
    }

    #[test]
    fn a_line_starting_with_a_multibyte_character_does_not_panic() {
        let rows = split_diff_rows("@@ -1 +1 @@\n\u{e9}\n", false);
        assert_eq!(rows[1].text, "\u{e9}");
    }
}

pub(super) fn regex_hunk_captures(line: &str) -> Option<(u32, u32)> {
    // Manual @@ parser — avoids pulling regex into this crate.
    if !line.starts_with("@@") {
        return None;
    }
    let body = line.trim_start_matches('@').trim_end_matches('@');
    let mut iter = body.split_whitespace();
    let first = iter.next()?;
    let second = iter.next()?;
    let old_n = first
        .trim_start_matches('-')
        .split(',')
        .next()?
        .parse()
        .ok()?;
    let new_n = second
        .trim_start_matches('+')
        .split(',')
        .next()?
        .parse()
        .ok()?;
    Some((old_n, new_n))
}

pub(super) fn derive_hunk_decisions(diff: &str, split: bool) -> Vec<HunkDecision> {
    let mut decisions = Vec::new();
    let mut current_path: Option<String> = None;
    let mut hunk_index: u32 = 0;
    for line in diff.lines() {
        if line.starts_with("diff --git") {
            current_path = line.split_whitespace().nth(2).map(|s| {
                s.trim_start_matches("a/")
                    .trim_start_matches("b/")
                    .to_string()
            });
            continue;
        }
        if line.starts_with("@@") {
            if let Some(path) = current_path.clone() {
                let anchor_offset = regex_hunk_captures(line).map(|c| c.1).unwrap_or(0);
                decisions.push(HunkDecision {
                    hunk_id: format!("{path}#{hunk_index}"),
                    file_path: path,
                    hunk_index,
                    anchor_offset,
                    decision: "pending".to_string(),
                });
            }
            hunk_index += 1;
            let _ = split;
        }
    }
    decisions
}

// ── Per-hunk keep and undo ────────────────────────────────────────────────────

/// One hunk of a file's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffHunk {
    pub(super) old_start: u32,
    pub(super) old_lines: u32,
    pub(super) new_start: u32,
    pub(super) new_lines: u32,
    /// The hunk as git printed it: the `@@` line and the lines after it, each ending in a newline.
    pub(super) raw: String,
    /// Lines after the `@@` line: the marker (` `, `+`, `-` or `\`) and the text after it.
    pub(super) body: Vec<(char, String)>,
}

impl DiffHunk {
    /// The hunk's lines as they read before (`'-'`) or after (`'+'`) the change.
    pub(super) fn side(&self, changed: char) -> Vec<String> {
        self.body
            .iter()
            .filter(|(marker, _)| *marker == ' ' || *marker == changed)
            .map(|(_, text)| text.clone())
            .collect()
    }

    pub(super) fn count(&self, marker: char) -> u32 {
        self.body.iter().filter(|(m, _)| *m == marker).count() as u32
    }

    /// Hash of the hunk's lines only, so line numbers shifting does not change it.
    pub(super) fn hash(&self) -> String {
        let mut text = String::new();
        for (marker, line) in &self.body {
            text.push(*marker);
            text.push_str(line);
            text.push('\n');
        }
        short_hex(&rightkit_fs::digest::sha256_bytes(text.as_bytes()))
    }
}

/// `@@ -a[,b] +c[,d] @@` as (a, b, c, d).
pub(super) fn hunk_ranges(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let new = rest.split(" @@").next()?;
    let pair = |text: &str| -> Option<(u32, u32)> {
        match text.split_once(',') {
            Some((start, len)) => Some((start.parse().ok()?, len.trim().parse().ok()?)),
            None => Some((text.trim().parse().ok()?, 1)),
        }
    };
    let (old_start, old_lines) = pair(old)?;
    let (new_start, new_lines) = pair(new)?;
    Some((old_start, old_lines, new_start, new_lines))
}

/// A one-file diff split into its header lines and its hunks. Anything after a second
/// `diff --git` is ignored: an entry is one file.
pub(super) fn split_hunks(diff: &str) -> (String, Vec<DiffHunk>) {
    let mut header = String::new();
    let mut hunks: Vec<DiffHunk> = Vec::new();
    let mut seen_file = false;
    for segment in diff.split_inclusive('\n') {
        let line = segment.strip_suffix('\n').unwrap_or(segment);
        if line.starts_with("diff --git") {
            if seen_file {
                break;
            }
            seen_file = true;
        }
        if let Some((old_start, old_lines, new_start, new_lines)) = hunk_ranges(line.trim_end()) {
            hunks.push(DiffHunk {
                old_start,
                old_lines,
                new_start,
                new_lines,
                raw: segment.to_string(),
                body: Vec::new(),
            });
            if !segment.ends_with('\n') {
                if let Some(hunk) = hunks.last_mut() {
                    hunk.raw.push('\n');
                }
            }
            continue;
        }
        match hunks.last_mut() {
            None => header.push_str(segment),
            Some(hunk) => {
                let mut chars = line.chars();
                let (marker, text) = match chars.next() {
                    Some(m @ ('+' | '-' | ' ' | '\\')) => (m, chars.as_str().to_string()),
                    Some(_) => (' ', line.to_string()),
                    None => (' ', String::new()),
                };
                hunk.body.push((marker, text));
                hunk.raw.push_str(segment);
                if !segment.ends_with('\n') {
                    hunk.raw.push('\n');
                }
            }
        }
    }
    (header, hunks)
}

pub(super) fn hunk_id(index: usize, hunk: &DiffHunk) -> String {
    format!("{index}-{}", hunk.hash())
}

pub(super) fn hunk_infos(diff: &str) -> Vec<DiffHunkInfo> {
    split_hunks(diff)
        .1
        .iter()
        .enumerate()
        .map(|(index, hunk)| DiffHunkInfo {
            hunk_id: hunk_id(index, hunk),
            index: index as u32,
            old_start: hunk.old_start,
            old_lines: hunk.old_lines,
            new_start: hunk.new_start,
            new_lines: hunk.new_lines,
            additions: hunk.count('+'),
            deletions: hunk.count('-'),
        })
        .collect()
}

/// The hunk a client named: the exact id first, then the one hunk with the same hash (the
/// index moves when earlier hunks are gone).
pub(super) fn find_hunk(hunks: &[DiffHunk], id: &str) -> Option<usize> {
    if let Some(index) = hunks
        .iter()
        .enumerate()
        .position(|(index, hunk)| hunk_id(index, hunk) == id)
    {
        return Some(index);
    }
    let wanted = id.split_once('-').map(|(_, hash)| hash)?;
    let mut matching = hunks
        .iter()
        .enumerate()
        .filter(|(_, hunk)| hunk.hash() == wanted)
        .map(|(index, _)| index);
    let first = matching.next()?;
    matching.next().is_none().then_some(first)
}

/// Apply one hunk to `text`: forward (`'-'` lines become `'+'` lines, to bring a change in) or
/// backward (to take it out). The lines it replaces must be there as the hunk says, at its place
/// or, when other changes moved them, at exactly one other place; otherwise nothing is guessed.
pub(super) fn swap_hunk(text: &str, hunk: &DiffHunk, forward: bool) -> Result<String, String> {
    if hunk.body.iter().any(|(marker, _)| *marker == '\\') {
        return Err("This change touches the end of the file without a final line break; use the whole-file action.".to_string());
    }
    let (find, put, expected) = if forward {
        (hunk.side('-'), hunk.side('+'), hunk.old_start)
    } else {
        (hunk.side('+'), hunk.side('-'), hunk.new_start)
    };
    let mismatch = if forward {
        "The project's file no longer has the lines this part of the change starts from, so nothing was applied."
    } else {
        "The file no longer matches this part of the change (it was edited since), so nothing was undone."
    };
    if find.is_empty() {
        return Err(mismatch.to_string());
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let matches_at = |at: usize| {
        at + find.len() <= lines.len()
            && find
                .iter()
                .zip(&lines[at..])
                .all(|(want, have)| have.strip_suffix('\n') == Some(want.as_str()))
    };
    let expected = (expected as usize).saturating_sub(1);
    let at = if matches_at(expected) {
        expected
    } else {
        let found: Vec<usize> = (0..lines.len()).filter(|at| matches_at(*at)).collect();
        match found.as_slice() {
            [only] => *only,
            _ => return Err(mismatch.to_string()),
        }
    };
    let mut out = String::with_capacity(text.len());
    for line in &lines[..at] {
        out.push_str(line);
    }
    for line in &put {
        out.push_str(line);
        out.push('\n');
    }
    for line in &lines[at + find.len()..] {
        out.push_str(line);
    }
    Ok(out)
}

/// The diff with one hunk left out.
pub(super) fn diff_without_hunk(header: &str, hunks: &[DiffHunk], skip: usize) -> String {
    let mut out = header.to_string();
    for (index, hunk) in hunks.iter().enumerate() {
        if index != skip {
            out.push_str(&hunk.raw);
        }
    }
    out
}

#[cfg(test)]
mod hunk_tests {
    use super::*;

    const DIFF: &str = "diff --git a/f.txt b/f.txt\nindex 1..2 100644\n--- a/f.txt\n+++ b/f.txt\n@@ -1,4 +1,4 @@\n a\n-b\n+B\n c\n d\n@@ -20,4 +20,5 @@\n t\n u\n-v\n+V\n+W\n x\n";

    fn base() -> String {
        let mut lines: Vec<String> = (1..=24).map(|n| format!("l{n}")).collect();
        lines[0] = "a".into();
        lines[1] = "B".into();
        lines[2] = "c".into();
        lines[3] = "d".into();
        lines[19] = "t".into();
        lines[20] = "u".into();
        lines[21] = "V".into();
        lines.insert(22, "W".into());
        lines.insert(23, "x".into());
        lines.join("\n") + "\n"
    }

    #[test]
    fn a_diff_splits_into_hunks_with_ranges_and_counts() {
        let (header, hunks) = split_hunks(DIFF);
        assert!(header.starts_with("diff --git") && header.ends_with("+++ b/f.txt\n"));
        assert_eq!(hunks.len(), 2);
        assert_eq!(
            (
                hunks[1].old_start,
                hunks[1].old_lines,
                hunks[1].new_start,
                hunks[1].new_lines
            ),
            (20, 4, 20, 5)
        );
        let infos = hunk_infos(DIFF);
        assert_eq!((infos[0].additions, infos[0].deletions), (1, 1));
        assert_eq!((infos[1].additions, infos[1].deletions), (2, 1));
        assert!(infos[0].hunk_id.starts_with("0-") && infos[1].hunk_id.starts_with("1-"));
        assert_ne!(infos[0].hunk_id[2..], infos[1].hunk_id[2..]);
    }

    #[test]
    fn a_hunk_is_found_by_id_and_by_hash_after_the_index_moved() {
        let (header, hunks) = split_hunks(DIFF);
        let second = hunk_id(1, &hunks[1]);
        assert_eq!(find_hunk(&hunks, &second), Some(1));
        let rest = diff_without_hunk(&header, &hunks, 0);
        let (_, left) = split_hunks(&rest);
        assert_eq!(left.len(), 1);
        assert_eq!(find_hunk(&left, &second), Some(0));
        assert_eq!(find_hunk(&left, "0-deadbeef"), None);
    }

    #[test]
    fn undoing_a_hunk_puts_back_its_old_lines_and_leaves_the_other_edit() {
        let (_, hunks) = split_hunks(DIFF);
        let undone = swap_hunk(&base(), &hunks[0], false).unwrap();
        assert!(undone.starts_with("a\nb\nc\nd\n"));
        assert!(undone.contains("V\nW\nx\n"));
    }

    #[test]
    fn a_hunk_is_found_when_earlier_lines_moved_it() {
        let (_, hunks) = split_hunks(DIFF);
        let moved = format!("new top\n{}", base());
        let undone = swap_hunk(&moved, &hunks[1], false).unwrap();
        assert!(undone.contains("t\nu\nv\nx\n"));
        assert!(!undone.contains("W\n"));
        assert!(undone.starts_with("new top\na\nB\n"));
    }

    #[test]
    fn an_edited_hunk_is_refused_not_guessed() {
        let (_, hunks) = split_hunks(DIFF);
        let by_hand = base().replace("B\n", "B by hand\n");
        assert!(swap_hunk(&by_hand, &hunks[0], false).is_err());
        assert!(swap_hunk("", &hunks[0], false).is_err());
    }

    #[test]
    fn keeping_a_hunk_applies_it_to_the_project_copy_only() {
        let (_, hunks) = split_hunks(DIFF);
        let project = base().replace("B\n", "b\n").replace("V\nW\n", "v\n");
        let kept = swap_hunk(&project, &hunks[0], true).unwrap();
        assert!(kept.starts_with("a\nB\nc\nd\n"));
        assert!(kept.contains("u\nv\nx\n"));
        // The other way round: a hunk that does not start from these lines is refused.
        assert!(swap_hunk(&kept, &hunks[0], true).is_err());
    }

    #[test]
    fn a_hunk_at_the_end_without_a_final_line_break_is_refused() {
        let diff = "@@ -1 +1 @@\n-a\n+b\n\\ No newline at end of file\n";
        let (_, hunks) = split_hunks(diff);
        assert!(swap_hunk("b", &hunks[0], false).is_err());
    }
}

// ── Handlers ──────────────────────────────────────────────────────────────────

pub(super) async fn post_capture_handler(
    State(state): State<DaemonState>,
    Json(body): Json<CaptureSnapshotRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let run_id = body.run_id.clone();
    // Capture shells out to git (sandboxed launches) and does synchronous
    // file IO; keep it off the async runtime workers.
    let result = tokio::task::spawn_blocking(move || store.record_checked(&run_id, body))
        .await
        .unwrap_or_else(|error| Err(format!("capture task failed: {error}")));
    match result {
        Ok(response) => (StatusCode::OK, Json(json!(response))),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_run_change_capture", "message": error})),
        ),
    }
}

pub(super) async fn get_inventory_handler(
    State(state): State<DaemonState>,
    Query(query): Query<InventoryRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let run_id = query.run_id.clone();
    match store.inventory(&run_id, query) {
        Some(payload) => (StatusCode::OK, Json(json!(payload))),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "run_not_found"})),
        ),
    }
}

pub(super) async fn get_summary_handler(
    State(state): State<DaemonState>,
    Query(query): Query<InventoryRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    match store.summary(&query.run_id, &query.workspace_root) {
        Some(payload) => (StatusCode::OK, Json(json!(payload))),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "run_not_found"})),
        ),
    }
}

pub(super) async fn post_undo_handler(
    State(state): State<DaemonState>,
    Json(body): Json<UndoRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let run_id = body.run_id.clone();
    // Undo reads the live file and hashes it; keep that off the async runtime workers.
    match tokio::task::spawn_blocking(move || store.undo(&run_id, body)).await {
        Ok(response) => (StatusCode::OK, Json(json!(response))),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "run_changes_task_failed", "message": error.to_string()})),
        ),
    }
}

pub(super) async fn post_proposal_handler(
    State(state): State<DaemonState>,
    Json(body): Json<ProposalDecisionRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let response = store.decide_proposal(body);
    (StatusCode::OK, Json(response))
}

pub(super) async fn post_hunk_handler(
    State(state): State<DaemonState>,
    Json(body): Json<HunkDecisionRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    // Applying a hunk reads and hashes the live file; keep that off the async runtime workers.
    match tokio::task::spawn_blocking(move || store.decide_hunk(body)).await {
        Ok((status, response)) => (status, Json(json!(response))),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "run_changes_task_failed", "message": error.to_string()})),
        ),
    }
}

pub(super) async fn post_revise_handler(
    State(state): State<DaemonState>,
    Json(body): Json<RevisionUpdateRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let run_id = body.run_id.clone();
    // Revision reads the anchored file; keep that off the async runtime workers.
    match tokio::task::spawn_blocking(move || store.revise(&run_id, body)).await {
        Ok(response) => (StatusCode::OK, Json(json!(response))),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "run_changes_task_failed", "message": error.to_string()})),
        ),
    }
}

pub(super) async fn post_diff_body_handler(
    State(state): State<DaemonState>,
    Json(body): Json<DiffBodyRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    match store.diff_body_checked(body) {
        Ok(response) => (StatusCode::OK, Json(json!(response))),
        Err((status, code, message)) => (status, Json(json!({"error": code, "message": message}))),
    }
}

pub(super) async fn post_reset_handler(
    State(state): State<DaemonState>,
    Json(body): Json<InventoryRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let removed = store.reset(&body.run_id, &body.workspace_root);
    (StatusCode::OK, Json(json!({"removed": removed})))
}

/// Process-wide slot for the I1 store. Mirrors the `OnceLock` precedent
/// in `api_workspace.rs::search_registry`. The integration lead (I2)
/// attaches a dedicated `Arc<RunChangeStore>` to `DaemonState`; until
/// then this slot hosts one default store rooted at
/// `<state root>/run_changes`.
pub(crate) fn shared_run_changes_store() -> Arc<RunChangeStore> {
    static STORE: OnceLock<Arc<RunChangeStore>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            RunChangeStore::open(resolve_run_changes_root()).expect("run_changes default dir")
        })
        .clone()
}

pub(super) fn run_changes_store(_state: &DaemonState) -> Arc<RunChangeStore> {
    shared_run_changes_store()
}

/// Resolve the run_changes root with the same state-root rule as the rest of the app: the AppRoot
/// state root. With `host_options::state_store_paths_from_environment` on, the host's
/// `RUN_CHANGES_DIR` variable remains an explicit override.
pub(super) fn resolve_run_changes_root() -> PathBuf {
    if let Some(dir) =
        crate::api_stores::state_store_override(crate::api_stores::StateStoreKey::RunChangesDir)
    {
        return dir;
    }
    dirs_default_home().join("run_changes")
}

/// The body that marks an undo as "delete the file" or "rename it back": `__<PREFIX>_<KIND>__`
/// under the host's environment prefix, the spelling the host has always stored. It is computed
/// at use, after the host has named itself.
pub(super) fn undo_marker(kind: &str) -> String {
    format!("__{}_{kind}__", rightkit_agent_config::env_prefix())
}

pub(super) fn dirs_default_home() -> PathBuf {
    if rightkit_agent_config::state_root_is_isolated() {
        if let Some(root) = rightkit_agent_config::state_root() {
            return root;
        }
    }
    {
        rightkit_agent_config::state_root_required()
    }
}

// ── Trait for snake_case Display ──────────────────────────────────────────────

pub(super) trait SnakeCaseExt {
    fn to_snake_case(&self) -> String;
}

impl SnakeCaseExt for String {
    fn to_snake_case(&self) -> String {
        let mut out = String::with_capacity(self.len());
        let mut prev_upper = false;
        for c in self.chars() {
            if c.is_ascii_uppercase() {
                if !prev_upper && !out.is_empty() {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
                prev_upper = true;
            } else {
                out.push(c);
                prev_upper = false;
            }
        }
        out
    }
}

// ── Tests (executed by the final integration lane) ───────────────────────────

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    #[test]
    fn a_large_file_edited_in_place_at_the_same_length_has_a_new_fingerprint() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("big.csv");
        let mut bytes = vec![b'a'; MAX_UNDO_BYTES as usize + 1];
        std::fs::write(&path, &bytes).expect("write large file");
        let before = fingerprint_path(&path).expect("fingerprint");
        bytes[0] = b'b';
        std::fs::write(&path, &bytes).expect("edit in place");
        let after = fingerprint_path(&path).expect("fingerprint");
        assert_ne!(before, after);
        assert!(!before.starts_with("size:"));
    }
}

#[cfg(test)]
mod audit_regression_tests {
    use super::*;
    use rightkit_agent_coding_tools::{WorkspaceMutation, WorkspaceMutationKind};
    use rightkit_agent_engine_core::RunChangesSink;

    fn sandbox_scratch_dir() -> tempfile::TempDir {
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
        if cfg!(windows) {
            tempfile::TempDir::new().expect("tempdir")
        } else {
            let program = std::env::current_exe().expect("current_exe");
            tempfile::TempDir::new_in(program.parent().expect("exe parent")).expect("tempdir")
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .status()
            .expect("git executes");
        assert!(status.success(), "git {args:?} failed with {status}");
    }

    fn init_git_repo(scratch: &Path) -> PathBuf {
        let root = rightkit_fs::canonicalize_plain(scratch)
            .expect("canonical scratch")
            .join("repo");
        let no_hooks = scratch.join("no-hooks");
        std::fs::create_dir_all(&root).expect("repo dir");
        std::fs::create_dir_all(&no_hooks).expect("hooks dir");
        std::fs::write(root.join("seed.txt"), "seed\n").expect("seed file");
        git(&root, &["init", "-q"]);
        git(
            &root,
            &["config", "core.hooksPath", no_hooks.to_str().unwrap()],
        );
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "initial"]);
        root
    }

    fn sample_entry(
        workspace: &str,
        mutation_id: &str,
        path: &str,
        diff: String,
        additions: i64,
    ) -> ChangeEntry {
        ChangeEntry {
            mutation_id: mutation_id.to_string(),
            workspace_root: workspace.to_string(),
            path: path.to_string(),
            original_path: None,
            classification: ChangeClassification::Tracked,
            outcome: ChangeOutcome::Complete,
            stage: ChangeStage::Unstaged,
            additions,
            deletions: 0,
            diff,
            truncated: false,
            anchor_status: AnchorStatus::Live,
            anchor_offset: 0,
            captured_at: now_iso(),
            fingerprint: String::new(),
            size_bytes: 0,
            modified_at: None,
            undo: None,
            last_error: None,
            proposal: None,
        }
    }

    #[test]
    fn only_the_place_in_the_workspace_makes_a_file_generated() {
        let root = Path::new("/builds/target/project");
        for (path, generated) in [
            ("notes.txt", false),
            ("src/target.rs", false),
            ("target/debug/a.d", true),
            ("web/node_modules/x/index.js", true),
            ("app.min.js", true),
            ("Cargo.lock", true),
        ] {
            assert_eq!(looks_generated(root, &root.join(path)), generated, "{path}");
        }
    }

    #[test]
    fn untracked_file_created_then_edited_preserves_full_diff_and_counts() {
        let scratch = sandbox_scratch_dir();
        let repo = init_git_repo(scratch.path());
        let store_dir = scratch.path().join("store");
        let store = RunChangeStore::open(&store_dir).expect("open store");
        let sink = DaemonRunChangesSink {
            store: Arc::clone(&store),
        };
        let run_id = "sess-untracked--1";
        sink.begin_run("sess-untracked", run_id, &repo)
            .expect("begin_run");

        let file_path = repo.join("notes.txt");
        std::fs::write(&file_path, "alpha\nbeta\n").expect("create untracked file");
        sink.record_mutations(
            "sess-untracked",
            run_id,
            &repo,
            "call_create",
            &[WorkspaceMutation {
                path: file_path.clone(),
                kind: WorkspaceMutationKind::Created,
                previous_content: None,
            }],
            false,
        )
        .expect("record create");

        // Second edit reports Modified on the still-untracked file.
        std::fs::write(&file_path, "alpha\nbeta\ngamma\ndelta\n").expect("edit untracked file");
        sink.record_mutations(
            "sess-untracked",
            run_id,
            &repo,
            "call_edit",
            &[WorkspaceMutation {
                path: file_path.clone(),
                kind: WorkspaceMutationKind::Modified,
                previous_content: Some("alpha\nbeta\n".to_string()),
            }],
            false,
        )
        .expect("record second edit");

        let ws = repo.to_string_lossy().into_owned();
        let inv = store
            .inventory(
                run_id,
                InventoryRequest {
                    run_id: run_id.to_string(),
                    workspace_root: ws.clone(),
                    path: Some("notes.txt".to_string()),
                    max_diff_bytes: None,
                },
            )
            .expect("inventory present");
        assert_eq!(inv.entries.len(), 1);
        let entry = &inv.entries[0];
        assert_eq!(entry.classification, ChangeClassification::Untracked);
        assert_eq!(entry.additions, 4);
        assert_eq!(entry.deletions, 0);
        assert!(entry.diff.contains("+alpha"), "diff: {}", entry.diff);
        assert!(entry.diff.contains("+delta"), "diff: {}", entry.diff);

        let body = store
            .diff_body_checked(DiffBodyRequest {
                run_id: run_id.to_string(),
                workspace_root: ws,
                path: "notes.txt".to_string(),
                split: false,
                cursor: None,
                window: None,
                search: None,
                mutation_id: None,
            })
            .expect("diff body");
        let added: Vec<&str> = body
            .rows
            .iter()
            .filter(|row| row.kind == "add")
            .map(|row| row.text.as_str())
            .collect();
        assert_eq!(added, vec!["alpha", "beta", "gamma", "delta"]);
    }

    #[test]
    fn diff_body_rejects_zero_window_and_handles_shrinking_diff_without_panic() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let ws_dir = scratch.path().join("ws");
        std::fs::create_dir_all(&ws_dir).expect("ws dir");
        std::fs::write(ws_dir.join("f.txt"), "hello\n").expect("write file");
        let ws = ws_dir
            .canonicalize()
            .expect("canon")
            .to_string_lossy()
            .into_owned();
        let store = RunChangeStore::open(scratch.path().join("store")).expect("open store");
        let run_id = "sess-page--1";

        let large_diff = "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1,0 +1,10 @@\n+1\n+2\n+3\n+4\n+5\n+6\n+7\n+8\n+9\n+10\n".to_string();
        store
            .record_checked(
                run_id,
                CaptureSnapshotRequest {
                    run_id: run_id.to_string(),
                    workspace_root: ws.clone(),
                    entries: vec![sample_entry(&ws, "m1", "f.txt", large_diff, 10)],
                    expected_index_fingerprint: None,
                },
            )
            .expect("capture large");

        // Zero window is rejected by the checked route path.
        let err = store
            .diff_body_checked(DiffBodyRequest {
                run_id: run_id.to_string(),
                workspace_root: ws.clone(),
                path: "f.txt".to_string(),
                split: false,
                cursor: None,
                window: Some(0),
                search: None,
                mutation_id: None,
            })
            .expect_err("window 0 must be rejected");
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert_eq!(err.1, "invalid_diff_body_window");

        // Page halfway through the large diff.
        let page1 = store
            .diff_body_checked(DiffBodyRequest {
                run_id: run_id.to_string(),
                workspace_root: ws.clone(),
                path: "f.txt".to_string(),
                split: false,
                cursor: None,
                window: Some(6),
                search: None,
                mutation_id: None,
            })
            .expect("page 1");
        assert_eq!(page1.rows.len(), 6);
        let stale_cursor = page1.next_cursor.clone().expect("cursor after page 1");

        // Now shrink the entry under the same path to just 1 added line (3 rows total).
        let small_diff =
            "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1,0 +1,1 @@\n+only\n"
                .to_string();
        store
            .record_checked(
                run_id,
                CaptureSnapshotRequest {
                    run_id: run_id.to_string(),
                    workspace_root: ws.clone(),
                    entries: vec![sample_entry(&ws, "m2", "f.txt", small_diff, 1)],
                    expected_index_fingerprint: None,
                },
            )
            .expect("capture small");

        // Checked path signals stale cursor (409 Conflict) rather than panicking.
        let stale_err = store
            .diff_body_checked(DiffBodyRequest {
                run_id: run_id.to_string(),
                workspace_root: ws.clone(),
                path: "f.txt".to_string(),
                split: false,
                cursor: Some(stale_cursor.clone()),
                window: Some(6),
                search: None,
                mutation_id: None,
            })
            .expect_err("stale cursor must signal restart");
        assert_eq!(stale_err.0, StatusCode::CONFLICT);
        assert_eq!(stale_err.1, "stale_diff_cursor");

        // Legacy out-of-range numeric cursor and saturating overflow never panic.
        let out_of_range = store
            .diff_body_checked(DiffBodyRequest {
                run_id: run_id.to_string(),
                workspace_root: ws,
                path: "f.txt".to_string(),
                split: false,
                cursor: Some(usize::MAX.to_string()),
                window: Some(u32::MAX),
                search: None,
                mutation_id: None,
            })
            .expect("out-of-range bare cursor is exhausted");
        assert!(out_of_range.rows.is_empty());
        assert!(out_of_range.next_cursor.is_none());
    }

    #[test]
    fn inventory_truncates_multibyte_utf8_at_char_boundary() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let ws_dir = scratch.path().join("ws");
        std::fs::create_dir_all(&ws_dir).expect("ws dir");
        std::fs::write(ws_dir.join("utf8.txt"), "héllo 🦀 world\n").expect("write file");
        let ws = ws_dir
            .canonicalize()
            .expect("canon")
            .to_string_lossy()
            .into_owned();
        let store = RunChangeStore::open(scratch.path().join("store")).expect("open store");
        let run_id = "sess-utf8--1";

        // Bytes: '+' (0), 'h' (1), 'é' (2..4), 'l' (4), 'l' (5), 'o' (6), ' ' (7), '🦀' (8..12)
        let diff = "+héllo 🦀 world\n".to_string();
        store
            .record_checked(
                run_id,
                CaptureSnapshotRequest {
                    run_id: run_id.to_string(),
                    workspace_root: ws.clone(),
                    entries: vec![sample_entry(&ws, "m1", "utf8.txt", diff.clone(), 1)],
                    expected_index_fingerprint: None,
                },
            )
            .expect("capture");

        for (limit, expected_diff, expected_truncated) in [
            (3, "+h", true),         // inside 2-byte 'é'
            (4, "+hé", true),        // immediately after 'é'
            (10, "+héllo ", true),   // inside 4-byte '🦀'
            (12, "+héllo 🦀", true), // immediately after '🦀'
            (diff.len(), diff.as_str(), false),
        ] {
            let inv = store
                .inventory(
                    run_id,
                    InventoryRequest {
                        run_id: run_id.to_string(),
                        workspace_root: ws.clone(),
                        path: Some("utf8.txt".to_string()),
                        max_diff_bytes: Some(limit),
                    },
                )
                .expect("inventory");
            assert_eq!(inv.entries.len(), 1);
            assert_eq!(inv.entries[0].diff, expected_diff, "limit={limit}");
            assert_eq!(
                inv.entries[0].truncated, expected_truncated,
                "limit={limit}"
            );
        }
    }

    #[test]
    fn oversized_diff_is_bounded_on_persist_and_reopen_and_refuses_hunk_apply() {
        let scratch = sandbox_scratch_dir();
        let repo = init_git_repo(scratch.path());
        let store_dir = scratch.path().join("store");

        // Create a tracked file and then grow it by >200 KiB (4,000 lines).
        let big_file = repo.join("large.txt");
        std::fs::write(&big_file, "initial\n").expect("write initial");
        git(&repo, &["add", "large.txt"]);
        git(&repo, &["commit", "-q", "-m", "add large.txt"]);

        let mut large_content = String::with_capacity(230 * 1024);
        large_content.push_str("initial\n");
        for i in 0..4_000 {
            large_content.push_str(&format!(
                "line-{i:04}-payload-é-0123456789abcdef0123456789abcdef\n"
            ));
        }
        assert!(large_content.len() > 200 * 1024);
        std::fs::write(&big_file, &large_content).expect("write oversized edit");

        let run_id = "sess-oversized--1";
        let ws = repo.to_string_lossy().into_owned();
        {
            let store = RunChangeStore::open(&store_dir).expect("open store");
            let sink = DaemonRunChangesSink {
                store: Arc::clone(&store),
            };
            sink.begin_run("sess-oversized", run_id, &repo)
                .expect("begin_run");
            sink.record_mutations(
                "sess-oversized",
                run_id,
                &repo,
                "call_big",
                &[WorkspaceMutation {
                    path: big_file.clone(),
                    kind: WorkspaceMutationKind::Modified,
                    previous_content: Some("initial\n".to_string()),
                }],
                false,
            )
            .expect("record oversized git edit");

            // Also verify direct capture boundary enforces MAX_DIFF_BYTES.
            let mut raw_diff = String::from(
                "diff --git a/seed.txt b/seed.txt\n--- a/seed.txt\n+++ b/seed.txt\n@@ -1,1 +1,4001 @@\n seed\n",
            );
            for i in 0..4_000 {
                raw_diff.push_str(&format!(
                    "+direct-{i:04}-payload-é-0123456789abcdef0123456789abcdef\n"
                ));
            }
            assert!(raw_diff.len() > 200 * 1024);
            store
                .record_checked(
                    "sess-direct--1",
                    CaptureSnapshotRequest {
                        run_id: "sess-direct--1".to_string(),
                        workspace_root: ws.clone(),
                        entries: vec![sample_entry(&ws, "direct:1", "seed.txt", raw_diff, 0)],
                        expected_index_fingerprint: None,
                    },
                )
                .expect("direct oversized capture");
        }

        // Reopen store from disk and assert both entries are persisted bounded.
        let reopened = RunChangeStore::open(&store_dir).expect("reopen store");
        let git_inv = reopened
            .inventory(
                run_id,
                InventoryRequest {
                    run_id: run_id.to_string(),
                    workspace_root: ws.clone(),
                    path: None,
                    max_diff_bytes: None,
                },
            )
            .expect("reopened git inventory");
        assert_eq!(git_inv.entries.len(), 1);
        let git_entry = &git_inv.entries[0];
        assert!(git_entry.diff.len() <= MAX_DIFF_BYTES);
        assert!(git_entry.truncated);
        assert_eq!(git_entry.additions, 4_000);
        assert_eq!(git_entry.deletions, 0);

        let direct_inv = reopened
            .inventory(
                "sess-direct--1",
                InventoryRequest {
                    run_id: "sess-direct--1".to_string(),
                    workspace_root: ws.clone(),
                    path: None,
                    max_diff_bytes: None,
                },
            )
            .expect("reopened direct inventory");
        assert_eq!(direct_inv.entries.len(), 1);
        assert!(direct_inv.entries[0].diff.len() <= MAX_DIFF_BYTES);
        assert!(direct_inv.entries[0].truncated);
        assert_eq!(direct_inv.entries[0].additions, 4_000);

        // Single-hunk apply must refuse truncated entries rather than apply an incomplete patch.
        let hunk_id = hunk_infos(&git_entry.diff)
            .first()
            .map(|h| h.hunk_id.clone())
            .unwrap_or_else(|| "0-00000000".to_string());
        let (status, resp) = reopened.decide_hunk(HunkDecisionRequest {
            run_id: run_id.to_string(),
            workspace_root: ws,
            path: "large.txt".to_string(),
            mutation_id: Some(git_entry.mutation_id.clone()),
            hunk_id,
            action: "undo".to_string(),
        });
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(!resp.applied);
        assert!(resp
            .conflict_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("truncated")));
    }
}
