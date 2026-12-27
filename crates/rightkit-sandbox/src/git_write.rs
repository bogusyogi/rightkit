//! `git` for changing a repository somebody else may have prepared.
//!
//! Checking files out, applying a patch or staging runs the filters a repository's config names, and
//! an agent that may write in a workspace may write that config. So git runs in the sandbox, where
//! such a program can do no more than the agent already could. For a read that starts no program at
//! all, use `rightkit_child_process::run_git_read`.

use crate::{
    EnvPolicy, NetworkPolicy, ResourceAuthority, Sandbox, SandboxCommand, SandboxOutput,
    SandboxPolicy, SignalScope, UnixSocketPolicy,
};
use rightkit_child_process::{git_program, run_git_read, CaptureOptions};
use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What git needs of the environment. A token or key in it stays out of the sandbox.
const KEPT_ENV: [&str; 22] = [
    "COMSPEC",
    "HOME",
    "HOMEDRIVE",
    "HOMEPATH",
    "LANG",
    "LC_ALL",
    "LOCALAPPDATA",
    "PATH",
    "PATHEXT",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TERM",
    "TMP",
    "TMPDIR",
    "USER",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
    "XDG_CONFIG_HOME",
];

/// The user's own git settings, file by file: `~/.config/git` also holds stored passwords.
#[cfg(target_os = "linux")]
const HOME_SETTINGS: [&str; 4] = [
    ".gitconfig",
    ".config/git/config",
    ".config/git/ignore",
    ".config/git/attributes",
];

