//! Writing the enrolled phone keys on Unix: the file is staged in a private folder, installed as
//! root through `sudo` (or a macOS password dialog), read back, and restored when it differs.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use crate::admin_sig::{self, KeyFile};

/// A key to add.
pub struct Enrol<'a> {
    pub computer_id: &'a str,
    pub device_id: &'a str,
    pub public_key: &'a str,
    /// The fingerprint the owner confirmed; the key written must be this one.
    pub key_id: &'a str,
}

pub struct KeyChange<'a> {
    /// The root-owned key file.
    pub key_file: &'a str,
    /// The host's private state folder, for the lock and the staged copy.
    pub state: &'a Path,
    /// `Some` to enrol, `None` to revoke `targets`.
    pub enrol: Option<Enrol<'a>>,
    pub targets: &'a [String],
    /// Ask through a macOS dialog, and treat a target that is not enrolled as nothing to do.
    pub prompt: bool,
    /// The dialog's question. It must hold no `"` or `\`.
    pub prompt_text: &'a str,
    /// Said when another change holds the lock.
    pub busy: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Written {
    Changed,
    NothingEnrolled,
}

pub fn apply(change: KeyChange<'_>) -> Result<Written, String> {
    let refuse = |why: &str| why.to_string();
    let KeyChange {
        key_file,
        state,
        targets,
        prompt,
        ..
    } = change;

    rightkit_fs::ensure_private_dir(state).map_err(|e| refuse(&e.to_string()))?;
    let _lock = rightkit_fs::FileLock::acquire(
        &state.join("admin-keys.lock"),
        &rightkit_fs::LockOptions {
            timeout: Duration::from_secs(60),
            poll: Duration::from_millis(100),
            label: "admin-keys".into(),
        },
    )
    .map_err(|_| refuse(change.busy))?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let prior: Option<Vec<u8>> = std::fs::read(key_file).ok();
    let mut file: KeyFile = admin_sig::load_for_edit().map_err(|e| refuse(&e))?;
    if let Some(enrol) = change.enrol {
        let written = admin_sig::edit_enrol(
            &mut file,
            enrol.computer_id,
            enrol.device_id,
            enrol.public_key,
            now,
        )
        .map_err(|e| refuse(&e))?;
        if written != enrol.key_id {
            return Err(refuse(
                "the key to write is not the key you confirmed; nothing changed",
            ));
        }
    } else {
        let mut matched = 0;
        for target in targets {
            match admin_sig::edit_revoke(&mut file, target) {
                Ok(n) => matched += n,
                Err(e) if !prompt => return Err(refuse(&e)),
                Err(_) => {}
            }
        }
        if prompt && matched == 0 {
            return Ok(Written::NothingEnrolled);
        }
    }
    let bytes = admin_sig::render(&file).map_err(|e| refuse(&e))?;
    let sudo = |program: &str, arguments: &[&str], input: Option<&[u8]>| -> Result<(), String> {
        let mut command;
        if prompt {
            if !cfg!(target_os = "macos") {
                return Err(refuse("a prompt-based revoke is available on macOS only"));
            }
            let quote = |w: &str| format!("'{}'", w.replace('\'', "'\\''"));
            let line = std::iter::once(program)
                .chain(arguments.iter().copied())
                .map(quote)
                .collect::<Vec<_>>()
                .join(" ");
            let script = format!(
                "do shell script \"{}\" with prompt \"{}\" with administrator privileges",
                line.replace('\\', "\\\\").replace('"', "\\\""),
                change.prompt_text
            );
            command = rightkit_child_process::command_std("/usr/bin/osascript");
            command.arg("-e").arg(script);
        } else {
            command = rightkit_child_process::command_std("/usr/bin/sudo");
            command.arg("--").arg(program).args(arguments);
        }
        if input.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command.spawn().map_err(|e| refuse(&e.to_string()))?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(input).map_err(|e| refuse(&e.to_string()))?;
        }
        let status = child.wait().map_err(|e| refuse(&e.to_string()))?;
        if status.success() {
            Ok(())
        } else {
            Err(refuse("sudo did not succeed; nothing changed"))
        }
    };
    let path = Path::new(key_file);
    if let Some(dir) = path
        .parent()
        .filter(|d| std::fs::symlink_metadata(d).is_ok())
    {
        let trusted = std::fs::symlink_metadata(dir)
            .is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0 && !m.file_type().is_symlink());
        if !trusted {
            return Err(refuse(&format!(
                "{} is not a root-owned folder only root can change; nothing written",
                dir.display()
            )));
        }
    }
    if let Some(dir) = path.parent().filter(|d| !d.is_dir()) {
        let dir = dir.to_string_lossy();
        #[cfg(target_os = "macos")]
        const OWNER: &str = "root:wheel";
        #[cfg(not(target_os = "macos"))]
        const OWNER: &str = "root:root";
        sudo("/bin/mkdir", &["-p", &dir], None)?;
        sudo("/usr/sbin/chown", &[OWNER, &dir], None)?;
        sudo("/bin/chmod", &["0755", &dir], None)?;
    }
    #[cfg(target_os = "macos")]
    const GROUP: &str = "wheel";
    #[cfg(not(target_os = "macos"))]
    const GROUP: &str = "root";
    let put = |data: &[u8], tag: &str| -> Result<(), String> {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                if let Err(error) =
                    rightkit_fs::remove_tree(&self.0, &rightkit_fs::RemoveOptions::new())
                {
                    eprintln!(
                        "could not remove the staged copy {}: {error}",
                        self.0.display()
                    );
                }
            }
        }
        let scratch = Scratch(state.join(format!("admin-keys-{}-{now}-{tag}", std::process::id())));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&scratch.0)
            .map_err(|e| refuse(&e.to_string()))?;
        let staged = scratch.0.join("admin-phones.json");
        {
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staged)
                .map_err(|e| refuse(&e.to_string()))?;
            out.write_all(data).map_err(|e| refuse(&e.to_string()))?;
            out.sync_all().map_err(|e| refuse(&e.to_string()))?;
        }
        let staged_text = staged.to_string_lossy();
        let mut install = vec!["-o", "root", "-g", GROUP, "-m", "0644"];
        #[cfg(target_os = "macos")]
        install.insert(0, "-S");
        install.push(&staged_text);
        install.push(key_file);
        sudo("/usr/bin/install", &install, None)?;
        drop(scratch);
        Ok(())
    };
    put(&bytes, "new")?;
    let cat = rightkit_child_process::command_std("/bin/cat")
        .arg(key_file)
        .output()
        .map_err(|e| refuse(&e.to_string()))?;
    if !cat.status.success() || cat.stdout != bytes {
        let extra: Vec<String> = admin_sig::parse_file(&cat.stdout)
            .map(|f| {
                let confirmed = admin_sig::parse_file(&bytes).unwrap_or_default();
                f.keys
                    .iter()
                    .filter(|k| !confirmed.keys.iter().any(|c| c.key_id == k.key_id))
                    .map(|k| k.key_id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let restored = match &prior {
            Some(old) => put(old, "undo").is_ok(),
            None => sudo("/bin/rm", &["-f", "--", key_file], None).is_ok(),
        };
        return Err(refuse(&format!(
            "the key file on disk is not exactly what you confirmed (extra key ids: {}); previous file {}",
            if extra.is_empty() {
                "none readable".to_string()
            } else {
                extra.join(", ")
            },
            if restored {
                "restored"
            } else {
                "NOT restored: check it by hand"
            },
        )));
    }

    Ok(Written::Changed)
}
