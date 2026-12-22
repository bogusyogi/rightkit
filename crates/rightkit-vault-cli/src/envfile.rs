//! `.env`-style profiles. A value that is a secret reference becomes `Setting::Secret`;
//! every other value is `Setting::Plain`.

use crate::reference::{Reference, ReferenceError};
use std::fmt;

/// Largest accepted profile text, in bytes.
pub const MAX_PROFILE_BYTES: usize = 256 * 1024;
/// Largest accepted number of `NAME=value` entries.
pub const MAX_PROFILE_ENTRIES: usize = 200;

/// Families of names that change how a program loads code or searches for it. Refused in any
/// profile, whatever their value, as are [`FORBIDDEN_NAMES`]. No such list is complete: a profile
/// is as trusted as the command it is used with.
const FORBIDDEN_PREFIXES: &[&str] = &[
    "BASH_FUNC_",
    "CARGO_BUILD_",
    "CARGO_TARGET_",
    "COMPLUS_",
    "CORECLR_",
    "COR_",
    "DYLD_",
    "GIT_CONFIG_",
    "LD_",
    "LUA_",
    "OPENSSL_",
    "RUSTC_",
];

/// Single names refused for the same reason. npm reads `npm_config_*` in either case.
const FORBIDDEN_NAMES: &[&str] = &[
    "PATH",
    "NODE_OPTIONS",
    "PYTHONSTARTUP",
    "PYTHONPATH",
    "PERL5OPT",
    "RUBYOPT",
    "BASH_ENV",
    "ENV",
    "IFS",
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "GIT_EXTERNAL_DIFF",
    "GIT_ASKPASS",
    "GIT_EDITOR",
    "GIT_PAGER",
    "GIT_EXEC_PATH",
    "GIT_TEMPLATE_DIR",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_SYSTEM",
    "SSH_ASKPASS",
    "GCONV_PATH",
    "NODE_PATH",
    "PYTHONHOME",
    "PYTHONUSERBASE",
    "PERL5LIB",
    "PERL5DB",
    "RUBYLIB",
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "_JAVA_OPTIONS",
    "DOTNET_STARTUP_HOOKS",
    "LUA_INIT",
    "LUA_PATH",
    "PHPRC",
    "RUSTC_WRAPPER",
    "SHELLOPTS",
    "BASHOPTS",
    "PROMPT_COMMAND",
    "ZDOTDIR",
    "SSLKEYLOGFILE",
    "NPM_CONFIG_GLOBALCONFIG",
    "NPM_CONFIG_NODE_GYP",
    "NPM_CONFIG_NODE_OPTIONS",
    "NPM_CONFIG_PREFIX",
    "NPM_CONFIG_SCRIPT_SHELL",
    "NPM_CONFIG_SHELL",
    "NPM_CONFIG_USERCONFIG",
    "BROWSER",
    "APPDATA",
    "BUNDLE_GEMFILE",
    "CARGO_HOME",
    "CARGO_ENCODED_RUSTFLAGS",
    "CC",
    "CLASSPATH",
    "COMSPEC",
    "CXX",
    "DOTNET_ADDITIONAL_DEPS",
    "DOTNET_GCNAME",
    "DOTNET_SHARED_STORE",
    "EDITOR",
    "ELECTRON_RUN_AS_NODE",
    "FPATH",
    "GEM_HOME",
    "GEM_PATH",
    "GIO_EXTRA_MODULES",
    "GIT_DIR",
    "GIT_PROXY_COMMAND",
    "GIT_SEQUENCE_EDITOR",
    "GNUMAKEFLAGS",
    "GOFLAGS",
    "GRADLE_OPTS",
    "GTK_MODULES",
    "GTK_PATH",
    "HOME",
    "JAVA_OPTS",
    "JULIA_LOAD_PATH",
    "JULIA_PROJECT",
    "LESSCLOSE",
    "LESSOPEN",
    "MAKEFLAGS",
    "MANPAGER",
    "MAVEN_OPTS",
    "NPM_CONFIG_GIT",
    "PAGER",
    "PATHEXT",
    "PERL5SHELL",
    "PHP_INI_SCAN_DIR",
    "PSMODULEPATH",
    "PYTHONBREAKPOINT",
    "PYTHONEXECUTABLE",
    "PYTHONINSPECT",
    "PYTHONPLATLIBDIR",
    "PYTHONPYCACHEPREFIX",
    "PYTHONWARNINGS",
    "QT_PLUGIN_PATH",
    "QT_QPA_PLATFORM_PLUGIN_PATH",
    "QML2_IMPORT_PATH",
    "R_ENVIRON",
    "R_ENVIRON_USER",
    "R_PROFILE",
    "R_PROFILE_USER",
    "RUBYSHELL",
    "RUSTC",
    "RUSTDOC",
    "RUSTDOCFLAGS",
    "RUSTFLAGS",
    "SHELL",
    "SYSTEMROOT",
    "TCLLIBPATH",
    "USERPROFILE",
    "VISUAL",
    "XDG_CONFIG_HOME",
];

