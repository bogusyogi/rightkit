//! The Claude profile list with its readable names, and a watcher that rescans when a profile
//! folder appears, goes or is renamed. The host passes its profiles folder, switch and reports.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, SendError, Sender};
use std::time::Duration;

use rightkit_file_watch::notify::{self, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value, json};

const WATCHED_TICK: Duration = Duration::from_secs(300);
const UNWATCHED_TICK: Duration = Duration::from_secs(60);
const SETTLE: Duration = Duration::from_secs(1);
const LOG_EVERY: Duration = Duration::from_secs(600);
const CLAUDE_CHAT_FOLDER: &str = "claude-code-sessions";

/// The scan, each account named; a profile folder that cannot be read adds `unreadable(folder)`
/// to the warnings.
pub fn named_scan(unreadable_note: impl Fn(&Path) -> String) -> Value {
    let mut scan = crate::desktop::scan();
    let names = crate::names::load();
    let mut unreadable = Vec::new();
    for root in scan["roots"].as_array_mut().into_iter().flatten() {
        let dir = PathBuf::from(root["dir"].as_str().unwrap_or_default());
        unreadable.extend(
            [dir.join(CLAUDE_CHAT_FOLDER), dir]
                .into_iter()
                .find(|folder| {
                    std::fs::read_dir(folder)
                        .is_err_and(|error| error.kind() != std::io::ErrorKind::NotFound)
                })
                .map(|folder| json!(unreadable_note(&folder))),
        );
        for account in root["accounts"].as_array_mut().into_iter().flatten() {
            let id = account["account"].as_str().unwrap_or_default();
            account["name"] = json!(crate::names::label_in(&names, id));
        }
    }
    if let Some(warnings) = scan["warnings"].as_array_mut() {
        warnings.extend(unreadable);
    }
    scan
}

/// What the watcher reports.
pub enum WatchReport<'a> {
    WatchFailed {
        folder: &'a Path,
        error: String,
    },
    /// Scans since the last report, over `window_s` seconds.
    Scanned {
        scans: u64,
        window_s: u64,
    },
    ScanFailed {
        code: &'a str,
        message: String,
    },
    /// The watcher's event could not reach the loop.
    WakeLost(SendError<()>),
}

#[derive(Clone, Copy)]
pub struct ProfileWatch {
    /// The folder under the home folder that holds the profiles.
    pub profiles_folder: &'static str,
    /// Read again at each tick.
    pub enabled: fn() -> bool,
    pub report: fn(WatchReport<'_>),
    /// Runs first on the watch thread.
    pub low_priority: fn(),
}

impl ProfileWatch {
    /// [`named_scan`] when the switch is on, else null.
    pub fn found(&self, unreadable_note: impl Fn(&Path) -> String) -> Value {
        if !(self.enabled)() {
            return Value::Null;
        }
        named_scan(unreadable_note)
    }

    fn home(&self) -> PathBuf {
        rightkit_fs::profile_home::profile_aware_home(self.profiles_folder)
    }

    fn parent_folders(&self) -> Vec<(PathBuf, &'static str)> {
        let mut roots = Vec::new();
        let home = self.home();
        roots.push((home.join(self.profiles_folder), ""));
        #[cfg(target_os = "macos")]
        let parent = Some(home.join("Library").join("Application Support"));
        #[cfg(windows)]
        let parent =
            rightkit_fs::profile_home::profile_aware_env_var("APPDATA", self.profiles_folder)
                .map(PathBuf::from);
        #[cfg(not(any(target_os = "macos", windows)))]
        let parent: Option<PathBuf> = None;
        if let Some(parent) = parent {
            roots.push((parent, "Claude"));
        }
        roots
    }

    fn direct_children(&self) -> Vec<PathBuf> {
        let mut found =
            rightkit_fs::profile_home::profile_folders(&self.home(), self.profiles_folder);
        for (dir, prefix) in self
            .parent_folders()
            .into_iter()
            .filter(|(_, prefix)| !prefix.is_empty())
        {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            found.extend(
                listing
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| matches_prefix(path, prefix)),
            );
        }
        found.sort();
        found
    }

    fn roots(&self) -> Vec<Root> {
        self.parent_folders()
            .into_iter()
            .filter_map(|(dir, prefix)| {
                let watched = if dir.is_dir() {
                    dir.clone()
                } else {
                    dir.parent().filter(|parent| parent.is_dir())?.to_path_buf()
                };
                Some(Root {
                    watched,
                    dir,
                    prefix,
                })
            })
            .collect()
    }

