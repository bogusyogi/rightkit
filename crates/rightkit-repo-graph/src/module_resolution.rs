//! Native Rust port of the identity-resolution logic from
//! `blueprint/src/providers/build.mjs`, `.../modules/javascript.mjs`, and
//! `.../modules/python-resolver.mjs`.
//!
//! Discipline ported from the legacy source and preserved exactly:
//! - **Exact-first**: a deterministic/exact match always wins over a
//!   heuristic one; heuristics are never consulted once an exact match
//!   exists.
//! - **Same-tier ambiguity stops resolution**: when two candidates tie at
//!   the same confidence tier, resolution does not silently pick one — it
//!   surfaces as `Ambiguous` with the tied candidate list, mirroring the
//!   tier-rank discipline in `recall_circuit.rs`.
//! - **Typed miss/unsupported reasons**: any non-`Resolved` outcome carries
//!   a typed reason (an enum here, not a silent `None`/`null`), mirroring
//!   the `miss(reason)` pattern in `python-resolver.mjs`.
//!
//! Python resolution (`resolve_python_module`) is a complete, field-for-
//! field port of `python-resolver.mjs`, including the full stdlib set and
//! the exact precedence: relative (dot-prefixed) specifiers first, then
//! stdlib exclusion, then configured-root package/module resolution with
//! `__init__.py` re-export following (`namedTarget`).
//!
//! JavaScript/TypeScript resolution (`resolve_js_module`) ports
//! `javascript.mjs`: relative-specifier resolution (exact / extension /
//! ambiguous-extension / index / ambiguous-index), absolute-path handling,
//! and bare-specifier handling in the legacy order: `package.json` `imports`
//! for a `#` specifier, then `tsconfig.json`/`jsconfig.json` `paths` and
//! `baseUrl`, then workspace packages (`package.json` `workspaces`, and
//! `pnpm-workspace.yaml`, which the legacy resolver did not read) through their
//! `exports`, `module`/`main` or subpath, and last an external package. The
//! bare rules run over a [`JsFs`] so one implementation serves both the disk
//! (`resolve_js_module`) and the build pass's in-memory file map
//! ([`JsModuleIndex`], used by `graph.rs`).
//!
//! Cross-file identity resolution (exact-first / same-tier-ambiguity-stops)
//! is exposed generically via [`resolve_exact_first`], operating over the
//! same [`crate::confidence_tiers`] tier vocabulary already used by
//! `recall_circuit.rs`, so both modules share one tier-rank definition of
//! "specificity."

