//! Which files the session made itself, so that it may clean them up without asking.
//!
//! In 1,218 benchmark runs 126 commands were refused because they removed a scratch file the same
//! run had written. A file counts as the session's own only when all of these hold, and any doubt
//! leaves the call to the ordinary approval:
//! - the disk says it was created while one of the session's own calls ran;
//! - git does not track it, and git did not list it as untracked or ignored when the session's
//!   first call began (so a user's file that a command wrote anew is not taken for one);
//! - it is inside the workspace, and so is everything in it when it is a folder.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// File systems stamp with a clock that lags by up to one timer tick.
const CLOCK_LAG: Duration = Duration::from_millis(10);
/// A folder with more entries than this is left to approval.
const MAX_ENTRIES: usize = 2_000;

#[derive(Default)]
pub struct OwnFiles {
    /// When the session's calls ran, oldest first, joined where they meet.
    calls: Mutex<Vec<(SystemTime, SystemTime)>>,
    /// What git listed as untracked or ignored before the first call; `None` outside git.
    before: Arc<OnceLock<Option<HashSet<PathBuf>>>>,
    /// A call began before `before` was read, so it may list what that call made.
    late: AtomicBool,
}

fn git(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = std::process::Command::new("git")
        .args(["-c", "core.fsmonitor=false", "--no-optional-locks"])
        .args(args)
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

fn paths(root: &Path, listing: &[u8]) -> HashSet<PathBuf> {
    String::from_utf8_lossy(listing)
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(|name| root.join(name.trim_end_matches('/')))
        .collect()
}

fn untracked(root: &Path) -> Option<HashSet<PathBuf>> {
    let list = |extra: &[&str]| {
        let mut args = vec![
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
            "--directory",
        ];
        args.extend(extra);
        git(root, &args)
    };
    let mut found = paths(root, &list(&[])?);
    found.extend(paths(root, &list(&["--ignored"])?));
    Some(found)
}

impl OwnFiles {
    /// Reads what is there, on a thread of its own: the model's first answer takes longer. A later
    /// run of the session does nothing.
    pub fn start(&self, root: &Path) -> Option<std::thread::JoinHandle<()>> {
        if self.before.get().is_some() {
            return None;
        }
        let (before, root) = (self.before.clone(), root.to_path_buf());
        std::thread::Builder::new()
            .name("own-files".into())
            .spawn(move || {
                before.get_or_init(|| untracked(&root));
            })
            .ok()
    }

    /// A call begins; hand the answer to [`Self::ran`].
    pub fn begin(&self) -> SystemTime {
        if self.before.get().is_none() {
            self.late.store(true, Ordering::Relaxed);
        }
        SystemTime::now()
    }

    /// Notes that a call of the session ran from `begun` until now.
    pub fn ran(&self, begun: SystemTime) {
        let begun = begun - CLOCK_LAG;
        let ended = SystemTime::now();
        let mut calls = self.calls.lock().unwrap_or_else(|error| error.into_inner());
        match calls.last_mut() {
            Some(last) if begun <= last.1 => {
                last.0 = last.0.min(begun);
                last.1 = last.1.max(ended);
            }
            _ => calls.push((begun, ended)),
        }
    }

    fn made_in_a_call(&self, path: &Path) -> bool {
        let Some(created) = std::fs::symlink_metadata(path)
            .ok()
            .and_then(|metadata| metadata.created().ok())
        else {
            return false;
        };
        let calls = self.calls.lock().unwrap_or_else(|error| error.into_inner());
        calls
            .iter()
            .any(|(begun, ended)| *begun <= created && created <= *ended)
    }

    /// Whether every one of `targets` is a file, or with `folders` also a folder, that the session
    /// made, here or in the temporary folder. A target that does not exist is nothing to lose.
    pub fn all_own(&self, root: &Path, targets: &[PathBuf], folders: bool) -> bool {
        let Some(Some(before)) = self.before.get() else {
            return false;
        };
        if self.late.load(Ordering::Relaxed) {
            return false;
        }
        let Ok(real_root) = root.canonicalize() else {
            return false;
        };
        let temporary = std::env::temp_dir().canonicalize().ok();
        let mut existing = Vec::new();
        let mut entries = Vec::new();
        for target in targets {
            let plain = target
                .components()
                .all(|part| !matches!(part, Component::ParentDir))
                && !target.components().any(|part| part.as_os_str() == ".git");
            let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
                return false;
            };
            if !plain {
                return false;
            }
            let Ok(parent) = parent.canonicalize() else {
                continue;
            };
            let real = parent.join(name);
            if std::fs::symlink_metadata(&real).is_err() {
                continue;
            }
            let Ok(relative) = real.strip_prefix(&real_root) else {
                // The temporary folder is the one other place a sandboxed command can write.
                if temporary
                    .as_ref()
                    .is_some_and(|folder| real.starts_with(folder) && real != *folder)
                {
                    entries.push(real);
                    continue;
                }
                return false;
            };
            let known = relative
                .ancestors()
                .filter(|part| !part.as_os_str().is_empty())
                .any(|part| before.contains(&root.join(part)));
            if relative.as_os_str().is_empty() || known {
                return false;
            }
            existing.push(real);
        }
        entries.extend(existing.iter().cloned());
        let mut next = 0;
        while let Some(path) = entries.get(next).cloned() {
            next += 1;
            if entries.len() > MAX_ENTRIES || !self.made_in_a_call(&path) {
                return false;
            }
            if path.is_dir() && !path.is_symlink() {
                if !folders {
                    return false;
                }
                let Ok(inside) = std::fs::read_dir(&path) else {
                    return false;
                };
                entries.extend(inside.filter_map(Result::ok).map(|entry| entry.path()));
            }
        }
        if existing.is_empty() {
            return true;
        }
        let names: Vec<_> = existing
            .iter()
            .filter_map(|path| path.to_str())
            .map(|path| format!(":(literal){path}"))
            .collect();
        if names.len() != existing.len() {
            return false;
        }
        let mut args = vec!["ls-files", "-z", "--"];
        args.extend(names.iter().map(String::as_str));
        git(&real_root, &args).is_some_and(|tracked| tracked.is_empty())
    }
}