/// One parsed profile: entries in file order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    entries: Vec<Entry>,
}

impl Profile {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

/// One `NAME=value` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    name: String,
    setting: Setting,
}

impl Entry {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn setting(&self) -> &Setting {
        &self.setting
    }
}

/// The value of one entry.
#[derive(Clone, PartialEq, Eq)]
pub enum Setting {
    Plain(String),
    Secret(Reference),
}

impl fmt::Debug for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plain(text) => write!(f, "Plain({} bytes)", text.len()),
            Self::Secret(reference) => write!(f, "Secret({reference:?})"),
        }
    }
}

/// Why a profile was refused. Errors carry line numbers and fixed reasons, never line text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvError {
    TooLarge,
    TooManyEntries,
    Line { line: usize, reason: &'static str },
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "profile is larger than {MAX_PROFILE_BYTES} bytes"),
            Self::TooManyEntries => {
                write!(f, "profile has more than {MAX_PROFILE_ENTRIES} entries")
            }
            Self::Line { line, reason } => write!(f, "profile line {line}: {reason}"),
        }
    }
}

impl std::error::Error for EnvError {}

/// Parses a profile. `scheme` is the reference scheme, for example `<scheme>://item/field`.
pub fn parse(text: &str, scheme: &str) -> Result<Profile, EnvError> {
    if text.len() > MAX_PROFILE_BYTES {
        return Err(EnvError::TooLarge);
    }
    let secret_prefix = format!("{scheme}://");
    let mut entries: Vec<Entry> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let refuse = |reason: &'static str| EnvError::Line {
            line: line_no,
            reason,
        };
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.chars().any(char::is_control) {
            return Err(refuse("control character"));
        }
        let body = match line.strip_prefix("export ") {
            Some(rest) => rest.trim_start(),
            None => line,
        };
        let (name, value) = body
            .split_once('=')
            .ok_or_else(|| refuse("expected NAME=value"))?;
        let name = name.trim_end();
        if !valid_name(name) {
            return Err(refuse("invalid variable name"));
        }
        if forbidden_name(name) {
            return Err(refuse("variable name is not allowed in a profile"));
        }
        if entries
            .iter()
            .any(|entry| entry.name.eq_ignore_ascii_case(name))
        {
            return Err(refuse("duplicate variable name"));
        }
        if entries.len() >= MAX_PROFILE_ENTRIES {
            return Err(EnvError::TooManyEntries);
        }
        let value = parse_value(value.trim_start()).ok_or_else(|| refuse("bad value quoting"))?;
        let setting = if value.starts_with(secret_prefix.as_str()) {
            Setting::Secret(
                Reference::parse(&value, scheme).map_err(|error: ReferenceError| {
                    refuse(match error {
                        ReferenceError::TooLong => "secret reference is too long",
                        _ => "secret reference is malformed",
                    })
                })?,
            )
        } else {
            Setting::Plain(value)
        };
        entries.push(Entry {
            name: name.to_owned(),
            setting,
        });
    }
    Ok(Profile { entries })
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn forbidden_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    FORBIDDEN_PREFIXES
        .iter()
        .any(|family| upper.starts_with(family))
        || FORBIDDEN_NAMES.contains(&upper.as_str())
}

