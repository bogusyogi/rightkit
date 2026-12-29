use super::brand::brand;
use super::brand::branded;
use super::install::Change;
use super::install::program_dirs;
use super::install::same_skill_path;
use rightkit_child_process::OwnedCommand;
use rightkit_child_process::RunOptions;
use serde::Deserialize;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(45);

pub const OUTPUT_CAP: usize = 4 * 1024 * 1024;

pub const CLAUDE_TARGET: &str = "claude-plugin-registration";

pub const CODEX_TARGET: &str = "codex-plugin";

pub struct Shipped {
    pub helper: PathBuf,
    pub product: PathBuf,
    pub current: PathBuf,
}

pub fn shipped() -> Option<Shipped> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(not(windows))]
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let helper = exe.with_file_name(if cfg!(windows) {
        "right-plugin.exe"
    } else {
        "right-plugin"
    });
    let file = format!("{}.json", brand().plugin_id);
    let current = exe
        .ancestors()
        .skip(1)
        .take(4)
        .flat_map(|dir| {
            [
                dir.join("agent-plugins"),
                dir.join("Resources").join("agent-plugins"),
            ]
        })
        .find(|folder| folder.join(&file).is_file())?;
    helper.is_file().then(|| Shipped {
        product: current.join(&file),
        helper,
        current,
    })
}

