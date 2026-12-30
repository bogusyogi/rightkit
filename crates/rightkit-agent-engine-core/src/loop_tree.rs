//! No-progress guard keyed on the workspace state a repeat left (`loop_tree`).
//!
//! The other loop detectors compare calls and results. They cannot tell a fix attempt that ends in
//! the same diagnostic from one that changed nothing. This one records, for every failed call, its
//! diagnostic and the state of the tree, and for every successful patch, the patch and the tree it
//! produced. The same pair coming back is a true repeat, including A-B-A edits that alternate
//! between two states: from the second time it warns, the tenth stops. The same diagnostic on a different
//! tree is progress, and the call that produced it is forgiven in `ToolLoopDetector`.

use crate::mop::{signature, tool_call_shape, LoopSignal};
use rightkit_agent_engine_protocol::{ToolCall, TranscriptMessage};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read as _;
use std::path::{Path, PathBuf};

const WINDOW: usize = 64;
const WARN_AT: usize = 2;
/// Different calls that fail with one message count together, so this is far above the five at which
/// one identical call with one identical answer stops the turn.
const STOP_AT: usize = 10;
/// Limits on what one state digest reads. A tree past them has no digest, and the guard stands aside.
const MAX_DIRTY_FILES: usize = 2_000;
const MAX_TREE_FILES: usize = 5_000;
const MAX_TREE_BYTES: u64 = 64 * 1024 * 1024;
/// A diagnostic shorter than this names no cause (`[exit 1]`), so the call is part of its key.
const MIN_DIAGNOSTIC_CHARS: usize = 24;

const PATCH_TOOLS: [&str; 4] = ["edit_file", "multi_edit", "write_file", "apply_patch"];

/// One tool result the guard has not judged yet.
#[derive(Debug, Clone)]
pub(crate) struct FreshResult {
    shape: u64,
    /// What a repeat is recognised by; `None` when only the change of tree matters.
    key: Option<(u64, String)>,
}

impl FreshResult {
    /// Whether this result can be a repeat, which is what reading the tree is worth.
    pub(crate) fn is_keyed(&self) -> bool {
        self.key.is_some()
    }
}

#[derive(Debug, Default)]
pub(crate) struct TreeLoopGuard {
    seen: VecDeque<(u64, u64)>,
    tree_at_last_result: HashMap<u64, u64>,
    judged: HashSet<String>,
}

impl TreeLoopGuard {
    /// The results at the end of `messages` that were not taken before, oldest first.
    pub(crate) fn take_fresh(&mut self, messages: &[TranscriptMessage]) -> Vec<FreshResult> {
        let mut results: Vec<(&str, &str, bool)> = Vec::new();
        let mut fresh = Vec::new();
        for message in messages.iter().rev() {
            match message {
                TranscriptMessage::Tool {
                    tool_call_id,
                    summary,
                    is_error,
                    ..
                } => results.push((tool_call_id.as_str(), summary.as_str(), *is_error)),
                TranscriptMessage::Assistant { tool_calls, .. } => {
                    for (id, summary, is_error) in results.iter().rev() {
                        let Some(call) = tool_calls.iter().find(|call| call.id == *id) else {
                            continue;
                        };
                        if self.judged.insert((*id).to_string()) {
                            fresh.push(fresh_result(call, summary, *is_error));
                        }
                    }
                    break;
                }
                // A nudge or a hook note may follow the results.
                _ => {}
            }
        }
        fresh
    }

    /// Record the results of one reply against the state they left. What fails alike within one reply
    /// counts once: the model has not seen an answer in between. Returns the shapes of the calls that were
    /// made before on a different tree, and the verdict.
    pub(crate) fn judge(
        &mut self,
        results: &[FreshResult],
        tree: u64,
    ) -> (Vec<u64>, Option<LoopSignal>) {
        let mut progressed = Vec::new();
        let mut worst: Option<(usize, &str)> = None;
        let mut in_this_reply = HashSet::new();
        for result in results {
            if self
                .tree_at_last_result
                .insert(result.shape, tree)
                .is_some_and(|before| before != tree)
            {
                progressed.push(result.shape);
            }
            let Some((key, what)) = &result.key else {
                continue;
            };
            if !in_this_reply.insert(*key) {
                continue;
            }
            self.seen.push_back((*key, tree));
            if self.seen.len() > WINDOW {
                self.seen.pop_front();
            }
            let count = self
                .seen
                .iter()
                .filter(|entry| **entry == (*key, tree))
                .count();
            if worst.is_none_or(|(most, _)| count > most) {
                worst = Some((count, what.as_str()));
            }
        }
        let signal = worst.and_then(|(count, what)| {
            let text =
                format!("{what} came back {count} times with the workspace in the same state");
            if count >= STOP_AT {
                Some(LoopSignal::HardStop(text))
            } else if count >= WARN_AT {
                Some(LoopSignal::Warn(text))
            } else {
                None
            }
        });
        (progressed, signal)
    }
}

