//! Where a sensor tool's name leads on this machine.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolProgram {
    pub program: PathBuf,
    /// Arguments that go ahead of the tool's own.
    pub leading_args: Vec<OsString>,
    /// Folders the program reads its own code from.
    pub read_roots: Vec<PathBuf>,
}

impl From<PathBuf> for ToolProgram {
    fn from(program: PathBuf) -> Self {
        Self {
            program,
            leading_args: Vec::new(),
            read_roots: Vec::new(),
        }
    }
}

/// `name` as found on `PATH`; the bare name when it is nowhere on it.
pub(crate) fn tool_program(name: &str) -> ToolProgram {
    std::env::var_os("PATH")
        .and_then(|search| find(name, &search))
        .unwrap_or_else(|| PathBuf::from(name).into())
}

fn find(name: &str, search: &OsStr) -> Option<ToolProgram> {
    std::env::split_paths(search).find_map(|dir| in_dir(&dir, name, search))
}

#[cfg(not(windows))]
fn in_dir(dir: &Path, name: &str, _search: &OsStr) -> Option<ToolProgram> {
    let path = dir.join(name);
    path.is_file().then(|| path.into())
}

/// npm and pnpm put an extensionless `sh` script beside the `.cmd`, and Windows
/// cannot start it. A shim that runs a node script is started as node itself,
/// so that no argument passes through `cmd.exe`.
#[cfg(windows)]
fn in_dir(dir: &Path, name: &str, search: &OsStr) -> Option<ToolProgram> {
    let exe = dir.join(format!("{name}.exe"));
    if exe.is_file() {
        return Some(exe.into());
    }
    let shim = dir.join(format!("{name}.cmd"));
    if !shim.is_file() {
        return None;
    }
    Some(node_script(dir, &shim, search).unwrap_or_else(|| shim.into()))
}

#[cfg(windows)]
fn node_script(dir: &Path, shim: &Path, search: &OsStr) -> Option<ToolProgram> {
    let text = std::fs::read_to_string(shim).ok()?;
    let script = text
        .split('"')
        .filter_map(|part| {
            part.strip_prefix("%dp0%")
                .or_else(|| part.strip_prefix("%~dp0"))
        })
        .map(|rest| dir.join(rest.trim_start_matches('\\')))
        .find(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_none_or(|extension| !extension.eq_ignore_ascii_case("exe"))
        })?;
    let node = std::iter::once(dir.to_path_buf())
        .chain(std::env::split_paths(search))
        .map(|folder| folder.join("node.exe"))
        .find(|node| node.is_file())?;
    let modules = script
        .ancestors()
        .filter(|folder| folder.file_name() == Some(OsStr::new("node_modules")))
        .last()
        .or_else(|| script.parent())?
        .to_path_buf();
    Some(ToolProgram {
        program: node,
        leading_args: vec![script.into_os_string()],
        read_roots: vec![modules],
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::{find, ToolProgram};

    #[test]
    fn an_npm_tool_is_started_as_node_with_its_script() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let script = root.join(r"node_modules\eslint\bin\eslint.js");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, "").unwrap();
        std::fs::write(root.join("node.exe"), "").unwrap();
        std::fs::write(root.join("eslint"), "#!/bin/sh\n").unwrap();
        std::fs::write(
            root.join("eslint.cmd"),
            "IF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n)\r\n\
             \"%_prog%\"  \"%dp0%\\node_modules\\eslint\\bin\\eslint.js\" %*\r\n",
        )
        .unwrap();

        assert_eq!(
            find("eslint", root.as_os_str()),
            Some(ToolProgram {
                program: root.join("node.exe"),
                leading_args: vec![script.into_os_string()],
                read_roots: vec![root.join("node_modules")],
            })
        );
    }
}
