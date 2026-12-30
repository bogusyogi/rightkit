//! The format check after an edit: only the edited Rust files, and only what the edit introduced.
//!
//! `cargo fmt --check` starts at the crate's root and follows every module, so its time grows with the
//! crate and one old unformatted file fails every edit. This gives each edited file to rustfmt on
//! its standard input, where rustfmt follows no module. The working folder is the file's, so the
//! project's `rustfmt.toml` applies, and the edition is its package's, as with cargo. A file that is
//! not formatted is checked once more as it was before the edit, and only places the edit made
//! count. (A project's `ignore` list names files and has no effect on standard input.)

use rightkit_sandbox::execution::{
    capture_stream_bounded, CommandLaunchSpec, ManagedChild, ProcessLaunchAdapter,
    ProcessLaunchContext,
};
use std::path::{Path, PathBuf};

/// Larger files are generated; formatting them takes longer than the check is worth.
const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_PROBLEMS_PER_FILE: usize = 5;
/// Files formatted at the same time.
const AT_ONCE: usize = 4;

/// One file an edit wrote, and its text before. `None` for a new file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedFile {
    pub path: PathBuf,
    pub before: Option<String>,
}

/// A place the edit left unformatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatProblem {
    pub path: PathBuf,
    /// 1-based, in the file as it is now.
    pub line: u32,
    /// What rustfmt writes there: its first lines, empty when it only removes some.
    pub expected: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormatReport {
    pub problems: Vec<FormatProblem>,
    /// Files without a verdict, each with the reason. A file that does not parse is one: the type
    /// check reports why.
    pub unchecked: Vec<(PathBuf, String)>,
}

/// Check the Rust files among `files`; others are left out. Runs rustfmt in the workspace's sandbox.
pub async fn check_edited_format(workspace_root: &Path, files: &[EditedFile]) -> FormatReport {
    let mut report = FormatReport::default();
    let rust: Vec<&EditedFile> = files
        .iter()
        .filter(|file| file.path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    if rust.is_empty() {
        return report;
    }
    let Some(program) = rustfmt_outside(workspace_root) else {
        report.unchecked = rust
            .iter()
            .map(|file| (file.path.clone(), "rustfmt is not installed".to_string()))
            .collect();
        return report;
    };
    for group in rust.chunks(AT_ONCE) {
        let mut checks = Vec::with_capacity(group.len());
        for file in group {
            checks.push(check_file(&program, workspace_root, file));
        }
        for (file, checked) in group.iter().zip(futures::future::join_all(checks).await) {
            match checked {
                Ok(problems) => report.problems.extend(problems),
                Err(reason) => report.unchecked.push((file.path.clone(), reason)),
            }
        }
    }
    report
}

async fn check_file(
    program: &Path,
    workspace_root: &Path,
    file: &EditedFile,
) -> Result<Vec<FormatProblem>, String> {
    let path = if file.path.is_absolute() {
        file.path.clone()
    } else {
        workspace_root.join(&file.path)
    };
    let now = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let edition = edition_of(&path, workspace_root);
    let folder = path.parent().unwrap_or(workspace_root);
    let formatted = format(program, workspace_root, folder, &edition, &now).await?;
    if formatted == now {
        return Ok(Vec::new());
    }
    // The text before is formatted only when there is something to tell apart.
    let before = match &file.before {
        Some(before) => {
            let formatted = format(program, workspace_root, folder, &edition, before)
                .await
                // It did not parse: nothing says which places were there already.
                .unwrap_or_else(|_| before.clone());
            Some((before.as_str(), formatted))
        }
        None => None,
    };
    Ok(introduced(
        before
            .as_ref()
            .map(|(text, formatted)| (*text, formatted.as_str())),
        &now,
        &formatted,
    )
    .into_iter()
    .take(MAX_PROBLEMS_PER_FILE)
    .map(|(line, expected)| FormatProblem {
        path: file.path.clone(),
        line,
        expected,
    })
    .collect())
}

/// `rustfmt` on the search path, never one inside the workspace, which the agent can write.
fn rustfmt_outside(workspace_root: &Path) -> Option<PathBuf> {
    let workspace = workspace_root.canonicalize().ok()?;
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(format!("rustfmt{}", std::env::consts::EXE_SUFFIX)))
        .find(|program| {
            program.is_file()
                && program
                    .canonicalize()
                    .is_ok_and(|resolved| !resolved.starts_with(&workspace))
        })
}

