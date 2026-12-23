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

const MOVES_FOLDER: [&str; 11] = [
    "cd",
    "chdir",
    "sl",
    "pushd",
    "popd",
    "set-location",
    "push-location",
    "pop-location",
    "subst",
    "new-psdrive",
    "mklink",
];

const UNPROVABLE: [&str; 20] = [
    "chdir",
    "currentdirectory",
    "env:",
    "environ",
    "getenv",
    "process.env",
    "expand",
    "gettemp",
    "tempfile",
    "tmpdir",
    "homedir",
    "[char",
    "chr(",
    "fromcharcode",
    "join",
    "concat",
    "format(",
    "::format",
    "combine",
    "replace",
];

fn unproven() -> Refusal {
    not_locked(
        "the text holds a path this service cannot prove only administrators can change: write each path out in full, without variables, joined strings, wildcards, .. , a bare drive or a change of folder",
    )
}

fn prove_path(path: &str, pins: &mut Vec<Pin>) -> Result<(), Refusal> {
    if path.contains(['*', '?', '[', ']']) {
        return Err(unproven());
    }
    let path = Path::new(path.trim_end_matches([' ', '.']));
    if std::fs::symlink_metadata(path).is_ok() {
        pin_existing(path, pins)
    } else {
        creatable_only_by_admins(path)
    }
}

fn drive_at(chars: &[char], i: usize) -> bool {
    chars[i].is_ascii_alphabetic()
        && chars.get(i + 1) == Some(&':')
        && (i == 0 || !chars[i - 1].is_alphanumeric())
}

/// `divides`: a lone `/` here is python's or node's division, not the drive root.
fn prove_token(
    raw: &[char],
    cmd: bool,
    divides: bool,
    drive: &str,
    pins: &mut Vec<Pin>,
) -> Result<(), Refusal> {
    let flat: Vec<char> = raw
        .iter()
        .map(|&c| if c == '/' { '\\' } else { c })
        .collect();
    if let Some(at) = (0..flat.len()).find(|&i| drive_at(&flat, i)) {
        let path: String = flat[at..].iter().collect();
        return prove_path(&path, pins);
    }
    let at = flat.iter().rposition(|&c| c == ':').map_or(0, |i| i + 1);
    if flat.get(at) != Some(&'\\') {
        return Ok(());
    }
    let tail: String = flat[at..].iter().collect();
    let body = tail.trim_start_matches('\\');
    if body.is_empty() {
        return if raw[at..].contains(&'\\') || !divides {
            Err(unproven())
        } else {
            Ok(())
        };
    }
    let switch = cmd
        && raw[at] == '/'
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '?');
    if switch {
        return Ok(());
    }
    prove_path(&format!("{drive}\\{body}"), pins)
}

