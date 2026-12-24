//! Finding the local process that publishes a usage snapshot.

/// The names and layout of that process, as the host installs it.
#[derive(Clone, Copy, Debug)]
pub struct Publisher<'a> {
    pub process_names: &'a [&'a str],
    /// The folder of helper programs, which holds the caller.
    pub helpers_dir: &'a str,
    /// The program in `MacOS` beside the helpers folder.
    pub mac_program: &'a str,
    pub windows_program: &'a str,
    /// The helper that must sit beside the Windows program.
    pub windows_engine: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublisherProcess {
    pub pid: u32,
    pub started: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublisherSeen {
    Running(PublisherProcess),
    Absent,
    Unknown,
}

impl PublisherSeen {
    /// Whether the publisher runs; `None` when the process list could not say.
    pub fn running(self) -> Option<bool> {
        match self {
            PublisherSeen::Running(_) => Some(true),
            PublisherSeen::Absent => Some(false),
            PublisherSeen::Unknown => None,
        }
    }
}

/// The publisher's program installed beside `exe`, on macOS and Windows.
pub fn program_beside(
    publisher: &Publisher<'_>,
    exe: &std::path::Path,
) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let helpers = exe.ancestors().skip(1).find(|p| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(publisher.helpers_dir))
        })?;
        let program = helpers.parent()?.join("MacOS").join(publisher.mac_program);
        program.exists().then_some(program)
    }
    #[cfg(windows)]
    {
        let helpers = exe.ancestors().skip(1).find(|p| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(publisher.helpers_dir))
        });
        let dir = match helpers {
            Some(h) => h.parent()?,
            None => exe.parent()?,
        };
        let program = dir.join(publisher.windows_program);
        (program.exists()
            && dir
                .join(publisher.helpers_dir)
                .join(publisher.windows_engine)
                .exists())
        .then_some(program)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (publisher, exe);
        None
    }
}

struct WantedProgram {
    raw: std::path::PathBuf,
    canonical: Option<std::path::PathBuf>,
}

impl WantedProgram {
    fn new(raw: &std::path::Path) -> Self {
        Self {
            raw: raw.to_path_buf(),
            canonical: std::fs::canonicalize(raw).ok(),
        }
    }

    fn matches(&self, exe: &std::path::Path) -> bool {
        if exe == self.raw {
            return true;
        }
        let same_name = match (exe.file_name(), self.raw.file_name()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        same_name
            && match (&self.canonical, std::fs::canonicalize(exe)) {
                (Some(want), Ok(got)) => *want == got,
                _ => false,
            }
    }
}

fn has_name(publisher: &Publisher<'_>, name: &std::ffi::OsStr) -> bool {
    publisher
        .process_names
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
}

/// A process started from a build tree: the right name, outside the helpers folder.
fn development_program(publisher: &Publisher<'_>, exe: &std::path::Path) -> bool {
    let named = exe
        .file_name()
        .is_some_and(|name| has_name(publisher, name));
    let in_helpers = exe
        .parent()
        .and_then(|p| p.file_name())
        .is_some_and(|n| n.eq_ignore_ascii_case(publisher.helpers_dir));
    named && !in_helpers
}

fn current_user(system: &sysinfo::System) -> Option<sysinfo::Uid> {
    let me = sysinfo::get_current_pid().ok()?;
    system.process(me)?.user_id().cloned()
}

/// The current user's running publisher: `program` when given, else a development build.
pub fn find(publisher: &Publisher<'_>, program: Option<&std::path::Path>) -> PublisherSeen {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let wanted = program.map(WantedProgram::new);
    let Ok(mut system) = System::new() else {
        return PublisherSeen::Unknown;
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet),
    );
    let me = std::process::id();
    let Some(want) = current_user(&system) else {
        return PublisherSeen::Unknown;
    };
    let mut unknown = false;
    for process in system.processes().values() {
        if process.pid().as_u32() == me {
            continue;
        }
        let named = has_name(publisher, process.name());
        match process.user_id() {
            Some(user) if *user == want => {}
            Some(_) => continue,
            None => {
                if named {
                    unknown = true;
                }
                continue;
            }
        }
        match (process.exe(), &wanted) {
            (Some(exe), Some(want)) => {
                if want.matches(exe) {
                    return PublisherSeen::Running(PublisherProcess {
                        pid: process.pid().as_u32(),
                        started: process.start_time(),
                    });
                }
            }
            (Some(exe), None) => {
                if named && development_program(publisher, exe) {
                    return PublisherSeen::Running(PublisherProcess {
                        pid: process.pid().as_u32(),
                        started: process.start_time(),
                    });
                }
            }
            (None, _) => {
                if named {
                    unknown = true;
                }
            }
        }
    }
    if unknown {
        PublisherSeen::Unknown
    } else {
        PublisherSeen::Absent
    }
}

/// The publisher at `pid`, when that process is the current user's and is the publisher.
pub fn by_pid(
    publisher: &Publisher<'_>,
    pid: u32,
    program: Option<&std::path::Path>,
) -> Option<PublisherProcess> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let id = Pid::from_u32(pid);
    let Ok(mut system) = System::new() else {
        return None;
    };
    let mut ids = vec![id];
    if let Ok(me) = sysinfo::get_current_pid() {
        ids.push(me);
    }
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&ids),
        true,
        ProcessRefreshKind::nothing()
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet),
    );
    let process = system.process(id)?;
    let want = current_user(&system)?;
    if process.user_id() != Some(&want) {
        return None;
    }
    let exe = process.exe()?;
    let ok = match program {
        Some(want) => WantedProgram::new(want).matches(exe),
        None => development_program(publisher, exe),
    };
    ok.then(|| PublisherProcess {
        pid,
        started: process.start_time(),
    })
}

/// Whether that same process, by pid and start time, still runs.
pub fn process_alive(seen: PublisherProcess) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let pid = Pid::from_u32(seen.pid);
    let Ok(mut system) = System::new() else {
        return false;
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system
        .process(pid)
        .is_some_and(|p| p.start_time() == seen.started)
}

#[cfg(test)]
mod seen_tests {
    use super::*;

    #[test]
    fn an_unreadable_process_list_is_neither_running_nor_not() {
        let process = PublisherProcess { pid: 1, started: 2 };
        assert_eq!(PublisherSeen::Running(process).running(), Some(true));
        assert_eq!(PublisherSeen::Absent.running(), Some(false));
        assert_eq!(PublisherSeen::Unknown.running(), None);
    }
}