use crate::confidence_tiers::EDGE_CONFIDENCE_TIER_ORDER;
use crate::graph::FileRecord;
use serde::de::{Deserializer, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::rc::Rc;

// ---------------------------------------------------------------------
// Exact-first cross-file identity resolution (build.mjs discipline)
// ---------------------------------------------------------------------

/// One candidate binding for a symbol/import, tagged with the confidence
/// tier it was resolved at.
#[derive(Debug, Clone)]
pub struct IdentityCandidate {
    pub target_id: String,
    pub confidence_tier: String,
}

/// Outcome of exact-first cross-file identity resolution.
#[derive(Debug, Clone, PartialEq)]
pub enum IdentityResolution {
    /// A single best-tier candidate, with no other candidate tying it.
    Resolved {
        target_id: String,
        confidence_tier: String,
    },
    /// Two or more candidates tied at the best (lowest-rank) tier present.
    /// Resolution STOPS rather than silently picking one.
    Ambiguous {
        confidence_tier: String,
        candidates: Vec<String>,
    },
    /// No candidates at all.
    Unresolved { reason: &'static str },
}

fn tier_rank(tier: &str) -> i64 {
    EDGE_CONFIDENCE_TIER_ORDER
        .iter()
        .position(|t| *t == tier)
        .map(|i| i as i64)
        .unwrap_or(EDGE_CONFIDENCE_TIER_ORDER.len() as i64)
}

/// Exact-first resolution: pick the candidate(s) at the best (lowest-rank,
/// i.e. most certain) tier present. If exactly one candidate occupies that
/// tier, it resolves. If two or more tie at that tier, resolution stops and
/// reports `Ambiguous` — it never falls through to a lower tier or picks
/// arbitrarily among ties, and it never lets a worse tier "outvote" a
/// better one by count.
pub fn resolve_exact_first(candidates: &[IdentityCandidate]) -> IdentityResolution {
    if candidates.is_empty() {
        return IdentityResolution::Unresolved {
            reason: "no_candidates",
        };
    }
    let best_rank = candidates
        .iter()
        .map(|c| tier_rank(&c.confidence_tier))
        .min()
        .unwrap();
    let best: Vec<&IdentityCandidate> = candidates
        .iter()
        .filter(|c| tier_rank(&c.confidence_tier) == best_rank)
        .collect();
    if best.len() == 1 {
        IdentityResolution::Resolved {
            target_id: best[0].target_id.clone(),
            confidence_tier: best[0].confidence_tier.clone(),
        }
    } else {
        let mut ids: Vec<String> = best.iter().map(|c| c.target_id.clone()).collect();
        ids.sort();
        ids.dedup();
        IdentityResolution::Ambiguous {
            confidence_tier: best[0].confidence_tier.clone(),
            candidates: ids,
        }
    }
}

// ---------------------------------------------------------------------
// python-resolver.mjs — complete field-for-field port
// ---------------------------------------------------------------------

pub const RESOLVED: &str = "RESOLVED";
pub const UNRESOLVED: &str = "UNRESOLVED";

/// Full CPython 3 standard-library module set, ported verbatim from
/// `python-resolver.mjs`'s `STDLIB` set (not abbreviated).
pub const PY_STDLIB: &[&str] = &[
    "__future__",
    "abc",
    "argparse",
    "array",
    "ast",
    "asyncio",
    "base64",
    "binascii",
    "bisect",
    "builtins",
    "bz2",
    "calendar",
    "cmath",
    "collections",
    "concurrent",
    "configparser",
    "contextlib",
    "contextvars",
    "copy",
    "csv",
    "ctypes",
    "dataclasses",
    "datetime",
    "decimal",
    "difflib",
    "dis",
    "email",
    "encodings",
    "enum",
    "errno",
    "functools",
    "gc",
    "getopt",
    "getpass",
    "gettext",
    "glob",
    "graphlib",
    "gzip",
    "hashlib",
    "heapq",
    "hmac",
    "html",
    "http",
    "importlib",
    "inspect",
    "io",
    "ipaddress",
    "itertools",
    "json",
    "keyword",
    "linecache",
    "locale",
    "logging",
    "lzma",
    "math",
    "mimetypes",
    "mmap",
    "multiprocessing",
    "operator",
    "os",
    "pathlib",
    "pdb",
    "pickle",
    "pkgutil",
    "platform",
    "pprint",
    "queue",
    "random",
    "re",
    "secrets",
    "select",
    "selectors",
    "shelve",
    "shlex",
    "shutil",
    "signal",
    "site",
    "socket",
    "sqlite3",
    "ssl",
    "stat",
    "statistics",
    "string",
    "struct",
    "subprocess",
    "sys",
    "sysconfig",
    "tempfile",
    "textwrap",
    "threading",
    "time",
    "timeit",
    "tkinter",
    "token",
    "tokenize",
    "tomllib",
    "trace",
    "traceback",
    "types",
    "typing",
    "unicodedata",
    "unittest",
    "urllib",
    "uuid",
    "venv",
    "warnings",
    "weakref",
    "webbrowser",
    "winreg",
    "xml",
    "zipfile",
    "zlib",
    "zoneinfo",
];

fn py_stdlib_has(name: &str) -> bool {
    PY_STDLIB.contains(&name)
}

#[derive(Debug, Clone, PartialEq)]
pub struct PyMiss {
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PyHit {
    pub resolved: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PyResolution {
    Resolved(PyHit),
    Unresolved(PyMiss),
}

fn miss(reason: impl Into<String>) -> PyResolution {
    PyResolution::Unresolved(PyMiss {
        reason: reason.into(),
    })
}
fn hit(resolved: PathBuf, reason: impl Into<String>) -> PyResolution {
    PyResolution::Resolved(PyHit {
        resolved,
        reason: reason.into(),
    })
}

fn read_to_string_opt(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Mirrors `inside(root, target)`: `target` is `root` itself or strictly
/// beneath it.
fn inside(root: &Path, target: &Path) -> bool {
    target.strip_prefix(root).is_ok()
}

#[derive(Debug, Clone)]
pub struct PySpecifier {
    pub specifier: String,
    pub imported_name: Option<String>,
    pub line: usize,
}

/// Mirrors `extractPythonModuleSpecifiers`.
pub fn extract_python_module_specifiers(text: &str) -> Vec<PySpecifier> {
    let mut found = Vec::new();
    for (index, line) in text.split(['\n']).enumerate() {
        let line = line.trim_end_matches('\r');
        if let Some(caps) = FROM_IMPORT_RE.captures(line) {
            found.push(PySpecifier {
                specifier: caps[1].to_string(),
                imported_name: Some(caps[2].to_string()),
                line: index + 1,
            });
            continue;
        }
        if let Some(caps) = IMPORT_RE.captures(line) {
            found.push(PySpecifier {
                specifier: caps[1].to_string(),
                imported_name: None,
                line: index + 1,
            });
        }
    }
    found
}

use regex::Regex;
use std::sync::LazyLock;

static FROM_IMPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*from\s+([.A-Za-z_]\w*(?:\.\w+)*)\s+import\s+([A-Za-z_]\w*)").unwrap()
});
static IMPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*import\s+([A-Za-z_]\w*(?:\.\w+)*)").unwrap());
static PYPROJECT_PACKAGE_DIR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"package-dir\s*=\s*\{[^}]*["']?["']\s*=\s*["']([^"']+)["']"#).unwrap()
});
static PYPROJECT_FIND_SECTION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)\[tool\.setuptools\.packages\.find\](.*?)(?:\n\[|$)").unwrap()
});
static WHERE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bwhere\s*=\s*\[?\s*["']([^"']+)["']"#).unwrap());
static SETUPCFG_OPTIONS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\[options\](.*?)(?:\n\[|$)").unwrap());
static SETUPCFG_PACKAGE_DIR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"package_dir\s*=\s*(?:\r?\n\s*)?=\s*([^\s#;]+)").unwrap());
static SETUPCFG_FIND_SECTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\[options\.packages\.find\](.*?)(?:\n\[|$)").unwrap());
static SETUPCFG_WHERE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bwhere\s*=\s*([^\s#;]+)").unwrap());
static VALID_MODULE_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_]\w*$").unwrap());
static RELATIVE_IMPORT_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*from\s+(\.+)([\w.]*)\s+import\s+(.+)$").unwrap());

#[derive(Debug, Clone)]
pub struct PyProjectInfo {
    pub roots: Vec<PathBuf>,
    pub has_pyproject: bool,
    pub has_setup_cfg: bool,
}

fn configured_roots(root: &Path) -> PyProjectInfo {
    if let Some(pyproject) = read_to_string_opt(&root.join("pyproject.toml")) {
        let package_dir = PYPROJECT_PACKAGE_DIR_RE
            .captures(&pyproject)
            .map(|c| c[1].to_string());
        let find_section = PYPROJECT_FIND_SECTION_RE
            .captures(&pyproject)
            .map(|c| c[1].to_string());
        let where_ = find_section
            .as_deref()
            .and_then(|s| WHERE_RE.captures(s))
            .map(|c| c[1].to_string());
        let selected = package_dir.or(where_);
        if let Some(selected) = selected {
            let candidate = root.join(&selected);
            let roots = if candidate.exists() {
                vec![candidate]
            } else {
                vec![]
            };
            return PyProjectInfo {
                roots,
                has_pyproject: true,
                has_setup_cfg: false,
            };
        }
        return PyProjectInfo {
            roots: vec![root.to_path_buf()],
            has_pyproject: true,
            has_setup_cfg: false,
        };
    }
    if let Some(setup_cfg) = read_to_string_opt(&root.join("setup.cfg")) {
        let options = SETUPCFG_OPTIONS_RE
            .captures(&setup_cfg)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        let package_dir = SETUPCFG_PACKAGE_DIR_RE
            .captures(&options)
            .map(|c| c[1].to_string());
        let find_section = SETUPCFG_FIND_SECTION_RE
            .captures(&setup_cfg)
            .map(|c| c[1].to_string());
        let where_ = find_section
            .as_deref()
            .and_then(|s| SETUPCFG_WHERE_RE.captures(s))
            .map(|c| c[1].to_string());
        let selected = package_dir.or(where_);
        if let Some(selected) = selected {
            let candidate = root.join(&selected);
            let roots = if candidate.exists() {
                vec![candidate]
            } else {
                vec![]
            };
            return PyProjectInfo {
                roots,
                has_pyproject: false,
                has_setup_cfg: true,
            };
        }
        return PyProjectInfo {
            roots: vec![root.to_path_buf()],
            has_pyproject: false,
            has_setup_cfg: true,
        };
    }
    PyProjectInfo {
        roots: vec![root.to_path_buf()],
        has_pyproject: false,
        has_setup_cfg: false,
    }
}

/// Mirrors `pythonProjectInfo`.
pub fn python_project_info(repo_root: &Path) -> PyProjectInfo {
    let root = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    let found = configured_roots(&root);
    PyProjectInfo {
        roots: found
            .roots
            .iter()
            .map(|p| p.canonicalize().unwrap_or_else(|_| p.clone()))
            .collect(),
        has_pyproject: found.has_pyproject,
        has_setup_cfg: found.has_setup_cfg,
    }
}

/// Mirrors `directTarget(base, fromFile)`.
fn direct_target(base: &Path) -> Option<PyResolution> {
    let file = PathBuf::from(format!("{}.py", base.display()));
    if file.is_file() {
        return Some(hit(file, "module"));
    }
    let init = base.join("__init__.py");
    if init.is_file() {
        Some(hit(init, "package"))
    } else {
        None
    }
}

/// Mirrors `namedTarget(packageInit, importedName)`.
fn named_target(package_init: &Path, imported_name: &str) -> Option<PyResolution> {
    let dir = package_init.parent()?;
    if let Some(PyResolution::Resolved(direct)) = direct_target(&dir.join(imported_name)) {
        return Some(hit(direct.resolved, "package_submodule"));
    }
    let text = read_to_string_opt(package_init).unwrap_or_default();
    for line in text.split(['\n']) {
        let line = line.trim_end_matches('\r');
        let Some(caps) = RELATIVE_IMPORT_LINE_RE.captures(line) else {
            continue;
        };
        let dots = caps[1].len();
        let names: Vec<String> = caps[3]
            .split(',')
            .map(|n| {
                let n = n.trim();
                let parts: Vec<&str> = n.split_whitespace().collect();
                // pattern: NAME (as ALIAS)? -> take alias if present else name
                if let Some(pos) = parts.iter().position(|p| *p == "as") {
                    parts
                        .get(pos + 1)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| parts[0].to_string())
                } else {
                    parts.first().map(|s| s.to_string()).unwrap_or_default()
                }
            })
            .collect();
        if !names.iter().any(|n| n == imported_name) {
            continue;
        }
        let mut base = dir.to_path_buf();
        for _ in 1..dots {
            base = base.parent().map(Path::to_path_buf).unwrap_or(base);
        }
        let module_path = &caps[2];
        let parts: Vec<&str> = module_path.split('.').filter(|s| !s.is_empty()).collect();
        let target_base = parts.iter().fold(base, |acc, p| acc.join(p));
        if let Some(PyResolution::Resolved(target)) = direct_target(&target_base) {
            return Some(hit(target.resolved, "init_reexport"));
        }
    }
    None
}

/// Mirrors `relativeImport`.
fn relative_import(
    clean: &str,
    dots: usize,
    from_file: &Path,
    root: &Path,
    imported_name: Option<&str>,
) -> PyResolution {
    let mut base = from_file
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    for _ in 1..dots {
        base = base.parent().map(Path::to_path_buf).unwrap_or(base);
    }
    if !inside(root, &base) {
        return miss("relative_above_root");
    }
    let rest: &str = &clean[dots..];
    let parts: Vec<&str> = rest.split('.').filter(|s| !s.is_empty()).collect();
    let dotted = ".".repeat(dots) + &parts.join(".");
    let target = if !parts.is_empty() {
        let target_base = parts.iter().fold(base.clone(), |acc, p| acc.join(p));
        direct_target(&target_base)
    } else {
        Some(hit(base.join("__init__.py"), "package"))
    };
    let Some(PyResolution::Resolved(target)) = target else {
        return miss(format!("missing_relative:{dotted}"));
    };
    if !target.resolved.is_file() {
        return miss(format!("missing_relative:{dotted}"));
    }
    let is_init = target.resolved.file_name().and_then(|n| n.to_str()) == Some("__init__.py");
    if let (Some(name), true) = (imported_name, is_init) {
        return named_target(&target.resolved, name)
            .unwrap_or_else(|| miss(format!("missing_relative:{dotted}")));
    }
    hit(
        target.resolved.clone(),
        if is_init {
            "relative_package"
        } else {
            "relative_module"
        },
    )
}

#[derive(Debug, Clone, Default)]
pub struct PyResolveInput<'a> {
    pub specifier: &'a str,
    pub from_file: &'a str,
    pub repo_root: &'a str,
    pub imported_name: Option<&'a str>,
}

