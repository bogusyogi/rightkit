use super::*;

/// `~/.claude/sessions`, or `$CLAUDE_CONFIG_DIR/sessions` when that is set.
pub fn sessions_dir() -> PathBuf {
    match crate::chat::env_folder("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir).join("sessions"),
        None => crate::chat::account_home().join(".claude").join("sessions"),
    }
}

/// A profile folder's name as people say it: `claude-b-home` is "Claude B".
pub(super) fn profile_label(folder: &str) -> String {
    let base = folder.strip_suffix("-home").unwrap_or(folder);
    base.split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The profile a Claude config folder belongs to: the profile's name for
/// `<home>/ClaudeProfiles/<name>/.claude` (or `claude-config`), the parent folder's name for a folder listed in
/// `claudeHomes`, and `None` for any other folder (the account's own `~/.claude`).
pub(super) fn profile_of(config: &Path, account: &Path, listed: &[PathBuf]) -> Option<String> {
    let parent = config.parent()?;
    let in_profiles = parent.parent() == Some(account.join("ClaudeProfiles").as_path());
    if !in_profiles && !listed.iter().any(|l| l == config) {
        return None;
    }
    parent
        .file_name()
        .and_then(|n| n.to_str())
        .map(profile_label)
        .filter(|l| !l.is_empty())
}

/// Whether a folder is a Claude config: it has `sessions/` and one of `projects/`, `settings.json` or a
/// session record (`sessions/*.json`). Codex keeps `sessions/` too, with only dated subfolders.
pub(super) fn is_claude_config(dir: &Path) -> bool {
    let sessions = dir.join("sessions");
    sessions.is_dir()
        && (dir.join("projects").is_dir()
            || dir.join("settings.json").is_file()
            || std::fs::read_dir(&sessions).is_ok_and(|mut l| {
                l.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "json")))
            }))
}

/// Every Claude `sessions` folder the host app reads, each with its profile label: this
/// process's own (`sessions_dir`), the account's `~/.claude` when this process runs in a
/// profile, and, while `claudeProfiles` is on (the default), each
/// `<account home>/ClaudeProfiles/*/.claude` and `.../*/claude-config` plus the folders listed in `claudeHomes`.
/// Duplicates (the same folder reached twice) are listed once.
/// `sessions_dirs_now`, remembered for 30 s per (account, own config): the chat list is rebuilt every
/// few seconds and re-reading every profile folder each time was a large share of the Dell
/// engine's idle CPU. A new profile shows up within 30 s.
pub fn sessions_dirs() -> Vec<(PathBuf, Option<String>)> {
    type Key = (PathBuf, PathBuf);
    type Dirs = Vec<(PathBuf, Option<String>)>;
    static CACHE: std::sync::Mutex<Option<(Key, Instant, Dirs)>> = std::sync::Mutex::new(None);
    let key = (crate::chat::account_home(), sessions_dir());
    if let Ok(cache) = CACHE.lock()
        && let Some((cached, at, dirs)) = cache.as_ref()
        && *cached == key
        && at.elapsed() < Duration::from_secs(30)
    {
        return dirs.clone();
    }
    let dirs = sessions_dirs_now();
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((key, Instant::now(), dirs.clone()));
    }
    dirs
}

