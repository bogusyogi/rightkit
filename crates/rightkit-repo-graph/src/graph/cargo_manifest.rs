//! Line scan of a `Cargo.toml`: the facts the Rust module resolver and the file-input provider
//! read. It is not a TOML parser; it reads the package name, the `[lib]` and `[[bin]]` targets,
//! the workspace `members`, every `path` dependency, each with its line, and the name of every
//! dependency in any form (version, `git`, `path`, `workspace = true`, renamed with `package`).

use regex::Regex;
use std::sync::LazyLock;

static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"]*)""#).unwrap());
static INLINE_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bpath\s*=\s*"([^"]*)""#).unwrap());

/// One `[lib]`, `[[bin]]`, `[[test]]`, `[[example]]` or `[[bench]]` table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ManifestTarget {
    pub name: Option<String>,
    pub path: Option<String>,
}

/// The facts of one manifest. Paths are as written, relative to the manifest's directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Manifest {
    pub package_name: Option<String>,
    pub build: Option<String>,
    pub lib: Option<ManifestTarget>,
    pub bins: Vec<ManifestTarget>,
    pub other_targets: Vec<ManifestTarget>,
    pub members: Vec<(String, usize)>,
    pub path_dependencies: Vec<(String, usize)>,
    /// The names of the dependencies declared in `[dependencies]`, `[dev-dependencies]`,
    /// `[build-dependencies]`, their `target.*` forms and `[workspace.dependencies]`, whatever the
    /// form (version string, `git`, `path`, `workspace = true`, `[dependencies.name]` table). A
    /// renamed dependency records its key and its `package` name.
    pub dependency_names: Vec<String>,
    /// `(key, package)` of each `[workspace.dependencies]` entry renamed with `package`, so a
    /// member's `key = { workspace = true }` resolves to the package it names.
    pub workspace_aliases: Vec<(String, String)>,
}

static INLINE_PACKAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bpackage\s*=\s*"([^"]*)""#).unwrap());

fn record_dependency(
    manifest: &mut Manifest,
    workspace: bool,
    name: &str,
    package: Option<String>,
) {
    let name = name.trim().trim_matches(|ch| ch == '"' || ch == '\'');
    if !name.is_empty() {
        manifest.dependency_names.push(name.to_owned());
    }
    if let Some(package) = package.filter(|package| !package.is_empty()) {
        manifest.dependency_names.push(package.clone());
        if workspace && !name.is_empty() {
            manifest.workspace_aliases.push((name.to_owned(), package));
        }
    }
}

/// The dependency a `[dependencies.name]`-style table header names, and whether it is a
/// `[workspace.dependencies.name]` one.
fn entry_table_dependency(section: &str) -> Option<(String, bool)> {
    let at = ["dependencies.", "dev-dependencies.", "build-dependencies."]
        .iter()
        .filter_map(|name| {
            section
                .rfind(&format!(".{name}"))
                .map(|index| (index + 1, name.len()))
                .or_else(|| section.starts_with(name).then_some((0, name.len())))
        })
        .max()?;
    Some((
        section[at.0 + at.1..].to_owned(),
        section.starts_with("workspace."),
    ))
}

fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    for (index, ch) in line.char_indices() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '#' => return &line[..index],
            None => {}
        }
    }
    line
}

fn first_quoted(value: &str) -> Option<String> {
    QUOTED.captures(value).map(|found| found[1].to_owned())
}

fn is_dependency_table(section: &str) -> bool {
    ["dependencies", "dev-dependencies", "build-dependencies"]
        .iter()
        .any(|name| section == *name || section.ends_with(&format!(".{name}")))
}

fn is_dependency_entry_table(section: &str) -> bool {
    ["dependencies.", "dev-dependencies.", "build-dependencies."]
        .iter()
        .any(|name| section.starts_with(name) || section.contains(&format!(".{name}")))
}

