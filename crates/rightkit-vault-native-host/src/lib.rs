//! Browser native-messaging host for the Right Suite password vault.
//!
//! The browser extension is thin: it holds no key and no vault. It asks this host, which the browser starts per port
//! and which asks the app's engine over the vault broker. Everything that decides whether a credential leaves is
//! either here (the matcher) or in the engine (lock state, approval); never in the extension and never in a page.
//!
//! * [`frame`]: the browser's framing, a 4-byte native-endian length then UTF-8 JSON. Inbound frames are capped at
//!   [`frame::MAX_INBOUND_BYTES`]; a frame that is empty, over the cap or cut short ends the process, because the
//!   stream can no longer be trusted to be on a frame boundary.
//! * [`identity`]: who started the host. The browser names the calling extension in the command line (Chromium: its
//!   origin; Firefox: its id). That is checked against the allowlist in the host manifests next to the executable.
//!   The command line is an assertion by whoever launched the process, not a credential, so before any frame is read
//!   the parent process must be a signed (on Linux, system-installed) browser of the family it claims (see the README).
//! * [`protocol`]: the requests. Only `hello` and `pair` may be unsigned; everything else arrives signed by a key the
//!   owner paired with the app, and the engine checks it before the host acts (contract C7). There
//!   is no method that lists the vault, reveals by id, saves, deletes, locks or unlocks. `lockdown` asks the engine,
//!   on a service the host manifests name, whether an agent session is active, and answers locked when it cannot know.
//! * [`register`]: per-user registration of the host with each browser (macOS, Linux, Windows). It writes the
//!   host manifest for each browser from the bundled ones, with only `path` replaced, and reports what it did.
//! * [`upstream`]: the broker connection, as the app's extension label, with the engine's executable verified before the
//!   first byte is written.
//!
//! **The fill decision.** A fill needs an origin the browser gave the extension, the top frame (`frame_id` 0, with
//! `origin` equal to `top_origin`), and an item the matcher ([`rightkit_password_vault::WebBinding`]) offers for that
//! exact origin. The host asks the engine for its matches, then decides again itself with the strict matcher from
//! the item's saved origins, and reveals only the `password` of an item that passed both. An item id alone reveals
//! nothing.
//!
//! **What an error says.** Every error is one of the fixed codes of [`protocol::Code`]. Nothing the engine said, and
//! nothing about which item exists, is echoed.

mod browser_parent;
#[cfg(feature = "commands")]
pub mod commands;
pub mod frame;
pub mod identity;
pub mod protocol;
pub mod register;
pub mod upstream;

/// The engine method this host calls while an agent is using the browser, for [`register::command_line::LockdownNames`].
pub use rightkit_password_vault::names::BROWSER_LOCKDOWN as LOCKDOWN;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use zeroize::Zeroizing;

use crate::frame::{read_frame, write_frame, FrameError, MAX_INBOUND_BYTES, MAX_OUTBOUND_BYTES};
use crate::identity::{admit, load_allowlist, load_lockdown, manifest_dir};
use crate::protocol::Host;
use crate::upstream::{BrokerLockdown, BrokerUpstream, UpstreamConfig};

/// The wire protocol version in every request and reply.
pub const PROTOCOL_VERSION: u32 = 1;

const EXIT_REFUSED: u8 = 2;
const EXIT_STREAM: u8 = 1;

/// Where the host manifests sit, relative to the host executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestFolder {
    /// Beside the executable.
    Beside,
    /// A packaged macOS app keeps them in its bundle's `Contents/Resources`, which its signature seals; everywhere
    /// else, beside the executable (see [`identity::manifest_dir`]).
    MacBundle,
}

/// What one installed copy of the host runs as. The caller names it; the program run by [`run_host`] is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostProfile<'a> {
    /// The native-messaging host name browsers connect to (`connectNative`, `name` in the host manifests, and
    /// `<host_name>.json` / `<host_name>.firefox.json`).
    pub host_name: &'a str,
    /// The broker service the engine answers on.
    pub service: &'a str,
    /// The app label the host presents to the broker in `hello`.
    pub app: &'a str,
    /// The engine's executable name without `.exe`; on Windows `.exe` is appended.
    pub engine_name: &'a str,
    /// Where the host manifests are read from.
    pub manifest_folder: ManifestFolder,
}

