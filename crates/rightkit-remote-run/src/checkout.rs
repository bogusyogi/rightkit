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
