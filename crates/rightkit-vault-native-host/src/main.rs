//! The native-messaging host executable. The browser starts it; it speaks frames on stdin and stdout and nothing else.
//! Stdout carries frames only: any other byte there would corrupt the stream, so diagnostics go to stderr and never
//! contain a request or a secret.
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use rightkit_vault_native_host::frame::{
    read_frame, write_frame, FrameError, MAX_INBOUND_BYTES, MAX_OUTBOUND_BYTES,
};
use rightkit_vault_native_host::identity::{admit, load_allowlist, load_lockdown};
use rightkit_vault_native_host::protocol::Host;
use rightkit_vault_native_host::upstream::{BrokerLockdown, BrokerUpstream, UpstreamConfig};
use rightkit_vault_native_host::BROKER_APP;
use zeroize::Zeroizing;

/// The RightPass layout: the broker's service name, and the engine installed next to this executable.
const SERVICE: &str = "rightpass-vault";
const ENGINE_FILE: &str = if cfg!(windows) {
    "rightpass-engine.exe"
} else {
    "rightpass-engine"
};

const EXIT_REFUSED: u8 = 2;
const EXIT_STREAM: u8 = 1;

fn own_dir() -> Option<PathBuf> {
    let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    exe.parent().map(PathBuf::from)
}

fn run() -> Result<(), (u8, String)> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(OsString::into_string)
        .collect::<Result<_, _>>()
        .map_err(|_| (EXIT_REFUSED, "an argument is not text".to_string()))?;
    let dir = own_dir().ok_or((
        EXIT_REFUSED,
        "the executable could not be located".to_string(),
    ))?;
    let allowlist = load_allowlist(&dir).map_err(|e| (EXIT_REFUSED, e.to_string()))?;
    let caller = admit(&args, &allowlist).map_err(|e| (EXIT_REFUSED, e.to_string()))?;

    // The lockdown service, app and method come from the host manifests (`rightkit_lockdown`); none is built in.
    let lockdown = load_lockdown(&dir).map_err(|e| (EXIT_REFUSED, e.to_string()))?;

    let mut host = Host::new(
        BrokerUpstream::new(UpstreamConfig {
            service: SERVICE.to_string(),
            app: BROKER_APP.to_string(),
            engine_file_name: ENGINE_FILE.to_string(),
        }),
        caller,
    );
    if let Some(target) = lockdown {
        host = host.with_lockdown(Box::new(BrokerLockdown::new(target, ENGINE_FILE)));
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

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, reason)) => {
            let _written = writeln!(io::stderr(), "rightkit-vault-native-host: {reason}").is_ok();
            ExitCode::from(code)
        }
    }
}
