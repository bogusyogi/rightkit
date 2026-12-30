use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

/// Workspace state folder name (with its leading dot) until the host calls
/// [`set_state_dir_name`]. The folder's `runtime` subdirectory holds the daemon discovery file
/// (it carries the API token), so `**/<state-dir>/runtime/**` is denied for read and write.
pub const DEFAULT_STATE_DIR_NAME: &str = ".rightkit";

static HOST_STATE_DIR_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Set the host's workspace state folder name, with its leading dot (for example `.myapp`).
/// Call once at startup before any engine or [`DenyGlobSet`] is built; returns `false` (and
/// changes nothing) if a name was already set or `name` is empty. Hosts that also use
/// `rightkit-agent-config` set the same name there through its own `set_state_dir_name`.
pub fn set_state_dir_name(name: &str) -> bool {
    !name.is_empty() && HOST_STATE_DIR_NAME.set(name.to_string()).is_ok()
}

/// The workspace state folder name in effect.
pub fn state_dir_name() -> &'static str {
    HOST_STATE_DIR_NAME
        .get()
        .map(String::as_str)
        .unwrap_or(DEFAULT_STATE_DIR_NAME)
}

/// The glob that denies the state folder's `runtime` directory (`**/<state-dir>/runtime/**`).
fn runtime_deny_glob() -> String {
    format!("**/{}/runtime/**", state_dir_name())
}

/// [`DEFAULT_READ_DENY`] with the runtime glob of the state folder in effect
/// ([`state_dir_name`]). Equal to [`DEFAULT_READ_DENY`] until the host sets a name.
pub fn default_read_deny() -> Vec<String> {
    with_runtime_glob(DEFAULT_READ_DENY)
}

/// [`DEFAULT_WRITE_DENY`] with the runtime glob of the state folder in effect
/// ([`state_dir_name`]). Equal to [`DEFAULT_WRITE_DENY`] until the host sets a name.
pub fn default_write_deny() -> Vec<String> {
    with_runtime_glob(DEFAULT_WRITE_DENY)
}

/// Start-up check that both deny lists in effect protect the runtime folder of `state_dir` and no
/// longer name the default one. Panics otherwise.
pub fn assert_runtime_deny_in_effect(state_dir: &str) {
    let ours = format!("**/{state_dir}/runtime/**");
    let theirs = "**/.rightkit/runtime/**";
    for (list, name) in [
        (default_read_deny(), "read"),
        (default_write_deny(), "write"),
    ] {
        assert!(
            list.contains(&ours) && !list.iter().any(|glob| glob == theirs),
            "the {name} deny list must hold {ours} and not {theirs}: {list:?}"
        );
    }
}

fn with_runtime_glob(list: &[&str]) -> Vec<String> {
    list.iter()
        .map(|s| {
            if *s == "**/.rightkit/runtime/**" {
                runtime_deny_glob()
            } else {
                s.to_string()
            }
        })
        .collect()
}

/// Default paths that are always denied for reads (with the default state folder
/// `.rightkit`; see [`default_read_deny`] for the list in effect). This is the *only*
/// filesystem protection on macOS/Windows (Landlock is Linux-only), so the list
/// covers the common cloud/package/key credential stores, not just `.ssh`/`.env`.
pub const DEFAULT_READ_DENY: &[&str] = &[
    "**/.ssh/**",
    "**/AppData/**",
    "**/.env",
    "**/.env.local",
    "**/.env.*.local",
    "**/.env.development",
    "**/.env.staging",
    "**/.env.production",
    "**/.env.test",
    "**/*secret*",
    "**/*credential*",
    // Cloud provider credentials
    "**/.aws/**",
    "**/.config/gcloud/**",
    "**/.azure/**",
    "**/.kube/config",
    "**/.docker/config.json",
    // Package-registry / network auth
    "**/.npmrc",
    "**/.pypirc",
    "**/.netrc",
    // Key material
    "**/.gnupg/**",
    "**/*.pem",
    "**/*.key",
    "**/*.p12",
    "**/*.pfx",
    "**/*.jks",
    // Host runtime credentials (daemon discovery file carries the API token); the last entry follows `set_state_dir_name`
    "**/daemon.port",
    "**/daemon.lock",
    "**/.rightkit/runtime/**",
];

