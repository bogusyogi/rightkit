use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};

use rightkit_fs::digest::{Sha256Hasher, sha256_reader};
use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};
use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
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
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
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

const DATA_TOOLS: [&str; 26] = [
    "arp",
    "attrib",
    "driverquery",
    "findstr",
    "fsutil",
    "getmac",
    "gpupdate",
    "hostname",
    "icacls",
    "ipconfig",
    "net",
    "net1",
    "netstat",
    "nslookup",
    "ping",
    "robocopy",
    "route",
    "shutdown",
    "systeminfo",
    "takeown",
    "taskkill",
    "tasklist",
    "tracert",
    "where",
    "whoami",
    "xcopy",
];

const LAUNCHERS: [&str; 50] = [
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
];

const HASH_MAX: u64 = 256 * 1024 * 1024;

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
}

fn file_hash(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > HASH_MAX {
        return None;
    }
    sha256_reader(&mut file).ok()
}

fn pin_file(path: &Path) -> Option<Pin> {
    Some(Pin {
        path: path.to_str()?.to_ascii_lowercase(),
        id: file_id(path)?,
        hash: file_hash(path)?,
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

/// The most files and folders a directory argument may hold, at every depth together.
const DIR_ENTRIES: usize = 256;

fn agent_can_change(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_attributes() & ATTR_REPARSE_POINT != 0)
        .unwrap_or(true)
        || writable_by_others(path, STRICT)
}

/// Pins the name and identity of everything under `dir`, so the approval covers what the folder
/// stands for. The walk is whole or the folder is refused: more than `cap` entries, an entry
/// `changeable` says is not administrator-only, or one that cannot be read.
fn bind_contents(
    dir: &Path,
    cap: usize,
    changeable: &dyn Fn(&Path) -> bool,
    pins: &mut Vec<Pin>,
) -> Result<(), Refusal> {
    let unread = || not_locked("a folder the command names cannot be read in full");
    let mut folders = vec![dir.to_path_buf()];
    let mut count = 0usize;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(|_| unread())? {
            let path = entry.map_err(|_| unread())?.path();
            count += 1;
            if count > cap {
                return Err(not_locked(
                    "a folder the command names holds too much to be checked and bound to the approval; name the files instead",
                ));
            }
            if changeable(&path) {
                return Err(not_locked(
                    "a folder the command names holds a file, folder or link that is not one only administrators can change",
                ));
            }
            let is_dir = std::fs::symlink_metadata(&path)
                .map_err(|_| unread())?
                .is_dir();
            let id = if is_dir {
                "dir".to_string()
            } else {
                file_id(&path).ok_or_else(unread)?
            };
            pins.push(Pin {
                path: path.to_str().ok_or_else(unread)?.to_ascii_lowercase(),
                id,
                hash: String::new(),
            });
            if is_dir {
                folders.push(path);
            }
        }
    }
    Ok(())
}

fn pin_existing(typed: &Path, pins: &mut Vec<Pin>) -> Result<(), Refusal> {
    let canonical = typed
        .canonicalize()
        .ok()
        .and_then(|p| plain(&p))
        .ok_or_else(|| {
            not_locked("a path in the command cannot be resolved to a local file or folder")
        })?;
    if !same_spelling(&canonical, &lexical(typed)) {
        return Err(not_locked(
            "a path in the command goes through a link, a short name or a .. that leaves its folder",
        ));
    }
    let is_dir = canonical.is_dir();
    if !locked_down(&canonical, is_dir) {
        return Err(not_locked(
            "every file or folder the command names must be one only Administrators, SYSTEM and TrustedInstaller can change (for example under C:\\Windows or C:\\Program Files): the agent could change it after the owner approves, and the new contents would run as administrator",
        ));
    }
    if is_dir {
        pins.push(Pin {
            path: canonical.to_string_lossy().to_ascii_lowercase(),
            id: "dir".to_string(),
            hash: String::new(),
        });
        return bind_contents(&canonical, DIR_ENTRIES, &agent_can_change, pins);
    }
    let pin = pin_file(&canonical).ok_or_else(|| {
        not_locked(
            "a file the command names cannot be read, or is over 256 MB, so it cannot be pinned",
        )
    })?;
    pins.push(pin);
    Ok(())
}

fn creatable_only_by_admins(typed: &Path) -> Result<(), Refusal> {
    let clean = lexical(typed);
    let mut up = clean.parent();
    while let Some(dir) = up {
        if std::fs::symlink_metadata(dir).is_ok() {
            let canonical = dir
                .canonicalize()
                .ok()
                .and_then(|p| plain(&p))
                .filter(|p| p.is_dir())
                .ok_or_else(|| not_locked("a path in the command cannot be resolved"))?;
            return if locked_down(&canonical, true) {
                Ok(())
            } else {
                Err(not_locked(
                    "a path in the command is in a folder the agent could create files in; it must be in one only Administrators, SYSTEM and TrustedInstaller can change, or already exist in one",
                ))
            };
        }
        up = dir.parent();
    }
    Err(not_locked("a path in the command cannot be resolved"))
}

fn ends_path(c: char) -> bool {
    matches!(
        c,
        '"' | '\''
            | '<'
            | '>'
            | '|'
            | '*'
            | '?'
            | ';'
            | ','
            | '&'
            | '^'
            | '`'
            | '%'
            | '$'
            | '\t'
            | '\r'
            | '\n'
    )
}

const PATH_MAX: usize = 260;

/// Proves a path as written. The longest existing part before a space is pinned, and unless that
/// is the whole path, the whole is proven too. A path that does not exist passes only when its
/// nearest existing folder is strictly locked down: nobody but administrators can add a file or a
/// folder there, or swap a folder above it, so it cannot appear after this check.
fn prove_segment(segment: &str, pins: &mut Vec<Pin>) -> Result<(), Refusal> {
    let whole = segment.trim_end_matches([' ', '.']);
    let mut cuts: Vec<usize> = whole.match_indices(' ').map(|(at, _)| at).collect();
    cuts.push(whole.len());
    for cut in cuts.iter().rev() {
        let candidate = whole[..*cut].trim_end_matches([' ', '.']);
        if candidate.len() > 3 && std::fs::symlink_metadata(candidate).is_ok() {
            pin_existing(Path::new(candidate), pins)?;
            if candidate.len() == whole.len() {
                return Ok(());
            }
            break;
        }
    }
    creatable_only_by_admins(Path::new(whole))
}

/// Where the path that starts at `from` ends.
fn path_end(chars: &[char], from: usize) -> usize {
    let mut depth = 0i32;
    let mut end = from;
    while end < chars.len() && !ends_path(chars[end]) {
        match chars[end] {
            '(' => depth += 1,
            ')' if depth == 0 => break,
            ')' => depth -= 1,
            _ => {}
        }
        end += 1;
    }
    end
}

fn starts_value(c: char) -> bool {
    c.is_whitespace() || ends_path(c) || matches!(c, '=' | ':' | '(' | ')')
}

fn bare_root() -> Refusal {
    not_locked(
        "a bare drive, a drive root or a drive-relative path is refused: it is never one only administrators can change",
    )
}

/// Every path an argument is or holds must be proven administrator-only.
fn scan_paths(text: &str, cwd: &Path, pins: &mut Vec<Pin>) -> Result<(), Refusal> {
    if text == "/?" || text == "-?" {
        return Ok(());
    }
    let flat = text.replace('/', "\\");
    let lower = flat.to_ascii_lowercase();
    if lower.contains("file:\\") {
        return Err(not_locked("a file: address is refused"));
    }
    if flat.contains("\\\\") {
        return Err(not_locked(
            "a network or device path (\\\\host\\share, \\\\?\\) is refused, also when it is attached to a switch",
        ));
    }
    if flat.contains(['*', '?']) {
        return Err(not_locked(
            "a wildcard is refused: what it matches cannot be pinned",
        ));
    }
    let typed: Vec<char> = text.chars().collect();
    let chars: Vec<char> = flat.chars().collect();
    let drive: String = cwd.to_string_lossy().chars().take(2).collect();
    let switch = matches!(typed.first(), Some('-' | '/'));
    let name_char = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');

    // `X:`, whatever is written before it.
    for i in 0..chars.len() {
        if !chars[i].is_ascii_alphabetic() || chars.get(i + 1) != Some(&':') {
            continue;
        }
        let at_start = i == 0 || starts_value(chars[i - 1]);
        if chars.get(i + 2) != Some(&'\\') {
            if at_start || i + 2 == chars.len() {
                return Err(bare_root());
            }
            continue;
        }
        let end = path_end(&chars, i);
        let first: String = chars[i + 3..end.max(i + 3)]
            .iter()
            .take_while(|&&c| c != '\\')
            .collect();
        if first.trim_matches([' ', '.']).is_empty() {
            return Err(bare_root());
        }
    }

    let mut masked = chars.clone();
    let mut had_drive = false;
    let mut covered = 0;
    for i in 0..chars.len() {
        let drive_path = chars[i].is_ascii_alphabetic()
            && chars.get(i + 1) == Some(&':')
            && chars.get(i + 2) == Some(&'\\');
        if drive_path {
            let end = path_end(&chars, i);
            let segment: String = chars[i..end].iter().collect();
            prove_segment(&segment, pins)?;
            // `;`, `,`, `&` and the like are legal in names: the rest as written is proven too.
            if end < chars.len() {
                let rest: String = chars[i..].iter().collect();
                prove_segment(&rest, pins)?;
            }
            had_drive = true;
            covered = covered.max(end);
            masked[i..end].fill(' ');
            // Glued to a switch or a word (`/out:\x`), it may also be read from the root.
            if i > 0 && !starts_value(chars[i - 1]) {
                let rest: String = chars[i + 2..end].iter().collect();
                prove_segment(&format!("{drive}{rest}"), pins)?;
            }
            continue;
        }
        if chars[i] != '\\' || (i < covered && chars[i - 1] == ')') {
            continue;
        }
        // A path from the root: at the start, after a separator of values, or glued to a switch.
        let after_drive = i >= 2 && chars[i - 1] == ':' && chars[i - 2].is_ascii_alphabetic();
        let glued = switch && i > 1 && chars[1..i].iter().all(name_char);
        if after_drive || !(i == 0 || starts_value(chars[i - 1]) || glued) {
            continue;
        }
        let named = chars[i + 1..].iter().take_while(|c| name_char(c)).count();
        let is_switch = typed[i] == '/'
            && named > 0
            && chars
                .get(i + 1 + named)
                .is_none_or(|&c| c.is_whitespace() || matches!(c, ':' | '='));
        if is_switch {
            continue;
        }
        let end = chars[i..]
            .iter()
            .position(|&c| c == ':')
            .map_or(chars.len(), |n| i + n)
            .min(path_end(&chars, i));
        let segment: String = chars[i..end].iter().collect();
        if segment.trim_matches(['\\', ' ', '.']).is_empty() {
            return Err(bare_root());
        }
        prove_segment(&format!("{drive}{segment}"), pins)?;
        if chars.get(end).is_some_and(|&c| c != ':') {
            let rest: String = chars[i..].iter().collect();
            prove_segment(&format!("{drive}{rest}"), pins)?;
        }
    }

    let masked: String = masked.into_iter().collect();
    let mut tokens: Vec<&str> = masked
        .split(|c: char| c.is_whitespace() || ends_path(c) || matches!(c, '(' | ')' | '=' | ':'))
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.iter().any(|t| t.len() > PATH_MAX)
        || (!had_drive && flat.len() > PATH_MAX && flat.contains('\\'))
    {
        return Err(not_locked(
            "a part of an argument is too long to be checked as a path",
        ));
    }
    if !had_drive && flat.len() <= PATH_MAX {
        tokens.push(flat.as_str());
    }
    for token in tokens {
        let (rooted, tail) = match token.strip_prefix('\\') {
            Some(tail) => (true, tail),
            None => (false, token),
        };
        if tail.is_empty() {
            continue;
        }
        let candidate = if rooted {
            PathBuf::from(format!("{drive}\\{tail}"))
        } else {
            cwd.join(tail)
        };
        if std::fs::symlink_metadata(&candidate).is_ok() {
            pin_existing(&candidate, pins)?;
        } else if !rooted && (tail.contains('\\') || tail == "..") {
            creatable_only_by_admins(&candidate)?;
        }
    }
    Ok(())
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

pub fn resolve(argv: &[String], cwd: Option<&str>) -> Result<Resolved, Refusal> {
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

    let folder = match cwd {
        None | Some("") => system_root().join("System32"),
        Some(cwd) => PathBuf::from(cwd),
    };
    let folder = folder
        .canonicalize()
        .ok()
        .and_then(|p| plain(&p))
        .filter(|p| p.is_dir())
        .ok_or_else(folder_unsafe)?;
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
    let program = candidate
        .canonicalize()
        .ok()
        .and_then(|p| plain(&p))
        .ok_or_else(|| refuse("program_unknown", "the program does not exist"))?;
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
    let program_pin = pin_file(&program).ok_or_else(program_unsafe)?;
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
    let data_tool = program
        .parent()
        .is_some_and(|dir| same_spelling(dir, &system_root().join("System32")))
        && names.iter().any(|n| DATA_TOOLS.contains(&n.as_str()));

    let rest = &argv[1..];
    let mut run = vec![program_text];
    let mut pins: Vec<Pin> = Vec::new();
    if !data_tool {
        for arg in rest {
            if arg.starts_with('@') || holds_launcher(arg) || arg.contains("://") {
                return Err(refuse(
                    "unsupported_interpreter",
                    &format!(
                        "this program may not be given a response file (@file), another interpreter or program to start, or a web address: {} cannot pin what it would then run",
                        config().app_name
                    ),
                ));
            }
        }
    }
    for arg in rest {
        scan_paths(arg, &folder, &mut pins)?;
    }
    run.extend(rest.iter().cloned());
    pins.sort_by(|a, b| a.path.cmp(&b.path));
    pins.dedup_by(|a, b| a.path == b.path && a.id == b.id && a.hash == b.hash);
    let program_id = pins_digest(&program_pin, &pins);
    let cwd = folder.to_str().ok_or_else(folder_unsafe)?.to_string();
    Ok(Resolved {
        argv: run,
        cwd,
        program_id,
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
        }
    }

    fn refusal_code(result: Result<Resolved, Refusal>) -> &'static str {
        match result {
            Ok(_) => panic!("expected a refusal, the command resolved"),
            Err(refusal) => refusal.code,
        }
    }

    fn resolved(result: Result<Resolved, Refusal>) -> Resolved {
        match result {
            Ok(resolved) => resolved,
            Err(refusal) => panic!(
                "expected the command to resolve: {} ({})",
                refusal.message, refusal.code
            ),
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
    fn ends_path_stops_on_shell_and_quote_characters_only() {
        assert!(ends_path('"') && ends_path('|') && ends_path('&') && ends_path('%'));
        assert!(!ends_path('a'));
        assert!(!ends_path('\\'));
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
    fn scan_paths_refuses_network_device_and_file_addresses() {
        let cwd = Path::new(r"C:\Windows\System32");
        let mut pins = Vec::new();
        for text in [
            r"type \\server\share\x.txt",
            r"type \\?\C:\Windows\win.ini",
            "type file:///C:/Windows/win.ini",
        ] {
            assert_eq!(
                scan_paths(text, cwd, &mut pins).err().map(|r| r.code),
                Some("argument_not_locked_down"),
                "{text}"
            );
        }
    }

    #[test]
    fn scan_paths_still_refuses_a_network_path_with_doubled_backslashes() {
        let cwd = Path::new(r"C:\Windows\System32");
        let mut pins = Vec::new();
        let text = r"print(open('\\\\server\\share\\x.txt').read())";
        assert_eq!(
            scan_paths(text, cwd, &mut pins).err().map(|r| r.code),
            Some("argument_not_locked_down")
        );
    }

    #[test]
    fn scan_paths_pins_nothing_for_plain_words() {
        let mut pins = Vec::new();
        assert!(
            scan_paths(
                "echo hello world",
                Path::new(r"C:\Windows\System32"),
                &mut pins
            )
            .is_ok()
        );
        assert!(pins.is_empty());
    }

    #[test]
    fn a_file_the_agent_can_change_is_not_pinned() {
        crate::install_test_config();
        let mut pins = Vec::new();
        let exe = std::env::current_exe().unwrap();
        let result = pin_existing(&exe, &mut pins);
        assert!(matches!(result, Err(ref r) if r.code == "argument_not_locked_down"));
        assert!(pins.is_empty());
    }

    #[test]
    fn an_administrator_only_file_is_pinned_by_path_identity_and_hash() {
        crate::install_test_config();
        let mut pins = Vec::new();
        let cmd = PathBuf::from(system32()).join("cmd.exe");
        pin_existing(&cmd, &mut pins).unwrap_or_else(|r| panic!("{}", r.message));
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
        let hash = file_hash(&cmd).expect("cmd.exe can be hashed");
        assert_eq!(hash.len(), 64);
        assert_eq!(file_hash(&cmd), Some(hash));
    }

    #[test]
    fn file_identity_and_pin_are_absent_for_folders_and_missing_paths() {
        let folder = PathBuf::from(system32());
        assert_eq!(file_id(&folder), None);
        let missing = Path::new(r"C:\f10-missing\none.exe");
        assert_eq!(file_id(missing), None);
        assert!(pin_file(missing).is_none());
    }

    #[test]
    fn identity_stem_names_a_known_program_and_nothing_else() {
        assert_eq!(
            identity_stem(&PathBuf::from(system32()).join("cmd.exe")),
            Some("cmd")
        );
        let hosts = PathBuf::from(system_root())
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
        let first = resolved(resolve(&args(&["whoami", "/all"]), Some(folder.as_str())));
        assert!(
            first.argv[0]
                .to_ascii_lowercase()
                .ends_with(r"\system32\whoami.exe")
        );
        assert_eq!(&first.argv[1..], &["/all"]);
        assert!(first.cwd.to_ascii_lowercase().ends_with(r"\system32"));
        let second = resolved(resolve(&first.argv, Some(first.cwd.as_str())));
        assert_eq!(second.argv, first.argv);
        assert_eq!(second.program_id, first.program_id);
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
    fn a_drive_path_attached_to_a_switch_is_checked_as_written() {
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
    fn switches_and_administrator_only_paths_attached_to_them_are_accepted() {
        let file = format!(r"{}\cmd.exe", system32());
        for input in [
            "/all".to_string(),
            "/?".to_string(),
            format!("/out:{file}"),
            format!("-o={file}"),
        ] {
            resolved(whoami(&input));
        }
    }

    fn tree(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("f10-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("inner")).unwrap();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        std::fs::write(root.join("inner").join("user.txt"), "b").unwrap();
        root
    }

    #[test]
    fn a_folder_with_a_descendant_the_agent_can_change_is_refused() {
        let root = tree("writable");
        let mut pins = Vec::new();
        let one = |p: &Path| p.ends_with("user.txt");
        let injected = bind_contents(&root, DIR_ENTRIES, &one, &mut pins);
        let real = bind_contents(&root, DIR_ENTRIES, &agent_can_change, &mut pins);
        std::fs::remove_dir_all(&root).unwrap();
        for result in [injected, real] {
            assert!(matches!(result, Err(ref r) if r.code == "argument_not_locked_down"));
        }
    }

    #[test]
    fn a_folder_over_the_entry_cap_is_refused_and_one_at_the_cap_is_bound() {
        let root = tree("cap");
        let none = |_: &Path| false;
        let mut pins = Vec::new();
        let over = bind_contents(&root, 2, &none, &mut Vec::new());
        let at = bind_contents(&root, 3, &none, &mut pins);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(matches!(over, Err(ref r) if r.code == "argument_not_locked_down"));
        assert!(at.is_ok());
        assert_eq!(pins.len(), 3);
    }

    #[test]
    fn system_folders_given_as_arguments_are_refused() {
        let windows = system_root().to_string_lossy().into_owned();
        let system32 = system32();
        assert_unproven(&[windows.as_str(), system32.as_str(), "."]);
    }
}
