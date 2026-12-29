//! A window that lives only beside its companion program: it refuses a spawner that is not the
//! companion, opens the companion when none runs, and exits once the companion is gone. The host
//! says what the companion is and how to verify it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub enum Seen<P> {
    Running(P),
    Absent,
    Unknown,
}

pub enum TieNote<P> {
    /// The parent process claimed as the companion is not it.
    ParentRejected {
        parent: u32,
    },
    /// The process id given on the command line is not the companion.
    PidRejected,
    SpawnerRejected,
    /// No companion ran, so it was opened (or could not be) and this process exits.
    Opened {
        opened: bool,
    },
    ParentGoneAtStart {
        parent: u32,
    },
    ParentGone {
        parent: u32,
        now: u32,
    },
    Gone(P),
    NeverSeen {
        waited: Duration,
        unknown: bool,
    },
}

pub trait CompanionHost: Clone + Send + 'static {
    type Process: Copy + Send + 'static;
    /// The companion with this process id, verified; `None` when that process is not it.
    fn by_pid(&self, pid: u32) -> Option<Self::Process>;
    fn find(&self) -> Seen<Self::Process>;
    fn alive(&self, process: Self::Process) -> bool;
    fn open(&self) -> bool;
    fn note(&self, note: TieNote<Self::Process>);
    fn spawn(&self, name: &str, work: Box<dyn FnOnce() + Send>);
    /// Run before the exit that follows a companion that went or never came.
    fn stop(&self);
    fn exit(&self, code: i32) -> !;
}

#[derive(Clone, Copy)]
pub struct TieOptions {
    /// Argument saying the companion spawned this process as its child.
    pub owned_argument: &'static str,
    /// Argument followed by the companion's process id.
    pub pid_argument: &'static str,
    /// Argument saying a companion is expected, so none is opened.
    pub tied_argument: &'static str,
    pub rejected_exit: i32,
    pub parent_thread: &'static str,
    pub thread: &'static str,
    pub parent_every: Duration,
    pub every: Duration,
    pub grace: Duration,
    /// An owner session is tied only to a companion that spawned it.
    pub owner_run: bool,
}

/// Ties this process to the companion as its arguments say; returns once the watch is running.
pub fn tie<H: CompanionHost>(host: H, options: TieOptions, args: &[String]) {
    #[cfg(unix)]
    let mut parent_rejected = false;
    #[cfg(not(unix))]
    let parent_rejected = false;
    #[cfg(unix)]
    if args.iter().any(|a| a == options.owned_argument) {
        let parent = std::os::unix::process::parent_id();
        if host.by_pid(parent).is_some() {
            watch_parent(host, options);
            return;
        }
        host.note(TieNote::ParentRejected { parent });
        parent_rejected = true;
    }
    if options.owner_run {
        return;
    }
    let pid = args
        .iter()
        .position(|a| a == options.pid_argument)
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<u32>().ok());
    let tied = args.iter().any(|a| a == options.tied_argument);
    watch_companion(host, options, tied, pid, parent_rejected);
}

#[cfg(unix)]
fn watch_parent<H: CompanionHost>(host: H, options: TieOptions) {
    let parent = std::os::unix::process::parent_id();
    if parent == 1 {
        host.note(TieNote::ParentGoneAtStart { parent });
        host.exit(0);
    }
    let watch = move |host: H| loop {
        rightkit_wait::named("the next companion parent check").settle(options.parent_every);
        let now = std::os::unix::process::parent_id();
        if now != parent {
            host.note(TieNote::ParentGone { parent, now });
            host.exit(0);
        }
    };
    spawn_on(host, options.parent_thread, watch);
}

fn spawn_on<H: CompanionHost>(host: H, name: &str, work: impl FnOnce(H) + Send + 'static) {
    let moved = host.clone();
    host.spawn(name, Box::new(move || work(moved)));
}

fn scan<H: CompanionHost>(host: &H, pid: Option<u32>) -> Seen<H::Process> {
    match pid.and_then(|p| host.by_pid(p)) {
        Some(process) => Seen::Running(process),
        None => host.find(),
    }
}

