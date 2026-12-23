//! Process crash capture through `rightkit-crash`: one panic hook per app process.
//! Reports are redacted by RightKit and written under the resolved data folder's `logs` folder.
//! The shell's renderer error service records under the same config.

pub use rightkit_crash::ProcessKind;
use rightkit_crash::{install_process_hook, CrashConfig};
use std::path::PathBuf;

/// `logs` under an app folder; the engine builds its crash folder the same way from
/// `mode::roots(..).app_dir`, so both processes write beside each other (R4).
fn logs_dir(app_dir: &std::path::Path) -> PathBuf {
    app_dir.join(crate::host::host().files.crash_dir)
}

/// Where crash reports go: `<data dir>/logs`, beside the diagnostic logs. The data
/// dir is `roots(..).app_dir`.
fn crash_dir() -> PathBuf {
    logs_dir(&crate::db::data_dir())
}

/// Crash config for this process, shared by the panic hook and the shell's renderer error service.
pub fn crash_config() -> CrashConfig {
    let host = crate::host::host();
    let info = (host.build)();
    let mut config = CrashConfig::new(host.identity.product_name, info.version, crash_dir());
    config.build = Some(info.commit_short);
    config
}

/// Install the panic hook for this process. Call once, through `host::install_crash_hook`.
pub(crate) fn install(kind: ProcessKind) {
    install_process_hook(kind, crash_config());
}
