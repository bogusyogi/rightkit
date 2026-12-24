//! Deep links / URL schemes: validation, a queue that waits for the frontend, and registration.
//!
//! Base: CodeRight `deep_link` (strict parse, control-character and traversal rejection, queue
//! until the renderer is ready). Generalised from two fixed `coderight://` shapes to any
//! registered scheme; the unknown-origin consent decision table stays app-specific. Fixed a donor
//! bug: percent-decoding now decodes UTF-8 bytes, not bytes-as-chars.
//!
//! Delivery paths: macOS `RunEvent::Opened`; Windows/Linux the argv of the launch (first launch
//! or forwarded by `crate::instance`).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

const MAX_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepLink {
    pub scheme: String,
    pub host: String,
    pub segments: Vec<String>,
    pub query: BTreeMap<String, String>,
    pub raw: String,
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).ok()?;
    (!s.chars().any(char::is_control)).then_some(s)
}

/// Parse `<scheme>://<host>/<seg>/<seg>?k=v#frag`. Only `schemes` are accepted; control
/// characters, `..`/`.` segments, empty hosts and over-long input are rejected.
pub fn parse(raw: &str, schemes: &[String]) -> Option<DeepLink> {
    let raw = raw.trim();
    if raw.len() > MAX_LEN || raw.chars().any(char::is_control) {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !schemes.iter().any(|s| s.eq_ignore_ascii_case(&scheme)) {
        return None;
    }
    let rest = rest.split('#').next()?;
    let (path_part, query_part) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };
    let mut parts = path_part.split('/');
    let host = percent_decode(parts.next()?)?;
    if host.is_empty() {
        return None;
    }
    let mut segments = Vec::new();
    for seg in parts.filter(|s| !s.is_empty()) {
        let seg = percent_decode(seg)?;
        if seg == "." || seg == ".." || seg.contains('/') || seg.contains('\\') {
            return None;
        }
        segments.push(seg);
    }
    let mut query = BTreeMap::new();
    if let Some(q) = query_part {
        for pair in q.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            query.insert(
                percent_decode(&k.replace('+', " "))?,
                percent_decode(&v.replace('+', " "))?,
            );
        }
    }
    Some(DeepLink {
        scheme,
        host,
        segments,
        query,
        raw: raw.to_owned(),
    })
}

/// One accepted `<scheme>://<kind>/<id>` shape. The host owns the list.
pub struct Route {
    pub kind: &'static str,
    pub id: fn(&str) -> bool,
    /// Ends the refusal message after `<kind> id `, e.g. `is not uuid/hex`.
    pub id_rule: &'static str,
}

/// Accept `url` only as `<scheme>://<kind>/<id>` with a listed kind and a valid id; a query or
/// fragment is ignored. The error says why the link was refused.
pub fn check_route(url: &str, scheme: &str, routes: &[Route]) -> Result<(), String> {
    let rest = url
        .strip_prefix(scheme)
        .and_then(|rest| rest.strip_prefix("://"))
        .ok_or("wrong scheme")?;
    if rest.chars().any(char::is_control) {
        return Err("control character in url".into());
    }
    let path = rest
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    if path.is_empty() {
        return Err("empty path".into());
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() != 2 {
        return Err(format!("expected 2 path segments, got {}", segments.len()));
    }
    let (kind, id) = (segments[0], segments[1]);
    let route = routes
        .iter()
        .find(|route| route.kind == kind)
        .ok_or_else(|| format!("unknown deep-link kind: {kind:?}"))?;
    if (route.id)(id) {
        Ok(())
    } else {
        Err(format!("{kind} id {}: {id:?}", route.id_rule))
    }
}

/// A hyphenated UUID, or 32 hex digits.
pub fn is_uuid_or_hex_id(id: &str) -> bool {
    let uuid = id.len() == 36
        && id.chars().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        });
    uuid || (id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()))
}

/// 1 to 64 of `a-z`, `0-9`, `-` and `_`.
pub fn is_slug(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

#[cfg(test)]
mod route_tests {
    use super::{check_route, is_slug, is_uuid_or_hex_id, Route};

    const ROUTES: &[Route] = &[
        Route {
            kind: "session",
            id: is_uuid_or_hex_id,
            id_rule: "is not uuid/hex",
        },
        Route {
            kind: "recipes",
            id: is_slug,
            id_rule: "is not a valid slug",
        },
    ];

    #[test]
    fn refuses_everything_else() {
        for url in [
            "other://recipes/a",
            "app://session/AAAA BBBB",
            "app://session/..",
            "app://session/x\0y",
            "app://unsupported/abc",
            "app://",
            "app://session/abc/extra",
            "app://recipes/Upper",
        ] {
            assert!(check_route(url, "app", ROUTES).is_err(), "{url:?}");
        }
    }
}

/// Links wait here until the frontend reports ready, then drain in arrival order.
#[derive(Default)]
pub struct DeepLinkQueue {
    pending: Mutex<VecDeque<DeepLink>>,
}

impl DeepLinkQueue {
    pub fn push_all<'a>(
        &self,
        raw: impl IntoIterator<Item = &'a str>,
        schemes: &[String],
    ) -> usize {
        let mut q = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        for r in raw {
            if let Some(link) = parse(r, schemes) {
                q.push_back(link);
            }
        }
        q.len()
    }
    pub fn drain(&self) -> Vec<DeepLink> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }
}

