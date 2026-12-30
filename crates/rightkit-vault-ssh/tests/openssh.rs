//! The system agent against a real OpenSSH: `ssh -T` to an `sshd` this test starts on 127.0.0.1 with throwaway keys,
//! `ssh-add` and `ssh-keygen -Y sign`. Ignored by default because it needs the OpenSSH programs and permission to run
//! `sshd` (on Linux: root, or a system that lets the current user start it). Run it with:
//!
//! `cargo test -p rightkit-vault-ssh --test openssh -- --ignored --nocapture`
//!
//! Nothing of the user's is read: every file is in a temporary directory and `ssh` is given `-F /dev/null`.
#![cfg(unix)]

use std::error::Error;
use std::fs;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_vault_ssh::{
    fingerprint, generate_ed25519, public_blob_from_authorized_key, public_line, ApprovalOutcome,
    ApprovalPrompt, Approver, KeyConstraints, KeyEntry, KeySource, Refusal, Signature, SystemAgent,
};

#[derive(Default)]
struct Vault {
    locked: AtomicBool,
    pin: Mutex<Option<String>>,
}

struct Keys {
    vault: Arc<Vault>,
    public: Vec<u8>,
    secret: [u8; 32],
}

impl KeySource for Keys {
    fn keys(&self) -> Result<Vec<KeyEntry>, Refusal> {
        if self.vault.locked.load(Ordering::SeqCst) {
            return Err(Refusal::Locked);
        }
        let pin = self
            .vault
            .pin
            .lock()
            .map_err(|_| Refusal::Internal)?
            .clone();
        Ok(vec![KeyEntry {
            key_id: "k1".into(),
            public_blob: self.public.clone(),
            comment: "throwaway test key".into(),
            exposable: true,
            constraints: KeyConstraints {
                allowed_host_key_fingerprints: pin.map(|p| vec![p]),
                ..KeyConstraints::default()
            },
        }])
    }

    fn with_secret(
        &self,
        _: &str,
        f: &mut dyn FnMut(&[u8]) -> Result<Signature, Refusal>,
    ) -> Result<Signature, Refusal> {
        f(&self.secret)
    }
}

#[derive(Clone, Default)]
struct Owner {
    deny: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<ApprovalPrompt>>>,
}

impl Owner {
    fn take(&self) -> Vec<ApprovalPrompt> {
        self.seen
            .lock()
            .map(|mut s| std::mem::take(&mut *s))
            .unwrap_or_default()
    }
}

impl Approver for Owner {
    fn approve(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome {
        if let Ok(mut seen) = self.seen.lock() {
            seen.push(prompt.clone());
        }
        if self.deny.load(Ordering::SeqCst) {
            ApprovalOutcome::Denied
        } else {
            ApprovalOutcome::Approved
        }
    }
}

/// An `sshd` that is stopped when dropped.
struct Sshd(Child);

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(command: &mut Command) -> io::Result<Output> {
    command.stdin(Stdio::null()).output()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_string()
}

/// A host key pair in `dir`; answers its fingerprint.
fn host_key(dir: &Path) -> Result<String, Box<dyn Error>> {
    let path = dir.join("host_key");
    let made = run(Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&path))?;
    assert!(made.status.success(), "{}", text(&made.stderr));
    let line = fs::read_to_string(dir.join("host_key.pub"))?;
    let blob = public_blob_from_authorized_key(&line).ok_or("host key")?;
    Ok(fingerprint(&blob))
}

