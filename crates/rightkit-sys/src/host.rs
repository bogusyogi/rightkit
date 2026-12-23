#[cfg(unix)]
pub fn hostname() -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: `gethostname` writes at most `len` bytes into the buffer we own, which outlives the call.
    let status = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if status != 0 {
        return None;
    }
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    let name = String::from_utf8_lossy(buffer.get(..end).unwrap_or(&[]))
        .trim()
        .to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(unix)]
pub fn effective_uid() -> u32 {
    // SAFETY: `geteuid` takes no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
#[derive(Debug)]
pub struct OtherThreads(pub Option<i32>);

#[cfg(target_os = "macos")]
fn thread_count() -> Option<i32> {
    let size = i32::try_from(std::mem::size_of::<libc::proc_taskinfo>()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    // SAFETY: `info` is a writable buffer of `size` bytes that outlives the call, and PROC_PIDTASKINFO
    // writes at most one proc_taskinfo for this process's own pid into it.
    let written = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: `info` started zeroed, every field of proc_taskinfo is an integer, and the call above
    // filled all `size` bytes.
    Some(unsafe { info.assume_init() }.pti_threadnum)
}

#[cfg(target_os = "linux")]
fn thread_count() -> Option<i32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("Threads:"))
        .and_then(|count| count.trim().parse().ok())
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn thread_count() -> Option<i32> {
    None
}

#[cfg(unix)]
pub fn remove_var(name: &str) -> Result<(), OtherThreads> {
    let threads = thread_count();
    if threads != Some(1) {
        return Err(OtherThreads(threads));
    }
    // SAFETY: the process has exactly one thread, the one making this call, so no other thread can
    // read or write the environment while it runs, and none can start before it returns because
    // only this thread could start one.
    unsafe { std::env::remove_var(name) };
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::{OtherThreads, effective_uid, hostname, remove_var};
    use std::process::Command;
    use std::sync::mpsc;

    fn command_stdout(program: &str, args: &[&str]) -> String {
        let output = Command::new(program)
            .args(args)
            .output()
            .unwrap_or_else(|error| panic!("{program} did not start: {error}"));
        assert!(
            output.status.success(),
            "{program} exited with {}",
            output.status
        );
        String::from_utf8(output.stdout).expect("command output is UTF-8")
    }

    #[test]
    fn hostname_is_the_name_the_hostname_command_prints() {
        let name = hostname().expect("gethostname succeeds");
        assert!(!name.is_empty());
        assert_eq!(name, command_stdout("hostname", &[]).trim());
    }

    #[test]
    fn effective_uid_is_the_uid_that_id_reports_for_this_process() {
        let reported: u32 = command_stdout("id", &["-u"])
            .trim()
            .parse()
            .expect("id -u prints a number");
        assert_eq!(effective_uid(), reported);
    }

    #[test]
    fn remove_var_refuses_and_keeps_the_variable_while_another_thread_runs() {
        // One name, used by this test alone.
        const NAME: &str = "RIGHTKIT_SYS_F10_REMOVE_REFUSED";
        // SAFETY: only this test sets or removes NAME, and no other test reads it.
        unsafe { std::env::set_var(NAME, "kept") };
        let (release, parked) = mpsc::channel::<()>();
        let other = std::thread::spawn(move || {
            let _ = parked.recv();
        });
        let outcome = remove_var(NAME);
        drop(release);
        other.join().expect("helper thread finishes");
        let threads = match outcome {
            Err(OtherThreads(Some(count))) => count,
            Err(OtherThreads(None)) => panic!("this platform cannot count threads"),
            Ok(()) => panic!("remove_var removed the variable while another thread ran"),
        };
        assert!(threads >= 2, "the count was {threads}");
        assert_eq!(std::env::var(NAME).as_deref(), Ok("kept"));
        // SAFETY: as above; this removes the variable this test set.
        unsafe { std::env::remove_var(NAME) };
    }
}
