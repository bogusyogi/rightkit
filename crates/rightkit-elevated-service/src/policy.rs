use std::ffi::c_void;
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf};

use rightkit_fs::digest::{Sha256Hasher, sha256_reader};
use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetTokenInformation,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, RevertToSelf,
    SECURITY_IMPERSONATION_LEVEL, SecurityImpersonation, TOKEN_QUERY, TokenImpersonationLevel,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFileInformationByHandle,
    GetFinalPathNameByHandleW, VOLUME_NAME_DOS, VOLUME_NAME_GUID,
};
use windows::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
use windows::core::{PCWSTR, PWSTR};

use crate::config;

pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse(code: &'static str, message: &str) -> Refusal {
    Refusal {
        code,
        message: message.to_string(),
    }
}

pub struct Resolved {
    pub argv: Vec<String>,
    pub cwd: String,
    pub program_id: String,
    /// The working folder, the program and every pinned file, open without write or delete sharing. Keep it until
    /// the process has ended: while it lives nobody can change, delete or rename them.
    pub held: Vec<File>,
}

const TRUSTED: [&str; 4] = [
    "S-1-5-18",
    "S-1-5-32-544",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
    "S-1-3-0",
];

const STRICT: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x4000_0000 | 0x1000_0000;
const LOOSE: u32 = 0x40 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x1000_0000;

const ACE_ALLOWED: u8 = 0;
const ACE_ALLOWED_OBJECT: u8 = 5;
const ACE_ALLOWED_CALLBACK: u8 = 9;
const ACE_ALLOWED_CALLBACK_OBJECT: u8 = 11;
const ACE_INHERIT_ONLY: u8 = 0x08;
const ATTR_REPARSE_POINT: u32 = 0x400;

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

pub fn sid_string(sid: PSID) -> Option<String> {
    // SAFETY: `sid` is a valid SID the caller holds (it points into a live ACE, descriptor or
    // allocation); `text` is allocated by Windows, read as a wide string, and freed once.
    unsafe {
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut text).ok()?;
        let out = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        out
    }
}

fn writable_by_others(path: &Path, mask: u32) -> bool {
    // SAFETY: `name` is a NUL-terminated wide string alive for the call; on success Windows
    // sets `owner` and `dacl` to point into `descriptor`, which is freed once, after the last
    // read of them; each ACE pointer comes from `GetAce` on that DACL for an index below its
    // `AceCount`, and is read only as the header and, for a plain allow ACE, the allow layout.
    unsafe {
        let name = wide(path);
        let mut owner = PSID::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let status = GetNamedSecurityInfoW(
            PCWSTR(name.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            &mut descriptor,
        );
        if status.0 != 0 {
            return true;
        }
        let unsafe_found = 'check: {
            if dacl.is_null() || !sid_string(owner).is_some_and(|s| TRUSTED.contains(&s.as_str())) {
                break 'check true;
            }
            for index in 0..u32::from((*dacl).AceCount) {
                let mut ace: *mut c_void = std::ptr::null_mut();
                if GetAce(dacl, index, &mut ace).is_err() || ace.is_null() {
                    break 'check true;
                }
                let header = &*(ace as *const ACE_HEADER);
                match header.AceType {
                    ACE_ALLOWED => {}
                    ACE_ALLOWED_OBJECT | ACE_ALLOWED_CALLBACK | ACE_ALLOWED_CALLBACK_OBJECT => {
                        break 'check true;
                    }
                    _ => continue,
                }
                if header.AceFlags & ACE_INHERIT_ONLY != 0 {
                    continue;
                }
                let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
                let sid = PSID(std::ptr::addr_of!(allowed.SidStart) as *mut c_void);
                let trusted = sid_string(sid).is_some_and(|s| TRUSTED.contains(&s.as_str()));
                if !trusted && allowed.Mask & mask != 0 {
                    break 'check true;
                }
            }
            false
        };
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        unsafe_found
    }
}

pub fn plain(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    let rest = text.strip_prefix(r"\\?\").unwrap_or(text);
    let bytes = rest.as_bytes();
    let drive =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    drive.then(|| PathBuf::from(rest))
}

pub fn locked_down(path: &Path, is_dir: bool) -> bool {
    let strict_parent = (!is_dir).then(|| path.parent()).flatten();
    path.ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .all(|p| {
            let strict = p == path || Some(p) == strict_parent;
            let reparse = std::fs::symlink_metadata(p)
                .map(|m| m.file_attributes() & ATTR_REPARSE_POINT != 0)
                .unwrap_or(true);
            !reparse && !writable_by_others(p, if strict { STRICT } else { LOOSE })
        })
}

pub fn file_id(path: &Path) -> Option<String> {
    handle_id(&File::open(path).ok()?)
}

fn handle_id(file: &File) -> Option<String> {
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    object_id(file)
}

/// The volume and file numbers of what `file` is open on, a folder included.
fn object_id(file: &File) -> Option<String> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle belongs to `file`, which is open for the whole call; `info` is a local.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info).ok()? };
    Some(format!(
        "{:08x}:{:08x}{:08x}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

fn text_ok(text: &str) -> bool {
    !text.chars().any(|c| {
        (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    })
}

fn system_root() -> PathBuf {
    PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()))
}

const LAUNCHERS: [&str; 56] = [
    "powershell",
    "cmd",
    "python*",
    "node",
    "pwsh",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "regasm",
    "regsvcs",
    "installutil",
    "msbuild",
    "msiexec",
    "ftp",
    "wmic",
    "schtasks",
    "sc",
    "at",
    "bitsadmin",
    "odbcconf",
    "cmstp",
    "msxsl",
    "scriptrunner",
    "syncappvpublishingserver",
    "mmc",
    "dotnet",
    "explorer",
    "conhost",
    "start",
    "call",
    "forfiles",
    "pcalua",
    "runas",
    "wsl",
    "wslg",
    "bash",
    "sh",
    "perl",
    "ruby",
    "php",
    "lua",
    "java",
    "javaw",
    "py",
    "pyw",
    "xargs",
    "powershell_ise",
    "winrs",
    "reg",
    "netsh",
    "diskshadow",
    "certutil",
    "deno",
    "bun",
];

const HASH_MAX: u64 = 256 * 1024 * 1024;

/// What one argument of a table row may be. Letters match in either case.
enum Slot {
    OneOf(&'static [&'static str]),
    /// One ASCII letter and a colon.
    Drive,
    /// A service name of 1 to 256 characters that starts with a letter, digit or `_`, so it cannot
    /// spell a path, a switch or a wildcard.
    Service,
}

impl Slot {
    fn takes(&self, arg: &str) -> bool {
        match self {
            Slot::OneOf(words) => words.iter().any(|w| arg.eq_ignore_ascii_case(w)),
            Slot::Drive => matches!(arg.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic()),
            Slot::Service => {
                (1..=256).contains(&arg.len())
                    && arg
                        .bytes()
                        .next()
                        .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && arg.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'$')
                    })
            }
        }
    }
}

/// A whole command of a System32 program that passes although the argument checks would refuse it.
struct Allowed {
    program: &'static str,
    args: &'static [Slot],
    /// The first argument is the program's own verb, so it is not read as a launcher's name.
    first_is_verb: bool,
}

const ALLOWED: [Allowed; 4] = [
    Allowed {
        program: "whoami.exe",
        args: &[Slot::OneOf(&["/all"])],
        first_is_verb: false,
    },
    Allowed {
        program: "ipconfig.exe",
        args: &[Slot::OneOf(&["/flushdns"])],
        first_is_verb: false,
    },
    Allowed {
        program: "chkdsk.exe",
        args: &[Slot::Drive, Slot::OneOf(&["/f"])],
        first_is_verb: false,
    },
    Allowed {
        program: "net.exe",
        args: &[Slot::OneOf(&["start", "stop"]), Slot::Service],
        first_is_verb: true,
    },
];

