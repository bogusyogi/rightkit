//! `git` for reading a repository somebody else may have prepared.
//!
//! A repository's own config names programs that ordinary reads start: `core.fsmonitor`, `diff.external`,
//! a `textconv`, a clean filter, `gpg.program`, the transport of a partial clone. An agent that may write
//! in a workspace may write that config, so a read outside the sandbox would run its program with the
//! user's rights. [`run_git_read`] takes reading commands only and leaves git no process to start
//! ([`export_tree`] does the same for the files of a commit):
//!
//! - Unix: the process limit of the child is zero, so its `fork` fails whatever the config says, also
//!   when it changes during the run. Linux does not hold root to that limit.
//! - Windows: git runs in a job with room for one process (a console host is not counted), so a
//!   program it tries to start is refused. A launcher such as `cmd\git.exe` or a shim would need the
//!   room itself, so the git behind it is run.
//! - Everywhere: the settings that name a program are turned off, so a read that would have used one
//!   goes on without it instead of failing.
//!
//! The user's own config still counts (`safe.directory`, `core.autocrlf`, `core.excludesFile`). Clean
//! filters do not run, so a file of a filter such as Git LFS counts as modified when its time stamp
//! differs from the index, even if its content is the same.
//!
//! A command that writes (`switch`, `apply`, `worktree add`, `fetch`) belongs in the sandbox.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::{run_command_capture, CaptureOptions, OwnedCommand, RunOutput};

/// The user's own choices about git, from the environment this process was started with. Every other
/// `GIT_*` variable (`GIT_DIR`, `GIT_CONFIG_PARAMETERS`, `GIT_EXTERNAL_DIFF`, `GIT_SSH_COMMAND` and
/// the like) is left out.
const KEPT_ENV: [&str; 5] = [
    "GIT_CEILING_DIRECTORIES",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_SYSTEM",
    "GIT_EXEC_PATH",
];

/// Longest wait for the list of configured filters when the caller set no deadline.
const CONFIG_DEADLINE: Duration = Duration::from_secs(30);
const CONFIG_CAP: usize = 4 * 1024 * 1024;

/// What a reading command needs besides the settings all of them get.
#[derive(Clone, Copy, PartialEq)]
enum Reads {
    /// Refs, config and objects by name.
    Data,
    /// Shows content, which a `textconv` or an external diff can turn into something else.
    Content,
    /// Compares the working tree with the index: clean filters and submodules.
    Tree,
    /// Both.
    TreeContent,
}

/// Whether a word of `git grep` is `-O` / `--open-files-in-pager`, alone, shortened or in a cluster.
fn opens_pager(arg: &str) -> bool {
    if arg.starts_with("--") {
        let name = arg.split('=').next().unwrap_or(arg);
        return name.starts_with("--op") && "--open-files-in-pager".starts_with(name);
    }
    // The rest of a cluster after one of these letters is its value.
    arg.strip_prefix('-').is_some_and(|cluster| {
        cluster
            .chars()
            .take_while(|letter| !"efABCm".contains(*letter))
            .any(|letter| letter == 'O')
    })
}

fn kind(args: &[OsString]) -> Option<Reads> {
    let word = |at: usize| args.get(at).and_then(|arg| arg.to_str());
    let options = || {
        args.iter()
            .skip(1)
            .map(|arg| arg.to_string_lossy())
            .take_while(|arg| arg != "--")
    };
    // `--output=<file>` of the diff family, also shortened. `--output-indicator-*` is unused here.
    if options().any(|arg| arg.starts_with("--ou")) {
        return None;
    }
    // `git grep -O<program>` starts the program its caller names. Every word is looked at, so one that
    // is a value to git is refused too.
    if word(0)? == "grep"
        && args
            .iter()
            .skip(1)
            .any(|arg| opens_pager(&arg.to_string_lossy()))
    {
        return None;
    }
    match word(0)? {
        "cat-file" | "for-each-ref" | "grep" | "ls-tree" | "merge-base" | "rev-list"
        | "rev-parse" | "show-ref" => Some(Reads::Data),
        "diff-tree" | "log" | "show" => Some(Reads::Content),
        "ls-files" | "status" => Some(Reads::Tree),
        "diff" | "diff-files" | "diff-index" => Some(Reads::TreeContent),
        "config" if matches!(word(1), Some("--get" | "--get-all" | "--get-regexp")) => {
            Some(Reads::Data)
        }
        "remote" if word(1) == Some("get-url") => Some(Reads::Data),
        "worktree" if word(1) == Some("list") => Some(Reads::Data),
        // With a second name, or `--delete`, it writes.
        "symbolic-ref"
            if options().filter(|arg| !arg.starts_with('-')).count() == 1
                && !options().any(|arg| arg.starts_with("-d") || arg.starts_with("--d")) =>
        {
            Some(Reads::Data)
        }
        _ => None,
    }
}