/// Mirrors `resolvePythonModule`. Exact precedence: relative (dot-prefixed)
/// specifiers first, then stdlib exclusion, then configured-root
/// package/module resolution with `__init__.py` re-export following.
pub fn resolve_python_module(input: PyResolveInput) -> PyResolution {
    if input.specifier.trim().is_empty()
        || input.from_file.trim().is_empty()
        || input.repo_root.trim().is_empty()
    {
        return miss("missing_input");
    }
    let clean = input.specifier.trim();
    let root = Path::new(input.repo_root)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(input.repo_root));
    let source = Path::new(input.from_file)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(input.from_file));
    let dots = clean.chars().take_while(|c| *c == '.').count();
    if dots > 0 {
        return relative_import(clean, dots, &source, &root, input.imported_name);
    }
    let top = clean.split('.').next().unwrap_or("");
    if !VALID_MODULE_NAME_RE.is_match(top) {
        return miss(format!("invalid_module_name:{clean}"));
    }
    if py_stdlib_has(top) {
        return miss(format!("stdlib:{top}"));
    }
    for search_root in python_project_info(&root).roots {
        let parts: Vec<&str> = clean.split('.').collect();
        let target_base = parts.iter().fold(search_root.clone(), |acc, p| acc.join(p));
        let Some(target) = direct_target(&target_base) else {
            continue;
        };
        let PyResolution::Resolved(target) = target else {
            continue;
        };
        let is_init = target.resolved.file_name().and_then(|n| n.to_str()) == Some("__init__.py");
        if let (Some(name), true) = (input.imported_name, is_init) {
            return named_target(&target.resolved, name)
                .unwrap_or_else(|| miss(format!("not_repo_module:{top}")));
        }
        return hit(target.resolved, "package");
    }
    miss(format!("not_repo_module:{top}"))
}

/// Mirrors `readRepoFile`: path-confinement-checked file read.
pub fn read_repo_file(repo_root: &Path, relative_path: &Path) -> Option<String> {
    let root = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    let target = root.join(relative_path);
    let target = target.canonicalize().unwrap_or(target);
    if inside(&root, &target) {
        read_to_string_opt(&target)
    } else {
        None
    }
}

// ---------------------------------------------------------------------
// javascript.mjs — core relative/absolute resolution (scoped port; see
// module doc for what is intentionally not ported)
// ---------------------------------------------------------------------

const TS_EXTENSIONS: &[&str] = &[
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".json",
];
const JS_EXTENSIONS: &[&str] = &[".js", ".mjs", ".cjs", ".json"];

#[derive(Debug, Clone, PartialEq)]
pub enum JsResolution {
    Resolved {
        resolved: PathBuf,
        reason: &'static str,
    },
    Ambiguous {
        candidates: Vec<PathBuf>,
        reason: &'static str,
    },
    Unresolved {
        reason: &'static str,
    },
    OutsideRepo,
    /// A package that is not part of the repository (`external_package`), or whose
    /// `node_modules` copy is not available (`external_package_unavailable`).
    External {
        package_name: String,
        reason: &'static str,
    },
    Unsupported(&'static str),
}

fn is_file(p: &Path) -> bool {
    p.is_file()
}
fn is_dir(p: &Path) -> bool {
    p.is_dir()
}

/// Mirrors `tryResolveFile(baseDir, specifier, extensions)`.
fn try_resolve_file(base_dir: &Path, specifier: &str, extensions: &[&str]) -> JsResolution {
    let candidate = base_dir.join(specifier);
    if is_file(&candidate) {
        return JsResolution::Resolved {
            resolved: candidate,
            reason: "exact",
        };
    }
    let ext_candidates: Vec<PathBuf> = extensions
        .iter()
        .map(|ext| PathBuf::from(format!("{}{}", candidate.display(), ext)))
        .filter(|p| is_file(p))
        .collect();
    if ext_candidates.len() == 1 {
        return JsResolution::Resolved {
            resolved: ext_candidates[0].clone(),
            reason: "extension",
        };
    }
    if ext_candidates.len() > 1 {
        return JsResolution::Ambiguous {
            candidates: ext_candidates,
            reason: "ambiguous_extension",
        };
    }
    if is_dir(&candidate) {
        let index = candidate.join("index");
        let index_candidates: Vec<PathBuf> = extensions
            .iter()
            .map(|ext| PathBuf::from(format!("{}{}", index.display(), ext)))
            .filter(|p| is_file(p))
            .collect();
        if index_candidates.len() == 1 {
            return JsResolution::Resolved {
                resolved: index_candidates[0].clone(),
                reason: "index",
            };
        }
        if index_candidates.len() > 1 {
            return JsResolution::Ambiguous {
                candidates: index_candidates,
                reason: "ambiguous_index",
            };
        }
    }
    JsResolution::Unresolved { reason: "missing" }
}

#[derive(Debug, Clone)]
pub struct JsResolveInput<'a> {
    pub specifier: &'a str,
    pub from_file: &'a str,
    pub repo_root: Option<&'a str>,
    pub is_typescript: bool,
}

/// Mirrors `resolveModuleSpecifier`: absolute and relative specifiers first, then the bare rules
/// of [`JsProject`] (a bare specifier needs `repo_root`, else it is `Unsupported`).
pub fn resolve_js_module(input: JsResolveInput) -> JsResolution {
    if input.specifier.is_empty() || input.from_file.is_empty() {
        return JsResolution::Unresolved {
            reason: "missing_input",
        };
    }
    let extensions: &[&str] = if input.is_typescript {
        TS_EXTENSIONS
    } else {
        JS_EXTENSIONS
    };
    let root = input.repo_root.map(|r| {
        Path::new(r)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(r))
    });
    let from_file = Path::new(input.from_file);

    if Path::new(input.specifier).is_absolute() {
        let absolute = PathBuf::from(input.specifier);
        if let Some(root) = &root {
            let canon = absolute.canonicalize().unwrap_or_else(|_| absolute.clone());
            if !inside(root, &canon) {
                return JsResolution::OutsideRepo;
            }
        }
        return if is_file(&absolute) {
            JsResolution::Resolved {
                resolved: absolute,
                reason: "absolute",
            }
        } else {
            JsResolution::Unresolved { reason: "missing" }
        };
    }

    if input.specifier.starts_with('.') || input.specifier.starts_with('/') {
        let base_dir = from_file.parent().unwrap_or_else(|| Path::new("."));
        let result = try_resolve_file(base_dir, input.specifier, extensions);
        if let Some(root) = &root {
            let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
            let outside = match &result {
                JsResolution::Resolved { resolved, .. } => !inside(root, &canon(resolved)),
                JsResolution::Ambiguous { candidates, .. } => {
                    candidates.iter().any(|c| !inside(root, &canon(c)))
                }
                _ => false,
            };
            if outside {
                return JsResolution::OutsideRepo;
            }
        }
        return match result {
            JsResolution::Resolved { resolved, .. } => JsResolution::Resolved {
                resolved,
                reason: "relative",
            },
            other => other,
        };
    }

    let Some(root) = &root else {
        return JsResolution::Unsupported("bare_specifier_requires_repo_root");
    };
    let relative_from = if from_file.is_relative() {
        from_file.to_path_buf()
    } else {
        let canonical = from_file
            .canonicalize()
            .unwrap_or_else(|_| from_file.to_path_buf());
        match canonical.strip_prefix(root) {
            Ok(relative) => relative.to_path_buf(),
            Err(_) => return JsResolution::OutsideRepo,
        }
    };
    let project = JsProject::new(DiskFs { root: root.clone() });
    let result = project.resolve(
        input.specifier,
        &normalize_memory_path(&relative_from),
        input.is_typescript,
        js_conditions(input.is_typescript),
        0,
    );
    match result.status {
        JsStatus::Resolved => JsResolution::Resolved {
            resolved: root.join(result.resolved.unwrap_or_default()),
            reason: result.reason.unwrap_or("resolved"),
        },
        JsStatus::Ambiguous => JsResolution::Ambiguous {
            candidates: result
                .candidates
                .iter()
                .map(|candidate| root.join(candidate))
                .collect(),
            reason: result.reason.unwrap_or("ambiguous"),
        },
        JsStatus::External => JsResolution::External {
            package_name: result.external_package.unwrap_or_default(),
            reason: result.reason.unwrap_or("external_package"),
        },
        JsStatus::Unresolved if result.reason == Some("outside_repo") => JsResolution::OutsideRepo,
        JsStatus::Unresolved => JsResolution::Unresolved {
            reason: result.reason.unwrap_or("missing"),
        },
    }
}