pub struct Places {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub profiles: Vec<PathBuf>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Run {
    pub status: String,
    pub steps: Vec<Step>,
    pub hosts: Vec<Host>,
    pub problems: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Step {
    pub host: String,
    pub kind: String,
    pub status: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Host {
    pub id: String,
    pub state: String,
    pub approval: String,
    pub disabled: bool,
    pub old: Vec<serde_json::Value>,
    pub reason: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Profile {
    pub dir: String,
    #[serde(flatten)]
    pub run: Run,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Output {
    #[serde(flatten)]
    pub run: Run,
    pub profiles: Vec<Profile>,
}

pub fn apply(
    uninstall: bool,
    claude: bool,
    codex: bool,
    places: &Places,
    dry: bool,
) -> Vec<Change> {
    let targets: Vec<(&str, &str)> = [
        (claude, "claude-code", CLAUDE_TARGET),
        (codex, "codex", CODEX_TARGET),
    ]
    .into_iter()
    .filter(|(wanted, _, _)| *wanted)
    .map(|(_, id, target)| (id, target))
    .collect();
    if targets.is_empty() {
        return Vec::new();
    }
    let profiles: Vec<&PathBuf> = places
        .profiles
        .iter()
        .filter(|p| !same_skill_path(p, &places.claude))
        .collect();
    let all = |action: &str, note: String| {
        targets
            .iter()
            .flat_map(|(id, target)| {
                if *id == "claude-code" {
                    std::iter::once(&places.claude)
                        .chain(profiles.iter().copied())
                        .map(|home| change(target, home, action, note.clone()))
                        .collect::<Vec<_>>()
                } else {
                    vec![change(target, &places.codex, action, note.clone())]
                }
            })
            .collect::<Vec<_>>()
    };
    let Some(shipped) = shipped() else {
        return all(
            "skipped",
            branded(
                "this install of @product@ does not ship its plugin, so nothing was registered",
            ),
        );
    };
    let clients: Vec<&str> = targets.iter().map(|(id, _)| *id).collect();
    let mut args = vec![
        if uninstall { "uninstall" } else { "install" }.to_string(),
        "--product".to_string(),
        shipped.product.display().to_string(),
        "--current".to_string(),
        shipped.current.display().to_string(),
        "--client".to_string(),
        clients.join(","),
    ];
    if uninstall {
        args.push("--find-profiles".to_string());
    }
    if claude {
        for profile in &profiles {
            args.push("--profile".to_string());
            args.push(profile.display().to_string());
        }
    }
    if !dry {
        args.push("--confirm".to_string());
    }
    let options = RunOptions::new(INSTALL_TIMEOUT)
        .stdout_cap(OUTPUT_CAP)
        .stderr_cap(64 * 1024);
    let mut command = OwnedCommand::new(&shipped.helper);
    command.command_mut().args(&args);
    let mut path: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    path.extend(program_dirs());
    match std::env::join_paths(path) {
        Ok(path) => {
            command.command_mut().env("PATH", path);
        }
        Err(e) => return all("failed", format!("couldn't build the search path: {e}")),
    }
    let done = match rightkit_child_process::run_command(command, None, &options) {
        Ok(done) => done,
        Err(e) => {
            return all(
                "failed",
                format!("couldn't run the plugin installer: {}", e.kind()),
            );
        }
    };
    if done.timed_out {
        return all(
            "failed",
            format!(
                "the plugin installer did not finish within {} seconds, so what is registered is not known",
                INSTALL_TIMEOUT.as_secs()
            ),
        );
    }
    let output: Output = match serde_json::from_slice(&done.stdout.bytes) {
        Ok(output) => output,
        Err(e) => {
            let said: String = String::from_utf8_lossy(&done.stderr.bytes)
                .chars()
                .take(300)
                .collect();
            return all(
                "failed",
                format!("the plugin installer's result could not be read ({e}): {said}"),
            );
        }
    };
    let mut changes = Vec::new();
    for (id, target) in &targets {
        if *id == "claude-code" {
            changes.push(row(&output.run, id, target, &places.claude, dry));
            changes.extend(
                output
                    .profiles
                    .iter()
                    .filter(|p| p.run.status != "missing")
                    .filter(|p| !same_skill_path(Path::new(&p.dir), &places.claude))
                    .map(|p| row(&p.run, id, target, Path::new(&p.dir), dry)),
            );
        } else {
            changes.push(row(&output.run, id, target, &places.codex, dry));
        }
    }
    changes
}

pub fn change(target: &str, path: &Path, action: &str, note: String) -> Change {
    Change {
        target: target.to_string(),
        path: path.display().to_string(),
        action: action.to_string(),
        note,
    }
}

pub fn row(run: &Run, id: &str, target: &str, path: &Path, dry: bool) -> Change {
    let problems = run.problems.join("; ");
    let host = run.hosts.iter().find(|host| host.id == id);
    let changed = run
        .steps
        .iter()
        .any(|s| s.host == id && s.kind != "skip" && matches!(s.status.as_str(), "ok" | "planned"));
    let step_failed = run
        .steps
        .iter()
        .any(|s| s.host == id && s.status == "failed");
    let Some(host) = host else {
        return if run.status == "failed" {
            change(target, path, "failed", problems)
        } else {
            change(target, path, "skipped", "not reported".into())
        };
    };
    if step_failed || (run.status == "failed" && !matches!(host.state.as_str(), "current")) {
        let why = if problems.is_empty() {
            host.reason.clone()
        } else {
            problems
        };
        return change(target, path, "failed", why);
    }
    if (!dry || !changed) && matches!(host.state.as_str(), "not-detected" | "unmanaged" | "absent")
    {
        return change(target, path, "skipped", host.reason.clone());
    }
    let action = if changed { "changed" } else { "unchanged" };
    if host.approval == "pending" {
        let note = if host.old.is_empty() {
            "registered, awaiting approval in Codex /hooks".to_string()
        } else {
            "registered, awaiting approval in Codex /hooks; the earlier hooks keep working until then"
                .to_string()
        };
        return change(target, path, "left", note);
    }
    if host.disabled {
        return change(
            target,
            path,
            "left",
            "registered, switched off in Claude Code".into(),
        );
    }
    if !host.old.is_empty() {
        return change(
            target,
            path,
            "left",
            format!("registered, with an earlier registration still there: {problems}"),
        );
    }
    change(target, path, action, problems)
}