std::thread_local! {
    /// The folders of [`Held`], for the thread that makes the grants.
    static HELD: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// While this lives, a grant this thread makes for one of the folders is for that very name: a link
/// put in a folder's place since the name was checked is not followed.
pub(crate) struct Held;

impl Held {
    pub(crate) fn new(folders: &[PathBuf]) -> Self {
        HELD.set(folders.to_vec());
        Self
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        HELD.take();
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn is_held(folder: &Path) -> bool {
    HELD.with_borrow(|held| held.iter().any(|name| name == folder))
}

/// Runs `git <args>` in `folder` so that it, and whatever the repository's config makes it start, can
/// write only in the repository (its top folder, and for a linked worktree the data it shares), has
/// no network and, on Linux and macOS, no local sockets. On macOS `open`, Apple events and launchd job
/// creation are refused; other system services stay reachable.
/// Hooks and the file monitor are off. `input` goes to its standard input.
///
/// Windows: git runs a filter through a shell that cannot start in an app container. `Unsupported`,
/// naming the filter, when the user's own attributes file assigns one, a tracked file is under one,
/// or a file of a branch that `switch`, `checkout` or `merge` names is. Every configured filter is
/// also required, so one met any other way stops git, which can leave the files part written.
///
/// `PermissionDenied`, with the reason in words, when the repository is not the one whose `.git` is
/// nearest above `folder`, or its data lies elsewhere and does not name this folder as its worktree (a
/// planted `.git` file, a submodule): git is then not started, in the sandbox or out of it.
pub fn run_git_write(
    folder: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
) -> io::Result<SandboxOutput> {
    let started = Instant::now();
    let places = granted(folder, timeout)?;
    let git = git_program(folder)?;
    let listed = settings_out_of_reach(folder, timeout)?;
    // Listed on Windows only, so empty elsewhere.
    let filters = filter_names(&listed);
    let top = &places[0];
    let required = required(&filters);
    let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let command = |folder: &Path| {
        let command = SandboxCommand::new(&git);
        let command = if cfg!(windows) {
            command.env("GIT_CONFIG_GLOBAL", nowhere)
        } else {
            command
        };
        command
            .args(["-c", "core.fsmonitor=false", "-c"])
            .arg(format!("core.hooksPath={nowhere}"))
            .args(as_arguments(&listed))
            .cwd(crate::deny_read::strip_verbatim(folder.to_path_buf()))
            .env("GIT_TERMINAL_PROMPT", "0")
    };
    let policy = policy(&places, &git);
    #[cfg(target_os = "linux")]
    let policy = users_config(folder, timeout)?
        .into_iter()
        .filter(|file| file.is_file())
        .fold(policy, |policy, file| policy.allow_read(file));
    let _held = Held::new(&places);
    let left = || timeout.saturating_sub(started.elapsed());
    refuse_filtered(top, args, &filters, timeout, |tree, paths| {
        let asked = command(top)
            .args(["check-attr", "-z", "--stdin"])
            .args(tree.map(|tree| format!("--source={tree}")))
            .args(["filter"]);
        finished(&policy, asked, Some(paths), left(), PATHS_CAP)
    })?;
    finished(
        &policy,
        command(folder).args(required).args(args),
        input,
        left(),
        crate::spawn::DEFAULT_OUTPUT_CAP,
    )
}

/// Room for the file names of a large repository and what is said of each.
const PATHS_CAP: usize = 128 * 1024 * 1024;

/// Runs `command` under `policy` with `input` on its standard input, to the end.
fn finished(
    policy: &SandboxPolicy,
    command: SandboxCommand,
    input: Option<&[u8]>,
    timeout: Duration,
    cap: usize,
) -> io::Result<SandboxOutput> {
    let started = Instant::now();
    let sandbox = Sandbox::new(ResourceAuthority::unlimited());
    let mut child = match input {
        Some(_) => sandbox.spawn_piped(policy, command),
        None => sandbox.spawn(policy, command),
    }
    .map_err(crate::confine::to_io)?;
    // Beside the reads below, so that neither side waits for a full pipe.
    let writer = input.map(|bytes| {
        let (stdin, bytes) = (child.take_stdin(), bytes.to_vec());
        std::thread::spawn(move || {
            if let Some(mut stdin) = stdin {
                // An error means git already refused the input; its exit status says why.
                let _ = stdin.write_all(&bytes);
            }
        })
    });
    let output = child.wait_with_output_capped(timeout.saturating_sub(started.elapsed()), cap);
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    output
}

/// Windows: an app container cannot read the user's own git settings, and git stops at a settings file it
/// can see and not read, so [`run_git_write`] names no such file. The ones that decide what lands in the
/// files, as `config` lists them.
fn settings_out_of_reach(folder: &Path, timeout: Duration) -> io::Result<Vec<u8>> {
    if !cfg!(windows) {
        return Ok(Vec::new());
    }
    let wanted = r"^(core\.(autocrlf|eol|longpaths|safecrlf|symlinks)|filter\..*)$";
    let options = CaptureOptions::new()
        .stdout_cap(1024 * 1024)
        .stderr_cap(4096)
        .timeout(timeout);
    let output = run_git_read(
        folder,
        ["config", "--get-regexp", "--null", wanted],
        &options,
    )?;
    // Status 1: none is set.
    if output.timed_out || output.stdout.truncated || !matches!(output.status.code(), Some(0 | 1)) {
        return Err(listing_failed("its config", &output.stderr.bytes));
    }
    Ok(output.stdout.bytes)
}

/// Windows: git runs a filter through its MSYS shell, which cannot start in an app container, and goes
/// on without a filter that is not required: the files would be written unfiltered, with success. Every
/// configured filter is made required, so that one [`refuse_filtered`] did not see stops git instead.
fn required(filters: &BTreeSet<String>) -> Vec<String> {
    filters
        .iter()
        .flat_map(|name| ["-c".to_owned(), format!("filter.{name}.required=true")])
        .collect()
}

/// `Unsupported`, before git writes anything, when a filter would be needed: the user's own attributes
/// file assigns it, a tracked file is under it, or a file of a tree that `switch`, `checkout` or `merge`
/// names is. `attributes` asks `git check-attr` in the sandbox about paths, of the work tree or of a
/// tree (`--source`, git 2.40; an older git leaves that case to the required filters).
fn refuse_filtered(
    top: &Path,
    args: &[&str],
    filters: &BTreeSet<String>,
    timeout: Duration,
    attributes: impl Fn(Option<&str>, &[u8]) -> io::Result<SandboxOutput>,
) -> io::Result<()> {
    if filters.is_empty() {
        return Ok(());
    }
    // The container cannot read the user's own attributes file, so git in it would not see the filter.
    let own = users_attributes(top, timeout)?;
    if let Some(name) = own.and_then(|text| assigned(&text, filters)) {
        return Err(filtered(name));
    }
    let options = CaptureOptions::new()
        .stdout_cap(PATHS_CAP / 4)
        .stderr_cap(4096)
        .timeout(timeout);
    let listed = |asked: &[&str]| -> io::Result<Vec<u8>> {
        let output = run_git_read(top, asked, &options)?;
        if output.timed_out || output.stdout.truncated || !output.status.success() {
            return Err(unlisted(&output.stderr.bytes));
        }
        Ok(output.stdout.bytes)
    };
    // False where git could not answer.
    let checked = |tree: Option<&str>, paths: &[u8]| -> io::Result<bool> {
        let answered = attributes(tree, paths)?;
        if answered.timed_out || answered.truncated {
            return Err(unlisted(&answered.stderr));
        }
        if !answered.status.is_some_and(|status| status.success()) {
            return if tree.is_some() {
                Ok(false)
            } else {
                Err(unlisted(&answered.stderr))
            };
        }
        // Each answer is the path, the attribute and its value, each ended by a NUL.
        let fields: Vec<&[u8]> = answered.stdout.split(|byte| *byte == 0).collect();
        for [_, _, value] in fields.as_chunks::<3>().0 {
            if let Some(name) = filters.iter().find(|name| name.as_bytes() == *value) {
                return Err(filtered(name));
            }
        }
        Ok(true)
    };
    checked(None, &listed(&["ls-files", "-z"])?)?;
    if !matches!(args.first(), Some(&("switch" | "checkout" | "merge"))) {
        return Ok(());
    }
    // A word that names no tree (a new branch, a path) asks nothing.
    for word in args[1..].iter().filter(|word| !word.starts_with("--")) {
        let word = if *word == "-" { "@{-1}" } else { *word };
        for tree in trees_named(top, word, &options)? {
            let asked = [
                "ls-tree",
                "-r",
                "-z",
                "--name-only",
                "--full-tree",
                tree.as_str(),
            ];
            checked(Some(&tree), &listed(&asked)?)?;
        }
    }
    Ok(())
}

/// What `word` may stand for: what it names, or, for a branch not made yet, the remote branches of
/// that name.
fn trees_named(top: &Path, word: &str, options: &CaptureOptions) -> io::Result<Vec<String>> {
    let tree = format!("{word}^{{tree}}");
    let asked = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        tree.as_str(),
    ];
    let mut named = run_git_read(top, asked, options)?;
    if !named.status.success() {
        let remote = format!("refs/remotes/*/{word}");
        let asked = ["for-each-ref", "--format=%(objectname)", remote.as_str()];
        named = run_git_read(top, asked, options)?;
    }
    if named.timed_out {
        return Err(io::ErrorKind::TimedOut.into());
    }
    if !named.status.success() {
        return Ok(Vec::new());
    }
    let said = String::from_utf8_lossy(&named.stdout.bytes);
    Ok(said.lines().map(str::to_owned).collect())
}

/// The user's own attributes file, if there is one.
fn users_attributes(top: &Path, timeout: Duration) -> io::Result<Option<String>> {
    let options = CaptureOptions::new()
        .stdout_cap(4096)
        .stderr_cap(4096)
        .timeout(timeout);
    let asked = ["config", "--get", "--path", "core.attributesFile"];
    let set = run_git_read(top, asked, &options)?;
    let file = match set.status.code() {
        Some(0) => {
            let said = String::from_utf8_lossy(&set.stdout.bytes);
            PathBuf::from(said.trim_end_matches(['\r', '\n']))
        }
        // Not set: git reads the one in the user's config folder.
        Some(1) => {
            let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
            let folder = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| home().map(|home| PathBuf::from(home).join(".config")));
            match folder {
                Some(folder) => folder.join("git").join("attributes"),
                None => return Ok(None),
            }
        }
        _ => return Err(unlisted(&set.stderr.bytes)),
    };
    match std::fs::read(top.join(file)) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The first of `filters` that a line of an attributes file assigns.
fn assigned<'a>(attributes: &str, filters: &'a BTreeSet<String>) -> Option<&'a String> {
    attributes
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(str::split_whitespace)
        .filter_map(|word| word.strip_prefix("filter="))
        .find_map(|name| filters.get(name))
}