pub(super) fn sessions_dirs_now() -> Vec<(PathBuf, Option<String>)> {
    let own = sessions_dir();
    let account = crate::chat::account_home();
    // An explicit `$CLAUDE_CONFIG_DIR` outside the account's profiles (a test fixture) names the one
    // Claude config this process works with. One inside `ClaudeProfiles` is a real second profile (the
    // Dell's Claude B), which must still see the account's other chats.
    if crate::chat::env_folder("CLAUDE_CONFIG_DIR").is_some()
        && !own.starts_with(account.join("ClaudeProfiles"))
    {
        return vec![(own, None)];
    }
    let mut listed: Vec<PathBuf> = Vec::new();
    let mut configs: Vec<PathBuf> = Vec::new();
    if let Some(parent) = own.parent() {
        configs.push(parent.to_path_buf());
    }
    let store = Store::open_default().ok();
    if store.as_ref().is_none_or(Store::claude_profiles) {
        configs.push(account.join(".claude"));
        if let Ok(listing) = std::fs::read_dir(account.join("ClaudeProfiles")) {
            let mut found: Vec<PathBuf> = listing
                .flatten()
                // Found by scanning, not by name: any folder in a profile that is a Claude config
                // (`is_claude_config`) (`.claude` when HOME points at the profile, the Mac's Claude B;
                // `claude-config` when CLAUDE_CONFIG_DIR does, the Dell's).
                .filter_map(|e| std::fs::read_dir(e.path()).ok())
                .flat_map(|inner| inner.flatten().map(|c| c.path()))
                .filter(|p| is_claude_config(p))
                .collect();
            found.sort();
            configs.extend(found);
        }
        if let Some(store) = &store {
            listed = store.claude_homes();
            configs.extend(listed.iter().cloned());
        }
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for config in configs {
        let key = std::fs::canonicalize(&config).unwrap_or_else(|_| config.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let label = profile_of(&config, &account, &listed);
        out.push((config.join("sessions"), label));
    }
    // The Claude Desktop account-switcher slots (A/C, `docs/claude-account-switch.md`) run Claude
    // Code from Claude's default data folder or a slot's own folder, so a chat in a slot can have
    // its session record there and not in `~/.claude`. Each such folder is looked in for a
    // Claude config; the slot's name labels a chat found in its own folder.
    if store.as_ref().is_none_or(Store::claude_profiles) {
        for (root, label) in desktop_slot_roots(&account) {
            for config in claude_configs_in(&root) {
                let key = std::fs::canonicalize(&config).unwrap_or_else(|_| config.clone());
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                out.push((config.join("sessions"), label.clone()));
            }
        }
        // Chats found from their running process: the folder a live Claude's own
        // HOME / CLAUDE_CONFIG_DIR names, wherever that profile lives, with no list of
        // folders to keep. Folders above stay for chats that are not running.
        for config in running_claude_scan().configs {
            let key = std::fs::canonicalize(&config).unwrap_or_else(|_| config.clone());
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let label = profile_of(&config, &account, &listed).or_else(|| scanned_label(&config));
            out.push((config.join("sessions"), label));
        }
    }
    out
}

/// A profile found only from its running process: named after the folder that holds its
/// config (`/Volumes/D/scratch/xprofile/.claude` is "Xprofile"); the account's own `~/.claude`
/// has no label.
pub(super) fn scanned_label(config: &Path) -> Option<String> {
    let name = config.file_name()?.to_str()?;
    let folder = if matches!(name, ".claude" | "claude-config") {
        config.parent()?.file_name()?.to_str()?
    } else {
        name
    };
    Some(profile_label(folder)).filter(|l| !l.is_empty())
}

/// Whether a process is a Claude Code CLI (the terminal chat, or the CLI Desktop hosts) and not
/// the Claude Desktop app itself, whose environment says nothing about its chats.
pub(super) fn is_claude_code(exe: Option<&Path>, cmd: &[std::ffi::OsString]) -> bool {
    let stem = |p: &Path| {
        p.file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    if exe.is_some_and(|e| rightkit_ai_accounts::sync::is_claude_exe(&e.to_string_lossy())) {
        return false;
    }
    if exe.is_some_and(|e| stem(e) == "claude") {
        // The bundled binary also runs as its embedded search tools (argv[0] `ugrep`, `rg`, `bfs`):
        // a process like that is not a chat, and used to raise "a running Claude has a chat the
        // host app cannot list".
        let embedded_tool = cmd.first().is_some_and(|c| {
            matches!(
                stem(Path::new(c)).as_str(),
                "ugrep" | "ugrep-indexer" | "rg" | "bfs" | "fd"
            )
        });
        return !embedded_tool;
    }
    // A shell running a script that merely mentions a Claude folder (Git Bash's `bash -c "source
    // …/claude-config/…/D--Claude-coderight/…"` on the Dell, pids 19628 and 31188) is not one: it
    // has no registry file and must not raise "a running Claude has a chat the host app cannot list".
    if exe.is_some_and(|e| {
        matches!(
            stem(e).as_str(),
            "bash" | "sh" | "zsh" | "fish" | "dash" | "cmd" | "powershell" | "pwsh"
        )
    }) {
        return false;
    }
    // The package folder `claude-code` is a whole path segment of the script being run, never a
    // piece of some longer name.
    let names_package = |a: &std::ffi::OsString| {
        a.to_string_lossy()
            .to_lowercase()
            .split(['/', '\\'])
            .any(|segment| segment == "claude-code")
    };
    // A native install's binary is named by version; its argv[0] is still `claude`. A Node
    // install runs `node …/@anthropic-ai/claude-code/cli.js`.
    cmd.first().is_some_and(|c| stem(Path::new(c)) == "claude")
        || cmd.iter().take(3).any(names_package)
}

/// Reads every running Claude Code process's HOME / CLAUDE_CONFIG_DIR (the same sysinfo
/// environment reader `claude_desktop::instances` uses: macOS KERN_PROCARGS2, Windows the
/// process's environment block) and finds the registry file `<config>/sessions/<pid>.json`
/// each one wrote. Cached for `SCAN_TTL`.
pub fn running_claude_scan() -> RunningScan {
    // A unit test never looks at the Claude processes of this computer.
    if cfg!(test) {
        return RunningScan::default();
    }
    static CACHE: Mutex<Option<(Instant, RunningScan)>> = Mutex::new(None);
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, scan)) = cache.as_ref()
            && at.elapsed() < SCAN_TTL
        {
            return scan.clone();
        }
    }
    let scan = scan_running_claude();
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), scan.clone()));
    scan
}

pub(super) fn scan_running_claude() -> RunningScan {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut system) = System::new() else {
        return RunningScan::default();
    };
    // Stage 1: the executable path only (cheap). Command lines (a remote memory read per
    // process) are read in stage 2 for the few that can be Claude Code: a path naming claude (a
    // native install's binary is named by version, under a `claude` folder) or a node/bun
    // runtime (the npm install).
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    let own = std::process::id();
    let maybe: Vec<Pid> = system
        .processes()
        .iter()
        .filter(|(pid, p)| {
            pid.as_u32() != own
                && p.exe().is_some_and(|e| {
                    let lower = e.to_string_lossy().to_lowercase();
                    let stem = e
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    lower.contains("claude") || matches!(stem.as_str(), "node" | "bun")
                })
        })
        .map(|(pid, _)| *pid)
        .collect();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&maybe),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
    );
    let pids: Vec<Pid> = maybe
        .into_iter()
        .filter(|pid| {
            system
                .process(*pid)
                .is_some_and(|p| is_claude_code(p.exe(), p.cmd()))
        })
        .collect();
    let mut scan = RunningScan::default();
    if pids.is_empty() {
        return scan;
    }
    // Environments are read for the Claude processes only.
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing().with_environ(UpdateKind::Always),
    );
    let now_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis()),
    )
    .unwrap_or(0);
    for pid in pids {
        let Some(p) = system.process(pid) else {
            continue;
        };
        let pid = pid.as_u32();
        let mut env: HashMap<String, String> = HashMap::new();
        for var in p.environ() {
            let var = var.to_string_lossy();
            if let Some((k, v)) = var.split_once('=')
                && matches!(
                    k,
                    "CLAUDE_CONFIG_DIR" | "HOME" | "USERPROFILE" | "CFFIXED_USER_HOME"
                )
                && !v.is_empty()
            {
                env.insert(k.to_string(), v.to_string());
            }
        }
        if env.is_empty() {
            scan.unreadable.push((
                pid,
                "its environment (HOME, CLAUDE_CONFIG_DIR) cannot be read".to_string(),
            ));
            continue;
        }
        // CLAUDE_CONFIG_DIR wins when set; otherwise Claude uses `<home>/.claude`, and the
        // home may be HOME, USERPROFILE or (a Mac second profile) CFFIXED_USER_HOME.
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(dir) = env.get("CLAUDE_CONFIG_DIR") {
            candidates.push(PathBuf::from(dir));
        } else {
            for key in ["HOME", "USERPROFILE", "CFFIXED_USER_HOME"] {
                if let Some(home) = env.get(key) {
                    let dir = PathBuf::from(home).join(".claude");
                    if !candidates.contains(&dir) {
                        candidates.push(dir);
                    }
                }
            }
        }
        let file = format!("{pid}.json");
        if let Some(found) = candidates
            .iter()
            .find(|c| c.join("sessions").join(&file).is_file())
        {
            if !scan.configs.contains(found) {
                scan.configs.push(found.clone());
            }
            continue;
        }
        // A child of a chat (a tool or helper process Claude started) has no registry file of its
        // own: when an ancestor has one, this is that chat, not another.
        let mut ancestor = p.parent();
        let mut hops = 0;
        let mut child_of_chat = false;
        while let Some(up) = ancestor
            && hops < 8
        {
            let up_file = format!("{}.json", up.as_u32());
            if candidates
                .iter()
                .any(|c| c.join("sessions").join(&up_file).is_file())
            {
                child_of_chat = true;
                break;
            }
            ancestor = system.process(up).and_then(|q| q.parent());
            hops += 1;
        }
        if child_of_chat {
            continue;
        }
        // No registry file for this process. A folder that exists but cannot be read is a
        // chat the host app cannot list; so is an interactive chat that has run long enough to have
        // written one. A one-shot run (`claude -p`), a helper subcommand or a fresh start is not.
        let unreadable_dir = candidates.iter().find(|c| {
            let sessions = c.join("sessions");
            sessions.exists() && std::fs::read_dir(&sessions).is_err()
        });
        if let Some(dir) = unreadable_dir {
            scan.unreadable.push((
                pid,
                format!(
                    "its session folder {} cannot be read",
                    dir.join("sessions").display()
                ),
            ));
            continue;
        }
        let args: Vec<String> = p
            .cmd()
            .iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let one_shot = args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-p" | "--print" | "mcp" | "--version" | "-v" | "doctor" | "update" | "config"
            )
        });
        let settled = now_ms.saturating_sub(p.start_time().saturating_mul(1000)) > SCAN_SETTLE_MS;
        if !one_shot && settled {
            scan.unreadable.push((
                pid,
                format!(
                    "no session registry file {file} under {}",
                    candidates
                        .iter()
                        .map(|c| c.join("sessions").display().to_string())
                        .collect::<Vec<_>>()
                        .join(" or ")
                ),
            ));
        }
    }
    scan.configs.sort();
    scan.unreadable.sort();
    scan
}