#[derive(Debug, Clone)]
pub struct JsSpecifier {
    pub specifier: String,
    pub line: usize,
}

static IMPORT_EXPORT_FROM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:import|export)(?:\s+type)?[\s\S]*?\sfrom\s+["']([^"']+)["']"#).unwrap()
});
static IMPORT_BARE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"import\s*["']([^"']+)["']"#).unwrap());
static REQUIRE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"require\s*\(\s*["']([^"']+)["']\s*\)"#).unwrap());

/// Mirrors `extractJavaScriptModuleSpecifiers` (line-scoped, dedup by
/// specifier+line).
pub fn extract_javascript_module_specifiers(text: &str) -> Vec<JsSpecifier> {
    let mut found: Vec<JsSpecifier> = Vec::new();
    let mut seen: HashSet<(String, usize)> = HashSet::new();
    for (index, line) in text.split(['\n']).enumerate() {
        let line_no = index + 1;
        for re in [&*IMPORT_EXPORT_FROM_RE, &*IMPORT_BARE_RE, &*REQUIRE_RE] {
            for caps in re.captures_iter(line) {
                let spec = caps[1].to_string();
                let key = (spec.clone(), line_no);
                if seen.insert(key) {
                    found.push(JsSpecifier {
                        specifier: spec,
                        line: line_no,
                    });
                }
            }
        }
    }
    found
}

// ---------------------------------------------------------------------
// In-memory build-pass adapter (wires this module into graph.rs)
// ---------------------------------------------------------------------
//
// `graph.rs`'s build pass operates over an abstract `FileRecord` map, not
// the filesystem: generations are built from synthetic/scanned file sets
// (including in tests and re-anchor paths) that need not exist on disk, so
// `resolve_js_module`/`resolve_python_module` above (which stat real files)
// cannot be called directly from the build pass. These two functions are a
// verbatim, disk-free port of graph.rs's former `import_specifiers` /
// `resolve_import` — same specifier-extraction patterns, same candidate
// order, same first-match-wins semantics — so swapping the call site is a
// pure relocation with no behavior change (proved by
// `tests/parity_module_resolution_wired.rs`). Full ambiguity/typed-miss
// resolution (`JsResolution`/`PyResolution` above) requires real file/
// directory existence and is out of scope for the in-memory build pass;
// this is the module's one intentionally-unwired surface, recorded in the
// lane receipt rather than silently narrowed.

static PY_FROM_IMPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*from\s+([.A-Za-z_]\w*(?:\.\w+)*)\s+import").unwrap());
static PY_IMPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*import\s+([A-Za-z_]\w*(?:\.\w+)*)").unwrap());
static RS_USE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:pub\s+)?use\s+([^;]+)").unwrap());
static RS_MOD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:pub\s+)?mod\s+([A-Za-z_]\w*)\s*;").unwrap());

/// Verbatim port of graph.rs's former `import_specifiers(ext, text)`.
pub fn import_specifiers_in_files(ext: &str, text: &str) -> Vec<String> {
    let patterns: Vec<&Regex> = if ext == "py" {
        vec![&*PY_FROM_IMPORT_RE, &*PY_IMPORT_RE]
    } else if ext == "rs" {
        vec![&*RS_USE_RE, &*RS_MOD_RE]
    } else {
        vec![&*IMPORT_EXPORT_FROM_RE, &*IMPORT_BARE_RE, &*REQUIRE_RE]
    };
    let mut out = std::collections::BTreeSet::new();
    for pattern in patterns {
        for line in text.lines() {
            if let Some(c) = pattern.captures(line) {
                if let Some(m) = c.get(1) {
                    out.insert(m.as_str().to_owned());
                }
            }
        }
    }
    out.into_iter().collect()
}

/// Verbatim port of graph.rs's former `resolve_import(source, specifier,
/// files)`: relative specifiers only, first candidate present in the file
/// map wins (no ambiguity signal — see module doc scope note above).
pub fn resolve_import_in_files(
    source: &str,
    specifier: &str,
    files: &BTreeMap<String, &FileRecord>,
) -> Option<String> {
    resolve_import_with(source, specifier, |path| files.contains_key(path))
}

/// Resolve an import using a caller-owned path predicate. This keeps
/// incremental repair on its existing index without materializing or cloning
/// the complete repository file set for each affected file.
pub fn resolve_import_with<F>(source: &str, specifier: &str, contains_path: F) -> Option<String>
where
    F: Fn(&str) -> bool,
{
    if !specifier.starts_with('.') && !source.ends_with(".rs") && !source.ends_with(".py") {
        return None;
    }
    let source_path = Path::new(source);
    let parent = source_path.parent().unwrap_or_else(|| Path::new(""));
    // Path::join treats .worker as a hidden filename, while Python's leading
    // dots denote parent traversal. Likewise, ./worker must lose its
    // current-directory component before looking up an in-memory path.
    let (base_parent, clean_specifier) = if source.ends_with(".py") && specifier.starts_with('.') {
        let dots = specifier.chars().take_while(|c| *c == '.').count();
        let mut parent = parent.to_path_buf();
        for _ in 1..dots {
            parent = parent
                .parent()
                .unwrap_or_else(|| Path::new(""))
                .to_path_buf();
        }
        (
            parent,
            specifier[dots..].trim_start_matches('.').replace('.', "/"),
        )
    } else {
        (
            parent.to_path_buf(),
            specifier
                .strip_prefix("./")
                .unwrap_or(specifier)
                .to_string(),
        )
    };
    let base = normalize_memory_path(&base_parent.join(clean_specifier));
    let mut candidates = vec![base.clone()];
    if source.ends_with(".py") {
        candidates.extend([format!("{base}.py"), format!("{base}/__init__.py")]);
    } else if source.ends_with(".rs") {
        candidates.extend([format!("{base}.rs"), format!("{base}/mod.rs")]);
    } else {
        for ext in ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"] {
            candidates.push(format!("{base}.{ext}"));
            candidates.push(format!("{base}/index.{ext}"));
        }
    }
    candidates.into_iter().find(|p| contains_path(p))
}

// Normalize repository-relative paths used by the graph's in-memory file map.
fn normalize_memory_path(path: &Path) -> String {
    let mut components: Vec<String> = Vec::new();
    for component in path.to_string_lossy().replace('\\', "/").split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if components.last().is_some_and(|value| value != "..") {
                    components.pop();
                } else {
                    components.push("..".to_owned());
                }
            }
            value => components.push(value.to_owned()),
        }
    }
    components.join("/")
}

// ---------------------------------------------------------------------
// javascript.mjs: bare, aliased and package-declared specifiers
// ---------------------------------------------------------------------
//
// Everything below works on repository-relative, `/`-separated paths (`""` is the repository
// root) through [`JsFs`], so the same rules resolve against the disk and against the build
// pass's in-memory file map. Names follow `javascript.mjs` (`tryResolveFile`, `findUp`,
// `splitPackageSpecifier`, `matchPattern`, `selectConditionalTarget`, `selectExportsTarget`,
// `selectImportsTarget`, `resolveDeclaredTarget`, `resolvePackageDirectory`,
// `pathAliasCandidates`, `resolveTypeScriptConfig`, `findWorkspacePackage`,
// `resolvePackageImport`, `resolveModuleSpecifier`).