fn real_system32() -> Option<PathBuf> {
    system_root()
        .join("System32")
        .canonicalize()
        .ok()
        .and_then(|p| plain(&p))
}

/// Whether `program` is one of the table's files in System32: such a program runs only as a row
/// says. Not being able to tell counts as yes.
fn table_program(program: &Path) -> bool {
    real_system32().is_none_or(|system32| {
        ALLOWED
            .iter()
            .any(|row| same_spelling(program, &system32.join(row.program)))
    })
}

/// The table row that covers this command: `program` (the resolved, real path) is that file in
/// System32, `folder` is System32, and the arguments are the row's, exact in count and order.
fn allowed_command(program: &Path, folder: &Path, args: &[String]) -> Option<&'static Allowed> {
    let system32 = real_system32()?;
    if !same_spelling(folder, &system32) {
        return None;
    }
    ALLOWED.iter().find(|row| {
        same_spelling(program, &system32.join(row.program))
            && row.args.len() == args.len()
            && row.args.iter().zip(args).all(|(slot, arg)| slot.takes(arg))
    })
}

fn stem_is(stem: &str, entry: &str) -> bool {
    match entry.strip_suffix('*') {
        Some(prefix) => stem.starts_with(prefix),
        None => stem == entry,
    }
}

fn is_launcher(stem: &str) -> bool {
    LAUNCHERS.iter().any(|e| stem_is(stem, e))
}

fn system_copies(name: &str) -> Vec<PathBuf> {
    let root = system_root().join("System32");
    vec![
        root.join(format!("{name}.exe")),
        root.join("WindowsPowerShell")
            .join("v1.0")
            .join(format!("{name}.exe")),
    ]
}

fn identity_stem(program: &Path) -> Option<&'static str> {
    let id = file_id(program)?;
    let exact = LAUNCHERS.iter().filter(|n| !n.ends_with('*'));
    for name in exact {
        for copy in system_copies(name) {
            if file_id(&copy).as_deref() == Some(id.as_str()) {
                return Some(*name);
            }
        }
    }
    None
}

struct Pin {
    path: String,
    id: String,
    hash: String,
    held: Option<File>,
}

/// Opens a file for reading and shares it for reading only, so that while the handle lives nobody
/// can write, delete or rename it. `CreateProcess` still starts an image held this way: it asks to
/// read and execute, which read sharing allows. Fails if someone already has it open for writing.
/// This thread under the pipe caller's token until dropped. The service runs as SYSTEM: what it looks up for a
/// caller's text it looks up with the caller's rights, so a share sees the caller, and a file the caller cannot read
/// is neither read nor digested for them.
pub struct AsCaller;

impl Drop for AsCaller {
    fn drop(&mut self) {
        // SAFETY: ends this thread's impersonation.
        if unsafe { RevertToSelf() }.is_err() {
            // A thread left under a caller's token must not serve on.
            std::process::abort();
        }
    }
}

/// Who a caller's path is first looked up as.
#[derive(Clone, Copy)]
pub enum LookUp {
    /// The program at the other end of this pipe, after data has been read from it.
    Pipe(isize),
    #[cfg(test)]
    Oneself,
}

impl LookUp {
    pub fn act(self) -> Result<Option<AsCaller>, Refusal> {
        let Some(pipe) = self.pipe() else {
            return Ok(None);
        };
        // SAFETY: a handle that is not the connected server end of a pipe this thread has read from makes the call
        // fail, which is refused.
        unsafe { ImpersonateNamedPipeClient(HANDLE(pipe as *mut c_void)) }.map_err(|_| {
            refuse(
                "caller_unknown",
                "the service cannot act as the program that asked, so it opens nothing for it",
            )
        })?;
        let caller = AsCaller;
        if !may_open_as_thread() {
            return Err(refuse(
                "caller_identification_only",
                "the program that asked connected so that the service may only name it, not look files up as it: it must open the pipe at the impersonation level",
            ));
        }
        Ok(Some(caller))
    }

    /// The pipe to impersonate over; none for a test that looks up as itself.
    fn pipe(self) -> Option<isize> {
        match self {
            LookUp::Pipe(pipe) => Some(pipe),
            #[cfg(test)]
            LookUp::Oneself => None,
        }
    }
}

/// Whether this thread's impersonation is deep enough to open files with.
fn may_open_as_thread() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle of this thread; `token` is a local. Opened as the process, which a caller's token of
    // a low level could not do.
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token) }.is_err() {
        return false;
    }
    // SAFETY: `token` was just opened and is owned by nobody else.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let mut level = SECURITY_IMPERSONATION_LEVEL::default();
    let mut size = 0u32;
    // SAFETY: `level` is a local of the size given.
    let read = unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenImpersonationLevel,
            Some(std::ptr::addr_of_mut!(level).cast()),
            size_of::<SECURITY_IMPERSONATION_LEVEL>() as u32,
            &mut size,
        )
    };
    read.is_ok() && level.0 >= SecurityImpersonation.0
}

/// Opens a file or a folder for reading, held so that nobody can delete or rename it meanwhile, nor write a file.
/// A folder still takes writes: refusing them would stop renames into it, in System32 too, for as long as a run lasts.
fn hold(path: &Path, is_dir: bool, flags: u32) -> Option<File> {
    let (folder, share) = if is_dir {
        (
            FILE_FLAG_BACKUP_SEMANTICS.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )
    } else {
        (0, FILE_SHARE_READ)
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(share.0)
        .custom_flags(flags | folder)
        .open(path)
        .ok()?;
    (file.metadata().ok()?.is_dir() == is_dir).then_some(file)
}

/// The path of what `file` is open on, as the system names it.
fn final_path(file: &File, form: GETFINALPATHNAMEBYHANDLE_FLAGS) -> Option<String> {
    let mut text = vec![0u16; 32_768];
    // SAFETY: the handle belongs to `file`; the buffer's length goes with it.
    let length = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut text, form) }
        as usize;
    if length == 0 || length >= text.len() {
        return None;
    }
    String::from_utf16(&text[..length]).ok()
}

/// What a command names, held by the service's own handle, and its path as the service names it.
struct Held {
    file: File,
    path: PathBuf,
}

/// Looks `typed` up with the caller's rights, then opens the same object again as the service by the volume it is
/// on. The caller's drive letters are its own and can differ from the service's, so after the first look neither the
/// caller's text nor its letters name anything. `None` when it cannot be found, is not on a local volume, or is not
/// the same object the second time.
fn find(who: LookUp, typed: &Path, is_dir: bool) -> Option<Held> {
    let (volume_path, id, _theirs) = {
        let _caller = who.act().ok()?;
        if !stays_local(typed) {
            return None;
        }
        let theirs = hold(typed, is_dir, 0)?;
        let id = object_id(&theirs)?;
        (final_path(&theirs, VOLUME_NAME_GUID)?, id, theirs)
    };
    let file = hold(
        Path::new(&volume_path),
        is_dir,
        FILE_FLAG_OPEN_REPARSE_POINT.0,
    )?;
    if object_id(&file)? != id || file.metadata().ok()?.file_attributes() & ATTR_REPARSE_POINT != 0
    {
        return None;
    }
    let path = plain(Path::new(&final_path(&file, VOLUME_NAME_DOS)?))?;
    Some(Held { file, path })
}

/// The identity and hash are read through the handle that is kept, so they are of the held file.
fn pin(held: Held) -> Option<Pin> {
    let Held { mut file, path } = held;
    if file.metadata().ok()?.len() > HASH_MAX {
        return None;
    }
    Some(Pin {
        path: path.to_str()?.to_ascii_lowercase(),
        id: handle_id(&file)?,
        hash: sha256_reader(&mut file).ok()?,
        held: Some(file),
    })
}

