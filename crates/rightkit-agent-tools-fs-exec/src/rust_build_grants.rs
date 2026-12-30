//! What a confined command may read of a per-user Rust installation (`sandbox_build`,
//! Linux). Never a write grant, and never `~/.cargo` or `~/.rustup` as a whole: `credentials.toml`
//! sits directly in the first.
//!
//! Every path is resolved first and granted only when no link leads elsewhere, so a folder an agent
//! could reach cannot turn a grant into one for another place.

use crate::sandbox::{path_is_protected_secret, secret_paths_within, SandboxConfig};
use std::path::{Path, PathBuf};

/// The largest settings, toolchain or config file read here.
const MAX_FILE_BYTES: u64 = 64 * 1024;

/// Words that keep a cargo config file unreadable: it may hold a registry token, a proxy password
/// or a variable with a key in it. Any `@` does too (`https://user:password@host`).
const SECRET_WORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "credential",
    "authorization",
    "api-key",
    "api_key",
    "apikey",
    "env",
    "@",
];

#[derive(Debug, Default, PartialEq, Eq)]
struct Grants {
    exec: Vec<PathBuf>,
    read: Vec<PathBuf>,
}

/// Where the installation is, and which toolchain the environment names.
struct Installation {
    cargo_home: Option<PathBuf>,
    rustup_home: Option<PathBuf>,
    toolchain: Option<String>,
}

impl Installation {
    fn of_this_process(home: Option<&Path>) -> Self {
        let place = |variable: &str, folder: &str| {
            std::env::var_os(variable)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| home.map(|home| home.join(folder)))
        };
        Self {
            cargo_home: place("CARGO_HOME", ".cargo"),
            rustup_home: place("RUSTUP_HOME", ".rustup"),
            toolchain: std::env::var("RUSTUP_TOOLCHAIN").ok(),
        }
    }
}

/// `config` with read and execute on the Rust toolchain in use, cargo's `bin` folder and the
/// unpacked registry sources, and read on the registry's archives and index.
pub fn grant(
    config: SandboxConfig,
    workspace_root: &Path,
    home: Option<&Path>,
) -> SandboxConfig {
    let grants = grants(workspace_root, &Installation::of_this_process(home));
    let config = grants
        .exec
        .into_iter()
        .fold(config, |config, path| config.allow_exec(path));
    grants
        .read
        .into_iter()
        .fold(config, |config, path| config.allow_read(path))
}

fn grants(workspace_root: &Path, installation: &Installation) -> Grants {
    let mut grants = Grants::default();
    let workspace = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    // A home inside the workspace is already readable, and the agent can write it: nothing it
    // names there may widen the sandbox.
    let resolve = |home: &Option<PathBuf>| {
        home.as_ref()
            .and_then(|home| home.canonicalize().ok())
            .filter(|home| !home.starts_with(&workspace))
    };
    if let Some(cargo) = resolve(&installation.cargo_home) {
        grants.exec.extend(
            ["bin", "registry/src"]
                .iter()
                .filter_map(|part| folder(&cargo, part)),
        );
        grants.read.extend(
            ["registry/cache", "registry/index"]
                .iter()
                .filter_map(|part| folder(&cargo, part)),
        );
        // Cargo stops when a config file that exists cannot be read.
        grants
            .read
            .extend(["config.toml", "config"].iter().filter_map(|name| {
                let path = file(&cargo, name)?;
                names_no_secret(&small_text(&path)?).then_some(path)
            }));
    }
    if let Some(rustup) = resolve(&installation.rustup_home) {
        let settings = file(&rustup, "settings.toml");
        let text = settings.as_deref().and_then(small_text).unwrap_or_default();
        grants.read.extend(settings);
        if let Some(toolchains) = folder(&rustup, "toolchains") {
            let wanted = wanted_toolchains(&workspace, installation.toolchain.as_deref(), &text);
            grants
                .exec
                .extend(installed(&toolchains, &wanted, &workspace));
            // rustup lists this folder before it starts a tool.
            grants.read.push(toolchains);
        }
    }
    grants
}

/// `base/part` when it is a folder and no link is in the way. `base` is a resolved path.
fn folder(base: &Path, part: &str) -> Option<PathBuf> {
    settled(base, part).filter(|path| path.is_dir())
}