/// Runs `git <args>` in `folder`, a reading command, so that it can start no other program.
///
/// `args` begins with the command (`status`, `diff`, `log`, …); `InvalidInput` for one that is not known
/// to only read. `NotFound` when there is no git outside the repository. The deadline of `options` covers
/// the whole call. Otherwise as [`run_command_capture`]: a non-zero exit is an `Ok`.
pub fn run_git_read<I, S>(folder: &Path, args: I, options: &CaptureOptions) -> io::Result<RunOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_git_read_with_stdin(folder, args, None, options)
}

/// [`run_git_read`] with `input` on standard input (`grep -f -`, `cat-file --batch`).
pub fn run_git_read_with_stdin<I, S>(
    folder: &Path,
    args: I,
    input: Option<&[u8]>,
    options: &CaptureOptions,
) -> io::Result<RunOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let started = Instant::now();
    let args: Vec<OsString> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_os_string())
        .collect();
    let reads = kind(&args).ok_or_else(|| {
        let name = args.first().cloned().unwrap_or_default();
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("git {} is not only reading", name.to_string_lossy()),
        )
    })?;
    let folder = plain(folder);
    let git = git_program(&folder)?;
    let limit = options.timeout.unwrap_or(CONFIG_DEADLINE);
    // `diff` alone writes back: the plumbing forms do not refresh.
    let index = if args[0] == "diff" {
        scratch_index(&git, &folder, limit)?
    } else {
        None
    };
    let (mut command, _job) = bound(&git, &folder)?;
    if matches!(reads, Reads::Tree | Reads::TreeContent) {
        for setting in filters_off(&git, &folder, limit)? {
            command.command_mut().arg("-c").arg(setting);
        }
    }
    let inner = command.command_mut();
    if let Some(index) = &index {
        inner.env("GIT_INDEX_FILE", &index.0);
    }
    inner.arg(&args[0]);
    if matches!(reads, Reads::Content | Reads::TreeContent) {
        inner.args(["--no-ext-diff", "--no-textconv"]);
    }
    // `dirty`: a submodule counts by its commit; looking into it takes a second git. The option, since
    // the repository's `submodule.<name>.ignore` overrides the setting.
    if reads == Reads::TreeContent || args[0] == "status" {
        inner.arg("--ignore-submodules=dirty");
    }
    inner.args(&args[1..]);
    let mut options = options.clone();
    options.timeout = options
        .timeout
        .map(|limit| limit.saturating_sub(started.elapsed()));
    run_command_capture(command, input, &options)
}