fn filtered(filter: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "git cannot change this repository on Windows: its files use the filter {filter}, which \
             git runs through a shell that cannot start in the sandbox"
        ),
    )
}

fn unlisted(said: &[u8]) -> io::Error {
    listing_failed("the files a filter may cover", said)
}

fn listing_failed(what: &str, said: &[u8]) -> io::Error {
    io::Error::other(listing_message(what, said))
}

/// git's own words, except where they mislead: inside the sandbox the drive a folder is on can
/// refuse to name itself, and git reports that as a working folder it cannot read.
fn listing_message(what: &str, said: &[u8]) -> String {
    let said = String::from_utf8_lossy(said);
    let why = said.trim();
    if cfg!(windows) && why.contains("Unable to read current working directory") {
        return format!(
            "git could not list {what}: Windows did not let the sandboxed git resolve the drive \
             this folder is on ({why})"
        );
    }
    format!("git could not list {what}: {why}")
}

/// The filters `listed` gives a command to: each setting as the key, a line feed and the value, ended
/// by a NUL.
fn filter_names(listed: &[u8]) -> BTreeSet<String> {
    listed
        .split(|byte| *byte == 0)
        .filter_map(|setting| {
            let setting = String::from_utf8_lossy(setting);
            let (key, value) = setting.split_once('\n')?;
            let (name, what) = key.strip_prefix("filter.")?.rsplit_once('.')?;
            if value.is_empty() || !matches!(what, "clean" | "smudge" | "process") {
                return None;
            }
            Some(name.to_owned())
        })
        .collect()
}