fn pins_digest(program: &Pin, rest: &[Pin]) -> String {
    let mut ctx = Sha256Hasher::new();
    let tag = config().pins_tag;
    ctx.update(&(tag.len() as u64).to_le_bytes());
    ctx.update(tag.as_bytes());
    for pin in std::iter::once(program).chain(rest) {
        for part in [&pin.path, &pin.id, &pin.hash] {
            ctx.update(&(part.len() as u64).to_le_bytes());
            ctx.update(part.as_bytes());
        }
    }
    ctx.finalize()
}

fn not_locked(message: &str) -> Refusal {
    refuse("argument_not_locked_down", message)
}

fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn same_spelling(a: &Path, b: &Path) -> bool {
    let trim = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    trim(a) == trim(b)
}

/// `path`, as written, may be opened by the service without reaching another computer: a drive path, with no link on
/// the way that leads anywhere else. Asked before the first filesystem call on a caller's text. A share would see the
/// sign-in of whoever opens it, and a name Windows reads differently would get past what is looked at here.
fn stays_local(path: &Path) -> bool {
    // A device or verbatim name, before `plain` would drop its prefix.
    if path.to_string_lossy().replace('/', "\\").starts_with(r"\\") {
        return false;
    }
    let mut path = path.to_path_buf();
    // A chain of links longer than this is not followed.
    'link: for _ in 0..16 {
        let Some(drive) = plain(Path::new(&path.to_string_lossy().replace('/', "\\"))) else {
            return false;
        };
        // Windows drops a trailing dot or space when it opens a name, so another name would be opened.
        if drive
            .to_string_lossy()
            .split('\\')
            .any(|part| !matches!(part, "." | "..") && part.ends_with(['.', ' ']))
        {
            return false;
        }
        let drive = lexical(&drive);
        let mut walked = PathBuf::new();
        let mut parts = drive.components();
        while let Some(part) = parts.next() {
            walked.push(part);
            if !std::fs::symlink_metadata(&walked).is_ok_and(|m| m.file_type().is_symlink()) {
                continue;
            }
            let Ok(target) = std::fs::read_link(&walked) else {
                return false;
            };
            // A rooted name outside any drive, such as `\RPC Control`: joined to the link's folder it would read
            // as a folder of that drive.
            if target.has_root()
                && !matches!(target.components().next(), Some(Component::Prefix(_)))
            {
                return false;
            }
            path = walked
                .parent()
                .unwrap_or(&walked)
                .join(target)
                .join(parts.as_path());
            continue 'link;
        }
        return true;
    }
    false
}

/// Pins the file `typed` names and answers with its path as the service names it.
fn pin_existing(who: LookUp, typed: &Path, pins: &mut Vec<Pin>) -> Result<String, Refusal> {
    let unresolved =
        || not_locked("a path in the command cannot be resolved to an existing local file");
    // A folder is told apart here so that it gets its own reason; `find` opens only what it is asked for.
    let is_dir = {
        let _caller = who.act()?;
        if !stays_local(typed) {
            return Err(not_locked(
                "a path in the command does not stay on this computer's drives",
            ));
        }
        std::fs::metadata(typed).map_err(|_| unresolved())?.is_dir()
    };
    if is_dir {
        return Err(not_locked(
            "a folder is refused: what is in it is not pinned; name the files instead",
        ));
    }
    let held = find(who, typed, false).ok_or_else(unresolved)?;
    if !same_spelling(&held.path, &lexical(typed)) {
        return Err(not_locked(
            "a path in the command goes through a link, a short name or a .. that leaves its folder",
        ));
    }
    if !locked_down(&held.path, false) {
        return Err(not_locked(
            "every file the command names must be one only Administrators, SYSTEM and TrustedInstaller can change (for example under C:\\Windows or C:\\Program Files): the agent could change it after the owner approves, and the new contents would run as administrator",
        ));
    }
    let text = held.path.to_str().ok_or_else(unresolved)?.to_string();
    let pin = pin(held).ok_or_else(|| {
        not_locked(
            "a file the command names cannot be read, is open for writing, or is over 256 MB, so it cannot be pinned",
        )
    })?;
    pins.push(pin);
    Ok(text)
}

const PATH_MAX: usize = 260;

/// What one argument can be, read from its text alone. Anything that is none of these is refused.
enum Shape {
    /// One name with no separator: a file in the working folder, or not a path.
    Word,
    /// `/name`: a switch, or `name` at the root of the drive. Refused.
    SlashName,
    /// A whole argument that is `X:\...`.
    Absolute(String),
    /// A whole argument that is a path below the working folder.
    Relative(String),
}

fn word(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
}

fn registry_looking(flat: &str) -> bool {
    let head = flat
        .split(['\\', ':'])
        .next()
        .unwrap_or("")
        .trim_start_matches('-')
        .to_ascii_uppercase();
    matches!(head.as_str(), "HKLM" | "HKCU" | "HKCR" | "HKU" | "HKCC") || head.starts_with("HKEY_")
}

/// The path would be checked with `\` and handed to the program as typed.
fn forward_slash() -> Refusal {
    not_locked("a path written with / is refused: write it with backslashes")
}

fn shape(arg: &str) -> Result<Shape, Refusal> {
    if arg.chars().count() > PATH_MAX {
        return Err(not_locked("an argument is too long to be checked"));
    }
    if arg.is_empty() {
        return Err(not_locked("an empty argument is refused"));
    }
    if arg.contains(['%', '$']) {
        return Err(not_locked(
            "an environment variable is refused: what it stands for cannot be pinned",
        ));
    }
    if arg.contains(['*', '?']) {
        return Err(not_locked(
            "a wildcard is refused: what it matches cannot be pinned",
        ));
    }
    let flat = arg.replace('/', "\\");
    if flat.contains("\\\\") {
        return Err(not_locked(
            "a network or device path (\\\\host\\share, \\\\?\\) is refused",
        ));
    }
    if registry_looking(&flat) {
        return Err(not_locked(
            "a registry path is refused: it cannot be pinned",
        ));
    }
    if arg.ends_with(['.', ' ']) {
        return Err(not_locked(
            "a trailing dot or space is refused: Windows drops it from a file name",
        ));
    }
    let bytes = flat.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = &flat[2..];
        if !rest.starts_with('\\')
            || rest.trim_matches(['\\', ' ', '.']).is_empty()
            || rest.contains(':')
        {
            return Err(not_locked(
                "a bare drive, a drive root, a drive-relative path or a second colon is refused",
            ));
        }
        if arg.contains('/') {
            return Err(forward_slash());
        }
        return Ok(Shape::Absolute(flat));
    }
    if flat.contains(':') {
        return Err(not_locked(
            "a colon is refused outside a whole drive path: a path attached to a switch, a stream, a drive-relative path or an address cannot be ruled out",
        ));
    }
    if flat.starts_with('\\') {
        return if arg.strip_prefix('/').is_some_and(word) {
            Ok(Shape::SlashName)
        } else {
            Err(not_locked("a path from the root of a drive is refused"))
        };
    }
    if flat.contains('\\') {
        if flat.starts_with('-') || flat.contains('=') {
            return Err(not_locked(
                "a path attached to a switch or a name is refused",
            ));
        }
        if arg.contains('/') {
            return Err(forward_slash());
        }
        return Ok(Shape::Relative(flat));
    }
    if word(arg) {
        Ok(Shape::Word)
    } else {
        Err(not_locked(
            "an argument that cannot be proven not to be a path is refused: only letters, digits and - _ . + pass",
        ))
    }
}

/// `-Iname` may be read as the switch `-I` with the file `name` in the working folder.
fn no_attached_file(switch: &str, cwd: &Path) -> Result<(), Refusal> {
    let body = switch.trim_start_matches(['-', '/']);
    for (at, _) in body.char_indices().skip(1) {
        if std::fs::symlink_metadata(cwd.join(&body[at..])).is_ok() {
            return Err(not_locked(
                "the end of a switch names something in the working folder, so it may be a path attached to the switch",
            ));
        }
    }
    Ok(())
}