async fn format(
    program: &Path,
    workspace_root: &Path,
    folder: &Path,
    edition: &str,
    text: &str,
) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    if text.len() > MAX_FILE_BYTES {
        return Err("too large to check".into());
    }
    let spec = CommandLaunchSpec {
        program: program.to_string_lossy().into_owned(),
        argv: ["--edition", edition, "--emit", "stdout"]
            .map(str::to_string)
            .to_vec(),
        cwd: folder.to_string_lossy().into_owned(),
        context: ProcessLaunchContext {
            workspace_root: workspace_root.to_string_lossy().into_owned(),
            sandbox_profile: Some("workspace".to_string()),
            sandbox_required: true,
            network_required: false,
        },
        env: Vec::new(),
    };
    let mut child = Running(
        crate::shell::NativeCommandSandboxAdapter
            .spawn(spec)
            .await
            .map_err(|error| format!("rustfmt could not start: {error}"))?,
    );
    let stdin = child.0.take_stdin();
    let (Some(stdout), Some(stderr)) = (child.0.take_stdout(), child.0.take_stderr()) else {
        return Err("rustfmt has no output".into());
    };
    // Written while the output is read: neither side may wait for the other's full pipe.
    let feed = async {
        if let Some(mut stdin) = stdin {
            // It closes its input early only when it fails, which its exit code says.
            let _ = stdin.write_all(text.as_bytes()).await;
            let _ = stdin.shutdown().await;
        }
    };
    let ((), stdout, stderr) = tokio::join!(
        feed,
        capture_stream_bounded(stdout, 4 * MAX_FILE_BYTES as u64),
        capture_stream_bounded(stderr, 4096),
    );
    let code = child.0.wait().await.map_err(|error| error.to_string())?;
    let (stdout, cut) = stdout.map_err(|error| error.to_string())?;
    if code != 0 {
        let message = stderr.map(|(bytes, _)| bytes).unwrap_or_default();
        let message = String::from_utf8_lossy(&message);
        return Err(message
            .lines()
            .next()
            .unwrap_or("rustfmt failed")
            .to_string());
    }
    if cut {
        return Err("too large to check".into());
    }
    String::from_utf8(stdout).map_err(|error| error.to_string())
}

/// Ends the child when the check is dropped. It starts nothing itself.
struct Running(Box<dyn ManagedChild>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.start_kill();
    }
}

/// The edition of the package `file` is in, as cargo gives it to rustfmt.
fn edition_of(file: &Path, workspace_root: &Path) -> String {
    for folder in file.ancestors().skip(1) {
        if let Ok(manifest) = std::fs::read_to_string(folder.join("Cargo.toml")) {
            match edition_in(&manifest, "[package]") {
                Some(Edition::Named(edition)) => return edition,
                Some(Edition::OfWorkspace) => {
                    return folder
                        .ancestors()
                        .find_map(|root| {
                            let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
                            match edition_in(&manifest, "[workspace.package]")? {
                                Edition::Named(edition) => Some(edition),
                                Edition::OfWorkspace => None,
                            }
                        })
                        .unwrap_or_else(default_edition)
                }
                None if manifest.contains("[package]") => return default_edition(),
                None => {}
            }
        }
        if folder == workspace_root {
            break;
        }
    }
    "2021".to_string()
}

/// Cargo's, for a package that names none.
fn default_edition() -> String {
    "2015".to_string()
}

#[derive(Debug, PartialEq, Eq)]
enum Edition {
    Named(String),
    OfWorkspace,
}

fn edition_in(manifest: &str, section: &str) -> Option<Edition> {
    let mut inside = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line
                .split('#')
                .next()
                .is_some_and(|name| name.trim() == section);
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "edition" if value.contains("workspace") => return Some(Edition::OfWorkspace),
            "edition.workspace" => return Some(Edition::OfWorkspace),
            "edition" => {
                let edition: String = value.chars().filter(char::is_ascii_digit).take(4).collect();
                return (edition.len() == 4).then_some(Edition::Named(edition));
            }
            _ => {}
        }
    }
    None
}

/// A run of changed lines: first line (1-based) and count, on both sides. With a count of 0 the
/// first line is the one the change stands behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    old: (u32, u32),
    new: (u32, u32),
}

fn changes(old: &str, new: &str) -> Vec<Change> {
    let mut options = git2::DiffOptions::new();
    options.context_lines(0).interhunk_lines(0);
    let Ok(patch) = git2::Patch::from_buffers(
        old.as_bytes(),
        None,
        new.as_bytes(),
        None,
        Some(&mut options),
    ) else {
        return Vec::new();
    };
    (0..patch.num_hunks())
        .filter_map(|index| patch.hunk(index).ok())
        .map(|(hunk, _)| Change {
            old: (hunk.old_start(), hunk.old_lines()),
            new: (hunk.new_start(), hunk.new_lines()),
        })
        .collect()
}

