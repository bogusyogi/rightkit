//! A clone left exactly at one commit of an origin branch, or left as it was found.

use std::path::{Path, PathBuf};

/// Lines of git output a refusal repeats before it only counts the rest.
const LISTED: usize = 50;

/// `(succeeded, stdout, stderr)` of one git run.
pub type GitOutput = (bool, String, String);

/// A code and a message. `git` returns the same shape when it cannot run at all.
pub type Refusal = (String, String);

/// Where to check out and what. The caller has already validated `branch` with
/// [`branch_ok`](crate::branch_ok) and `commit` with [`is_commit_sha`](crate::is_commit_sha).
pub struct Checkout<'a> {
    pub root: &'a Path,
    pub branch: &'a str,
    pub commit: &'a str,
}

/// Fetches `branch` and checks `commit` out as `branch` in the primary worktree at `root`.
/// Refuses a linked worktree, uncommitted or untracked files, commits origin does not have, a
/// commit that is not on the branch and an ignored file in the way. Nothing is stashed, reset or
/// overwritten. `git` runs in `root`; `note` gets the line written before the fetch.
pub fn check_out_exact(
    at: &Checkout<'_>,
    canonical: impl Fn(&Path) -> Option<PathBuf>,
    mut git: impl FnMut(&[&str]) -> Result<GitOutput, Refusal>,
    mut note: impl FnMut(&str),
) -> Result<(), Refusal> {
    let (ok, dirs, _) = git(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ])?;
    let dirs: Vec<PathBuf> = dirs
        .lines()
        .map(|l| canonical(Path::new(l.trim())).unwrap_or_default())
        .collect();
    if !ok || dirs.len() != 2 || dirs[0].as_os_str().is_empty() || dirs[0] != dirs[1] {
        return Err((
            "not_primary_worktree".into(),
            format!(
                "{} is not the primary worktree of its repository",
                at.root.display()
            ),
        ));
    }
    let (ok, status, err) = git(&["status", "--porcelain", "--untracked-files=normal"])?;
    if !ok {
        return Err((
            "git_failed".into(),
            format!("git status failed: {}", err.trim()),
        ));
    }
    if !status.trim().is_empty() {
        return Err((
            "dirty_tree".into(),
            format!(
                "{} has uncommitted changes, so nothing was fetched, checked out or run (nothing was stashed, reset or overwritten):\n{}",
                at.root.display(),
                listed(&status)
            ),
        ));
    }
    note(&format!(
        "git fetch origin {} in {}",
        at.branch,
        at.root.display()
    ));
    let remote = format!("refs/remotes/origin/{}", at.branch);
    let refspec = format!("+refs/heads/{}:{remote}", at.branch);
    let (ok, _, err) = git(&["fetch", "--quiet", "--no-tags", "origin", &refspec])?;
    if !ok {
        return Err((
            "fetch_failed".into(),
            format!("git fetch origin {} failed: {}", at.branch, err.trim()),
        ));
    }
    let (on_branch, _, _) = git(&["merge-base", "--is-ancestor", at.commit, &remote])?;
    if !on_branch {
        return Err((
            "commit_mismatch".into(),
            format!(
                "{} is not on origin/{} here after fetching origin",
                at.commit, at.branch
            ),
        ));
    }
    let (ok, unique, err) = git(&[
        "rev-list",
        "--max-count=1",
        "HEAD",
        "--not",
        "--remotes=origin",
    ])?;
    if !ok {
        return Err((
            "git_failed".into(),
            format!("could not check the current commit: {}", err.trim()),
        ));
    }
    if !unique.trim().is_empty() {
        return Err((
            "unpushed_commits".into(),
            format!(
                "HEAD includes {} which has not been pushed to origin; nothing was moved or run",
                unique.trim()
            ),
        ));
    }
    let local = format!("refs/heads/{}", at.branch);
    let (exists, _, _) = git(&["rev-parse", "--verify", "--quiet", &local])?;
    if exists {
        let range = format!("{remote}..{local}");
        let (ok, ahead, err) = git(&["log", "--oneline", "--max-count=50", &range])?;
        if !ok {
            return Err((
                "git_failed".into(),
                format!("could not check the local branch: {}", err.trim()),
            ));
        }
        if !ahead.trim().is_empty() {
            return Err((
                "unpushed_commits".into(),
                format!(
                    "the local branch {} has commits origin does not have, so nothing was moved or run (nothing was reset or discarded):\n{}",
                    at.branch,
                    listed(&ahead)
                ),
            ));
        }
    }
    let (ok, _, err) = git(&[
        "checkout",
        "--quiet",
        "--no-overwrite-ignore",
        "-B",
        at.branch,
        at.commit,
    ])?;
    if !ok {
        return Err((
            "checkout_failed".into(),
            format!("git checkout {} failed: {}", at.branch, err.trim()),
        ));
    }
    let upstream = format!("--set-upstream-to=origin/{}", at.branch);
    let (ok, _, err) = git(&["branch", "--quiet", &upstream, at.branch])?;
    if !ok {
        return Err((
            "checkout_failed".into(),
            format!("setting the upstream failed: {}", err.trim()),
        ));
    }
    let (_, symbolic, _) = git(&["symbolic-ref", "--quiet", "HEAD"])?;
    let (_, head, _) = git(&["rev-parse", "HEAD"])?;
    if symbolic.trim() != local || head.trim() != at.commit {
        return Err((
            "commit_mismatch".into(),
            format!(
                "after checkout HEAD is {} at {}, not {local} at {}",
                symbolic.trim(),
                head.trim(),
                at.commit
            ),
        ));
    }
    let (ok, status, err) = git(&["status", "--porcelain", "--untracked-files=normal"])?;
    if !ok {
        return Err((
            "git_failed".into(),
            format!("git status failed: {}", err.trim()),
        ));
    }
    if !status.trim().is_empty() {
        return Err((
            "dirty_tree".into(),
            format!(
                "the checkout changed before the job could run:\n{}",
                listed(&status)
            ),
        ));
    }
    Ok(())
}

