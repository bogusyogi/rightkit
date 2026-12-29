//! `<cli> chat install`: put Chat skill where Claude and Codex
//! load skills, so a chat knows how to message chats on other computers.
//!
//! * Claude: `<CLAUDE_CONFIG_DIR or ~/.claude>/skills/pulse-chat/SKILL.md`
//! * Codex: `<CODEX_HOME or ~/.codex>/skills/pulse-chat/SKILL.md`
//!
//! The same file ships as the plugin `plugins/pulse-chat` in the repo. A
//! target whose config folder does not exist is skipped. Writes are atomic
//! (uniquely named temporary file renamed into place) and idempotent. Each target keeps
//! `.pulse-chat.json` (version, content hash, install time). A file that differs from both
//! that record and the new content is first copied to `SKILL.md.bak-<timestamp>`; uninstall
//! removes only a file whose hash matches the record and otherwise leaves it in place.
//! Install also retires the skill's pre-rename copy, `skills/pulse-bridge/`, the same way: its `SKILL.md` and
//! `.pulse-bridge.json` go only when the file's hash matches that record; the folder goes once empty.
//!
//!

use super::brand::brand;
use super::deliver_claude::sessions_dir;
use super::deliver_claude::sessions_dirs;
use super::deliver_codex::codex_home;
use rightkit_child_process::RunOptions;
use serde::Serialize;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

/// The chat skill's text, supplied by the host app (`Brand::skill_markdown`).
pub fn skill() -> &'static str {
    &brand().skill_markdown
}

pub fn manifest() -> &'static str {
    &brand().manifest_name
}

pub fn skill_dir_name() -> &'static str {
    &brand().skill_name
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub claude: bool,
    pub codex: bool,
    pub muse: bool,
    pub dry_run: bool,
    /// A Claude config folder other than this process's own (another profile's `.claude`): the
    /// Claude skill and the plugin registration go there. Discovery sets it; the command line does not.
    pub claude_root: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub target: String,
    pub path: String,
    /// changed, unchanged, left (modified, kept), absent, skipped or failed.
    pub action: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub dry_run: bool,
    pub changes: Vec<Change>,
}

pub struct Target {
    pub name: &'static str,
    /// The config folder that must exist (`~/.claude`, `~/.codex`).
    pub root: PathBuf,
    pub skill: PathBuf,
}

pub fn targets(options: &Options) -> Vec<Target> {
    let all = no_target_named(options);
    let mut list = Vec::new();
    if all || options.claude {
        let root = claude_root(options);
        list.push(Target {
            name: "claude",
            skill: skills_dir(&root).join(skill_dir_name()).join("SKILL.md"),
            root,
        });
    }
    if all || options.codex {
        let root = codex_home();
        list.push(Target {
            name: "codex",
            skill: skills_dir(&root).join(skill_dir_name()).join("SKILL.md"),
            root,
        });
    }
    list
}

/// The Claude config folder this run installs into: the named one, else this process's own
/// (`sessions_dir()` is `<claude config>/sessions`).
pub fn claude_root(options: &Options) -> PathBuf {
    options.claude_root.clone().unwrap_or_else(|| {
        sessions_dir()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    })
}

/// Whether no target is named: everything is installed or removed.
pub fn no_target_named(options: &Options) -> bool {
    !options.claude && !options.codex && !options.muse
}

