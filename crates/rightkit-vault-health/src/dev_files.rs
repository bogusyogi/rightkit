//! Development-file scan: `.env` files, private keys, credential files and expired tokens under the roots the owner chose.
//! A file's first 64 KiB are read only to classify it. Content is never returned, logged or kept. Symbolic links are not
//! followed, the walk stays inside the roots, and every walk is bounded in entries and depth.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

const MAX_READ_BYTES: usize = 64 * 1024;
const MAX_ROOTS: usize = 64;
const SKIPPED_DIRS: &[&str] = &[".git", "node_modules", "target"];
const CREDENTIAL_NAMES: &[&str] = &[
    "credentials",
    "credentials.json",
    ".netrc",
    "_netrc",
    ".git-credentials",
];

/// Why a scan could not finish. Fixed text: no path and no file content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ScanError {
    #[error("no root was chosen")]
    NoRoots,
    #[error("too many roots were chosen")]
    TooManyRoots,
    #[error("a chosen root is not a real directory")]
    BadRoot,
    #[error("the scan reached its entry limit")]
    TooManyEntries,
    #[error("the scan reached its depth limit")]
    TooDeep,
    #[error("a directory or file could not be read")]
    Io,
    #[error("the system clock is unavailable")]
    Clock,
}

/// The directories the owner chose to scan. Built once, with each root resolved and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    roots: Vec<PathBuf>,
}

impl Consent {
    /// Builds consent from explicit roots. Each must be a real directory, not a symbolic link. A root inside another
    /// chosen root is dropped, so no file is visited twice.
    pub fn new(roots: Vec<PathBuf>) -> Result<Consent, ScanError> {
        if roots.is_empty() {
            return Err(ScanError::NoRoots);
        }
        if roots.len() > MAX_ROOTS {
            return Err(ScanError::TooManyRoots);
        }
        let mut resolved = Vec::with_capacity(roots.len());
        for root in &roots {
            let meta = fs::symlink_metadata(root).map_err(|_| ScanError::BadRoot)?;
            if !meta.is_dir() {
                return Err(ScanError::BadRoot);
            }
            resolved.push(fs::canonicalize(root).map_err(|_| ScanError::BadRoot)?);
        }
        resolved.sort();
        resolved.dedup();
        let kept: Vec<PathBuf> = resolved
            .iter()
            .filter(|r| {
                !resolved
                    .iter()
                    .any(|other| other != *r && r.starts_with(other))
            })
            .cloned()
            .collect();
        Ok(Consent { roots: kept })
    }

    /// The canonical roots a scan may enter, sorted, with no root inside another.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }
}

/// Bounds for one scan. A scan that reaches either bound fails rather than returning a partial list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Directory entries read across all roots.
    pub max_entries: usize,
    /// Directory levels below each root.
    pub max_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_entries: 100_000,
            max_depth: 32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    /// A `.env` or `.env.*` file (templates such as `.env.example` are not reported).
    EnvFile,
    /// A private key with no passphrase.
    UnencryptedPrivateKey,
    /// A private key readable by group or others.
    LooseKeyPermissions,
    /// A file that is named as a credentials store.
    CredentialsFile,
    /// A JWT whose `exp` claim (unix seconds) is in the past.
    ExpiredToken { at: u64 },
}

/// One finding: where it is and what it is. It holds no file content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    path: PathBuf,
    kind: FindingKind,
}

impl Finding {
    /// The file that was classified, as found under a chosen root.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the file was classified as.
    pub fn kind(&self) -> &FindingKind {
        &self.kind
    }
}

