//! Keeps the machine key off the disk in the clear: sealed with `systemd-creds` to the machine's TPM and systemd's host
//! key, or to the host key alone where there is no TPM. A machine without `systemd-creds` keeps a file only root reads,
//! which systemd hands to the broker's unit (`LoadCredential=`).
use std::io::{Read as _, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

use zeroize::Zeroizing;

use super::state::load_keys;

/// The credential name the unit loads the key under.
pub const MACHINE_KEY_CREDENTIAL: &str = "wardd-machine-key";

const SYSTEMD_CREDS: &str = "/usr/bin/systemd-creds";

/// How the key is kept now, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protected {
    /// Sealed to this machine's TPM and systemd's host key: `LoadCredentialEncrypted=`.
    Tpm,
    /// Sealed to systemd's host key (`/var/lib/systemd/credential.secret`): `LoadCredentialEncrypted=`.
    HostKey,
    /// A file only root can read: `LoadCredential=`.
    RootFile,
}

impl Protected {
    /// The unit setting that hands the file to the broker.
    pub fn unit_setting(self, file: &Path) -> String {
        let key = match self {
            Protected::Tpm | Protected::HostKey => "LoadCredentialEncrypted",
            Protected::RootFile => "LoadCredential",
        };
        format!("{key}={MACHINE_KEY_CREDENTIAL}:{}", file.display())
    }
}

/// The bytes of the regular file at `path`; a link there is an error.
fn read_no_follow(path: &Path) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let file = std::fs::File::from(rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW,
        rustix::fs::Mode::empty(),
    )?);
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(64 * 1024).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn creds(program: &str, args: &[&std::ffi::OsStr]) -> Option<std::process::Output> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
}

/// The TPM with the host key, else the host key alone: a TPM that is there and fails is no reason to keep the key in
/// the clear.
fn seal(program: &str, plain: &Path, out: &Path) -> Option<Protected> {
    let tpm = creds(program, &["has-tpm2".as_ref()]).is_some();
    if tpm {
        if let Some(kind) = seal_with(program, plain, out, "--with-key=host+tpm2", Protected::Tpm) {
            return Some(kind);
        }
        // What that try left is not the key.
        let _removed = std::fs::remove_file(out);
    }
    seal_with(program, plain, out, "--with-key=host", Protected::HostKey)
}

fn seal_with(
    program: &str,
    plain: &Path,
    out: &Path,
    with: &str,
    kind: Protected,
) -> Option<Protected> {
    let name = format!("--name={MACHINE_KEY_CREDENTIAL}");
    let encrypt = ["encrypt".as_ref(), name.as_ref(), with.as_ref()];
    creds(
        program,
        &[
            encrypt[0],
            encrypt[1],
            encrypt[2],
            plain.as_ref(),
            out.as_ref(),
        ],
    )?;
    // Only a file that opens again to the same key may replace the plain one.
    let opened = creds(
        program,
        &[
            "decrypt".as_ref(),
            name.as_ref(),
            out.as_ref(),
            "-".as_ref(),
        ],
    )?;
    let opened = Zeroizing::new(opened.stdout);
    let original = read_no_follow(plain).ok()?;
    (*opened == *original).then_some(kind)
}

/// Moves the key in `plain` to `out` (a new file, in a directory only root changes) and removes `plain`. Run as root,
/// after enrolling. Returns how it is kept.
pub fn protect_key(plain: &Path, out: &Path) -> Result<Protected, String> {
    protect_with(SYSTEMD_CREDS, plain, out)
}