/// Default paths that are always denied for writes (with the default state folder
/// `.rightkit`; see [`default_write_deny`] for the list in effect). Beyond VCS/build internals,
/// this blocks shell-init and auth files an agent could use to persist itself.
pub const DEFAULT_WRITE_DENY: &[&str] = &[
    ".git/**",
    "**/.git/**",
    "**/.env",
    "**/.env.local",
    "**/.env.*.local",
    "**/.env.development",
    "**/.env.staging",
    "**/.env.production",
    "**/.env.test",
    "**/node_modules/**",
    "**/target/**",
    // Shell init / persistence vectors
    "**/.bashrc",
    "**/.zshrc",
    "**/.profile",
    "**/.bash_profile",
    "**/.gitconfig",
    "**/authorized_keys",
    // Host runtime credentials / owning-process state; the last entry follows `set_state_dir_name`
    "**/daemon.port",
    "**/daemon.lock",
    "**/.rightkit/runtime/**",
];

/// The subset of [`DEFAULT_READ_DENY`] the Linux shell sandbox withholds from the
/// Landlock ruleset, matched on a workspace-relative path: `.env`, `*.pem`,
/// `daemon.port`, `daemon.lock` (files) and `<state-dir>/runtime` (directory), where the
/// state folder is `.rightkit` until the host calls [`set_state_dir_name`].
/// Names compare case-insensitively, like the globs. The state folder is the one in
/// effect ([`state_dir_name`]); [`shell_withholds_read_in`] takes the name explicitly.
///
/// `*secret*`, `*credential*` and `*.key` are excluded on purpose: they match source
/// files and directories (`secrets.rs`, `credentials.go`, `foo.key` fixtures), and
/// withholding those would break compilers and test runners.
pub fn shell_withholds_read(rel: &std::path::Path, is_dir: bool) -> bool {
    shell_withholds_read_in(rel, is_dir, state_dir_name())
}

/// [`shell_withholds_read`] for a host whose runtime directory lives under
/// `state_dir_name` (for example `.coderight`) instead of `.rightkit`.
pub fn shell_withholds_read_in(rel: &std::path::Path, is_dir: bool, state_dir_name: &str) -> bool {
    let Some(name) = rel.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if is_dir {
        return name.eq_ignore_ascii_case("runtime")
            && rel
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(state_dir_name));
    }
    let name = name.to_ascii_lowercase();
    is_env_file(&name) || name == "daemon.port" || name == "daemon.lock" || name.ends_with(".pem")
}

/// The `.env` names of the deny lists; `.env.example` and the like stay readable.
fn is_env_file(name: &str) -> bool {
    matches!(
        name,
        ".env"
            | ".env.local"
            | ".env.development"
            | ".env.staging"
            | ".env.production"
            | ".env.test"
    ) || (name.starts_with(".env.") && name.ends_with(".local"))
}

/// Error type for deny-glob construction.
#[derive(Debug, thiserror::Error)]
pub enum DenyGlobError {
    #[error("invalid glob pattern '{pattern}': {source}")]
    InvalidGlob {
        pattern: String,
        #[source]
        source: globset::Error,
    },
    /// File tools match a workspace-relative spelling, so an absolute glob never matched a
    /// workspace file while looking like a protection. It is refused instead.
    #[error(
        "deny glob '{pattern}' is an absolute path, but deny globs match workspace-relative \
         paths; write '**/{suggestion}' instead"
    )]
    AbsolutePattern { pattern: String, suggestion: String },
}