/// Import conditions of the legacy resolver: TypeScript importers also match `types`.
fn js_conditions(is_typescript: bool) -> &'static [&'static str] {
    if is_typescript {
        &["types", "import", "node", "default"]
    } else {
        &["import", "node", "default"]
    }
}

/// The legacy build pass treated `/\.[cm]?tsx?$/` importers as TypeScript.
fn is_typescript_path(path: &str) -> bool {
    let ext = path.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "ts" | "tsx" | "mts" | "cts"
    )
}

/// How the resolver reads the repository: the disk, or the files a build scanned.
trait JsFs {
    fn is_file(&self, path: &str) -> bool;
    fn is_dir(&self, path: &str) -> bool;
    fn read(&self, path: &str) -> Option<String>;
    fn child_dirs(&self, path: &str) -> Vec<String>;
}

struct DiskFs {
    root: PathBuf,
}

impl JsFs for DiskFs {
    fn is_file(&self, path: &str) -> bool {
        self.root.join(path).is_file()
    }
    fn is_dir(&self, path: &str) -> bool {
        self.root.join(path).is_dir()
    }
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(path)).ok()
    }
    fn child_dirs(&self, path: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.root.join(path)) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        names
    }
}

/// The build pass's view: scanned files by repository-relative path. A file with no text in
/// the scan (a digest-only record) is read from its absolute path.
struct MemFs<'m, 'f> {
    files: &'m BTreeMap<String, &'f FileRecord>,
}

impl JsFs for MemFs<'_, '_> {
    fn is_file(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }
    fn is_dir(&self, path: &str) -> bool {
        if path.is_empty() {
            return true;
        }
        let prefix = format!("{path}/");
        self.files
            .range::<str, _>((Bound::Included(prefix.as_str()), Bound::Unbounded))
            .next()
            .is_some_and(|(key, _)| key.starts_with(&prefix))
    }
    fn read(&self, path: &str) -> Option<String> {
        let file = self.files.get(path)?;
        file.text
            .clone()
            .or_else(|| std::fs::read_to_string(&file.absolute_path).ok())
    }
    fn child_dirs(&self, path: &str) -> Vec<String> {
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        let mut names: Vec<String> = Vec::new();
        for (key, _) in self
            .files
            .range::<str, _>((Bound::Included(prefix.as_str()), Bound::Unbounded))
        {
            let Some(rest) = key.strip_prefix(prefix.as_str()) else {
                break;
            };
            if let Some((dir, _)) = rest.split_once('/') {
                if names.last().map(String::as_str) != Some(dir) {
                    names.push(dir.to_owned());
                }
            }
        }
        names
    }
}

/// A JSON value that keeps object keys in file order. `serde_json::Value` sorts keys here (the
/// `preserve_order` feature is off) and the order of `exports` conditions decides which target
/// wins.
#[derive(Debug, Clone)]
enum Jv {
    Null,
    Other,
    Str(String),
    Arr(Vec<Jv>),
    Obj(Vec<(String, Jv)>),
}

impl Jv {
    /// The last entry of that name, as a JavaScript object keeps the last duplicate key.
    fn get(&self, key: &str) -> Option<&Jv> {
        match self {
            Jv::Obj(entries) => entries
                .iter()
                .rev()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Jv::Str(value) => Some(value),
            _ => None,
        }
    }
}

static NULL_JV: Jv = Jv::Null;

struct JvVisitor;

impl<'de> Visitor<'de> for JvVisitor {
    type Value = Jv;
    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> Result<Jv, E> {
        Ok(Jv::Null)
    }
    fn visit_bool<E>(self, _value: bool) -> Result<Jv, E> {
        Ok(Jv::Other)
    }
    fn visit_i64<E>(self, _value: i64) -> Result<Jv, E> {
        Ok(Jv::Other)
    }
    fn visit_u64<E>(self, _value: u64) -> Result<Jv, E> {
        Ok(Jv::Other)
    }
    fn visit_f64<E>(self, _value: f64) -> Result<Jv, E> {
        Ok(Jv::Other)
    }
    fn visit_str<E>(self, value: &str) -> Result<Jv, E> {
        Ok(Jv::Str(value.to_owned()))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Jv, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element::<Jv>()? {
            items.push(item);
        }
        Ok(Jv::Arr(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Jv, A::Error> {
        let mut entries = Vec::new();
        while let Some((key, value)) = map.next_entry::<String, Jv>()? {
            entries.push((key, value));
        }
        Ok(Jv::Obj(entries))
    }
}

impl<'de> Deserialize<'de> for Jv {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Jv, D::Error> {
        deserializer.deserialize_any(JvVisitor)
    }
}

static TRAILING_COMMA_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r",\s*([}\]])").unwrap());

/// Port of `stripJsonComments`: drops `//` and `/* */` comments outside strings.
fn strip_json_comments(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut quote = '"';
    let mut escaped = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == quote {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            in_string = true;
            quote = c;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            out.push('\n');
            i += 1;
            continue;
        }
        if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Port of `readJsonLike`: JSON with comments and trailing commas, `None` when unparseable.
fn parse_json_like(text: &str) -> Option<Jv> {
    let stripped = strip_json_comments(text.trim_start_matches('\u{feff}'));
    let cleaned = TRAILING_COMMA_RE.replace_all(&stripped, "$1");
    serde_json::from_str::<Jv>(&cleaned).ok()
}

/// Joins and normalizes repository-relative paths; `..` above the root stays as `..`.
fn rel_join(base: &str, specifier: &str) -> String {
    if base.is_empty() {
        normalize_memory_path(Path::new(specifier))
    } else {
        normalize_memory_path(Path::new(&format!("{base}/{specifier}")))
    }
}

fn rel_dirname(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn rel_inside(path: &str) -> bool {
    path != ".." && !path.starts_with("../")
}

/// Outcome class of a bare-specifier resolution (`status` of the legacy result objects).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsStatus {
    Resolved,
    Ambiguous,
    Unresolved,
    External,
}

/// Result of resolving one specifier, shaped as the legacy `resolvedCandidate`,
/// `ambiguousCandidates`, `unresolvedCandidate` and `externalCandidate` objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsBareResolution {
    pub status: JsStatus,
    /// Repository-relative path of the target file (`Resolved` only).
    pub resolved: Option<String>,
    /// The tied candidates (`Ambiguous`), sorted.
    pub candidates: Vec<String>,
    pub reason: Option<&'static str>,
    pub tier: Option<&'static str>,
    /// The `tsconfig.json` or `jsconfig.json` an alias came from.
    pub config_path: Option<String>,
    pub workspace_package: Option<String>,
    /// The package an `External` result names.
    pub external_package: Option<String>,
}

impl JsBareResolution {
    fn blank(status: JsStatus) -> Self {
        Self {
            status,
            resolved: None,
            candidates: Vec::new(),
            reason: None,
            tier: None,
            config_path: None,
            workspace_package: None,
            external_package: None,
        }
    }
    fn resolved(path: String, tier: &'static str, reason: Option<&'static str>) -> Self {
        Self {
            candidates: vec![path.clone()],
            resolved: Some(path),
            tier: Some(tier),
            reason,
            ..Self::blank(JsStatus::Resolved)
        }
    }
    fn ambiguous(mut candidates: Vec<String>, reason: &'static str, tier: &'static str) -> Self {
        candidates.sort();
        candidates.dedup();
        Self {
            candidates,
            reason: Some(reason),
            tier: Some(tier),
            ..Self::blank(JsStatus::Ambiguous)
        }
    }
    fn unresolved(reason: &'static str) -> Self {
        Self {
            reason: Some(reason),
            ..Self::blank(JsStatus::Unresolved)
        }
    }
    fn external(package_name: &str, reason: &'static str) -> Self {
        Self {
            reason: Some(reason),
            external_package: Some(package_name.to_owned()),
            ..Self::blank(JsStatus::External)
        }
    }

