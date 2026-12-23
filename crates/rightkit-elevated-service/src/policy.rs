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

const MODULES_OFF: &str = "$PSModuleAutoloadingPreference='None'; ";

const LAUNCHERS: [&str; 46] = [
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

struct Shell {
    stems: &'static [&'static str],
    lead: &'static [&'static str],
    text_flags: &'static [&'static str],
    canon: &'static [&'static str],
    banned_words: &'static [&'static str],
    python: bool,
}

static SHELLS: [Shell; 4] = [
    Shell {
        stems: &["powershell"],
        lead: &["-NoProfile", "-NonInteractive"],
        text_flags: &["-Command", "-c"],
        canon: &["-NoProfile", "-NonInteractive", "-Command"],
        banned_words: &[
            "iex",
            "invoke-expression",
            "-encodedcommand",
            "-enc",
            "-ec",
            "-file",
            "frombase64string",
            "[scriptblock]::create",
        ],
        python: false,
    },
    Shell {
        stems: &["cmd"],
        lead: &["/d", "/s"],
        text_flags: &["/c"],
        canon: &["/d", "/s", "/c"],
        banned_words: &[],
        python: false,
    },
    Shell {
        stems: &["python*"],
        lead: &["-I"],
        text_flags: &["-c"],
        canon: &["-I", "-c"],
        banned_words: &[],
        python: true,
    },
    Shell {
        stems: &["node"],
        lead: &[],
        text_flags: &["-e", "--eval"],
        canon: &["-e"],
        banned_words: &[],
        python: false,
    },
];

const PROFILE_WORDS: [&str; 15] = [
    "%userprofile%",
    "%appdata%",
    "%localappdata%",
    "%homepath%",
    "%homedrive%",
    "%public%",
    "%onedrive%",
    "$home",
    "$env:userprofile",
    "$env:appdata",
    "$env:localappdata",
    "$env:homepath",
    "$env:onedrive",
    "$env:public",
    "getfolderpath",
];

const HASH_MAX: u64 = 256 * 1024 * 1024;

fn stem_is(stem: &str, entry: &str) -> bool {
    match entry.strip_suffix('*') {
        Some(prefix) => stem.starts_with(prefix),
        None => stem == entry,
    }
}

fn shell_for(stem: &str) -> Option<&'static Shell> {
    SHELLS
        .iter()
        .find(|s| s.stems.iter().any(|e| stem_is(stem, e)))
}

fn is_launcher(stem: &str) -> bool {
    LAUNCHERS.iter().any(|e| stem_is(stem, e))
}

fn names_interpreter(stem: &str) -> bool {
    shell_for(stem).is_some() || is_launcher(stem)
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
    let exact = SHELLS
        .iter()
        .flat_map(|s| s.stems.iter())
        .chain(LAUNCHERS.iter())
        .filter(|n| !n.ends_with('*'));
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
        return Ok(());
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

fn scan_paths(
    text: &str,
    cwd: &Path,
    whole: bool,
    python: bool,
    pins: &mut Vec<Pin>,
) -> Result<(), Refusal> {
    let mut flat = text.replace('/', "\\");
    if python {
        flat = flat.replace("\\\\", "\\");
    }
    let lower = flat.to_ascii_lowercase();
    if lower.contains("file:\\") {
        return Err(not_locked("a file: address is refused"));
    }
    let chars: Vec<char> = flat.chars().collect();
    let mut masked = chars.clone();
    let mut had_drive = false;
    for i in 0..chars.len().saturating_sub(1) {
        if chars[i] == '\\'
            && chars[i + 1] == '\\'
            && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'))
        {
            return Err(not_locked(
                "a network or device path (\\\\host\\share, \\\\?\\) is refused: only local files only administrators can change are allowed",
            ));
        }
    }

    for i in 0..chars.len().saturating_sub(2) {
        let starts = chars[i].is_ascii_alphabetic()
            && chars[i + 1] == ':'
            && chars[i + 2] == '\\'
            && (i == 0 || !chars[i - 1].is_alphanumeric());
        if !starts {
            continue;
        }
        let mut end = i;
        let mut depth = 0i32;
        while end < chars.len() && !ends_path(chars[end]) {
            match chars[end] {
                '(' => depth += 1,
                ')' if depth == 0 => break,
                ')' => depth -= 1,
                _ => {}
            }
            end += 1;
        }
        let segment: String = chars[i..end].iter().collect();
        had_drive = true;
        masked[i..end].fill(' ');
        let mut cuts: Vec<usize> = segment
            .char_indices()
            .filter(|(_, c)| *c == ' ')
            .map(|(at, _)| at)
            .collect();
        cuts.push(segment.len());
        let mut found = false;
        for cut in cuts.iter().rev() {
            let candidate = segment[..*cut].trim_end_matches([' ', '.']);
            if candidate.len() > 3 && std::fs::symlink_metadata(candidate).is_ok() {
                pin_existing(Path::new(candidate), pins)?;
                found = true;
                break;
            }
        }
        if !found {
            let whole_segment = segment.trim_end_matches([' ', '.']);
            if whole_segment.len() > 3 {
                creatable_only_by_admins(Path::new(whole_segment))?;
            }
        }
    }

    let drive: String = cwd.to_string_lossy().chars().take(2).collect();
    let masked: String = masked.into_iter().collect();
    let mut tokens: Vec<&str> = masked
        .split(|c: char| c.is_whitespace() || ends_path(c) || matches!(c, '(' | ')' | '=' | ':'))
        .filter(|t| !t.is_empty() && t.len() <= 260)
        .collect();
    if whole && !had_drive && flat.len() <= 260 {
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
        } else if !rooted && tail.split('\\').any(|part| part == "..") {
            creatable_only_by_admins(&candidate)?;
        }
    }
    Ok(())
}