/// `<root>/skills`, resolved through a junction or symlink when it is one: Windows refuses
/// to create files across an "untrusted mount point" (os error 448; a `.codex\skills` junction to
/// `.claude\skills` is common), so the real folder is written instead. The link is read, not
/// followed (`read_link`), because following it is what fails: `canonicalize` through such a
/// junction fails with the same 448, which left the old code writing through the junction
/// (seen on the Dell, 2026-10-22). Codex and Claude then share one skill file, written once.
pub fn skills_dir(root: &Path) -> PathBuf {
    let dir = root.join("skills");
    let Ok(meta) = std::fs::symlink_metadata(&dir) else {
        return dir;
    };
    if meta.file_type().is_symlink() {
        if let Ok(target) = std::fs::read_link(&dir) {
            let target = target.to_string_lossy().into_owned();
            // A junction's target can come back as `\??\C:\...`.
            let target = PathBuf::from(target.strip_prefix(r"\??\").unwrap_or(&target));
            let target = if target.is_absolute() {
                target
            } else {
                root.join(target)
            };
            return std::fs::canonicalize(&target).unwrap_or(target);
        }
        return dir;
    }
    if meta.is_dir() {
        std::fs::canonicalize(&dir).unwrap_or(dir)
    } else {
        dir
    }
}

/// Whether two skill paths are the same file: equal once the Windows `\\?\` prefix and case are
/// ignored (one side may have been canonicalised and the other not).
pub fn same_skill_path(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| {
        let text = p.to_string_lossy().into_owned();
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    };
    plain(a) == plain(b)
}

/// FNV-1a 64 of the text, as 16 hex digits (an ownership check, not a security boundary).
pub fn hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        h = (h ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

pub fn manifest_path(t: &Target) -> PathBuf {
    t.skill.with_file_name(manifest())
}

/// The content hash recorded at the last install, if any.
pub fn recorded_hash(t: &Target) -> Option<String> {
    let text = std::fs::read_to_string(manifest_path(t)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value["hash"].as_str().map(String::from)
}

pub fn write_manifest(t: &Target) -> Result<(), String> {
    let record = serde_json::json!({
        "version": super::brand::BRIDGE_VERSION,
        "hash": hash(skill()),
        "installedAt": now_ms(),
    });
    rightkit_fs::atomic_write_with(
        &manifest_path(t),
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(record.to_string().as_bytes()),
    )
    .map_err(|e| e.to_string())
}

/// A backup name that does not exist yet.
pub fn backup_path(t: &Target) -> PathBuf {
    let stamp = now_ms();
    let first = t.skill.with_file_name(format!("SKILL.md.bak-{stamp}"));
    if !first.exists() {
        return first;
    }
    (1..)
        .map(|n| t.skill.with_file_name(format!("SKILL.md.bak-{stamp}-{n}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Removes the skill's pre-rename install (`skills/pulse-bridge/`) when the host app wrote it and nobody changed it since,
/// so chats stop loading the old name. A modified or unrecorded file is left where it is.
pub fn retire_legacy(t: &Target) {
    let Some(dir) = t
        .skill
        .parent()
        .and_then(Path::parent)
        .map(|skills| skills.join(&brand().legacy_skill_name))
    else {
        return;
    };
    let (skill, record) = (
        dir.join("SKILL.md"),
        dir.join(&brand().legacy_manifest_name),
    );
    let Ok(text) = std::fs::read_to_string(&skill) else {
        return;
    };
    let recorded = std::fs::read_to_string(&record)
        .ok()
        .and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok())
        .and_then(|v| v["hash"].as_str().map(String::from));
    if recorded.as_deref() != Some(&hash(&text)) {
        return;
    }
    if std::fs::remove_file(&skill).is_ok() {
        let _ = std::fs::remove_file(&record);
        let _ = std::fs::remove_dir(&dir);
    }
}

pub fn install_one(t: &Target, dry: bool) -> Result<(&'static str, String), String> {
    if skill().is_empty() {
        return Err(super::brand::branded(
            "@product@ supplied no chat skill (Brand::skill_markdown), so there is nothing to install",
        ));
    }
    if !t.root.is_dir() {
        return Ok(("skipped", format!("{} isn't set up here", t.root.display())));
    }
    if !dry {
        retire_legacy(t);
    }
    let existing = std::fs::read_to_string(&t.skill).ok();
    if existing.as_deref() == Some(skill()) {
        if !dry && recorded_hash(t).as_deref() != Some(&hash(skill())) {
            write_manifest(t)?;
        }
        return Ok(("unchanged", "already installed".into()));
    }
    if dry {
        return Ok(("changed", "dry run: nothing written".into()));
    }
    let mut note = String::from("restart open chats to see it");
    if let Some(old) = &existing {
        let h = hash(old);
        if recorded_hash(t).as_deref() != Some(&h) && h != hash(skill()) {
            let backup = backup_path(t);
            rightkit_fs::copy_tree(
                &t.skill,
                &backup,
                rightkit_fs::CopyOptions::new(true, false),
            )
            .map_err(|e| e.to_string())?;
            let name = backup
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            note = format!("kept the previous file as {name}; {note}");
        }
    }
    rightkit_fs::atomic_write_with(
        &t.skill,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(skill().as_bytes()),
    )
    .map_err(|e| e.to_string())?;
    write_manifest(t)?;
    Ok(("changed", note))
}

pub fn uninstall_one(t: &Target, dry: bool) -> Result<(&'static str, String), String> {
    let Some(existing) = std::fs::read_to_string(&t.skill).ok() else {
        return Ok((
            "absent",
            super::brand::branded("the @product@ skill isn't installed"),
        ));
    };
    let h = hash(&existing);
    let owned = match recorded_hash(t) {
        Some(recorded) => recorded == h,
        None => existing == skill(),
    };
    if !owned {
        return Ok(("left", "left in place: modified".into()));
    }
    if dry {
        return Ok(("changed", "dry run: nothing changed".into()));
    }
    std::fs::remove_file(&t.skill).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(manifest_path(t));
    if let Some(dir) = t.skill.parent() {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(("changed", "removed".into()))
}

pub const HOOK_EVENTS: [&str; 3] = ["PostToolUse", "Stop", "UserPromptSubmit"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexHooks {
    Approved,
    AwaitingApproval,
    AwaitingWithEarlierWorking,
    EarlierOnly,
    Absent,
}

pub fn codex_hooks() -> CodexHooks {
    let text = std::fs::read_to_string(codex_home().join("config.toml")).unwrap_or_default();
    codex_hooks_in(&text, &brand().plugin_id, earlier_codex_hooks())
}

/// What `config.toml` says of plugin `id@id`. [`table_header`] gives table names without quotes.
pub fn codex_hooks_in(config: &str, id: &str, earlier: bool) -> CodexHooks {
    let tables: Vec<String> = config.lines().filter_map(table_header).collect();
    let registered = tables.iter().any(|t| *t == format!("plugins.{id}@{id}"));
    let approved = tables
        .iter()
        .filter(|t| t.starts_with(&format!("hooks.state.{id}@{id}:")))
        .count();
    if registered && approved >= HOOK_EVENTS.len() {
        return CodexHooks::Approved;
    }
    match (registered, earlier) {
        (true, true) => CodexHooks::AwaitingWithEarlierWorking,
        (true, false) => CodexHooks::AwaitingApproval,
        (false, true) => CodexHooks::EarlierOnly,
        (false, false) => CodexHooks::Absent,
    }
}

pub fn earlier_codex_hooks() -> bool {
    let Ok(text) = std::fs::read_to_string(codex_home().join("hooks.json")) else {
        return false;
    };
    let Ok(root) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    HOOK_EVENTS.iter().all(|event| {
        root["hooks"][*event].as_array().is_some_and(|groups| {
            groups.iter().any(|g| {
                g["hooks"].as_array().is_some_and(|hooks| {
                    hooks.iter().any(|h| {
                        h["command"]
                            .as_str()
                            .is_some_and(|c| c.ends_with(" chat codex-hook"))
                    })
                })
            })
        })
    })
}

pub fn hooks_present() -> bool {
    matches!(
        codex_hooks(),
        CodexHooks::Approved | CodexHooks::AwaitingWithEarlierWorking | CodexHooks::EarlierOnly
    )
}

/// A TOML table header (`[name]`, optional spaces and trailing comment) and its name, else `None`.
pub fn table_header(line: &str) -> Option<String> {
    let t = line.trim();
    let t = t.split('#').next().unwrap_or("").trim();
    let inner = t.strip_prefix('[')?.strip_suffix(']')?;
    let inner = inner.strip_prefix('[').unwrap_or(inner);
    let inner = inner.strip_suffix(']').unwrap_or(inner).trim();
    // Bare key parts are letters, digits, `_` and `-`; a quoted part may hold anything but its
    // own quote (Codex writes `[projects."/home/vendure/sites"]`, #483).
    let mut quote: Option<char> = None;
    let mut plain = !inner.is_empty();
    for c in inner.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None => plain &= c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '),
        }
    }
    (plain && quote.is_none()).then(|| inner.replace(['"', '\'', ' '], ""))
}

/// The bare key of a `key = value` line, quotes removed.
pub fn line_key(line: &str) -> String {
    line.split('=')
        .next()
        .unwrap_or("")
        .trim()
        .replace(['"', '\''], "")
}

/// Turns on Codex's `hooks` feature in `config.toml` by text, adding one line and keeping every
/// other line and the file's line endings. Only a layout it fully recognises is written: a file
/// with multi-line strings, or one that sets `features` as an inline table or dotted key, is left
/// with a note, and so is an explicit `hooks = false`.
pub fn enable_hooks_feature(text: &str) -> Result<Option<String>, String> {
    let manual = "add `hooks = true` under [features] in config.toml yourself";
    if text.contains("\"\"\"") || text.contains("'''") {
        return Err(super::brand::branded(&format!(
            "config.toml has multi-line strings @product@ won't edit; {manual}"
        )));
    }
    let mut section: Option<String> = None;
    let mut features_at = None;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(name) = table_header(t) {
            if name == "features" {
                if features_at.is_some() {
                    return Err(format!("config.toml has [features] twice; {manual}"));
                }
                features_at = Some(i);
            }
            section = Some(name);
            continue;
        }
        if t.starts_with('[') {
            // An array value continuing over lines, or a header the host app doesn't read.
            if section.as_deref() == Some("features") || section.is_none() {
                return Err(super::brand::branded(&format!(
                    "config.toml has a layout @product@ won't edit; {manual}"
                )));
            }
            continue;
        }
        let key = line_key(t);
        let in_features = section.as_deref() == Some("features");
        if (section.is_none() && (key == "features" || key.starts_with("features.")))
            || (!in_features && section.is_some() && key.starts_with("features."))
        {
            return Err(format!("config.toml sets features another way; {manual}"));
        }
        if in_features && key == "hooks" {
            let value = t
                .split_once('=')
                .map(|(_, v)| v)
                .unwrap_or("")
                .split('#')
                .next()
                .unwrap_or("")
                .trim();
            return if value == "true" {
                Ok(None)
            } else {
                Err(super::brand::branded(&format!(
                    "config.toml sets hooks = {value} under [features]; left as you set it, so @product@'s hooks won't run"
                )))
            };
        }
    }
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<&str> = text.lines().collect();
    match features_at {
        Some(i) => lines.insert(i + 1, "hooks = true"),
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push("");
            }
            lines.push("[features]");
            lines.push("hooks = true");
        }
    }
    Ok(Some(format!("{}{eol}", lines.join(eol))))
}

/// Whether `config.toml` has `[features] hooks = true`; without it Codex runs no hooks at all
///, so `<cli> chat status` says so.
pub fn hooks_feature_on() -> bool {
    std::fs::read_to_string(codex_home().join("config.toml"))
        .is_ok_and(|text| matches!(enable_hooks_feature(&text), Ok(None)))
}

pub fn features_one(dry: bool) -> Result<(&'static str, String), String> {
    let path = codex_home().join("config.toml");
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("couldn't read config.toml ({e}); not touched")),
    };
    match enable_hooks_feature(&existing) {
        Ok(None) => Ok(("unchanged", "hooks feature already on".into())),
        Err(note) => Ok(("left", note)),
        Ok(Some(_)) if dry => Ok(("changed", "dry run: nothing written".into())),
        Ok(Some(text)) => {
            rightkit_fs::atomic_write_with(
                &path,
                rightkit_fs::AtomicOptions {
                    create_parents: true,
                    ..Default::default()
                },
                |file| file.write_all(text.as_bytes()),
            )
            .map_err(|e| e.to_string())?;
            Ok(("changed", "turned on [features] hooks".into()))
        }
    }
}

/// How long one `muse` command may run.
pub const MUSE_TIMEOUT: Duration = Duration::from_secs(30);

/// The id Muse gives the plugin: its name in `.claude-plugin/plugin.json`.
pub fn muse_plugin() -> &'static str {
    &brand().plugin_id
}

pub fn program_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![crate::chat::account_home().join(".local").join("bin")];
    if !cfg!(windows) {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

/// The Muse command line: where Muse installs itself, then the search path.
pub fn muse_binary() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["muse.cmd", "muse.exe"]
    } else {
        &["muse"]
    };
    let mut dirs: Vec<PathBuf> = program_dirs();
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(local).join("Programs").join("muse"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}

/// The Muse plugin folder that ships with this install: `Contents/Resources/plugins/muse/pulse` in
/// the Mac app, `plugins\muse\pulse` beside `Helpers` on Windows, `plugins/muse/pulse` in a
/// repository checkout, found from the folders above this executable.
pub fn muse_plugin_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .take(6)
        .flat_map(|dir| {
            [
                dir.join("plugins").join("muse").join(&brand().plugin_id),
                dir.join("Resources")
                    .join("plugins")
                    .join("muse")
                    .join(&brand().plugin_id),
            ]
        })
        .find(|folder| folder.join(".claude-plugin").join("plugin.json").is_file())
}