/// `listed`: each setting as the key, a line feed and the value, or the key alone, ended by a NUL.
fn as_arguments(listed: &[u8]) -> Vec<String> {
    listed
        .split(|byte| *byte == 0)
        .filter(|setting| !setting.is_empty())
        .flat_map(|setting| {
            let setting = String::from_utf8_lossy(setting);
            ["-c".to_owned(), setting.replacen('\n', "=", 1)]
        })
        .collect()
}

fn policy(places: &[PathBuf], git: &Path) -> SandboxPolicy {
    let policy = places
        .iter()
        .fold(SandboxPolicy::new(), |policy, place| {
            policy.allow_write(place)
        })
        .network(NetworkPolicy::Deny)
        // Neither a local socket (D-Bus, Docker) nor a signal leads out.
        .unix_sockets(UnixSocketPolicy::Deny)
        .signal_scope(SignalScope::Own)
        .env(EnvPolicy {
            keep: KEPT_ENV.map(str::to_owned).to_vec(),
            ..EnvPolicy::default()
        });
    #[cfg(target_os = "macos")]
    let policy = {
        let _ = git;
        policy.mode(crate::ConfinementMode::WriteOnly)
    };
    #[cfg(not(target_os = "macos"))]
    let policy = match git.parent().and_then(Path::parent) {
        // git starts helpers that lie beside it. The system folders are open already.
        Some(place) if !in_system_folder(place) => policy.allow_exec(place),
        _ => policy,
    };
    #[cfg(target_os = "linux")]
    let policy = {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let xdg = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|place| place.is_absolute());
        let settings = home
            .iter()
            .flat_map(|home| HOME_SETTINGS.map(|file| home.join(file)))
            .chain(
                xdg.iter()
                    .flat_map(|xdg| ["git/ignore", "git/attributes"].map(|file| xdg.join(file))),
            )
            .filter(|file| file.is_file());
        settings
            .fold(policy, |policy, file| policy.allow_read(file))
            .allow_write("/dev/null")
            .seccomp(crate::SeccompMode::NetworkOnly)
    };
    policy
}

/// Linux: the files of the user's and the system's config, included ones too, since git stops on one
/// it may not read.
#[cfg(target_os = "linux")]
fn users_config(folder: &Path, timeout: Duration) -> io::Result<Vec<PathBuf>> {
    let options = CaptureOptions::new()
        .stdout_cap(1024 * 1024)
        .stderr_cap(4096)
        .timeout(timeout);
    let asked = [
        "config",
        "--get-regexp",
        "--null",
        "--show-scope",
        "--show-origin",
        ".",
    ];
    let output = run_git_read(folder, asked, &options)?;
    // Status 1: nothing is set.
    if output.timed_out || output.stdout.truncated || !matches!(output.status.code(), Some(0 | 1)) {
        return Err(listing_failed("its config", &output.stderr.bytes));
    }
    Ok(users_files(&output.stdout.bytes))
}

/// `listed`: the scope, the origin and the text of each setting, each ended by a NUL. A file only the
/// repository's config includes is left out: an agent writes that config and could name any file.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn users_files(listed: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut fields = listed.split(|byte| *byte == 0);
    let mut files = std::collections::BTreeSet::new();
    while let (Some(scope), Some(origin), Some(_)) = (fields.next(), fields.next(), fields.next()) {
        if let (b"global" | b"system", Some(file)) = (scope, origin.strip_prefix(b"file:")) {
            let file = Path::new(std::ffi::OsStr::from_bytes(file));
            if file.is_absolute() {
                files.insert(file.to_path_buf());
            }
        }
    }
    files.into_iter().collect()
}