fn fresh_result(call: &ToolCall, summary: &str, is_error: bool) -> FreshResult {
    let shape = signature(&tool_call_shape(call));
    let key = if is_error {
        let diagnostic = without_timings(crate::mop::strip_change_report(summary));
        let key = if diagnostic.chars().filter(|c| c.is_alphabetic()).count() < MIN_DIAGNOSTIC_CHARS
        {
            format!("error:{shape:016x}:{diagnostic}")
        } else {
            format!("error:{diagnostic}")
        };
        Some((signature(&key), format!("the same `{}` failure", call.name)))
    } else if PATCH_TOOLS.contains(&call.name.as_str()) {
        Some((
            signature(&format!("patch:{shape:016x}")),
            format!("the same `{}` change", call.name),
        ))
    } else {
        None
    };
    FreshResult { shape, key }
}

/// `text` with every duration (`0.42s`, `13 ms`) replaced, so two runs of one failing command read
/// the same. Line numbers and counts are kept: they are part of the diagnostic.
fn without_timings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        out.push_str(&rest[..start]);
        let number = &rest[start..];
        let end = number
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(number.len());
        let after = &number[end..];
        let spaced = after.strip_prefix(' ').unwrap_or(after);
        let unit_len = spaced
            .find(|c: char| !c.is_alphabetic())
            .unwrap_or(spaced.len());
        let is_time = matches!(
            &spaced[..unit_len],
            "s" | "ms" | "us" | "µs" | "ns" | "sec" | "secs" | "seconds"
        );
        out.push_str(if is_time { "#" } else { &number[..end] });
        rest = after;
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// A digest of the workspace's contents: in a git repository the commit and every changed or
/// untracked file, elsewhere every file outside build and tool folders. Ignored files are not seen
/// in a repository. `None` when the tree is too large to read or cannot be read.
pub(crate) fn tree_state(root: &Path) -> Option<u64> {
    let mut digest = TreeDigest::default();
    let snapshot = rightkit_agent_coding_tools::git_read::workspace_snapshot(root, MAX_DIRTY_FILES);
    match (snapshot, repository_root(root)) {
        (Some(snapshot), Some(top)) => {
            if snapshot.truncated {
                return None;
            }
            digest.text(&snapshot.branch);
            digest.text(&head_commit(&top));
            for line in &snapshot.status_lines {
                let path = line.get(3..).unwrap_or_default();
                if is_skipped(Path::new(path)) {
                    continue;
                }
                digest.text(line);
                digest.file(&top.join(path))?;
            }
        }
        _ => {
            let mut left = MAX_TREE_FILES;
            digest.folder(root, root, &mut left)?;
        }
    }
    Some(signature(&digest.hasher.finalize()))
}

#[derive(Default)]
struct TreeDigest {
    hasher: rightkit_fs::digest::Sha256Hasher,
    bytes: u64,
}

impl TreeDigest {
    fn text(&mut self, text: &str) {
        self.hasher.update(&(text.len() as u64).to_le_bytes());
        self.hasher.update(text.as_bytes());
    }

    fn file(&mut self, path: &Path) -> Option<()> {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            self.text("absent");
            return Some(());
        };
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(path).unwrap_or_default();
            self.text(&target.to_string_lossy());
            return Some(());
        }
        if !meta.is_file() {
            return Some(());
        }
        self.bytes = self.bytes.saturating_add(meta.len());
        if self.bytes > MAX_TREE_BYTES {
            return None;
        }
        let mut contents = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(MAX_TREE_BYTES)
            .read_to_end(&mut contents)
            .ok()?;
        self.hasher.update(&(contents.len() as u64).to_le_bytes());
        self.hasher.update(&contents);
        Some(())
    }

    fn folder(&mut self, root: &Path, folder: &Path, left: &mut usize) -> Option<()> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(folder)
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        entries.sort();
        for path in entries {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if is_skipped(relative) {
                continue;
            }
            *left = left.checked_sub(1)?;
            let is_folder = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir());
            if is_folder {
                self.folder(root, &path, left)?;
            } else {
                self.text(&relative.to_string_lossy());
                self.file(&path)?;
            }
        }
        Some(())
    }
}

/// The engine's own state folder changes on every turn, and build output is not the agent's work.
fn is_skipped(relative: &Path) -> bool {
    relative.components().any(|part| {
        let name = part.as_os_str();
        name == ".git"
            || name == "target"
            || name == "node_modules"
            || name == rightkit_agent_config::state_dir_name()
    })
}

fn repository_root(workspace: &Path) -> Option<PathBuf> {
    workspace
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .map(Path::to_path_buf)
}