/// Whether two ranges of one text share a line. A place between two lines touches both.
fn touch(a: (u32, u32), b: (u32, u32)) -> bool {
    let ends = |(start, count): (u32, u32)| {
        if count == 0 {
            (start, start + 1)
        } else {
            (start, start + count - 1)
        }
    };
    let ((a_first, a_last), (b_first, b_last)) = (ends(a), ends(b));
    a_first <= b_last && b_first <= a_last
}

/// The unformatted places of `now` that the edit made: `(line, what rustfmt writes)`. A place counts
/// when the edit changed one of its lines and the lines it replaced were formatted.
fn introduced(before: Option<(&str, &str)>, now: &str, formatted: &str) -> Vec<(u32, String)> {
    let expected: Vec<&str> = formatted.lines().collect();
    let edits = before.map(|(before, _)| changes(before, now));
    let old_problems = before
        .map(|(before, formatted)| changes(before, formatted))
        .unwrap_or_default();
    changes(now, formatted)
        .into_iter()
        .filter(|problem| match &edits {
            None => true,
            Some(edits) => {
                let mut touched = edits
                    .iter()
                    .filter(|edit| touch(edit.new, problem.old))
                    .peekable();
                touched.peek().is_some()
                    && !touched.any(|edit| old_problems.iter().any(|old| touch(edit.old, old.old)))
            }
        })
        .map(|problem| {
            let first = (problem.new.0 as usize).saturating_sub(1);
            let text = if problem.new.1 == 0 {
                String::new()
            } else {
                expected
                    .iter()
                    .skip(first)
                    .take((problem.new.1 as usize).min(3))
                    .copied()
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            (problem.old.0.max(1), text)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMATTED: &str = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n";

    #[test]
    fn a_place_the_edit_made_is_reported_with_what_rustfmt_writes() {
        let now = "fn a() {}\n\nfn  b( ) {}\n\nfn c() {}\n";
        assert_eq!(
            introduced(Some((FORMATTED, FORMATTED)), now, FORMATTED),
            [(3, "fn b() {}".to_string())]
        );
    }

    #[test]
    fn an_old_place_elsewhere_in_the_file_is_not_the_edits() {
        let before = "fn  a() {}\n\nfn b() {}\n\nfn c() {}\n";
        let now = "fn  a() {}\n\nfn b() { x() }\n\nfn c() {}\n";
        let formatted = "fn a() {}\n\nfn b() { x() }\n\nfn c() {}\n";
        assert!(introduced(Some((before, FORMATTED)), now, formatted).is_empty());
    }

    #[test]
    fn a_line_that_was_unformatted_before_the_edit_is_not_the_edits() {
        let before = "fn a() {}\n\nfn  b() {}\n\nfn c() {}\n";
        let now = "fn a() {}\n\nfn  b2() {}\n\nfn c() {}\n";
        let formatted = "fn a() {}\n\nfn b2() {}\n\nfn c() {}\n";
        assert!(introduced(Some((before, FORMATTED)), now, formatted).is_empty());
    }

    #[test]
    fn everything_in_a_new_file_counts() {
        let found = introduced(
            None,
            "fn  a() {}\n\nfn  b() {}\n",
            "fn a() {}\n\nfn b() {}\n",
        );
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn a_missing_newline_at_the_end_is_found() {
        let now = "fn a() {}\n\nfn b() {}\n\nfn c() {}";
        assert_eq!(
            introduced(Some((FORMATTED, FORMATTED)), now, FORMATTED).len(),
            1
        );
    }

    #[test]
    fn the_edition_is_the_packages_or_the_workspaces() {
        assert_eq!(
            edition_in("[package]\nname = \"a\"\nedition = \"2024\"\n", "[package]"),
            Some(Edition::Named("2024".into()))
        );
        for inherited in ["edition.workspace = true", "edition = { workspace = true }"] {
            assert_eq!(
                edition_in(&format!("[package]\n{inherited}\n"), "[package]"),
                Some(Edition::OfWorkspace)
            );
        }
        assert_eq!(
            edition_in("[dependencies]\nedition = \"1\"\n", "[package]"),
            None
        );
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("a/src")).unwrap();
        std::fs::write(
            root.path().join("Cargo.toml"),
            "[workspace.package]\nedition = \"2018\"\n",
        )
        .unwrap();
        std::fs::write(
            root.path().join("a/Cargo.toml"),
            "[package]\nname = \"a\"\nedition.workspace = true\n",
        )
        .unwrap();
        assert_eq!(
            edition_of(&root.path().join("a/src/x.rs"), root.path()),
            "2018"
        );
    }

    #[tokio::test]
    async fn a_file_that_is_not_rust_is_left_out() {
        let root = tempfile::tempdir().unwrap();
        let files = [EditedFile {
            path: root.path().join("a.toml"),
            before: None,
        }];
        assert_eq!(
            check_edited_format(root.path(), &files).await,
            FormatReport::default()
        );
    }
}
