//! Tests only (diagnostic): why git in the container says it cannot read its working directory.
//!
//! The test process prints what it holds and each folder's ACL, then runs this same test program
//! inside the same container to try each folder. Every line starts with `cwd-probe|`.
use super::*;
use crate::{ResourceAuthority, Sandbox};
use std::io::Write as _;
use std::os::windows::ffi::OsStringExt as _;
use std::sync::atomic::AtomicUsize;

const SAID: &[u8] = b"Unable to read current working directory";
/// Set for the run inside the container: the folders to try.
const ASKED: &str = "RIGHTKIT_SANDBOX_CWD_PROBE";
const REPORTS: usize = 3;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLongPathNameW(short: *const u16, long: *mut u16, len: u32) -> u32;
    fn GetCurrentDirectoryW(len: u32, buffer: *mut u16) -> u32;
}

/// Reports when `stderr` holds git's complaint. Call while the launch's leases are still held.
pub(crate) fn when_refused(policy: &SandboxPolicy, folder: &Path, stderr: &[u8]) {
    static SEEN: AtomicUsize = AtomicUsize::new(0);
    if !stderr.windows(SAID.len()).any(|part| part == SAID)
        || SEEN.fetch_add(1, Ordering::Relaxed) >= REPORTS
    {
        return;
    }
    let text: String = report(policy, folder)
        .lines()
        .map(|line| format!("cwd-probe| {line}\n"))
        .collect();
    // Not `eprintln!`: the test harness holds that back, and the job log keeps only its end.
    let _ = std::io::stderr().write_all(text.as_bytes());
}

fn report(policy: &SandboxPolicy, folder: &Path) -> String {
    let physical = std::fs::canonicalize(folder)
        .map(|path| plain_path(&path))
        .unwrap_or_else(|_| folder.to_path_buf());
    // As `ensure_alias_at` names it; the child's working directory is under this junction.
    let alias = alias_root().join(format!("ws-{:016x}", fnv1a(&lexical_path_key(&physical))));
    let mut text = format!(
        "==== git could not read its folder {}\nalias {}\n",
        folder.display(),
        alias.display()
    );

    // What was held while git ran, read before the launch below takes leases of its own.
    text.push_str("-- live ancestor leases of this test process\n");
    for line in ancestors::live_entries() {
        text.push_str(&line);
        text.push('\n');
    }
    text.push_str("-- live grant leases of this test process\n");
    for (key, entry) in lease_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
    {
        text.push_str(&format!(
            "{key} count={} writable={}\n",
            entry.count, entry.writable
        ));
    }

    text.push_str("-- ACLs, read from outside the container\n");
    for path in physical.ancestors() {
        text.push_str(&icacls(path, false));
    }
    for path in alias.ancestors() {
        text.push_str(&icacls(path, false));
    }
    text.push_str("the junction itself:\n");
    text.push_str(&icacls(&alias, true));

    text.push_str("-- from inside the container\n");
    match inside(policy, folder, &physical) {
        Ok(said) => text.push_str(&said),
        Err(error) => text.push_str(&format!("the run inside did not happen: {error}\n")),
    }
    text.push_str("==== end\n");
    text
}

fn icacls(path: &Path, link: bool) -> String {
    let mut command = rightkit_child_process::command_std("icacls");
    command.arg(path);
    if link {
        command.arg("/L");
    }
    match command.output() {
        Ok(done) => format!(
            "{}{}",
            String::from_utf8_lossy(&done.stdout),
            String::from_utf8_lossy(&done.stderr)
        ),
        Err(error) => format!("icacls {}: {error}\n", path.display()),
    }
}