/// Path deny lists (spec §13). Secrets and VCS internals are blocked regardless of mode/trust —
/// the most-restrictive backstop. Globs are matched case-insensitively against a
/// forward-slash-normalized path.
///
/// Note: `globset` handles `**/` and `**` with case-insensitive matching, closely mirroring
/// the C# hand-rolled regex translation. The C# engine also treated `**/` as "any number of
/// directories *including none*" — `globset` does the same when building globs with
/// `case_insensitive(true)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DenyGlobSet {
    read_patterns: Vec<String>,
    write_patterns: Vec<String>,
    #[serde(skip)]
    read_set: Option<GlobSet>,
    #[serde(skip)]
    write_set: Option<GlobSet>,
}

impl DenyGlobSet {
    /// Every read-deny pattern this set matches on, defaults included and in build order, so a
    /// host can report which ones it cannot enforce on a given platform. Subtract
    /// [`default_read_deny`] to get the user-configured ones alone.
    #[must_use]
    pub fn read_patterns(&self) -> &[String] {
        &self.read_patterns
    }

    /// Every write-deny pattern this set matches on, the counterpart of [`Self::read_patterns`].
    #[must_use]
    pub fn write_patterns(&self) -> &[String] {
        &self.write_patterns
    }

    /// Build with the default deny lists.
    pub fn new() -> Self {
        Self::with_patterns(default_read_deny(), default_write_deny())
            .expect("default deny globs are always valid")
    }

    /// Default lists extended with user-configured patterns (`[permissions]
    /// deny-read-globs` / `deny-write-globs`). Defaults are never removed.
    pub fn with_additional_patterns(
        extra_read: impl IntoIterator<Item = String>,
        extra_write: impl IntoIterator<Item = String>,
    ) -> Result<Self, DenyGlobError> {
        Self::with_patterns(
            default_read_deny().into_iter().chain(extra_read),
            default_write_deny().into_iter().chain(extra_write),
        )
    }

    /// Build from custom pattern lists. Returns an error if any pattern is invalid.
    pub fn with_patterns(
        read_deny: impl IntoIterator<Item = String>,
        write_deny: impl IntoIterator<Item = String>,
    ) -> Result<Self, DenyGlobError> {
        let read_patterns: Vec<String> = read_deny.into_iter().collect();
        let write_patterns: Vec<String> = write_deny.into_iter().collect();

        if let Some(pattern) = read_patterns
            .iter()
            .chain(&write_patterns)
            .find(|pattern| is_absolute_pattern(pattern))
        {
            let normalized = pattern.replace('\\', "/");
            let suggestion = normalized
                .rsplit('/')
                .find(|segment| !segment.is_empty())
                .unwrap_or("*")
                .to_string();
            return Err(DenyGlobError::AbsolutePattern {
                pattern: pattern.clone(),
                suggestion,
            });
        }

        let read_set = build_glob_set(&read_patterns, true)?;
        let write_set = build_glob_set(&write_patterns, true)?;

        Ok(Self {
            read_patterns,
            write_patterns,
            read_set: Some(read_set),
            write_set: Some(write_set),
        })
    }

    /// Returns `true` if `path` matches any read-deny glob.
    pub fn is_read_denied(&self, path: &str) -> bool {
        self.read_set
            .as_ref()
            .map(|s| spellings(path).iter().any(|p| s.is_match(p)))
            .unwrap_or(false)
    }

    /// Returns `true` if `path` matches any write-deny glob.
    pub fn is_write_denied(&self, path: &str) -> bool {
        self.write_set
            .as_ref()
            .map(|s| spellings(path).iter().any(|p| s.is_match(p)))
            .unwrap_or(false)
    }

    /// Returns the first matching write-deny glob pattern string, or `None`.
    pub fn first_write_match(&self, path: &str) -> Option<&str> {
        first_match(&self.write_patterns, self.write_set.as_ref()?, path)
    }

    /// Returns the first matching read-deny glob pattern string, or `None`.
    pub fn first_read_match(&self, path: &str) -> Option<&str> {
        first_match(&self.read_patterns, self.read_set.as_ref()?, path)
    }
}