fn listed(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let more = lines.len().saturating_sub(LISTED);
    let tail = if more > 0 {
        format!("\n… and {more} more")
    } else {
        String::new()
    };
    format!(
        "{}{tail}",
        lines
            .iter()
            .take(LISTED)
            .copied()
            .collect::<Vec<_>>()
            .join("\n")
    )
}

#[cfg(test)]
mod checkout_tests {
    use super::{check_out_exact, Checkout, Refusal};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    /// The real path of the temporary folder. Git compares its ceiling with the real path, so a
    /// temporary folder reached through a symlink (macOS `/var`) is resolved first.
    fn ceiling() -> PathBuf {
        let temp = std::env::temp_dir();
        std::fs::canonicalize(&temp).unwrap_or(temp)
    }

    /// The null device for git's config files, so no user or system config reaches a test.
    fn null_device() -> &'static str {
        if cfg!(windows) {
            "NUL"
        } else {
            "/dev/null"
        }
    }

    /// One temporary folder holding an origin, an author clone and the clone under test.
    struct Repos {
        base: PathBuf,
        origin: PathBuf,
        author: PathBuf,
        runner: PathBuf,
    }

    impl Drop for Repos {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_dir_all(&self.base) {
                eprintln!("{}: {error}", self.base.display());
            }
        }
    }

    fn raw_git(cwd: &Path, args: &[&str]) -> (bool, String, String) {
        let done = Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", null_device())
            .env("GIT_CONFIG_SYSTEM", null_device())
            .env("GIT_CEILING_DIRECTORIES", ceiling())
            .current_dir(cwd)
            .output()
            .expect("git runs");
        (
            done.status.success(),
            String::from_utf8_lossy(&done.stdout).into_owned(),
            String::from_utf8_lossy(&done.stderr).into_owned(),
        )
    }

    fn git(cwd: &Path, args: &[&str]) -> String {
        let (ok, out, err) = raw_git(cwd, args);
        assert!(ok, "git {args:?}: {err}");
        out.trim().to_string()
    }

    fn write(dir: &Path, name: &str, text: &str) {
        std::fs::write(dir.join(name), text).expect("write");
    }

    fn commit(dir: &Path, name: &str, text: &str) -> String {
        write(dir, name, text);
        git(dir, &["add", "-f", name]);
        git(dir, &["commit", "--quiet", "-m", name]);
        git(dir, &["rev-parse", "HEAD"])
    }

    fn repos() -> Repos {
        let base = std::env::temp_dir().join(format!(
            "rightkit-remote-run-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let origin = base.join("origin.git");
        let author = base.join("author");
        let runner = base.join("runner");
        std::fs::create_dir_all(&origin).expect("origin");
        git(&origin, &["init", "--quiet", "--bare", "-b", "main"]);
        let origin_text = origin.to_string_lossy().into_owned();
        git(&base, &["clone", "--quiet", &origin_text, "author"]);
        git(&author, &["checkout", "--quiet", "-B", "main"]);
        commit(&author, "first", "one\n");
        git(&author, &["push", "--quiet", "origin", "main"]);
        git(&base, &["clone", "--quiet", &origin_text, "runner"]);
        Repos {
            base,
            origin,
            author,
            runner,
        }
    }

    fn pushed(r: &Repos, name: &str, text: &str) -> String {
        let sha = commit(&r.author, name, text);
        git(&r.author, &["push", "--quiet", "origin", "main"]);
        sha
    }

    fn run(root: &Path, branch: &str, sha: &str) -> (Result<(), Refusal>, Vec<String>) {
        let mut notes = Vec::new();
        let result = check_out_exact(
            &Checkout {
                root,
                branch,
                commit: sha,
            },
            |path| std::fs::canonicalize(path).ok(),
            |args| Ok(raw_git(root, args)),
            |note| notes.push(note.to_string()),
        );
        (result, notes)
    }

    fn refused(root: &Path, branch: &str, sha: &str) -> Refusal {
        run(root, branch, sha).0.expect_err("refused")
    }

    fn head(dir: &Path) -> String {
        git(dir, &["rev-parse", "HEAD"])
    }

    #[test]
    fn lands_the_exact_commit_on_the_tracking_branch() {
        let r = repos();
        let wanted = pushed(&r, "second", "two\n");
        pushed(&r, "third", "three\n");
        let (result, notes) = run(&r.runner, "main", &wanted);
        result.expect("prepared");
        assert_eq!(head(&r.runner), wanted);
        assert_eq!(git(&r.runner, &["symbolic-ref", "HEAD"]), "refs/heads/main");
        assert_eq!(
            git(&r.runner, &["rev-parse", "--abbrev-ref", "main@{upstream}"]),
            "origin/main"
        );
        assert_eq!(
            notes,
            [format!("git fetch origin main in {}", r.runner.display())]
        );
    }

    #[test]
    fn a_changed_or_untracked_file_stops_everything_and_stays() {
        for name in ["first", "new-file"] {
            let r = repos();
            let wanted = pushed(&r, "second", "two\n");
            let before = head(&r.runner);
            write(&r.runner, name, "mine\n");
            let (code, message) = refused(&r.runner, "main", &wanted);
            assert_eq!(code, "dirty_tree");
            assert!(message.contains(name), "{message}");
            assert_eq!(head(&r.runner), before);
            assert_eq!(
                std::fs::read_to_string(r.runner.join(name)).expect("kept"),
                "mine\n"
            );
        }
    }

    #[test]
    fn a_linked_worktree_or_a_plain_folder_is_refused() {
        let r = repos();
        let wanted = head(&r.runner);
        let linked = r.base.join("linked");
        git(
            &r.runner,
            &["worktree", "add", "--quiet", "-b", "side", "../linked"],
        );
        assert_eq!(refused(&linked, "main", &wanted).0, "not_primary_worktree");
        let plain = r.base.join("plain");
        std::fs::create_dir_all(&plain).expect("plain");
        assert_eq!(refused(&plain, "main", &wanted).0, "not_primary_worktree");
    }

    #[test]
    fn a_branch_origin_does_not_have_fails_the_fetch() {
        let r = repos();
        let wanted = head(&r.runner);
        assert_eq!(refused(&r.runner, "absent", &wanted).0, "fetch_failed");
    }

    #[test]
    fn a_commit_not_on_the_named_branch_is_refused() {
        let r = repos();
        let before = head(&r.runner);
        git(&r.author, &["checkout", "--quiet", "-b", "other"]);
        let elsewhere = commit(&r.author, "other-file", "other\n");
        git(&r.author, &["push", "--quiet", "origin", "other"]);
        git(&r.runner, &["fetch", "--quiet", "origin"]);
        assert_eq!(refused(&r.runner, "main", &elsewhere).0, "commit_mismatch");
        assert_eq!(head(&r.runner), before);
    }

    #[test]
    fn an_unpushed_head_is_not_moved() {
        let r = repos();
        let wanted = pushed(&r, "second", "two\n");
        let mine = commit(&r.runner, "local", "local\n");
        assert_eq!(refused(&r.runner, "main", &wanted).0, "unpushed_commits");
        assert_eq!(head(&r.runner), mine);
    }

    #[test]
    fn a_local_branch_with_unpushed_commits_is_not_reset() {
        let r = repos();
        let wanted = pushed(&r, "second", "two\n");
        let mine = commit(&r.runner, "local", "local\n");
        git(
            &r.runner,
            &["checkout", "--quiet", "--detach", "origin/main"],
        );
        let (code, message) = refused(&r.runner, "main", &wanted);
        assert_eq!(code, "unpushed_commits");
        assert!(message.contains("local branch main"), "{message}");
        assert_eq!(git(&r.runner, &["rev-parse", "main"]), mine);
    }

    #[test]
    fn an_ignored_file_in_the_way_is_not_overwritten() {
        let r = repos();
        write(&r.runner, ".git/info/exclude", "secret.env\n");
        write(&r.runner, "secret.env", "mine\n");
        let wanted = pushed(&r, "secret.env", "theirs\n");
        assert_eq!(refused(&r.runner, "main", &wanted).0, "checkout_failed");
        assert_eq!(
            std::fs::read_to_string(r.runner.join("secret.env")).expect("kept"),
            "mine\n"
        );
    }

    #[test]
    fn a_git_that_cannot_run_is_reported_as_it_said() {
        let r = repos();
        assert!(r.origin.is_dir());
        let result = check_out_exact(
            &Checkout {
                root: &r.runner,
                branch: "main",
                commit: &head(&r.runner),
            },
            |path| std::fs::canonicalize(path).ok(),
            |_| Err(("git_missing".into(), "git is not there".into())),
            |_| {},
        );
        assert_eq!(result.expect_err("refused").0, "git_missing");
    }
}