/// Writes the files of `treeish` into the empty folder `into`, as they are in the repository at
/// `folder`: no smudge filter runs, so a Git LFS file is its pointer. Nothing is written to the
/// repository, which `git worktree add` does. `index` is a path for a scratch file that does not exist
/// yet, outside `into`; the caller removes it. The deadline of `options` covers the whole call.
pub fn export_tree(
    folder: &Path,
    treeish: &str,
    into: &Path,
    index: &Path,
    options: &CaptureOptions,
) -> io::Result<RunOutput> {
    let started = Instant::now();
    if treeish.is_empty() || treeish.starts_with('-') || treeish.chars().any(char::is_control) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a tree-ish",
        ));
    }
    let folder = plain(folder);
    let git = git_program(&folder)?;
    let filters = filters_off(&git, &folder, options.timeout.unwrap_or(CONFIG_DEADLINE))?;
    // Git appends the paths to the prefix as text.
    let mut prefix = OsString::from("--prefix=");
    prefix.push(plain(into));
    prefix.push("/");
    let steps: [Vec<OsString>; 2] = [
        vec!["read-tree".into(), treeish.into()],
        vec!["checkout-index".into(), "--all".into(), prefix],
    ];
    let mut last = None;
    for step in steps {
        let (mut command, _job) = bound(&git, &folder)?;
        let inner = command.command_mut();
        for setting in &filters {
            inner.arg("-c").arg(setting);
        }
        inner.args(step).env("GIT_INDEX_FILE", plain(index));
        let mut options = options.clone();
        options.timeout = options
            .timeout
            .map(|limit| limit.saturating_sub(started.elapsed()));
        let output = run_command_capture(command, None, &options)?;
        let done = output.status.success() && !output.timed_out;
        last = Some(output);
        if !done {
            break;
        }
    }
    last.ok_or_else(|| io::Error::other("git was not started"))
}

/// The git a read or a sandboxed write in `folder` runs: the first of `PATH` that the repository did
/// not bring along itself. `NotFound` when there is none.
pub fn git_program(folder: &Path) -> io::Result<PathBuf> {
    find_git(&plain(folder), std::env::var_os("PATH").as_deref())
        .and_then(behind_launcher)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "there is no git outside the repository",
            )
        })
}

/// Settings that turn off each configured filter.
fn filters_off(git: &Path, folder: &Path, limit: Duration) -> io::Result<Vec<String>> {
    let (mut command, _job) = bound(git, folder)?;
    command
        .command_mut()
        .args(["config", "--null", "--name-only", "--list"]);
    let options = CaptureOptions::new()
        .stdout_cap(CONFIG_CAP)
        .stderr_cap(4096)
        .timeout(limit);
    let output = run_command_capture(command, None, &options)?;
    if output.timed_out {
        return Err(io::ErrorKind::TimedOut.into());
    }
    if !output.status.success() || output.stdout.truncated {
        return Err(io::Error::other(format!(
            "git could not list its config: {}",
            String::from_utf8_lossy(&output.stderr.bytes).trim()
        )));
    }
    filter_settings(&output.stdout.bytes)
}

/// `names`: the keys of a config, each ended by a NUL.
fn filter_settings(names: &[u8]) -> io::Result<Vec<String>> {
    let mut settings = std::collections::BTreeSet::new();
    for key in names.split(|byte| *byte == 0) {
        if !key
            .get(..7)
            .is_some_and(|section| section.eq_ignore_ascii_case(b"filter."))
        {
            continue;
        }
        let filter = std::str::from_utf8(&key[7..])
            .ok()
            .and_then(|rest| Some(rest.rsplit_once('.')?.0));
        match filter {
            // `-c` splits at the first `=`, so such a name cannot be turned off.
            Some(name) if !name.contains('=') => {
                for off in ["clean=", "smudge=", "process=", "required=false"] {
                    settings.insert(format!("filter.{name}.{off}"));
                }
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the git config names a filter that cannot be turned off",
                ))
            }
        }
    }
    Ok(settings.into_iter().collect())
}

/// A copy of the index for one `git diff`, which writes the index it refreshed back whatever
/// `GIT_OPTIONAL_LOCKS` says, through a planted `.git` file into another repository.
struct ScratchIndex(PathBuf);

impl Drop for ScratchIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        // Left by a git that was stopped.
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}