fn watch_companion<H: CompanionHost>(
    host: H,
    options: TieOptions,
    tied_flag: bool,
    pid: Option<u32>,
    parent_rejected: bool,
) {
    let pid_rejected = pid.is_some_and(|p| host.by_pid(p).is_none());
    if pid_rejected {
        host.note(TieNote::PidRejected);
    }
    if pid_rejected || parent_rejected {
        host.note(TieNote::SpawnerRejected);
        host.exit(options.rejected_exit);
    }
    let first = scan(&host, pid);
    if matches!(first, Seen::Absent) && !tied_flag {
        let opened = host.open();
        host.note(TieNote::Opened { opened });
        host.exit(0);
    }
    let watch = move |host: H| {
        let mut tied = match first {
            Seen::Running(process) => Some(process),
            _ => None,
        };
        let mut absent_since: Option<Instant> = None;
        loop {
            rightkit_wait::named("the next companion look").settle(options.every);
            match tied {
                Some(process) => {
                    if !host.alive(process) {
                        host.note(TieNote::Gone(process));
                        host.stop();
                        host.exit(0);
                    }
                }
                None => match scan(&host, pid) {
                    Seen::Running(process) => {
                        tied = Some(process);
                        absent_since = None;
                    }
                    seen @ (Seen::Absent | Seen::Unknown) => {
                        let since = *absent_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= options.grace {
                            host.note(TieNote::NeverSeen {
                                waited: options.grace,
                                unknown: matches!(seen, Seen::Unknown),
                            });
                            host.stop();
                            host.exit(0);
                        }
                    }
                },
            }
        }
    };
    spawn_on(host, options.thread, watch);
}

/// The companion program beside `engine`, or beside this program when no engine is given. A given
/// engine with no companion beside it finds none.
pub fn program_beside(
    engine: Option<&Path>,
    beside: impl Fn(&Path) -> Option<PathBuf>,
) -> Option<PathBuf> {
    match engine {
        Some(engine) => beside(engine),
        None => beside(&std::env::current_exe().ok()?),
    }
}

/// What [`open_application`] opens for `program`: on macOS the bundle it runs from
/// (`<X>.app/Contents/MacOS/<program>`), elsewhere the program itself.
pub fn application_of(program: PathBuf) -> Option<PathBuf> {
    if cfg!(not(target_os = "macos")) {
        return Some(program);
    }
    let bundle = program.ancestors().nth(3)?;
    bundle
        .extension()
        .is_some_and(|extension| extension == "app")
        .then(|| bundle.to_path_buf())
}

/// Starts an application with no standard streams and does not wait for it.
pub fn open_application(path: &Path) -> bool {
    let mut command = if cfg!(target_os = "macos") {
        let mut open = rightkit_child_process::command_std("/usr/bin/open");
        open.arg(path);
        open
    } else {
        rightkit_child_process::command_std(path)
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_companion_is_sought_beside_the_given_engine_else_this_program() {
        let beside = |program: &Path| Some(program.with_file_name("companion"));
        assert_eq!(
            program_beside(Some(Path::new("/e/engine")), beside),
            Some(PathBuf::from("/e/companion"))
        );
        assert_eq!(
            program_beside(None, beside),
            Some(std::env::current_exe().unwrap().with_file_name("companion"))
        );
        assert_eq!(program_beside(Some(Path::new("/e/engine")), |_| None), None);
    }

    #[test]
    fn an_application_is_the_bundle_on_macos_and_the_program_elsewhere() {
        let program = PathBuf::from("/a/X.app/Contents/MacOS/X");
        let bare = PathBuf::from("/a/bin/x/y/X");
        if cfg!(target_os = "macos") {
            assert_eq!(application_of(program), Some(PathBuf::from("/a/X.app")));
            assert_eq!(application_of(bare), None);
        } else {
            assert_eq!(application_of(program.clone()), Some(program));
        }
    }
}