/// Accepts an argument only if it is proven not to be a path, or is a pinned administrator-only
/// file. A path is answered with the pinned file's own path, which the program is given in its place.
fn prove_argument(
    who: LookUp,
    arg: &str,
    cwd: &Path,
    pins: &mut Vec<Pin>,
) -> Result<Option<String>, Refusal> {
    match shape(arg)? {
        Shape::Absolute(path) => pin_existing(who, Path::new(&path), pins).map(Some),
        Shape::Relative(path) => pin_existing(who, &cwd.join(path), pins).map(Some),
        Shape::Word => {
            if arg.starts_with('-') {
                no_attached_file(arg, cwd)?;
            }
            // A name in the working folder, which the program is started in: the word itself stays.
            let here = cwd.join(arg);
            if std::fs::symlink_metadata(&here).is_ok() {
                pin_existing(who, &here, pins)?;
            }
            Ok(None)
        }
        Shape::SlashName => Err(not_locked(
            "a /name argument is refused: it is also a path from the root of the drive",
        )),
    }
}

/// Whether any word of an argument, not only its last path part, names an interpreter or launcher.
fn holds_launcher(arg: &str) -> bool {
    arg.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '=' | ':' | ',' | ';' | '&' | '|' | '(' | ')' | '<' | '>'
            )
    })
    .any(|word| {
        Path::new(word.trim_end_matches([' ', '.']))
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| is_launcher(&s.to_ascii_lowercase()))
    })
}

/// An argument that would have the program start something nobody pinned.
fn starts_something(arg: &str, verb: bool) -> bool {
    arg.starts_with('@') || (!verb && holds_launcher(arg)) || arg.contains("://")
}

pub fn resolve(argv: &[String], cwd: Option<&str>, who: LookUp) -> Result<Resolved, Refusal> {
    let folder_unsafe = || {
        refuse(
            "folder_unsafe",
            "the folder must be one only Administrators, SYSTEM and TrustedInstaller can change (for example C:\\Windows\\System32): files in a folder this account can write could be swapped after the owner approves",
        )
    };
    let program_unsafe = || {
        refuse(
            "program_unsafe",
            "the program must be a .exe only Administrators, SYSTEM and TrustedInstaller can change, in such a folder (for example under C:\\Windows or C:\\Program Files): one this account can write could be swapped after the owner approves",
        )
    };
    let Some(named) = argv.first() else {
        return Err(refuse("invalid", "no program"));
    };
    if !argv.iter().all(|a| text_ok(a)) {
        return Err(refuse(
            "invalid",
            "a control or invisible character in the command",
        ));
    }

    // A program that may not be acted for is told so, not that its folder is unsafe.
    drop(who.act()?);
    let folder = match cwd {
        None | Some("") => system_root().join("System32"),
        Some(cwd) => PathBuf::from(cwd),
    };
    let Held {
        file: folder_held,
        path: folder,
    } = find(who, &folder, true).ok_or_else(folder_unsafe)?;
    if !locked_down(&folder, true) {
        return Err(folder_unsafe());
    }

    let stem_of = |p: &Path| {
        p.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let interpreter = || {
        refuse(
            "unsupported_interpreter",
            &format!(
                "{} cannot pin what an interpreter or launcher would run, so none runs here, with inline text or a script file; ask for the program itself with plain arguments",
                config().app_name
            ),
        )
    };
    let looks_like_path = named.contains(['\\', '/', ':']);
    if (!looks_like_path || Path::new(named).is_absolute())
        && is_launcher(&stem_of(Path::new(named)))
    {
        return Err(interpreter());
    }
    let candidate = if looks_like_path {
        let path = PathBuf::from(named);
        if !path.is_absolute() {
            return Err(refuse(
                "program_unsafe",
                "give the program as an absolute path or a bare name",
            ));
        }
        path
    } else {
        let file = if Path::new(named).extension().is_some() {
            named.clone()
        } else {
            format!("{named}.exe")
        };
        let root = system_root();
        let system32 = root.join("System32");
        [
            system32.clone(),
            root.clone(),
            system32.join("WindowsPowerShell").join("v1.0"),
        ]
        .iter()
        .map(|dir| dir.join(&file))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            refuse(
                "program_unknown",
                "the program is not in C:\\Windows\\System32 or C:\\Windows; give its absolute path",
            )
        })?
    };
    let found = find(who, &candidate, false).ok_or_else(|| {
        refuse(
            "program_unknown",
            "the program does not exist, or the program that asked cannot read it",
        )
    })?;
    let program = found.path.clone();
    let is_exe = program
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !is_exe {
        return Err(refuse(
            "unsupported_interpreter",
            "only .exe programs run; a .bat, .cmd, .ps1 or script file is text nobody pinned",
        ));
    }
    if !locked_down(&program, false) {
        return Err(program_unsafe());
    }
    let program_pin = pin(found).ok_or_else(program_unsafe)?;
    let program_text = program
        .to_str()
        .ok_or_else(|| refuse("program_unsafe", "the program's name is not text"))?
        .to_string();

    let (stem, typed) = (stem_of(&program), stem_of(Path::new(named)));
    let mut names = vec![stem, typed];
    names.extend(identity_stem(&program).map(str::to_string));
    if names.iter().any(|n| is_launcher(n)) {
        return Err(interpreter());
    }
    let rest = &argv[1..];
    let cannot_pin = || {
        refuse(
            "unsupported_interpreter",
            &format!(
                "this program may not be given a response file (@file), another interpreter or program to start, or a web address: {} cannot pin what it would then run",
                config().app_name
            ),
        )
    };
    let mut run = vec![program_text];
    let mut pins: Vec<Pin> = Vec::new();
    let row = allowed_command(&program, &folder, rest);
    for (at, arg) in rest.iter().enumerate() {
        let verb = at == 0 && row.is_some_and(|row| row.first_is_verb);
        if starts_something(arg, verb) {
            return Err(cannot_pin());
        }
    }
    // A row fixes every argument to something that is not a path, so there is nothing to prove.
    let mut given: Vec<String> = rest.to_vec();
    if row.is_none() {
        if table_program(&program) {
            return Err(not_locked(
                "this program runs only as one of the exact commands in the service's table, from System32",
            ));
        }
        for (arg, given) in rest.iter().zip(&mut given) {
            if let Some(path) = prove_argument(who, arg, &folder, &mut pins)? {
                // `run` reads this path back as the argument: what it would refuse there is refused now, before the
                // owner is asked.
                if starts_something(&path, false) {
                    return Err(cannot_pin());
                }
                shape(&path)?;
                *given = path;
            }
        }
    }
    run.extend(given);
    if !run.iter().all(|a| text_ok(a)) {
        return Err(refuse(
            "invalid",
            "a control or invisible character in a path of the command",
        ));
    }
    pins.sort_by(|a, b| a.path.cmp(&b.path));
    pins.dedup_by(|a, b| a.path == b.path && a.id == b.id && a.hash == b.hash);
    let program_id = pins_digest(&program_pin, &pins);
    let cwd = folder.to_str().ok_or_else(folder_unsafe)?.to_string();
    let held = std::iter::once(folder_held)
        .chain(
            std::iter::once(program_pin)
                .chain(pins)
                .filter_map(|pin| pin.held),
        )
        .collect();
    Ok(Resolved {
        argv: run,
        cwd,
        program_id,
        held,
    })
}

fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(slashes));
                slashes = 0;
                out.push(c);
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

