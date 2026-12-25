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

/// The configuration every Windows-only test runs under.
#[cfg(all(test, windows))]
pub(crate) const TEST_CONFIG: ServiceConfig = ServiceConfig {
    app_name: "Testapp",
    service_name: "TestappElevated",
    display_name: "Testapp elevated runner",
    description: "Test service",
    pipe_name: r"\\.\pipe\TestappElevated",
    exe_name: "testapp-elevated.exe",
    folder: &["Testapp"],
    request_id_prefix: "req-",
    device_id_prefix: "dev_",
    command_hash_tag: "test.command.v1",
    approval_tag: "test.approval.v1",
    pins_tag: "test.pins.v1",
    enrol_command: "testapp enrol",
};

/// Sets the process configuration to `TEST_CONFIG` and returns it. Every caller sets the same
/// value, so whichever test runs first wins harmlessly. Only test code calls this.
#[cfg(all(test, windows))]
pub(crate) fn install_test_config() -> &'static ServiceConfig {
    let _ = CONFIG.set(TEST_CONFIG);
    config()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn refused(label: &str, config: ServiceConfig) {
        assert_eq!(
            config.check(),
            Err("the service configuration is not valid".to_string()),
            "{label} must be refused"
        );
    }

    #[test]
    fn the_test_configuration_is_accepted() {
        assert_eq!(TEST_CONFIG.check(), Ok(()));
    }

    #[test]
    fn every_required_text_field_must_be_non_empty() {
        refused(
            "app_name",
            ServiceConfig {
                app_name: "",
                ..TEST_CONFIG
            },
        );
        refused(
            "display_name",
            ServiceConfig {
                display_name: "",
                ..TEST_CONFIG
            },
        );
        refused(
            "description",
            ServiceConfig {
                description: "",
                ..TEST_CONFIG
            },
        );
        refused(
            "request_id_prefix",
            ServiceConfig {
                request_id_prefix: "",
                ..TEST_CONFIG
            },
        );
        refused(
            "device_id_prefix",
            ServiceConfig {
                device_id_prefix: "",
                ..TEST_CONFIG
            },
        );
        refused(
            "command_hash_tag",
            ServiceConfig {
                command_hash_tag: "",
                ..TEST_CONFIG
            },
        );
        refused(
            "approval_tag",
            ServiceConfig {
                approval_tag: "",
                ..TEST_CONFIG
            },
        );
        refused(
            "pins_tag",
            ServiceConfig {
                pins_tag: "",
                ..TEST_CONFIG
            },
        );
        refused(
            "enrol_command",
            ServiceConfig {
                enrol_command: "",
                ..TEST_CONFIG
            },
        );
    }

    #[test]
    fn names_with_path_separators_colons_quotes_control_text_or_dot_segments_are_refused() {
        refused(
            "service_name with a backslash",
            ServiceConfig {
                service_name: r"a\b",
                ..TEST_CONFIG
            },
        );
        refused(
            "service_name with a slash",
            ServiceConfig {
                service_name: "a/b",
                ..TEST_CONFIG
            },
        );
        refused(
            "service_name with a colon",
            ServiceConfig {
                service_name: "a:b",
                ..TEST_CONFIG
            },
        );
        refused(
            "service_name with a quote",
            ServiceConfig {
                service_name: "a\"b",
                ..TEST_CONFIG
            },
        );
        refused(
            "service_name with a newline",
            ServiceConfig {
                service_name: "a\nb",
                ..TEST_CONFIG
            },
        );
        refused(
            "service_name dot",
            ServiceConfig {
                service_name: ".",
                ..TEST_CONFIG
            },
        );
        refused(
            "service_name dot-dot",
            ServiceConfig {
                service_name: "..",
                ..TEST_CONFIG
            },
        );
        refused(
            "exe_name with a backslash",
            ServiceConfig {
                exe_name: r"x\testapp.exe",
                ..TEST_CONFIG
            },
        );
    }

    #[test]
    fn the_program_must_be_an_exe_name() {
        refused(
            "exe_name without .exe",
            ServiceConfig {
                exe_name: "testapp-elevated",
                ..TEST_CONFIG
            },
        );
        refused(
            "exe_name ending in .dll",
            ServiceConfig {
                exe_name: "testapp.dll",
                ..TEST_CONFIG
            },
        );
    }

    #[test]
    fn the_pipe_must_be_a_single_local_pipe_name() {
        refused(
            "pipe without its prefix",
            ServiceConfig {
                pipe_name: "TestappElevated",
                ..TEST_CONFIG
            },
        );
        refused(
            "pipe with an empty name",
            ServiceConfig {
                pipe_name: r"\\.\pipe\",
                ..TEST_CONFIG
            },
        );
        refused(
            "pipe with a nested path",
            ServiceConfig {
                pipe_name: r"\\.\pipe\a\b",
                ..TEST_CONFIG
            },
        );
    }

    #[test]
    fn the_folders_must_be_present_and_single_plain_names() {
        refused(
            "no folders",
            ServiceConfig {
                folder: &[],
                ..TEST_CONFIG
            },
        );
        refused(
            "a parent-directory folder",
            ServiceConfig {
                folder: &["Testapp", ".."],
                ..TEST_CONFIG
            },
        );
        refused(
            "a folder with a colon",
            ServiceConfig {
                folder: &["a:b"],
                ..TEST_CONFIG
            },
        );
        refused(
            "an empty folder",
            ServiceConfig {
                folder: &[""],
                ..TEST_CONFIG
            },
        );
    }

    #[test]
    fn an_invalid_configuration_stops_run_before_any_command_is_read() {
        let bad = ServiceConfig {
            exe_name: "testapp-elevated",
            ..TEST_CONFIG
        };
        assert_eq!(
            run(bad, &["bogus-command".to_string()]),
            Err("the service configuration is not valid".to_string())
        );
    }

    #[test]
    fn the_program_name_drops_the_exe_extension() {
        assert_eq!(TEST_CONFIG.program(), "testapp-elevated");
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn run_refuses_to_start_off_windows() {
        let config = ServiceConfig {
            app_name: "Testapp",
            service_name: "TestappElevated",
            display_name: "Testapp elevated runner",
            description: "Test service",
            pipe_name: r"\\.\pipe\TestappElevated",
            exe_name: "testapp-elevated.exe",
            folder: &["Testapp"],
            request_id_prefix: "req-",
            device_id_prefix: "dev_",
            command_hash_tag: "test.command.v1",
            approval_tag: "test.approval.v1",
            pins_tag: "test.pins.v1",
            enrol_command: "testapp enrol",
        };
        assert_eq!(
            run(config, &[]),
            Err("testapp-elevated runs on Windows only".to_string())
        );
    }
}