/// Claude Desktop's data folders that can hold Claude Code session records: its default folder
/// (`~/Library/Application Support/Claude` on a Mac, `%APPDATA%\Claude` on Windows, no label) and
/// each account-switcher slot's own folder under the host app's state (`.../the host app/claude-desktop/<slot>`,
/// labelled with the slot's name). The same places `claude_desktop.rs` starts Desktop with.
pub(super) fn desktop_slot_roots(account: &Path) -> Vec<(PathBuf, Option<String>)> {
    #[cfg(target_os = "macos")]
    let (main, slots) = {
        let support = account.join("Library").join("Application Support");
        (
            Some(support.join("Claude")),
            rightkit_app_host::state_root().map(|root| root.join("claude-desktop")),
        )
    };
    #[cfg(windows)]
    let (main, slots) = {
        let _ = account;
        // `home::env_var`, not the raw variables: from a Claude B shell they point into
        // ClaudeProfiles, which would list B's folder as Desktop's own.
        (
            crate::chat::app_data_folder().map(|a| a.join("Claude")),
            rightkit_app_host::state_root().map(|root| root.join("claude-desktop")),
        )
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let (main, slots): (Option<PathBuf>, Option<PathBuf>) = {
        let _ = account;
        (None, None)
    };
    let mut roots: Vec<(PathBuf, Option<String>)> = Vec::new();
    roots.extend(main.map(|m| (m, None)));
    if let Some(listing) = slots.and_then(|s| std::fs::read_dir(s).ok()) {
        let mut found: Vec<PathBuf> = listing
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        found.sort();
        for dir in found {
            let label = dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(profile_label)
                .filter(|l| !l.is_empty());
            roots.push((dir, label));
        }
    }
    roots
}

/// Every Claude Desktop data folder that can hold Code chat records, as
/// `(folder, profile label, is Desktop's default folder)`: the default folder, each
/// account-switcher slot's, and the data folder of each second profile under `ClaudeProfiles`
/// (found by scanning: `<profile>/Library/Application Support/Claude` on a Mac,
/// `<profile>/AppData/Roaming/Claude` on Windows, with the profile's own `home` folder tried
/// too). Only the default folder's Desktop takes the `claude://` link a wake uses.
pub fn desktop_chat_roots() -> Vec<(PathBuf, Option<String>, bool)> {
    let account = crate::chat::account_home();
    let mut out: Vec<(PathBuf, Option<String>, bool)> = desktop_slot_roots(&account)
        .into_iter()
        .map(|(root, label)| {
            let main = label.is_none();
            (root, label, main)
        })
        .collect();
    if let Ok(listing) = std::fs::read_dir(account.join("ClaudeProfiles")) {
        let mut profiles: Vec<PathBuf> = listing.flatten().map(|e| e.path()).collect();
        profiles.sort();
        for profile in profiles.into_iter().filter(|p| p.is_dir()) {
            let label = profile
                .file_name()
                .and_then(|n| n.to_str())
                .map(profile_label)
                .filter(|l| !l.is_empty());
            for base in [profile.clone(), profile.join("home")] {
                for data in [
                    base.join("Library")
                        .join("Application Support")
                        .join("Claude"),
                    base.join("AppData").join("Roaming").join("Claude"),
                ] {
                    if data.join("claude-code-sessions").is_dir()
                        && !out.iter().any(|(r, _, _)| *r == data)
                    {
                        out.push((data, label.clone(), false));
                    }
                }
            }
        }
    }
    out
}

/// The Claude config folders (`is_claude_config`) in `root`: the folder itself, its `.claude` and
/// `claude-config`, and any folder directly inside it.
pub(super) fn claude_configs_in(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = [
        root.to_path_buf(),
        root.join(".claude"),
        root.join("claude-config"),
    ]
    .into_iter()
    .filter(|p| is_claude_config(p))
    .collect();
    if let Ok(listing) = std::fs::read_dir(root) {
        let mut inner: Vec<PathBuf> = listing
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && is_claude_config(p) && !found.contains(p))
            .collect();
        inner.sort();
        found.extend(inner);
    }
    found
}