/// Read the facts of `text`.
pub(crate) fn parse_manifest(text: &str) -> Manifest {
    let mut manifest = Manifest::default();
    let lines: Vec<&str> = text.lines().collect();
    let mut section = String::new();
    let mut index = 0usize;
    while index < lines.len() {
        let line = strip_comment(lines[index]).trim();
        let line_no = index + 1;
        index += 1;
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix("[[") {
            section = header
                .trim_end_matches(']')
                .trim()
                .trim_matches('"')
                .to_owned();
            let target = ManifestTarget::default();
            match section.as_str() {
                "bin" => manifest.bins.push(target),
                "test" | "example" | "bench" => manifest.other_targets.push(target),
                _ => {}
            }
            section = format!("[[{section}");
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            section = header.trim_end_matches(']').trim().to_owned();
            if section == "lib" && manifest.lib.is_none() {
                manifest.lib = Some(ManifestTarget::default());
            }
            if is_dependency_entry_table(&section) {
                if let Some((name, workspace)) = entry_table_dependency(&section) {
                    record_dependency(&mut manifest, workspace, &name, None);
                }
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        let value = value.trim();
        match section.as_str() {
            "package" => match key {
                "name" => manifest.package_name = first_quoted(value),
                "build" => manifest.build = first_quoted(value),
                _ => {}
            },
            "lib" => {
                if let Some(lib) = manifest.lib.as_mut() {
                    match key {
                        "name" => lib.name = first_quoted(value),
                        "path" => lib.path = first_quoted(value),
                        _ => {}
                    }
                }
            }
            "[[bin" | "[[test" | "[[example" | "[[bench" => {
                let target = if section == "[[bin" {
                    manifest.bins.last_mut()
                } else {
                    manifest.other_targets.last_mut()
                };
                if let Some(target) = target {
                    match key {
                        "name" => target.name = first_quoted(value),
                        "path" => target.path = first_quoted(value),
                        _ => {}
                    }
                }
            }
            "workspace" if key == "members" => {
                let mut collected = Vec::new();
                let mut at = line_no - 1;
                let mut rest = value.to_owned();
                loop {
                    for found in QUOTED.captures_iter(&rest) {
                        collected.push((found[1].to_owned(), at + 1));
                    }
                    if rest.contains(']') || at + 1 >= lines.len() {
                        break;
                    }
                    at += 1;
                    rest = strip_comment(lines[at]).trim().to_owned();
                }
                index = at + 1;
                manifest.members.extend(collected);
            }
            other if is_dependency_table(other) || other == "workspace.dependencies" => {
                let workspace = other.starts_with("workspace.");
                let (name, suffix) = match key.split_once('.') {
                    Some((name, suffix)) => (name, Some(suffix)),
                    None => (key, None),
                };
                let package = match suffix {
                    Some("package") => first_quoted(value),
                    None if value.starts_with('{') => INLINE_PACKAGE
                        .captures(value)
                        .map(|found| found[1].to_owned()),
                    _ => None,
                };
                // A multi-line inline table continues on lines whose key is `package`.
                if key == "package" && !value.starts_with('{') {
                    record_dependency(&mut manifest, workspace, "", first_quoted(value));
                }
                record_dependency(&mut manifest, workspace, name, package);
                if value.starts_with('{') {
                    if let Some(found) = INLINE_PATH.captures(value) {
                        manifest
                            .path_dependencies
                            .push((found[1].to_owned(), line_no));
                    }
                } else if key.ends_with(".path") {
                    if let Some(path) = first_quoted(value) {
                        manifest.path_dependencies.push((path, line_no));
                    }
                }
            }
            other if is_dependency_entry_table(other) && key == "package" => {
                if let Some((name, workspace)) = entry_table_dependency(other) {
                    record_dependency(&mut manifest, workspace, &name, first_quoted(value));
                }
            }
            other if is_dependency_entry_table(other) && key == "path" => {
                if let Some(path) = first_quoted(value) {
                    manifest.path_dependencies.push((path, line_no));
                }
            }
            _ => {}
        }
    }
    manifest
}

/// `relative` joined onto `directory` with `.` and `..` folded; `None` when it climbs out of the
/// repository root.
pub(crate) fn join_repo_path(directory: &str, relative: &str) -> Option<String> {
    let relative = relative.replace('\\', "/");
    let mut parts: Vec<&str> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}
