//! The native-messaging host executable. The browser starts it; it speaks frames on stdin and stdout and nothing else.
//! The program itself is [`rightkit_vault_native_host::run_host`]; this file only names the RightPass layout.
use std::process::ExitCode;

use rightkit_vault_native_host::{run_host, HostProfile, ManifestFolder, BROKER_APP};

/// The RightPass layout: the broker's service name, the engine installed next to this executable, and the manifests
/// beside it.
const PROFILE: HostProfile<'static> = HostProfile {
    service: "rightpass-vault",
    app: BROKER_APP,
    engine_name: "rightpass-engine",
    manifest_folder: ManifestFolder::Beside,
};

fn main() -> ExitCode {
    run_host(&PROFILE)
}
