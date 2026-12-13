//! Crate roots and module paths of the Rust crates in one scan, so a `use` or `extern crate`
//! resolves to the file of the module it names: `crate::`, `self::`, `super::`, a child module of
//! the current module, and the library name of another crate of the repository (a `-` in the
//! package name is `_`). The files are mapped by path, as `rustc` maps them without `#[path]`.
//!
//! Like Cargo, `src/lib.rs` and `src/main.rs` are separate crate roots even when they share a
//! directory: a module file belongs to the root that reaches it through `mod name;` (to both when
//! both declare it, and a path then names a file only when both roots agree), and `main.rs`
//! reaches the library items by the library crate name, never by `crate::`. A first path segment
//! that names both a module in scope and a dependency crate is ambiguous in Rust (E0659), as is
//! one library name shared by several crates the source cannot tell apart; neither makes an edge.

use super::cargo_manifest::{join_repo_path, parse_manifest};
use super::FileLookup;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

type Files<'a> = &'a dyn FileLookup;

#[derive(Debug, Clone)]
struct CrateRoot {
    file: String,
    directory: String,
    /// The directory of the `Cargo.toml` that declared this root.
    manifest_dir: String,
    claims: bool,
}

/// What an extern crate name of a `use` resolves to for one source.
enum Extern {
    Absent,
    One(usize),
    Ambiguous,
}

/// The crate roots of one scan and the library crate of each package name.
#[derive(Debug, Default)]
pub(crate) struct RustCrates {
    roots: Vec<CrateRoot>,
    /// Library crates by name: the root and the directory of the manifest that declares it.
    libraries: BTreeMap<String, Vec<(usize, String)>>,
    /// The directories of the path dependencies of each manifest directory.
    dependencies: BTreeMap<String, BTreeSet<String>>,
    /// The package names (`-` read as `_`) each manifest directory depends on in any form: a
    /// version, `git`, `path`, `workspace = true` or a rename (both its key and its package).
    dependency_names: BTreeMap<String, BTreeSet<String>>,
    /// The package name (`-` read as `_`) of each package directory.
    package_names: BTreeMap<String, String>,
    by_file: BTreeMap<String, usize>,
    /// The directories of the manifests that declare a `[package]`.
    packages: BTreeSet<String>,
    /// For roots that share a directory with another claiming root: the files each reaches
    /// through `mod name;`.
    declared: BTreeMap<usize, BTreeSet<String>>,
}

fn mod_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")
            .expect("mod pattern")
    })
}

fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