/// One `muse plugins …` run: whether it succeeded and what it printed (the start of it).
pub fn muse_run(muse: &Path, args: &[&str]) -> (bool, String) {
    let options = RunOptions::new(MUSE_TIMEOUT)
        .stdout_cap(64 * 1024)
        .stderr_cap(64 * 1024);
    match rightkit_child_process::run(muse, args, &options) {
        Ok(done) if done.timed_out => (
            false,
            format!(
                "Muse did not answer within {} seconds",
                MUSE_TIMEOUT.as_secs()
            ),
        ),
        Ok(done) => {
            let mut text = String::from_utf8_lossy(&done.stdout.bytes).into_owned();
            text.push(' ');
            text.push_str(&String::from_utf8_lossy(&done.stderr.bytes));
            let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            (done.status.success(), text.chars().take(300).collect())
        }
        Err(e) => (false, format!("couldn't run Muse: {}", e.kind())),
    }
}

/// Install (and approve) or remove the host app plugin for Muse.
pub fn muse_one(uninstall: bool, dry: bool) -> (&'static str, String, PathBuf) {
    let Some(muse) = muse_binary() else {
        return (
            "skipped",
            "Muse isn't installed here".into(),
            PathBuf::from("muse"),
        );
    };
    let done = |action: &'static str, note: String| (action, note, muse.clone());
    if uninstall {
        if dry {
            return done("changed", "dry run: nothing changed".into());
        }
        let (ok, text) = muse_run(&muse, &["plugins", "remove", muse_plugin(), "--json"]);
        let gone = text.to_lowercase();
        return if ok {
            done(
                "changed",
                super::brand::branded("removed the @product@ plugin from Muse"),
            )
        } else if gone.contains("not found")
            || gone.contains("not installed")
            || gone.contains("no such")
        {
            done(
                "absent",
                super::brand::branded("the @product@ plugin isn't installed in Muse"),
            )
        } else {
            done("failed", format!("muse plugins remove failed: {text}"))
        };
    }
    // On Windows `muse` is `muse.cmd`; the same `muse plugins …` commands run through it. Not
    // verified on Windows: that Muse runs the plugin's `hooks/muse-<event>.exe` there (the Windows
    // payload ships plugin-launcher's the launcher under those names).
    let Some(folder) = muse_plugin_dir() else {
        return done(
            "failed",
            super::brand::branded(
                "the @product@ plugin for Muse is missing from this install (plugins/muse/<plugin>); reinstall @product@",
            ),
        );
    };
    if dry {
        return done("changed", "dry run: nothing written".into());
    }
    let folder_text = folder.display().to_string();
    let (installed, text) = muse_run(
        &muse,
        &[
            "plugins",
            "install",
            folder_text.as_str(),
            "--scope",
            "user",
            "--json",
        ],
    );
    // Already installed: refresh it from its source, which is this folder.
    let (installed, text) = if installed {
        (true, text)
    } else {
        let (updated, update_text) =
            muse_run(&muse, &["plugins", "update", muse_plugin(), "--json"]);
        (updated, if updated { update_text } else { text })
    };
    if !installed {
        return done("failed", format!("muse plugins install failed: {text}"));
    }
    let (approved, text) = muse_run(&muse, &["plugins", "approve", muse_plugin(), "--json"]);
    if !approved && !text.to_lowercase().contains("already") {
        return done(
            "failed",
            format!("installed, but muse plugins approve failed: {text}"),
        );
    }
    done(
        "changed",
        "installed and approved; restart open Muse chats to load its hooks".into(),
    )
}

