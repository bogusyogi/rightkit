//! What a sandboxed command can read and run on Linux: the machine as its user sees it, without
//! the places that hold secrets. Compilers, language managers and their settings lie anywhere,
//! much of it in the home folder, so a list of what to open always misses some. macOS leaves reads
//! open too.
//!
//! Landlock cannot take a path out of an open folder. A folder with something to keep out is
//! therefore opened entry by entry, and an entry made after the launch stays closed to it.

use crate::sandbox::SandboxConfig;
use rightkit_sandbox::secret_roots_under;
use std::path::{Path, PathBuf};

/// Devices, sockets and mounted secrets, and other users' files.
const CLOSED: &[&str] = &["/dev", "/run", "/home", "/root", "/lost+found"];

/// In the home folder, besides what the file tools withhold: sign-ins, browsers and histories.
const CLOSED_AT_HOME: &[&str] = &[
    ".bash_history",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".claude.json",
    ".claude/.credentials.json",
    ".codex/auth.json",
    ".gem/credentials",
    ".gemini/oauth_creds.json",
    ".git-credentials",
    ".gradle/gradle.properties",
    ".local/share/keyrings",
    ".local/share/kwalletd",
    ".local/share/opencode/auth.json",
    ".local/state",
    ".m2/settings.xml",
    ".mozilla",
    ".my.cnf",
    ".mysql_history",
    ".netrc",
    ".node_repl_history",
    ".npmrc",
    ".password-store",
    ".pgpass",
    ".pi/agent/auth.json",
    ".psql_history",
    ".pypirc",
    ".python_history",
    ".thunderbird",
    ".var",
    ".vault-token",
    ".zsh_history",
    "snap",
];

/// Settings of build tools in `~/.config`, which is closed for the sign-ins beside them.
const CONFIG_OPEN: &[&str] = &["go", "mise", "pnpm", "uv", "yarn"];

/// The folder of this suite's programs in the user's data folder: sessions and sign-ins.
const SUITE: &str = "Orthic Labs";

/// `config` with read and execute on the machine, and on `home` when it is known.
pub fn open(config: SandboxConfig, home: Option<&Path>) -> SandboxConfig {
    let named = |variable: &str| {
        std::env::var_os(variable)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let own = [
        rightkit_agent_config::state_root(),
        named("XDG_DATA_HOME").map(|data| data.join(SUITE)),
        named("XDG_CONFIG_HOME"),
    ];
    readable(Path::new("/"), home, own.into_iter().flatten())
        .into_iter()
        .fold(config, |config, path| config.allow_exec(path))
}

fn readable(
    machine: &Path,
    home: Option<&Path>,
    own: impl Iterator<Item = PathBuf>,
) -> Vec<PathBuf> {
    let home = home.and_then(|home| home.canonicalize().ok());
    let mut closed: Vec<PathBuf> = CLOSED.iter().map(PathBuf::from).collect();
    let mut open = Vec::new();
    if let Some(home) = home.as_deref().filter(|home| *home != machine) {
        closed.push(home.to_path_buf());
        let mut private: Vec<PathBuf> = CLOSED_AT_HOME.iter().map(|name| home.join(name)).collect();
        private.extend(own.filter_map(|path| path.canonicalize().ok()));
        private.push(home.join(".local/share").join(SUITE));
        private.extend(
            entries(home)
                .into_iter()
                .filter(|(path, is_dir)| {
                    path.strip_prefix(home).is_ok_and(|name| {
                        rightkit_agent_policy::deny_globs::shell_withholds_read(name, *is_dir)
                    })
                })
                .map(|(path, _)| path),
        );
        // `~/.ssh`, `~/.aws`, all of `~/.config` and the like.
        private.extend(secret_roots_under(home));
        open_beside(home, &private, &mut open);
        open.extend(
            CONFIG_OPEN
                .iter()
                .map(|name| home.join(".config").join(name))
                .filter(|path| path.canonicalize().is_ok_and(|real| real == *path)),
        );
    }
    open_beside(machine, &closed, &mut open);
    open
}

/// The entries of `folder`, and whether each is a folder. A link is left out: what it names is
/// open, or closed, by its own place.
fn entries(folder: &Path) -> Vec<(PathBuf, bool)> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            (kind.is_dir() || kind.is_file()).then(|| (entry.path(), kind.is_dir()))
        })
        .collect()
}

/// Adds `folder` to `open` when it holds nothing of `closed`, else what lies beside that in it.
fn open_beside(folder: &Path, closed: &[PathBuf], open: &mut Vec<PathBuf>) {
    if !closed.iter().any(|path| path.starts_with(folder)) {
        open.push(folder.to_path_buf());
        return;
    }
    for (entry, _) in entries(folder) {
        if !closed.contains(&entry) {
            open_beside(&entry, closed, open);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(root: &Path, files: &[&str]) {
        for file in files {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
    }

    #[test]
    fn the_home_folder_is_open_beside_its_secrets() {
        let machine = tempfile::tempdir().unwrap();
        let machine = machine.path().canonicalize().unwrap();
        let home = machine.join("var/home/me");
        made(
            &machine,
            &["opt/tool/bin/run", "var/lib/data", "var/home/other/note"],
        );
        made(
            &home,
            &[
                ".nvm/versions/node",
                ".cargo/bin/cargo",
                ".cargo/credentials.toml",
                ".claude/hooks/run",
                ".claude/.credentials.json",
                ".ssh/id_ed25519",
                ".aws/credentials",
                ".netrc",
                ".config/gh/hosts.yml",
                ".config/uv/uv.toml",
                ".local/bin/tool",
                ".local/share/pnpm/store",
                ".local/share/Orthic Labs/Program/store.db",
                "data/Orthic Labs/Program/store.db",
                "data/other/file",
                "project/src/main.rs",
            ],
        );
        std::os::unix::fs::symlink(home.join(".ssh"), home.join("keys")).unwrap();
        let own = home.join("data/Orthic Labs");
        let open = readable(&machine, Some(&home), std::iter::once(own));
        let can_read = |file: &str| {
            open.iter()
                .any(|folder| home.join(file).starts_with(folder))
        };
        for file in [
            ".nvm/versions/node",
            ".cargo/bin/cargo",
            ".claude/hooks/run",
            ".config/uv/uv.toml",
            ".local/bin/tool",
            ".local/share/pnpm/store",
            "data/other/file",
            "project/src/main.rs",
        ] {
            assert!(can_read(file), "{file} in {open:?}");
        }
        for file in [
            ".cargo/credentials.toml",
            ".claude/.credentials.json",
            ".ssh/id_ed25519",
            ".aws/credentials",
            ".netrc",
            ".config/gh/hosts.yml",
            ".local/share/Orthic Labs/Program/store.db",
            "data/Orthic Labs/Program/store.db",
            "keys/id_ed25519",
        ] {
            assert!(!can_read(file), "{file} in {open:?}");
        }
        assert!(open.contains(&machine.join("opt")));
        assert!(open.contains(&machine.join("var/lib")));
    }

    #[test]
    fn devices_sockets_and_other_homes_stay_closed() {
        let open = readable(Path::new("/"), None, std::iter::empty());
        assert!(open.contains(&PathBuf::from("/etc")), "{open:?}");
        for closed in CLOSED {
            assert!(
                !open
                    .iter()
                    .any(|folder| Path::new(closed).starts_with(folder)),
                "{closed} in {open:?}"
            );
        }
    }
}