/// Walks the consented roots and returns the findings sorted by path. Fails rather than returning a partial list.
pub fn scan(consent: &Consent, limits: &Limits) -> Result<Vec<Finding>, ScanError> {
    let now = now_secs()?;
    let mut findings = Vec::new();
    let mut visited = 0usize;
    for root in consent.roots() {
        let mut pending: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
        while let Some((dir, depth)) = pending.pop() {
            let listing = fs::read_dir(&dir).map_err(|_| ScanError::Io)?;
            for entry in listing {
                let entry = entry.map_err(|_| ScanError::Io)?;
                visited += 1;
                if visited > limits.max_entries {
                    return Err(ScanError::TooManyEntries);
                }
                let file_type = entry.file_type().map_err(|_| ScanError::Io)?;
                if file_type.is_symlink() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let path = entry.path();
                if file_type.is_dir() {
                    if SKIPPED_DIRS.contains(&name.as_str()) {
                        continue;
                    }
                    if depth + 1 > limits.max_depth {
                        return Err(ScanError::TooDeep);
                    }
                    pending.push((path, depth + 1));
                } else if file_type.is_file() {
                    findings.extend(classify(&path, &name, now)?);
                }
            }
        }
    }
    findings.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(findings)
}

fn now_secs() -> Result<u64, ScanError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| ScanError::Clock)
}

fn classify(path: &Path, name: &str, now: u64) -> Result<Vec<Finding>, ScanError> {
    let lower = name.to_ascii_lowercase();
    let mut kinds = Vec::new();
    if is_env_file(&lower) {
        kinds.push(FindingKind::EnvFile);
    }
    if CREDENTIAL_NAMES.contains(&lower.as_str()) {
        kinds.push(FindingKind::CredentialsFile);
    }
    let key_name = is_key_name(&lower);
    let token_name = is_token_name(&lower);
    if key_name || token_name {
        let head = read_head(path)?;
        if key_name {
            if let Some(encrypted) = private_key_state(&head.bytes) {
                if !encrypted {
                    kinds.push(FindingKind::UnencryptedPrivateKey);
                }
                if head.loose {
                    kinds.push(FindingKind::LooseKeyPermissions);
                }
            }
        }
        if token_name {
            if let Some(at) = jwt_expiry(&head.bytes) {
                if at < now {
                    kinds.push(FindingKind::ExpiredToken { at });
                }
            }
        }
    }
    Ok(kinds
        .into_iter()
        .map(|kind| Finding {
            path: path.to_path_buf(),
            kind,
        })
        .collect())
}

fn is_env_file(lower: &str) -> bool {
    if lower == ".env" {
        return true;
    }
    match lower.strip_prefix(".env.") {
        Some(rest) => !matches!(rest, "example" | "sample" | "template" | "dist"),
        None => false,
    }
}

fn is_key_name(lower: &str) -> bool {
    (lower.starts_with("id_") && !lower.ends_with(".pub"))
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p8")
}

fn is_token_name(lower: &str) -> bool {
    lower == "token" || lower == ".token" || lower.ends_with(".token") || lower.ends_with(".jwt")
}

/// The first bytes of a classified file, and whether its permissions are readable beyond the owner.
struct Head {
    bytes: Zeroizing<Vec<u8>>,
    loose: bool,
}

/// Opens a regular file and reads at most 64 KiB of it. The handle must be the file that was listed, so a link swapped
/// in after listing is refused. The buffer is zeroed in full, including the bytes past the read, before it is dropped.
fn read_head(path: &Path) -> Result<Head, ScanError> {
    let listed = fs::symlink_metadata(path).map_err(|_| ScanError::Io)?;
    if !listed.is_file() {
        return Err(ScanError::Io);
    }
    let file = File::open(path).map_err(|_| ScanError::Io)?;
    let opened = file.metadata().map_err(|_| ScanError::Io)?;
    if !opened.is_file() || !same_file(&listed, &opened) {
        return Err(ScanError::Io);
    }
    let limit = u64::try_from(MAX_READ_BYTES).map_err(|_| ScanError::Io)?;
    let mut reader = file.take(limit);
    let mut buf = Zeroizing::new(vec![0u8; MAX_READ_BYTES]);
    let mut filled = 0usize;
    while let Some(window) = buf.get_mut(filled..) {
        if window.is_empty() {
            break;
        }
        match reader.read(window) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ScanError::Io),
        }
    }
    if let Some(tail) = buf.get_mut(filled..) {
        tail.zeroize();
    }
    buf.truncate(filled);
    Ok(Head {
        bytes: buf,
        loose: loose_permissions(&opened),
    })
}