fn join(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

impl RustCrates {
    pub(crate) fn build(files: Files<'_>) -> Self {
        let mut crates = RustCrates::default();
        let mut aliases: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for path in files.named("Cargo.toml") {
            let path = path.as_str();
            let Some(text) = files.text(path) else {
                continue;
            };
            let manifest = parse_manifest(&text);
            let discovery = Discovery::scan(&text);
            for (key, package) in &manifest.workspace_aliases {
                aliases
                    .entry(key.replace('-', "_"))
                    .or_default()
                    .insert(package.replace('-', "_"));
            }
            let Some(package) = manifest.package_name.clone() else {
                continue;
            };
            let directory = directory_of(path).to_owned();
            crates.packages.insert(directory.clone());
            crates
                .package_names
                .insert(directory.clone(), package.replace('-', "_"));
            crates
                .dependency_names
                .entry(directory.clone())
                .or_default()
                .extend(
                    manifest
                        .dependency_names
                        .iter()
                        .map(|name| name.replace('-', "_")),
                );
            for (dependency, _) in &manifest.path_dependencies {
                if let Some(found) = join_repo_path(&directory, dependency) {
                    crates
                        .dependencies
                        .entry(directory.clone())
                        .or_default()
                        .insert(found);
                }
            }
            let mut declared: Vec<(Option<String>, String, bool)> = Vec::new();
            let lib_path = manifest
                .lib
                .as_ref()
                .and_then(|lib| lib.path.clone())
                .unwrap_or_else(|| "src/lib.rs".to_owned());
            let lib_name = manifest
                .lib
                .as_ref()
                .and_then(|lib| lib.name.clone())
                .unwrap_or_else(|| package.clone())
                .replace('-', "_");
            if manifest.lib.is_some() || discovery.auto.get("autolib") != Some(&false) {
                if let Some(file) = join_repo_path(&directory, &lib_path) {
                    declared.push((Some(lib_name), file, true));
                }
            }
            for bin in &manifest.bins {
                if let Some(path) = &bin.path {
                    if let Some(file) = join_repo_path(&directory, path) {
                        declared.push((None, file, true));
                    }
                }
            }
            for target in &manifest.other_targets {
                if let Some(path) = &target.path {
                    if let Some(file) = join_repo_path(&directory, path) {
                        declared.push((None, file, true));
                    }
                }
            }
            for (kind, name) in discovery.unpathed() {
                let Some((_, _, folder)) = TARGET_KINDS.iter().find(|(known, ..)| *known == kind)
                else {
                    continue;
                };
                let mut candidates = vec![
                    format!("{folder}/{name}.rs"),
                    format!("{folder}/{name}/main.rs"),
                ];
                if kind == "bin" && name == package {
                    candidates.push("src/main.rs".to_owned());
                }
                for candidate in candidates {
                    if let Some(file) = join_repo_path(&directory, &candidate) {
                        declared.push((None, file, true));
                    }
                }
            }
            if discovery.discovers("bin", "autobins") {
                declared.push((None, join(&directory, "src/main.rs"), true));
            }
            declared.push((
                None,
                join(&directory, manifest.build.as_deref().unwrap_or("build.rs")),
                false,
            ));
            let prefix = if directory.is_empty() {
                String::new()
            } else {
                format!("{directory}/")
            };
            // Only these directories hold automatic targets, in the order their paths sort.
            for (kind, key, folder) in TARGET_KINDS {
                if !discovery.discovers(kind, key) {
                    continue;
                }
                for other in files.under(&format!("{prefix}{folder}/")) {
                    if auto_target(&other[prefix.len()..]) {
                        declared.push((None, other, true));
                    }
                }
            }
            for (library, file, claims) in declared {
                if !files.contains(&file) {
                    continue;
                }
                let index = match crates.by_file.get(&file) {
                    Some(index) => *index,
                    None => {
                        crates.roots.push(CrateRoot {
                            directory: directory_of(&file).to_owned(),
                            manifest_dir: directory.clone(),
                            file: file.clone(),
                            claims,
                        });
                        crates.by_file.insert(file, crates.roots.len() - 1);
                        crates.roots.len() - 1
                    }
                };
                if let Some(name) = library {
                    let entry = crates.libraries.entry(name).or_default();
                    if !entry.iter().any(|(root, _)| *root == index) {
                        entry.push((index, directory.clone()));
                    }
                }
            }
        }
        // A member's `key = { workspace = true }` names the package the workspace table renames
        // `key` to.
        for names in crates.dependency_names.values_mut() {
            let renamed: Vec<String> = names
                .iter()
                .filter_map(|name| aliases.get(name))
                .flatten()
                .cloned()
                .collect();
            names.extend(renamed);
        }
        crates.collect_declared(files);
        crates
    }

    /// The files each root reaches through `mod name;`, for the roots that share a directory.
    fn collect_declared(&mut self, files: Files<'_>) {
        let shared: Vec<usize> = (0..self.roots.len())
            .filter(|&index| {
                self.roots[index].claims
                    && self.roots.iter().enumerate().any(|(other, root)| {
                        other != index
                            && root.claims
                            && root.directory == self.roots[index].directory
                    })
            })
            .collect();
        for root in shared {
            let mut reached = BTreeSet::new();
            let mut queue = vec![(self.roots[root].file.clone(), Vec::<String>::new())];
            while let Some((file, module)) = queue.pop() {
                let Some(text) = files.text(&file) else {
                    continue;
                };
                for line in text.lines() {
                    if line.trim_start().starts_with("//") {
                        continue;
                    }
                    let Some(found) = mod_re().captures(line) else {
                        continue;
                    };
                    let mut child = module.clone();
                    child.push(found[1].to_owned());
                    if let Some(path) = self.module_file(files, root, &child) {
                        if reached.insert(path.clone()) {
                            queue.push((path, child));
                        }
                    }
                }
            }
            self.declared.insert(root, reached);
        }
    }

    /// The Rust files of the scan a change set can re-resolve, so a refresh derives them again
    /// and equals a full build (rightkit#2170 B5). `changed` is the change set (after state in
    /// `files`) and `structural` the paths of it that were created or deleted.
    /// - (a) A created or deleted `.rs` file, or a changed `Cargo.toml` (any package or the
    ///   workspace root), re-derives every `.rs` file of the scan: the filename-suffix fallback
    ///   searches the whole repository and name-only library users (`workspace = true` or no
    ///   declaration) are not tracked, so nothing narrower is provably equal to a full build.
    /// - (b) A change set that only modifies existing `.rs` files cannot change the file set, so
    ///   the suffix fallback is unaffected. It re-derives every `.rs` file of each modified file's
    ///   package (the files under the package directory and the files its crate roots own), of
    ///   every package that declares that package in any form (by path, version, `git`,
    ///   `workspace = true` or renamed, in `[dependencies]`, `[dev-dependencies]`,
    ///   `[build-dependencies]` or a `target.*` table), and of every package that holds a
    ///   stored edge into those files (`importers`, the stored edges of the refresh view). When
    ///   `importers` cannot answer (returns `None`) it re-derives every `.rs` file.
    ///
    /// `crates` is the `RustCrates` of `files`, built on first use and kept by the caller so a
    /// refresh reads each manifest once.
    pub(crate) fn rederive_scope(
        files: Files<'_>,
        crates: &OnceLock<Arc<RustCrates>>,
        changed: &[String],
        structural: &BTreeSet<String>,
        importers: &dyn Fn(&[String]) -> Option<BTreeSet<String>>,
    ) -> BTreeSet<String> {
        let is_manifest = |path: &str| path.rsplit('/').next() == Some("Cargo.toml");
        if !changed
            .iter()
            .any(|path| path.ends_with(".rs") || is_manifest(path))
        {
            return BTreeSet::new();
        }
        let every_rust_file = || -> BTreeSet<String> {
            files
                .paths()
                .into_iter()
                .filter(|path| path.ends_with(".rs"))
                .collect()
        };
        if changed.iter().any(|path| is_manifest(path))
            || structural.iter().any(|path| path.ends_with(".rs"))
        {
            return every_rust_file();
        }
        let crates = Self::shared(crates, files);
        // The manifest directories a file belongs to: its package and the packages of the crate
        // roots that own it.
        let packages_of = |path: &str| -> BTreeSet<String> { crates.packages_of(path) };
        let modified: Vec<&String> = changed
            .iter()
            .filter(|path| path.ends_with(".rs"))
            .collect();
        let mut manifests: BTreeSet<String> = BTreeSet::new();
        let mut lone: BTreeSet<String> = BTreeSet::new();
        for path in &modified {
            let packages = packages_of(path);
            if packages.is_empty() {
                lone.insert((*path).clone());
            }
            manifests.extend(packages);
        }
        // Packages that declare a modified package resolve through its modules: by path, or by
        // name in any form (version, `git`, `workspace = true`, renamed).
        let modified_names: BTreeSet<&String> = manifests
            .iter()
            .filter_map(|dir| crates.package_names.get(dir))
            .collect();
        for (manifest, dependencies) in &crates.dependencies {
            if dependencies.iter().any(|dep| manifests.contains(dep)) {
                manifests.insert(manifest.clone());
            }
        }
        for (manifest, names) in &crates.dependency_names {
            if names.iter().any(|name| modified_names.contains(name)) {
                manifests.insert(manifest.clone());
            }
        }
        // Packages whose stored edges point into the modified files or their packages.
        let mut targets: Vec<String> = lone.iter().cloned().collect();
        targets.extend(crates.rust_files_of(files, &manifests));
        let Some(referrers) = importers(&targets) else {
            return every_rust_file();
        };
        for referrer in referrers {
            if !referrer.ends_with(".rs") {
                continue;
            }
            let packages = packages_of(&referrer);
            if packages.is_empty() {
                lone.insert(referrer);
            }
            manifests.extend(packages);
        }
        let mut scope = crates.rust_files_of(files, &manifests);
        scope.extend(
            lone.into_iter()
                .filter(|path| path.ends_with(".rs") && files.contains(path)),
        );
        scope
    }

    /// The manifest directories a file belongs to: its package and the packages of the crate
    /// roots that own it.
    fn packages_of(&self, path: &str) -> BTreeSet<String> {
        let mut found: BTreeSet<String> = self
            .package_of(path)
            .map(str::to_owned)
            .into_iter()
            .collect();
        found.extend(
            self.owners(path)
                .iter()
                .map(|(index, _)| self.roots[*index].manifest_dir.clone()),
        );
        found
    }

    /// The `.rs` files of the scan that belong to one of the manifest directories `manifests`.
    /// A file belongs to a manifest when it sits below the package directory or below the
    /// directory of a crate root the manifest declares, so only those directories are listed.
    fn rust_files_of(&self, files: Files<'_>, manifests: &BTreeSet<String>) -> BTreeSet<String> {
        let mut directories: BTreeSet<&str> = manifests.iter().map(String::as_str).collect();
        directories.extend(
            self.roots
                .iter()
                .filter(|root| manifests.contains(&root.manifest_dir))
                .map(|root| root.directory.as_str()),
        );
        let mut found = BTreeSet::new();
        for directory in directories {
            let prefix = if directory.is_empty() {
                String::new()
            } else {
                format!("{directory}/")
            };
            for path in files.under(&prefix) {
                if path.ends_with(".rs")
                    && !found.contains(&path)
                    && self
                        .packages_of(&path)
                        .iter()
                        .any(|dir| manifests.contains(dir))
                {
                    found.insert(path);
                }
            }
        }
        found
    }

    /// The `RustCrates` of `files`, built once into `cell`.
    pub(crate) fn shared(cell: &OnceLock<Arc<RustCrates>>, files: Files<'_>) -> Arc<RustCrates> {
        Arc::clone(cell.get_or_init(|| Arc::new(Self::build(files))))
    }

    /// The package directory closest to `path`: the nearest directory above it that holds a
    /// `Cargo.toml` with a `[package]`.
    fn package_of(&self, path: &str) -> Option<&str> {
        self.packages
            .iter()
            .filter(|package| strip_directory(path, package).is_some())
            .max_by_key(|package| package.len())
            .map(String::as_str)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    /// Whether a crate root of the scan owns `file`.
    pub(crate) fn owns(&self, file: &str) -> bool {
        !self.owners(file).is_empty()
    }

    /// The roots that own `file` and the module path of `file` below each, empty when no crate
    /// root of the scan owns it. Roots that share the closest directory (`lib.rs` and `main.rs`,
    /// the targets of `src/bin`) own only the files they reach through `mod name;`.
    fn owners(&self, file: &str) -> Vec<(usize, Vec<String>)> {
        if let Some(index) = self.by_file.get(file) {
            return vec![(*index, Vec::new())];
        }
        let closest = self
            .roots
            .iter()
            .filter(|root| root.claims && strip_directory(file, &root.directory).is_some())
            .map(|root| root.directory.len())
            .max();
        let Some(closest) = closest else {
            return Vec::new();
        };
        let mut candidates: Vec<usize> = (0..self.roots.len())
            .filter(|&index| {
                let root = &self.roots[index];
                root.claims
                    && root.directory.len() == closest
                    && strip_directory(file, &root.directory).is_some()
            })
            .collect();
        if candidates.len() > 1 {
            candidates.retain(|index| {
                self.declared
                    .get(index)
                    .is_some_and(|reached| reached.contains(file))
            });
        }
        candidates
            .into_iter()
            .filter_map(|index| {
                let relative = strip_directory(file, &self.roots[index].directory)?;
                let stem = relative.strip_suffix(".rs")?;
                let mut segments: Vec<String> = stem.split('/').map(str::to_owned).collect();
                if segments.last().map(String::as_str) == Some("mod") {
                    segments.pop();
                }
                Some((index, segments))
            })
            .collect()
    }

    /// The library crate `name` names for a source of `root`: a library of the source's own
    /// package or of a path dependency wins; otherwise a lone library of that name anywhere in the
    /// scan is a looser match, and several are ambiguous. The bool is true for a declared match.
    fn extern_crate(&self, root: usize, name: &str) -> (Extern, bool) {
        let Some(candidates) = self.libraries.get(name) else {
            return (Extern::Absent, false);
        };
        let own = &self.roots[root].manifest_dir;
        let dependencies = self.dependencies.get(own);
        let declared: BTreeSet<usize> = candidates
            .iter()
            .filter(|(_, dir)| dir == own || dependencies.is_some_and(|deps| deps.contains(dir)))
            .map(|(index, _)| *index)
            .collect();
        let (pool, is_declared): (BTreeSet<usize>, bool) = if declared.is_empty() {
            (candidates.iter().map(|(index, _)| *index).collect(), false)
        } else {
            (declared, true)
        };
        let mut pool = pool.into_iter();
        match (pool.next(), pool.next()) {
            (Some(only), None) => (Extern::One(only), is_declared),
            (Some(_), Some(_)) => (Extern::Ambiguous, is_declared),
            _ => (Extern::Absent, false),
        }
    }

    fn module_file(&self, files: Files<'_>, root: usize, segments: &[String]) -> Option<String> {
        if segments.is_empty() {
            return Some(self.roots[root].file.clone());
        }
        let base = join(&self.roots[root].directory, &segments.join("/"));
        [format!("{base}.rs"), format!("{base}/mod.rs")]
            .into_iter()
            .find(|candidate| files.contains(candidate))
    }

    fn descend(
        &self,
        files: Files<'_>,
        root: usize,
        start: &[String],
        rest: &[String],
    ) -> Option<String> {
        let mut current = start.to_vec();
        let mut found = self.module_file(files, root, &current)?;
        for segment in rest {
            current.push(segment.clone());
            match self.module_file(files, root, &current) {
                Some(file) => found = file,
                None => break,
            }
        }
        Some(found)
    }

    /// The files named by the paths of one `use` or `extern crate` statement written in
    /// `source`, in path order and without repeats, each with whether the match is heuristic (a
    /// library the source's package does not declare, found by its name alone). `inline` is true for a statement inside an
    /// inline `mod` body, where `self::` and `super::` do not name the file's own module.
    pub(crate) fn resolve_use(
        &self,
        files: Files<'_>,
        source: &str,
        specifier: &str,
        inline: bool,
    ) -> Vec<(String, bool)> {
        let owners = self.owners(source);
        if owners.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(String, bool)> = Vec::new();
        for used in expand_use_tree(specifier) {
            let path = used.segments;
            if path.is_empty() {
                continue;
            }
            // A source owned by several roots names a file only when every root agrees.
            let mut agreed: Option<String> = None;
            let mut heuristic = false;
            let mut consistent = true;
            for (root, module) in &owners {
                match self.resolve_path(files, *root, module, &path, inline) {
                    None => consistent = false,
                    Some((file, loose)) => {
                        heuristic |= loose;
                        match &agreed {
                            None => agreed = Some(file),
                            Some(first) => consistent &= *first == file,
                        }
                    }
                }
            }
            if let (true, Some(file)) = (consistent, agreed) {
                if file != source && !found.iter().any(|(seen, _)| *seen == file) {
                    found.push((file, heuristic));
                }
            }
        }
        found
    }

    /// The file one `use` path names from the module `module` of crate root `root`, and whether
    /// the match is heuristic.
    fn resolve_path(
        &self,
        files: Files<'_>,
        root: usize,
        module: &[String],
        path: &[String],
        inline: bool,
    ) -> Option<(String, bool)> {
        let exact = |file: Option<String>| file.map(|file| (file, false));
        match path.first().map(String::as_str)? {
            "crate" | "$crate" => exact(self.descend(files, root, &[], &path[1..])),
            "self" | "super" if inline => None,
            "self" => exact(self.descend(files, root, module, &path[1..])),
            "super" => {
                let supers = path.iter().take_while(|part| *part == "super").count();
                if supers > module.len() {
                    None
                } else {
                    let parent = &module[..module.len() - supers];
                    exact(self.descend(files, root, parent, &path[supers..]))
                }
            }
            name => {
                let mut local = module.to_vec();
                local.push(name.to_owned());
                let local = !inline && self.module_file(files, root, &local).is_some();
                let (external, declared) = self.extern_crate(root, name);
                match external {
                    // A module in scope and a dependency crate of one name: rustc refuses the
                    // path as ambiguous, so no file is named.
                    Extern::One(_) | Extern::Ambiguous if local && declared => None,
                    _ if local => exact(self.descend(files, root, module, path)),
                    // A library the source's package does not declare is found by name alone:
                    // a looser match than a declared dependency.
                    Extern::One(library) => self
                        .descend(files, library, &[], &path[1..])
                        .map(|file| (file, !declared)),
                    Extern::Ambiguous => None,
                    Extern::Absent => {
                        if self.module_file(files, root, &[name.to_owned()]).is_some() {
                            exact(self.descend(files, root, &[], path))
                        } else {
                            None
                        }
                    }
                }
            }
        }
    }
}

fn strip_directory<'a>(path: &'a str, directory: &str) -> Option<&'a str> {
    if directory.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(directory)?.strip_prefix('/')
    }
}