/// Whether `word` is `$name`, and `name` can only be what the command's one `name=$(mktemp ..)`
/// made. Nothing may follow the name: `$name/x` is `/x` when `mktemp` failed.
fn made_by_mktemp(word: &str, command: &str) -> bool {
    let word = word
        .strip_prefix('"')
        .and_then(|word| word.strip_suffix('"'))
        .unwrap_or(word);
    let Some(name) = word.strip_prefix('$') else {
        return false;
    };
    let name = name
        .strip_prefix('{')
        .and_then(|name| name.strip_suffix('}'))
        .unwrap_or(name);
    let in_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    if name.is_empty() || !name.bytes().all(in_name) || name.as_bytes()[0].is_ascii_digit() {
        return false;
    }
    if command.contains(&format!("-v{name}")) {
        return false;
    }
    // Every other mention of the name must read it: a loop, `read` or a second value changes it.
    let mut made = false;
    for (at, _) in command.match_indices(name) {
        let before = command[..at].bytes().next_back();
        let after = &command[at + name.len()..];
        if before.is_some_and(in_name) || after.bytes().next().is_some_and(in_name) {
            continue;
        }
        // `$name` and `${name` read it, and `-d` is an option, `/tmp` a folder.
        if matches!(before, Some(b'$' | b'-' | b'/')) || command[..at].ends_with("${") {
            continue;
        }
        let Some(made_here) = after.strip_prefix("=$(mktemp") else {
            return false;
        };
        let Some((options, rest)) = made_here.split_once(')') else {
            return false;
        };
        let plain = options
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" /._-".contains(&byte));
        let ends = rest
            .bytes()
            .next()
            .is_none_or(|byte| b" ;&|\n".contains(&byte));
        if made || !plain || !ends {
            return false;
        }
        made = true;
    }
    made
}

/// The `rm` and `rmdir` steps of a command, and the command with each of them replaced by `true`.
pub struct Cleanup {
    pub targets: Vec<PathBuf>,
    pub folders: bool,
    pub rest: String,
}