#[cfg(unix)]
fn same_file(listed: &fs::Metadata, opened: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    listed.dev() == opened.dev() && listed.ino() == opened.ino()
}

/// Without device and inode numbers the handle can only be checked to be a regular file.
#[cfg(not(unix))]
fn same_file(_listed: &fs::Metadata, _opened: &fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn loose_permissions(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o077 != 0
}

#[cfg(not(unix))]
fn loose_permissions(_meta: &fs::Metadata) -> bool {
    false
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `Some(encrypted)` when the head holds a private key, `None` otherwise. A key whose passphrase state cannot be read
/// counts as unencrypted, so it is reported rather than passed.
fn private_key_state(head: &[u8]) -> Option<bool> {
    let begin = find(head, b"-----BEGIN ")? + 11;
    let rest = head.get(begin..)?;
    let label_len = find(rest, b"-----")?;
    let label = rest.get(..label_len)?;
    if find(label, b"PRIVATE KEY").is_none() {
        return None;
    }
    if label == b"OPENSSH PRIVATE KEY".as_slice() {
        let body = rest.get(label_len + 5..)?;
        let body = match find(body, b"-----END") {
            Some(end) => body.get(..end)?,
            None => body,
        };
        return Some(openssh_encrypted(body));
    }
    let encrypted =
        find(label, b"ENCRYPTED").is_some() || find(head, b"Proc-Type: 4,ENCRYPTED").is_some();
    Some(encrypted)
}

/// True when the OpenSSH key names a cipher other than `none`.
fn openssh_encrypted(body: &[u8]) -> bool {
    let Some(bytes) = decode_b64(body, 64) else {
        return false;
    };
    if !bytes.starts_with(b"openssh-key-v1\0") {
        return false;
    }
    let Some(len_bytes) = bytes.get(15..19) else {
        return false;
    };
    let Ok(len_arr) = <[u8; 4]>::try_from(len_bytes) else {
        return false;
    };
    let len = u32::from_be_bytes(len_arr) as usize;
    match bytes.get(19..19usize.saturating_add(len)) {
        Some(cipher) => cipher != b"none".as_slice(),
        None => false,
    }
}

fn b64_value(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// Decodes base64 or base64url. Whitespace is skipped, `=` ends the input, and at most `max_chars` symbols are read.
/// Any other byte gives `None`.
fn decode_b64(src: &[u8], max_chars: usize) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::new());
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut taken = 0usize;
    for &c in src {
        if c.is_ascii_whitespace() {
            continue;
        }
        if c == b'=' || taken == max_chars {
            break;
        }
        let v = b64_value(c)?;
        taken += 1;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
        acc &= (1u32 << bits) - 1;
    }
    Some(out)
}

/// The `exp` claim of a JWT whose header starts `eyJ`, or `None`.
fn jwt_expiry(head: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(head).ok()?.trim();
    let mut parts = text.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    parts.next()?;
    if parts.next().is_some() || !header.starts_with("eyJ") {
        return None;
    }
    let claims = decode_b64(payload.as_bytes(), usize::MAX)?;
    exp_claim(&claims)
}

/// The `exp` member of the outermost object, read as an unsigned integer. Only a key at depth one counts: a string value
/// or a nested member spelled `exp` is skipped, and a key is matched only when it has no escapes.
fn exp_claim(claims: &[u8]) -> Option<u64> {
    let mut depth = 0usize;
    let mut i = 0usize;
    while let Some(&c) = claims.get(i) {
        match c {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.checked_sub(1)?,
            b'"' => {
                let start = i + 1;
                let end = string_end(claims, start)?;
                if depth == 1 && claims.get(start..end) == Some(b"exp".as_slice()) {
                    if let Some(at) = claims.get(end + 1..).and_then(exp_value) {
                        return Some(at);
                    }
                }
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Index of the quote that closes the string whose body starts at `start`. A backslash skips the byte after it.
fn string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    loop {
        match *bytes.get(i)? {
            b'\\' => i += 2,
            b'"' => return Some(i),
            _ => i += 1,
        }
    }
}

/// The value after a key: optional whitespace, `:`, optional whitespace, then 1 to 12 digits ending at a delimiter.
fn exp_value(rest: &[u8]) -> Option<u64> {
    let mut rest = skip_ws(rest);
    let (colon, tail) = rest.split_first()?;
    if *colon != b':' {
        return None;
    }
    rest = skip_ws(tail);
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 12 {
        return None;
    }
    match rest.get(digits).copied() {
        None | Some(b',' | b'}' | b' ' | b'\n' | b'\r' | b'\t') => {}
        _ => return None,
    }
    std::str::from_utf8(rest.get(..digits)?)
        .ok()?
        .parse::<u64>()
        .ok()
}

fn skip_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some((first, tail)) = bytes.split_first() {
        if !first.is_ascii_whitespace() {
            break;
        }
        bytes = tail;
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::process;

    /// A scratch directory under the system temp dir, removed when dropped.
    struct Scratch {
        dir: PathBuf,
    }

    impl Scratch {
        fn new(tag: &str) -> io::Result<Scratch> {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir =
                std::env::temp_dir().join(format!("rkvh-scan-{tag}-{}-{nanos}", process::id()));
            fs::create_dir_all(&dir)?;
            Ok(Scratch { dir })
        }

        fn path(&self) -> &Path {
            &self.dir
        }

        fn write(&self, rel: &str, content: &[u8]) -> io::Result<PathBuf> {
            let path = self.dir.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, content)?;
            Ok(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            remove_tree(&self.dir);
        }
    }

    /// Removes files and then empty directories, one level at a time. Symbolic links are removed, never followed.
    fn remove_tree(dir: &Path) {
        if let Ok(listing) = fs::read_dir(dir) {
            for entry in listing.flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    remove_tree(&path);
                } else {
                    drop(fs::remove_file(&path));
                }
            }
        }
        drop(fs::remove_dir(dir));
    }

    fn b64_encode(data: &[u8]) -> String {
        const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b0 = u32::from(chunk.first().copied().unwrap_or(0));
            let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
            let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
            let n = (b0 << 16) | (b1 << 8) | b2;
            for k in 0..4usize {
                if k <= chunk.len() {
                    let idx = ((n >> (18 - 6 * k)) & 63) as usize;
                    out.push(char::from(TABLE.get(idx).copied().unwrap_or(b'A')));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    /// A made-up key file: the marker lines of a private key around a body that is no key.
    fn pem(kind: &str, body: &str) -> String {
        let edge = |word: &str| format!("-----{word} {kind}PRIVATE KEY-----");
        format!("{}\n{body}\n{}\n", edge("BEGIN"), edge("END"))
    }

    fn openssh_file(cipher: &str) -> String {
        let mut raw = b"openssh-key-v1\0".to_vec();
        raw.extend_from_slice(&(cipher.len() as u32).to_be_bytes());
        raw.extend_from_slice(cipher.as_bytes());
        pem("OPENSSH ", &b64_encode(&raw))
    }

    fn has(findings: &[Finding], name: &str, kind: &FindingKind) -> bool {
        findings
            .iter()
            .any(|f| f.path().file_name().is_some_and(|n| n == name) && f.kind() == kind)
    }

    #[test]
    fn consent_is_refused_without_real_directories() -> Result<(), Box<dyn std::error::Error>> {
        assert!(matches!(Consent::new(Vec::new()), Err(ScanError::NoRoots)));
        let scratch = Scratch::new("consent")?;
        let file = scratch.write("plain.txt", b"x")?;
        assert!(matches!(Consent::new(vec![file]), Err(ScanError::BadRoot)));
        let missing = scratch.path().join("missing");
        assert!(matches!(
            Consent::new(vec![missing]),
            Err(ScanError::BadRoot)
        ));
        Ok(())
    }

    #[test]
    fn a_root_inside_another_root_is_dropped() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("nested")?;
        let inner = scratch.path().join("inner");
        fs::create_dir_all(&inner)?;
        let consent = Consent::new(vec![inner, scratch.path().to_path_buf()])?;
        assert_eq!(consent.roots().len(), 1);
        Ok(())
    }

    #[test]
    fn scan_reports_env_credentials_and_unencrypted_keys_and_skips_build_dirs(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("kinds")?;
        scratch.write(".env", b"API_KEY=SECRETVALUE_ABC\n")?;
        scratch.write("credentials", b"[default]\n")?;
        scratch.write("keys/server.pem", pem("RSA ", "SECRETKEYBODY").as_bytes())?;
        scratch.write(
            "keys/enc.pem",
            pem("ENCRYPTED ", "SECRETKEYBODY").as_bytes(),
        )?;
        scratch.write("node_modules/pkg/.env", b"X=1")?;
        scratch.write(".git/.env", b"X=1")?;
        scratch.write("target/debug/.env", b"X=1")?;
        scratch.write("notes.txt", b"nothing here")?;
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let findings = scan(&consent, &Limits::default())?;

        assert!(has(&findings, ".env", &FindingKind::EnvFile));
        assert!(has(&findings, "credentials", &FindingKind::CredentialsFile));
        assert!(has(
            &findings,
            "server.pem",
            &FindingKind::UnencryptedPrivateKey
        ));
        assert!(!has(
            &findings,
            "enc.pem",
            &FindingKind::UnencryptedPrivateKey
        ));
        let env_count = findings
            .iter()
            .filter(|f| *f.kind() == FindingKind::EnvFile)
            .count();
        assert_eq!(env_count, 1);
        assert!(findings.iter().all(|f| !f
            .path()
            .components()
            .any(|c| c.as_os_str() == "node_modules")));
        Ok(())
    }

    #[test]
    fn a_finding_debug_output_never_holds_file_content() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("debug")?;
        scratch.write(".env", b"API_KEY=SECRETVALUE_ABC\n")?;
        scratch.write("server.key", pem("", "SECRETKEYBODY").as_bytes())?;
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let findings = scan(&consent, &Limits::default())?;
        assert!(!findings.is_empty());
        let debug = format!("{findings:?}");
        assert!(!debug.contains("SECRETVALUE_ABC"));
        assert!(!debug.contains("SECRETKEYBODY"));
        Ok(())
    }

    #[test]
    fn an_openssh_key_is_unencrypted_only_when_its_cipher_is_none(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("openssh")?;
        scratch.write("id_plain", openssh_file("none").as_bytes())?;
        scratch.write("id_locked", openssh_file("aes256-ctr").as_bytes())?;
        scratch.write("id_garbage", pem("OPENSSH ", "!!!").as_bytes())?;
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let findings = scan(&consent, &Limits::default())?;
        assert!(has(
            &findings,
            "id_plain",
            &FindingKind::UnencryptedPrivateKey
        ));
        assert!(!has(
            &findings,
            "id_locked",
            &FindingKind::UnencryptedPrivateKey
        ));
        assert!(has(
            &findings,
            "id_garbage",
            &FindingKind::UnencryptedPrivateKey
        ));
        Ok(())
    }

    #[test]
    fn a_key_header_past_the_first_64_kib_is_not_read() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("bound")?;
        let mut content = vec![b'A'; 70_000];
        content.extend_from_slice(format!("\n{}", pem("", "SECRETKEYBODY")).as_bytes());
        scratch.write("late.pem", &content)?;
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let findings = scan(&consent, &Limits::default())?;
        assert!(!has(
            &findings,
            "late.pem",
            &FindingKind::UnencryptedPrivateKey
        ));
        Ok(())
    }

    #[test]
    fn an_expired_token_is_reported_with_its_expiry_and_a_live_one_is_not(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("jwt")?;
        let header = "eyJhbGciOiJIUzI1NiJ9";
        let expired = format!("{header}.{}.sig", b64_encode(br#"{"sub":"x","exp":1000}"#));
        let live = format!(
            "{header}.{}.sig",
            b64_encode(br#"{"sub":"x","exp":4102444800}"#)
        );
        scratch.write("session.token", expired.as_bytes())?;
        scratch.write("later.token", live.as_bytes())?;
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let findings = scan(&consent, &Limits::default())?;
        assert!(has(
            &findings,
            "session.token",
            &FindingKind::ExpiredToken { at: 1000 }
        ));
        assert!(!findings
            .iter()
            .any(|f| f.path().file_name().is_some_and(|n| n == "later.token")));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_followed() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;
        let outside = Scratch::new("outside")?;
        let target = outside.write(".env", b"API_KEY=SECRETVALUE_ABC\n")?;
        let scratch = Scratch::new("links")?;
        symlink(&target, scratch.path().join(".env.link"))?;
        symlink(outside.path(), scratch.path().join("linked-dir"))?;
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let findings = scan(&consent, &Limits::default())?;
        assert!(findings.is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_is_refused_as_a_root() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;
        let real = Scratch::new("realroot")?;
        let scratch = Scratch::new("linkroot")?;
        let link = scratch.path().join("link");
        symlink(real.path(), &link)?;
        assert!(matches!(Consent::new(vec![link]), Err(ScanError::BadRoot)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_key_readable_by_others_is_a_loose_permission_finding(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("perms")?;
        let loose = scratch.write("loose.pem", pem("", "X").as_bytes())?;
        let tight = scratch.write("tight.pem", pem("", "X").as_bytes())?;
        fs::set_permissions(&loose, fs::Permissions::from_mode(0o644))?;
        fs::set_permissions(&tight, fs::Permissions::from_mode(0o600))?;
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let findings = scan(&consent, &Limits::default())?;
        assert!(has(
            &findings,
            "loose.pem",
            &FindingKind::LooseKeyPermissions
        ));
        assert!(!has(
            &findings,
            "tight.pem",
            &FindingKind::LooseKeyPermissions
        ));
        Ok(())
    }

    #[test]
    fn the_entry_limit_fails_the_scan() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("entries")?;
        for i in 0..5 {
            scratch.write(&format!("plain-{i}.txt"), b"x")?;
        }
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let limits = Limits {
            max_entries: 2,
            max_depth: 32,
        };
        assert!(matches!(
            scan(&consent, &limits),
            Err(ScanError::TooManyEntries)
        ));
        Ok(())
    }

    #[test]
    fn the_depth_limit_fails_the_scan() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("depth")?;
        scratch.write("a/b/c.txt", b"x")?;
        let consent = Consent::new(vec![scratch.path().to_path_buf()])?;
        let limits = Limits {
            max_entries: 100,
            max_depth: 1,
        };
        assert!(matches!(scan(&consent, &limits), Err(ScanError::TooDeep)));
        Ok(())
    }

    #[test]
    fn the_expiry_is_the_top_level_exp_key_only() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(exp_claim(br#"{"scope":"exp","exp":2000}"#), Some(2000));
        assert_eq!(exp_claim(br#"{"sub":"x\"exp\":5","exp":2000}"#), Some(2000));
        assert_eq!(exp_claim(br#"{"nested":{"exp":5},"exp":2000}"#), Some(2000));
        assert_eq!(exp_claim(br#"{"nested":{"exp":5}}"#), None);
        assert_eq!(exp_claim(br#"{"exp":"soon"}"#), None);
        Ok(())
    }

    #[test]
    fn the_head_read_is_capped_at_64_kib() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::new("cap")?;
        let path = scratch.write("big.token", &vec![b'A'; 70_000])?;
        let head = read_head(&path)?;
        assert_eq!(head.bytes.len(), MAX_READ_BYTES);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_refused_by_the_head_reader() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;
        let outside = Scratch::new("headlink-out")?;
        let target = outside.write("real.pem", pem("", "X").as_bytes())?;
        let scratch = Scratch::new("headlink")?;
        let link = scratch.path().join("link.pem");
        symlink(&target, &link)?;
        assert!(matches!(read_head(&link), Err(ScanError::Io)));
        Ok(())
    }
}
