//! Which processes hold a file open, as the Windows Restart Manager knows them.
use std::io;
use std::num::NonZeroU32;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_MORE_DATA, WIN32_ERROR};
use windows::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
    RM_PROCESS_INFO,
};

use crate::{process_table, AdoptedIdentity, AdoptedSignal};

struct Session(u32);

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the handle came from RmStartSession and is ended once.
        let _ = unsafe { RmEndSession(self.0) };
    }
}

fn done(code: WIN32_ERROR) -> io::Result<()> {
    if code.0 == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code.0 as i32))
    }
}

/// The processes that hold `file` open now.
pub fn holders_of(file: &Path) -> io::Result<Vec<AdoptedIdentity>> {
    let mut handle = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: the handle and the key are writable, and the key has the size the call asks for.
    done(unsafe { RmStartSession(&mut handle, None, PWSTR(key.as_mut_ptr())) })?;
    let session = Session(handle);
    let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the one name ends with a zero and outlives the call.
    done(unsafe { RmRegisterResources(session.0, Some(&[PCWSTR(wide.as_ptr())]), None, None) })?;
    let mut found: Vec<RM_PROCESS_INFO> = Vec::new();
    // Each round asks with room for as many as the last one needed; processes come and go between two.
    for _ in 0..8 {
        let (mut needed, mut count, mut reasons) = (0, found.len() as u32, 0);
        let room = (!found.is_empty()).then_some(found.as_mut_ptr());
        // SAFETY: `count` is the length of the buffer, which is null when it is empty.
        let code = unsafe { RmGetList(session.0, &mut needed, &mut count, room, &mut reasons) };
        if code == ERROR_MORE_DATA {
            found = vec![RM_PROCESS_INFO::default(); needed as usize + 2];
            continue;
        }
        done(code)?;
        return found[..count as usize]
            .iter()
            .filter_map(|one| NonZeroU32::new(one.Process.dwProcessId))
            .filter_map(|pid| AdoptedIdentity::capture(pid).transpose())
            .collect();
    }
    Err(io::Error::other("the holders of the file keep changing"))
}

/// Ends the holders of `file` whose program is named `program` (without regard to case) and that were left behind: the
/// process that started them is gone. Waits up to `wait` for each and returns the ones that ended. A holder of another name,
/// or one that a living process started, is in use and left alone.
pub fn end_holders_of(file: &Path, program: &str, wait: Duration) -> io::Result<Vec<u32>> {
    let mut ended = Vec::new();
    let table = process_table()?;
    for holder in holders_of(file)? {
        let parent = table
            .iter()
            .find(|one| one.pid == holder.pid())
            .and_then(|one| NonZeroU32::new(one.parent_pid));
        if started_by_a_living_one(&holder, parent)? {
            continue;
        }
        let name = holder.exe().and_then(Path::file_name);
        if name.is_some_and(|name| name.eq_ignore_ascii_case(program)) {
            holder.signal(AdoptedSignal::Force)?;
            if holder.wait_confirmed_gone(wait)? {
                ended.push(holder.pid());
            }
        }
    }
    Ok(ended)
}

/// Windows keeps the number of a parent that has ended and may give it to a newer process, which then did not start this one.
fn started_by_a_living_one(
    holder: &AdoptedIdentity,
    parent: Option<NonZeroU32>,
) -> io::Result<bool> {
    let Some(parent) = parent.map(AdoptedIdentity::capture).transpose()?.flatten() else {
        return Ok(false);
    };
    Ok(parent.is_running()? && parent.start_time() <= holder.start_time())
}
