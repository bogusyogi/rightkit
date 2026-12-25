//! A packaged skill library: the format rules every skill must meet, and the manifest that names
//! each skill with the digest of its files. [`package`] builds the archive and its release record.
//!
//! The library folder holds `library/<domain>/<name>/SKILL.md`, `library/_shared/`, the host's
//! command skills under `skills/<name>/`, its own tools under `bin/`, and a `package.json` with the
//! release `version` and `visibility`. The host passes its name lists as [`LibraryNames`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use rightkit_fs::digest::sha256_bytes;
use serde::{Deserialize, Serialize};

use crate::manifest::strict::{self, Value};

pub mod package;

/// The largest skill body, in bytes.
pub const SKILL_BODY_LIMIT: usize = 3072;
/// The longest description, in characters, of a skill of tier `always`.
pub const ALWAYS_DESCRIPTION_LIMIT: usize = 200;
/// The longest description, in characters, of every other skill.
pub const DESCRIPTION_LIMIT: usize = 140;
pub const TIERS: [&str; 5] = ["always", "domain", "paths", "user-only", "alias"];
pub const VISIBILITIES: [&str; 3] = ["unconfirmed", "public", "private"];

const TOP_KEYS: [&str; 9] = [
    "name",
    "description",
    "disable-model-invocation",
    "paths",
    "allowed-tools",
    "argument-hint",
    "context",
    "agent",
    "metadata",
];
const HOST_KEYS: [&str; 9] = [
    "domain",
    "tier",
    "triggers",
    "roles",
    "alias_of",
    "version",
    "effects",
    "host_requirements",
    "phone_capable",
];
const LIBRARY_KEYS: [&str; 4] = ["version", "effects", "host_requirements", "phone_capable"];
const CODE_EXT: [&str; 8] = [".js", ".mjs", ".cjs", ".ts", ".py", ".sh", ".ps1", ".cmd"];
const SKIP_NAMES: [&str; 2] = [".DS_Store", "Thumbs.db"];
const SKIP_DIR: &str = "__pycache__";
const SKIP_EXT: &str = ".pyc";

/// What the host calls things. Every field is required, so a missing list fails instead of
/// allowing nothing or everything.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryNames {
    /// `package.name` of the manifest.
    pub package_name: String,
    /// `package.stand_in` of the manifest.
    pub package_format: String,
    /// The release version when `package.json` states no valid one.
    pub default_version: String,
    /// The prefix of every rule id, as in `<prefix>-R02`.
    pub rule_prefix: String,
    /// The host's `metadata.<namespace>` mapping, also the namespace an alias body names.
    pub namespace: String,
    /// The prefix of the host's own tools in `allowed-tools` and `bin/`.
    pub tool_prefix: String,
    pub domains: Vec<String>,
    /// Alias skill name to the skill it stands for.
    pub aliases: BTreeMap<String, String>,
    /// The skills allowed under `skills/`.
    pub commands: Vec<String>,
    pub roles: Vec<String>,
    /// The host's tools, besides those in `bin/`.
    pub tools: Vec<String>,
}

impl LibraryNames {
    /// Read the names from a JSON file.
    pub fn load(path: &Path) -> Result<Self, LibraryError> {
        let text = fs::read(path).map_err(|e| LibraryError::io(path, e))?;
        serde_json::from_slice(&text)
            .map_err(|e| LibraryError::Invalid(format!("{}: {e}", slash(path))))
    }

    fn rule(&self, number: u8) -> String {
        format!("{}-R{number:02}", self.rule_prefix)
    }
}