impl Default for DenyGlobSet {
    fn default() -> Self {
        Self::new()
    }
}

// Normalize a path: convert backslashes to forward slashes, strip a leading `./`.
fn normalize(path: &str) -> std::borrow::Cow<'_, str> {
    let p = if path.contains('\\') {
        std::borrow::Cow::Owned(path.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(path)
    };

    match p.strip_prefix("./") {
        Some(rest) => std::borrow::Cow::Owned(rest.to_string()),
        None => p,
    }
}

/// Whether `text` is written from the top of a disk: `/x`, `\x`, `C:\x`.
pub(crate) fn starts_at_the_top(text: &str) -> bool {
    text.starts_with(['/', '\\']) || text.as_bytes().get(1) == Some(&b':')
}

/// What the deny globs test for `path`. Each spelling can only add a denial.
fn spellings(path: &str) -> Vec<String> {
    let normal = normalize(path).into_owned();
    let collapsed = collapse_dots(&normal);
    let mut all = vec![normal, collapsed];
    all.extend(collapse_dots_as_named(path));
    all
}

/// Off Windows `\` is a character of a name, so `x\y/..` leaves no `x` behind: `path` collapsed
/// with `\` kept, where that is another spelling. Only a deny may test it.
pub(crate) fn collapse_dots_as_named(path: &str) -> Option<String> {
    (!cfg!(windows) && path.contains('\\')).then(|| collapse(path))
}

/// `path` as the disk opens it, without `.`, `..` and doubled slashes: what an Allow must cover.
/// Off Windows `/` is the only separator. On Windows `\` is one too, `..` cannot leave a drive, and
/// a leading `//` names another computer.
pub(crate) fn opened_spelling(path: &str) -> String {
    if !cfg!(windows) {
        return collapse(path);
    }
    let path = path.replace('\\', "/");
    let (head, rest) = match path.as_bytes() {
        [_, b':', ..] => path.split_at(2),
        [b'/', b'/', ..] => path.split_at(1),
        _ => ("", path.as_str()),
    };
    format!("{head}{}", collapse(rest))
}

/// Lexically collapse `.`, `..` and repeated slashes so `a/../.env` or
/// `x//.git/config` cannot dodge a glob. Callers test BOTH the raw and the
/// collapsed form, so collapsing can only add denials, never remove one.
pub(crate) fn collapse_dots(path: &str) -> String {
    collapse(&path.replace('\\', "/"))
}

/// [`collapse_dots`] with `/` as the only separator.
fn collapse(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if matches!(parts.last(), Some(last) if *last != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// Compiled sets by their patterns. Every session and every tool call without configured patterns
/// asks for the default lists again, and compiling them takes milliseconds.
type CompiledSets = std::collections::HashMap<(Vec<String>, bool), GlobSet>;
static COMPILED_SETS: std::sync::LazyLock<std::sync::Mutex<CompiledSets>> =
    std::sync::LazyLock::new(Default::default);
const KEPT_SETS: usize = 64;

/// The `GlobSet` of a slice of pattern strings, compiled once per list. A `GlobSet` never changes
/// and its clones share the compiled matcher.
fn build_glob_set(patterns: &[String], case_insensitive: bool) -> Result<GlobSet, DenyGlobError> {
    let key = (patterns.to_vec(), case_insensitive);
    let sets = || {
        COMPILED_SETS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if let Some(set) = sets().get(&key) {
        return Ok(set.clone());
    }
    let set = compile_glob_set(patterns, case_insensitive)?;
    let mut kept = sets();
    if kept.len() >= KEPT_SETS {
        kept.clear();
    }
    kept.insert(key, set.clone());
    Ok(set)
}

fn compile_glob_set(patterns: &[String], case_insensitive: bool) -> Result<GlobSet, DenyGlobError> {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        // Honor case-insensitivity at glob-build time so a write to `.ENV` is still
        // caught by `**/.env` — critical on Windows/macOS, where the FS treats
        // `.ENV` and `.env` as the same secret file but a case-sensitive glob would
        // not, letting a model dodge the deny by varying case.
        let glob = GlobBuilder::new(pat)
            .case_insensitive(case_insensitive)
            .build()
            .map_err(|e| DenyGlobError::InvalidGlob {
                pattern: pat.clone(),
                source: e,
            })?;
        builder.add(glob);
    }
    builder.build().map_err(|e| DenyGlobError::InvalidGlob {
        pattern: "<set>".to_string(),
        source: e,
    })
}

/// Walk each pattern individually to find which one first fires.
/// `globset` doesn't expose which pattern matched in a set, so we check one-by-one.
fn first_match<'a>(patterns: &'a [String], set: &GlobSet, path: &str) -> Option<&'a str> {
    let spellings = spellings(path);
    // Fast path: does anything match at all?
    if !spellings.iter().any(|p| set.is_match(p)) {
        return None;
    }
    // Slow path: find first individual pattern.
    for pattern in patterns {
        // Build a single-pattern glob set to check.
        if let Ok(g) = GlobBuilder::new(pattern).case_insensitive(true).build() {
            let m = g.compile_matcher();
            if spellings.iter().any(|p| m.is_match(p)) {
                return Some(pattern.as_str());
            }
        }
    }
    None
}