/// Runs [`inside_the_container`] in the container of `policy`, which is the failed launch's: the
/// name follows from the grants.
fn inside(policy: &SandboxPolicy, folder: &Path, physical: &Path) -> Result<String, String> {
    let profile = AppContainerProfile::for_policy(policy).map_err(|e| e.to_string())?;
    let mut text = format!(
        "container {} {}\nancestors it could not lease: {:?}\n",
        profile.name(),
        profile.sid_string(),
        profile.git_ceilings()
    );
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let module = module_path!()
        .split_once("::")
        .map_or(module_path!(), |(_, rest)| rest);
    let test = format!("{module}::inside_the_container");
    let folders = std::env::join_paths(physical.ancestors()).map_err(|e| e.to_string())?;
    let command = SandboxCommand::new(program)
        .args([test.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .cwd(folder)
        .env(ASKED, folders.to_string_lossy().into_owned());
    let done = Sandbox::new(ResourceAuthority::unlimited())
        .spawn_in_profile(&profile, command, &policy.env)
        .map_err(|e| e.to_string())?
        .wait_with_output(Duration::from_secs(60))
        .map_err(|e| e.to_string())?;
    text.push_str(&format!(
        "status {:?} timed_out {}\n{}{}",
        done.status,
        done.timed_out,
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    ));
    Ok(text)
}

/// The half that runs in the container. Does nothing in an ordinary test run.
#[test]
fn inside_the_container() {
    let Some(asked) = std::env::var_os(ASKED) else {
        return;
    };
    let mut folders: Vec<PathBuf> = std::env::split_paths(&asked).collect();
    // The working directory as the child was given it (the junction), and its own ancestors.
    let mut buffer = vec![0u16; 1024];
    // SAFETY: the buffer has the length passed.
    let len = unsafe { GetCurrentDirectoryW(buffer.len() as u32, buffer.as_mut_ptr()) };
    match text_of(len, &buffer) {
        Ok(cwd) => {
            println!("GetCurrentDirectoryW: {cwd}");
            folders.extend(Path::new(&cwd).ancestors().map(Path::to_path_buf));
        }
        Err(error) => println!("GetCurrentDirectoryW: {error}"),
    }
    for folder in &folders {
        println!("{}", folder.display());
        tried(folder);
    }
}

/// Which access opens `folder` from here, and what each way of naming it answers.
fn tried(folder: &Path) {
    const ACCESSES: [(&str, u32); 6] = [
        ("none(git getcwd)", 0),
        ("read-attributes", 0x80),
        ("traverse", 0x20),
        ("list", 0x1),
        ("generic-read", GENERIC_READ),
        ("ancestor-lease", 0x0010_0081),
    ];
    let name = wide(folder);
    let open = |access: u32| {
        // SAFETY: a NUL-terminated name that outlives the call.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                access,
                7,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE {
            Err(io::Error::last_os_error())
        } else {
            Ok(handle)
        }
    };
    for (what, access) in ACCESSES {
        match open(access) {
            Ok(handle) => {
                // SAFETY: opened above, closed once.
                unsafe { CloseHandle(handle) };
                println!("  open {what} {access:#010x}: ok");
            }
            Err(error) => println!("  open {what} {access:#010x}: {error}"),
        }
    }
    let mut buffer = vec![0u16; 1024];
    if let Ok(handle) = open(0) {
        // VOLUME_NAME_DOS | FILE_NAME_NORMALIZED is what git asks; the others say which part of
        // that answer is refused.
        for (what, flags) in [
            ("dos normalized(git)", 0),
            ("dos opened", 0x8),
            ("nt normalized", 0x2),
            ("no volume normalized", 0x4),
        ] {
            // SAFETY: a live handle and the buffer's own length.
            let len = unsafe {
                ancestors::GetFinalPathNameByHandleW(
                    handle,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    flags,
                )
            };
            match text_of(len, &buffer) {
                Ok(path) => println!("  final path, {what}: {path}"),
                Err(error) => println!("  final path, {what}: {error}"),
            }
        }
        // SAFETY: opened above, closed once.
        unsafe { CloseHandle(handle) };
    }
    // git's fallback when the open above fails.
    // SAFETY: a NUL-terminated name and the buffer's own length.
    let len = unsafe { GetLongPathNameW(name.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
    match text_of(len, &buffer) {
        Ok(path) => println!("  long path: {path}"),
        Err(error) => println!("  long path: {error}"),
    }
}

/// What a call that fills a buffer and returns the length left there. Call it right after.
fn text_of(len: u32, buffer: &[u16]) -> io::Result<String> {
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    match buffer.get(..len as usize) {
        Some(units) => Ok(OsString::from_wide(units).to_string_lossy().into_owned()),
        None => Err(io::Error::other(format!("needs {len} units"))),
    }
}