#[cfg(not(target_os = "macos"))]
fn in_system_folder(place: &Path) -> bool {
    if cfg!(windows) {
        // Every app container may read and start what is installed there.
        ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .iter()
            .filter_map(std::env::var_os)
            .any(|folder| place.starts_with(folder))
    } else {
        ["/usr", "/bin"].iter().any(|open| place.starts_with(open))
    }
}

/// The folders git may write in for `folder`: the repository's top folder and, for a linked worktree,
/// the data it shares. An agent can write a `.git` file or `core.worktree` that names any other folder,
/// so what git says counts only if the place it names agrees.
fn granted(folder: &Path, timeout: Duration) -> io::Result<Vec<PathBuf>> {
    let options = CaptureOptions::new()
        .stdout_cap(64 * 1024)
        .stderr_cap(4096)
        .timeout(timeout);
    let asked = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-common-dir",
        "--git-dir",
    ];
    let output = run_git_read(folder, asked, &options)?;
    if output.timed_out {
        return Err(io::ErrorKind::TimedOut.into());
    }
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr.bytes);
        return Err(io::Error::other(said.trim().to_owned()));
    }
    // The repository of `folder` is the one whose `.git` is nearest above it, whatever its config says.
    let folder_in_full = folder.canonicalize()?;
    let nearest = folder_in_full
        .ancestors()
        .find(|above| above.join(".git").symlink_metadata().is_ok());
    let said = String::from_utf8_lossy(&output.stdout.bytes);
    let places = said
        .lines()
        .map(|place| Path::new(place).canonicalize())
        .collect::<io::Result<Vec<PathBuf>>>()?;
    if let [top, common, data] = places.as_slice() {
        if nearest == Some(top.as_path()) {
            if common == data && *data == top.join(".git") {
                return Ok(vec![top.clone()]);
            }
            if is_linked(top, common, data) {
                return Ok(vec![top.clone(), common.clone()]);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "git cannot change {}: its repository data is in {}, which does not name this folder as one of its worktrees",
            folder.display(),
            said.lines().nth(1).unwrap_or("another folder")
        ),
    ))
}

