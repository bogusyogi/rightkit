//! Forwarding a hook to an installed program: find its binary, give it the user folders a harness
//! may have dropped from the environment, and run it on this process's standard streams.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

/// Where an installed program's command-line binary is looked for.
#[derive(Clone, Copy, Debug)]
pub struct Program<'a> {
    /// The file stem searched on `PATH`; `.exe` is added on Windows.
    pub name: &'a str,
    /// The installed binary on Windows, as path components under `LOCALAPPDATA`.
    pub windows_install: &'a [&'a str],
    /// The installed binary elsewhere, as an absolute path.
    pub unix_install: &'a str,
    /// Take the installed binary before one found on `PATH`.
    pub installed_first: bool,
}

impl Program<'_> {
    /// The first absolute `PATH` entry holding the binary, else the installed one; the other way
    /// round with `installed_first`.
    #[must_use]
    pub fn locate(&self) -> Option<PathBuf> {
        self.locate_in(rightkit_env::var_os("PATH"), self.installed())
    }

    fn locate_in(&self, path: Option<OsString>, installed: Option<PathBuf>) -> Option<PathBuf> {
        let name = if cfg!(windows) {
            format!("{}.exe", self.name)
        } else {
            self.name.to_string()
        };
        let on_path = || {
            std::env::split_paths(path.as_deref()?)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(&name))
                .find(|candidate| candidate.is_file())
        };
        let installed = installed.filter(|file| file.is_file());
        if self.installed_first {
            installed.or_else(on_path)
        } else {
            on_path().or(installed)
        }
    }

    fn installed(&self) -> Option<PathBuf> {
        if cfg!(windows) {
            let mut installed = PathBuf::from(user_folder("LOCALAPPDATA")?);
            installed.extend(self.windows_install);
            Some(installed)
        } else {
            Some(PathBuf::from(self.unix_install))
        }
    }
}

/// The file `program` names once its links are followed, so a program installed beside it is found
/// when `program` is a link on `PATH`.
fn through_links(program: PathBuf) -> PathBuf {
    let mut at = program;
    for _ in 0..32 {
        let Ok(target) = std::fs::read_link(&at) else {
            break;
        };
        at = match at.parent() {
            Some(dir) => dir.join(target),
            None => target,
        };
    }
    at
}

/// The program `name` installed beside `located`.
fn beside(located: &Path, name: &str) -> Option<PathBuf> {
    let path = through_links(located.to_path_buf())
        .with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    path.is_file().then_some(path)
}

#[cfg(windows)]
const USER_FOLDERS: [(&str, [u8; 16]); 3] = [
    (
        "LOCALAPPDATA",
        guid(
            0xF1B3_2785,
            0x6FBA,
            0x4FCF,
            [0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91],
        ),
    ),
    (
        "APPDATA",
        guid(
            0x3EB6_85DB,
            0x65F9,
            0x4CF6,
            [0xA0, 0x3A, 0xE3, 0xEF, 0x65, 0x72, 0x9F, 0x3D],
        ),
    ),
    (
        "USERPROFILE",
        guid(
            0x5E6C_858F,
            0x0E22,
            0x4760,
            [0x9A, 0xFE, 0xEA, 0x33, 0x17, 0xB6, 0x71, 0x73],
        ),
    ),
];

#[cfg(windows)]
const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5],
        d4[6], d4[7],
    ]
}

/// `LOCALAPPDATA`, `APPDATA` or `USERPROFILE` from the environment, else (on Windows) from the
/// shell's known folders.
#[must_use]
pub fn user_folder(name: &str) -> Option<OsString> {
    if let Some(value) = rightkit_env::var_os(name).filter(|v| !v.is_empty()) {
        return Some(value);
    }
    #[cfg(windows)]
    {
        let (_, id) = USER_FOLDERS.iter().find(|(n, _)| *n == name)?;
        rightkit_sys::win::known_folder(id).filter(|v| !v.is_empty())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Runs `command` on this process's standard streams and answers the exit code to leave with.
/// With `fail_open` a program that started always answers success, so a hook never blocks its
/// harness. The error is a program that could not be started.
pub fn run(command: &mut Command, fail_open: bool) -> io::Result<ExitCode> {
    run_with(command, fail_open, Stdio::inherit())
}

fn run_with(command: &mut Command, fail_open: bool, stderr: Stdio) -> io::Result<ExitCode> {
    #[cfg(windows)]
    for (name, _) in USER_FOLDERS {
        if rightkit_env::var_os(name).is_none_or(|v| v.is_empty()) {
            if let Some(value) = user_folder(name) {
                command.env(name, value);
            }
        }
    }
    command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(stderr);
    let status = rightkit_child_process::status_inherited_terminal(command)?;
    if fail_open {
        return Ok(ExitCode::SUCCESS);
    }
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        None => ExitCode::from(1),
    })
}

