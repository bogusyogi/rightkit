//! A Windows service that runs one owner-approved administrator command at a time.
//!
//! Callers are limited to the owner recorded at install: the pipe's access list grants SYSTEM and
//! that SID only, remote clients are rejected, and each connection's process user is checked again.
//! A run needs a fresh request whose digest matches the command, a signature by an enrolled key, an
//! unused nonce and request id, the owner's Windows password, and a program, folder and named files
//! that only administrators can change. Every check fails closed.

#[cfg(windows)]
mod approval;
#[cfg(windows)]
mod ownerkeys;
#[cfg(windows)]
mod policy;
#[cfg(windows)]
mod protocol;
#[cfg(windows)]
mod run;
#[cfg(windows)]
mod service;

/// What the app names. No field has a default.
#[derive(Clone, Copy, Debug)]
pub struct ServiceConfig {
    /// The app's name in refusal messages.
    pub app_name: &'static str,
    /// The Windows service and event source name.
    pub service_name: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    /// A local pipe, `\\.\pipe\<name>`.
    pub pipe_name: &'static str,
    /// The service program's file name in its install folder.
    pub exe_name: &'static str,
    /// Folder names under `%ProgramFiles%` (program) and `%ProgramData%` (state).
    pub folder: &'static [&'static str],
    pub request_id_prefix: &'static str,
    pub device_id_prefix: &'static str,
    /// Domain tag of the command digest; the client hashes with the same one.
    pub command_hash_tag: &'static str,
    /// Domain tag of the message the approving device signs.
    pub approval_tag: &'static str,
    /// Domain tag of the digest that pins the program and named files.
    pub pins_tag: &'static str,
    /// The command a refusal tells the owner to run to enrol a device.
    pub enrol_command: &'static str,
}

#[cfg(windows)]
static CONFIG: std::sync::OnceLock<ServiceConfig> = std::sync::OnceLock::new();

#[cfg(windows)]
pub(crate) fn config() -> &'static ServiceConfig {
    match CONFIG.get() {
        Some(config) => config,
        None => std::process::abort(),
    }
}

#[cfg(windows)]
impl ServiceConfig {
    fn check(&self) -> Result<(), String> {
        let name = |text: &str| {
            !text.is_empty()
                && text != "."
                && text != ".."
                && !text
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\\' | '/' | ':' | '"'))
        };
        let texts = [
            self.app_name,
            self.display_name,
            self.description,
            self.request_id_prefix,
            self.device_id_prefix,
            self.command_hash_tag,
            self.approval_tag,
            self.pins_tag,
            self.enrol_command,
        ];
        let pipe = self.pipe_name.strip_prefix(r"\\.\pipe\");
        if texts.iter().any(|t| t.is_empty())
            || !name(self.service_name)
            || !pipe.is_some_and(name)
            || !(name(self.exe_name) && self.exe_name.ends_with(".exe"))
            || self.folder.is_empty()
            || !self.folder.iter().all(|part| name(part))
        {
            return Err("the service configuration is not valid".to_string());
        }
        Ok(())
    }

    fn program(&self) -> &'static str {
        self.exe_name.strip_suffix(".exe").unwrap_or(self.exe_name)
    }
}

/// Runs the command in `args` (the program's arguments, without its name).
#[cfg(windows)]
pub fn run(config: ServiceConfig, args: &[String]) -> Result<(), String> {
    config.check()?;
    if CONFIG.set(config).is_err() {
        return Err("the service is already configured".to_string());
    }
    match args.first().map(String::as_str) {
        Some("--service") => service::run_as_service(),
        Some("install")
            if args.get(1).map(String::as_str) == Some("--owner") && args.len() == 3 =>
        {
            service::install(&args[2])
        }
        Some("uninstall") => service::uninstall(),
        Some("enrol")
            if args.len() == 7
                && args[1] == "--computer"
                && args[3] == "--device"
                && args[5] == "--key" =>
        {
            approval::enrol(&args[2], &args[4], &args[6])
        }
        Some("owner-enrol") if args.len() == 5 && args[1] == "--device" && args[3] == "--key" => {
            ownerkeys::enrol(&args[2], &args[4])
        }
        Some("owner-revoke") if args.len() == 3 && args[1] == "--key" => {
            ownerkeys::revoke(&args[2])
        }
        Some("revoke") if args.len() == 3 && matches!(args[1].as_str(), "--key" | "--device") => {
            approval::revoke(&args[2])
        }
        _ => Err(format!(
            "usage: {} --service | install --owner <SID> | uninstall | enrol --computer <id> --device <id> --key <hex> | revoke --key <id> | owner-enrol --device <device> --key <hex> | owner-revoke --key <id|all>",
            config.program()
        )),
    }
}

#[cfg(not(windows))]
pub fn run(config: ServiceConfig, _args: &[String]) -> Result<(), String> {
    Err(format!(
        "{} runs on Windows only",
        config
            .exe_name
            .strip_suffix(".exe")
            .unwrap_or(config.exe_name)
    ))
}
