use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::os::windows::io::FromRawHandle;
use std::path::Path;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAGS, HLOCAL, LocalFree, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT,
    LogonUserW, LookupAccountSidW, PSID, SECURITY_ATTRIBUTES, SID_AND_ATTRIBUTES, SID_NAME_USE,
    SecurityImpersonation, SidTypeUser, TOKEN_ALL_ACCESS, TOKEN_ELEVATION, TOKEN_GROUPS,
    TOKEN_LINKED_TOKEN, TokenElevation, TokenGroups, TokenLinkedToken, TokenPrimary,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
    GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use crate::protocol::{OUTPUT_MAX, RUN_MAX_SECS};

pub struct Outcome {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub timed_out: bool,
}

pub enum RunError {
    WrongPassword,
    Refused(&'static str, String),
}

fn refused(code: &'static str, message: &str) -> RunError {
    RunError::Refused(code, message.to_string())
}

pub struct Owned(pub HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is a valid handle that this `Owned` alone owns, and it is closed
            // once, here, as the value is dropped.
            let closed = unsafe { CloseHandle(self.0) };
            if let Err(error) = closed {
                crate::service::log("warn", &format!("a handle did not close: {error}"));
            }
        }
    }
}

/// What the service stop handler needs to know about the run in progress.
struct Active {
    stopping: bool,
    /// The running program's job handle. It is listed only while its `Listed` lives, so the handle
    /// is open whenever it is read under the lock.
    job: Option<usize>,
    /// The phone whose command is claimed, until its program and everything it started has ended.
    phone: Option<String>,
    /// That phone was switched off: its program is ended, or never resumed.
    halted: bool,
    /// When each phone was last switched off; a command asked for up to then does not start.
    switched_off: BTreeMap<String, u64>,
}

/// The most phones whose switch-off is remembered.
const SWITCHED_OFF_MAX: usize = 256;

static ACTIVE: Mutex<Active> = Mutex::new(Active {
    stopping: false,
    job: None,
    phone: None,
    halted: false,
    switched_off: BTreeMap::new(),
});

/// Signalled when a claimed command has ended.
static ENDED: Condvar = Condvar::new();

/// Held only for a few statements, never across a wait, so `stop` cannot deadlock with a run.
fn active() -> MutexGuard<'static, Active> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

struct Listed;

impl Drop for Listed {
    fn drop(&mut self) {
        active().job = None;
    }
}

fn end_job(active: &Active) {
    if let Some(job) = active.job {
        // SAFETY: a listed job handle is open, and it stays listed while this lock is held.
        let ended = unsafe { TerminateJobObject(HANDLE(job as *mut c_void), 1) };
        if let Err(error) = ended {
            crate::service::log("warn", &format!("the job was not ended: {error}"));
        }
    }
}

/// A phone's command, from before it starts until it has ended.
pub struct Claim(());

impl Drop for Claim {
    fn drop(&mut self) {
        let mut active = active();
        active.phone = None;
        active.halted = false;
        drop(active);
        ENDED.notify_all();
    }
}

/// Names the phone whose command is about to run. `None` where that phone was switched off after it
/// asked. Call it while holding the run lock, and keep the result until the program has ended.
pub fn claim(phone: &str, asked_ms: u64) -> Option<Claim> {
    let mut active = active();
    if active
        .switched_off
        .get(phone)
        .is_some_and(|at| asked_ms <= *at)
    {
        return None;
    }
    active.phone = Some(phone.to_string());
    active.halted = false;
    Some(Claim(()))
}

/// Switches one phone's commands off: none asked for up to `now_ms` starts, and the running one is
/// ended with everything it started. `true` once none of it is left, `false` if some still is after
/// `limit`.
pub fn switch_off(phone: &str, now_ms: u64, limit: Duration) -> bool {
    let mut active = active();
    if active.switched_off.len() >= SWITCHED_OFF_MAX
        && !active.switched_off.contains_key(phone)
        && let Some(oldest) = active
            .switched_off
            .iter()
            .min_by_key(|(_, at)| **at)
            .map(|(phone, _)| phone.clone())
    {
        active.switched_off.remove(&oldest);
    }
    active.switched_off.insert(phone.to_string(), now_ms);
    if active.phone.as_deref() != Some(phone) {
        return true;
    }
    active.halted = true;
    end_job(&active);
    let (_active, waited) = ENDED
        .wait_timeout_while(active, limit, |active| active.halted)
        .unwrap_or_else(|e| e.into_inner());
    !waited.timed_out()
}