/// Fail-closed check of inline interpreter text: every path written in it must be literal,
/// whole and proven administrator-only, and nothing may build a path or move the folder.
fn prove_inline(text: &str, shell: &Shell, cwd: &Path, pins: &mut Vec<Pin>) -> Result<(), Refusal> {
    let powershell = shell.stems.contains(&"powershell");
    let cmd = shell.stems.contains(&"cmd");
    let body = if powershell {
        text.strip_prefix(MODULES_OFF).unwrap_or(text)
    } else {
        text
    };
    let body = if shell.python {
        body.replace("\\\\", "\\")
    } else {
        body.to_string()
    };
    let lower = body.to_ascii_lowercase().replace('/', "\\");
    let quoted = body.contains(['"', '\'']);
    let pathy = lower.contains('\\');
    let mut words = lower.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')));
    if body.contains(['$', '%', '`', '^', '~'])
        || body
            .chars()
            .any(|c| matches!(c, '\u{A0}' | '\u{2000}'..='\u{206F}' | '\u{3000}'))
        || (cmd && (body.contains('!') || (pathy && body.contains('\''))))
        || lower.contains("..")
        || UNPROVABLE.iter().any(|w| lower.contains(w))
        || words.any(|w| MOVES_FOLDER.contains(&w) || (powershell && quoted && w == "-f"))
        || (body.contains('+') && (quoted || pathy || lower.contains(':')))
        || (body.contains('#') && (quoted || pathy))
    {
        return Err(unproven());
    }

    let chars: Vec<char> = body.chars().collect();
    let flat: Vec<char> = chars
        .iter()
        .map(|&c| if c == '/' { '\\' } else { c })
        .collect();
    for i in 0..flat.len() {
        if !drive_at(&flat, i) {
            continue;
        }
        let first: String = flat[i + 2..]
            .iter()
            .skip(1)
            .take_while(|&&c| c != '\\' && c != ')' && !ends_path(c))
            .collect();
        if flat.get(i + 2) != Some(&'\\') || first.trim_matches([' ', '.']).is_empty() {
            return Err(unproven());
        }
    }

    let drive: String = cwd.to_string_lossy().chars().take(2).collect();
    let breaks = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | ')' | ',' | ';' | '|' | '&' | '=' | '<' | '>' | '{' | '}'
            )
    };
    let mut start = 0;
    let mut at = 0;
    while at <= chars.len() {
        let c = chars.get(at).copied();
        let mark = c.filter(|&c| c == '"' || (c == '\'' && !cmd));
        if c.is_some_and(|c| !breaks(c)) && mark.is_none() {
            at += 1;
            continue;
        }
        if start < at {
            if mark.is_some() {
                return Err(unproven());
            }
            let token = &chars[start..at];
            // A break that the program may read as part of the name would leave the path only
            // proven as far as the break.
            let more = chars.get(at + 1).is_some_and(|&n| !breaks(n));
            let cut = match c {
                Some('=' | '{' | '}' | '(') => true,
                Some(')') => more,
                Some(',' | ';') => cmd && more,
                _ => false,
            };
            if cut && token.iter().any(|&c| c == '\\' || c == '/') {
                return Err(unproven());
            }
            let divides = !powershell && !cmd;
            prove_token(token, cmd, divides, &drive, pins)?;
        }
        if let Some(mark) = mark {
            let close = chars[at + 1..]
                .iter()
                .position(|&c| c == mark)
                .map(|n| at + 1 + n)
                .ok_or_else(unproven)?;
            let rest = &chars[close + 1..];
            let joined = rest.first().is_some_and(|&c| !breaks(c))
                || rest
                    .iter()
                    .find(|c| !c.is_whitespace())
                    .is_some_and(|&c| c == '"' || (c == '\'' && !cmd));
            if joined {
                return Err(unproven());
            }
            prove_token(&chars[at + 1..close], false, false, &drive, pins)?;
            at = close;
        }
        at += 1;
        start = at;
    }
    Ok(())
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
        prove_inline(text, shell, &folder, &mut pins)?;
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
    fn command_line_wraps_cmd_text_as_one_quoted_string() {
        assert_eq!(
            command_line(&args(&[
                r"C:\Windows\System32\cmd.exe",
                "/d",
                "/s",
                "/c",
                "echo a b"
            ])),
            r#""C:\Windows\System32\cmd.exe" /d /s /c "echo a b""#
        );
    }

    #[test]
    fn command_line_takes_the_cmd_form_only_for_its_exact_shape() {
        assert_eq!(
            command_line(&args(&["cmd", "/c", "x y"])),
            r#""cmd" /c "x y""#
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
    fn powershell_text_that_runs_other_text_is_flagged() {
        let banned = SHELLS[0].banned_words;
        assert!(has_banned_word("Invoke-Expression 'x'", banned));
        assert!(has_banned_word("iex 'Write-Output 1'", banned));
        assert!(has_banned_word("powershell -enc abc", banned));
        assert!(has_banned_word(
            "[System.Convert]::FromBase64String('eA==')",
            banned
        ));
        assert!(has_banned_word("[ScriptBlock]::Create('x')", banned));
    }

    #[test]
    fn banned_words_match_whole_words_only() {
        let banned = SHELLS[0].banned_words;
        assert!(!has_banned_word("Get-Index", banned));
        assert!(!has_banned_word("Get-ChildItem -Recurse", banned));
    }

    #[test]
    fn launchers_and_interpreters_are_recognised_by_name() {
        assert!(is_launcher("wscript"));
        assert!(is_launcher("powershell_ise"));
        assert!(!is_launcher("cmd"));
        assert!(!is_launcher("sort"));
        assert!(names_interpreter("py"));
        assert!(names_interpreter("python311"));
        assert!(names_interpreter("cmd"));
        assert!(!names_interpreter("sort"));
    }

    #[test]
    fn python_matches_by_prefix_and_powershell_ise_is_not_a_shell() {
        assert_eq!(shell_for("python311").map(|s| s.python), Some(true));
        assert!(shell_for("powershell_ise").is_none());
        assert!(shell_for("node").is_some_and(|s| !s.python));
    }

    #[test]
    fn powershell_runs_only_inline_text_after_its_leading_switches() {
        let ps = &SHELLS[0];
        assert_eq!(
            inline_text(&args(&["-Command", "Get-Date"]), ps),
            Some("Get-Date")
        );
        assert_eq!(
            inline_text(
                &args(&["-noprofile", "-noninteractive", "-COMMAND", "x"]),
                ps
            ),
            Some("x")
        );
        assert_eq!(inline_text(&args(&["-NoLogo", "-Command", "x"]), ps), None);
        assert_eq!(inline_text(&args(&["-File", "x.ps1"]), ps), None);
        assert_eq!(inline_text(&args(&["-EncodedCommand", "ZQBj"]), ps), None);
        assert_eq!(inline_text(&args(&["-Command", ""]), ps), None);
        assert_eq!(inline_text(&args(&["-Command"]), ps), None);
        assert_eq!(inline_text(&args(&["-Command", "a", "extra"]), ps), None);
    }

    #[test]
    fn cmd_python_and_node_take_one_inline_text_argument() {
        assert_eq!(
            inline_text(&args(&["/d", "/s", "/c", "dir"]), &SHELLS[1]),
            Some("dir")
        );
        assert_eq!(inline_text(&args(&["/k", "dir"]), &SHELLS[1]), None);
        assert_eq!(
            inline_text(&args(&["-I", "-c", "print(1)"]), &SHELLS[2]),
            Some("print(1)")
        );
        assert_eq!(inline_text(&args(&["-m", "pip"]), &SHELLS[2]), None);
        assert_eq!(inline_text(&args(&["-e", "1+1"]), &SHELLS[3]), Some("1+1"));
        assert_eq!(inline_text(&args(&["script.js"]), &SHELLS[3]), None);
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
                scan_paths(text, cwd, false, false, &mut pins)
                    .err()
                    .map(|r| r.code),
                Some("argument_not_locked_down"),
                "{text}"
            );
        }
    }

    #[test]
    fn scan_paths_still_refuses_a_network_path_escaped_for_python() {
        let cwd = Path::new(r"C:\Windows\System32");
        let mut pins = Vec::new();
        let text = r"print(open('\\\\server\\share\\x.txt').read())";
        assert_eq!(
            scan_paths(text, cwd, false, true, &mut pins)
                .err()
                .map(|r| r.code),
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
                false,
                false,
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
        assert_eq!(
            refusal_code(resolve(
                &args(&["powershell", "-Command", "Get-ChildItem $env:USERPROFILE"]),
                f
            )),
            "argument_not_locked_down"
        );
        let big = format!("Write-Output {}", "a".repeat(64 * 1024));
        assert_eq!(
            refusal_code(resolve(&args(&["powershell", "-Command", big.as_str()]), f)),
            "invalid"
        );
    }

    #[test]
    fn resolve_wraps_powershell_text_and_resolving_its_output_again_is_stable() {
        crate::install_test_config();
        let folder = system32();
        let first = resolved(resolve(
            &args(&["powershell", "-Command", "Get-Date"]),
            Some(folder.as_str()),
        ));
        assert!(
            first.argv[0]
                .to_ascii_lowercase()
                .ends_with(r"\powershell.exe")
        );
        assert_eq!(
            &first.argv[1..4],
            &["-NoProfile", "-NonInteractive", "-Command"]
        );
        assert_eq!(
            first.argv[4],
            "$PSModuleAutoloadingPreference='None'; Get-Date"
        );
        assert!(first.cwd.to_ascii_lowercase().ends_with(r"\system32"));
        let second = resolved(resolve(&first.argv, Some(first.cwd.as_str())));
        assert_eq!(second.argv, first.argv);
        assert_eq!(second.program_id, first.program_id);
    }

    #[test]
    fn resolve_refuses_a_user_file_named_by_splitting_its_drive_letter() {
        // A script the agent can write under C:\Users must not be reachable by writing the drive
        // root and the rest of the path as two strings. The file does not need to exist.
        crate::install_test_config();
        let folder = system32();
        for text in [
            r". ('C:\'+'Users\Public\run.ps1')",
            r". ('C:\'+'Users\f10-probe\run.ps1')",
            r"& ('C:\' + 'Users\Public\run.ps1')",
        ] {
            assert_eq!(
                refusal_code(resolve(
                    &args(&["powershell", "-Command", text]),
                    Some(folder.as_str())
                )),
                "argument_not_locked_down",
                "{text}"
            );
        }
    }

    #[test]
    fn resolve_refuses_inline_text_whose_paths_cannot_be_proven() {
        crate::install_test_config();
        let folder = system32();
        let powershell: &[&str] = &[
            r"Get-ChildItem C:\",
            "Get-ChildItem C:",
            "Get-ChildItem C:/",
            r"Get-ChildItem 'C:\'",
            r#"Get-ChildItem "  C:\  ""#,
            r"Get-ChildItem C:\.",
            r". C:run.ps1",
            r". ('C:' + '\Users\Public\run.ps1')",
            r". (Join-Path 'C:\Windows' 'Temp\run.ps1')",
            r". ('C:\Windows' 'Temp\run.ps1')",
            r". C:\Windows\'Temp'\run.ps1",
            r". 'C:\Windows'\Temp\run.ps1",
            r". 'C:\Windows f10\run.ps1'",
            r". '\Windows f10\run.ps1'",
            r". \f10-missing\run.ps1",
            r". \",
            "Get-ChildItem '/'",
            r". \Windows=f10\run.ps1",
            r". C:\Windows\Tem*\run.ps1",
            r". C:\Windows\T[e]mp\run.ps1",
            r". \\server\share\run.ps1",
            r". //server/share/run.ps1",
            r". \\?\C:\Users\Public\run.ps1",
            r". \\.\C:\Users\Public\run.ps1",
            r". C:/Users/Public/run.ps1",
            r". /f10-missing/run.ps1",
            r". $env:TEMP\run.ps1",
            r". %TEMP%\run.ps1",
            r". $PSScriptRoot\run.ps1",
            r". (gi env:TEMP).Value",
            r"Set-Location \; . Users\Public\run.ps1",
            r"sl \Users; . .\run.ps1",
            r"pushd \Users\Public; . .\run.ps1",
            r"cd ..; . .\run.ps1",
        ];
        let cmd: &[&str] = &[
            r"cd C:\ & x",
            r"cd\ & Users\Public\run.exe",
            r"pushd \Users\Public & run.exe",
            r"%TEMP%\run.exe",
            r"C:run.exe",
            r#"C:\Windows\"Temp"\run.exe"#,
            r"C:\Win^dows\Temp\run.exe",
            r"type C:\Windows)f10\run.exe",
        ];
        for (shell, flag, texts) in [("powershell", "-Command", powershell), ("cmd", "/c", cmd)] {
            for text in texts {
                assert_eq!(
                    refusal_code(resolve(&args(&[shell, flag, text]), Some(folder.as_str()))),
                    "argument_not_locked_down",
                    "{shell}: {text}"
                );
            }
        }
    }

    #[test]
    fn prove_inline_still_accepts_plain_and_administrator_only_text() {
        crate::install_test_config();
        let cwd = PathBuf::from(system32());
        let file = format!(r"{}\cmd.exe", system32());
        // The number is the entry in SHELLS: powershell, cmd, python, node.
        let cases = [
            (0, "Get-Date".to_string()),
            (0, format!("{MODULES_OFF}Get-Date")),
            (0, "Write-Output hello".to_string()),
            (0, "Get-ChildItem -Recurse".to_string()),
            (0, format!("Get-Content '{file}'")),
            (1, "dir".to_string()),
            (1, "dir /b".to_string()),
            (1, "echo a b".to_string()),
            (1, "echo hello world".to_string()),
            (1, format!(r#"type "{file}""#)),
            (1, format!("type {file}")),
            (2, "print(1)".to_string()),
            (3, "1+1".to_string()),
        ];
        for (shell, text) in cases {
            let mut pins = Vec::new();
            if let Err(refusal) = prove_inline(&text, &SHELLS[shell], &cwd, &mut pins) {
                panic!("{text}: {}", refusal.message);
            }
        }
    }
}