/// Reads the deletions of `command`, run in `folder`. `None` when there are none, or when one is
/// written in any way but plain names: the ordinary judgement then stands.
pub fn cleanup_of(command: &str, folder: &Path) -> Option<Cleanup> {
    let plain = |word: &str| {
        word.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._+-@%,=".contains(&byte))
    };
    let mut folder = folder.to_path_buf();
    let mut cleanup = Cleanup {
        targets: Vec::new(),
        folders: false,
        rest: String::new(),
    };
    let mut found = false;
    let mut settled = true;
    let mut from = 0;
    let mut first = true;
    while from <= command.len() {
        let tail = &command[from..];
        let end = tail.find(['&', ';', '\n', '|']).unwrap_or(tail.len());
        // `2>&1` is part of its step.
        let mut end = end;
        while tail[end..].starts_with('&') && tail[..end].ends_with('>') {
            end += 1;
            end += tail[end..]
                .find(['&', ';', '\n', '|'])
                .unwrap_or(tail.len() - end);
        }
        let step = &tail[..end];
        let words: Vec<&str> = step
            .split_whitespace()
            .filter(|word| !matches!(*word, "2>/dev/null" | "2>&1" | ">/dev/null"))
            .collect();
        match words.split_first() {
            Some((&"cd", [to])) if first && plain(to) => {
                folder = folder.join(to);
                cleanup.rest.push_str(step);
            }
            // `mv` and `ln` could put a file of the user's where a file of the session's was, and
            // after `cd` a name lies in a folder this does not know. No deletion may follow.
            Some((&("mv" | "ln" | "cd" | "pushd" | "popd"), _)) => {
                settled = false;
                cleanup.rest.push_str(step);
            }
            Some((&("rm" | "rmdir"), _)) if !settled => return None,
            Some((&head @ ("rm" | "rmdir"), arguments)) => {
                // A pipe would feed it, or take its place in a sentence of quoted text.
                if command[..from].ends_with('|') && !command[..from].ends_with("||") {
                    return None;
                }
                let mut named = false;
                for word in arguments {
                    match *word {
                        "-f" | "-v" | "-fv" | "-vf" | "--force" | "--" if head == "rm" => {}
                        "-r" | "-rf" | "-fr" | "-R" | "-Rf" | "--recursive" if head == "rm" => {
                            cleanup.folders = true;
                        }
                        name if !name.starts_with('-') && plain(name) => {
                            named = true;
                            cleanup
                                .targets
                                .push(folder.join(name.trim_end_matches('/')));
                        }
                        name if made_by_mktemp(name, command) => named = true,
                        _ => return None,
                    }
                }
                if !named {
                    return None;
                }
                cleanup.folders |= head == "rmdir";
                found = true;
                let lead = step.len() - step.trim_start().len();
                cleanup.rest.push_str(&step[..lead]);
                cleanup.rest.push_str("true ");
            }
            _ => cleanup.rest.push_str(step),
        }
        first = false;
        let separator = tail[end..]
            .find(|c| !matches!(c, '&' | ';' | '\n' | '|'))
            .unwrap_or(tail.len() - end);
        cleanup.rest.push_str(&tail[end..end + separator]);
        if separator == 0 {
            break;
        }
        from += end + separator;
    }
    found.then_some(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]).unwrap();
        std::fs::write(root.join("kept.txt"), "tracked").unwrap();
        git(root, &["add", "kept.txt"]).unwrap();
        std::fs::write(root.join("mine.txt"), "the user's, untracked").unwrap();
        std::fs::create_dir(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/a.txt"), "the user's").unwrap();
        dir
    }

    #[test]
    fn only_what_a_call_made_is_the_sessions_own() {
        let dir = repository();
        let root = dir.path().canonicalize().unwrap();
        let root = root.as_path();
        let own = OwnFiles::default();
        let at = |names: &[&str]| names.iter().map(|name| root.join(name)).collect::<Vec<_>>();
        assert!(
            !own.all_own(root, &at(&["absent"]), false),
            "nothing read yet"
        );
        std::thread::sleep(Duration::from_millis(40));
        own.start(root).unwrap().join().unwrap();
        let begun = own.begin();
        std::fs::write(root.join("dbg.py"), "x").unwrap();
        std::fs::create_dir_all(root.join("out/deep")).unwrap();
        std::fs::write(root.join("out/deep/log"), "x").unwrap();
        // A command that writes the user's files anew gives them a new creation time.
        for name in ["mine.txt", "kept.txt", "notes/a.txt"] {
            std::fs::write(root.join("tmp"), "new").unwrap();
            std::fs::rename(root.join("tmp"), root.join(name)).unwrap();
        }
        own.ran(begun);
        assert!(own.all_own(root, &at(&["dbg.py"]), false));
        assert!(own.all_own(root, &at(&["dbg.py", "absent"]), false));
        assert!(own.all_own(root, &at(&["out"]), true));
        assert!(
            !own.all_own(root, &at(&["out"]), false),
            "a folder needs -r"
        );
        for name in ["mine.txt", "kept.txt", "notes/a.txt", "notes", ".git", "."] {
            assert!(!own.all_own(root, &at(&["dbg.py", name]), true), "{name}");
        }
        // Not joined to `root`: in the long form that Windows gives it, `..` is resolved at once.
        assert!(!own.all_own(root, &[dir.path().join("../x")], true));
        let elsewhere = if cfg!(windows) {
            r"C:\Windows\System32\drivers\etc\hosts"
        } else {
            "/etc/hosts"
        };
        assert!(!own.all_own(root, &[PathBuf::from(elsewhere)], false));
        std::thread::sleep(Duration::from_millis(40));
        std::fs::write(root.join("later.txt"), "the user's, between calls").unwrap();
        assert!(!own.all_own(root, &at(&["later.txt"]), false));
        std::fs::rename(root.join("later.txt"), root.join("out/later.txt")).unwrap();
        assert!(
            !own.all_own(root, &at(&["out"]), true),
            "holds a file of the user's"
        );
    }

    #[test]
    fn deletions_are_read_out_of_a_command() {
        let read = |command: &str| cleanup_of(command, Path::new("/w"));
        let found =
            read("rm -f examples/dbg.rs && rmdir examples 2>/dev/null; git status").unwrap();
        assert_eq!(
            found.targets,
            [
                PathBuf::from("/w/examples/dbg.rs"),
                PathBuf::from("/w/examples")
            ]
        );
        assert_eq!(found.rest, "true && true ; git status");
        let moved = read("cd /w/sub && rm .out.txt; ls 2>&1 | head").unwrap();
        assert_eq!(moved.targets, [PathBuf::from("/w/sub/.out.txt")]);
        for command in [
            "d=$(mktemp -d) && echo x > $d/f && rm -rf $d",
            "tmp=$(mktemp /tmp/a.XXXX); cat a >\"$tmp\"; rm -f \"${tmp}\"",
        ] {
            let found = read(command).unwrap();
            assert!(
                found.targets.is_empty() && !found.rest.contains("rm "),
                "{command}"
            );
        }
        let copy = read("rm -rf exp && mkdir exp && cp -r a exp/ && cd exp && ls").unwrap();
        assert_eq!(copy.targets, [PathBuf::from("/w/exp")]);
        for command in [
            "rm -rf $d",
            "d=$(mktemp -d); rm -rf $d/sub",
            "d=$(mktemp -d); d=/w; rm -rf $d",
            "d=$(mktemp -d); read d; rm -rf $d",
            "d=$(mktemp -d); for d in *; do rm -rf $d; done",
            "d=$(mktemp -d; echo /w); rm -rf $d",
            "d=$(mktemp -d)/..; rm -rf $d",
            "d=$(mktemp -d); printf -vd /w; rm -rf $d",
            "d=$(mktemp -d); printf -v d /w; rm -rf $d",
            "cd sub; cd deeper; rm -rf exp",
            "mv note.txt out.txt; rm out.txt",
        ] {
            assert!(read(command).is_none(), "{command}");
        }
        assert_eq!(moved.rest, "cd /w/sub && true ; ls 2>&1 | head");
        assert!(read("rm -rf .cr").unwrap().folders);
        for command in [
            "ls",
            "rm *.txt",
            "rm $X",
            "rm 'a b'",
            "rm",
            "rm -i a",
            "ls; cd x; rm a",
            "ls | rm a",
            "mv mine a; rm a",
            "rm a > b",
            "rm `x`",
            "(rm a)",
        ] {
            assert!(read(command).is_none(), "{command}");
        }
        // Only the plain step is taken out; what is left is judged like any other command.
        assert_eq!(read("rm a; rm -i b || sudo x").map(|c| c.rest), None);
        assert_eq!(read("rm a; sudo x").unwrap().rest, "true ; sudo x");
    }
}