/// Who holds the current user's registration of a scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SchemeOwner {
    /// Nothing to claim at run time (macOS and Linux register through the package).
    Unsupported,
    /// No per-user open command.
    Nobody,
    /// The open command is this executable's.
    Ours,
    /// Another program's open command, or one that cannot be read.
    Other,
}

/// Read, without changing anything, who `HKCU\Software\Classes\<scheme>` opens with.
pub fn scheme_owner(scheme: &str, executable: &std::path::Path) -> SchemeOwner {
    #[cfg(windows)]
    {
        windows_read::owner(scheme, &open_command(executable))
    }
    #[cfg(not(windows))]
    {
        let _ = (scheme, executable);
        SchemeOwner::Unsupported
    }
}

/// [`register_scheme`] to the running executable, for a host that cannot start without the
/// scheme: `report` is told of a failure and the error is returned for start-up to stop on.
///
/// # Errors
///
/// The running executable is unknown, or the scheme could not be registered.
pub fn register_required_scheme(
    scheme: &str,
    report: impl FnOnce(&std::io::Error),
) -> std::io::Result<()> {
    std::env::current_exe()
        .and_then(|exe| register_scheme(scheme, &exe).map_err(std::io::Error::other))
        .map(|_| ())
        .inspect_err(report)
}

/// Remove the current user's registration of `scheme`, only when it is `executable`'s own.
/// `Ok(false)` means there was nothing of ours to remove.
pub fn unregister_scheme(scheme: &str, executable: &std::path::Path) -> Result<bool, String> {
    let ours = scheme_owner(scheme, executable) == SchemeOwner::Ours;
    #[cfg(windows)]
    if ours {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("reg.exe")
            .creation_flags(0x0800_0000)
            .args(["DELETE", &format!(r"HKCU\Software\Classes\{scheme}"), "/f"])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
    }
    Ok(ours)
}

#[cfg(windows)]
fn open_command(executable: &std::path::Path) -> String {
    format!("\"{}\" \"%1\"", executable.display())
}

/// The one registry read, through `advapi32`: `reg.exe` output is in the console code page, which
/// would misread a user folder with non-ASCII letters.
#[cfg(windows)]
mod windows_read {
    use super::SchemeOwner;

    const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            key: isize,
            sub_key: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut std::ffi::c_void,
            data_len: *mut u32,
        ) -> i32;
    }

    pub(super) fn owner(scheme: &str, ours: &str) -> SchemeOwner {
        let key: Vec<u16> = format!(r"Software\Classes\{scheme}\shell\open\command")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // Longer than any command we write; a longer value fails the read and counts as Other.
        let mut buf = [0u16; 2048];
        let mut size = std::mem::size_of_val(&buf) as u32;
        // SAFETY: `key` is NUL-terminated, `buf` holds `size` bytes, and both outlive the call.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                std::ptr::null(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match status {
            0 => {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                if String::from_utf16_lossy(&buf[..len]).to_lowercase() == ours.to_lowercase() {
                    SchemeOwner::Ours
                } else {
                    SchemeOwner::Other
                }
            }
            ERROR_FILE_NOT_FOUND => SchemeOwner::Nobody,
            _ => SchemeOwner::Other,
        }
    }
}

/// Register `scheme` for the current user, pointing at `executable` (Windows: HKCU registry;
/// macOS registers through the bundle's `CFBundleURLTypes`, Linux through a `.desktop` MIME entry
/// installed by the packager, so both return Ok(false) here).
pub fn register_scheme(scheme: &str, executable: &std::path::Path) -> Result<bool, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let base = format!(r"HKCU\Software\Classes\{scheme}");
        let run = |args: &[&str]| -> Result<(), String> {
            let out = std::process::Command::new("reg.exe")
                .creation_flags(0x0800_0000)
                .args(args)
                .output()
                .map_err(|e| e.to_string())?;
            if out.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
            }
        };
        run(&["ADD", &base, "/ve", "/d", &format!("URL:{scheme}"), "/f"])?;
        run(&["ADD", &base, "/v", "URL Protocol", "/d", "", "/f"])?;
        run(&[
            "ADD",
            &format!(r"{base}\shell\open\command"),
            "/ve",
            "/d",
            &format!("\"{}\" \"%1\"", executable.display()),
            "/f",
        ])?;
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        let _ = (scheme, executable);
        Ok(false)
    }
}