/// Returns once no process of the job is left: ending a job is not immediate, and the program may
/// have started others.
fn wait_empty(job: &Owned) {
    loop {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `job.0` is the job handle `job` owns, and `info` is the structure this class
        // fills, with its own size.
        let asked = unsafe {
            QueryInformationJobObject(
                Some(job.0),
                JobObjectBasicAccountingInformation,
                std::ptr::addr_of_mut!(info).cast::<c_void>(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                None,
            )
        };
        match asked {
            Ok(()) if info.ActiveProcesses > 0 => std::thread::sleep(Duration::from_millis(20)),
            Ok(()) => return,
            Err(error) => {
                crate::service::log("warn", &format!("the job could not be asked: {error}"));
                return;
            }
        }
    }
}

/// Lists the job for `stop` and `switch_off`. `None` once the service is stopping or the claiming
/// phone is switched off: the program must not be resumed.
/// Declare the result after `job`, so that it is dropped before the handle closes.
fn list_job(job: &Owned) -> Option<Listed> {
    let mut active = active();
    if active.stopping || active.halted {
        return None;
    }
    active.job = Some(job.0.0 as usize);
    Some(Listed)
}

/// The service is stopping: no program is resumed from now on, and the running one's job is ended.
/// This does not wait; the run waits for its process and then lets go of the pinned files.
pub fn stop() {
    let mut active = active();
    active.stopping = true;
    end_job(&active);
}

/// Whether `stop` has been called: from then on the service takes no new work.
pub fn stopping() -> bool {
    active().stopping
}

/// Ends a program that was never resumed, and returns only once it has ended, because the caller
/// then releases the pinned files. If it never ends, this never returns: the files stay held, later
/// runs are refused as busy and the service does not finish stopping. That is preferred to
/// releasing the files under a process that still exists.
fn end_suspended(process: &Owned) {
    let mut warned = false;
    loop {
        // SAFETY: `process.0` is the process handle `process` owns, open for both calls.
        let (ended, waited) = unsafe {
            (
                TerminateProcess(process.0, 1),
                WaitForSingleObject(process.0, 1_000),
            )
        };
        if waited == WAIT_OBJECT_0 {
            return;
        }
        if let Err(error) = ended
            && !warned
        {
            crate::service::log("warn", &format!("the program was not stopped: {error}"));
            warned = true;
        }
        // A wait that fails returns at once.
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn wipe_wide(buf: &mut [u16]) {
    for unit in buf.iter_mut() {
        // SAFETY: `unit` is a valid, aligned, exclusive `&mut u16` from the slice being wiped.
        unsafe { std::ptr::write_volatile(unit, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

pub fn owner_account(sid_text: &str) -> Option<(String, String)> {
    // SAFETY: `text` is a NUL-terminated wide string that outlives the call; `sid` is freed
    // once with `LocalFree` (it was allocated by `ConvertStringSidToSidW`); the name and
    // domain buffers are sized from the first call's reported lengths and outlive the second.
    unsafe {
        let text = wide(sid_text);
        let mut sid = PSID::default();
        ConvertStringSidToSidW(PCWSTR(text.as_ptr()), &mut sid).ok()?;
        let (mut name_len, mut domain_len) = (0u32, 0u32);
        let mut kind = SID_NAME_USE::default();
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            None,
            &mut name_len,
            None,
            &mut domain_len,
            &mut kind,
        )
        .unwrap_or_default();
        let mut name = vec![0u16; name_len.max(1) as usize];
        let mut domain = vec![0u16; domain_len.max(1) as usize];
        let found = LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )
        .is_ok();
        let _ = LocalFree(Some(HLOCAL(sid.0)));
        (found && kind == SidTypeUser).then(|| {
            (
                String::from_utf16_lossy(&name[..name_len as usize]),
                String::from_utf16_lossy(&domain[..domain_len as usize]),
            )
        })
    }
}

fn map_logon(error: windows::core::Error) -> RunError {
    match (error.code().0 as u32) & 0xFFFF {
        1326 => RunError::WrongPassword,
        1327 => refused(
            "account_restricted",
            "Windows will not log this account on with that password (a blank password, or a sign-in restriction); nothing ran",
        ),
        1328 | 1329 => refused(
            "account_restricted",
            "Windows does not allow this account to sign in now; nothing ran",
        ),
        1330 | 1907 => refused(
            "password_expired",
            "the Windows password has expired; change it on this computer, then approve again; nothing ran",
        ),
        1331 => refused(
            "account_disabled",
            "the Windows account is disabled; nothing ran",
        ),
        1909 => refused(
            "account_locked",
            "the Windows account is locked out after wrong passwords; wait or unlock it on this computer; nothing ran",
        ),
        1385 => refused(
            "logon_not_granted",
            "Windows does not let this account sign in here; nothing ran",
        ),
        _ => refused(
            "logon_failed",
            "Windows could not check the password; nothing ran",
        ),
    }
}

pub fn elevated_token(user: &str, domain: &str, password: &mut [u16]) -> Result<Owned, RunError> {
    // SAFETY: `user_w` and `domain_w` are NUL-terminated wide strings and `password` is the
    // caller's NUL-terminated wide buffer, all alive for the calls; every out-pointer is a
    // local that outlives its call; each handle taken is wrapped in `Owned` so it is closed once.
    unsafe {
        let (user_w, domain_w) = (wide(user), wide(domain));
        let mut logon = HANDLE::default();
        let logged = LogonUserW(
            PCWSTR(user_w.as_ptr()),
            PCWSTR(domain_w.as_ptr()),
            PCWSTR(password.as_ptr()),
            LOGON32_LOGON_INTERACTIVE,
            LOGON32_PROVIDER_DEFAULT,
            &mut logon,
        );
        wipe_wide(password);
        if let Err(error) = logged {
            return Err(map_logon(error));
        }
        let logon = Owned(logon);

        let mut linked = TOKEN_LINKED_TOKEN::default();
        let mut returned = 0u32;
        let has_link = GetTokenInformation(
            logon.0,
            TokenLinkedToken,
            Some(std::ptr::addr_of_mut!(linked).cast::<c_void>()),
            size_of::<TOKEN_LINKED_TOKEN>() as u32,
            &mut returned,
        )
        .is_ok();
        let source = if has_link {
            Owned(linked.LinkedToken)
        } else {
            logon
        };

        let mut primary = HANDLE::default();
        DuplicateTokenEx(
            source.0,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary,
        )
        .map_err(|_| {
            refused(
                "token_failed",
                "could not take the administrator's token; nothing ran",
            )
        })?;
        let primary = Owned(primary);

        let mut elevation = TOKEN_ELEVATION::default();
        let elevated = GetTokenInformation(
            primary.0,
            TokenElevation,
            Some(std::ptr::addr_of_mut!(elevation).cast::<c_void>()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok()
            && elevation.TokenIsElevated != 0;
        if !elevated || !in_administrators(&primary) {
            return Err(refused(
                "not_admin",
                "this Windows account is not an administrator here; nothing ran",
            ));
        }
        Ok(primary)
    }
}

fn in_administrators(token: &Owned) -> bool {
    // SAFETY: `token.0` is a valid token handle owned by `token`; the buffer is sized from the
    // length `GetTokenInformation` reported and is 8-aligned, so the `TOKEN_GROUPS` read and the
    // `GroupCount` entries after it are inside it, and the buffer outlives every pointer taken.
    unsafe {
        let mut needed = 0u32;
        GetTokenInformation(token.0, TokenGroups, None, 0, &mut needed).unwrap_or_default();
        if needed == 0 {
            return false;
        }
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        if GetTokenInformation(
            token.0,
            TokenGroups,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            needed,
            &mut needed,
        )
        .is_err()
        {
            return false;
        }
        let groups = buffer.as_ptr().cast::<TOKEN_GROUPS>();
        let first: *const SID_AND_ATTRIBUTES = std::ptr::addr_of!((*groups).Groups).cast();
        (0..(*groups).GroupCount as usize).any(|i| {
            let group = &*first.add(i);
            group.Attributes & 0x4 != 0
                && crate::policy::sid_string(group.Sid).as_deref() == Some("S-1-5-32-544")
        })
    }
}

fn drain(mut pipe: File) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut cut = false;
    let mut chunk = [0u8; 8192];
    while let Ok(n) = pipe.read(&mut chunk) {
        if n == 0 {
            break;
        }
        let room = OUTPUT_MAX.saturating_sub(kept.len());
        cut |= n > room;
        kept.extend_from_slice(&chunk[..n.min(room)]);
    }
    (kept, cut)
}

fn scrub(buf: &mut Vec<u8>, secret: &[u8]) {
    const HIDDEN: &[u8] = b"[hidden]";
    if secret.is_empty() {
        return;
    }
    let mut from = 0;
    while let Some(at) = buf
        .get(from..)
        .and_then(|rest| rest.windows(secret.len()).position(|w| w == secret))
    {
        let start = from + at;
        buf.splice(start..start + secret.len(), HIDDEN.iter().copied());
        from = start + HIDDEN.len();
    }
}

pub fn execute(
    token: &Owned,
    program: &str,
    cmdline: &str,
    cwd: &str,
    env: &[u16],
    secret: &[u8],
) -> Result<Outcome, RunError> {
    let failed = |message: &str| refused("spawn_failed", message);
    // SAFETY: every handle created here is wrapped in `Owned` (closed once) or handed to a `File`
    // that then owns it; the wide strings, environment block and structs passed to Windows are
    // locals that outlive their calls (`env` is the caller's NUL-terminated block); the child
    // process gets only the three standard handles; the job and process handles stay valid until
    // this function returns.
    unsafe {
        let inheritable = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        let (mut out_r, mut out_w) = (HANDLE::default(), HANDLE::default());
        let (mut err_r, mut err_w) = (HANDLE::default(), HANDLE::default());
        CreatePipe(&mut out_r, &mut out_w, Some(&inheritable), 0)
            .map_err(|_| failed("could not create the output pipe"))?;
        let (out_r, out_w) = (Owned(out_r), Owned(out_w));
        CreatePipe(&mut err_r, &mut err_w, Some(&inheritable), 0)
            .map_err(|_| failed("could not create the output pipe"))?;
        let (err_r, err_w) = (Owned(err_r), Owned(err_w));
        for end in [&out_r, &err_r] {
            windows::Win32::Foundation::SetHandleInformation(end.0, 1, HANDLE_FLAGS(0))
                .map_err(|_| failed("could not keep the output pipe from the program"))?;
        }
        let nul = wide("NUL");
        let stdin = Owned(
            CreateFileW(
                PCWSTR(nul.as_ptr()),
                0x8000_0000,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                Some(&inheritable),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .map_err(|_| failed("could not open the NUL device"))?,
        );

        let job = Owned(
            CreateJobObjectW(None, PCWSTR::null())
                .map_err(|_| failed("could not create the job"))?,
        );
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            std::ptr::addr_of!(limits).cast::<c_void>(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .map_err(|_| failed("could not limit the job"))?;

        let mut desktop = wide(r"winsta0\default");
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: stdin.0,
            hStdOutput: out_w.0,
            hStdError: err_w.0,
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        let program_w = wide(program);
        let cwd_w = wide(cwd);
        let mut line = wide(cmdline);
        CreateProcessAsUserW(
            Some(token.0),
            PCWSTR(program_w.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            Some(env.as_ptr().cast::<c_void>()),
            PCWSTR(cwd_w.as_ptr()),
            &startup,
            &mut info,
        )
        .map_err(|_| failed("Windows would not start the program"))?;
        let process = Owned(info.hProcess);
        let thread = Owned(info.hThread);
        if AssignProcessToJobObject(job.0, process.0).is_err() {
            end_suspended(&process);
            return Err(failed("could not put the program in its job"));
        }
        let Some(_listed) = list_job(&job) else {
            end_suspended(&process);
            return Err(if stopping() {
                failed("the service is stopping; nothing ran")
            } else {
                refused(
                    "revoked",
                    "administrator access was switched off; nothing ran",
                )
            });
        };
        // ResumeThread returns u32::MAX when the thread did not resume.
        if ResumeThread(thread.0) == u32::MAX {
            end_suspended(&process);
            return Err(failed("Windows would not start the program"));
        }
        drop(out_w);
        drop(err_w);
        drop(stdin);

        let (out_file, err_file) = (
            File::from_raw_handle(out_r.0.0),
            File::from_raw_handle(err_r.0.0),
        );
        std::mem::forget(out_r);
        std::mem::forget(err_r);
        let out_reader = std::thread::spawn(move || drain(out_file));
        let err_reader = std::thread::spawn(move || drain(err_file));

        let waited = WaitForSingleObject(
            process.0,
            Duration::from_secs(RUN_MAX_SECS).as_millis() as u32,
        );
        let timed_out = waited != WAIT_OBJECT_0;
        let mut code = 0u32;
        if !timed_out && let Err(error) = GetExitCodeProcess(process.0, &mut code) {
            crate::service::log("warn", &format!("the exit code was unreadable: {error}"));
        }
        if let Err(error) = TerminateJobObject(job.0, 1) {
            crate::service::log("warn", &format!("the job was not ended: {error}"));
            // The program is ended directly, so the wait below cannot hang on it.
            let _ = TerminateProcess(process.0, 1);
        }
        // Ending a job is not immediate. Return only once the process is gone: the caller releases
        // the pinned files when this function returns.
        WaitForSingleObject(process.0, INFINITE);
        wait_empty(&job);
        let halted = active().halted;
        let (mut stdout, cut_out) = out_reader.join().unwrap_or_default();
        let (mut stderr, cut_err) = err_reader.join().unwrap_or_default();
        scrub(&mut stdout, secret);
        scrub(&mut stderr, secret);
        if halted {
            return Err(refused(
                "revoked",
                "administrator access was switched off while the command ran; it was ended, and what it had done by then stays done",
            ));
        }
        Ok(Outcome {
            exit_code: (!timed_out).then_some(code as i32),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            truncated: cut_out || cut_err,
            timed_out,
        })
    }
}

pub fn temp_dir(data: &Path) -> std::path::PathBuf {
    let temp = data.join("tmp");
    if let Err(error) = std::fs::create_dir_all(&temp) {
        crate::service::log("warn", &format!("the temp folder was not made: {error}"));
    }
    temp
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This process's own token: enough to start a program the way the service does.
    fn own_token() -> Owned {
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token = HANDLE::default();
        // SAFETY: the pseudo handle of this process is always valid, and `token` is a local.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token) }.unwrap();
        Owned(token)
    }

    #[test]
    fn switching_a_phone_off_ends_its_command_and_what_that_started() {
        let claim = claim("dev_on", 10).unwrap();
        let runner = std::thread::spawn(move || {
            let _claim = claim;
            let root = std::env::var("SystemRoot").unwrap();
            let cmd = format!(r"{root}\System32\cmd.exe");
            // `ping` is a second process, holding the output pipe for two minutes.
            let line = format!("\"{cmd}\" /d /c ping -n 120 127.0.0.1");
            let env = crate::policy::environment(&std::env::temp_dir());
            execute(&own_token(), &cmd, &line, &root, &env, b"unused")
        });
        let started = std::time::Instant::now();
        while active().job.is_none() && !runner.is_finished() {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the command did not start"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // Whether this account may start a program under its own token, and the program may run
        // there, is the machine's: where it cannot, there is nothing to switch off.
        if runner.is_finished() {
            let outcome = runner.join().unwrap();
            assert!(!matches!(&outcome, Ok(done) if done.exit_code == Some(0)));
            eprintln!("not run: this machine does not keep the program running");
            return;
        }
        assert!(switch_off("dev_on", 20, Duration::from_secs(20)));
        assert!(matches!(
            runner.join().unwrap(),
            Err(RunError::Refused("revoked", _))
        ));
        assert!(started.elapsed() < Duration::from_secs(60));
        // What was asked for before the switch-off never starts; a later one and other phones do.
        assert!(super::claim("dev_on", 15).is_none());
        drop(super::claim("dev_on", 21).unwrap());
        drop(super::claim("dev_other", 5).unwrap());
    }

    fn logon_failure(code: u32) -> windows::core::Error {
        windows::core::Error::from(windows::core::HRESULT::from_win32(code))
    }

    /// The refusal code for a logon failure, or `None` when it is a wrong password.
    fn mapped(code: u32) -> Option<&'static str> {
        match map_logon(logon_failure(code)) {
            RunError::Refused(code, _) => Some(code),
            RunError::WrongPassword => None,
        }
    }

    #[test]
    fn a_wrong_password_is_told_apart_from_a_refused_logon() {
        assert!(matches!(
            map_logon(logon_failure(1326)),
            RunError::WrongPassword
        ));
        assert_eq!(mapped(1327), Some("account_restricted"));
    }

    #[test]
    fn each_logon_failure_maps_to_its_own_refusal_code() {
        assert_eq!(mapped(1909), Some("account_locked"));
        assert_eq!(mapped(1331), Some("account_disabled"));
        assert_eq!(mapped(1330), Some("password_expired"));
        assert_eq!(mapped(1907), Some("password_expired"));
        assert_eq!(mapped(1385), Some("logon_not_granted"));
        assert_eq!(mapped(1328), Some("account_restricted"));
        assert_eq!(mapped(5), Some("logon_failed"));
    }

    #[test]
    fn owner_account_refuses_text_that_is_not_a_sid_and_groups_that_are_not_users() {
        assert_eq!(owner_account("not a sid"), None);
        assert_eq!(owner_account(""), None);
        // Administrators is an alias (a group), not a user account.
        assert_eq!(owner_account("S-1-5-32-544"), None);
    }

    #[test]
    fn wide_is_nul_terminated_utf16() {
        assert_eq!(wide("a\u{e9}"), vec![0x61u16, 0xE9, 0]);
    }

    #[test]
    fn wipe_wide_zeroes_every_unit_of_the_password_buffer() {
        let mut units = wide("secret");
        wipe_wide(&mut units);
        assert_eq!(units, vec![0u16; 7]);
    }

    #[test]
    fn scrub_hides_every_copy_of_the_secret_in_output() {
        let mut out = b"pw and pw".to_vec();
        scrub(&mut out, b"pw");
        assert_eq!(out, b"[hidden] and [hidden]".to_vec());
        let mut joined = b"pwpw".to_vec();
        scrub(&mut joined, b"pw");
        assert_eq!(joined, b"[hidden][hidden]".to_vec());
    }

    #[test]
    fn scrub_leaves_output_alone_without_a_secret_or_a_match() {
        let mut out = b"plain output".to_vec();
        scrub(&mut out, b"");
        assert_eq!(out, b"plain output".to_vec());
        scrub(&mut out, b"absent");
        assert_eq!(out, b"plain output".to_vec());
    }

    #[test]
    fn scrub_does_not_rescan_its_own_replacement() {
        let mut out = b"hid".to_vec();
        scrub(&mut out, b"hid");
        assert_eq!(out, b"[hidden]".to_vec());
        let mut partial = b"ppp".to_vec();
        scrub(&mut partial, b"pp");
        assert_eq!(partial, b"[hidden]p".to_vec());
    }
}