/// Is this process still running, and (where the key file records the start time)
/// is it the same process that wrote the files?
pub(super) fn process_matches(
    pid: u32,
    recorded_start: Option<&str>,
    domain: Option<&str>,
) -> bool {
    let Ok(mut system) = sysinfo::System::new() else {
        return false;
    };
    let target = sysinfo::Pid::from_u32(pid);
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[target]), true);
    if system.process(target).is_none() {
        return false;
    }
    start_identity(pid, recorded_start, domain).unwrap_or(true)
}

/// Whether the running process `pid` started when the files say it did:
/// `Some(true)` it did, `Some(false)` another process has the pid, `None` the
/// start time was not recorded or can't be compared here.
pub(in crate::chat) fn start_identity(
    pid: u32,
    recorded_start: Option<&str>,
    domain: Option<&str>,
) -> Option<bool> {
    start_check(pid, recorded_start, domain).map(|check| matches!(check, Ok(gap) if gap <= 2.0))
}

/// `start_identity`'s measurement: `None` when the file records nothing to compare (or another
/// platform's domain), `Some(Ok(gap))` the seconds between the recorded start and the live
/// process's, `Some(Err(why))` a start that could not be read or compared (not live).
pub(in crate::chat) fn start_check(
    pid: u32,
    recorded_start: Option<&str>,
    domain: Option<&str>,
) -> Option<Result<f64, &'static str>> {
    #[cfg(any(target_os = "macos", windows))]
    {
        use rightkit_child_process::AdoptedIdentity;
        // Claude writes `procStart` in UTC (ctime shape) on macOS, and `pidDomain` as
        // `win32:<host>` on Windows.
        let ours = if cfg!(windows) {
            domain.is_none_or(|d| d == "windows" || d.starts_with("win32"))
        } else {
            domain.is_none_or(|d| d == "darwin")
        };
        if ours && let Some(recorded) = recorded_start.filter(|r| !r.is_empty()) {
            // A reused pid has another start time. An identity that can't be read or compared
            // is not live.
            let started = std::num::NonZeroU32::new(pid)
                .and_then(|pid| AdoptedIdentity::capture(pid).ok().flatten())
                .and_then(|identity| identity.start_time())
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
            return Some(match (parse_start(recorded), started) {
                (Some(want), Some(have)) => Ok((want - have.as_secs_f64()).abs()),
                (None, _) => Err("the recorded start time could not be parsed"),
                (_, None) => Err("the live process's start time could not be read"),
            });
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (pid, recorded_start, domain);
    }
    None
}

pub(super) fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// A start time or domain as text, from a JSON string or integer.
pub(in crate::chat) fn text_of(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_string)
        .or_else(|| value.as_u64().map(|n| n.to_string()))
        .filter(|s| !s.is_empty())
}

pub(super) fn expectation(session: &LocalSession) -> Expected {
    Expected {
        session_id: session.id.clone(),
        start: text_of(&session.raw["procStart"]),
        domain: text_of(&session.raw["pidDomain"]),
    }
}

/// The recorded process start in a key file (`procStart` on macOS, `procStartFt` on Windows).
pub(super) fn key_start(key: &Value) -> Option<String> {
    text_of(&key["procStart"]).or_else(|| text_of(&key["procStartFt"]))
}

/// The live messaging socket of a Claude chat whose key file could not be used, for a
/// delivery straight to it. Only for `OpenError::KeyFileUnusable`: never when the registry names
/// a different session for the pid, is missing, has no socket or a different start. Only off
/// Windows, where the socket takes the message without the key token that Windows checks. Only
/// while the `chatSocketFallback` switch is on (default on). The registry is read again here and
/// must still name this session for the pid, and the live process's start must be provably the
/// one the roster listed (`start_identity` must say `true`, so an unrecorded or unreadable start
/// is never taken; in practice that is the Mac). The log names the pid and why the key was
/// refused, with no message text and no token. `None` otherwise, and the refusal stands.
pub(super) fn live_socket_fallback(
    session: &LocalSession,
    pid: u32,
    socket: &str,
    refusal: &str,
) -> Option<String> {
    if cfg!(windows) || session.kind != "claude" || socket.is_empty() {
        return None;
    }
    if !Store::open_default().ok()?.socket_fallback() {
        return None;
    }
    let start = text_of(&session.raw["procStart"]);
    let domain = text_of(&session.raw["pidDomain"]);
    // Re-confirm the registry now: a file for this pid that names this session, the same socket
    // and a start that does not differ. A different session id for the pid (after /clear or
    // /resume) or an unreadable registry never passes.
    let confirmed = sessions_dirs().into_iter().any(|(dir, _)| {
        read_json(&dir.join(format!("{pid}.json"))).is_some_and(|info| {
            info["sessionId"].as_str() == Some(session.id.as_str())
                && info["messagingSocketPath"].as_str() == Some(socket)
                && match (&start, text_of(&info["procStart"])) {
                    (Some(want), Some(have)) => *want == have,
                    _ => true,
                }
        })
    });
    if !confirmed {
        return None;
    }
    if start_identity(pid, start.as_deref(), domain.as_deref()) != Some(true) {
        return None;
    }
    super::super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.claude.socket_fallback",
        json!({
            "pid": pid,
            "refusal": refusal,
        }),
    );
    Some(socket.to_string())
}