/// A copy of the index of the repository around `folder`; `None` outside a repository.
fn scratch_index(git: &Path, folder: &Path, limit: Duration) -> io::Result<Option<ScratchIndex>> {
    static COPIES: AtomicU64 = AtomicU64::new(0);
    let (mut command, _job) = bound(git, folder)?;
    command
        .command_mut()
        .args(["rev-parse", "--git-path", "index"]);
    let options = CaptureOptions::new()
        .stdout_cap(64 * 1024)
        .stderr_cap(4096)
        .timeout(limit);
    let output = run_command_capture(command, None, &options)?;
    if output.timed_out {
        return Err(io::ErrorKind::TimedOut.into());
    }
    // `diff --no-index` outside a repository: there is no index to write.
    if !output.status.success() {
        return Ok(None);
    }
    let mut said = output.stdout.bytes.as_slice();
    while let [rest @ .., b'\n' | b'\r'] = said {
        said = rest;
    }
    #[cfg(unix)]
    let said = <OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(said);
    #[cfg(not(unix))]
    let said = OsStr::new(std::str::from_utf8(said).map_err(io::Error::other)?);
    let index = folder.join(said);
    let since_epoch = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    let copy = ScratchIndex(std::env::temp_dir().join(format!(
        "rk-git-index-{}-{}-{}",
        std::process::id(),
        since_epoch.as_nanos(),
        COPIES.fetch_add(1, Ordering::Relaxed)
    )));
    let not_an_index = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the repository's index is not an index file",
        )
    };
    match std::fs::symlink_metadata(&index) {
        // No index yet: git sees an empty one either way.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Some(copy)),
        Err(error) => return Err(error),
        Ok(found) if !found.is_file() => return Err(not_an_index()),
        Ok(_) => {}
    }
    let mut from = std::fs::File::open(&index)?;
    // Whatever stands in the index's place, no other file is copied to the temporary folder.
    let mut magic = [0; 4];
    from.read_exact(&mut magic)?;
    if magic != *b"DIRC" {
        return Err(not_an_index());
    }
    let mut how = std::fs::OpenOptions::new();
    how.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    let mut to = how.open(&copy.0)?;
    to.write_all(&magic)?;
    io::copy(&mut from, &mut to)?;
    // Git compares the content of a file changed no earlier than its index was written: a newer
    // time on the copy would hide such a change.
    to.set_modified(from.metadata()?.modified()?)?;
    Ok(Some(copy))
}

/// Windows: the job that keeps git to one process. Closing it kills what is in it, so the caller
/// holds it until git has ended.
struct Job {
    #[cfg(windows)]
    _handle: crate::WindowsJob,
}