/// What a build states about the release, over what `package.json` says.
#[derive(Debug, Clone, Default)]
pub struct Release {
    pub version: Option<String>,
    pub source_commit: Option<String>,
    pub visibility: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    /// The library breaks the format rules; one line per broken rule, sorted.
    #[error("{}", .0.join("\n"))]
    Rules(Vec<String>),
    #[error("{0}")]
    Invalid(String),
    #[error("{path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

impl LibraryError {
    fn io(path: &Path, source: std::io::Error) -> Self {
        LibraryError::Io {
            path: slash(path),
            source,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Manifest {
    pub schema: u32,
    pub package: PackageInfo,
    pub compat: Compat,
    pub skills: Vec<SkillEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageInfo {
    pub kind: String,
    pub name: String,
    pub version: String,
    pub source_commit: Option<String>,
    pub visibility: String,
    pub stand_in: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Compat {
    pub manifest_schema: u32,
    pub min_host_schema: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillEntry {
    pub id: String,
    pub version: String,
    pub path: String,
    pub digest: String,
    pub domain: String,
    pub tier: String,
    pub description: String,
    pub paths: Vec<String>,
    pub triggers: Vec<String>,
    pub roles: Vec<String>,
    pub disable_model_invocation: bool,
    pub effects: Vec<String>,
    pub host_requirements: Vec<String>,
    pub phone_capable: bool,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileEntry {
    pub path: String,
    pub sha256: String,
    pub size: usize,
}

/// A manifest and the skills whose rights are not confirmed (rule R16), sorted.
#[derive(Debug, Clone)]
pub struct Built {
    pub manifest: Manifest,
    pub unconfirmed_rights: Vec<String>,
}

impl Manifest {
    /// The bytes of `library/manifest.json`.
    pub fn render(&self) -> Result<Vec<u8>, LibraryError> {
        let mut text =
            serde_json::to_string_pretty(self).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        text.push('\n');
        Ok(text.into_bytes())
    }
}

/// Which rules apply to a skill: a library skill, or one of the host's command skills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Library,
    Command,
}

/// Text files get LF line ends; a file with a NUL in its first 8000 bytes stays as it is.
fn normalize(data: Vec<u8>) -> Vec<u8> {
    if data.iter().take(8000).any(|&b| b == 0) {
        return data;
    }
    let mut out = Vec::with_capacity(data.len());
    for (at, &b) in data.iter().enumerate() {
        if b != b'\r' || data.get(at + 1) != Some(&b'\n') {
            out.push(b);
        }
    }
    out
}

/// The digest of one skill: each path and file digest, in path order.
pub fn files_digest(files: &[FileEntry]) -> String {
    let mut sorted: Vec<&FileEntry> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let text: String = sorted
        .iter()
        .map(|f| format!("{}\0{}\n", f.path, f.sha256))
        .collect();
    sha256_bytes(text.as_bytes())
}

fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn read_normalized(path: &Path) -> Result<Vec<u8>, LibraryError> {
    fs::read(path)
        .map(normalize)
        .map_err(|e| LibraryError::io(path, e))
}

fn read_text(path: &Path) -> Result<String, LibraryError> {
    String::from_utf8(read_normalized(path)?)
        .map_err(|_| LibraryError::Invalid(format!("{}: not UTF-8", slash(path))))
}

/// The entry names of a folder, sorted.
fn names_in(folder: &Path) -> Result<Vec<String>, LibraryError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder).map_err(|e| LibraryError::io(folder, e))? {
        let entry = entry.map_err(|e| LibraryError::io(folder, e))?;
        let name = entry.file_name().into_string().map_err(|name| {
            LibraryError::Invalid(format!(
                "{}: file name {name:?} is not Unicode",
                slash(folder)
            ))
        })?;
        names.push(name);
    }
    names.sort();
    Ok(names)
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// The extension with its dot; a name's leading dots do not start one.
fn extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(at) if name[..at].bytes().any(|b| b != b'.') => &name[at..],
        _ => "",
    }
}

fn is_executable(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    CODE_EXT.contains(&extension(name)) && !(rel.starts_with("assets/") || rel.contains("/assets/"))
}

/// A match where `$` also allows one final newline.
fn matches_line(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).is_ok_and(|re| re.is_match(text.strip_suffix('\n').unwrap_or(text)))
}

fn is_version(text: &str) -> bool {
    matches_line(r"^[0-9]+\.[0-9]+\.[0-9]+$", text)
}

fn is_tool_name(text: &str) -> bool {
    matches_line(
        r"^([A-Z][A-Za-z0-9_]*(\(.*\))?|mcp__[A-Za-z0-9_-]+__[A-Za-z0-9_*-]+)$",
        text,
    )
}

/// Every file under `folder` as `(relative path, full path)`, in path order. Symbolic links are
/// errors and are not followed. A folder that cannot be read is an error; a name that is not
/// Unicode fails the run.
fn list_files(
    folder: &Path,
    rule: &str,
    label: &str,
    errors: &mut Vec<String>,
) -> Result<Vec<(String, PathBuf)>, LibraryError> {
    let mut out = Vec::new();
    let mut pending = vec![(String::new(), folder.to_path_buf())];
    while let Some((base, dir)) = pending.pop() {
        let names = match names_in(&dir) {
            Ok(names) => names,
            Err(error @ LibraryError::Io { .. }) => {
                errors.push(format!("{rule} {label}: cannot read {error}"));
                continue;
            }
            Err(error) => return Err(error),
        };
        for name in names {
            let full = dir.join(&name);
            let rel = format!("{base}{name}");
            if is_link(&full) {
                errors.push(format!("{rule} {label}: symbolic link {rel}"));
            } else if full.is_dir() {
                if name != SKIP_DIR {
                    pending.push((format!("{rel}/"), full));
                }
            } else if !SKIP_NAMES.contains(&name.as_str()) && !name.ends_with(SKIP_EXT) {
                out.push((rel, full));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The broken rules of one `SKILL.md` as `(rule number, message)`, and its frontmatter when it
/// parses.
fn check_skill(
    names: &LibraryNames,
    text: &str,
    folder: &str,
    kind: Kind,
    known_tools: &BTreeSet<String>,
) -> (Vec<(u8, String)>, Option<Value>) {
    let mut found: Vec<(u8, String)> = Vec::new();
    let mut add = |rule: u8, message: String| found.push((rule, message));
    let (front, body) = strict::split_frontmatter(text);
    if strict::strip(front).is_empty() {
        add(2, "no frontmatter".to_string());
        return (found, None);
    }
    let fm = match strict::parse(front) {
        Ok(fm) => fm,
        Err(error) => {
            add(2, format!("frontmatter does not parse: {error}"));
            return (found, None);
        }
    };
    let namespace = names.namespace.as_str();
    let null = Value::Null;
    let name = fm.get("name").unwrap_or(&null);
    if !name
        .as_str()
        .is_some_and(|n| n == folder && matches_line(r"^[a-z0-9-]+$", n))
    {
        add(
            1,
            format!(
                "name {} is not folder {} in [a-z0-9-]",
                name.repr(),
                strict::quoted(folder)
            ),
        );
    }
    let description = fm.get("description").and_then(Value::as_str);
    let host = fm
        .get("metadata")
        .and_then(|meta| meta.get(namespace))
        .filter(|value| matches!(value, Value::Map(_)));
    if description.is_none_or(str::is_empty) {
        add(2, "description missing".to_string());
    }
    if host.is_none() {
        add(2, format!("metadata.{namespace} missing"));
    }
    let empty = Value::Map(Vec::new());
    let host = host.unwrap_or(&empty);
    for key in ["domain", "tier"] {
        if host.get(key).is_none() {
            add(2, format!("metadata.{namespace}.{key} missing"));
        }
    }
    let entries = |value: &Value| match value {
        Value::Map(entries) => entries.clone(),
        _ => Vec::new(),
    };
    for (key, _) in entries(&fm) {
        if !TOP_KEYS.contains(&key.as_str()) {
            add(3, format!("top-level key {key}"));
        }
    }
    let is_bool = |v: &Value| matches!(v, Value::Bool(_));
    let is_text = |v: &Value| matches!(v, Value::Str(_));
    let is_list = |v: &Value| v.str_list().is_some();
    type TypeCheck<'a> = &'a dyn Fn(&Value) -> bool;
    let typed: [(&str, TypeCheck<'_>); 6] = [
        ("disable-model-invocation", &is_bool),
        ("paths", &is_list),
        ("allowed-tools", &is_list),
        ("argument-hint", &is_text),
        ("context", &is_text),
        ("agent", &is_text),
    ];
    for (key, is_right) in typed {
        if fm.get(key).is_some_and(|v| !is_right(v)) {
            add(3, format!("{key} has the wrong type"));
        }
    }
    let prefix = names.tool_prefix.as_str();
    for tool in fm
        .get("allowed-tools")
        .and_then(Value::str_list)
        .unwrap_or_default()
    {
        if tool.starts_with(prefix) {
            if !known_tools.contains(tool) {
                add(
                    3,
                    format!(
                        "allowed-tools {tool} is not an {} tool",
                        prefix.trim_end_matches('-')
                    ),
                );
            }
        } else if !is_tool_name(tool) {
            add(3, format!("allowed-tools {tool} is not a tool name"));
        }
    }
    for (key, _) in entries(host) {
        if !HOST_KEYS.contains(&key.as_str()) {
            add(4, format!("metadata.{namespace}.{key}"));
        }
    }
    let one_of = |value: &Value, list: &[String]| {
        value
            .as_str()
            .is_some_and(|text| list.iter().any(|item| item == text))
    };
    if let Some(domain) = host.get("domain") {
        if !one_of(domain, &names.domains) {
            add(4, format!("domain {}", domain.repr()));
        }
    }
    let tier = host.get("tier").and_then(Value::as_str);
    if let Some(value) = host.get("tier") {
        if !tier.is_some_and(|t| TIERS.contains(&t)) {
            add(4, format!("tier {}", value.repr()));
        }
    }
    if host.get("triggers").is_some_and(|v| v.str_list().is_none()) {
        add(4, "triggers".to_string());
    }
    if host.get("roles").is_some_and(|v| {
        v.str_list()
            .is_none_or(|roles| roles.iter().any(|r| !names.roles.iter().any(|n| n == r)))
    }) {
        add(4, "roles".to_string());
    }
    if host.get("alias_of").is_some_and(|v| v.as_str().is_none()) {
        add(4, "alias_of".to_string());
    }
    if let Some(description) = description {
        let limit = if tier == Some("always") {
            ALWAYS_DESCRIPTION_LIMIT
        } else {
            DESCRIPTION_LIMIT
        };
        let length = description.chars().count();
        if length > limit {
            add(5, format!("description {length} characters, limit {limit}"));
        }
    }
    if body.len() > SKILL_BODY_LIMIT {
        add(
            6,
            format!("body {} bytes, limit {SKILL_BODY_LIMIT}", body.len()),
        );
    }
    let hidden = fm.get("disable-model-invocation") == Some(&Value::Bool(true));
    let alias_of = host.get("alias_of").filter(|v| **v != Value::Null);
    if tier == Some("alias") {
        if !hidden {
            add(7, "alias without disable-model-invocation".to_string());
        }
        let target = name.as_str().and_then(|n| names.aliases.get(n));
        match alias_of.and_then(Value::as_str) {
            Some(alias) if target.is_some_and(|t| t == alias) => {
                let line = format!("Alias of `{namespace}:{alias}`. Load that skill.");
                if strict::strip(body) != line {
                    add(7, "alias body is not the one line".to_string());
                }
            }
            _ => add(
                7,
                format!(
                    "alias {} of {} is not in the alias set",
                    name.repr(),
                    alias_of.unwrap_or(&null).repr()
                ),
            ),
        }
    } else if alias_of.is_some() {
        add(7, "alias_of on a tier that is not alias".to_string());
    }
    let paths = fm.get("paths");
    if tier == Some("paths") && !matches!(paths, Some(Value::List(items)) if !items.is_empty()) {
        add(8, "tier paths without a paths list".to_string());
    }
    for path in paths.and_then(Value::str_list).unwrap_or_default() {
        if path.starts_with('/') {
            add(8, format!("path {path} has a leading slash"));
        }
    }
    if tier == Some("user-only") && !hidden {
        add(9, "user-only without disable-model-invocation".to_string());
    }
    if kind == Kind::Library {
        for key in LIBRARY_KEYS {
            if host.get(key).is_none() {
                add(12, format!("metadata.{namespace}.{key} missing"));
            }
        }
        if host
            .get("version")
            .is_some_and(|v| !v.as_str().is_some_and(is_version))
        {
            add(12, "version is not MAJOR.MINOR.PATCH".to_string());
        }
        for key in ["effects", "host_requirements"] {
            if host.get(key).is_some_and(|v| {
                !v.str_list().is_some_and(|items| {
                    items.iter().all(|x| matches_line(r"^[a-z][a-z0-9-]*$", x))
                })
            }) {
                add(
                    12,
                    format!("{key} is not a list of lowercase hyphenated strings"),
                );
            }
        }
        if host
            .get("phone_capable")
            .is_some_and(|v| v.as_bool().is_none())
        {
            add(12, "phone_capable is not a boolean".to_string());
        }
        let runs_processes = host
            .get("effects")
            .and_then(Value::str_list)
            .is_some_and(|effects| effects.contains(&"process-exec"));
        let needs_host = host.get("host_requirements").is_some_and(Value::is_truthy);
        if host.get("phone_capable") == Some(&Value::Bool(true)) && (runs_processes || needs_host) {
            add(
                14,
                "phone_capable with process-exec or a host requirement".to_string(),
            );
        }
    } else {
        for key in LIBRARY_KEYS {
            if host.get(key).is_some() {
                add(
                    13,
                    format!("agent command carries metadata.{namespace}.{key}"),
                );
            }
        }
    }
    (found, Some(fm))
}

/// The manifest entry of a skill that broke no rule.
fn library_entry(
    names: &LibraryNames,
    fm: &Value,
    domain: &str,
    folder: &str,
    files: Vec<FileEntry>,
) -> SkillEntry {
    let null = Value::Null;
    let host = fm
        .get("metadata")
        .and_then(|meta| meta.get(&names.namespace))
        .unwrap_or(&null);
    let text = |from: &Value, key: &str| {
        from.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let list = |from: &Value, key: &str| {
        from.get(key)
            .and_then(Value::str_list)
            .unwrap_or_default()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    SkillEntry {
        id: text(fm, "name"),
        version: text(host, "version"),
        path: format!("library/{domain}/{folder}"),
        digest: files_digest(&files),
        domain: text(host, "domain"),
        tier: text(host, "tier"),
        description: text(fm, "description"),
        paths: list(fm, "paths"),
        triggers: list(host, "triggers"),
        roles: list(host, "roles"),
        disable_model_invocation: fm
            .get("disable-model-invocation")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        effects: list(host, "effects"),
        host_requirements: list(host, "host_requirements"),
        phone_capable: host
            .get("phone_capable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        files,
    }
}

/// The state of one validation run.
struct Scanner<'a> {
    names: &'a LibraryNames,
    known_tools: BTreeSet<String>,
    errors: Vec<String>,
    unconfirmed_rights: Vec<String>,
    /// Each skill name taken, and the folder that took it.
    taken: BTreeMap<String, String>,
}

impl Scanner<'_> {
    fn broke(&mut self, rule: u8, message: String) {
        let rule = self.names.rule(rule);
        self.errors.push(format!("{rule} {message}"));
    }

    /// Take `name` for `label`; `false` and an error when another skill has it.
    fn take(&mut self, name: &str, label: &str) -> bool {
        if let Some(first) = self.taken.get(name) {
            let message = format!("{label}: name {name} is also used by {first}");
            self.broke(1, message);
            return false;
        }
        self.taken.insert(name.to_string(), label.to_string());
        true
    }

    fn scan_library(&mut self, root: &Path) -> Result<Vec<SkillEntry>, LibraryError> {
        let library = root.join("library");
        let mut skills = Vec::new();
        if !library.is_dir() {
            self.broke(10, "library/ does not exist".to_string());
            return Ok(skills);
        }
        let link_rule = self.names.rule(15);
        for item in names_in(&library)? {
            let full = library.join(&item);
            if is_link(&full) {
                self.broke(15, format!("library/{item} is a symbolic link"));
                continue;
            }
            if full.is_file() {
                if CODE_EXT.contains(&extension(&item)) {
                    self.broke(15, format!("library/{item} is an executable file"));
                }
                continue;
            }
            if item == "_shared" {
                let shared = list_files(&full, &link_rule, "library/_shared", &mut self.errors)?;
                for (rel, _) in shared {
                    if is_executable(&rel) {
                        self.broke(
                            15,
                            format!("library/_shared holds the executable file {rel}"),
                        );
                    }
                }
                continue;
            }
            if !self.names.domains.contains(&item) {
                self.broke(10, format!("library/{item} is not a domain folder"));
                continue;
            }
            for sub in names_in(&full)? {
                let folder = full.join(&sub);
                let label = format!("library/{item}/{sub}");
                if is_link(&folder) {
                    self.broke(15, format!("{label} is a symbolic link"));
                    continue;
                }
                if !folder.is_dir() {
                    if CODE_EXT.contains(&extension(&sub)) {
                        self.broke(15, format!("{label} is an executable file"));
                    }
                    continue;
                }
                let skill_md = folder.join("SKILL.md");
                if !skill_md.is_file() {
                    self.broke(10, format!("{label} has no SKILL.md"));
                    continue;
                }
                let mut files = Vec::new();
                for (rel, full) in list_files(&folder, &link_rule, &label, &mut self.errors)? {
                    let data = read_normalized(&full)?;
                    if is_executable(&rel) {
                        self.broke(15, format!("{label} holds the executable file {rel}"));
                    }
                    files.push(FileEntry {
                        path: rel,
                        sha256: sha256_bytes(&data),
                        size: data.len(),
                    });
                }
                let text = read_text(&skill_md)?;
                let (problems, fm) =
                    check_skill(self.names, &text, &sub, Kind::Library, &self.known_tools);
                let clean = problems.is_empty();
                for (rule, message) in problems {
                    self.broke(rule, format!("{label}: {message}"));
                }
                let Some(fm) = fm.filter(|_| clean) else {
                    continue;
                };
                let domain = fm
                    .get("metadata")
                    .and_then(|meta| meta.get(&self.names.namespace))
                    .and_then(|host| host.get("domain"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if domain != item {
                    let message = format!(
                        "{label}: domain {} is not the folder domain {}",
                        strict::quoted(domain),
                        strict::quoted(&item)
                    );
                    self.broke(10, message);
                    continue;
                }
                let name = fm.get("name").and_then(Value::as_str).unwrap_or_default();
                if !self.take(name, &label) {
                    continue;
                }
                if files.iter().any(|f| f.path == "RIGHTS.json") {
                    self.unconfirmed_rights.push(name.to_string());
                }
                skills.push(library_entry(self.names, &fm, &item, &sub, files));
            }
        }
        skills.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(skills)
    }

    fn scan_commands(&mut self, root: &Path) -> Result<(), LibraryError> {
        let base = root.join("skills");
        if !base.is_dir() {
            return Ok(());
        }
        for sub in names_in(&base)? {
            let folder = base.join(&sub);
            let skill_md = folder.join("SKILL.md");
            if is_link(&folder) {
                self.broke(15, format!("skills/{sub} is a symbolic link"));
                continue;
            }
            if !skill_md.is_file() {
                continue;
            }
            let label = format!("skills/{sub}");
            if !self.names.commands.contains(&sub) {
                self.broke(13, format!("{label} is not an agent command"));
                continue;
            }
            let text = read_text(&skill_md)?;
            let (problems, fm) =
                check_skill(self.names, &text, &sub, Kind::Command, &self.known_tools);
            for (rule, message) in problems {
                self.broke(rule, format!("{label}: {message}"));
            }
            if let Some(name) = fm.as_ref().and_then(|fm| fm.get("name")?.as_str()) {
                self.take(name, &label);
            }
        }
        Ok(())
    }
}

/// The host's tools: its list, and every entry of `bin/` with its tool prefix.
fn known_tools(names: &LibraryNames, root: &Path) -> Result<BTreeSet<String>, LibraryError> {
    let mut tools: BTreeSet<String> = names.tools.iter().cloned().collect();
    let bin = root.join("bin");
    if bin.is_dir() {
        tools.extend(
            names_in(&bin)?
                .into_iter()
                .filter(|name| name.starts_with(&names.tool_prefix)),
        );
    }
    Ok(tools)
}

/// `version` and `visibility` of `package.json`; a file that is absent or not JSON states neither.
fn package_settings(root: &Path) -> serde_json::Value {
    fs::read(root.join("package.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Validate the library under `root` and build its manifest, or every rule it breaks.
pub fn build_manifest(
    root: &Path,
    names: &LibraryNames,
    release: &Release,
) -> Result<Built, LibraryError> {
    let mut scanner = Scanner {
        names,
        known_tools: known_tools(names, root)?,
        errors: Vec::new(),
        unconfirmed_rights: Vec::new(),
        taken: BTreeMap::new(),
    };
    let skills = scanner.scan_library(root)?;
    scanner.scan_commands(root)?;
    if !scanner.errors.is_empty() {
        let errors: BTreeSet<String> = scanner.errors.into_iter().collect();
        return Err(LibraryError::Rules(errors.into_iter().collect()));
    }
    let settings = package_settings(root);
    let stated = |given: &Option<String>| given.clone().filter(|v| !v.is_empty());
    let version = stated(&release.version).unwrap_or_else(|| {
        settings["version"]
            .as_str()
            .filter(|v| is_version(v))
            .unwrap_or(&names.default_version)
            .to_string()
    });
    let visibility = stated(&release.visibility).unwrap_or_else(|| {
        settings["visibility"]
            .as_str()
            .filter(|v| VISIBILITIES.contains(v))
            .unwrap_or("unconfirmed")
            .to_string()
    });
    let mut unconfirmed_rights = scanner.unconfirmed_rights;
    unconfirmed_rights.sort();
    Ok(Built {
        manifest: Manifest {
            schema: 1,
            package: PackageInfo {
                kind: package::KIND.to_string(),
                name: names.package_name.clone(),
                version,
                source_commit: release.source_commit.clone(),
                visibility,
                stand_in: names.package_format.clone(),
            },
            compat: Compat {
                manifest_schema: 1,
                min_host_schema: None,
            },
            skills,
        },
        unconfirmed_rights,
    })
}

/// Write `data` to `path` through a temporary file beside it.
pub fn write_file(path: &Path, data: &[u8]) -> Result<(), LibraryError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| LibraryError::io(parent, e))?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, data).map_err(|e| LibraryError::io(&temporary, e))?;
    fs::rename(&temporary, path).map_err(|e| LibraryError::io(path, e))
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod library_tests;