/// Validate a session's files against what the roster listed and read what is
/// needed to talk to it. A registry or key file that now describes another session id,
/// start time or pid domain is refused, so a reused pid never receives the message.
pub(super) fn open_session(
    pid: u32,
    expected: &Expected,
) -> Result<Result<SessionFiles, String>, OpenError> {
    let refused = OpenError::Refused;
    // The chat may live in another Claude profile: the folder whose registry file for
    // this pid names the expected session is the one; otherwise the first file found decides.
    let found: Vec<(PathBuf, Value)> = sessions_dirs()
        .into_iter()
        .filter_map(|(dir, _)| read_json(&dir.join(format!("{pid}.json"))).map(|info| (dir, info)))
        .collect();
    let (dir, info) = found
        .iter()
        .position(|(_, info)| info["sessionId"].as_str() == Some(expected.session_id.as_str()))
        .or(if found.is_empty() { None } else { Some(0) })
        .map(|i| found[i].clone())
        .ok_or_else(|| refused(shim::gone("This chat is no longer running.")))?;
    let changed = || {
        refused(shim::gone(
            "That chat's process now belongs to a different session.",
        ))
    };
    if info["sessionId"].as_str() != Some(expected.session_id.as_str()) {
        return Err(changed());
    }
    let info_start = text_of(&info["procStart"]);
    if let (Some(want), Some(have)) = (&expected.start, &info_start)
        && want != have
    {
        return Err(changed());
    }
    let protocol = info["peerProtocol"].as_u64().unwrap_or(0);
    if protocol != PEER_PROTOCOL {
        return Ok(Err(super::super::brand::branded(&format!(
            "This chat speaks messaging protocol {protocol}; @product@ speaks {PEER_PROTOCOL}."
        ))));
    }
    let socket = info["messagingSocketPath"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| refused(shim::gone("This chat has no messaging socket.")))?
        .to_string();
    // The key file name carries a hash the host app can't predict. Several generations can coexist
    // for one pid: take the one whose recorded start matches this session's, never just the
    // first filename.
    let start = expected.start.clone().or(info_start);
    let prefix = format!("{pid}.");
    let mut keys: Vec<(PathBuf, Value)> = std::fs::read_dir(&dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".key"))
        })
        .filter_map(|p| read_json(&p).map(|k| (p, k)))
        .collect();
    if keys.is_empty() {
        return Err(OpenError::KeyFileUnusable {
            error: shim::gone("This chat's key file is missing or unreadable."),
            socket,
        });
    }
    let key = match &start {
        Some(start) => {
            keys.retain(|(_, k)| key_start(k).as_deref() == Some(start.as_str()));
            keys.into_iter().next()
        }
        None if keys.len() == 1 => keys.into_iter().next(),
        None => None,
    }
    .map(|(_, k)| k)
    .ok_or_else(|| OpenError::KeyFileUnusable {
        error: shim::gone("This chat's key file is for another generation of the process."),
        socket: socket.clone(),
    })?;
    let key_domain = text_of(&key["pidDomain"]);
    if let (Some(want), Some(have)) = (&expected.domain, &key_domain)
        && want != have
    {
        return Err(changed());
    }
    // With no start recorded in the registry, the key's own recorded start is the only
    // generation evidence: it must still match the live process (a reused pid does not).
    if start.is_none()
        && let Some(recorded) = key_start(&key)
        && start_identity(pid, Some(&recorded), key_domain.as_deref()) == Some(false)
    {
        return Err(changed());
    }
    let token = key["peerToken"]
        .as_str()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| refused(shim::gone("This chat's key file has no token.")))?
        .to_string();
    let domain = expected.domain.clone().or(key_domain);
    if !process_matches(pid, start.as_deref(), domain.as_deref()) {
        return Err(refused(shim::gone(
            "This chat has closed (its process is gone or was replaced).",
        )));
    }
    Ok(Ok(SessionFiles { socket, token }))
}

/// Opens the chat's socket (a named pipe on Windows) through the published transport
/// (`rightkit_daemon::open_stream`): the server is checked to run as this user before a byte is
/// written, and a busy pipe is retried for 3 s and an absent one for 1 s. The stream has no
/// timeouts; `watch` bounds each stage from outside.
#[cfg(any(unix, windows))]
pub(super) fn connect(path: &str) -> std::io::Result<ChatStream> {
    let stream = rightkit_daemon::open_stream(path)?;
    let abort = stream.abort_handle();
    Ok(ChatStream {
        writer: stream.writer,
        reader: stream.reader,
        abort,
    })
}

#[cfg(not(any(unix, windows)))]
pub(super) fn connect(_path: &str) -> std::io::Result<ChatStream> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "no local messaging on this system",
    ))
}