pub fn installed_plugins_path(config: &Path) -> PathBuf {
    config.join("plugins").join("installed_plugins.json")
}

/// Install folders Claude Code lists for a plugin named `<cli>` (any marketplace), existing ones
/// only, in this process's own Claude config folder.
pub fn claude_plugin_dirs() -> Vec<PathBuf> {
    claude_plugin_dirs_in(&claude_root(&Options::default()))
}

/// The same, in the Claude config folder `config`. The file is
/// `{"version": 2, "plugins": {"<name>@<marketplace>": [{"installPath": …}]}}`.
pub fn claude_plugin_dirs_in(config: &Path) -> Vec<PathBuf> {
    // The same reading as `claude_plugin_health`: a linked list is not this profile's own.
    let listed = installed_plugins_path(config);
    if resolves_outside(config, &listed).is_some() {
        return Vec::new();
    }
    let Some(installed) = read_json(&listed) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    for (key, installs) in installed["plugins"].as_object().into_iter().flatten() {
        let Some(marketplace) = key.strip_prefix(&format!("{}@", brand().plugin_id)) else {
            continue;
        };
        // An entry's folder is its install folder when that exists, else the marketplace's
        // plugin folder, as `claude_plugin_health` judges it.
        let install_dirs: Vec<PathBuf> = installs
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|install| install["installPath"].as_str().map(PathBuf::from))
            .filter(|path| path.is_dir())
            .collect();
        let folders: Vec<PathBuf> = if install_dirs.is_empty() {
            directory_marketplace_path(config, marketplace)
                .and_then(|source| marketplace_plugin_folder(&source))
                .filter(|plugin| plugin.join(".claude-plugin").join("plugin.json").is_file())
                .into_iter()
                .collect()
        } else {
            install_dirs
        };
        for path in folders {
            if !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }
    dirs
}

/// Whether Claude Code in one config folder can run the host app plugin's hooks, and if not, why.
#[derive(Debug, Clone, Default)]
pub struct PluginHealth {
    /// All three hold: `installed_plugins.json` lists `<plugin>@<marketplace>` with an existing
    /// install folder, `settings.json` `enabledPlugins` has it `true`, and that marketplace's
    /// source (`known_marketplaces.json`) exists.
    pub ok: bool,
    /// `installed_plugins.json` lists a `<plugin>@…` entry with an existing install folder at all.
    pub entry: bool,
    /// Why not, in a sentence that names the file; empty when `ok`.
    pub reason: String,
    /// The `<plugin>@<marketplace>` key looked at, when there was an entry.
    pub key: Option<String>,
    /// The only fault is `enabledPlugins` (entry and marketplace are fine).
    pub only_disabled: bool,
}

/// Where `file` really lives when that is outside the config folder `config` (a link or junction
/// to another profile's file), else `None`. A profile's plugin state counts only from its own
/// files.
pub fn resolves_outside(config: &Path, file: &Path) -> Option<PathBuf> {
    let real_file = std::fs::canonicalize(file).ok()?;
    let real_config = std::fs::canonicalize(config).ok()?;
    (!real_file.starts_with(&real_config)).then_some(real_file)
}