/// Whether the repository at `common` itself lists `top` as the worktree of `data`.
fn is_linked(top: &Path, common: &Path, data: &Path) -> bool {
    data.parent() == Some(common.join("worktrees").as_path())
        && std::fs::read_to_string(data.join("gitdir"))
            .and_then(|named| data.join(named.trim()).canonicalize())
            .is_ok_and(|named| named == top.join(".git"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    /// Not the temporary folder: the macOS sandbox lets every command write there. On Windows the
    /// user's profile, which the sandbox does not open by itself and which is on the system drive,
    /// the only drive git can be written with on.
    fn scratch() -> tempfile::TempDir {
        let base = if cfg!(windows) {
            PathBuf::from(std::env::var_os("USERPROFILE").expect("a user profile"))
        } else {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        };
        tempfile::tempdir_in(base).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_write_on_another_drive_is_done_wholly_or_refused_and_changes_nothing() {
        let drive = |path: &Path| {
            path.components()
                .next()
                .map(|first| first.as_os_str().to_ascii_uppercase())
        };
        let system = std::env::var_os("SystemDrive").unwrap_or_else(|| "C:".into());
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        if drive(here) == drive(&PathBuf::from(system)) {
            eprintln!(
                "not run: this checkout is on the system drive, so there is no other drive to try"
            );
            return;
        }
        let dir = tempfile::tempdir_in(here).unwrap();
        let repo = dir.path().join("repo");
        repository(&repo);
        std::fs::write(repo.join("a.txt"), "changed\n").unwrap();
        std::fs::write(repo.join("new.txt"), "new\n").unwrap();
        let state = || {
            ["a.txt", "new.txt", ".git/index", ".git/HEAD"]
                .map(|file| std::fs::read(repo.join(file)).unwrap())
        };
        let before = state();
        // Whether the sandboxed git can resolve this drive is the machine's: rights the container
        // already holds there. Either way the write is never half done.
        match run_git_write(&repo, &["add", "-A"], None, MINUTE) {
            Ok(done) => {
                assert!(
                    done.status.is_some_and(|status| status.success()),
                    "{}",
                    said(&done)
                );
                let staged = rightkit_child_process::command_std("git")
                    .args(["diff", "--cached", "--name-only"])
                    .current_dir(&repo)
                    .output()
                    .expect("git runs");
                assert_eq!(String::from_utf8_lossy(&staged.stdout), "a.txt\nnew.txt\n");
            }
            Err(refused) => {
                assert_eq!(refused.kind(), io::ErrorKind::Other, "{refused}");
                assert!(
                    refused
                        .to_string()
                        .contains("resolve the drive this folder is on"),
                    "{refused}"
                );
                assert_eq!(state(), before);
            }
        }
    }

    fn git(folder: &Path, args: &[&str]) {
        let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let done = rightkit_child_process::command_std("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", nowhere)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(folder)
            .output()
            .expect("git runs");
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "git {args:?}: {said}");
    }

    /// Two branches that differ in `a.txt`; `main` is checked out.
    fn repository(folder: &Path) {
        std::fs::create_dir(folder).unwrap();
        git(folder, &["init", "--quiet"]);
        git(folder, &["config", "core.autocrlf", "false"]);
        std::fs::write(folder.join(".gitattributes"), "*.txt filter=trap\n").unwrap();
        for (branch, text) in [("side", "side\n"), ("main", "main\n")] {
            git(folder, &["checkout", "--quiet", "-B", branch]);
            std::fs::write(folder.join("a.txt"), text).unwrap();
            git(folder, &["add", "."]);
            git(folder, &["commit", "--quiet", "-m", branch]);
        }
    }

    fn said(output: &SandboxOutput) -> String {
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    #[test]
    fn a_program_the_repository_names_cannot_leave_the_workspace() {
        #[cfg(target_os = "linux")]
        if !crate::is_landlock_available() {
            return;
        }
        let dir = scratch();
        let repo = dir.path().join("repo");
        repository(&repo);
        let outside = dir.path().join("outside");
        let shown = outside.to_string_lossy().replace('\\', "/");
        git(
            &repo,
            &[
                "config",
                "filter.trap.smudge",
                &format!("touch '{shown}'; touch inside; cat"),
            ],
        );
        let switched = run_git_write(&repo, &["switch", "side"], None, MINUTE);
        if cfg!(windows) {
            // The filter cannot start in an app container: refused before git does anything.
            let refused = switched.unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::Unsupported, "{refused}");
            assert!(refused.to_string().contains("filter trap"), "{refused}");
            assert_eq!(
                std::fs::read_to_string(repo.join("a.txt")).unwrap(),
                "main\n"
            );
            assert!(!repo.join("inside").exists(), "the filter ran");
            assert!(!outside.exists(), "the filter left the sandbox");
            return;
        }
        let output = switched.unwrap();
        assert!(
            output.status.is_some_and(|status| status.success()),
            "{}",
            said(&output)
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "side\n"
        );
        assert!(
            repo.join("inside").exists(),
            "the filter did not run: {}",
            said(&output)
        );
        assert!(!outside.exists(), "the filter left the sandbox");
    }

    #[test]
    fn a_filter_is_one_the_config_gives_a_command() {
        let listed = b"filter.lfs.clean\ngit-lfs clean -- %f\0filter.lfs.smudge\ngit-lfs smudge -- %f\0\
            filter.a.b.process\nx\0filter.off.clean\n\0filter.bare.clean\0filter.lfs.required\ntrue\0";
        assert_eq!(
            filter_names(listed).into_iter().collect::<Vec<_>>(),
            ["a.b", "lfs"]
        );
    }

    /// `main` marks `*.dat` for a filter and holds no such file; `side` adds one.
    #[cfg(windows)]
    fn filtered_on_side_only(repo: &Path) {
        std::fs::create_dir(repo).unwrap();
        git(repo, &["init", "--quiet"]);
        git(repo, &["config", "core.autocrlf", "false"]);
        git(repo, &["checkout", "--quiet", "-B", "main"]);
        std::fs::write(repo.join(".gitattributes"), "*.dat filter=trap\n").unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "--quiet", "-m", "main"]);
        git(repo, &["checkout", "--quiet", "-b", "side"]);
        std::fs::write(repo.join("x.dat"), "stored\n").unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "--quiet", "-m", "side"]);
        git(repo, &["checkout", "--quiet", "main"]);
        git(repo, &["config", "filter.trap.smudge", "cat; cat"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_switch_to_a_branch_with_filtered_files_is_refused_before_it_starts() {
        let dir = scratch();
        let repo = dir.path().join("repo");
        filtered_on_side_only(&repo);
        let refused = run_git_write(&repo, &["switch", "--", "side"], None, MINUTE).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::Unsupported, "{refused}");
        assert!(refused.to_string().contains("filter trap"), "{refused}");
        assert!(!repo.join("x.dat").exists());
        assert_eq!(
            std::fs::read_to_string(repo.join(".git").join("HEAD")).unwrap(),
            "ref: refs/heads/main\n"
        );
    }

    #[test]
    fn an_attributes_file_assigns_a_filter_by_its_whole_name() {
        let filters = BTreeSet::from(["a.b".to_owned(), "lfs".to_owned()]);
        assert_eq!(
            assigned("*.bin -text filter=lfs\n", &filters).unwrap(),
            "lfs"
        );
        assert_eq!(assigned("*.x filter=a.b", &filters).unwrap(), "a.b");
        assert_eq!(
            assigned("# *.bin filter=lfs\n*.c filter=lfsx -filter", &filters),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_configured_filter_that_no_file_uses_blocks_nothing() {
        let dir = scratch();
        let repo = dir.path().join("repo");
        repository(&repo);
        git(&repo, &["config", "filter.a.b.smudge", "cat"]);
        let output = run_git_write(&repo, &["switch", "side"], None, MINUTE).unwrap();
        assert!(
            output.status.is_some_and(|status| status.success()),
            "{}",
            said(&output)
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_filter_met_any_other_way_stops_git_before_it_writes_unfiltered() {
        let dir = scratch();
        let repo = dir.path().join("repo");
        filtered_on_side_only(&repo);
        let output = run_git_write(&repo, &["reset", "--hard", "side"], None, MINUTE).unwrap();
        assert!(!output.status.is_some_and(|status| status.success()));
        assert!(said(&output).contains("trap"), "{}", said(&output));
        assert!(!repo.join("x.dat").exists(), "written unfiltered");
    }

    #[test]
    fn a_setting_without_a_value_stays_without_one() {
        assert_eq!(
            as_arguments(b"core.autocrlf\nfalse\0core.symlinks\0filter.x.clean\na\nb\0"),
            [
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.symlinks",
                "-c",
                "filter.x.clean=a\nb"
            ]
        );
    }

    #[test]
    fn a_patch_reaches_git_on_its_input() {
        #[cfg(target_os = "linux")]
        if !crate::is_landlock_available() {
            return;
        }
        let dir = scratch();
        let repo = dir.path().join("repo");
        repository(&repo);
        let patch = b"--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-main\n+patched\n";
        let output = run_git_write(&repo, &["apply", "-"], Some(patch), MINUTE).unwrap();
        assert!(
            output.status.is_some_and(|status| status.success()),
            "{}",
            said(&output)
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "patched\n"
        );
    }

    #[test]
    fn a_linked_worktree_counts_when_its_repository_names_it() {
        let dir = scratch();
        let repo = dir.path().join("repo");
        repository(&repo);
        let linked = dir.path().join("linked");
        let target = linked.to_string_lossy().into_owned();
        git(&repo, &["worktree", "add", "--quiet", &target, "side"]);
        let (top, data) = (
            linked.canonicalize().unwrap(),
            repo.join(".git").canonicalize().unwrap(),
        );
        assert_eq!(granted(&linked, MINUTE).unwrap(), [top, data]);

        // The same `.git` file in a folder of the agent's.
        let planted = dir.path().join("planted");
        std::fs::create_dir(&planted).unwrap();
        std::fs::copy(linked.join(".git"), planted.join(".git")).unwrap();
        refused(&planted);
    }

    #[test]
    fn a_repository_that_claims_another_folder_is_refused() {
        let dir = scratch();
        let repo = dir.path().join("repo");
        repository(&repo);
        std::fs::create_dir(repo.join("sub")).unwrap();
        let top = repo.canonicalize().unwrap();
        assert_eq!(granted(&repo.join("sub"), MINUTE).unwrap(), [top]);

        let above = dir.path().to_string_lossy().into_owned();
        git(&repo, &["config", "core.worktree", &above]);
        refused(&repo);

        // Worktree data of the agent's own that shares somebody else's repository.
        let other = dir.path().join("other");
        repository(&other);
        let mine = dir.path().join("mine");
        let data = mine.join("worktrees").join("x");
        std::fs::create_dir_all(&data).unwrap();
        let text = |path: &Path| path.to_string_lossy().into_owned();
        std::fs::write(mine.join(".git"), format!("gitdir: {}\n", text(&data))).unwrap();
        std::fs::write(data.join("gitdir"), text(&mine.join(".git"))).unwrap();
        std::fs::write(data.join("commondir"), text(&other.join(".git"))).unwrap();
        std::fs::write(data.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        refused(&mine);

        // A folder inside a repository, with worktree data of its own that claims the repository
        // above: every path git names then agrees with every other.
        let parent = dir.path().join("parent");
        repository(&parent);
        let project = parent.join("project");
        std::fs::create_dir(&project).unwrap();
        git(&project, &["init", "--quiet", "--bare", "store"]);
        for (name, value) in [
            ("core.bare", "false"),
            ("extensions.worktreeConfig", "true"),
        ] {
            git(&project, &["--git-dir=store", "config", name, value]);
        }
        let data = project.join("store").join("worktrees").join("x");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(project.join(".git"), "gitdir: store/worktrees/x\n").unwrap();
        std::fs::write(data.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(data.join("commondir"), "../..\n").unwrap();
        std::fs::write(data.join("gitdir"), text(&parent.join(".git"))).unwrap();
        let claimed = text(&parent).replace('\\', "/");
        std::fs::write(
            data.join("config.worktree"),
            format!("[core]\n\tworktree = \"{claimed}\"\n"),
        )
        .unwrap();
        refused(&project);
    }

    #[test]
    fn neither_a_local_socket_nor_a_signal_leads_out() {
        let policy = policy(&[], Path::new("/usr/bin/git"));
        assert_eq!(policy.unix_sockets, UnixSocketPolicy::Deny);
        assert_eq!(policy.signal_scope, SignalScope::Own);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_became_a_link_after_the_check_is_not_granted() {
        #[cfg(target_os = "linux")]
        if !crate::is_landlock_available() {
            return;
        }
        let dir = scratch();
        let root = dir.path().canonicalize().unwrap();
        let (place, elsewhere) = (root.join("place"), root.join("elsewhere"));
        std::fs::create_dir(&elsewhere).unwrap();
        // It was a folder when its name was checked.
        std::os::unix::fs::symlink(&elsewhere, &place).unwrap();
        let places = [place.clone()];
        let _held = Held::new(&places);
        let command = SandboxCommand::new("/bin/sh")
            .args(["-c", "touch \"$1/file\"", "sh"])
            .arg(&place);
        let sandbox = Sandbox::new(ResourceAuthority::unlimited());
        // Refused at the launch or at the write.
        if let Ok(child) = sandbox.spawn(&policy(&places, Path::new("/usr/bin/git")), command) {
            let _ = child.wait_with_output(MINUTE);
        }
        assert!(!elsewhere.join("file").exists());
    }

    #[cfg(unix)]
    #[test]
    fn only_the_users_own_config_files_are_opened() {
        let listed = b"system\0file:/etc/gitconfig\0a.b\nc\0global\0file:/home/u/extra\0a.b\nc\0\
            global\0file:/home/u/extra\0d.e\0local\0file:/home/u/.ssh/key\0a.b\nc\0\
            command\0command line:\0a.b\nc\0";
        assert_eq!(
            users_files(listed),
            [
                PathBuf::from("/etc/gitconfig"),
                PathBuf::from("/home/u/extra")
            ]
        );
    }

    fn refused(folder: &Path) {
        let error = run_git_write(folder, &["add", "-A"], None, MINUTE)
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(error.to_string().contains("git cannot change"), "{error}");
    }
}

#[cfg(test)]
mod listing_message_tests {
    use super::listing_message;

    #[test]
    fn git_s_words_are_kept_and_the_drive_is_named_on_windows() {
        let said = b"fatal: Unable to read current working directory: Permission denied\n";
        let message = listing_message("its config", said);
        assert!(message.contains("Permission denied"), "{message}");
        assert_eq!(
            message.contains("resolve the drive"),
            cfg!(windows),
            "{message}"
        );
    }
}