fn protect_with(program: &str, plain: &Path, out: &Path) -> Result<Protected, String> {
    if !rustix::process::geteuid().is_root() {
        return Err("protecting the machine key needs root".to_string());
    }
    // The key file is the broker user's: a link put there would have root read what it points at.
    let meta = std::fs::symlink_metadata(plain).map_err(|e| format!("{}: {e}", plain.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!("{} is not a regular file", plain.display()));
    }
    // The new file goes where only root can put or replace one.
    crate::broker::isolation::check_parents_of_entry(out, 0)?;
    // A file that is not a key is not moved.
    load_keys(plain)?;
    if out.exists() {
        return Err(format!("{} already exists", out.display()));
    }
    let kind = match seal(program, plain, out) {
        Some(kind) => {
            std::fs::set_permissions(out, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                .map_err(|e| format!("{}: {e}", out.display()))?;
            kind
        }
        None => {
            // `seal` may have left a part.
            let _removed = std::fs::remove_file(out);
            let bytes = read_no_follow(plain).map_err(|e| format!("{}: {e}", plain.display()))?;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(out)
                .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
                .map_err(|e| format!("{}: {e}", out.display()))?;
            Protected::RootFile
        }
    };
    std::fs::remove_file(plain).map_err(|e| format!("{}: {e}", plain.display()))?;
    Ok(kind)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use super::*;
    use crate::text::random_id;

    #[test]
    fn without_systemd_creds_the_key_becomes_a_file_only_root_reads(
    ) -> Result<(), Box<dyn std::error::Error>> {
        if !rustix::process::geteuid().is_root() {
            eprintln!("not run: needs root");
            return Ok(());
        }
        let dir = std::env::temp_dir().join(random_id("rk-protect-", 8)?);
        std::fs::create_dir(&dir)?;
        let (plain, out) = (dir.join("workload.key"), dir.join("machine.key"));
        let text = format!(
            "rightpass-workload-key/1\n{}\n{}\n",
            "11".repeat(32),
            "22".repeat(32)
        );
        std::fs::write(&plain, &text)?;
        let kept = protect_with("/nonexistent/systemd-creds", &plain, &out)?;
        assert_eq!(kept, Protected::RootFile);
        assert!(!plain.exists());
        assert_eq!(std::fs::read_to_string(&out)?, text);
        assert_eq!(std::fs::metadata(&out)?.mode() & 0o777, 0o600);
        // A link in the key file's place is not followed.
        let link = dir.join("link.key");
        std::os::unix::fs::symlink(&out, &link)?;
        assert!(protect_with("/nonexistent", &link, &dir.join("from-link")).is_err());
        assert!(kept
            .unit_setting(&out)
            .starts_with("LoadCredential=wardd-machine-key:"));
        // Nothing is moved onto an existing file, and what is not a key is not moved.
        std::fs::write(&plain, &text)?;
        assert!(protect_with("/nonexistent", &plain, &out).is_err());
        std::fs::write(&plain, "not a key")?;
        assert!(protect_with("/nonexistent", &plain, &dir.join("other")).is_err());
        assert!(plain.exists());
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn a_tpm_that_fails_to_seal_falls_back_to_the_host_key(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        if !rustix::process::geteuid().is_root() {
            eprintln!("not run: needs root");
            return Ok(());
        }
        let dir = std::env::temp_dir().join(random_id("rk-tpm-", 8)?);
        std::fs::create_dir(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        // Stands in for systemd-creds on a machine whose TPM is there and broken.
        let fake = dir.join("creds.sh");
        std::fs::write(
            &fake,
            "#!/bin/sh\ncase \"$*\" in\n has-tpm2) exit 0;;\n *host+tpm2*) exit 1;;\n encrypt*) cp \"$4\" \"$5\";;\n decrypt*) cat \"$3\";;\nesac\n",
        )?;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700))?;
        let (plain, out) = (dir.join("workload.key"), dir.join("machine.key"));
        std::fs::write(
            &plain,
            format!(
                "rightpass-workload-key/1\n{}\n{}\n",
                "11".repeat(32),
                "22".repeat(32)
            ),
        )?;
        let kept = protect_with(fake.to_str().ok_or("path")?, &plain, &out)?;
        assert_eq!(kept, Protected::HostKey);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