pub fn read_json(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// The marketplace source's path that must exist: a directory or file source's `path`, else the
/// `installLocation` Claude Code cloned a git or GitHub source into; `None` when it names neither.
pub fn marketplace_source(config: &Path, marketplace: &str) -> Option<PathBuf> {
    let known = read_json(&config.join("plugins").join("known_marketplaces.json"))?;
    let entry = &known[marketplace];
    if entry.is_null() {
        return None;
    }
    let source = &entry["source"];
    let direct = matches!(source["source"].as_str(), Some("directory" | "file"));
    let path = if direct {
        source["path"].as_str()
    } else {
        entry["installLocation"].as_str()
    };
    path.map(PathBuf::from)
}

/// The folder of a marketplace whose source is a directory (`"source": "directory"`); `None` for
/// any other kind of source.
pub fn directory_marketplace_path(config: &Path, marketplace: &str) -> Option<PathBuf> {
    let known = read_json(&config.join("plugins").join("known_marketplaces.json"))?;
    let source = &known[marketplace]["source"];
    (source["source"].as_str() == Some("directory"))
        .then(|| source["path"].as_str().map(PathBuf::from))
        .flatten()
}

pub fn marketplace_plugin_folder(source: &Path) -> Option<PathBuf> {
    let listing = read_json(&source.join(".claude-plugin").join("marketplace.json"))?;
    let plugin = listing["plugins"]
        .as_array()?
        .iter()
        .find(|p| p["name"].as_str() == Some(brand().plugin_id.as_str()))?;
    Some(source.join(plugin["source"].as_str()?))
}

/// Judge the host app plugin in the Claude config folder `config` (`PluginHealth`).
pub fn claude_plugin_health(config: &Path) -> PluginHealth {
    let listed = installed_plugins_path(config);
    if let Some(real) = resolves_outside(config, &listed) {
        return PluginHealth {
            reason: format!(
                "{} is a link to {}, not this profile's own plugin list",
                listed.display(),
                real.display()
            ),
            ..PluginHealth::default()
        };
    }
    let Some(installed) = read_json(&listed) else {
        return PluginHealth {
            reason: format!("{} is missing or unreadable", listed.display()),
            ..PluginHealth::default()
        };
    };
    let mut best = PluginHealth {
        reason: format!(
            "{} has no {}@<marketplace> entry with an existing install folder",
            listed.display(),
            brand().plugin_id
        ),
        ..PluginHealth::default()
    };
    let settings_path = config.join("settings.json");
    // enabledPlugins counts only from this profile's own settings.json, not a linked one.
    let settings = if resolves_outside(config, &settings_path).is_some() {
        None
    } else {
        read_json(&settings_path)
    };
    for (key, installs) in installed["plugins"].as_object().into_iter().flatten() {
        let Some(marketplace) = key.strip_prefix(&format!("{}@", brand().plugin_id)) else {
            continue;
        };
        let folder_ok = installs.as_array().into_iter().flatten().any(|i| {
            i["installPath"]
                .as_str()
                .is_some_and(|p| Path::new(p).is_dir())
        }) || directory_marketplace_path(config, marketplace)
            .and_then(|source| marketplace_plugin_folder(&source))
            .is_some_and(|plugin| plugin.join(".claude-plugin").join("plugin.json").is_file());
        if !folder_ok {
            best.key = Some(key.clone());
            best.reason = format!(
                "{key}: its installPath in {} does not exist",
                listed.display()
            );
            continue;
        }
        let enabled = settings
            .as_ref()
            .is_some_and(|s| s["enabledPlugins"][key.as_str()].as_bool() == Some(true));
        let source = marketplace_source(config, marketplace);
        let source_ok = source.as_ref().is_some_and(|p| p.exists());
        let fault = if !source_ok {
            Some(match source {
                Some(path) => format!(
                    "marketplace \"{marketplace}\" source {} does not exist (known_marketplaces.json)",
                    path.display()
                ),
                None => format!(
                    "marketplace \"{marketplace}\" is not in {}",
                    config
                        .join("plugins")
                        .join("known_marketplaces.json")
                        .display()
                ),
            })
        } else if !enabled {
            Some(format!(
                "{} does not have enabledPlugins \"{key}\" set to true",
                settings_path.display()
            ))
        } else {
            None
        };
        match fault {
            None => {
                return PluginHealth {
                    ok: true,
                    entry: true,
                    key: Some(key.clone()),
                    ..PluginHealth::default()
                };
            }
            Some(reason) => {
                best = PluginHealth {
                    ok: false,
                    entry: true,
                    only_disabled: source_ok && !enabled,
                    key: Some(key.clone()),
                    reason,
                };
            }
        }
    }
    best
}

/// One sentence per Claude profile whose host app plugin cannot run its hooks, naming the profile and
/// the reason (`<cli> chat status`: "Claude plugin hook: never run" says which profile and why).
/// Empty when every profile found is healthy.
pub fn claude_plugin_problems() -> Vec<String> {
    claude_homes()
        .into_iter()
        .filter(|(home, _)| home.is_dir())
        .filter_map(|(home, profile)| {
            let health = claude_plugin_health(&home);
            (!health.ok).then(|| {
                format!(
                    "profile {} ({}): {}",
                    profile.as_deref().unwrap_or("main"),
                    home.display(),
                    health.reason
                )
            })
        })
        .collect()
}

/// Install or remove the skill for the chosen targets (both when none chosen). A failing
/// target is reported as `failed` and the others still run.
pub fn apply(uninstall: bool, options: &Options) -> Result<Report, String> {
    let mut changes = apply_files(uninstall, options);
    let all = no_target_named(options);
    changes.extend(super::plugin_install::apply(
        uninstall,
        all || options.claude,
        (all || options.codex) && codex_home().is_dir(),
        &places(options.claude_root.clone()),
        options.dry_run,
    ));
    Ok(Report {
        dry_run: options.dry_run,
        changes,
    })
}

pub fn places(claude: Option<PathBuf>) -> super::plugin_install::Places {
    super::plugin_install::Places {
        claude: claude.unwrap_or_else(|| claude_root(&Options::default())),
        codex: codex_home(),
        profiles: claude_homes()
            .into_iter()
            .map(|(home, _)| home)
            .filter(|home| home.is_dir())
            .collect(),
    }
}

pub fn apply_files(uninstall: bool, options: &Options) -> Vec<Change> {
    let mut changes = Vec::new();
    for t in targets(options) {
        // `.codex\skills` is often a junction to `.claude\skills`: one file. Removing Codex's
        // skill by name must not delete Claude's; an install writes it once (the second target
        // finds it in place and reports `unchanged`).
        let shared = uninstall
            && t.name == "codex"
            && options.codex
            && !options.claude
            && same_skill_path(
                &t.skill,
                &skills_dir(&claude_root(options))
                    .join(skill_dir_name())
                    .join("SKILL.md"),
            );
        let result = if shared {
            Ok((
                "left",
                "left in place: Codex's skills folder is Claude's (a junction or link), so this is the Claude skill; remove it with --claude".into(),
            ))
        } else if uninstall {
            uninstall_one(&t, options.dry_run)
        } else {
            install_one(&t, options.dry_run)
        };
        let (action, note) = match result {
            Ok((action, note)) => (action, note),
            Err(e) => ("failed", e),
        };
        changes.push(Change {
            target: t.name.to_string(),
            path: t.skill.display().to_string(),
            action: action.to_string(),
            note,
        });
        if t.name == "codex" && !uninstall && codex_home().is_dir() {
            let (action, note) = match features_one(options.dry_run) {
                Ok(done) => done,
                Err(e) => ("failed", e),
            };
            changes.push(Change {
                target: "codex-features".to_string(),
                path: codex_home().join("config.toml").display().to_string(),
                action: action.to_string(),
                note,
            });
        }
    }
    if options.muse || no_target_named(options) {
        let (action, note, path) = muse_one(uninstall, options.dry_run);
        changes.push(Change {
            target: "muse".to_string(),
            path: path.display().to_string(),
            action: action.to_string(),
            note,
        });
    }
    changes
}

// ---- Discovery: `<cli> chat plugins`. The owner app runs it at start and now and then; it finds each
// harness on this computer and puts the host app's integration there with the same steps as `install`.
// Idempotent: a harness that already has it is left alone and nothing is asked. Muse is the one
// harness that asks first (its plugin's hooks run commands, so `muse plugins approve` trusts them):
// the answer is kept in `chat/plugin-discovery.json` and a "declined" is never asked again until
// `--reset-declined` (owner app runs it when the setting is turned on).

pub const DISCOVERY: &str = "plugin-discovery.json";

/// Harnesses that need the person's yes before anything is installed.
pub const ASKS: [&str; 1] = ["muse"];

/// One harness as discovery sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Harness {
    /// claude, codex or muse.
    pub harness: String,
    /// The profile a Claude config folder belongs to (Claude B), if it is another profile's.
    pub profile: Option<String>,
    /// The config folder (Claude, Codex) or command (Muse).
    pub home: String,
    pub found: bool,
    /// notFound, found (there, the host app's plugin not in it), installed, approvalPending, declined, failed.
    pub state: String,
    /// What this pass did: changed, unchanged, failed, skipped, or empty for a read-only view.
    pub action: String,
    pub note: String,
}