#[test]
#[ignore = "needs OpenSSH and permission to run sshd"]
fn ssh_signs_in_through_the_system_agent() -> Result<(), Box<dyn Error>> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let host_fingerprint = host_key(dir)?;
    let user = text(&run(Command::new("id").arg("-un"))?.stdout);

    let key = generate_ed25519()?;
    let public = public_line(&key.public_blob, "throwaway")?;
    fs::write(dir.join("authorized_keys"), format!("{public}\n"))?;
    fs::write(dir.join("key.pub"), format!("{public}\n"))?;

    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let host_public = fs::read_to_string(dir.join("host_key.pub"))?;
    fs::write(
        dir.join("known_hosts"),
        format!("[127.0.0.1]:{port} {host_public}"),
    )?;
    let config = dir.join("sshd_config");
    fs::write(
        &config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {d}/host_key\nPidFile {d}/sshd.pid\n\
             AuthorizedKeysFile {d}/authorized_keys\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin prohibit-password\n\
             ForceCommand echo signed-in\n",
            d = dir.display()
        ),
    )?;
    // Debian's sshd wants its privilege-separation directory.
    let _ = fs::create_dir_all("/run/sshd");
    let _sshd = Sshd(
        Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(&config)
            .stdin(Stdio::null())
            .stderr(fs::File::create(dir.join("sshd.log"))?)
            .spawn()?,
    );
    let until = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            Instant::now() < until,
            "sshd did not start: {}",
            fs::read_to_string(dir.join("sshd.log"))?
        );
        std::thread::yield_now();
    }

    let vault = Arc::new(Vault::default());
    let owner = Owner::default();
    let socket = dir.join("ward").join("ssh.sock");
    let start = || {
        SystemAgent::start(
            &socket,
            Keys {
                vault: Arc::clone(&vault),
                public: key.public_blob.clone(),
                secret: *key.secret,
            },
            owner.clone(),
        )
    };
    let mut agent = start()?;

    let ssh = || {
        run(Command::new("ssh")
            .env("SSH_AUTH_SOCK", &socket)
            .args(["-T", "-F", "/dev/null", "-p", &port.to_string()])
            .args(["-o", "BatchMode=yes", "-o", "IdentityFile=none"])
            .args(["-o", "PreferredAuthentications=publickey"])
            .args(["-o", "StrictHostKeyChecking=yes"])
            .args(["-o", "GlobalKnownHostsFile=/dev/null"])
            .arg("-o")
            .arg(format!(
                "UserKnownHostsFile={}",
                dir.join("known_hosts").display()
            ))
            .arg(format!("{user}@127.0.0.1")))
    };

    // Approved: signed in, and the prompt states what was checked.
    let done = ssh()?;
    assert!(
        done.status.success(),
        "{}\n{}",
        text(&done.stderr),
        fs::read_to_string(dir.join("sshd.log"))?
    );
    assert_eq!(text(&done.stdout), "signed-in");
    let prompts = owner.take();
    assert_eq!(prompts.len(), 1);
    let prompt = prompts.first().ok_or("prompt")?;
    println!("{}", prompt.lines().join("\n"));
    assert_eq!(
        prompt.host_key_fingerprint.as_ref(),
        Some(&host_fingerprint)
    );
    assert_eq!(prompt.claimed.as_ref().map(|c| &c.username), Some(&user));
    let program = prompt.client.executable.clone().unwrap_or_default();
    assert!(program.ends_with("ssh"), "{program}");

    // Denied by the owner.
    owner.deny.store(true, Ordering::SeqCst);
    assert!(!ssh()?.status.success());
    assert_eq!(owner.take().len(), 1);
    owner.deny.store(false, Ordering::SeqCst);
    // Just refused: the key is not asked about again for a while, so this one is turned down without a prompt.
    assert!(!ssh()?.status.success());
    assert!(owner.take().is_empty());
    // A new agent has nothing to remember.
    agent.stop();
    agent = start()?;

    // Pinned to another host: refused before any prompt. Pinned to this one: signs.
    *vault.pin.lock().map_err(|_| "pin")? = Some(format!("SHA256:{}", "A".repeat(43)));
    assert!(!ssh()?.status.success());
    assert!(owner.take().is_empty());
    *vault.pin.lock().map_err(|_| "pin")? = Some(host_fingerprint);
    assert!(ssh()?.status.success());
    owner.take();
    *vault.pin.lock().map_err(|_| "pin")? = None;

    // Locked vault.
    vault.locked.store(true, Ordering::SeqCst);
    assert!(!ssh()?.status.success());
    assert!(owner.take().is_empty());
    vault.locked.store(false, Ordering::SeqCst);

    // The client can list, and cannot remove.
    let ssh_add = |flag: &str| {
        run(Command::new("ssh-add")
            .env("SSH_AUTH_SOCK", &socket)
            .arg(flag))
    };
    assert!(text(&ssh_add("-l")?.stdout).contains("throwaway test key"));
    assert!(!ssh_add("-D")?.status.success());
    assert!(ssh_add("-l")?.status.success());

    // git's kind of signature.
    fs::write(dir.join("commit"), b"made-up commit\n")?;
    let signed = run(Command::new("ssh-keygen")
        .env("SSH_AUTH_SOCK", &socket)
        .args(["-Y", "sign", "-n", "git", "-f"])
        .arg(dir.join("key.pub"))
        .arg(dir.join("commit")))?;
    assert!(signed.status.success(), "{}", text(&signed.stderr));
    assert!(dir.join("commit.sig").exists());
    let prompts = owner.take();
    let prompt = prompts.first().ok_or("prompt")?;
    println!("{}", prompt.lines().join("\n"));

    agent.stop();
    assert!(!socket.exists());
    Ok(())
}