    /// The `providerResolutions` claim of the legacy module provider (`blueprint-modules`,
    /// `exact-first-v2`), for the evidence of an IMPORTS edge. `in_generation` is false when the
    /// resolved file is not among the scanned files, which the legacy provider reported as
    /// `resolved_target_not_in_generation`.
    pub fn evidence(&self, specifier: &str, in_generation: bool) -> serde_json::Value {
        let (status, reason) = match self.status {
            JsStatus::Resolved if in_generation => ("RESOLVED", self.reason),
            JsStatus::Resolved => ("UNRESOLVED", Some("resolved_target_not_in_generation")),
            JsStatus::Ambiguous => ("AMBIGUOUS", self.reason),
            JsStatus::External => ("EXTERNAL", self.reason),
            JsStatus::Unresolved => ("UNRESOLVED", self.reason),
        };
        let mut claim = serde_json::json!({
            "provider": "blueprint-modules",
            "version": "exact-first-v2",
            "language": "javascript",
            "specifier": specifier,
            "status": status,
            "reason": reason,
            "candidates": self.candidates,
            "resolutionTier": self.tier,
        });
        if let Some(object) = claim.as_object_mut() {
            if let Some(config_path) = &self.config_path {
                object.insert("configPath".into(), config_path.clone().into());
            }
            if let Some(workspace) = &self.workspace_package {
                object.insert("workspacePackage".into(), workspace.clone().into());
            }
            if let Some(package) = &self.external_package {
                object.insert(
                    "externalPackage".into(),
                    serde_json::json!({"packageName": package, "specifier": specifier}),
                );
            }
        }
        claim
    }
}

/// Port of `tryResolveFile`: exact path, one extension, then a directory's `index`; two files
/// at the same step are ambiguous.
fn rel_try_resolve<F: JsFs>(
    fs: &F,
    base_dir: &str,
    specifier: &str,
    extensions: &[&str],
) -> JsBareResolution {
    let candidate = rel_join(base_dir, specifier);
    if fs.is_file(&candidate) {
        return JsBareResolution::resolved(candidate, "exact", None);
    }
    let by_extension: Vec<String> = extensions
        .iter()
        .map(|ext| format!("{candidate}{ext}"))
        .filter(|path| fs.is_file(path))
        .collect();
    match by_extension.len() {
        0 => {}
        1 => {
            let only = by_extension.into_iter().next().unwrap_or_default();
            return JsBareResolution::resolved(only, "extension", None);
        }
        _ => return JsBareResolution::ambiguous(by_extension, "ambiguous_extension", "extension"),
    }
    if fs.is_dir(&candidate) {
        let index = if candidate.is_empty() {
            "index".to_owned()
        } else {
            format!("{candidate}/index")
        };
        let by_index: Vec<String> = extensions
            .iter()
            .map(|ext| format!("{index}{ext}"))
            .filter(|path| fs.is_file(path))
            .collect();
        match by_index.len() {
            0 => {}
            1 => {
                let only = by_index.into_iter().next().unwrap_or_default();
                return JsBareResolution::resolved(only, "index", None);
            }
            _ => return JsBareResolution::ambiguous(by_index, "ambiguous_index", "index"),
        }
    }
    JsBareResolution::unresolved("missing")
}

/// Port of `splitPackageSpecifier`: `@scope/name/sub` is package `@scope/name`, subpath `sub`.
fn split_package_specifier(specifier: &str) -> (String, String) {
    let parts: Vec<&str> = specifier.split('/').collect();
    let width = if specifier.starts_with('@') { 2 } else { 1 };
    let name = parts
        .iter()
        .take(width)
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    let subpath = parts
        .iter()
        .skip(width)
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    (name, subpath)
}

/// Port of `matchPattern`: the text the first `*` stands for, or `None` when it does not match.
fn match_pattern(pattern: &str, value: &str) -> Option<String> {
    let Some((prefix, rest)) = pattern.split_once('*') else {
        return (pattern == value).then(String::new);
    };
    let suffix = rest.split('*').next().unwrap_or("");
    if value.len() < prefix.len() + suffix.len()
        || !value.starts_with(prefix)
        || !value.ends_with(suffix)
    {
        return None;
    }
    Some(value[prefix.len()..value.len() - suffix.len()].to_owned())
}

/// Port of `selectConditionalTarget`: the first target whose condition is active (or `default`).
fn select_conditional_target(value: &Jv, conditions: &[&str], star: &str) -> Option<String> {
    match value {
        Jv::Str(target) if !target.is_empty() => Some(target.replace('*', star)),
        Jv::Arr(items) => items
            .iter()
            .find_map(|item| select_conditional_target(item, conditions, star)),
        Jv::Obj(entries) => entries
            .iter()
            .filter(|(condition, _)| {
                condition == "default" || conditions.contains(&condition.as_str())
            })
            .find_map(|(_, target)| select_conditional_target(target, conditions, star)),
        _ => None,
    }
}

/// The longest matching wildcard key's target (ties keep file order, as a stable sort does).
fn select_wildcard_target(
    entries: &[(String, Jv)],
    request: &str,
    conditions: &[&str],
) -> Option<String> {
    let mut matches: Vec<(&str, &Jv, String)> = entries
        .iter()
        .filter(|(key, _)| key.contains('*'))
        .filter_map(|(key, value)| {
            match_pattern(key, request).map(|star| (key.as_str(), value, star))
        })
        .collect();
    matches.sort_by_key(|entry| std::cmp::Reverse(entry.0.len()));
    let (_, value, star) = matches.first()?;
    select_conditional_target(value, conditions, star)
}

/// Port of `selectExportsTarget`.
fn select_exports_target(exports: &Jv, subpath: &str, conditions: &[&str]) -> Option<String> {
    let request = if subpath.is_empty() {
        ".".to_owned()
    } else {
        format!("./{subpath}")
    };
    match exports {
        Jv::Str(_) | Jv::Arr(_) => {
            if subpath.is_empty() {
                select_conditional_target(exports, conditions, "")
            } else {
                None
            }
        }
        Jv::Obj(entries) => {
            if !entries.iter().any(|(key, _)| key.starts_with('.')) {
                return if subpath.is_empty() {
                    select_conditional_target(exports, conditions, "")
                } else {
                    None
                };
            }
            if let Some(value) = exports.get(&request) {
                return select_conditional_target(value, conditions, "");
            }
            select_wildcard_target(entries, &request, conditions)
        }
        _ => None,
    }
}

/// Port of `selectImportsTarget`.
fn select_imports_target(imports: &Jv, specifier: &str, conditions: &[&str]) -> Option<String> {
    let Jv::Obj(entries) = imports else {
        return None;
    };
    if let Some(value) = imports.get(specifier) {
        return select_conditional_target(value, conditions, "");
    }
    select_wildcard_target(entries, specifier, conditions)
}

/// The reason a declared (`exports`/`imports`) target failed with; fixed strings keep
/// `JsResolution::reason` a `&'static str`.
fn declared_reason(base: &'static str, kind: &str) -> &'static str {
    match (base, kind) {
        ("package_exports", "ambiguous") => "package_exports_ambiguous",
        ("package_exports", "missing_target") => "package_exports_missing_target",
        ("package_exports", "invalid_target") => "package_exports_invalid_target",
        ("package_imports", "ambiguous") => "package_imports_ambiguous",
        ("package_imports", "missing_target") => "package_imports_missing_target",
        ("package_imports", "invalid_target") => "package_imports_invalid_target",
        _ => "package_declared_target_unresolved",
    }
}

/// `workspace_${reason}` of the legacy resolver, for the reasons a package directory yields.
fn workspace_reason(reason: Option<&'static str>) -> &'static str {
    match reason {
        Some("package_exports") => "workspace_package_exports",
        Some("package_subpath") => "workspace_package_subpath",
        _ => "workspace_package",
    }
}

/// Lines of a `pnpm-workspace.yaml` `packages:` list (new: the legacy resolver read only
/// `package.json` `workspaces`). Negated patterns (`!x`) are skipped.
fn pnpm_workspace_patterns(text: &str) -> Vec<String> {
    let mut in_packages = false;
    let mut patterns = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let indented = raw.starts_with(char::is_whitespace);
        let is_item = line.trim_start().starts_with('-');
        if !indented && !is_item {
            in_packages = line.trim() == "packages:";
            continue;
        }
        if !in_packages {
            continue;
        }
        let Some(item) = line.trim_start().strip_prefix('-') else {
            continue;
        };
        let item = item.trim().trim_matches(|c| c == '"' || c == '\'');
        if !item.is_empty() && !item.starts_with('!') {
            patterns.push(item.to_owned());
        }
    }
    patterns
}

/// The bare-specifier resolver over one repository view, with the parsed JSON configuration
/// and the workspace package table cached across specifiers.
struct JsProject<F: JsFs> {
    fs: F,
    json: RefCell<HashMap<String, Option<Rc<Jv>>>>,
    workspaces: OnceCell<Vec<(String, String)>>,
}

impl<F: JsFs> JsProject<F> {
    fn new(fs: F) -> Self {
        Self {
            fs,
            json: RefCell::new(HashMap::new()),
            workspaces: OnceCell::new(),
        }
    }

    fn read_json(&self, path: &str) -> Option<Rc<Jv>> {
        if let Some(hit) = self.json.borrow().get(path) {
            return hit.clone();
        }
        let parsed = self
            .fs
            .read(path)
            .and_then(|text| parse_json_like(&text))
            .map(Rc::new);
        self.json
            .borrow_mut()
            .insert(path.to_owned(), parsed.clone());
        parsed
    }

    /// Port of `findUp`: the nearest directory, from `start_dir` to the root, holding a file of
    /// one of those names.
    fn find_up(&self, start_dir: &str, names: &[&str]) -> Option<String> {
        let mut current = start_dir.to_owned();
        loop {
            for name in names {
                let candidate = if current.is_empty() {
                    (*name).to_owned()
                } else {
                    format!("{current}/{name}")
                };
                if self.fs.is_file(&candidate) {
                    return Some(candidate);
                }
            }
            if current.is_empty() {
                return None;
            }
            current = rel_dirname(&current).to_owned();
        }
    }

    /// Port of `resolveDeclaredTarget`: an `exports`/`imports` target must start with `./`.
    fn resolve_declared_target(
        &self,
        package_dir: &str,
        target: &str,
        extensions: &[&str],
        reason: &'static str,
    ) -> JsBareResolution {
        if !target.starts_with("./") {
            return JsBareResolution::unresolved(declared_reason(reason, "invalid_target"));
        }
        let mut result = rel_try_resolve(&self.fs, package_dir, target, extensions);
        match result.status {
            JsStatus::Resolved => {
                result.reason = Some(reason);
                result.tier = Some(reason);
                result
            }
            JsStatus::Ambiguous => {
                result.reason = Some(declared_reason(reason, "ambiguous"));
                result.tier = Some(reason);
                result
            }
            _ => JsBareResolution::unresolved(declared_reason(reason, "missing_target")),
        }
    }

    /// Port of `resolvePackageDirectory`: `exports` when declared, else a subpath file, else
    /// `module`, `main` or `index.js`.
    fn resolve_package_directory(
        &self,
        package_dir: &str,
        subpath: &str,
        extensions: &[&str],
        conditions: &[&str],
    ) -> JsBareResolution {
        let manifest_path = rel_join(package_dir, "package.json");
        let manifest = if self.fs.is_file(&manifest_path) {
            self.read_json(&manifest_path)
        } else {
            None
        };
        if let Some(exports) = manifest.as_deref().and_then(|pkg| pkg.get("exports")) {
            let Some(target) = select_exports_target(exports, subpath, conditions) else {
                return JsBareResolution::unresolved("package_exports_unresolved");
            };
            return self.resolve_declared_target(
                package_dir,
                &target,
                extensions,
                "package_exports",
            );
        }
        if !subpath.is_empty() {
            let mut direct =
                rel_try_resolve(&self.fs, package_dir, &format!("./{subpath}"), extensions);
            if direct.status == JsStatus::Resolved {
                direct.reason = Some("package_subpath");
            }
            return direct;
        }
        let entry = manifest
            .as_deref()
            .and_then(|pkg| {
                [pkg.get("module"), pkg.get("main")]
                    .into_iter()
                    .flatten()
                    .find(|value| !matches!(value, Jv::Null))
            })
            .and_then(Jv::as_str)
            .unwrap_or("index.js");
        let mut result = rel_try_resolve(&self.fs, package_dir, entry, extensions);
        if result.status == JsStatus::Resolved {
            result.reason = Some("package");
        }
        result
    }

    /// Port of `pathAliasCandidates`: the files the best-matching `paths` patterns point at.
    fn path_alias_candidates(
        &self,
        specifier: &str,
        config_path: &str,
        options: &Jv,
        extensions: &[&str],
    ) -> Vec<String> {
        let Some(Jv::Obj(paths)) = options.get("paths") else {
            return Vec::new();
        };
        let base_url = options.get("baseUrl").and_then(Jv::as_str).unwrap_or(".");
        let base_dir = rel_join(rel_dirname(config_path), base_url);
        let mut matches: Vec<(usize, &Jv, String)> = paths
            .iter()
            .filter_map(|(pattern, targets)| {
                match_pattern(pattern, specifier)
                    .map(|star| (pattern.replace('*', "").len(), targets, star))
            })
            .collect();
        matches.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let Some(best) = matches.first().map(|found| found.0) else {
            return Vec::new();
        };
        let mut resolved: Vec<String> = Vec::new();
        for (specificity, targets, star) in &matches {
            if *specificity != best {
                continue;
            }
            let Jv::Arr(list) = targets else {
                continue;
            };
            for target in list {
                let Jv::Str(target) = target else {
                    continue;
                };
                let result =
                    rel_try_resolve(&self.fs, &base_dir, &target.replace('*', star), extensions);
                match result.status {
                    JsStatus::Resolved => resolved.extend(result.resolved),
                    JsStatus::Ambiguous => resolved.extend(result.candidates),
                    _ => {}
                }
            }
        }
        let mut seen = HashSet::new();
        resolved.retain(|path| seen.insert(path.clone()));
        resolved
    }

    /// Port of `resolveTypeScriptConfig`: `paths`, then `baseUrl`, of the nearest
    /// `tsconfig.json` or `jsconfig.json`.
    fn resolve_config(
        &self,
        specifier: &str,
        from_file: &str,
        extensions: &[&str],
    ) -> Option<JsBareResolution> {
        let names = ["tsconfig.json", "jsconfig.json"];
        let config_path = self.find_up(rel_dirname(from_file), &names)?;
        let config = self.read_json(&config_path)?;
        let options = config.get("compilerOptions").unwrap_or(&NULL_JV);
        let aliased = self.path_alias_candidates(specifier, &config_path, options, extensions);
        let with_config = |mut result: JsBareResolution| {
            result.config_path = Some(config_path.clone());
            result
        };
        match aliased.len() {
            0 => {}
            1 => {
                let only = aliased.into_iter().next().unwrap_or_default();
                return Some(with_config(JsBareResolution::resolved(
                    only,
                    "tsconfig_paths",
                    Some("tsconfig_paths"),
                )));
            }
            _ => {
                return Some(with_config(JsBareResolution::ambiguous(
                    aliased,
                    "ambiguous_tsconfig_paths",
                    "tsconfig_paths",
                )))
            }
        }
        let base_url = options.get("baseUrl").and_then(Jv::as_str)?;
        if base_url.is_empty() {
            return None;
        }
        let base_dir = rel_join(rel_dirname(&config_path), base_url);
        let mut result = rel_try_resolve(&self.fs, &base_dir, specifier, extensions);
        match result.status {
            JsStatus::Resolved => {
                result.reason = Some("tsconfig_base_url");
                result.tier = Some("tsconfig_base_url");
                Some(with_config(result))
            }
            JsStatus::Ambiguous => {
                result.reason = Some("ambiguous_tsconfig_base_url");
                result.tier = Some("tsconfig_base_url");
                Some(with_config(result))
            }
            _ => None,
        }
    }

    /// Port of `expandWorkspacePattern`: `packages/*` lists the directories under `packages`.
    fn expand_workspace_pattern(&self, pattern: &str) -> Vec<String> {
        let normalized = pattern.replace('\\', "/");
        let normalized = normalized.trim_end_matches('/');
        let Some((prefix, rest)) = normalized.split_once('*') else {
            let dir = rel_join("", normalized);
            return if self.fs.is_dir(&dir) {
                vec![dir]
            } else {
                Vec::new()
            };
        };
        let suffix = rest.split('*').next().unwrap_or("");
        let parent = rel_join("", prefix);
        if !self.fs.is_dir(&parent) {
            return Vec::new();
        }
        self.fs
            .child_dirs(&parent)
            .into_iter()
            .map(|name| rel_join(&parent, &format!("{name}{suffix}")))
            .filter(|candidate| self.fs.is_dir(candidate))
            .collect()
    }

    /// Port of `findWorkspacePackage`: the directory of the workspace package of that name.
    fn workspace_dir(&self, package_name: &str) -> Option<String> {
        let table = self.workspaces.get_or_init(|| {
            let mut patterns: Vec<String> = Vec::new();
            if let Some(root) = self.read_json("package.json") {
                let listed = match root.get("workspaces") {
                    Some(Jv::Arr(items)) => Some(items),
                    Some(other) => match other.get("packages") {
                        Some(Jv::Arr(items)) => Some(items),
                        _ => None,
                    },
                    None => None,
                };
                for item in listed.into_iter().flatten() {
                    if let Jv::Str(pattern) = item {
                        patterns.push(pattern.clone());
                    }
                }
            }
            if let Some(text) = self.fs.read("pnpm-workspace.yaml") {
                patterns.extend(pnpm_workspace_patterns(&text));
            }
            let mut found: Vec<(String, String)> = Vec::new();
            for pattern in patterns {
                for dir in self.expand_workspace_pattern(&pattern) {
                    let manifest = rel_join(&dir, "package.json");
                    let Some(pkg) = self.read_json(&manifest) else {
                        continue;
                    };
                    if let Some(Jv::Str(name)) = pkg.get("name") {
                        found.push((name.clone(), dir));
                    }
                }
            }
            found
        });
        table
            .iter()
            .find(|(name, _)| name == package_name)
            .map(|(_, dir)| dir.clone())
    }

    /// Port of `resolvePackageImport`: a `#` specifier through the nearest `package.json`
    /// `imports`; a target that is itself a bare specifier is resolved again (bounded).
    fn resolve_package_import(
        &self,
        specifier: &str,
        from_file: &str,
        extensions: &[&str],
        conditions: &[&str],
        depth: u8,
    ) -> JsBareResolution {
        let Some(manifest_path) = self.find_up(rel_dirname(from_file), &["package.json"]) else {
            return JsBareResolution::unresolved("package_imports_no_package");
        };
        let manifest = self.read_json(&manifest_path);
        let target = manifest
            .as_deref()
            .and_then(|pkg| pkg.get("imports"))
            .and_then(|imports| select_imports_target(imports, specifier, conditions));
        let Some(target) = target else {
            return JsBareResolution::unresolved("package_imports_unresolved");
        };
        if target.starts_with("./") {
            return self.resolve_declared_target(
                rel_dirname(&manifest_path),
                &target,
                extensions,
                "package_imports",
            );
        }
        if depth >= 4 {
            return JsBareResolution::unresolved("package_imports_unresolved");
        }
        self.resolve(&target, from_file, true, conditions, depth + 1)
    }

    /// Port of `resolveModuleSpecifier` for a specifier that is not relative or absolute.
    fn resolve(
        &self,
        specifier: &str,
        from_file: &str,
        is_typescript: bool,
        conditions: &[&str],
        depth: u8,
    ) -> JsBareResolution {
        if specifier.is_empty() || from_file.is_empty() {
            return JsBareResolution::unresolved("missing_input");
        }
        let extensions = if is_typescript {
            TS_EXTENSIONS
        } else {
            JS_EXTENSIONS
        };
        if specifier.starts_with('#') {
            return self
                .resolve_package_import(specifier, from_file, extensions, conditions, depth);
        }
        if is_typescript {
            if let Some(found) = self.resolve_config(specifier, from_file, extensions) {
                let outside = found
                    .resolved
                    .iter()
                    .chain(found.candidates.iter())
                    .any(|path| !rel_inside(path));
                if outside {
                    return JsBareResolution::unresolved("outside_repo");
                }
                return found;
            }
        }
        let (package_name, subpath) = split_package_specifier(specifier);
        if let Some(dir) = self.workspace_dir(&package_name) {
            let mut result = self.resolve_package_directory(&dir, &subpath, extensions, conditions);
            if result.status == JsStatus::Resolved {
                result.reason = Some(workspace_reason(result.reason));
            }
            result.workspace_package = Some(package_name);
            return result;
        }
        // node_modules is outside the scanned source universe: a package found there is an
        // external package, not a repository file.
        let mut current = rel_dirname(from_file).to_owned();
        let node_modules = loop {
            let candidate = rel_join(&current, "node_modules");
            if self.fs.is_dir(&candidate) {
                break Some(candidate);
            }
            if current.is_empty() {
                break None;
            }
            current = rel_dirname(&current).to_owned();
        };
        let installed =
            node_modules.is_some_and(|dir| self.fs.is_dir(&rel_join(&dir, &package_name)));
        JsBareResolution::external(
            &package_name,
            if installed {
                "external_package"
            } else {
                "external_package_unavailable"
            },
        )
    }
}

/// Bare-specifier resolution over the files of one build, with the parsed `tsconfig.json`,
/// `package.json` and workspace tables cached for the build. `graph.rs` creates one per build and
/// asks it for every JS/TS import its relative resolution left unresolved.
pub struct JsModuleIndex<'m, 'f> {
    project: JsProject<MemFs<'m, 'f>>,
}

impl<'m, 'f> JsModuleIndex<'m, 'f> {
    pub fn for_files(files: &'m BTreeMap<String, &'f FileRecord>) -> Self {
        Self {
            project: JsProject::new(MemFs { files }),
        }
    }

    /// Resolves `specifier` as imported by the repository-relative `from_path`.
    pub fn resolve_bare(&self, from_path: &str, specifier: &str) -> JsBareResolution {
        let is_typescript = is_typescript_path(from_path);
        self.project.resolve(
            specifier,
            from_path,
            is_typescript,
            js_conditions(is_typescript),
            0,
        )
    }
}

/// The incremental refresh's view: the repository's path set after the change, with
/// `tsconfig.json`, `package.json` and workspace manifests read from the checkout.
struct PathFs<'p> {
    root: PathBuf,
    paths: &'p HashSet<String>,
}

impl JsFs for PathFs<'_> {
    fn is_file(&self, path: &str) -> bool {
        self.paths.contains(path)
    }
    fn is_dir(&self, path: &str) -> bool {
        if path.is_empty() {
            return true;
        }
        let prefix = format!("{path}/");
        self.paths.iter().any(|known| known.starts_with(&prefix))
    }
    fn read(&self, path: &str) -> Option<String> {
        if !self.paths.contains(path) {
            return None;
        }
        std::fs::read_to_string(self.root.join(path)).ok()
    }
    fn child_dirs(&self, path: &str) -> Vec<String> {
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        let mut names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for known in self.paths.iter() {
            let Some(rest) = known.strip_prefix(prefix.as_str()) else {
                continue;
            };
            if let Some((dir, _)) = rest.split_once('/') {
                names.insert(dir.to_owned());
            }
        }
        names.into_iter().collect()
    }
}

/// Bare-specifier resolution for the incremental refresh, which holds no scanned file bytes: the
/// same resolver as [`JsModuleIndex`] over the post-change path set, reading configuration files
/// from the checkout. A stored unresolved import is re-resolved with it when the file it names
/// appears later.
pub struct JsPathIndex<'p> {
    project: JsProject<PathFs<'p>>,
}

impl<'p> JsPathIndex<'p> {
    pub fn new(root: &Path, paths: &'p HashSet<String>) -> Self {
        Self {
            project: JsProject::new(PathFs {
                root: root.to_path_buf(),
                paths,
            }),
        }
    }

    /// Resolves `specifier` as imported by the repository-relative `from_path`.
    pub fn resolve_bare(&self, from_path: &str, specifier: &str) -> JsBareResolution {
        let is_typescript = is_typescript_path(from_path);
        self.project.resolve(
            specifier,
            from_path,
            is_typescript,
            js_conditions(is_typescript),
            0,
        )
    }
}

/// Whether a repository-relative path is a JavaScript or TypeScript source file.
pub fn is_js_family_path(path: &str) -> bool {
    matches!(
        path.rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .as_deref(),
        Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts")
    )
}