pub fn discovery_path() -> Option<PathBuf> {
    Some(
        rightkit_app_host::state_directory()
            .ok()?
            .join("chat")
            .join(DISCOVERY),
    )
}

pub fn read_discovery() -> serde_json::Value {
    discovery_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

pub fn write_discovery(state: &serde_json::Value) -> Result<(), String> {
    let path =
        discovery_path().ok_or_else(|| super::brand::branded("no @product@ state folder"))?;
    rightkit_fs::atomic_write_with(
        &path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(state.to_string().as_bytes()),
    )
    .map_err(|e| e.to_string())
}

/// "allowed" or "declined", once the person has answered for `harness`.
pub fn answer_of(state: &serde_json::Value, harness: &str) -> Option<String> {
    state["answers"][harness].as_str().map(String::from)
}

/// The plugin folder's version (`.claude-plugin/plugin.json`).
pub fn plugin_version(folder: &Path) -> Option<String> {
    let text = std::fs::read_to_string(folder.join(".claude-plugin").join("plugin.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value["version"].as_str().map(String::from)
}

/// Every Claude config folder to look at: this process's own first (listed even when absent, so
/// "not found" has a path), then the other profiles' while `chatClaudeProfiles` is on
/// (`sessions_dirs` applies that switch).
pub fn claude_homes() -> Vec<(PathBuf, Option<String>)> {
    let mut homes: Vec<(PathBuf, Option<String>)> = Vec::new();
    for (sessions, label) in sessions_dirs() {
        if let Some(config) = sessions.parent()
            && !homes.iter().any(|(home, _)| home == config)
        {
            homes.push((config.to_path_buf(), label));
        }
    }
    if homes.is_empty() {
        homes.push((claude_root(&Options::default()), None));
    }
    let own = homes.remove(0);
    std::iter::once(own)
        .chain(homes.into_iter().filter(|(home, _)| home.is_dir()))
        .collect()
}

pub fn row(
    harness: &str,
    profile: Option<String>,
    home: &Path,
    found: bool,
    state: &str,
) -> Harness {
    Harness {
        harness: harness.to_string(),
        profile,
        home: home.display().to_string(),
        found,
        state: state.to_string(),
        action: String::new(),
        note: String::new(),
    }
}

/// Whether the host app skill file is in place in a Claude or Codex config folder.
pub fn skill_in_place(root: &Path) -> bool {
    std::fs::read_to_string(skills_dir(root).join(skill_dir_name()).join("SKILL.md")).ok()
        == Some(skill().to_string())
}

/// What discovery sees now, changing nothing: found, plugin installed, approval pending, declined.
pub fn view() -> Vec<Harness> {
    let state = read_discovery();
    let mut rows = Vec::new();
    for (home, profile) in claude_homes() {
        let found = home.is_dir();
        // Installed means the plugin's hooks can run: the loose skill file alone is not that (the
        // Dell's Claude B profile had the skill and no plugin, so its chats got no hook delivery).
        let health = if found {
            claude_plugin_health(&home)
        } else {
            PluginHealth::default()
        };
        let label = match (found, health.ok) {
            (false, _) => "notFound",
            (true, true) => "installed",
            (true, false) if health.entry => "failed",
            (true, false) => "found",
        };
        let mut out = row("claude", profile, &home, found, label);
        if found && !health.ok {
            out.note = health.reason;
        }
        rows.push(out);
    }
    let codex = codex_home();
    let found = codex.is_dir();
    let hooks = codex_hooks();
    let label = match (found, hooks) {
        (false, _) => "notFound",
        (true, CodexHooks::Approved) if skill_in_place(&codex) => "installed",
        (true, _) => "found",
    };
    let mut out = row("codex", None, &codex, found, label);
    if found {
        out.note = match hooks {
            CodexHooks::AwaitingApproval => "registered, awaiting approval in Codex /hooks",
            CodexHooks::AwaitingWithEarlierWorking => {
                "the earlier hooks are working; the plugin is awaiting approval in Codex /hooks"
            }
            CodexHooks::EarlierOnly => {
                "the earlier hooks are working; the plugin is not registered"
            }
            CodexHooks::Approved | CodexHooks::Absent => "",
        }
        .into();
    }
    rows.push(out);
    let muse = muse_binary();
    let label = match (&muse, answer_of(&state, "muse").as_deref()) {
        (None, _) => "notFound",
        (Some(_), Some("declined")) => "declined",
        (Some(_), Some("allowed")) if state["muse"]["version"].is_string() => "installed",
        (Some(_), Some("allowed")) => "found",
        (Some(_), _) => "approvalPending",
    };
    rows.push(row(
        "muse",
        None,
        &muse.clone().unwrap_or_else(|| PathBuf::from("muse")),
        muse.is_some(),
        label,
    ));
    rows.push(agy_install::row());
    rows
}

/// The row for a target installed through `apply`: failed when any step failed, else installed.
pub fn applied(harness: &str, profile: Option<String>, home: &Path, changes: &[Change]) -> Harness {
    let failed = changes.iter().find(|c| c.action == "failed");
    let changed = changes
        .iter()
        .find(|c| c.action == "left")
        .or_else(|| changes.iter().find(|c| c.action == "changed"));
    let mut out = row(
        harness,
        profile,
        home,
        true,
        if failed.is_some() {
            "failed"
        } else {
            "installed"
        },
    );
    let plugin: Vec<&Change> = changes
        .iter()
        .filter(|c| {
            c.target == super::plugin_install::CLAUDE_TARGET
                || c.target == super::plugin_install::CODEX_TARGET
        })
        .collect();
    let not_registered = plugin.iter().all(|c| c.action == "skipped");
    if failed.is_none()
        && (not_registered || plugin.iter().any(|c| c.note.contains("awaiting approval")))
    {
        out.state = "found".into();
    }
    (out.action, out.note) = match (failed, changed) {
        (Some(c), _) => ("failed".into(), c.note.clone()),
        (None, Some(c)) => (c.action.clone(), c.note.clone()),
        (None, None) if not_registered => (
            "skipped".into(),
            plugin.first().map(|c| c.note.clone()).unwrap_or_default(),
        ),
        (None, None) => ("unchanged".into(), String::new()),
    };
    out
}

/// Muse: nothing is installed until the person has said yes; a yes is installed once per plugin
/// version and folder, without running Muse again while nothing changed.
pub fn muse_discover(state: &mut serde_json::Value, dry: bool) -> Harness {
    let Some(binary) = muse_binary() else {
        return row("muse", None, Path::new("muse"), false, "notFound");
    };
    let mut out = row("muse", None, &binary, true, "approvalPending");
    match answer_of(state, "muse").as_deref() {
        Some("declined") => out.state = "declined".into(),
        Some("allowed") => {
            let folder = muse_plugin_dir();
            let current = folder
                .as_deref()
                .and_then(|dir| Some((plugin_version(dir)?, dir.display().to_string())));
            let recorded = &state["muse"];
            let same = current.as_ref().is_some_and(|(version, dir)| {
                recorded["version"].as_str() == Some(version.as_str())
                    && recorded["folder"].as_str() == Some(dir.as_str())
            });
            if same {
                out.state = "installed".into();
                out.action = "unchanged".into();
                out.note = "already installed".into();
            } else {
                let (action, note, _) = muse_one(false, dry);
                out.action = action.into();
                out.note = note;
                out.state = match action {
                    "changed" => "installed",
                    "failed" => "failed",
                    _ => "found",
                }
                .into();
                if action == "changed"
                    && !dry
                    && let Some((version, dir)) = current
                {
                    state["muse"] = serde_json::json!({"version": version, "folder": dir});
                }
            }
        }
        _ => {}
    }
    out
}

/// Finds each harness and installs the host app's integration where it is missing (Muse only after a yes).
/// A harness that is not there is reported `notFound`. The result is kept for `<cli> chat status`.
pub fn discover(dry: bool) -> Vec<Harness> {
    let mut state = read_discovery();
    let mut rows = Vec::new();
    let homes = claude_homes();
    let codex = codex_home();
    let registered = super::plugin_install::apply(
        false,
        homes.iter().any(|(home, _)| home.is_dir()),
        codex.is_dir(),
        &places(None),
        dry,
    );
    let registered_at = |target: &str, home: &Path| -> Vec<Change> {
        registered
            .iter()
            .filter(|c| c.target == target && same_skill_path(Path::new(&c.path), home))
            .cloned()
            .collect()
    };
    for (home, profile) in homes {
        if !home.is_dir() {
            rows.push(row("claude", profile, &home, false, "notFound"));
            continue;
        }
        let options = Options {
            claude: true,
            dry_run: dry,
            claude_root: Some(home.clone()),
            ..Default::default()
        };
        let mut changes = apply_files(false, &options);
        changes.extend(registered_at(super::plugin_install::CLAUDE_TARGET, &home));
        rows.push({
            let mut out = applied("claude", profile, &home, &changes);
            let fixed: Vec<String> = changes
                .iter()
                .filter(|c| {
                    c.target == super::plugin_install::CLAUDE_TARGET && c.action == "changed"
                })
                .map(|c| c.note.clone())
                .filter(|note| !note.is_empty())
                .collect();
            let health = if dry {
                PluginHealth::default()
            } else {
                claude_plugin_health(&home)
            };
            if !dry && !health.ok && out.state != "failed" {
                out.state = if health.entry { "failed" } else { "found" }.to_string();
                out.note = health.reason;
            } else if !fixed.is_empty() {
                out.note = fixed.join("; ");
            }
            out
        });
    }
    if codex.is_dir() {
        let options = Options {
            codex: true,
            dry_run: dry,
            ..Default::default()
        };
        let mut changes = apply_files(false, &options);
        changes.extend(registered_at(super::plugin_install::CODEX_TARGET, &codex));
        rows.push(applied("codex", None, &codex, &changes));
    } else {
        rows.push(row("codex", None, &codex, false, "notFound"));
    }
    rows.push(muse_discover(&mut state, dry));
    let agy_change = agy_install::apply(false, dry);
    let mut agy = agy_install::row();
    agy.action = agy_change.action.clone();
    agy.note = agy_change.note;
    if agy_change.action == "failed" {
        agy.state = "failed".into();
    }
    rows.push(agy);
    if !dry {
        state["results"] = serde_json::json!(rows);
        state["atMs"] = serde_json::json!(now_ms() as u64);
        let _ = write_discovery(&state);
    }
    rows
}

/// Keeps the person's answer for a harness that asks (`allow` or decline).
pub fn answer(harness: &str, allow: bool) -> Result<(), String> {
    if !ASKS.contains(&harness) {
        return Err(format!(
            "{harness} is installed without asking; the ones that ask are: {}",
            ASKS.join(", ")
        ));
    }
    let mut state = read_discovery();
    state["answers"][harness] = serde_json::json!(if allow { "allowed" } else { "declined" });
    write_discovery(&state)
}

/// Forgets every "declined", so the next pass asks again (the setting was turned on).
pub fn reset_declined() -> Result<(), String> {
    let mut state = read_discovery();
    if let Some(answers) = state["answers"].as_object_mut() {
        answers.retain(|_, v| v.as_str() != Some("declined"));
    }
    write_discovery(&state)
}

/// `<cli> chat plugins [--status] [--dry-run] [--allow <harness>] [--decline <harness>]
/// [--reset-declined] [--json]`.
pub fn run_plugins(args: Vec<String>, machine: bool) -> Result<(), String> {
    let (mut status, mut dry, mut reset) = (false, false, false);
    let mut allow: Option<String> = None;
    let mut decline: Option<String> = None;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--status" => status = true,
            "--dry-run" => dry = true,
            "--reset-declined" => reset = true,
            "--allow" => allow = Some(it.next().ok_or("--allow needs a harness")?),
            "--decline" => decline = Some(it.next().ok_or("--decline needs a harness")?),
            other => return Err(format!("unknown option: {other}")),
        }
    }
    if reset {
        reset_declined()?;
    }
    if let Some(harness) = &decline {
        answer(harness, false)?;
    }
    if let Some(harness) = &allow {
        answer(harness, true)?;
    }
    // A decline or a status question changes nothing in any harness; everything else looks and installs.
    let rows = if status || (decline.is_some() && allow.is_none()) {
        view()
    } else {
        discover(dry)
    };
    if machine {
        let pending: Vec<&str> = rows
            .iter()
            .filter(|r| r.state == "approvalPending")
            .map(|r| r.harness.as_str())
            .collect();
        println!(
            "{}",
            serde_json::json!({"harnesses": rows, "approvalPending": pending})
        );
    } else {
        for r in &rows {
            let profile = r
                .profile
                .as_deref()
                .map(|p| format!(" ({p})"))
                .unwrap_or_default();
            println!("{}{profile}: {} {} {}", r.harness, r.state, r.home, r.note);
        }
    }
    // The JSON carries each failure in its row; only the printed form turns one into an exit status.
    let failed = rows.iter().filter(|r| r.state == "failed").count();
    if failed > 0 && !machine {
        return Err(format!("{failed} harness(es) failed; see above"));
    }
    Ok(())
}

/// What `install --claude` and `status` say about messages to a busy Claude chat (`chatClaudeHookDelivery`).
pub fn claude_hook_delivery_line(store: &super::store::Store) -> String {
    match store.claude_hook_delivery_mode() {
        "on" => super::brand::branded(
            "Claude hook delivery: on (chatClaudeHookDelivery on); messages to a busy Claude chat go through the @product@ plugin's hook.",
        ),
        "off" => "Claude hook delivery: off (chatClaudeHookDelivery off); messages to a busy Claude chat use the session socket.".to_string(),
        _ if store.claude_plugin_hook_recent() => super::brand::branded(
            "Claude hook delivery: automatic, in use (the @product@ plugin's hook ran here within 7 days).",
        ),
        _ => super::brand::branded(
            "Claude hook delivery: automatic; it will be used once the @product@ plugin's hook runs in a Claude chat on this computer.",
        ),
    }
}

/// `<cli> chat install|uninstall [--claude] [--codex] [--muse] [--dry-run]`.
pub fn run(subcommand: &str, args: Vec<String>, machine: bool) -> Result<(), String> {
    let mut options = Options::default();
    let mut antigravity = false;
    for arg in &args {
        match arg.as_str() {
            "--claude" => options.claude = true,
            "--codex" => options.codex = true,
            "--muse" => options.muse = true,
            "--antigravity" => antigravity = true,
            "--dry-run" => options.dry_run = true,
            other => return Err(format!("unknown option: {other}")),
        }
    }
    let other_named = options.claude || options.codex || options.muse;
    let report = if antigravity && !other_named {
        Report {
            dry_run: options.dry_run,
            changes: Vec::new(),
        }
    } else {
        apply(subcommand == "uninstall", &options)?
    };
    let named = other_named || antigravity;
    let include_agy = antigravity || !named;
    let mut report = report;
    if include_agy {
        report.changes.push(agy_install::apply(
            subcommand == "uninstall",
            options.dry_run,
        ));
    }
    if machine {
        println!("{}", serde_json::json!(report));
    } else {
        for c in &report.changes {
            println!("{}: {} {} {}", c.target, c.action, c.path, c.note);
        }
        if subcommand != "uninstall"
            && options.claude
            && !report.dry_run
            && let Ok(store) = super::store::Store::open_default()
        {
            println!("{}", claude_hook_delivery_line(&store));
        }
    }
    let failed = report
        .changes
        .iter()
        .filter(|c| c.action == "failed")
        .count();
    if failed > 0 {
        return Err(format!("{failed} target(s) failed; see above"));
    }
    Ok(())
}

#[cfg(test)]
mod codex_hooks_tests {
    use super::*;

    #[test]
    fn an_installed_and_approved_plugin_is_approved() {
        let mut config = String::from("[plugins.\"x@x\"]\nenabled = true\n");
        for event in ["post_tool_use", "stop", "user_prompt_submit"] {
            config.push_str(&format!(
                "\n[hooks.state.\"x@x:hooks/hooks.json:{event}:0:0\"]\ntrusted_hash = \"h\"\n"
            ));
        }
        assert_eq!(codex_hooks_in(&config, "x", false), CodexHooks::Approved);
        assert_eq!(codex_hooks_in("", "x", false), CodexHooks::Absent);
        let registered = "[plugins.\"x@x\"]\n";
        assert_eq!(
            codex_hooks_in(registered, "x", false),
            CodexHooks::AwaitingApproval
        );
    }

    #[test]
    fn a_plugin_with_only_a_marketplace_folder_is_listed_and_healthy() {
        let base = std::env::temp_dir().join(format!("chat-plugin-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = base.join("config");
        let market = base.join("market");
        let id = brand().plugin_id.clone();
        let folder = market.join("plugins").join("own");
        std::fs::create_dir_all(folder.join(".claude-plugin")).expect("plugin folder");
        std::fs::write(folder.join(".claude-plugin").join("plugin.json"), "{}").expect("plugin");
        std::fs::create_dir_all(market.join(".claude-plugin")).expect("marketplace folder");
        let listing =
            serde_json::json!({"plugins": [{"name": id.clone(), "source": "plugins/own"}]});
        std::fs::write(
            market.join(".claude-plugin").join("marketplace.json"),
            listing.to_string(),
        )
        .expect("marketplace listing");
        std::fs::create_dir_all(config.join("plugins")).expect("config folder");
        let known = serde_json::json!({"mkt": {"source": {"source": "directory", "path": market.display().to_string()}}});
        std::fs::write(
            config.join("plugins").join("known_marketplaces.json"),
            known.to_string(),
        )
        .expect("known marketplaces");
        let gone = base.join("gone").display().to_string();
        let key = format!("{id}@mkt");
        let installed = serde_json::json!({"plugins": {(key): [{"installPath": gone}]}});
        std::fs::write(
            config.join("plugins").join("installed_plugins.json"),
            installed.to_string(),
        )
        .expect("installed plugins");
        assert_eq!(claude_plugin_dirs_in(&config), vec![folder]);
        assert!(claude_plugin_health(&config).entry);
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[path = "agy_install.rs"]
pub mod agy_install;