fn inline_text<'a>(rest: &'a [String], shell: &Shell) -> Option<&'a str> {
    let same = |a: &str, set: &[&str]| set.iter().any(|f| f.eq_ignore_ascii_case(a));
    let mut at = 0;
    while rest.get(at).is_some_and(|a| same(a, shell.lead)) {
        at += 1;
    }
    let flag = rest.get(at)?;
    let text = rest.get(at + 1)?;
    (same(flag, shell.text_flags) && rest.len() == at + 2 && !text.is_empty())
        .then_some(text.as_str())
}

fn has_banned_word(text: &str, banned: &[&str]) -> bool {
    let lowered = text.to_ascii_lowercase();
    let words: Vec<&str> = lowered
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
        .collect();
    banned.iter().any(|b| {
        if b.len() > 6 {
            lowered.contains(b)
        } else {
            words.contains(b)
        }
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

    let looks_like_path = named.contains(['\\', '/', ':']);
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
            "only .exe programs run; a .bat, .cmd, .ps1 or script file is text nobody pinned (use powershell -Command <text>)",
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

    let stem_of = |p: &Path| {
        p.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let (stem, typed) = (stem_of(&program), stem_of(Path::new(named)));
    let mut names = vec![stem, typed];
    names.extend(identity_stem(&program).map(str::to_string));
    if names.iter().any(|n| is_launcher(n)) {
        return Err(refuse(
            "unsupported_interpreter",
            &format!(
                "{} cannot pin what this program would run; ask for the program itself, or powershell, cmd, python or node with inline text",
                config().app_name
            ),
        ));
    }
    let shell = names.iter().find_map(|n| shell_for(n));
    let data_tool = program
        .parent()
        .is_some_and(|dir| same_spelling(dir, &system_root().join("System32")))
        && names.iter().any(|n| DATA_TOOLS.contains(&n.as_str()));

    let rest = &argv[1..];
    let mut run = vec![program_text];
    let mut pins: Vec<Pin> = Vec::new();
    if let Some(shell) = shell {
        let text = inline_text(rest, shell).ok_or_else(|| {
            refuse(
                "unsupported_interpreter",
                "this program runs here only with inline text (powershell -Command <text>, cmd /c <text>, python -c <text>, node -e <text>); -File, -EncodedCommand, response files and script files are refused",
            )
        })?;
        if text.len() > 64 * 1024 {
            return Err(refuse("invalid", "the inline text is over 64 KB"));
        }
        if has_banned_word(text, shell.banned_words) {
            return Err(refuse(
                "unsupported_interpreter",
                "the text runs text from somewhere else (iex, Invoke-Expression, -EncodedCommand, -File, base64); write out what should run",
            ));
        }
        let lowered = text.to_ascii_lowercase();
        if PROFILE_WORDS.iter().any(|w| lowered.contains(w))
            || lowered.contains("~\\")
            || lowered.contains("~/")
        {
            return Err(not_locked(
                "the text names the owner's profile folders, which the agent can change",
            ));
        }
        scan_paths(text, &folder, false, shell.python, &mut pins)?;
        run.extend(shell.canon.iter().map(|s| s.to_string()));
        if shell.stems.contains(&"powershell") {
            if text.starts_with(MODULES_OFF) {
                run.push(text.to_string());
            } else {
                run.push(format!("{MODULES_OFF}{text}"));
            }
        } else {
            run.push(text.to_string());
        }
    } else {
        if !data_tool {
            for arg in rest {
                let stem = stem_of(Path::new(arg.trim_matches('"')));
                if arg.starts_with('@') || names_interpreter(&stem) || arg.contains("://") {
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
            scan_paths(arg, &folder, true, false, &mut pins)?;
        }
        run.extend(rest.iter().cloned());
    }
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
    let stem = Path::new(&argv[0])
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if stem == "cmd" && argv.len() == 5 && argv[1] == "/d" && argv[2] == "/s" && argv[3] == "/c" {
        return format!("\"{}\" /d /s /c \"{}\"", argv[0], argv[4]);
    }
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