/// True for a glob written as an absolute path: a leading `/` or `\\`, or a drive prefix such
/// as `C:/` or `C:\\`.
fn is_absolute_pattern(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    matches!(bytes.first(), Some(b'/' | b'\\'))
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_dot_and_double_slash_cannot_dodge_a_deny_glob() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied("src/../.git/config"));
        assert!(dgs.is_write_denied("src//.git//config"));
        assert!(dgs.is_read_denied("a/b/../../.ssh/id_rsa"));
        assert!(dgs.is_read_denied("work\\..\\.aws\\credentials"));
        assert!(!dgs.is_write_denied("src/../lib/main.rs"));
        // These match a read glob only once `..` is collapsed.
        assert!(dgs.is_read_denied("home/.kube/cache/../config"));
        assert!(dgs.is_read_denied("home\\.docker\\cache\\..\\config.json"));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_backslash_in_a_name_cannot_dodge_a_deny_glob() {
        let secrets = vec!["secrets/**".to_string()];
        let dgs = DenyGlobSet::with_patterns(secrets.clone(), secrets).unwrap();
        let path = "x\\y/../secrets/key";
        assert!(dgs.is_read_denied(path));
        assert!(dgs.is_write_denied(path));
        assert_eq!(dgs.first_read_match(path), Some("secrets/**"));
        assert_eq!(dgs.first_write_match(path), Some("secrets/**"));
    }

    #[test]
    fn runtime_credential_files_are_denied_for_read_and_write() {
        let dgs = DenyGlobSet::new();
        for path in [
            "home/.rightkit/daemon.port",
            "state/daemon.lock",
            "w/.rightkit/runtime/token",
        ] {
            assert!(dgs.is_read_denied(path), "read {path}");
            assert!(dgs.is_write_denied(path), "write {path}");
        }
    }

    #[test]
    fn glob_matching_dot_env_at_root() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied(".env"));
        assert!(dgs.is_write_denied("config/.env"));
        assert!(dgs.is_write_denied("deep/nested/.env"));
        assert!(!dgs.is_write_denied("environment.txt"));
    }

    #[test]
    fn glob_matching_git_dir() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied(".git/config"));
        assert!(dgs.is_write_denied(".git/hooks/pre-commit"));
        assert!(!dgs.is_write_denied("mygit/config"));
    }

    #[test]
    fn glob_matching_node_modules() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied("a/node_modules/b/c.js"));
        assert!(!dgs.is_write_denied("src/app/main.cs"));
    }

    #[test]
    fn glob_matching_target_dir() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied("engine/target/debug/out"));
    }

    #[test]
    fn glob_read_deny_ssh() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_read_denied(".ssh/id_rsa"));
        assert!(dgs.is_read_denied("home/user/.ssh/known_hosts"));
    }

    #[test]
    fn deny_globs_are_case_insensitive() {
        // On Windows/macOS `.ENV` is the same file as `.env`; a case-sensitive glob
        // would let a model dodge the `**/.env` deny by varying case.
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied(".ENV"));
        assert!(dgs.is_write_denied("config/.Env"));
        assert!(dgs.is_read_denied(".SSH/id_rsa"));
        assert!(dgs.is_read_denied("Home/User/.Ssh/known_hosts"));
        assert_eq!(dgs.first_write_match(".ENV"), Some("**/.env"));
    }

    #[test]
    fn glob_read_deny_env() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_read_denied(".env"));
        assert!(dgs.is_read_denied("config/.env"));
    }

    #[test]
    fn env_files_with_a_suffix_are_protected_and_templates_are_not() {
        let dgs = DenyGlobSet::new();
        for (path, denied) in [
            (".env.local", true),
            ("web/.env.production", true),
            (".env.development.local", true),
            (".env.staging", true),
            (".ENV.Test", true),
            (".env.example", false),
            (".env.sample", false),
            (".env.template", false),
        ] {
            assert_eq!(dgs.is_read_denied(path), denied, "read {path}");
            assert_eq!(dgs.is_write_denied(path), denied, "write {path}");
            let shell = shell_withholds_read(std::path::Path::new(path), false);
            assert_eq!(shell, denied, "shell {path}");
        }
    }

    #[test]
    fn glob_read_deny_secret_pattern() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_read_denied("mysecretfile.txt"));
        assert!(dgs.is_read_denied("credentials.json"));
    }

    #[test]
    fn first_write_match_returns_pattern_name() {
        let dgs = DenyGlobSet::new();
        assert_eq!(dgs.first_write_match(".env"), Some("**/.env"));
        assert_eq!(dgs.first_write_match(".git/config"), Some(".git/**"));
        assert_eq!(dgs.first_write_match("safe.rs"), None);
    }

    #[test]
    fn first_read_match_returns_pattern_name() {
        let dgs = DenyGlobSet::new();
        assert_eq!(dgs.first_read_match(".env"), Some("**/.env"));
        assert_eq!(dgs.first_read_match("safe.rs"), None);
    }

    #[test]
    fn custom_patterns() {
        let dgs = DenyGlobSet::with_patterns(
            vec!["**/*.secret".to_string()],
            vec!["**/*.lock".to_string()],
        )
        .unwrap();
        assert!(dgs.is_read_denied("my.secret"));
        assert!(!dgs.is_read_denied("my.txt"));
        assert!(dgs.is_write_denied("Cargo.lock"));
        assert!(!dgs.is_write_denied("Cargo.toml"));
    }

    #[test]
    fn custom_patterns_do_not_inherit_defaults() {
        let dgs = DenyGlobSet::with_patterns(Vec::<String>::new(), Vec::<String>::new()).unwrap();

        assert!(!dgs.is_read_denied(".env"));
        assert!(!dgs.is_write_denied(".git/config"));
    }

    #[test]
    fn invalid_custom_pattern_reports_the_pattern() {
        let err = DenyGlobSet::with_patterns(vec!["[".to_string()], Vec::<String>::new())
            .expect_err("invalid glob should fail");

        assert!(matches!(
            err,
            DenyGlobError::InvalidGlob { ref pattern, .. } if pattern == "["
        ));
    }

    #[test]
    fn first_match_respects_custom_pattern_order() {
        let dgs = DenyGlobSet::with_patterns(
            Vec::<String>::new(),
            vec!["**/*.rs".to_string(), "src/**".to_string()],
        )
        .unwrap();

        assert_eq!(dgs.first_write_match("src/lib.rs"), Some("**/*.rs"));

        // Listed the other way round, so sorting the patterns cannot stand in.
        let reversed = DenyGlobSet::with_patterns(
            Vec::<String>::new(),
            vec!["src/**".to_string(), "**/*.rs".to_string()],
        )
        .unwrap();
        assert_eq!(reversed.first_write_match("src/lib.rs"), Some("src/**"));
    }

    #[test]
    fn read_and_write_lists_are_independent() {
        let dgs = DenyGlobSet::with_patterns(
            vec!["secrets/**".to_string()],
            vec!["build/**".to_string()],
        )
        .unwrap();

        assert!(dgs.is_read_denied("secrets/token.txt"));
        assert!(!dgs.is_write_denied("secrets/token.txt"));
        assert!(dgs.is_write_denied("build/out.txt"));
        assert!(!dgs.is_read_denied("build/out.txt"));
    }

    #[test]
    fn glob_matching_ported_from_csharp_tests() {
        // Mirrors the C# [Theory] in PermissionEngineTests.
        // **/.env matches .env (root)
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied(".env"));
        // **/.env matches deep/nested/.env
        assert!(dgs.is_write_denied("deep/nested/.env"));
        // **/.env does NOT match environment.txt
        assert!(!dgs.is_write_denied("environment.txt"));
        // .git/** matches .git/hooks/pre-commit
        assert!(dgs.is_write_denied(".git/hooks/pre-commit"));
        // **/node_modules/** matches a/node_modules/b/c.js
        assert!(dgs.is_write_denied("a/node_modules/b/c.js"));
    }

    #[test]
    fn glob_read_deny_cloud_and_key_material() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_read_denied("home/user/.aws/config"));
        assert!(dgs.is_read_denied("home/user/.aws/credentials"));
        assert!(dgs.is_read_denied(".config/gcloud/application_default_credentials.json"));
        assert!(dgs.is_read_denied("home/user/.azure/accessTokens.json"));
        assert!(dgs.is_read_denied(".kube/config"));
        assert!(dgs.is_read_denied("home/.docker/config.json"));
        assert!(dgs.is_read_denied(".npmrc"));
        assert!(dgs.is_read_denied("home/.pypirc"));
        assert!(dgs.is_read_denied(".netrc"));
        assert!(dgs.is_read_denied("home/.gnupg/secring.gpg"));
        assert!(dgs.is_read_denied("certs/server.pem"));
        assert!(dgs.is_read_denied("keys/id_ed25519.key"));
        assert!(dgs.is_read_denied("store.p12"));
        assert!(dgs.is_read_denied("keystore.jks"));
        // Non-secret files in the same project still readable.
        assert!(!dgs.is_read_denied("src/main.rs"));
        assert!(!dgs.is_read_denied("README.md"));
    }

    #[test]
    fn glob_write_deny_shell_init_and_persistence() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied("home/user/.bashrc"));
        assert!(dgs.is_write_denied(".zshrc"));
        assert!(dgs.is_write_denied("home/.profile"));
        assert!(dgs.is_write_denied(".bash_profile"));
        assert!(dgs.is_write_denied("home/.gitconfig"));
        assert!(dgs.is_write_denied("home/user/.ssh/authorized_keys"));
        assert!(!dgs.is_write_denied("src/app.rs"));
    }

    #[test]
    fn backslash_paths_normalized() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied(".git\\hooks\\pre-commit"));
        assert!(dgs.is_write_denied("a\\node_modules\\b\\c.js"));
    }

    #[test]
    fn leading_dot_slash_stripped() {
        let dgs = DenyGlobSet::new();
        assert!(dgs.is_write_denied("./.env"));
        assert!(dgs.is_write_denied("./.git/config"));
        // An anchored pattern, unlike `**/.env`, does not match through a leading `./`.
        let anchored =
            DenyGlobSet::with_patterns(Vec::<String>::new(), vec!["build/**".to_string()]).unwrap();
        assert!(anchored.is_write_denied("./build/out.txt"));
    }
}