/// What one hook runs.
#[derive(Clone, Copy, Debug)]
pub struct Route<'a> {
    /// Run this program installed beside the located one, not the located one. A missing one
    /// answers success.
    pub sibling: Option<&'a str>,
    pub args: &'a [&'a OsStr],
    /// Also pass the arguments left over, after `args`.
    pub pass_rest: bool,
    /// Answer success for a program that started, and for one that could not.
    pub fail_open: bool,
    /// Discard what the program writes to standard error.
    pub quiet: bool,
}

/// Whether this program's file name starts with `prefix` (lower case), in any case.
#[must_use]
pub fn started_as(prefix: &str) -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.file_stem()
                .map(|stem| stem.to_string_lossy().to_lowercase())
        })
        .is_some_and(|stem| stem.starts_with(prefix))
}

/// On Unix a route that neither fails open nor is quiet replaces this process with the program: a
/// forwarder left waiting would be the program's parent, where a harness expects itself.
fn start(command: &mut Command, route: &Route<'_>) -> io::Result<ExitCode> {
    #[cfg(unix)]
    if !route.fail_open && !route.quiet {
        use std::os::unix::process::CommandExt;
        return Err(command.exec());
    }
    let stderr = if route.quiet {
        Stdio::null()
    } else {
        Stdio::inherit()
    };
    run_with(command, route.fail_open, stderr)
}

/// [`run`] for `route`, answering success when the program is not installed. `label` starts the
/// line that says it could not be started. On Unix a route that neither fails open nor is quiet
/// does not return once the program starts.
pub fn dispatch(
    program: &Program<'_>,
    route: &Route<'_>,
    rest: impl Iterator<Item = OsString>,
    label: &str,
) -> ExitCode {
    let Some(located) = program.locate() else {
        return ExitCode::SUCCESS;
    };
    let mut command = if let Some(sibling) = route.sibling {
        let Some(path) = beside(&located, sibling) else {
            return ExitCode::SUCCESS;
        };
        rightkit_child_process::command_std(&path)
    } else {
        rightkit_child_process::command_std(&located)
    };
    command.args(route.args);
    if route.pass_rest {
        command.args(rest);
    }
    match start(&mut command, route) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{label}: could not start {}: {error}", located.display());
            if route.fail_open {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: Program<'static> = Program {
        name: "tool",
        windows_install: &["Programs", "Tool", "tool.exe"],
        unix_install: "/opt/tool/tool",
        installed_first: false,
    };

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rk-forward-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(dir: &Path, stem: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let file = dir.join(format!("{stem}{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&file, b"").unwrap();
        file
    }

    #[test]
    fn the_path_entry_wins_unless_the_installed_one_comes_first() {
        let root = scratch("order");
        let on_path = put(&root.join("bin"), "tool");
        let installed = put(&root.join("app"), "tool");
        let path = std::env::join_paths([root.join("bin")]).unwrap();
        let first = Program {
            installed_first: true,
            ..PROGRAM
        };
        assert_eq!(
            PROGRAM.locate_in(Some(path.clone()), Some(installed.clone())),
            Some(on_path.clone())
        );
        assert_eq!(
            first.locate_in(Some(path.clone()), Some(installed.clone())),
            Some(installed)
        );
        let gone = root.join("gone");
        assert_eq!(
            first.locate_in(Some(path), Some(gone.clone())),
            Some(on_path)
        );
        assert_eq!(PROGRAM.locate_in(None, Some(gone)), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_missing_sibling_is_no_program() {
        let root = scratch("missing");
        let tool = put(&root.join("app"), "tool");
        assert_eq!(beside(&tool, "helper"), None);
        let helper = put(&root.join("app"), "helper");
        assert_eq!(beside(&tool, "helper"), Some(helper));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_sibling_is_found_through_links_to_the_program() {
        let root = scratch("links");
        let tool = put(&root.join("app"), "tool");
        let helper = put(&root.join("app"), "helper");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::os::unix::fs::symlink(&tool, root.join("bin/direct")).unwrap();
        std::os::unix::fs::symlink("direct", root.join("bin/tool")).unwrap();
        assert_eq!(beside(&root.join("bin/tool"), "helper"), Some(helper));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_plain_route_takes_this_processs_place() {
        const CHILD: &str = "RK_FORWARD_TAKES_PLACE";
        if rightkit_env::var_os(CHILD).is_some() {
            let shell = Program {
                name: "sh",
                unix_install: "/bin/sh",
                installed_first: true,
                ..PROGRAM
            };
            let args = ["-c", "echo \"pid=$$;\""].map(OsStr::new);
            let route = Route {
                sibling: None,
                args: &args,
                pass_rest: false,
                fail_open: false,
                quiet: false,
            };
            let code = dispatch(&shell, &route, std::iter::empty(), "test");
            panic!("the route came back instead of taking this process's place: {code:?}");
        }
        let child = rightkit_child_process::command_std(std::env::current_exe().unwrap())
            .args(["a_plain_route_takes_this_processs_place", "--nocapture"])
            .env(CHILD, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains(&format!("pid={pid};")), "{text}");
    }
}