    fn arm(&self, wake: &Sender<()>, log: bool) -> Armed {
        let roots = self.roots();
        let mut held = Vec::new();
        let mut complete = roots.len() == self.parent_folders().len();
        for root in &roots {
            match subscribe(root, wake.clone(), self.report) {
                Ok(watch) => held.push(watch),
                Err(error) => {
                    complete = false;
                    if log {
                        (self.report)(WatchReport::WatchFailed {
                            folder: &root.watched,
                            error: error.to_string(),
                        });
                    }
                }
            }
        }
        Armed {
            roots,
            _held: held,
            complete,
        }
    }

    /// The watch loop; it does not return, so call it on a thread of its own.
    pub fn run(&self) {
        (self.low_priority)();
        let mut last = None;
        let mut last_error: Option<String> = None;
        let mut seen: Option<Vec<PathBuf>> = None;
        let mut scans_since_log: u64 = 0;
        let mut last_scan_log: Option<std::time::Instant> = None;
        let (wake, woken) = mpsc::channel::<()>();
        let mut armed = self.arm(&wake, true);
        loop {
            let moved = armed.roots != self.roots();
            if moved || !armed.complete {
                armed = self.arm(&wake, moved);
            }
            if (self.enabled)() {
                let children = self.direct_children();
                if seen.as_ref() != Some(&children) {
                    last = None;
                }
                seen = Some(children);
                match crate::desktop::publish_scan_if_changed(&mut last) {
                    Ok(true) => {
                        last_error = None;
                        scans_since_log += 1;
                        if last_scan_log.is_none_or(|at| at.elapsed() >= LOG_EVERY) {
                            (self.report)(WatchReport::Scanned {
                                scans: scans_since_log,
                                window_s: LOG_EVERY.as_secs(),
                            });
                            scans_since_log = 0;
                            last_scan_log = Some(std::time::Instant::now());
                        }
                    }
                    Ok(false) => {}
                    Err((message, code)) => {
                        if last_error.as_deref() != Some(code) {
                            (self.report)(WatchReport::ScanFailed {
                                code,
                                message: message.to_string(),
                            });
                            last_error = Some(code.to_string());
                        }
                    }
                }
            } else {
                last = None;
                seen = None;
            }
            let tick = if armed.complete {
                WATCHED_TICK
            } else {
                UNWATCHED_TICK
            };
            match woken.recv_timeout(tick) {
                Err(RecvTimeoutError::Timeout) => {}
                _ => {
                    rightkit_wait::named("claude_accounts settle").settle(SETTLE);
                    while woken.try_recv().is_ok() {}
                }
            }
        }
    }
}

fn matches_prefix(path: &Path, prefix: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(prefix))
}

#[derive(Clone, PartialEq)]
struct Root {
    watched: PathBuf,
    dir: PathBuf,
    prefix: &'static str,
}

impl Root {
    fn concerns(&self, path: &Path) -> bool {
        if self.watched == self.dir {
            path.parent() == Some(self.dir.as_path()) && matches_prefix(path, self.prefix)
        } else {
            path == self.dir
        }
    }
}

fn subscribe(
    root: &Root,
    wake: Sender<()>,
    report: fn(WatchReport<'_>),
) -> notify::Result<RecommendedWatcher> {
    let concerned = root.clone();
    let mut watch = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let changed = match event {
            Err(_) => true,
            Ok(event) => {
                event.need_rescan()
                    || (matches!(
                        event.kind,
                        EventKind::Create(_)
                            | EventKind::Remove(_)
                            | EventKind::Modify(notify::event::ModifyKind::Name(_))
                    ) && (event.paths.is_empty()
                        || event.paths.iter().any(|path| concerned.concerns(path))))
            }
        };
        if changed {
            if let Err(error) = wake.send(()) {
                report(WatchReport::WakeLost(error));
            }
        }
    })?;
    watch.watch(&root.watched, RecursiveMode::NonRecursive)?;
    Ok(watch)
}

struct Armed {
    roots: Vec<Root>,
    _held: Vec<RecommendedWatcher>,
    complete: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switched_off_watch_scans_nothing() {
        let watch = ProfileWatch {
            profiles_folder: "profiles",
            enabled: || false,
            report: |_| {},
            low_priority: || {},
        };
        assert_eq!(
            watch.found(|_| unreachable!("no folder is read")),
            Value::Null
        );
    }
}