pub fn command_line(argv: &[String]) -> String {
    argv.iter()
        .enumerate()
        .map(|(i, a)| if i == 0 { format!("\"{a}\"") } else { quote(a) })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn environment(temp: &Path) -> Vec<u16> {
    let root = system_root();
    let root_text = root.to_string_lossy().to_string();
    let drive = root_text.chars().take(2).collect::<String>();
    let mut vars = vec![
        (
            "ALLUSERSPROFILE".to_string(),
            std::env::var("ProgramData").unwrap_or_default(),
        ),
        (
            "ComSpec".to_string(),
            format!(r"{root_text}\System32\cmd.exe"),
        ),
        (
            "PATH".to_string(),
            format!(
                r"{root_text}\System32;{root_text};{root_text}\System32\Wbem;{root_text}\System32\WindowsPowerShell\v1.0"
            ),
        ),
        ("PATHEXT".to_string(), ".COM;.EXE".to_string()),
        (
            "PSModulePath".to_string(),
            format!(r"{root_text}\System32\WindowsPowerShell\v1.0\Modules"),
        ),
        (
            "ProgramData".to_string(),
            std::env::var("ProgramData").unwrap_or_default(),
        ),
        (
            "ProgramFiles".to_string(),
            std::env::var("ProgramFiles").unwrap_or_default(),
        ),
        ("SystemDrive".to_string(), drive),
        ("SystemRoot".to_string(), root_text.clone()),
        ("TEMP".to_string(), temp.to_string_lossy().to_string()),
        ("TMP".to_string(), temp.to_string_lossy().to_string()),
        ("windir".to_string(), root_text),
    ];
    vars.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in vars {
        block.extend(format!("{key}={value}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn system32() -> String {
        system_root()
            .join("System32")
            .to_string_lossy()
            .into_owned()
    }

    fn pin_of(path: &str, id: &str, hash: &str) -> Pin {
        Pin {
            path: path.to_string(),
            id: id.to_string(),
            hash: hash.to_string(),
            held: None,
        }
    }

    fn refusal_code(result: Result<Resolved, Refusal>) -> &'static str {
        match result {
            Ok(_) => panic!("expected a refusal, the command resolved"),
            Err(refusal) => refusal.code,
        }
    }

    fn block_entries(block: &[u16]) -> Vec<String> {
        assert_eq!(&block[block.len() - 2..], &[0u16, 0u16]);
        block[..block.len() - 1]
            .split(|&unit| unit == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| String::from_utf16(entry).unwrap())
            .collect()
    }

    #[test]
    fn quote_leaves_plain_arguments_alone() {
        assert_eq!(quote("plain"), "plain");
        assert_eq!(quote(r"C:\dir\"), r"C:\dir\");
    }

    #[test]
    fn quote_wraps_empty_and_spaced_arguments() {
        assert_eq!(quote(""), "\"\"");
        assert_eq!(quote("a b"), "\"a b\"");
        assert_eq!(quote(r"C:\my dir\"), r#""C:\my dir\\""#);
    }

    #[test]
    fn quote_escapes_embedded_quotes_and_the_backslashes_before_them() {
        assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote(r#"a\"b c"#), r#""a\\\"b c""#);
    }

    #[test]
    fn command_line_quotes_the_program_and_each_argument() {
        assert_eq!(
            command_line(&args(&[r"C:\Tools\t.exe", "a b", "c"])),
            r#""C:\Tools\t.exe" "a b" c"#
        );
    }

    #[test]
    fn command_line_quotes_cmd_arguments_like_any_other_program() {
        assert_eq!(
            command_line(&args(&["cmd", "/d", "/s", "/c", r#"a "b""#])),
            r#""cmd" /d /s /c "a \"b\"""#
        );
    }

    #[test]
    fn environment_block_has_unique_sorted_keys_and_a_double_terminator() {
        crate::install_test_config();
        let entries = block_entries(&environment(Path::new(r"C:\Data\tmp")));
        let keys: Vec<String> = entries
            .iter()
            .map(|e| e.split('=').next().unwrap_or("").to_ascii_uppercase())
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        let mut unique = sorted.clone();
        unique.dedup();
        assert_eq!(unique, sorted);
    }

    #[test]
    fn environment_points_temp_at_the_given_folder_and_comspec_at_system_cmd() {
        let entries = block_entries(&environment(Path::new(r"C:\Data\tmp")));
        assert!(entries.contains(&r"TEMP=C:\Data\tmp".to_string()));
        assert!(entries.contains(&r"TMP=C:\Data\tmp".to_string()));
        let comspec = entries.iter().find(|e| e.starts_with("ComSpec=")).unwrap();
        assert!(comspec.ends_with(r"\System32\cmd.exe"));
    }

    #[test]
    fn text_ok_refuses_control_and_invisible_characters() {
        assert!(text_ok("line one\nline two\tend"));
        assert!(text_ok("h\u{e9}llo w\u{f6}rld"));
        assert!(!text_ok("bell\u{7}"));
        assert!(!text_ok("zero\u{200B}width"));
        assert!(!text_ok("bidi\u{202E}override"));
        assert!(!text_ok("bom\u{FEFF}"));
    }

    #[test]
    fn interpreters_and_launchers_are_recognised_by_name() {
        for name in [
            "powershell",
            "pwsh",
            "cmd",
            "python",
            "python3",
            "python311",
            "pythonw",
            "py",
            "pyw",
            "node",
            "wscript",
            "powershell_ise",
        ] {
            assert!(is_launcher(name), "{name}");
        }
        assert!(!is_launcher("sort"));
        assert!(!is_launcher("whoami"));
    }

    #[test]
    fn lexical_resolves_dot_and_dot_dot_without_touching_the_disk() {
        assert_eq!(
            lexical(Path::new(r"C:\a\.\b\..\c")),
            PathBuf::from(r"C:\a\c")
        );
        assert_eq!(
            lexical(Path::new(r"C:\a\b\..\..\..\..\c")),
            PathBuf::from(r"C:\c")
        );
    }

    #[test]
    fn same_spelling_ignores_case_and_a_trailing_slash_only() {
        assert!(same_spelling(
            Path::new(r"C:\Windows\"),
            Path::new(r"c:\windows")
        ));
        assert!(!same_spelling(
            Path::new(r"C:\Windows"),
            Path::new(r"C:\Windows2")
        ));
    }

    #[test]
    fn plain_accepts_only_local_drive_paths_and_strips_the_verbatim_prefix() {
        assert_eq!(
            plain(Path::new(r"\\?\C:\Windows")),
            Some(PathBuf::from(r"C:\Windows"))
        );
        assert_eq!(
            plain(Path::new(r"d:\data")),
            Some(PathBuf::from(r"d:\data"))
        );
        assert_eq!(plain(Path::new(r"\\server\share\x")), None);
        assert_eq!(plain(Path::new(r"\\?\UNC\server\share")), None);
        assert_eq!(plain(Path::new(r"\\?\Volume{0a1b}\x")), None);
        assert_eq!(plain(Path::new(r"C:relative")), None);
        assert_eq!(plain(Path::new(r"relative\x")), None);
    }

    #[test]
    fn only_a_path_on_a_local_drive_is_opened() {
        assert!(stays_local(Path::new(r"C:\Windows\System32")));
        assert!(stays_local(Path::new("C:/Windows/missing")));
        for elsewhere in [
            r"\\server\share\x",
            "//server/share/x",
            r"\\?\UNC\server\share",
            r"C:relative",
            r"relative\x",
            r"\\?\C:\Windows",
            "//?/C:/Windows",
            r"\\.\C:\Windows",
            r"\\.\pipe\x",
            r"C:\Windows \System32",
            r"C:\Windows.\System32",
            r"C:\Windows\System32 ",
            r"C:\Windows\System32.",
        ] {
            assert!(!stays_local(Path::new(elsewhere)), "{elsewhere}");
        }
        assert!(stays_local(Path::new(r"C:\Windows\..\Windows\.\System32")));
        // Making a symlink needs developer mode or an administrator; without it this part has nothing to check.
        let link = std::env::temp_dir().join(format!("rk-elevated-link-{}", std::process::id()));
        if std::os::windows::fs::symlink_dir(r"\\localhost\missing", &link).is_ok() {
            assert!(!stays_local(&link.join("x")));
            std::fs::remove_dir(&link).unwrap();
        }
    }

    /// Proves one argument against System32 with the answer about the drive root given.
    fn prove(arg: &str, _root_closed: bool) -> Result<Vec<Pin>, Refusal> {
        crate::install_test_config();
        let mut pins = Vec::new();
        prove_argument(LookUp::Oneself, arg, Path::new(&system32()), &mut pins)?;
        Ok(pins)
    }

    /// As the service resolves for a caller, with the test process itself as the caller.
    fn resolve(argv: &[String], cwd: Option<&str>) -> Result<Resolved, Refusal> {
        super::resolve(argv, cwd, LookUp::Oneself)
    }

    fn assert_refused_even_with_a_closed_root(inputs: &[&str]) {
        for input in inputs {
            assert_eq!(
                prove(input, true).err().map(|r| r.code),
                Some("argument_not_locked_down"),
                "{input}"
            );
        }
    }

    fn assert_accepted(input: &str, pinned: usize) {
        match prove(input, true) {
            Ok(pins) => assert_eq!(pins.len(), pinned, "{input}"),
            Err(refusal) => panic!("{input}: {}", refusal.message),
        }
    }

    #[test]
    fn plain_words_and_dash_switches_pin_nothing() {
        for input in ["query", "spooler", "10.0.0.1", "-n", "-all", "--verbose"] {
            assert_accepted(input, 0);
        }
    }

    #[test]
    fn a_word_or_whole_path_that_names_an_admin_only_file_pins_it() {
        assert_accepted("kernel32.dll", 1);
        assert_accepted(r"drivers\etc\hosts", 1);
        assert_refused_even_with_a_closed_root(&["drivers/etc/hosts"]);
        assert_accepted(&format!(r"{}\whoami.exe", system32()), 1);
    }

    #[test]
    fn what_cannot_be_proven_not_to_be_a_path_is_refused() {
        assert_refused_even_with_a_closed_root(&[
            "",
            "Users:R",
            "start=auto",
            "two words",
            "PROGRA~1",
            "a,b",
            "name.",
            "name ",
        ]);
    }

    #[test]
    fn network_addresses_variables_and_registry_paths_are_refused() {
        assert_refused_even_with_a_closed_root(&[
            r"\\server\share\x.txt",
            r"\\?\C:\Windows\win.ini",
            "//server/share",
            "file:///C:/Windows/win.ini",
            "%TEMP%",
            "$env:USERPROFILE",
            r"HKLM\Software\X",
            "HKCU",
            r"HKEY_LOCAL_MACHINE\Software",
        ]);
    }

    #[test]
    fn a_slash_name_is_a_switch_only_where_the_drive_root_is_closed() {
        for input in ["/f10-newname", "/all"] {
            assert_refused_even_with_a_closed_root(&[input]);
            assert_eq!(
                prove(input, false).err().map(|r| r.code),
                Some("argument_not_locked_down"),
                "{input}"
            );
        }
        assert_refused_even_with_a_closed_root(&["/Windows", "/a/b", "/?", r"\f10-missing"]);
    }

    #[test]
    fn a_switch_whose_end_names_something_in_the_working_folder_is_refused() {
        assert_refused_even_with_a_closed_root(&["-Idrivers", "/Idrivers"]);
        assert_accepted("-If10-missing", 0);
    }

    #[test]
    fn a_drive_relative_path_attached_to_a_switch_is_refused() {
        assert_refused_even_with_a_closed_root(&["-oC:foo", "/out:C:foo", "xC:foo"]);
    }

    #[test]
    fn a_file_the_agent_can_change_is_not_pinned() {
        crate::install_test_config();
        let mut pins = Vec::new();
        let exe = std::env::current_exe().unwrap();
        let result = pin_existing(LookUp::Oneself, &exe, &mut pins);
        assert!(matches!(result, Err(ref r) if r.code == "argument_not_locked_down"));
        assert!(pins.is_empty());
    }

    #[test]
    fn an_administrator_only_file_is_pinned_by_path_identity_and_hash() {
        crate::install_test_config();
        let mut pins = Vec::new();
        let cmd = PathBuf::from(system32()).join("cmd.exe");
        pin_existing(LookUp::Oneself, &cmd, &mut pins).unwrap_or_else(|r| panic!("{}", r.message));
        assert_eq!(pins.len(), 1);
        assert!(pins[0].path.ends_with(r"\system32\cmd.exe"));
        assert_eq!(pins[0].id.len(), 25);
        assert_eq!(pins[0].hash.len(), 64);
    }

    #[test]
    fn file_identity_and_hash_are_stable_for_the_same_file() {
        let cmd = PathBuf::from(system32()).join("cmd.exe");
        let id = file_id(&cmd).expect("cmd.exe has a file identity");
        assert_eq!(id.len(), 25);
        assert_eq!(file_id(&cmd), Some(id));
        let pinned = |path: &Path| find(LookUp::Oneself, path, false).and_then(pin);
        let hash = pinned(&cmd).expect("cmd.exe can be pinned").hash;
        assert_eq!(hash.len(), 64);
        assert_eq!(pinned(&cmd).map(|pin| pin.hash), Some(hash));
    }

    #[test]
    fn file_identity_and_pin_are_absent_for_folders_and_missing_paths() {
        let folder = PathBuf::from(system32());
        assert_eq!(file_id(&folder), None);
        let missing = Path::new(r"C:\f10-missing\none.exe");
        assert_eq!(file_id(missing), None);
        assert!(find(LookUp::Oneself, missing, false).is_none());
    }

    #[test]
    fn identity_stem_names_a_known_program_and_nothing_else() {
        assert_eq!(
            identity_stem(&PathBuf::from(system32()).join("cmd.exe")),
            Some("cmd")
        );
        let hosts = system_root()
            .join("System32")
            .join("drivers")
            .join("etc")
            .join("hosts");
        assert_eq!(identity_stem(&hosts), None);
    }

    #[test]
    fn pins_digest_changes_when_any_pinned_file_changes() {
        crate::install_test_config();
        let program = pin_of(r"c:\windows\system32\sort.exe", "1:2", "aa");
        let extra = pin_of(r"c:\windows\system32\find.exe", "3:4", "bb");
        let base = pins_digest(&program, &[]);
        assert_eq!(base.len(), 64);
        assert_eq!(base, pins_digest(&program, &[]));
        assert_ne!(
            base,
            pins_digest(&pin_of(r"c:\windows\system32\sort.exe", "1:2", "ab"), &[])
        );
        assert_ne!(
            base,
            pins_digest(&pin_of(r"c:\windows\system32\sort.exe", "1:9", "aa"), &[])
        );
        assert_ne!(base, pins_digest(&program, std::slice::from_ref(&extra)));
    }

    #[test]
    fn pins_digest_does_not_blur_path_id_and_hash() {
        crate::install_test_config();
        assert_ne!(
            pins_digest(&pin_of("ab", "c", "d"), &[]),
            pins_digest(&pin_of("a", "bc", "d"), &[])
        );
    }

    #[test]
    fn resolve_refuses_an_empty_or_invisible_command_before_touching_disk() {
        crate::install_test_config();
        assert_eq!(refusal_code(resolve(&[], None)), "invalid");
        assert_eq!(
            refusal_code(resolve(&args(&["cmd\u{202E}"]), None)),
            "invalid"
        );
    }

    #[test]
    fn resolve_refuses_a_working_folder_that_is_missing_or_user_owned() {
        crate::install_test_config();
        assert_eq!(
            refusal_code(resolve(&args(&["cmd"]), Some(r"C:\f10-missing-folder"))),
            "folder_unsafe"
        );
        let temp = std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(
            refusal_code(resolve(&args(&["cmd"]), Some(temp.as_str()))),
            "folder_unsafe"
        );
    }

    #[test]
    fn resolve_refuses_relative_unknown_and_non_exe_programs() {
        crate::install_test_config();
        let folder = system32();
        let f = Some(folder.as_str());
        assert_eq!(
            refusal_code(resolve(&args(&[r"..\cmd.exe"]), f)),
            "program_unsafe"
        );
        assert_eq!(
            refusal_code(resolve(&args(&["f10-no-such-tool"]), f)),
            "program_unknown"
        );
        let hosts = format!(r"{}\drivers\etc\hosts", folder);
        assert_eq!(
            refusal_code(resolve(&args(&[hosts.as_str()]), f)),
            "unsupported_interpreter"
        );
    }

    #[test]
    fn resolve_refuses_launchers_script_files_banned_text_and_interpreter_arguments() {
        crate::install_test_config();
        let folder = system32();
        let f = Some(folder.as_str());
        assert_eq!(
            refusal_code(resolve(&args(&["wscript"]), f)),
            "unsupported_interpreter"
        );
        assert_eq!(
            refusal_code(resolve(&args(&["powershell", "-File", "x.ps1"]), f)),
            "unsupported_interpreter"
        );
        assert_eq!(
            refusal_code(resolve(
                &args(&["powershell", "-Command", "iex 'Get-Date'"]),
                f
            )),
            "unsupported_interpreter"
        );
        assert_eq!(
            refusal_code(resolve(&args(&["sort", "@responses.txt"]), f)),
            "unsupported_interpreter"
        );
        assert_eq!(
            refusal_code(resolve(&args(&["sort", "cmd"]), f)),
            "unsupported_interpreter"
        );
    }

    #[test]
    fn resolve_refuses_profile_folder_text_and_oversized_text() {
        crate::install_test_config();
        let folder = system32();
        let f = Some(folder.as_str());
        let big = format!("Write-Output {}", "a".repeat(64 * 1024));
        for text in ["Get-ChildItem $env:USERPROFILE", big.as_str()] {
            assert_eq!(
                refusal_code(resolve(&args(&["powershell", "-Command", text]), f)),
                "unsupported_interpreter"
            );
        }
    }

    #[test]
    fn resolve_refuses_text_that_named_a_user_file_by_splitting_its_drive_letter() {
        crate::install_test_config();
        let folder = system32();
        let text = r". ('C:\'+'Users\Public\run.ps1')";
        assert_eq!(
            refusal_code(resolve(
                &args(&["powershell", "-Command", text]),
                Some(folder.as_str())
            )),
            "unsupported_interpreter"
        );
    }

    #[test]
    fn resolve_refuses_every_interpreter_however_it_is_named() {
        crate::install_test_config();
        let folder = system32();
        let f = Some(folder.as_str());
        let cases: [(&str, &[&str]); 18] = [
            ("powershell", &["-Command", "Get-Date"]),
            ("powershell", &["-c", "Get-Date"]),
            ("powershell", &["-EncodedCommand", "ZQBj"]),
            ("powershell", &["-File", "x.ps1"]),
            ("pwsh", &["-Command", "Get-Date"]),
            ("pwsh", &["-c", "Get-Date"]),
            ("pwsh", &["-EncodedCommand", "ZQBj"]),
            ("pwsh", &["-File", "x.ps1"]),
            ("cmd", &["/c", "dir"]),
            ("cmd", &["/k", "dir"]),
            ("python", &["-c", "print(1)"]),
            ("python", &["-m", "pip"]),
            ("python3", &["-c", "print(1)"]),
            ("python3", &["-m", "pip"]),
            ("py", &["-c", "print(1)"]),
            ("py", &["-m", "pip"]),
            ("node", &["-e", "1+1"]),
            ("node", &["-p", "1+1"]),
        ];
        for (name, rest) in cases {
            let full = match name {
                "powershell" => format!(r"{folder}\WindowsPowerShell\v1.0\powershell.exe"),
                "cmd" => format!(r"{folder}\cmd.exe"),
                _ => format!(r"C:\Program Files\f10-missing\{name}.exe"),
            };
            let upper = name.to_ascii_uppercase();
            let with_exe = format!("{name}.exe");
            for program in [name, with_exe.as_str(), upper.as_str(), full.as_str()] {
                let mut argv = args(&[program]);
                argv.extend(args(rest));
                assert_eq!(
                    refusal_code(resolve(&argv, f)),
                    "unsupported_interpreter",
                    "{argv:?}"
                );
            }
        }
    }

    #[test]
    fn resolve_refuses_a_renamed_copy_of_an_interpreter_the_agent_made() {
        crate::install_test_config();
        let folder = system32();
        let copy = std::env::temp_dir().join(format!("f10-renamed-{}.exe", std::process::id()));
        std::fs::copy(format!(r"{folder}\cmd.exe"), &copy).unwrap();
        let program = copy.to_string_lossy().into_owned();
        let code = refusal_code(resolve(
            &args(&[program.as_str(), "/c", "dir"]),
            Some(folder.as_str()),
        ));
        std::fs::remove_file(&copy).unwrap();
        assert_eq!(code, "program_unsafe");
    }

    #[test]
    fn identity_stem_names_powershell_by_its_file_identity() {
        let program = PathBuf::from(system32())
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        assert_eq!(identity_stem(&program), Some("powershell"));
    }

    #[test]
    fn resolve_accepts_a_pinned_program_with_plain_arguments_and_is_stable() {
        crate::install_test_config();
        let folder = system32();
        assert_eq!(
            refusal_code(resolve(&args(&["whoami", "-all"]), Some(folder.as_str()))),
            "argument_not_locked_down"
        );
    }

    fn whoami(arg: &str) -> Result<Resolved, Refusal> {
        crate::install_test_config();
        let folder = system32();
        resolve(&args(&["whoami", arg]), Some(folder.as_str()))
    }

    fn assert_unproven(inputs: &[&str]) {
        for input in inputs {
            assert_eq!(
                refusal_code(whoami(input)),
                "argument_not_locked_down",
                "{input}"
            );
        }
    }

    #[test]
    fn a_drive_path_attached_to_a_switch_is_refused_even_when_it_is_admin_only() {
        let file = format!(r"{}\cmd.exe", system32());
        for input in [format!("/out:{file}"), format!("-o={file}")] {
            assert!(whoami(&input).is_err(), "{input}");
        }
        assert_unproven(&[
            r"/out:D:\x\y.exe",
            r"-o=C:\Users\Public\a",
            r"-oC:\Users\Public\a",
        ]);
    }

    #[test]
    fn a_network_path_attached_to_a_switch_is_refused() {
        assert_unproven(&[r"/src:\\server\share\x", r"-I\\server\share\x"]);
    }

    #[test]
    fn a_missing_path_the_agent_could_create_is_refused() {
        assert_unproven(&[
            r"\f10-missing\run.exe",
            r"/out:\f10-missing\x",
            r"-o\f10-missing\x",
            r"C:\f10-missing\x.exe",
            r"C:\Windows f10\x.exe",
            r"\Windows f10\x.exe",
            r"f10-missing\x.exe",
        ]);
    }

    #[test]
    fn a_token_too_long_to_check_is_refused() {
        let long = "a".repeat(261);
        let rooted = format!(r"x\{long}");
        assert_unproven(&[long.as_str(), rooted.as_str()]);
    }

    #[test]
    fn a_wildcard_is_refused() {
        assert_unproven(&[
            r"C:\Windows\*.exe",
            "*.txt",
            r"C:\Windows\System32\drivers\etc\host?",
        ]);
    }

    #[test]
    fn a_bare_drive_or_drive_root_is_refused() {
        assert_unproven(&[
            r"C:\", "C:", "C:/", "/out:C:", r"\", "/", r"C:\.", "C:x.exe",
        ]);
    }

    #[test]
    fn an_interpreter_with_its_switches_inside_one_argument_is_refused() {
        crate::install_test_config();
        let folder = system32();
        for input in [
            "cmd /c dir",
            r"C:\Windows\System32\cmd.exe /c dir",
            "/tr:powershell.exe -c x",
        ] {
            assert_eq!(
                refusal_code(resolve(&args(&["sort", input]), Some(folder.as_str()))),
                "unsupported_interpreter",
                "{input}"
            );
        }
    }

    #[test]
    fn folders_are_refused() {
        let windows = system_root().to_string_lossy().into_owned();
        let system32 = system32();
        assert_unproven(&[windows.as_str(), system32.as_str(), ".", "..", "drivers"]);
    }

    #[test]
    fn resolve_holds_the_program_and_each_named_file() {
        assert_unproven(&[r"drivers\etc\hosts"]);
    }

    #[test]
    fn a_held_file_cannot_be_written_deleted_or_renamed_until_it_is_dropped() {
        let path = std::env::temp_dir().join(format!("f10-held-{}", std::process::id()));
        let other = path.with_extension("moved");
        std::fs::write(&path, "a").unwrap();
        let held = hold(&path, false, 0).unwrap();
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err());
        assert!(std::fs::rename(&path, &other).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert!(File::open(&path).is_ok());
        drop(held);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_held_folder_still_takes_writes_but_stays_where_it_is() {
        let dir = std::env::temp_dir().join(format!("f10-held-dir-{}", std::process::id()));
        let outside = dir.with_extension("outside");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&outside, "a").unwrap();
        let held = hold(&dir, true, 0).unwrap();
        std::fs::write(dir.join("new"), "a").unwrap();
        std::fs::rename(&outside, dir.join("moved-in")).unwrap();
        assert!(std::fs::rename(&dir, dir.with_extension("moved")).is_err());
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_check_answers_is_accepted_again_as_run_sends_it() {
        crate::install_test_config();
        let first = resolve(&args(&["hostname", r"drivers\etc\hosts"]), None)
            .unwrap_or_else(|r| panic!("{}", r.message));
        assert!(Path::new(&first.argv[1]).is_absolute(), "{}", first.argv[1]);
        let again =
            resolve(&first.argv, Some(&first.cwd)).unwrap_or_else(|r| panic!("{}", r.message));
        assert_eq!(again.argv, first.argv);
        assert_eq!(again.program_id, first.program_id);
    }

    #[test]
    fn a_held_program_still_starts() {
        let program = PathBuf::from(system32()).join("whoami.exe");
        let held = hold(&program, false, 0).unwrap();
        let status = std::process::Command::new(&program)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        drop(held);
        assert!(status.success());
    }

    #[test]
    fn the_added_launchers_are_refused_as_programs_and_arguments() {
        crate::install_test_config();
        let folder = system32();
        let f = Some(folder.as_str());
        for name in ["reg", "netsh", "diskshadow", "certutil", "deno", "bun"] {
            for argv in [args(&[name]), args(&["whoami", name])] {
                assert_eq!(
                    refusal_code(resolve(&argv, f)),
                    "unsupported_interpreter",
                    "{argv:?}"
                );
            }
        }
    }

    #[test]
    fn a_letter_the_caller_defined_never_reaches_the_command() {
        crate::install_test_config();
        let drive: PathBuf = system_root().components().take(2).collect();
        let Some(letter) = ('P'..='Y')
            .map(|l| format!("{l}:"))
            .find(|l| !Path::new(&format!(r"{l}\")).exists())
        else {
            return;
        };
        let subst = |args: &[&str]| {
            let tool = Path::new(&system32()).join("subst.exe");
            std::process::Command::new(tool)
                .args(args)
                .status()
                .unwrap()
                .success()
        };
        assert!(subst(&[&letter, drive.to_str().unwrap()]));
        let program = format!(r"{letter}\Windows\System32\whoami.exe");
        let run = resolve(&args(&[&program, "/all"]), None);
        let argument = prove(
            &format!(r"{letter}\Windows\System32\drivers\etc\hosts"),
            true,
        );
        assert!(subst(&[&letter, "/d"]));
        let run = run.unwrap_or_else(|r| panic!("{}", r.message));
        let real = Path::new(&system32()).join("whoami.exe");
        assert!(
            same_spelling(Path::new(&run.argv[0]), &real),
            "{}",
            run.argv[0]
        );
        assert_eq!(
            argument.err().map(|r| r.code),
            Some("argument_not_locked_down")
        );
    }

    #[test]
    fn a_program_files_program_is_held_with_its_folder() {
        crate::install_test_config();
        let exe = r"C:\Program Files\Windows Defender\MpCmdRun.exe";
        if !Path::new(exe).is_file() {
            return;
        }
        let run = resolve(&args(&[exe]), None).unwrap_or_else(|r| panic!("{}", r.message));
        assert!(same_spelling(Path::new(&run.argv[0]), Path::new(exe)));
        assert_eq!(run.held.len(), 2);
    }

    /// A junction whose target is a name outside every drive, which `mklink` cannot write.
    fn junction(link: &Path, target: &str) {
        use windows::Win32::System::IO::DeviceIoControl;
        std::fs::create_dir(link).unwrap();
        let folder = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(link)
            .unwrap();
        let name: Vec<u16> = target.encode_utf16().collect();
        let bytes = (name.len() * 2) as u16;
        // The mount point tag, the data's length, a reserved word, where the two names lie, then the names.
        let mut data = 0xA000_0003u32.to_le_bytes().to_vec();
        for field in [bytes + 12, 0, 0, bytes, bytes + 2, 0] {
            data.extend(field.to_le_bytes());
        }
        data.extend(name.iter().flat_map(|c| c.to_le_bytes()));
        data.extend([0; 4]);
        // SAFETY: the folder is open for the call; `data` is the length given.
        unsafe {
            DeviceIoControl(
                HANDLE(folder.as_raw_handle()),
                0x0009_00A4, // FSCTL_SET_REPARSE_POINT
                Some(data.as_ptr().cast()),
                data.len() as u32,
                None,
                0,
                None,
                None,
            )
        }
        .unwrap();
    }

    #[test]
    fn a_junction_to_a_name_outside_every_drive_is_not_followed() {
        let link = std::env::temp_dir().join(format!("rk-elevated-rpc-{}", std::process::id()));
        junction(&link, r"\RPC Control");
        let followed = stays_local(&link.join("x"));
        std::fs::remove_dir(&link).unwrap();
        assert!(!followed);
    }

    #[test]
    fn a_client_that_only_lets_itself_be_named_gets_its_own_reason() {
        use std::io::{Read, Write};
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT,
        };
        // SECURITY_IDENTIFICATION, then SECURITY_IMPERSONATION.
        for (level, expected) in [
            (0x0001_0000u32, Err("caller_identification_only")),
            (0x0002_0000, Ok(())),
        ] {
            let name = format!(r"\\.\pipe\rk-elevated-test-{}-{level}", std::process::id());
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            // SAFETY: a NUL-terminated name and no security attributes.
            let server = unsafe {
                CreateNamedPipeW(
                    PCWSTR(wide.as_ptr()),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_WAIT,
                    1,
                    64,
                    64,
                    0,
                    None,
                )
            };
            assert!(!server.is_invalid());
            let mut client = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(level)
                .open(&name)
                .unwrap();
            // SAFETY: the server handle just made. The client is connected already, which this reports as an error.
            unsafe { ConnectNamedPipe(server, None) }.ok();
            client.write_all(b"x").unwrap();
            // SAFETY: the handle is owned by nobody else; the file closes it.
            let mut server_file = unsafe { File::from_raw_handle(server.0) };
            server_file.read_exact(&mut [0]).unwrap();
            let seen = LookUp::Pipe(server.0 as isize)
                .act()
                .map(drop)
                .map_err(|r| r.code);
            assert_eq!(seen, expected);
        }
    }
}