/// Reads one value: single or double quoted (literal inside the quotes, optional trailing
/// comment), or unquoted with an optional ` #` comment.
fn parse_value(text: &str) -> Option<String> {
    for quote in ['"', '\''] {
        if let Some(rest) = text.strip_prefix(quote) {
            let (inner, tail) = rest.split_once(quote)?;
            let tail = tail.trim();
            if tail.is_empty() || tail.starts_with('#') {
                return Some(inner.to_owned());
            }
            return None;
        }
    }
    let value = match text.split_once(" #") {
        Some((before, _)) => before,
        None => text,
    };
    Some(value.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const SCHEME: &str = "example";

    fn refused_at(text: &str) -> Option<usize> {
        match parse(text, SCHEME) {
            Err(EnvError::Line { line, .. }) => Some(line),
            _ => None,
        }
    }

    #[test]
    fn names_that_load_code_are_refused_in_any_case() {
        for name in [
            "OPENSSL_CONF",
            "LUA_CPATH",
            "LUA_INIT_5_4",
            "CORECLR_PROFILER_PATH",
            "RUSTC_WORKSPACE_WRAPPER",
            "npm_config_node_options",
            "Git_Config_Key_0",
        ] {
            assert_eq!(refused_at(&format!("{name}=x")), Some(1), "{name}");
        }
        for name in ["API_URL", "NPM_CONFIG_REGISTRY", "CARGO_REGISTRY_TOKEN"] {
            assert_eq!(refused_at(&format!("{name}=x")), None, "{name}");
        }
    }

    #[test]
    fn parses_quotes_comments_export_and_secrets() -> TestResult {
        let text = "# comment\n\
            export PLAIN_ONE=\"two words\"\n\
            PLAIN_TWO='single quoted'\n\
            PLAIN_THREE=bare value # trailing\n\
            SECRET_ONE=example://vault/item/password\n\
            SECRET_TWO=\"example://item/totp\"\n";
        let profile = parse(text, SCHEME)?;
        let entries = profile.entries();
        assert_eq!(entries.len(), 5);
        let first = entries.first().ok_or("missing first entry")?;
        assert_eq!(first.name(), "PLAIN_ONE");
        assert_eq!(first.setting(), &Setting::Plain("two words".to_owned()));
        let second = entries.get(1).ok_or("missing second entry")?;
        assert_eq!(
            second.setting(),
            &Setting::Plain("single quoted".to_owned())
        );
        let third = entries.get(2).ok_or("missing third entry")?;
        assert_eq!(third.setting(), &Setting::Plain("bare value".to_owned()));
        let fourth = entries.get(3).ok_or("missing fourth entry")?;
        let expected = Reference {
            collection: Some("vault".to_owned()),
            item: "item".to_owned(),
            field: "password".to_owned(),
        };
        assert_eq!(fourth.setting(), &Setting::Secret(expected));
        let fifth = entries.get(4).ok_or("missing fifth entry")?;
        assert!(matches!(fifth.setting(), Setting::Secret(_)));
        Ok(())
    }

    #[test]
    fn refuses_duplicate_keys_case_insensitively() {
        assert_eq!(refused_at("A=1\na=2"), Some(2));
    }

    #[test]
    fn refuses_invalid_names() {
        assert_eq!(refused_at("1A=x"), Some(1));
        assert_eq!(refused_at("BAD-NAME=x"), Some(1));
        assert_eq!(refused_at("=x"), Some(1));
    }

    #[test]
    fn refuses_code_loading_names_whatever_the_value() {
        let names = [
            "LD_PRELOAD",
            "ld_library_path",
            "DYLD_INSERT_LIBRARIES",
            "PATH",
            "path",
            "NODE_OPTIONS",
            "PYTHONSTARTUP",
            "PYTHONPATH",
            "PERL5OPT",
            "RUBYOPT",
            "BASH_ENV",
            "ENV",
            "IFS",
            "GIT_SSH_COMMAND",
            "GCONV_PATH",
        ];
        for name in names {
            let plain = format!("{name}=value");
            let secret = format!("{name}=example://item/field");
            assert_eq!(refused_at(&plain), Some(1), "{name}");
            assert_eq!(refused_at(&secret), Some(1), "{name}");
        }
    }

    #[test]
    fn refuses_bad_quotes_and_bad_references() {
        assert_eq!(refused_at("A=\"unterminated"), Some(1));
        assert_eq!(refused_at("A=\"x\" trailing"), Some(1));
        assert_eq!(refused_at("A=example://only"), Some(1));
        assert_eq!(refused_at("A=example://a//b"), Some(1));
    }

    #[test]
    fn refuses_entry_count_and_size() {
        let mut text = String::new();
        for index in 0..=MAX_PROFILE_ENTRIES {
            text.push_str(&format!("NAME_{index}=v\n"));
        }
        assert_eq!(parse(&text, SCHEME).err(), Some(EnvError::TooManyEntries));
        let big = "A=".to_owned() + &"x".repeat(MAX_PROFILE_BYTES);
        assert_eq!(parse(&big, SCHEME).err(), Some(EnvError::TooLarge));
    }
}
