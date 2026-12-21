use super::build_record::{BuildPlan, BuildRecord};
use super::manifest::Journey;
use super::receipt::{self, Verdict};
use super::run::{scenario_files_for, RECEIPT_FILE};
use super::JourneyStatus;
use crate::util::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const REUSE_SCHEMA: &str = "rightkit.journeys.reuse/1";
pub const REUSE_FILE: &str = "reuse.json";
pub const SMOKE_JOURNEY: &str = "smoke.launch";
const SKIPPED_DIRS: [&str; 3] = [".git", "node_modules", "target"];
const FRONTEND_DIST: &str = "dist";
const WEBVIEW2_CLIENT: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
const MAX_RECEIPT_BYTES: u64 = 16 * 1024 * 1024;
const DIFF_KEYS_SHOWN: usize = 5;

type Traced<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputEntry {
    pub key: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl InputEntry {
    fn new(key: impl Into<String>, sha256: impl Into<String>) -> InputEntry {
        InputEntry {
            key: key.into(),
            sha256: sha256.into(),
            note: None,
        }
    }

    fn valued(key: impl Into<String>, value: &str) -> InputEntry {
        InputEntry {
            key: key.into(),
            sha256: sha256_hex(value.as_bytes()),
            note: Some(value.to_string()),
        }
    }
}

pub fn fingerprint_of(entries: &[InputEntry]) -> String {
    let mut sorted: Vec<&InputEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.key.cmp(&b.key).then_with(|| a.sha256.cmp(&b.sha256)));
    let mut text = String::new();
    for e in sorted {
        text.push_str(&e.key);
        text.push('\0');
        text.push_str(&e.sha256);
        text.push('\n');
    }
    sha256_hex(text.as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JourneyInputs {
    pub journey: String,
    pub entries: Vec<InputEntry>,
}

impl JourneyInputs {
    pub fn fingerprint(&self) -> String {
        fingerprint_of(&self.entries)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JourneyReuse {
    pub fingerprint: String,
    pub inputs: Vec<InputEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptReuse {
    pub artifact_sha256: String,
    pub env_fingerprint: String,
    pub env: Vec<InputEntry>,
    pub journeys: BTreeMap<String, JourneyReuse>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reused {
    pub journey: String,
    pub receipt_id: String,
    pub receipt_artifact_sha256: String,
    pub released_artifact_sha256: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MustRun {
    pub journey: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub schema: String,
    pub run_id: String,
    pub artifact_sha256: Option<String>,
    pub env_fingerprint: Option<String>,
    pub reused: Vec<Reused>,
    pub must_run: Vec<MustRun>,
}

#[derive(Debug, Clone, Default)]
pub struct Decision {
    pub reused: Vec<Reused>,
    pub must_run: Vec<MustRun>,
    pub artifact_sha256: Option<String>,
    pub env_fingerprint: Option<String>,
    env: Vec<InputEntry>,
    inputs: BTreeMap<String, JourneyInputs>,
}

impl Decision {
    pub fn reused_ids(&self) -> BTreeSet<String> {
        self.reused.iter().map(|r| r.journey.clone()).collect()
    }

    pub fn all_reused(&self) -> bool {
        self.must_run.is_empty() && !self.reused.is_empty()
    }

    pub fn record(&self, run_id: &str) -> DecisionRecord {
        DecisionRecord {
            schema: REUSE_SCHEMA.to_string(),
            run_id: run_id.to_string(),
            artifact_sha256: self.artifact_sha256.clone(),
            env_fingerprint: self.env_fingerprint.clone(),
            reused: self.reused.clone(),
            must_run: self.must_run.clone(),
        }
    }

    pub fn write(&self, run_dir: &Path, run_id: &str) -> crate::util::Result<PathBuf> {
        let path = run_dir.join(REUSE_FILE);
        let bytes = serde_json::to_vec_pretty(&self.record(run_id))?;
        std::fs::write(&path, bytes)
            .map_err(|e| crate::util::Error(format!("cannot write {}: {e}", path.display())))?;
        Ok(path)
    }

    pub fn receipt_section(&self, ran: &[String]) -> Option<ReceiptReuse> {
        let artifact = self.artifact_sha256.clone()?;
        let env_fingerprint = self.env_fingerprint.clone()?;
        let journeys: BTreeMap<String, JourneyReuse> = ran
            .iter()
            .filter_map(|id| self.inputs.get(id))
            .map(|i| {
                (
                    i.journey.clone(),
                    JourneyReuse {
                        fingerprint: i.fingerprint(),
                        inputs: i.entries.clone(),
                    },
                )
            })
            .collect();
        Some(ReceiptReuse {
            artifact_sha256: artifact,
            env_fingerprint,
            env: self.env.clone(),
            journeys,
        })
    }

    pub fn describe(&self) -> String {
        let mut out = String::new();
        for r in &self.reused {
            out.push_str(&format!(
                "reused {} from receipt {} (ran on artifact {}, releasing {})\n",
                r.journey, r.receipt_id, r.receipt_artifact_sha256, r.released_artifact_sha256
            ));
        }
        for m in &self.must_run {
            out.push_str(&format!("runs {}: {}\n", m.journey, m.reason));
        }
        out
    }
}

pub struct DecideRequest<'a> {
    pub app_root: &'a Path,
    pub managed_root: &'a Path,
    pub run_id: &'a str,
    pub record: &'a BuildRecord,
    pub plan: &'a BuildPlan,
    pub journeys: &'a [Journey],
    pub no_reuse: bool,
}

struct LockPackage {
    name: String,
    version: String,
    source: String,
    checksum: String,
}

impl LockPackage {
    fn key(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    fn digest(&self) -> String {
        sha256_hex(
            format!(
                "{}\0{}\0{}\0{}",
                self.name, self.version, self.source, self.checksum
            )
            .as_bytes(),
        )
    }
}

struct CargoInputs {
    closure: Vec<InputEntry>,
    lock: Vec<LockPackage>,
}

fn glob_match(p: &[u8], t: &[u8]) -> bool {
    match p {
        [] => t.is_empty(),
        [b'*', b'*', rest @ ..] => {
            let rest = rest.strip_prefix(b"/").unwrap_or(rest);
            (0..=t.len()).any(|i| glob_match(rest, &t[i..]))
        }
        [b'*', rest @ ..] => {
            for i in 0..=t.len() {
                if glob_match(rest, &t[i..]) {
                    return true;
                }
                if i < t.len() && t[i] == b'/' {
                    break;
                }
            }
            false
        }
        [b'?', rest @ ..] => !t.is_empty() && t[0] != b'/' && glob_match(rest, &t[1..]),
        [c, rest @ ..] => t.first() == Some(c) && glob_match(rest, &t[1..]),
    }
}

fn has_wild(s: &str) -> bool {
    s.contains(['*', '?'])
}

fn name_matches(pattern: &str, key: &str) -> bool {
    if has_wild(pattern) {
        glob_match(pattern.as_bytes(), key.as_bytes())
    } else {
        key == pattern || key.starts_with(&format!("{pattern}@"))
    }
}

fn file_digest(path: &Path) -> Traced<String> {
    rightkit_fs::digest::sha256_file(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) -> Traced<()> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let ty = entry
            .file_type()
            .map_err(|e| format!("cannot stat {}: {e}", entry.path().display()))?;
        if ty.is_symlink() {
            return Err(format!(
                "{} is a symlink and cannot be traced",
                entry.path().display()
            ));
        }
        if ty.is_dir() {
            if SKIPPED_DIRS.contains(&entry.file_name().to_string_lossy().as_ref()) {
                continue;
            }
            walk_files(&entry.path(), out)?;
        } else {
            out.push(entry.path());
        }
    }
    out.sort();
    Ok(())
}

fn rel_text(base: &Path, p: &Path) -> String {
    p.strip_prefix(base)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

fn tree_digest(dir: &Path) -> Traced<String> {
    let mut files = vec![];
    walk_files(dir, &mut files)?;
    let mut text = String::new();
    for f in &files {
        text.push_str(&rel_text(dir, f));
        text.push('\0');
        text.push_str(&file_digest(f)?);
        text.push('\n');
    }
    Ok(sha256_hex(text.as_bytes()))
}

fn expand_glob(app_root: &Path, pattern: &str) -> Traced<Vec<InputEntry>> {
    let norm = pattern.replace('\\', "/");
    let segs: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return Err("an empty input pattern".to_string());
    }
    let literal = segs.iter().take_while(|s| !has_wild(s)).count();
    let prefix = if norm.starts_with('/') {
        format!("/{}", segs[..literal].join("/"))
    } else {
        segs[..literal].join("/")
    };
    let mut found = vec![];
    if literal == segs.len() {
        let p = app_root.join(&prefix);
        if p.is_file() {
            found.push(InputEntry::new(format!("input:{prefix}"), file_digest(&p)?));
        } else if p.is_dir() {
            found.push(InputEntry::new(
                format!("input:{prefix}/"),
                tree_digest(&p)?,
            ));
        }
    } else {
        let base = app_root.join(&prefix);
        if base.is_dir() {
            let rest = segs[literal..].join("/");
            let mut files = vec![];
            walk_files(&base, &mut files)?;
            for f in files {
                let rel = rel_text(&base, &f);
                if glob_match(rest.as_bytes(), rel.as_bytes()) {
                    let key = if prefix.is_empty() {
                        rel
                    } else {
                        format!("{prefix}/{rel}")
                    };
                    found.push(InputEntry::new(format!("input:{key}"), file_digest(&f)?));
                }
            }
        }
    }
    if found.is_empty() {
        return Err(format!("declared input {pattern:?} matches no file"));
    }
    Ok(found)
}

fn parse_cargo_lock(path: &Path) -> Traced<Vec<LockPackage>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let doc: toml::Value =
        toml::from_str(&text).map_err(|e| format!("{} is not valid TOML: {e}", path.display()))?;
    let Some(packages) = doc.get("package").and_then(|p| p.as_array()) else {
        return Err(format!("{} lists no package", path.display()));
    };
    let field = |p: &toml::Value, k: &str| {
        p.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let mut out = vec![];
    for p in packages {
        let name = field(p, "name");
        let version = field(p, "version");
        if name.is_empty() || version.is_empty() {
            return Err(format!(
                "{} has a package with no name or version",
                path.display()
            ));
        }
        out.push(LockPackage {
            name,
            version,
            source: field(p, "source"),
            checksum: field(p, "checksum"),
        });
    }
    Ok(out)
}

// A verified Gate listing already identifies the built adapter. Bind the whole
// source tree and every recorded lock instead of starting Cargo during QA.
fn carried_inputs(req: &DecideRequest<'_>, request: &str) -> Traced<CargoInputs> {
    let record = req.record;
    if !record.broker.attested
        || record.source != record.source_after
        || request.len() != 64
        || !request.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("unverified Gate journey inputs".into());
    }
    let root = super::build_record::git_top(req.app_root).map_err(|e| e.0)?;
    let mut closure = vec![
        InputEntry::valued("gate:source-tree", &record.source.tree),
        InputEntry::valued("gate:source-head", &record.source.head),
        InputEntry::valued("gate:request", request),
        InputEntry::new("gate:manifest".to_string(), record.manifest.sha256.clone()),
    ];
    if let Some(diff) = &record.source.diff_sha256 {
        closure.push(InputEntry::valued("gate:diff", diff));
    } else if record.source.dirty {
        return Err("dirty Gate source has no diff digest".into());
    }
    let mut lock = vec![];
    for file in &record.lockfiles {
        let path = root.join(&file.path);
        if file_digest(&path)? != file.sha256 {
            return Err(format!("recorded lockfile changed: {}", file.path));
        }
        closure.push(InputEntry::new(
            format!("gate:lock:{}", file.path),
            file.sha256.clone(),
        ));
        if path.file_name().is_some_and(|name| name == "Cargo.lock") {
            lock.extend(parse_cargo_lock(&path)?);
        }
    }
    if lock.is_empty() {
        return Err("Gate journey has no Cargo lock entries".into());
    }
    Ok(CargoInputs { closure, lock })
}

fn cargo_inputs(req: &DecideRequest<'_>) -> Traced<CargoInputs> {
    if let Some(request) = req
        .record
        .broker_path
        .as_deref()
        .and_then(|s| s.strip_prefix("carried:"))
    {
        return carried_inputs(req, request);
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let broker = super::build_record::resolve_broker(
        super::build_record::BROKER_PROGRAM,
        &path_var,
        cfg!(windows),
    )
    .map_err(|e| format!("cannot run rustright cargo metadata: {}", e.0))?;
    let mut broker_cmd = Command::new(broker);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        broker_cmd.creation_flags(0x0800_0000);
    }
    let out = broker_cmd
        .args([
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--offline",
        ])
        .current_dir(&req.plan.cwd)
        .output()
        .map_err(|e| format!("cannot run rustright cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "rustright cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("cargo metadata output is not JSON: {e}"))?;
    let workspace_root = meta
        .get("workspace_root")
        .and_then(|v| v.as_str())
        .ok_or("cargo metadata names no workspace_root")?;
    let lock = parse_cargo_lock(&Path::new(workspace_root).join("Cargo.lock"))?;
    let packages = meta
        .get("packages")
        .and_then(|v| v.as_array())
        .ok_or("cargo metadata lists no packages")?;
    let mut by_id: BTreeMap<&str, &serde_json::Value> = BTreeMap::new();
    for p in packages {
        if let Some(id) = p.get("id").and_then(|v| v.as_str()) {
            by_id.insert(id, p);
        }
    }
    let nodes = meta
        .get("resolve")
        .and_then(|r| r.get("nodes"))
        .and_then(|v| v.as_array())
        .ok_or("cargo metadata has no resolved dependency graph")?;
    let mut deps_of: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for n in nodes {
        let Some(id) = n.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let mut deps = vec![];
        for d in n
            .get("deps")
            .and_then(|v| v.as_array())
            .map(|v| v.as_slice())
            .unwrap_or_default()
        {
            let Some(pkg) = d.get("pkg").and_then(|v| v.as_str()) else {
                continue;
            };
            let kinds = d.get("dep_kinds").and_then(|v| v.as_array());
            let used = kinds.is_none_or(|k| {
                k.is_empty()
                    || k.iter()
                        .any(|e| e.get("kind").is_none_or(|x| x.is_null() || x == "build"))
            });
            if used {
                deps.push(pkg);
            }
        }
        deps_of.insert(id, deps);
    }
    let wanted: BTreeSet<&str> = req
        .record
        .artifacts
        .iter()
        .map(|a| a.package.as_str())
        .collect();
    let mut queue: VecDeque<&str> = by_id
        .iter()
        .filter(|(_, p)| {
            p.get("source").is_none_or(|s| s.is_null())
                && p.get("name")
                    .and_then(|n| n.as_str())
                    .is_some_and(|n| wanted.contains(n))
        })
        .map(|(id, _)| *id)
        .collect();
    if queue.is_empty() {
        return Err(format!(
            "no workspace package named {} in cargo metadata",
            wanted.iter().copied().collect::<Vec<_>>().join(", ")
        ));
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id) {
            continue;
        }
        for d in deps_of.get(id).into_iter().flatten() {
            queue.push_back(d);
        }
    }
    let mut closure = vec![];
    for id in seen {
        let p = by_id
            .get(id)
            .ok_or_else(|| format!("cargo metadata has no package {id}"))?;
        let name = p.get("name").and_then(|v| v.as_str()).unwrap_or_default();
        let version = p
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if p.get("source").is_none_or(|s| s.is_null()) {
            let manifest = p
                .get("manifest_path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| format!("{name} has no manifest_path"))?;
            let dir = Path::new(manifest)
                .parent()
                .ok_or_else(|| format!("{name} manifest has no folder"))?;
            closure.push(InputEntry::new(
                format!("crate:{name}@{version}"),
                tree_digest(dir)?,
            ));
        } else {
            let Some(l) = lock.iter().find(|l| l.name == name && l.version == version) else {
                return Err(format!("Cargo.lock has no entry for {name}@{version}"));
            };
            closure.push(InputEntry::new(format!("cargo:{}", l.key()), l.digest()));
        }
    }
    Ok(CargoInputs { closure, lock })
}

fn command_text(program: &str, args: &[&str]) -> Traced<String> {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{program} {} failed", args.join(" ")));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Err(format!("{program} {} printed nothing", args.join(" ")));
    }
    Ok(text)
}

fn os_build_and_webview() -> Traced<(String, String)> {
    match std::env::consts::OS {
        "windows" => {
            let build = command_text("cmd", &["/C", "ver"])?;
            let machine = format!(
                r"HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}"
            );
            let user = format!(r"HKCU\Software\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}");
            let reg = command_text("reg", &["query", &machine, "/v", "pv"])
                .or_else(|_| command_text("reg", &["query", &user, "/v", "pv"]))
                .map_err(|e| format!("WebView2 runtime version unreadable: {e}"))?;
            let version = reg
                .lines()
                .find(|l| l.trim_start().starts_with("pv"))
                .and_then(|l| l.split_whitespace().last())
                .ok_or("WebView2 runtime version not in the registry output")?
                .to_string();
            Ok((build, version))
        }
        "macos" => {
            let build = command_text("sw_vers", &["-buildVersion"])?;
            let webkit = command_text(
                "defaults",
                &[
                    "read",
                    "/System/Library/Frameworks/WebKit.framework/Resources/Info",
                    "CFBundleVersion",
                ],
            )
            .map_err(|e| format!("WebKit version unreadable: {e}"))?;
            Ok((build, webkit))
        }
        _ => {
            let build = command_text("uname", &["-r"])?;
            let webkit = command_text("pkg-config", &["--modversion", "webkit2gtk-4.1"])
                .map_err(|e| format!("WebKit version unreadable: {e}"))?;
            Ok((build, webkit))
        }
    }
}

fn env_inputs(cargo: &Traced<CargoInputs>) -> Traced<Vec<InputEntry>> {
    let (build, webview) = os_build_and_webview()?;
    let cargo = cargo
        .as_ref()
        .map_err(|e| format!("rightkit-control version unreadable: {e}"))?;
    let control = cargo
        .lock
        .iter()
        .find(|l| l.name == "rightkit-control")
        .map(|l| l.version.clone())
        .unwrap_or_else(|| "none".to_string());
    Ok(vec![
        InputEntry::valued("env:platform", std::env::consts::OS),
        InputEntry::valued("env:arch", std::env::consts::ARCH),
        InputEntry::valued("env:os-build", &build),
        InputEntry::valued("env:webview", &webview),
        InputEntry::valued("env:rightkit-control", &control),
        InputEntry::valued("env:rightkit-qa", env!("CARGO_PKG_VERSION")),
    ])
}

fn artifact_entries(req: &DecideRequest<'_>) -> Traced<Vec<InputEntry>> {
    let mut out: Vec<InputEntry> = req
        .record
        .artifacts
        .iter()
        .filter(|a| !a.test_profile)
        .map(|a| InputEntry::new(format!("artifact:{}", a.role), a.sha256.clone()))
        .collect();
    if let Some(app) = crate::signing::app_binary() {
        if !app.is_absolute() || !app.is_file() {
            return Err("installed executable is unavailable".into());
        }
        out.push(InputEntry::new(
            "installed:executable".to_string(),
            file_digest(&app)?,
        ));
    }
    if out.is_empty() {
        return Err("the build record has no installed artifact".to_string());
    }
    let dist = req.app_root.join(FRONTEND_DIST);
    if dist.is_dir() {
        out.push(InputEntry::new(
            "artifact:frontend-dist",
            tree_digest(&dist)?,
        ));
    }
    Ok(out)
}

fn pnpm_entries(app_root: &Path, pattern: &str) -> Traced<Vec<InputEntry>> {
    let mut dir = Some(app_root);
    let mut file = None;
    for _ in 0..5 {
        let Some(d) = dir else { break };
        let p = d.join("pnpm-lock.yaml");
        if p.is_file() {
            file = Some(p);
            break;
        }
        dir = d.parent();
    }
    let file = file.ok_or("pnpm-lock.yaml not found at or above the app root")?;
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let mut blocks: Vec<(String, String)> = vec![];
    let mut in_section = false;
    for line in text.lines() {
        if !line.starts_with(' ') && !line.is_empty() {
            in_section = line == "packages:" || line == "snapshots:";
            continue;
        }
        if !in_section {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 2 && line.trim_end().ends_with(':') {
            let key = line
                .trim()
                .trim_end_matches(':')
                .trim_matches(['\'', '"'])
                .trim_start_matches('/')
                .to_string();
            blocks.push((key, String::new()));
        }
        if let Some(last) = blocks.last_mut() {
            last.1.push_str(line);
            last.1.push('\n');
        }
    }
    let found: Vec<InputEntry> = blocks
        .iter()
        .filter(|(k, _)| name_matches(pattern, k))
        .map(|(k, b)| InputEntry::new(format!("pnpm:{k}"), sha256_hex(b.as_bytes())))
        .collect();
    if found.is_empty() {
        return Err(format!(
            "declared input pnpm:{pattern} matches no lock entry"
        ));
    }
    Ok(found)
}

fn cargo_lock_entries(cargo: &CargoInputs, pattern: &str) -> Traced<Vec<InputEntry>> {
    let found: Vec<InputEntry> = cargo
        .lock
        .iter()
        .filter(|l| name_matches(pattern, &l.key()))
        .map(|l| InputEntry::new(format!("cargo-lock:{}", l.key()), l.digest()))
        .collect();
    if found.is_empty() {
        return Err(format!(
            "declared input cargo:{pattern} matches no lock entry"
        ));
    }
    Ok(found)
}

fn declared_entries(
    req: &DecideRequest<'_>,
    j: &Journey,
    cargo: &CargoInputs,
) -> Traced<Vec<InputEntry>> {
    let mut out = vec![];
    for pattern in &j.inputs {
        let mut got = if let Some(name) = pattern.strip_prefix("cargo:") {
            cargo_lock_entries(cargo, name)?
        } else if let Some(name) = pattern.strip_prefix("pnpm:") {
            pnpm_entries(req.app_root, name)?
        } else {
            expand_glob(req.app_root, pattern)?
        };
        out.append(&mut got);
    }
    Ok(out)
}

fn journey_own_entries(req: &DecideRequest<'_>, j: &Journey) -> Traced<Vec<InputEntry>> {
    let mut out = vec![];
    if j.runner == "adapter" {
        for a in req.record.artifacts.iter().filter(|a| a.test_profile) {
            out.push(InputEntry::new(
                format!("test:{}", a.role),
                a.sha256.clone(),
            ));
        }
        if out.is_empty() {
            return Err("the build record has no test binary for this adapter journey".to_string());
        }
    } else {
        let files = scenario_files_for(req.app_root, &j.entry);
        if files.is_empty() {
            return Err(format!("entry {:?} matches no scenario file", j.entry));
        }
        for f in files {
            out.push(InputEntry::new(
                format!("journey:{}", rel_text(req.app_root, &f)),
                file_digest(&f)?,
            ));
        }
    }
    Ok(out)
}

fn gather_inputs(
    req: &DecideRequest<'_>,
    j: &Journey,
    env: &[InputEntry],
    cargo: &CargoInputs,
    artifact: &[InputEntry],
) -> Traced<JourneyInputs> {
    let mut entries = journey_own_entries(req, j)?;
    entries.extend(env.iter().cloned());
    entries.extend(cargo.closure.iter().cloned());
    if j.inputs.is_empty() {
        entries.extend(artifact.iter().cloned());
    } else {
        entries.extend(declared_entries(req, j, cargo)?);
    }
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    entries.dedup_by(|a, b| a.key == b.key && a.sha256 == b.sha256);
    let mut keys = BTreeSet::new();
    for e in &entries {
        if !keys.insert(e.key.as_str()) {
            return Err(format!(
                "input {} is read with two different contents",
                e.key
            ));
        }
    }
    Ok(JourneyInputs {
        journey: j.id.clone(),
        entries,
    })
}

struct Prior {
    run_id: String,
    ended_at: String,
    reuse: ReceiptReuse,
    passed: BTreeSet<String>,
}

fn load_priors(req: &DecideRequest<'_>) -> Vec<Prior> {
    let mut out = vec![];
    let dir = req.managed_root.join("runs").join(&req.record.app);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return out;
    };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy() == req.run_id {
            continue;
        }
        let path = e.path().join(RECEIPT_FILE);
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_RECEIPT_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(r) = receipt::parse_receipt(&bytes) else {
            continue;
        };
        if r.runner.as_deref() != Some(receipt::RUNNER)
            || r.verdict != Verdict::Passed
            || !r.problems.is_empty()
            || !r.snapshot.restore_verified
            || r.host.os != req.record.host_os
            || r.host.arch != req.record.host_arch
        {
            continue;
        }
        let Some(reuse) = r.reuse.clone() else {
            continue;
        };
        let passed: BTreeSet<String> = r
            .journeys
            .iter()
            .filter(|j| j.status == JourneyStatus::Passed)
            .map(|j| j.id.clone())
            .collect();
        out.push(Prior {
            run_id: r.run_id.clone(),
            ended_at: r.ended_at.clone(),
            reuse,
            passed,
        });
    }
    out.sort_by(|a, b| {
        b.ended_at
            .cmp(&a.ended_at)
            .then_with(|| b.run_id.cmp(&a.run_id))
    });
    out
}

fn changed_keys(before: &[InputEntry], after: &[InputEntry]) -> String {
    let b: BTreeMap<&str, &str> = before
        .iter()
        .map(|e| (e.key.as_str(), e.sha256.as_str()))
        .collect();
    let a: BTreeMap<&str, &str> = after
        .iter()
        .map(|e| (e.key.as_str(), e.sha256.as_str()))
        .collect();
    let mut keys: Vec<&str> = vec![];
    for (k, v) in &a {
        if b.get(k) != Some(v) {
            keys.push(k);
        }
    }
    for k in b.keys() {
        if !a.contains_key(k) {
            keys.push(k);
        }
    }
    let total = keys.len();
    let mut text = keys
        .into_iter()
        .take(DIFF_KEYS_SHOWN)
        .collect::<Vec<_>>()
        .join(", ");
    if total > DIFF_KEYS_SHOWN {
        text.push_str(&format!(" and {} more", total - DIFF_KEYS_SHOWN));
    }
    text
}

pub fn decide(req: &DecideRequest<'_>) -> Decision {
    let cargo = cargo_inputs(req);
    let env = env_inputs(&cargo);
    let artifact = artifact_entries(req);
    let artifact_sha256 = artifact.as_ref().ok().map(|a| fingerprint_of(a));
    let env_fingerprint = env.as_ref().ok().map(|e| fingerprint_of(e));
    let mut d = Decision {
        artifact_sha256: artifact_sha256.clone(),
        env_fingerprint: env_fingerprint.clone(),
        env: env.clone().unwrap_or_default(),
        ..Decision::default()
    };
    let run = |d: &mut Decision, j: &Journey, reason: String| {
        d.must_run.push(MustRun {
            journey: j.id.clone(),
            reason,
        });
    };
    let priors = if req.no_reuse {
        vec![]
    } else {
        load_priors(req)
    };
    let env_change = match (&env, priors.first()) {
        (Ok(now), Some(p)) if Some(&p.reuse.env_fingerprint) != env_fingerprint.as_ref() => {
            Some(format!(
                "environment changed ({}): full run",
                changed_keys(&p.reuse.env, now)
            ))
        }
        _ => None,
    };
    for j in req.journeys {
        let traced = match (&env, &cargo, &artifact) {
            (Ok(e), Ok(c), Ok(a)) => gather_inputs(req, j, e, c, a),
            (Err(e), _, _) => Err(format!("environment input cannot be read: {e}")),
            (_, Err(e), _) => Err(format!("Rust inputs cannot be traced: {e}")),
            (_, _, Err(e)) => Err(format!("artifact cannot be fingerprinted: {e}")),
        };
        let inputs = match traced {
            Ok(i) => i,
            Err(reason) => {
                run(&mut d, j, format!("input cannot be traced: {reason}"));
                continue;
            }
        };
        let fp = inputs.fingerprint();
        d.inputs.insert(j.id.clone(), inputs.clone());
        if req.no_reuse {
            run(&mut d, j, "--no-reuse".to_string());
            continue;
        }
        if j.id == SMOKE_JOURNEY {
            run(
                &mut d,
                j,
                "smoke launch always runs on the exact artifact being released".to_string(),
            );
            continue;
        }
        if let Some(reason) = &env_change {
            run(&mut d, j, reason.clone());
            continue;
        }
        let latest = priors
            .iter()
            .find(|p| p.passed.contains(&j.id) && p.reuse.journeys.contains_key(&j.id));
        let Some(prior) = latest else {
            run(
                &mut d,
                j,
                "no passing receipt carries this journey's fingerprint".to_string(),
            );
            continue;
        };
        let before = &prior.reuse.journeys[&j.id];
        if before.fingerprint != fp {
            run(
                &mut d,
                j,
                format!(
                    "inputs changed since receipt {} ({})",
                    prior.run_id,
                    changed_keys(&before.inputs, &inputs.entries)
                ),
            );
            continue;
        }
        d.reused.push(Reused {
            journey: j.id.clone(),
            receipt_id: prior.run_id.clone(),
            receipt_artifact_sha256: prior.reuse.artifact_sha256.clone(),
            released_artifact_sha256: artifact_sha256.clone().unwrap_or_default(),
            fingerprint: fp,
        });
    }
    d
}