fn file(base: &Path, part: &str) -> Option<PathBuf> {
    settled(base, part).filter(|path| path.is_file())
}

fn settled(base: &Path, part: &str) -> Option<PathBuf> {
    let path = base.join(part);
    let resolved = path.canonicalize().ok()?;
    (resolved == path && !path_is_protected_secret(&path)).then_some(path)
}

fn small_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn names_no_secret(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    !SECRET_WORDS.iter().any(|word| text.contains(word))
}

/// The value of `key = "value"` on `line`.
fn quoted_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim().strip_prefix(key)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    rest[1..].split(quote).next()
}

/// Every toolchain rustup may choose for a command in `workspace`: the environment's, the nearest
/// `rust-toolchain` file's, the folder overrides' and the default one.
fn wanted_toolchains(workspace: &Path, named: Option<&str>, settings: &str) -> Vec<String> {
    let mut wanted: Vec<String> = named.map(str::to_string).into_iter().collect();
    wanted.extend(workspace.ancestors().find_map(|dir| {
        ["rust-toolchain", "rust-toolchain.toml"]
            .iter()
            .find_map(|name| small_text(&dir.join(name)))
            .and_then(|text| channel(&text))
    }));
    let mut in_overrides = false;
    for line in settings.lines().map(str::trim) {
        if line.starts_with('[') {
            in_overrides = line == "[overrides]";
        } else if in_overrides {
            let mut parts = line.split('"');
            if let (Some(_), Some(dir), Some(_), Some(name)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            {
                if workspace.starts_with(dir) {
                    wanted.push(name.to_string());
                }
            }
        } else if let Some(name) = quoted_value(line, "default_toolchain") {
            wanted.push(name.to_string());
        }
    }
    wanted.sort();
    wanted.dedup();
    wanted
}

/// The channel a `rust-toolchain` file names, in its TOML or its one-line form. Its `path` form is
/// ignored: the workspace writes that file, and it must not choose a folder to open.
fn channel(text: &str) -> Option<String> {
    if let Some(channel) = text.lines().find_map(|line| quoted_value(line, "channel")) {
        return Some(channel.to_string());
    }
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let only = lines.next()?;
    (lines.next().is_none() && !only.contains(['=', '[', '#'])).then(|| only.to_string())
}

/// The installed toolchains among `wanted`. The names are compared with what the folder holds and
/// never joined to a path. One made with `rustup toolchain link` is a link: its target is granted
/// when it holds a compiler and no secret folder.
fn installed(toolchains: &Path, wanted: &[String], workspace: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(toolchains) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|dir| wanted.iter().any(|name| is_toolchain(dir, name)))
        })
        .filter_map(|entry| {
            let target = entry.path().canonicalize().ok()?;
            let own = target.parent() == Some(toolchains);
            let linked = target.join("bin/rustc").is_file()
                && !target.starts_with(workspace)
                && !path_is_protected_secret(&target)
                && secret_paths_within(&target).is_empty();
            (target.is_dir() && (own || linked)).then_some(target)
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Whether the folder `dir` is the toolchain `name`: `1.98.0` is `1.98.0-x86_64-unknown-linux-gnu`.
fn is_toolchain(dir: &str, name: &str) -> bool {
    dir == name
        || dir
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|rest| rest.starts_with(&format!("{}-", std::env::consts::ARCH)))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        root: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            let fixture = Self {
                root: tempfile::tempdir().unwrap(),
            };
            for dir in [
                "ws",
                "cargo/bin",
                "cargo/registry/src",
                "cargo/registry/cache",
                "cargo/registry/index",
                "rustup/toolchains",
            ] {
                std::fs::create_dir_all(fixture.path(dir)).unwrap();
            }
            for name in ["stable", "1.98.0", "nightly"] {
                std::fs::create_dir_all(fixture.toolchain(name)).unwrap();
            }
            fixture.write(
                "cargo/credentials.toml",
                "[registry]\ntoken = \"cio-secret\"\n",
            );
            fixture.write(
                "rustup/settings.toml",
                "version = \"12\"\ndefault_toolchain = \"stable\"\n\n[overrides]\n",
            );
            fixture
        }

        fn path(&self, part: &str) -> PathBuf {
            self.root.path().canonicalize().unwrap().join(part)
        }

        fn toolchain(&self, name: &str) -> PathBuf {
            self.path(&format!(
                "rustup/toolchains/{name}-{}-unknown-linux-gnu",
                std::env::consts::ARCH
            ))
        }

        fn write(&self, part: &str, text: &str) {
            std::fs::write(self.path(part), text).unwrap();
        }

        fn grants(&self, toolchain: Option<&str>) -> Grants {
            grants(
                &self.path("ws"),
                &Installation {
                    cargo_home: Some(self.path("cargo")),
                    rustup_home: Some(self.path("rustup")),
                    toolchain: toolchain.map(str::to_string),
                },
            )
        }
    }

    #[test]
    fn the_toolchain_in_use_and_the_registry_are_granted() {
        let fixture = Fixture::new();
        let grants = fixture.grants(None);
        assert_eq!(
            grants.exec,
            vec![
                fixture.path("cargo/bin"),
                fixture.path("cargo/registry/src"),
                fixture.toolchain("stable"),
            ]
        );
        assert_eq!(
            grants.read,
            vec![
                fixture.path("cargo/registry/cache"),
                fixture.path("cargo/registry/index"),
                fixture.path("rustup/settings.toml"),
                fixture.path("rustup/toolchains"),
            ]
        );
    }

    #[test]
    fn no_grant_covers_the_credentials_file() {
        let fixture = Fixture::new();
        let credentials = fixture.path("cargo/credentials.toml");
        let grants = fixture.grants(None);
        for path in grants.exec.iter().chain(&grants.read) {
            assert!(!credentials.starts_with(path), "{}", path.display());
        }
    }

    #[test]
    fn a_config_file_is_granted_only_without_anything_secret() {
        let fixture = Fixture::new();
        let config = fixture.path("cargo/config.toml");
        fixture.write("cargo/config.toml", "[build]\njobs = 2\n");
        assert!(fixture.grants(None).read.contains(&config));
        for secret in [
            "[registries.x]\ntoken = \"abc\"\n",
            "[http]\nproxy = \"user:pass@proxy:80\"\n",
            "[env]\nX = \"y\"\n",
        ] {
            fixture.write("cargo/config.toml", secret);
            assert!(!fixture.grants(None).read.contains(&config), "{secret}");
        }
    }

    #[test]
    fn the_workspace_file_and_the_environment_choose_among_installed_toolchains() {
        let fixture = Fixture::new();
        fixture.write(
            "ws/rust-toolchain.toml",
            "[toolchain]\nchannel = \"1.98.0\"\n",
        );
        let grants = fixture.grants(Some("nightly"));
        for name in ["1.98.0", "nightly", "stable"] {
            assert!(grants.exec.contains(&fixture.toolchain(name)), "{name}");
        }
        fixture.write("ws/rust-toolchain.toml", "[toolchain]\npath = \"/etc\"\n");
        let grants = fixture.grants(None);
        assert!(!grants.exec.contains(&PathBuf::from("/etc")));
        fixture.write("ws/rust-toolchain.toml", "../../cargo\n");
        assert_eq!(fixture.grants(None).exec.len(), 3);
    }

    #[test]
    fn a_link_grants_nothing_and_a_home_in_the_workspace_grants_nothing() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.path("private")).unwrap();
        std::fs::remove_dir(fixture.path("cargo/bin")).unwrap();
        std::os::unix::fs::symlink(fixture.path("private"), fixture.path("cargo/bin")).unwrap();
        let grants = fixture.grants(None);
        assert!(!grants.exec.contains(&fixture.path("private")));
        assert!(!grants.exec.contains(&fixture.path("cargo/bin")));

        std::fs::create_dir_all(fixture.path("ws/cargo/bin")).unwrap();
        let inside = super::grants(
            &fixture.path("ws"),
            &Installation {
                cargo_home: Some(fixture.path("ws/cargo")),
                rustup_home: None,
                toolchain: None,
            },
        );
        assert_eq!(inside, Grants::default());
    }

    #[test]
    fn nothing_is_granted_for_write() {
        let fixture = Fixture::new();
        let before = SandboxConfig::new();
        let after = grant(before.clone(), &fixture.path("ws"), Some(&fixture.path("")));
        assert_eq!(after.allowed_write_paths, before.allowed_write_paths);
    }
}