/// Each target kind with a `[[kind]]` table: its `auto*` key and the directory its automatic
/// targets live in, in the order the directories sort.
const TARGET_KINDS: [(&str, &str, &str); 4] = [
    ("bench", "autobenches", "benches"),
    ("example", "autoexamples", "examples"),
    ("bin", "autobins", "src/bin"),
    ("test", "autotests", "tests"),
];

/// Target auto-discovery of one manifest: the `auto*` keys of `[package]`, its `edition`, and the
/// kind, name and whether a `path` is given of each `[[bin]]`, `[[test]]`, `[[example]]` and
/// `[[bench]]` table.
#[derive(Debug, Default)]
struct Discovery {
    auto: BTreeMap<String, bool>,
    edition: Option<String>,
    declared: Vec<(String, Option<String>, bool)>,
}

impl Discovery {
    fn scan(text: &str) -> Self {
        let mut discovery = Discovery::default();
        let mut section = String::new();
        for line in text.lines() {
            let line = uncommented(line).trim();
            if let Some(header) = line.strip_prefix("[[") {
                section = header
                    .trim_end_matches(']')
                    .trim()
                    .trim_matches('"')
                    .to_owned();
                if TARGET_KINDS.iter().any(|(kind, ..)| *kind == section) {
                    discovery.declared.push((section.clone(), None, false));
                }
                continue;
            }
            if let Some(header) = line.strip_prefix('[') {
                section = header.trim_end_matches(']').trim().to_owned();
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().trim_matches('"');
            let value = value.trim().trim_matches(|ch| ch == '"' || ch == '\'');
            if section == "package" {
                if key == "edition" || key.starts_with("edition.") {
                    discovery.edition = Some(value.to_owned());
                } else if key.starts_with("auto") && (value == "true" || value == "false") {
                    discovery.auto.insert(key.to_owned(), value == "true");
                }
            } else if let Some(target) = discovery.declared.last_mut() {
                if target.0 == section {
                    match key {
                        "name" => target.1 = Some(value.to_owned()),
                        "path" => target.2 = true,
                        _ => {}
                    }
                }
            }
        }
        discovery
    }

    /// Whether targets of `kind` are discovered automatically: `key` (`autobins` and so on) when
    /// set; otherwise always from the 2018 edition on, and in the 2015 edition (also when no
    /// `edition` is given) only while no `[[kind]]` table is declared.
    fn discovers(&self, kind: &str, key: &str) -> bool {
        match self.auto.get(key) {
            Some(enabled) => *enabled,
            None => {
                self.edition
                    .as_deref()
                    .is_some_and(|edition| edition != "2015")
                    || !self.declared.iter().any(|(declared, ..)| declared == kind)
            }
        }
    }

    /// The kind and name of each declared target that gives no `path`, whose file is inferred.
    fn unpathed(&self) -> impl Iterator<Item = (&str, &str)> {
        self.declared
            .iter()
            .filter(|(_, _, has_path)| !has_path)
            .filter_map(|(kind, name, _)| Some((kind.as_str(), name.as_deref()?)))
    }
}

fn uncommented(line: &str) -> &str {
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

fn auto_target(rest: &str) -> bool {
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        ["src", "bin", name] | ["tests", name] | ["examples", name] | ["benches", name] => {
            name.ends_with(".rs")
        }
        ["src", "bin", _, "main.rs"]
        | ["tests", _, "main.rs"]
        | ["examples", _, "main.rs"]
        | ["benches", _, "main.rs"] => true,
        _ => false,
    }
}

fn split_path(text: &str) -> Vec<String> {
    text.split("::")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn split_top_level(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, ch) in text.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// One path a `use` argument names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsePath {
    /// The path without a trailing `self` or `*`.
    pub segments: Vec<String>,
    /// The name after `as`, when the leaf is renamed.
    pub alias: Option<String>,
    /// Whether the leaf is `*`.
    pub glob: bool,
}

fn expand_into(text: &str, prefix: &[String], out: &mut Vec<UsePath>) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if let Some(open) = text.find('{') {
        let Some(close) = text.rfind('}') else {
            return;
        };
        if close < open {
            return;
        }
        let mut next = prefix.to_vec();
        next.extend(split_path(&text[..open]));
        for part in split_top_level(&text[open + 1..close]) {
            expand_into(part, &next, out);
        }
        return;
    }
    let (bare, alias) = match text.split_once(" as ") {
        Some((path, alias)) => (path, Some(alias.trim().to_owned())),
        None => (text, None),
    };
    let mut segments = prefix.to_vec();
    segments.extend(split_path(bare));
    let mut glob = false;
    if segments.len() > 1 {
        match segments.last().map(String::as_str) {
            Some("*") => {
                glob = true;
                segments.pop();
            }
            Some("self") => {
                segments.pop();
            }
            _ => {}
        }
    }
    if !segments.is_empty() {
        out.push(UsePath {
            segments,
            alias,
            glob,
        });
    }
}

/// The paths a `use` argument names, every group `{...}` expanded; a `self` or `*` leaf names
/// its parent module.
pub(crate) fn expand_use_tree(specifier: &str) -> Vec<UsePath> {
    let mut out = Vec::new();
    expand_into(specifier, &[], &mut out);
    out
}