/// `git` in `folder` that can start no program, with the settings every reading command gets.
fn bound(git: &Path, folder: &Path) -> io::Result<(OwnedCommand, Job)> {
    let mut command = OwnedCommand::new(git);
    let inherited = std::env::vars_os().map(|(name, _)| name).filter(|name| {
        let name = name.to_string_lossy();
        name.get(..4)
            .is_some_and(|start| start.eq_ignore_ascii_case("GIT_"))
            && !KEPT_ENV.iter().any(|kept| name.eq_ignore_ascii_case(kept))
    });
    command.env_strip(inherited);
    let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
    command
        .command_mut()
        .current_dir(folder)
        // A read that is stopped at its deadline must not leave `index.lock` behind.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        // An object a partial clone does not have is reported missing, not fetched.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args(["--no-pager", "--no-optional-locks"])
        .arg("-c")
        .arg(format!("core.hooksPath={nowhere}"))
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "log.showSignature=false",
            "-c",
            "submodule.recurse=false",
            "-c",
            "diff.submodule=short",
            // More workers are more processes.
            "-c",
            "checkout.workers=1",
            // A split index writes its shared half into the repository.
            "-c",
            "core.splitIndex=false",
        ]);
    // Linux counts threads as processes, and git stops when it cannot start one it wanted.
    #[cfg(target_os = "linux")]
    command.command_mut().args([
        "-c",
        "core.preloadIndex=false",
        "-c",
        "index.threads=1",
        "-c",
        "grep.threads=1",
        "-c",
        "pack.threads=1",
    ]);
    #[cfg(unix)]
    // SAFETY: setrlimit is async-signal-safe and reads a value the closure owns.
    unsafe {
        command.pre_exec_last(|| {
            let none = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::setrlimit(libc::RLIMIT_NPROC, &none) == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        // A second place would let git start one planted program.
        let job = crate::WindowsJob::new(Some(1))?;
        command.windows_job(job.as_handle())?;
        Ok((command, Job { _handle: job }))
    }
    #[cfg(not(windows))]
    Ok((command, Job {}))
}

/// The first `git` of `path` that lies outside the repository around `folder`, else one from the usual
/// places: an app started from the desktop has a short `PATH`.
fn find_git(folder: &Path, path: Option<&OsStr>) -> Option<PathBuf> {
    let folder = folder.canonicalize().ok()?;
    let repository = folder
        .ancestors()
        .find(|above| above.join(".git").symlink_metadata().is_ok())
        .unwrap_or(&folder);
    let usual: &[&str] = if cfg!(windows) {
        &[r"C:\Program Files\Git\cmd"]
    } else {
        &["/usr/bin", "/opt/homebrew/bin", "/usr/local/bin"]
    };
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    path.map(std::env::split_paths)
        .into_iter()
        .flatten()
        .chain(usual.iter().map(PathBuf::from))
        .filter(|place| place.is_absolute())
        .map(|place| place.join(name))
        .find(|git| {
            git.is_file()
                && git
                    .canonicalize()
                    .is_ok_and(|real| !real.starts_with(repository))
        })
}

#[cfg(windows)]
const GIT_LAYOUTS: [&str; 3] = ["mingw64", "clangarm64", "mingw32"];

/// Windows: the `git.exe` that does the work. `cmd\git.exe` and a package manager's shim start it as
/// another process and wait.
#[cfg(windows)]
fn behind_launcher(git: PathBuf) -> Option<PathBuf> {
    let above = git.parent()?.parent()?;
    let layout = above.file_name().and_then(OsStr::to_str);
    if layout.is_some_and(|name| GIT_LAYOUTS.contains(&name.to_ascii_lowercase().as_str())) {
        return Some(git);
    }
    let real = GIT_LAYOUTS
        .iter()
        .map(|layout| above.join(layout).join("bin").join("git.exe"))
        .find(|real| real.is_file());
    if real.is_some() {
        return real;
    }
    // Any other launcher says where its git lives. It runs beside itself, in no repository.
    let mut command = OwnedCommand::new(&git);
    command
        .command_mut()
        .arg("--exec-path")
        .current_dir(git.parent()?);
    let options = CaptureOptions::new()
        .stdout_cap(4096)
        .stderr_cap(0)
        .timeout(CONFIG_DEADLINE);
    let output = run_command_capture(command, None, &options).ok()?;
    let said = String::from_utf8(output.stdout.bytes).ok()?;
    // `<layout>/libexec/git-core`
    let real = Path::new(said.trim())
        .parent()?
        .parent()?
        .join("bin")
        .join("git.exe");
    real.is_file().then_some(real)
}

#[cfg(not(windows))]
fn behind_launcher(git: PathBuf) -> Option<PathBuf> {
    Some(behind_xcrun(git))
}

/// macOS: `/usr/bin/git` looks for the developer tools' git and may start `xcodebuild` for that, which
/// the process limit forbids. The git it would find.
#[cfg(not(windows))]
fn behind_xcrun(git: PathBuf) -> PathBuf {
    if !cfg!(target_os = "macos") || git != Path::new("/usr/bin/git") {
        return git;
    }
    [
        "/var/db/xcode_select_link",
        "/Applications/Xcode.app/Contents/Developer",
        "/Library/Developer/CommandLineTools",
    ]
    .iter()
    .map(|tools| Path::new(tools).join("usr/bin/git"))
    .find(|real| real.is_file())
    .unwrap_or(git)
}

/// Without the Windows verbatim drive prefix, which `canonicalize` adds and git refuses.
fn plain(folder: &Path) -> PathBuf {
    folder
        .to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        .map_or_else(|| folder.to_path_buf(), PathBuf::from)
}

#[cfg(test)]
mod tests;
