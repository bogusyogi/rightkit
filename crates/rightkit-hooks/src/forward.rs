//! Forwarding a hook to an installed program: find its binary, give it the user folders a harness
//! may have dropped from the environment, and run it on this process's standard streams.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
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
}

impl Program<'_> {
    /// The first absolute `PATH` entry holding the binary, else the installed one.
    #[must_use]
    pub fn locate(&self) -> Option<PathBuf> {
        let name = if cfg!(windows) {
            format!("{}.exe", self.name)
        } else {
            self.name.to_string()
        };
        if let Some(path) = rightkit_env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                if !dir.is_absolute() {
                    continue;
                }
                let candidate = dir.join(&name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        let installed = if cfg!(windows) {
            let mut installed = PathBuf::from(user_folder("LOCALAPPDATA")?);
            installed.extend(self.windows_install);
            installed
        } else {
            PathBuf::from(self.unix_install)
        };
        installed.is_file().then_some(installed)
    }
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
        .stderr(Stdio::inherit());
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

/// [`run`] for `route`, answering success when the program is not installed. `label` starts the
/// line that says it could not be started.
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
        let path = located.with_file_name(format!("{sibling}{}", std::env::consts::EXE_SUFFIX));
        if !path.is_file() {
            return ExitCode::SUCCESS;
        }
        rightkit_child_process::command_std(&path)
    } else {
        rightkit_child_process::command_std(&located)
    };
    command.args(route.args);
    if route.pass_rest {
        command.args(rest);
    }
    match run(&mut command, route.fail_open) {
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
