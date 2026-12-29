//! Windows runner image checks: path equality, held digest and publisher.
use super::*;

#[cfg(windows)]
pub(super) fn same_windows_path(a: &Path, b: &Path) -> bool {
    match (a.to_str(), b.to_str()) {
        (Some(a), Some(b)) => plain_path(a).eq_ignore_ascii_case(plain_path(b)),
        _ => false,
    }
}

/// SHA-256 of the whole file behind `held`, computed on that handle from offset 0 with a byte cap:
/// `Ok(Some(digest))`, `Ok(None)` when the file is longer than `cap` (nothing is hashed past it),
/// `Err` when it cannot be read. The handle is left at offset 0. One handle, no reopen, and the
/// buffer is a fixed 64 KiB whatever the file size.
#[cfg(windows)]
pub(super) fn held_sha256_capped(held: &fs::File, cap: u64) -> Result<Option<[u8; 32]>, ()> {
    let mut file: &fs::File = held;
    file.seek(SeekFrom::Start(0)).map_err(|_| ())?;
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(()),
        };
        total = total.checked_add(read as u64).ok_or(())?;
        if total > cap {
            return Ok(None);
        }
        hasher.update(&buffer[..read]);
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| ())?;
    Ok(Some(hasher.finalize_bytes()))
}

/// Windows: the image digest, the chain, publisher EKU and revocation checks the daemon's path
/// check does not make, on one handle that denies write, rename and delete while it is held. The
/// held file must be the image the OS reports for the peer; its SHA-256, computed on that handle,
/// must be the qualified runner's ([`WindowsRunnerIdentity::image_sha256`]); and the peer,
/// identified again afterwards, must be the same process image. A different or over-long image is
/// `runner_rejected`; an unreadable one is `runner_unverifiable`.
#[cfg(windows)]
pub(super) fn check_windows_publisher(
    cx: &CallContext,
    policy: &PeerPolicy,
    first: &HostProcess,
    expected: &WindowsRunnerIdentity,
) -> Result<(), ServiceError> {
    let options = rightkit_fs::ReadOptions::new().share_read_only(true);
    let held =
        rightkit_fs::open_read_nofollow(&first.executable, &options).map_err(|_| unverifiable())?;
    let held_path = rightkit_fs::final_path(&held).map_err(|_| unverifiable())?;
    if !same_windows_path(&held_path, &first.executable) {
        return Err(unverifiable());
    }
    match held_sha256_capped(&held, MAX_RUNNER_IMAGE_BYTES) {
        Ok(Some(digest)) if digest == expected.image_sha256 => {}
        Ok(_) => return Err(rejected()),
        Err(()) => return Err(unverifiable()),
    }
    let publisher = WindowsPublisherPolicy {
        common_name: expected.common_name,
        identity_eku: expected.identity_eku,
        parent_ca_sha256: expected.parent_ca_sha256,
        root_ca_sha256: expected.root_ca_sha256,
    };
    verify_held_windows_publisher(&held, &publisher).map_err(|error| match error {
        SignatureError::NotSigned(_) => rejected(),
        _ => unverifiable(),
    })?;
    let second = cx.verify_peer_signed(policy).map_err(classify)?;
    if second.pid != first.pid
        || !same_windows_path(&second.executable, &first.executable)
        || cx.peer_closed()
    {
        return Err(unverifiable());
    }
    Ok(())
}
