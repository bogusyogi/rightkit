//! Downloading a release's installer and proving it is that release before it runs.
//!
//! [`fetch_verified`] checks, in order: the download's size against the release, the SHA-256
//! against the release's digest, the host's publisher check on a handle that denies writers, and
//! the signed version resource ([`check_binding`]: every bound string and the release's
//! version). The returned handle keeps the file unwritable; hold it until the installer has
//! started. The host names the files, the publisher pin, the binding strings and the launch.

use crate::apps::release_feed::{BindingError, check_binding};
use rightkit_http::client::{Client, Request};
use std::ffi::c_void;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::core::PCWSTR;

const FILE_SHARE_READ: u32 = 1;

/// The installer a release states.
pub struct InstallerDownload<'a> {
    pub host: &'a str,
    pub path: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    /// Zero when the release states no size.
    pub size: u64,
    pub sha256: &'a str,
    pub version: &'a str,
    pub max_bytes: u64,
    /// Version-resource strings the installer must carry exactly.
    pub binding: &'a [(&'a str, &'a str)],
}

/// Downloads into `part`, publishes it as `file` and checks it. `verify_publisher` refuses with a
/// reason code unless the held file is signed by the host's publisher. `progress` gets bytes so far
/// and the stated total; `downloaded` is called once, before the checks.
///
/// Refusals are reason codes: `cannot_write`, `download_failed`, `size_mismatch`,
/// `cannot_rename`, `cannot_read`, `hash_mismatch`, the publisher check's own,
/// `version_unreadable`, `wrong_product`, `version_mismatch`.
pub fn fetch_verified(
    client: &Client,
    installer: &InstallerDownload<'_>,
    part: &Path,
    file: &Path,
    verify_publisher: impl FnOnce(&std::fs::File) -> Result<(), &'static str>,
    progress: impl FnMut(u64, Option<u64>),
    downloaded: impl FnOnce(),
) -> Result<std::fs::File, &'static str> {
    {
        let mut out = std::fs::File::create(part).map_err(|_| "cannot_write")?;
        let received = download(
            client,
            installer.host,
            installer.path,
            installer.headers,
            installer.max_bytes,
            &mut out,
            progress,
        )
        .ok_or("download_failed")?;
        if installer.size > 0 && received != installer.size {
            return Err("size_mismatch");
        }
    }
    downloaded();
    rightkit_fs::publish_file(part, file).map_err(|_| "cannot_rename")?;
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(file)
        .map_err(|_| "cannot_read")?;
    let actual = rightkit_fs::digest::sha256_file(file).map_err(|_| "cannot_read")?;
    if actual != installer.sha256 {
        return Err("hash_mismatch");
    }
    verify_publisher(&held)?;
    verify_binding(file, installer.binding, installer.version)?;
    Ok(held)
}

fn verify_binding(
    path: &Path,
    binding: &[(&str, &str)],
    version: &str,
) -> Result<(), &'static str> {
    let strings = VersionStrings::read(path);
    check_binding(
        strings.is_some(),
        &|key| strings.as_ref().and_then(|s| s.get(key)),
        binding,
        version,
    )
    .map_err(|error| match error {
        BindingError::Unreadable => "version_unreadable",
        BindingError::WrongProduct => "wrong_product",
        BindingError::VersionMismatch => "version_mismatch",
    })
}

struct VersionStrings {
    block: Vec<u64>,
    table: String,
}

impl VersionStrings {
    fn read(path: &Path) -> Option<Self> {
        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None) } as usize;
        if size == 0 || size > 1 << 20 {
            return None;
        }
        let mut block = vec![0u64; size.div_ceil(8)];
        // SAFETY: `block` holds at least `size` bytes.
        unsafe {
            GetFileVersionInfoW(
                PCWSTR(wide.as_ptr()),
                None,
                size as u32,
                block.as_mut_ptr().cast(),
            )
        }
        .ok()?;
        let query: Vec<u16> = "\\VarFileInfo\\Translation"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut found: *mut c_void = std::ptr::null_mut();
        let mut length = 0u32;
        // SAFETY: `block` is the version information just read; the answer points into it.
        let ok = unsafe {
            VerQueryValueW(
                block.as_ptr().cast(),
                PCWSTR(query.as_ptr()),
                &mut found,
                &mut length,
            )
        }
        .as_bool();
        if !ok || found.is_null() || length < 4 {
            return None;
        }
        // SAFETY: at least one (language, code page) pair of u16s lies at `found`.
        let (language, code_page) = unsafe {
            let pair = found.cast::<u16>();
            (pair.read_unaligned(), pair.add(1).read_unaligned())
        };
        Some(Self {
            block,
            table: format!("\\StringFileInfo\\{language:04x}{code_page:04x}\\"),
        })
    }

    fn get(&self, key: &str) -> Option<String> {
        let query: Vec<u16> = format!("{}{key}", self.table)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut found: *mut c_void = std::ptr::null_mut();
        let mut length = 0u32;
        // SAFETY: `block` is a version-information block; the answer points into it.
        let ok = unsafe {
            VerQueryValueW(
                self.block.as_ptr().cast(),
                PCWSTR(query.as_ptr()),
                &mut found,
                &mut length,
            )
        }
        .as_bool();
        if !ok || found.is_null() {
            return None;
        }
        // SAFETY: a string value is `length` UTF-16 units at `found`, inside `block`.
        let units = unsafe { std::slice::from_raw_parts(found.cast::<u16>(), length as usize) };
        String::from_utf16(units)
            .ok()
            .map(|text| text.trim_end_matches('\0').to_string())
    }
}

fn download(
    client: &Client,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    max_bytes: u64,
    out: &mut impl Write,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Option<u64> {
    let mut request = Request::get(format!("https://{host}{path}"));
    for (name, value) in headers {
        request = request.secret_header(*name, *value);
    }
    let response = client.stream(&request).ok()?;
    let total = response
        .header("content-length")
        .and_then(|value| value.trim().parse::<u64>().ok());
    if total.is_some_and(|t| t > max_bytes) {
        return None;
    }
    response
        .copy_to(out, max_bytes, |done| progress(done, total))
        .ok()
}