/// Bounds one stage of a connection from outside: when `deadline` passes, or, with `idle`, when
/// the instant behind it has not moved for that long, `abort` is called (which makes a blocked
/// read or write return) and `fired` says so. It ends when `finish` is called.
pub(super) fn watch(
    abort: Arc<dyn Fn() + Send + Sync>,
    deadline: Instant,
    idle: Option<(Duration, Arc<Mutex<Instant>>)>,
) -> Arc<Watch> {
    let watch = Arc::new(Watch {
        done: AtomicBool::new(false),
        fired: AtomicBool::new(false),
    });
    let shared = Arc::clone(&watch);
    std::thread::spawn(move || {
        while !shared.done.load(Ordering::SeqCst) {
            let idle_over = idle.as_ref().is_some_and(|(limit, last)| {
                last.lock().unwrap_or_else(|e| e.into_inner()).elapsed() >= *limit
            });
            if Instant::now() >= deadline || idle_over {
                // A stage that finished a moment ago is left alone.
                if !shared.done.swap(true, Ordering::SeqCst) {
                    shared.fired.store(true, Ordering::SeqCst);
                    abort();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    watch
}

pub(super) fn reason_of(frame: &Value) -> String {
    ["reason", "message", "detail", "error"]
        .iter()
        .find_map(|k| frame[*k].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("")
        .chars()
        .take(300)
        .collect()
}

/// What a hold means for the sender: the chat keeps the message until its user approves it.
pub(super) fn held_reason(reason: &str) -> String {
    let base = "The receiving Claude chat is holding this message for its user's approval.";
    if reason.is_empty() {
        base.to_string()
    } else {
        format!("{base} {reason}")
    }
}

/// Read one control frame as an accept / hold / refuse, or None if it says nothing final.
pub(super) fn classify(frame: &Value) -> Option<Verdict> {
    let kind = frame["type"].as_str().unwrap_or("");
    let action = frame["action"].as_str().unwrap_or("").to_ascii_lowercase();
    let reason = reason_of(frame);
    let lower = reason.to_ascii_lowercase();
    if kind == "error" || action.contains("auth") {
        if lower.contains("protocol") {
            return Some(Verdict::Protocol(reason));
        }
        return Some(Verdict::AuthRejected(reason));
    }
    if kind != "control" {
        return None;
    }
    if action == "peer_message_hold" || action.contains("hold") {
        return Some(Verdict::Held(held_reason(&reason)));
    }
    if action.contains("refus") || action.contains("reject") {
        return Some(Verdict::Refused(reason));
    }
    if action == "peer_message_status" {
        let status = ["status", "state", "result"]
            .iter()
            .find_map(|k| frame[*k].as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        return match status.as_str() {
            "delivered" | "injected" | "received" => Some(Verdict::Delivered(reason)),
            "accepted" | "ok" | "queued" => Some(Verdict::Queued(reason)),
            "held" | "hold" => Some(Verdict::Held(held_reason(&reason))),
            "refused" | "rejected" | "declined" | "denied" | "blocked" => {
                Some(Verdict::Refused(reason))
            }
            _ => None,
        };
    }
    None
}

/// An attribute value that can't break out of its quotes.
pub(super) fn attr_safe(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '"' => '\'',
            '<' | '>' | '\n' | '\r' => ' ',
            c => c,
        })
        .collect()
}

/// Unicode format characters and the line and paragraph separators, which Claude
/// strips from a sender name.
pub(super) fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// The sender name as Claude itself would write it: no control or format characters,
/// trimmed, 64 characters at most. A longer chat name is cut here so "via the host app" stays.
/// (Claude rebuilds the wrapper from what it parsed and drops the message unless the
/// result is the same text, so a name it would rewrite loses the message.)
pub(in crate::chat) fn sender_label(name: &str) -> String {
    const MAX: usize = 64;
    let suffix = format!(" via {}", super::super::brand::product());
    let suffix = suffix.as_str();
    let clean: String = attr_safe(name)
        .chars()
        .filter(|&c| !c.is_control() && !is_format_char(c))
        .collect();
    let clean = clean.trim();
    let room = MAX.saturating_sub(suffix.chars().count());
    let label = if clean.chars().count() <= room {
        format!("{clean}{suffix}")
    } else {
        let head: String = clean.chars().take(room - 1).collect();
        format!("{}…{suffix}", head.trim_end())
    };
    label.trim().to_string()
}

/// The name a Claude chat is shown for a sender: `"<Harness> chat <chat> on <device>"` when the
/// message came from another computer, `"<Harness> chat <chat>"` when it came from this one
/// (the owner 2026-10-18, an upstream issue: same-device needs no device; cross-device names harness and
/// machine). The chat name is cut first to fit the 64 characters left after " via the host app"; the
/// harness and device are never cut. An unknown harness reads `"Chat <chat>"`.
pub(in crate::chat) fn sender_name(origin: &super::super::envelope::Origin) -> String {
    let max = 64usize.saturating_sub(" via ".len() + super::super::brand::product().len());
    let clean = |s: &str| -> String {
        attr_safe(s)
            .chars()
            .filter(|&c| !c.is_control() && !is_format_char(c))
            .collect::<String>()
            .trim()
            .to_string()
    };
    let head = if origin.harness.is_empty() {
        "Chat".to_string()
    } else {
        format!("{} chat", clean(&origin.harness))
    };
    let tail = match &origin.machine {
        None => String::new(),
        Some(machine) => {
            let machine = clean(machine);
            let machine = if machine.is_empty() {
                "unknown computer".to_string()
            } else {
                machine
            };
            format!(" on {machine}")
        }
    };
    let chat = clean(&origin.chat);
    let chat = if chat.is_empty() {
        "unknown".to_string()
    } else {
        chat
    };
    let room = max.saturating_sub(head.chars().count() + 1 + tail.chars().count());
    let chat = if chat.chars().count() <= room || room == 0 {
        chat
    } else {
        let cut: String = chat.chars().take(room.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    };
    format!("{head} {chat}{tail}")
}

/// `text` with every wrapper tag inside it defused: a `<` whose following letters, ignoring
/// case and anything between them, spell the tag or its closing form. Claude rewrites such
/// a closing tag itself and then drops the message for differing from what was sent.
pub(super) fn defuse_tags(text: &str) -> String {
    const CLOSING: &str = "/cross-session-message";
    /// Characters after a `<` that are scanned for the tag name (was 96, which padding beat).
    const LOOKAHEAD_CHARS: usize = 4096;
    let mut out = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        if c == '<' {
            // The window is raw characters, so padding before the tag name cannot push the
            // name out of sight; only the first `CLOSING` length of kept letters is needed.
            let ahead: String = text[at + 1..]
                .chars()
                .take(LOOKAHEAD_CHARS)
                .filter(|&c| c.is_ascii_alphanumeric() || c == '/' || c == '-' || c == '_')
                .map(|c| {
                    if c == '_' {
                        '-'
                    } else {
                        c.to_ascii_lowercase()
                    }
                })
                .take(CLOSING.len())
                .collect();
            if ahead.starts_with(CLOSING) || ahead.starts_with(&CLOSING[1..]) {
                out.push_str("&lt;");
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// The content a chat sees: the text inside the wrapper tag the real client uses, with
/// any wrapper tag inside the text neutralised. The sender attributes are labels the
/// sending side chose.
///
/// Text longer than [`MAX_WRAPPED_TEXT_BYTES`] is refused before anything is built: an
/// envelope body is at most 64 KiB and the header line adds well under 16 KiB, so a longer
/// text did not come from `agent_text` and would only grow the frame the chat has to parse.
pub(in crate::chat) fn wrap_content(
    from: &str,
    session: &str,
    name: &str,
    mode: &str,
    text: &str,
) -> Result<String, ChatError> {
    if text.len() > MAX_WRAPPED_TEXT_BYTES {
        return Err(ChatError::Invalid(format!(
            "the message is {} bytes, too large to hand to the chat whole (limit {MAX_WRAPPED_TEXT_BYTES}); it was not cut and not delivered",
            text.len()
        )));
    }
    let text = defuse_tags(text);
    // No known mode, no claim of one.
    let mode = if mode.is_empty() {
        String::new()
    } else {
        format!(" from-mode=\"{}\"", attr_safe(mode))
    };
    Ok(format!(
        "{TAG_OPEN} from=\"{}\" from-session=\"{}\" from-name=\"{}\"{mode}>\n{text}\n{TAG_CLOSE}",
        attr_safe(from),
        attr_safe(session),
        attr_safe(name),
    ))
}

/// The text a Claude chat reads: the message header first (who sent it, that it is another
/// agent chat and not the user, how to reply), with the full host app Chat introduction on the
/// chat's first message, then the body. A chat that sees only the bare text can take it for
/// something its user pasted and hand the user a reply to carry back.
pub(in crate::chat) fn agent_text(env: &Envelope) -> String {
    let id: String = shim::env_id(env)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(64)
        .collect();
    if super::super::envelope::is_chatgpt(env) {
        return format!(
            "{}\n{}",
            super::super::envelope::chatgpt_header(&id),
            super::super::envelope::defuse_product_lines(shim::env_text(env))
        );
    }
    let origin = super::super::origin_of(env);
    let first = super::super::first_contact_pending(&env.to.session);
    format!(
        "{}\n{}",
        super::super::envelope::message_header(&origin, &id, first),
        super::super::envelope::defuse_product_lines(shim::env_text(env))
    )
}

/// The user-message frame for a Claude peer: the wrapped text, the message id and, when
/// there is one, the reply address. `peer_key` is `<device>:<session>` of the sender.
pub(in crate::chat) fn user_frame(
    env: &Envelope,
    peer_key: &str,
    reply_from: Option<&str>,
    mode: &str,
) -> Result<Value, ChatError> {
    let short: String = peer_key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(12)
        .collect();
    let sender = sender_label(&sender_name(&super::super::origin_of(env)));
    let session_id = format!("{}-{short}", super::super::brand::brand().session_prefix);
    let content = wrap_content(
        reply_from.unwrap_or(""),
        &session_id,
        &sender,
        mode,
        &agent_text(env),
    )?;
    let mut user = json!({
        "msgV": 1,
        "msg_id": shim::env_id(env),
        "type": "user",
        "message": {"role": "user", "content": content},
        "priority": "next",
    });
    if let Some(address) = reply_from {
        user["from"] = json!(address);
    }
    Ok(user)
}

/// One frame as written to the chat's socket: compact JSON and a newline.
pub(in crate::chat) fn frame_line(frame: &Value) -> Result<String, ChatError> {
    let mut line = serde_json::to_string(frame).map_err(|e| shim::io(&e.to_string()))?;
    line.push('\n');
    Ok(line)
}

/// Whether `deliver_via` leaves the message for the host app plugin's hook instead of the
/// chat's messaging socket: the opt-in setting (`Store::claude_hook_delivery`) is on, the
/// plugin's hook ran for this session within six hours, and the roster reports the chat
/// `busy` (a turn is running, so a hook will fire). The roster records nothing else that
/// tells a running turn from an idle chat, so an idle or unknown chat keeps the socket.
pub(in crate::chat) fn hook_route_wanted(session: &LocalSession) -> bool {
    session.kind == "claude" && hook_route_open(&session.id, &session.status)
}

/// `hook_route_wanted` for a chat known by its id and roster status. Also what a Claude chat on
/// a computer with no hub depends on: the hook is the only way a message reaches it then.
pub fn hook_route_open(session_id: &str, status: &str) -> bool {
    status == "busy"
        && Store::open_default().is_ok_and(|store| store.claude_hook_delivery())
        && codex_hook::claude_hook_seen_recently(session_id, HOOK_SEEN_WITHIN)
}

/// The hook route; `None` when it does not apply, the inbox could not be written, or the hook
/// did not claim the message within the window and it was taken back, in which case nothing is
/// left for the hook and the socket route runs.
pub(in crate::chat) fn deliver_by_hook(session: &LocalSession, env: &Envelope) -> Option<Receipt> {
    if !hook_route_wanted(session) {
        return None;
    }
    let id = shim::env_id(env);
    codex_hook::enqueue_claude(&session.id, id, &agent_text(env)).ok()?;
    for _ in 0..HOOK_POLLS {
        std::thread::sleep(HOOK_POLL_GAP);
        if !codex_hook::pending_claude(&session.id, id) {
            return Some(shim::delivered(&super::super::brand::branded(
                "The Claude chat read the message through @product@'s Claude plugin hook.",
            )));
        }
    }
    // Not claimed in the window: the chat's status can say `busy` after its turn ended (Claude
    // keeps it while a background agent or task runs), and then no hook fires until something
    // else wakes it. Take the message back and send it over the chat's socket, which a
    // running turn also takes; if the hook claimed it meanwhile, it has it.
    if codex_hook::withdraw_claude(&session.id, id) {
        return None;
    }
    if codex_hook::pending_claude(&session.id, id) {
        return Some(shim::queued(&super::super::brand::branded(
            "Waiting in @product@ for this Claude chat; it reads the message after its next tool call, when its turn ends, or with its next prompt.",
        )));
    }
    Some(shim::delivered(&super::super::brand::branded(
        "The Claude chat read the message through @product@'s Claude plugin hook.",
    )))
}

/// A message for an idle Claude Desktop chat: the chat has no
/// process, so Desktop's own entry is used to start it. `claude://code/continue?session=local_<id>`
/// (the link `claude_chats::reopen` uses) shows the chat, and Desktop starts its CLI with
/// `--resume` without sending it anything. Once its registry file appears the message goes the
/// normal way, and the receipt says the chat was woken. A chat in another Desktop profile cannot
/// be reached by that link: the message is `held` in the chat's inbox until the chat is opened there
/// or `@cli@ chat inbox --ack` releases it.
pub(super) fn wake_idle_desktop(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Result<Receipt, ChatError> {
    let store = Store::open_default().ok();
    let began = Instant::now();
    let woken = if store.as_ref().is_some_and(|s| s.claude_wake_idle()) {
        let wait = if store
            .as_ref()
            .is_some_and(super::super::control::hub_running)
        {
            WAKE_WAIT
        } else {
            WAKE_WAIT_DIRECT
        };
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.start",
            json!({ "harness": "claude", "waitMs": wait.as_millis() as u64 }),
        );
        wake_idle_desktop_for(session, env, reply_socket, wait)
    } else {
        Ok(shim::held(
            "Waking idle Claude chats is off; the message waits for this chat's next turn.",
        ))
    };
    let state = match &woken {
        Ok(receipt) => receipt.state.as_str(),
        Err(_) => "error",
    };
    super::super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.wake.outcome",
        json!({
            "harness": "claude",
            "state": state,
            "durationMs": began.elapsed().as_millis() as u64,
        }),
    );
    // A wake that did not deliver leaves the message where the target's next turn reads it: the
    // Claude plugin's hook inbox, not only the generic Chat inbox the caller falls back to (F10).
    // `unknown` is not kept here: the message may have reached the chat.
    let not_delivered = match &woken {
        Ok(receipt) => matches!(
            receipt.state,
            ReceiptState::Unsupported | ReceiptState::Refused | ReceiptState::Held
        ),
        Err(_) => true,
    };
    if not_delivered && codex_hook::claude_hook_seen_recently(&session.id, HOOK_SEEN_WITHIN) {
        let _ = codex_hook::enqueue_claude(&session.id, shim::env_id(env), &agent_text(env));
    }
    woken
}

/// The wake itself: open the chat, wait up to `wait` for its CLI, then deliver the normal way.
pub(super) fn wake_idle_desktop_for(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    wait: Duration,
) -> Result<Receipt, ChatError> {
    let store = Store::open_default().ok();
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, &env.id, "claude_wake"));
    let result = wake_idle_desktop_for_inner(session, env, reply_socket, wait);
    if let Some(span) = span {
        span.finish(
            result
                .as_ref()
                .map_or("failed", |receipt| receipt.state.as_str()),
        );
    }
    result
}

pub(super) fn wake_idle_desktop_for_inner(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    wait: Duration,
) -> Result<Receipt, ChatError> {
    if session.raw["desktopWakeable"].as_bool() != Some(true) {
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.unsupported",
            json!({ "harness": "claude", "reason": "other_profile" }),
        );
        // Kept in the chat inbox, so the state is `held` (what the send ends with), not `unsupported`.
        return Ok(shim::held(&super::super::brand::branded(&format!(
            "This idle chat is in another Claude Desktop profile, which @product@ cannot wake, so the message is held in its Chat inbox. To release it, open the chat in that profile (its hook hands the message over), or have the chat run `@cli@ chat inbox --session {} --ack`. Check later with `@cli@ chat receipt <message id>`.",
            session.id
        ))));
    }
    let Some(host) = session.raw["hostSessionId"].as_str() else {
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.unsupported",
            json!({ "harness": "claude", "reason": "no_record" }),
        );
        return Ok(shim::unsupported(
            "This idle chat has no Claude Desktop record.",
        ));
    };
    // Desktop shows one chat at a time and each link replaces the chat shown, so a chat switched
    // away from before its CLI started is not woken: wakes run one at a time, each until its
    // registry file appears or its wait ends (a group send reaches several idle chats at once).
    let mut turn = Some(WAKE_TURN.lock().unwrap_or_else(|p| p.into_inner()));
    if !crate::claude_chats::open_link(host) {
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.unsupported",
            json!({ "harness": "claude", "reason": "link_not_taken" }),
        );
        return Ok(shim::unsupported(
            "Claude Desktop did not take the link that wakes this idle chat; the message waits in its Chat inbox.",
        ));
    }
    let until = Instant::now() + wait;
    let mut last: Option<ChatError> = None;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
        let alive = super::super::roster::live_pids();
        let woken = sessions_dirs().into_iter().find_map(|(dir, _)| {
            super::super::roster::claude_sessions_in(&dir, &alive, true)
                .into_iter()
                .find(|s| s.raw["hostSessionId"].as_str() == Some(host))
        });
        let Some(woken) = woken else { continue };
        turn.take();
        match deliver_via(&woken, env, reply_socket) {
            Ok(receipt) => {
                return Ok(Receipt {
                    detail: format!(
                        "Woke the idle Claude Desktop chat first. {}",
                        receipt.detail
                    )
                    .trim()
                    .to_string(),
                    ..receipt
                });
            }
            // Its registry file can be up a moment before its key file and socket.
            Err(e @ ChatError::SessionGone(_)) => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    if last.is_none() {
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.unsupported",
            json!({ "harness": "claude", "reason": "not_started" }),
        );
    }
    match last {
        Some(e) => Err(e),
        None => Ok(shim::unsupported(
            "Woke the idle Claude Desktop chat, but it did not start in time; the message waits in its Chat inbox.",
        )),
    }
}

pub(super) fn wait_for_hook(session: &LocalSession, env: &Envelope) -> Receipt {
    deliver_by_hook(session, env).unwrap_or_else(|| {
        let state = if session.status == "busy" {
            "is busy, but its hook did not take the message"
        } else {
            "is idle and was not woken"
        };
        shim::held(&super::super::brand::branded(&format!(
            "The sender's permission mode is not known, so nothing was sent over this Claude chat's socket. The chat {state}. It reads the message only when it checks its chat inbox (`@cli@ chat inbox`). To have such messages arrive at once, the user sets Claude's `crossSessionInbound` to `accept` (`/config`, \"Messages from your other sessions\")."
        )))
    })
}

/// Deliver one envelope to a chat on this computer and report what the chat
/// did with it. `Ok(Receipt::unsupported)` when the chat speaks another
/// protocol version; `Err` when it is gone or turned the host app away.
pub fn deliver(session: &LocalSession, env: &Envelope) -> Result<Receipt, ChatError> {
    deliver_via(session, env, None)
}

/// `deliver`, with `reply_socket` (the sending chat's own messaging socket)
/// as the address the chat replies to instead of a reply-hub socket.
pub fn deliver_via(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Result<Receipt, ChatError> {
    let store = Store::open_default().ok();
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, &env.id, "claude_delivery"));
    let result = deliver_via_inner(session, env, reply_socket);
    if let Some(span) = span {
        span.finish(
            result
                .as_ref()
                .map_or("failed", |receipt| receipt.state.as_str()),
        );
    }
    result
}