/// Run the native-messaging host: admit the calling extension, then answer frames on stdin and stdout until the
/// browser closes the stream. A refusal or a broken stream prints one line to stderr and sets the exit code.
///
/// Stdout carries frames only: any other byte there would corrupt the stream, so diagnostics go to stderr and never
/// contain a request or a secret.
pub fn run_host(profile: &HostProfile<'_>) -> ExitCode {
    match run(profile) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, reason)) => {
            let _written = writeln!(io::stderr(), "rightkit-vault-native-host: {reason}").is_ok();
            ExitCode::from(code)
        }
    }
}

fn run(profile: &HostProfile<'_>) -> Result<(), (u8, String)> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(OsString::into_string)
        .collect::<Result<_, _>>()
        .map_err(|_| (EXIT_REFUSED, "an argument is not text".to_string()))?;
    let dir = own_dir().ok_or((
        EXIT_REFUSED,
        "the executable could not be located".to_string(),
    ))?;
    // The allowlist and the lockdown upstream come from the host manifests installed with this executable.
    let manifests = manifest_folder(profile.manifest_folder, &dir);
    let allowlist =
        load_allowlist(&manifests, profile.host_name).map_err(|e| (EXIT_REFUSED, e.to_string()))?;
    let caller = admit(&args, &allowlist).map_err(|e| (EXIT_REFUSED, e.to_string()))?;
    // The command line is only a claim: the process that started the host must be a browser of that family.
    browser_parent::verify(caller.browser).map_err(|e| (EXIT_REFUSED, e.to_string()))?;
    // `rightkit_lockdown` in the manifests names the engine's browser service; absent, the host answers every
    // lockdown as locked.
    let lockdown =
        load_lockdown(&manifests, profile.host_name).map_err(|e| (EXIT_REFUSED, e.to_string()))?;
    let engine = engine_file_name(profile.engine_name);

    let mut host = Host::new(
        profile.host_name,
        BrokerUpstream::new(UpstreamConfig {
            service: profile.service.to_string(),
            app: profile.app.to_string(),
            engine_file_name: engine.clone(),
        }),
        caller,
    );
    if let Some(target) = lockdown {
        host = host
            .with_lockdown(Box::new(BrokerLockdown::new(target.clone(), &engine)))
            .with_gate(Box::new(BrokerLockdown::new(target, &engine)));
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let frame = match read_frame(&mut input, MAX_INBOUND_BYTES) {
            Ok(frame) => Zeroizing::new(frame),
            Err(FrameError::Closed) => return Ok(()),
            // Not on a frame boundary any more: stop, do not resynchronise.
            Err(e) => return Err((EXIT_STREAM, e.to_string())),
        };
        let reply = host.handle(&frame);
        write_frame(&mut output, &reply, MAX_OUTBOUND_BYTES)
            .map_err(|e| (EXIT_STREAM, e.to_string()))?;
    }
}

/// The directory of the running executable, with symlinks resolved.
fn own_dir() -> Option<PathBuf> {
    let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    exe.parent().map(PathBuf::from)
}

/// The engine's file name next to the executable: `name` on Unix, `name.exe` on Windows.
fn engine_file_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// The folder the host manifests are read from, for a host executable in `program_dir`.
fn manifest_folder(rule: ManifestFolder, program_dir: &Path) -> PathBuf {
    match rule {
        ManifestFolder::Beside => program_dir.to_path_buf(),
        ManifestFolder::MacBundle => manifest_dir(program_dir),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{engine_file_name, manifest_folder, ManifestFolder};

    #[test]
    fn beside_reads_the_program_folder() {
        let dir = Path::new("/opt/host");
        assert_eq!(manifest_folder(ManifestFolder::Beside, dir), dir);
    }

    #[test]
    fn mac_bundle_reads_resources() {
        let dir = Path::new("/Apps/Vault.app/Contents/MacOS");
        assert_eq!(
            manifest_folder(ManifestFolder::MacBundle, dir),
            Path::new("/Apps/Vault.app/Contents/Resources")
        );
        let loose = Path::new("/opt/host");
        assert_eq!(manifest_folder(ManifestFolder::MacBundle, loose), loose);
    }

    #[test]
    fn engine_name_gets_exe_only_on_windows() {
        let expected = if cfg!(windows) {
            "engine.exe"
        } else {
            "engine"
        };
        assert_eq!(engine_file_name("engine"), expected);
    }
}