/// What HEAD points at, so a commit that leaves the status clean still changes the digest. Reads the
/// loose ref a new commit writes; a linked worktree keeps its refs in the common folder.
fn head_commit(top: &Path) -> String {
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    let dot_git = top.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        match read(dot_git).trim().strip_prefix("gitdir: ") {
            Some(folder) => top.join(folder),
            None => return String::new(),
        }
    };
    let head = read(git_dir.join("HEAD"));
    let Some(reference) = head.trim().strip_prefix("ref: ") else {
        return head;
    };
    let common = read(git_dir.join("commondir"));
    let refs_dir = if common.trim().is_empty() {
        git_dir
    } else {
        git_dir.join(common.trim())
    };
    format!("{reference} {}", read(refs_dir.join(reference)).trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Transcript;

    fn call(id: &str, name: &str, args: &str) -> ToolCall {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "argumentsJson": args
        }))
        .expect("tool call")
    }

    fn failure(text: &str) -> Vec<FreshResult> {
        vec![fresh_result(
            &call("c", "shell", r#"{"command":"cargo test"}"#),
            text,
            true,
        )]
    }

    fn patch(args: &str) -> Vec<FreshResult> {
        vec![fresh_result(&call("c", "edit_file", args), "ok", false)]
    }

    const DIAGNOSTIC: &str =
        "[exit 101]\nassertion failed: left == right in parser::tests, finished in 0.42s";

    #[test]
    fn the_same_failure_on_a_changed_tree_goes_on() {
        let mut guard = TreeLoopGuard::default();
        for tree in 0..20 {
            let (progressed, signal) = guard.judge(&failure(DIAGNOSTIC), tree);
            assert_eq!(signal, None);
            assert_eq!(progressed.len(), usize::from(tree > 0));
        }
    }

    #[test]
    fn the_same_failure_on_the_same_tree_warns_then_stops() {
        let mut guard = TreeLoopGuard::default();
        assert_eq!(guard.judge(&failure(DIAGNOSTIC), 7).1, None);
        let again = DIAGNOSTIC.replace("0.42s", "1.9s");
        for _ in WARN_AT..STOP_AT {
            assert!(matches!(
                guard.judge(&failure(&again), 7).1,
                Some(LoopSignal::Warn(_))
            ));
        }
        assert!(matches!(
            guard.judge(&failure(DIAGNOSTIC), 7).1,
            Some(LoopSignal::HardStop(_))
        ));
    }

    #[test]
    fn alternating_edits_between_two_states_stop() {
        let mut guard = TreeLoopGuard::default();
        let (a, b) = (patch(r#"{"new":"a"}"#), patch(r#"{"new":"b"}"#));
        assert_eq!(guard.judge(&a, 1).1, None);
        assert_eq!(guard.judge(&b, 2).1, None);
        for _ in WARN_AT..STOP_AT {
            assert!(matches!(guard.judge(&a, 1).1, Some(LoopSignal::Warn(_))));
            assert!(matches!(guard.judge(&b, 2).1, Some(LoopSignal::Warn(_))));
        }
        assert!(matches!(
            guard.judge(&a, 1).1,
            Some(LoopSignal::HardStop(_))
        ));
    }

    #[test]
    fn a_bare_exit_code_is_not_shared_between_commands() {
        let bare = |command: &str| {
            fresh_result(
                &call("c", "shell", &format!(r#"{{"command":"{command}"}}"#)),
                "[exit 1]\n",
                true,
            )
        };
        let mut guard = TreeLoopGuard::default();
        for command in ["grep a", "grep b", "grep c", "grep d"] {
            assert_eq!(guard.judge(&[bare(command)], 1).1, None);
        }
    }

    #[test]
    fn a_line_number_is_part_of_the_diagnostic_and_a_duration_is_not() {
        assert_eq!(
            without_timings("a.rs:12 took 13 ms, 4 tests in 0.1s"),
            "a.rs:12 took # ms, 4 tests in #s"
        );
    }

    #[test]
    fn each_result_is_taken_once() {
        let mut transcript = Transcript::new();
        transcript.push_user("fix it");
        transcript.push_assistant(
            "",
            None,
            vec![
                call("1", "shell", "{}"),
                call("2", "edit_file", "{}"),
                call("3", "read_file", "{}"),
            ],
        );
        transcript.push_tool_result("1", DIAGNOSTIC, true);
        transcript.push_tool_result("2", "ok", false);
        transcript.push_tool_result("3", "text", false);
        transcript.push_nudge("a warning");
        let mut guard = TreeLoopGuard::default();
        let fresh = guard.take_fresh(transcript.messages());
        let keyed: Vec<bool> = fresh.iter().map(|result| result.key.is_some()).collect();
        assert_eq!(keyed, [true, true, false]);
        assert!(guard.take_fresh(transcript.messages()).is_empty());
    }

    #[test]
    fn the_digest_follows_the_contents_and_ignores_the_state_folder() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one").expect("write");
        let first = tree_state(dir.path());
        assert!(first.is_some());
        std::fs::write(&file, "two").expect("write");
        assert_ne!(tree_state(dir.path()), first);
        std::fs::write(&file, "one").expect("write");
        let state = dir.path().join(rightkit_agent_config::state_dir_name());
        std::fs::create_dir_all(&state).expect("state folder");
        std::fs::write(state.join("log"), "x").expect("write");
        assert_eq!(tree_state(dir.path()), first);
    }
}
