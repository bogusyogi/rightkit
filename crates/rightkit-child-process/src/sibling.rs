//! An alias launcher: starts the real program that sits beside this one.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Runs `program` from this program's own folder with this program's arguments. `label` starts each
/// message, and `remedy` says what to do when the program is missing.
pub fn launch(program: &str, label: &str, remedy: &str) -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match beside(program, remedy) {
        Ok(program) => run(label, &program, &args),
        Err(message) => {
            eprintln!("{label}: {message}");
            ExitCode::from(127)
        }
    }
}

/// The first file `name` in one of `folders` below this program's own folder, else in that folder
/// itself.
pub fn find_beside(name: &str, folders: &[&str]) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    folders
        .iter()
        .map(|folder| dir.join(folder).join(name))
        .chain(std::iter::once(dir.join(name)))
        .find(|path| path.is_file())
}

fn beside(name: &str, remedy: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot find this program's own folder: {error}"))?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let program = exe.with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if program.is_file() {
        Ok(program)
    } else {
        Err(format!("{} is missing; {remedy}", program.display()))
    }
}

#[cfg(unix)]
fn run(label: &str, program: &Path, args: &[OsString]) -> ExitCode {
    use std::os::unix::process::CommandExt;
    let error = crate::command_std(program).args(args).exec();
    eprintln!("{label}: cannot start {}: {error}", program.display());
    ExitCode::from(127)
}

#[cfg(not(unix))]
fn run(label: &str, program: &Path, args: &[OsString]) -> ExitCode {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    let mut command = crate::command_std(program);
    #[cfg(windows)]
    command.creation_flags(0);
    match command.args(args).status() {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .map_or(ExitCode::FAILURE, ExitCode::from),
        Err(error) => {
            eprintln!("{label}: cannot start {}: {error}", program.display());
            ExitCode::from(127)
        }
    }
}
