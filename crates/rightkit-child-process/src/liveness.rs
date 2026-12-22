//! Whether a pid names a running process, without shelling out to `kill -0` or `tasklist`
//! (rightkit#1849).

/// The answer of [`pid_liveness`].
///
/// `Unknown` is deliberately distinct from `Alive`: permission and query failures do not prove
/// either state, so never turn them into a deletion decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PidLiveness {
    Alive,
    Dead,
    Unknown,
}

/// Probes `pid` without treating a failed probe as proof of death. Pid 0 is `Unknown`.
///
/// A pid is only a number: `Alive` may be a later process that reused it, and on Unix an
/// exited child that nobody has reaped yet is still `Alive`.
///
/// * Unix: `kill(pid, 0)`. `ESRCH` is `Dead`; a process that may not be signalled is `Unknown`.
/// * Windows: the exit code of the process. When the pid cannot be opened as an invalid
///   parameter, it is `Dead` only if a complete process snapshot does not list it.
/// * Other platforms: `Unknown`.
pub fn pid_liveness(pid: u32) -> PidLiveness {
    if pid == 0 {
        return PidLiveness::Unknown;
    }
    probe(pid)
}

#[cfg(unix)]
fn probe(pid: u32) -> PidLiveness {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return PidLiveness::Unknown;
    };
    // SAFETY: signal 0 performs only the existence and permission check, and `pid` is positive.
    if unsafe { libc::kill(pid, 0) } == 0 {
        PidLiveness::Alive
    } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        PidLiveness::Dead
    } else {
        PidLiveness::Unknown
    }
}

#[cfg(windows)]
fn probe(pid: u32) -> PidLiveness {
    use windows::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: OpenProcess takes plain values and returns a new handle.
    let handle = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(handle) => handle,
        Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => {
            return absent_from_snapshot(pid);
        }
        Err(_) => return PidLiveness::Unknown,
    };
    let mut code = 0u32;
    // SAFETY: the handle is open for query and `code` outlives the call.
    let read = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: the handle came from the successful open above and is closed once.
    let _ = unsafe { CloseHandle(handle) };
    match read {
        Ok(()) if code == STILL_ACTIVE => PidLiveness::Alive,
        Ok(()) => PidLiveness::Dead,
        Err(_) => PidLiveness::Unknown,
    }
}

/// `Dead` only after a snapshot walked to its end did not list `pid`.
#[cfg(windows)]
fn absent_from_snapshot(pid: u32) -> PidLiveness {
    use windows::Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
    };
    // SAFETY: a snapshot request takes plain values.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return PidLiveness::Unknown;
    };
    // SAFETY: PROCESSENTRY32W is plain data; dwSize is set below as the API requires.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: the snapshot is open and `entry` is a valid, sized entry.
    let mut step = unsafe { Process32FirstW(snapshot, &mut entry) };
    let answer = loop {
        match step {
            Ok(()) if entry.th32ProcessID == pid => break PidLiveness::Unknown,
            // SAFETY: as above.
            Ok(()) => step = unsafe { Process32NextW(snapshot, &mut entry) },
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => {
                break PidLiveness::Dead;
            }
            Err(_) => break PidLiveness::Unknown,
        }
    };
    // SAFETY: the snapshot handle is closed once.
    let _ = unsafe { CloseHandle(snapshot) };
    answer
}

#[cfg(not(any(unix, windows)))]
fn probe(_pid: u32) -> PidLiveness {
    PidLiveness::Unknown
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::{pid_liveness, PidLiveness};

    #[test]
    fn this_process_is_alive_and_pid_zero_is_unknown() {
        assert_eq!(pid_liveness(std::process::id()), PidLiveness::Alive);
        assert_eq!(pid_liveness(0), PidLiveness::Unknown);
    }
}
