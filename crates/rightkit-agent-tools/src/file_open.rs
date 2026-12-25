//! The file-open command of a desktop app: a command-line client that names one file, asks the
//! app's local service to open it, starts the app when it is not running, and reports the app's
//! refusals with their codes; and the service's check of the path it is asked to open.
//!
//! Names, codes and wording come in as parameters. The fixed codes are the command contract's:
//! `unreachable` and `unknown` on the client side; `locked`, `internal`, `not_found` and `unsupported`
//! on the service side.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_child_process::OwnedCommand;
use rightkit_daemon::{
    Allowlist, Client, Hosted, RetryPolicy, ServiceConfig, ServiceError, Suite, ERROR_UNAVAILABLE,
};
use serde_json::{json, Value};

use crate::{serve_commands, AppProfile, CommandPolicy};

/// A failed open: the code a caller reads and the message it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenError {
    pub code: String,
    pub message: String,
}

impl OpenError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// The messages a caller reads. The defaults are neutral; an app passes its own wording.
#[derive(Debug, Clone, Copy)]
pub struct Wording<'a> {
    /// The caller named no file.
    pub name_one_file: &'a str,
    /// The named path does not exist or cannot be read.
    pub file_missing: &'a str,
    /// The named path is not a file.
    pub not_a_file: &'a str,
    /// The canonical path is not valid Unicode.
    pub not_unicode: &'a str,
    /// The app does not open the file's format.
    pub unsupported: &'a str,
    /// The app is not installed beside the calling program.
    pub app_not_found: &'a str,
    /// The app could not be started.
    pub app_not_started: &'a str,
}

impl Default for Wording<'_> {
    fn default() -> Self {
        Self {
            name_one_file: "name one file",
            file_missing: "that file does not exist or cannot be read",
            not_a_file: "that path is not a file",
            not_unicode: "the path is not valid Unicode",
            unsupported: "the app does not open this format",
            app_not_found: "the app was not found beside this program",
            app_not_started: "the app could not be started",
        }
    }
}

/// How a client reaches the app's service and starts the app.
#[derive(Debug, Clone, Copy)]
pub struct OpenClient<'a> {
    /// The service name the app registers (`control-<app>`).
    pub service: &'a str,
    /// The caller's name, as the service knows it.
    pub caller: &'a str,
    /// The app's own refusal codes. They pass through unchanged; any other failure is
    /// `unreachable` when the service is down and `unknown` otherwise.
    pub app_refusals: &'a [&'a str],
    /// How long to wait for a started app to answer.
    pub start_wait: Duration,
    /// The pause between attempts while the app starts.
    pub retry_every: Duration,
    pub wording: Wording<'a>,
}

const NETWORK_REFUSED: &str = "network and device paths are not accepted";

// Judged by text: on Windows, only looking at a share contacts its server with the user's login.
// Two leading slashes in any mix, or `\??\`; the long form of a drive path is local.
fn is_network_or_device(raw: &str) -> bool {
    let slash = |c: char| c == '/' || c == '\\';
    if raw.chars().take_while(|c| slash(*c)).count() < 2 {
        return raw.starts_with(slash) && raw.get(1..3) == Some("??");
    }
    !matches!(
        raw.strip_prefix(r"\\?\").map(str::as_bytes),
        Some([drive, b':', b'\\', ..]) if drive.is_ascii_alphabetic()
    )
}

/// The absolute path of the file a caller names. `given` is the caller's path, if it sent one.
pub fn existing_file(given: Option<&str>, wording: &Wording<'_>) -> Result<String, OpenError> {
    let given = given
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| OpenError::new("bad_input", wording.name_one_file))?;
    if is_network_or_device(given) {
        return Err(OpenError::new("bad_input", NETWORK_REFUSED));
    }
    let path = std::fs::canonicalize(given)
        .map_err(|_| OpenError::new("not_found", wording.file_missing))?;
    if !path.is_file() {
        return Err(OpenError::new("not_a_file", wording.not_a_file));
    }
    // A file on a mapped drive (`Z:\a.pdf`) resolves to the share behind it, which `checked_open_path`
    // refuses: such a file keeps the name its user knows it by.
    let path = match path.to_str() {
        Some(real) if is_network_or_device(real) => std::path::absolute(given)
            .map_err(|_| OpenError::new("not_found", wording.file_missing))?,
        _ => path,
    };
    path.into_os_string()
        .into_string()
        .map_err(|_| OpenError::new("bad_input", wording.not_unicode))
}

/// The service's check of a path a caller asks it to open: absolute, an existing file, and of a
/// format the app opens. `is_openable` answers for the format.
pub fn checked_open_path(
    given: &str,
    is_openable: impl Fn(&str) -> bool,
    wording: &Wording<'_>,
) -> Result<PathBuf, ServiceError> {
    // `not_found`, so a client passes the refusal through with its text.
    if is_network_or_device(given) {
        return Err(ServiceError::new("not_found", NETWORK_REFUSED));
    }
    let path = PathBuf::from(given);
    if !path.is_absolute() || !path.is_file() {
        return Err(ServiceError::new("not_found", wording.file_missing));
    }
    if !is_openable(&path.to_string_lossy()) {
        return Err(ServiceError::new("unsupported", wording.unsupported));
    }
    Ok(path)
}

/// The app's side of the open command: who may call it and what a refusal says. The service serves
/// one command, `open`, returns no file content and no path, and refuses while the app's gate is closed.
#[derive(Debug, Clone, Copy)]
pub struct OpenService {
    /// The app key: the service is `control-<app>` and its role `<app>-app`.
    pub app: &'static str,
    /// The app's version.
    pub version: &'static str,
    /// The programs that may call, by the name they give the service.
    pub callers: &'static [&'static str],
    /// What a caller reads while the gate is closed.
    pub locked: &'static str,
    pub wording: Wording<'static>,
}

impl OpenService {
    /// Answer one `open`: the gate first, then [`checked_open_path`], then `deliver`. A gate that is
    /// closed is `locked`, one that cannot be read is `internal`; neither looks at the path.
    pub fn answer(
        &self,
        path: &str,
        unlocked: impl Fn() -> Result<bool, String>,
        is_openable: impl Fn(&str) -> bool,
        deliver: impl Fn(PathBuf),
    ) -> Result<Value, ServiceError> {
        if !unlocked().map_err(|error| ServiceError::new("internal", error))? {
            return Err(ServiceError::new("locked", self.locked));
        }
        deliver(checked_open_path(path, is_openable, &self.wording)?);
        Ok(json!({ "accepted": true }))
    }

    /// Start the service; dropping the returned host ends it.
    pub fn serve(
        self,
        unlocked: impl Fn() -> Result<bool, String> + Send + Sync + 'static,
        is_openable: impl Fn(&str) -> bool + Send + Sync + 'static,
        deliver: impl Fn(PathBuf) + Send + Sync + 'static,
    ) -> Result<Hosted, String> {
        let profile =
            AppProfile::for_app(self.app).with_commands(CommandPolicy::Only(vec!["open".into()]));
        let allowlist = self.callers.iter().fold(Allowlist::new(), |list, caller| {
            list.allow(caller, ["health", "command"])
        });
        let config = ServiceConfig::new(
            &profile.service,
            &format!("{}-app", self.app),
            50,
            self.version,
            allowlist,
        );
        let suite = Suite::resolve().map_err(|error| error.to_string())?;
        serve_commands(&suite, &profile, config, move |_caller, _name, path| {
            self.answer(path, &unlocked, &is_openable, &deliver)
        })
        .map_err(|error| error.to_string())
    }
}

/// Map a service failure to the client's code: the app's own refusals keep their code, a down
/// service is `unreachable`, anything else is `unknown`.
pub fn refusal(error: ServiceError, app_refusals: &[&str]) -> OpenError {
    let code = if app_refusals.contains(&error.code.as_str()) {
        error.code
    } else if error.code == ERROR_UNAVAILABLE {
        "unreachable".to_string()
    } else {
        "unknown".to_string()
    };
    OpenError::new(code, error.message)
}

/// The app bundle that holds `program` (macOS), if there is one.
pub fn bundle_beside(program: &Path) -> Option<PathBuf> {
    program
        .ancestors()
        .find(|folder| folder.extension().is_some_and(|end| end == "app"))
        .map(Path::to_path_buf)
}

/// The app executable named `exe_name` in the same folder as `program`, if it is a file.
pub fn executable_beside(program: &Path, exe_name: &str) -> Option<PathBuf> {
    Some(program.with_file_name(exe_name)).filter(|app| app.is_file())
}

/// The app that ships beside `program`: its bundle on macOS, else the executable `exe_name`.
pub fn app_beside(program: &Path, exe_name: &str) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        bundle_beside(program)
    } else {
        executable_beside(program, exe_name)
    }
}

impl OpenClient<'_> {
    /// Ask the service to open `path`. When the service is down, start the app beside this program
    /// (`exe_name` is its executable name off macOS) and wait for it to answer. The app's
    /// refusals come back with their codes, through [`refusal`].
    pub fn open(
        &self,
        path: &str,
        exe_name: &str,
        is_openable: impl Fn(&str) -> bool,
    ) -> Result<Value, OpenError> {
        if !is_openable(path) {
            return Err(OpenError::new("unsupported", self.wording.unsupported));
        }
        let suite =
            Suite::resolve().map_err(|error| OpenError::new("unreachable", error.to_string()))?;
        let once = RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::default()
        };
        match self.ask(&suite, path, once) {
            Err(error) if error.code == ERROR_UNAVAILABLE => {
                self.start_app(exe_name)?;
                let until_started = RetryPolicy {
                    max_attempts: u32::MAX,
                    backoff: self.retry_every,
                    give_up_after: self.start_wait,
                    ..RetryPolicy::default()
                };
                self.ask(&suite, path, until_started)
                    .map_err(|error| refusal(error, self.app_refusals))
            }
            answer => answer.map_err(|error| refusal(error, self.app_refusals)),
        }
    }

    fn ask(&self, suite: &Suite, path: &str, policy: RetryPolicy) -> Result<Value, ServiceError> {
        let params = json!({ "name": "open", "args": path });
        Client::call_retrying(
            suite,
            self.service,
            self.caller,
            "command",
            params,
            policy,
            &mut |_| {},
        )
    }

    /// Start the app beside the running program, without bringing it to the front.
    fn start_app(&self, exe_name: &str) -> Result<(), OpenError> {
        let missing = || OpenError::new("unreachable", self.wording.app_not_found);
        let program = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .map_err(|_| missing())?;
        let app = app_beside(&program, exe_name).ok_or_else(missing)?;
        let command = if cfg!(target_os = "macos") {
            let mut command = OwnedCommand::new("/usr/bin/open");
            command.command_mut().arg("-g").arg(&app);
            command
        } else {
            OwnedCommand::new(&app)
        };
        command
            .spawn_uncontained_detached()
            .map(|_child| ())
            .map_err(|_| OpenError::new("unreachable", self.wording.app_not_started))
    }
}

#[cfg(test)]
mod network_path_tests {
    use super::*;

    #[test]
    fn a_network_or_device_path_is_refused_by_its_text() {
        let wording = Wording::default();
        for raw in [
            r"\\server\share\a.pdf",
            "//server/share/a.pdf",
            r"\/server\share\a.pdf",
            r"/\server\share\a.pdf",
            r"\\?\UNC\server\share\a.pdf",
            "//?/UNC/server/share/a.pdf",
            r"\??\UNC\server\share\a.pdf",
            r"\\.\C:\a.pdf",
        ] {
            let client = existing_file(Some(raw), &wording).unwrap_err();
            assert_eq!(client.message, NETWORK_REFUSED, "{raw}");
            let service = checked_open_path(raw, |_| true, &wording).unwrap_err();
            assert_eq!(service.message, NETWORK_REFUSED, "{raw}");
        }
    }

    #[test]
    fn a_closed_gate_refuses_before_the_path_is_looked_at_and_delivers_nothing() {
        let service = OpenService {
            app: "sample",
            version: "1.0.0",
            callers: &["sample-cli"],
            locked: "accept the terms first",
            wording: Wording::default(),
        };
        let delivered = std::cell::RefCell::new(Vec::new());
        let deliver = |path: PathBuf| delivered.borrow_mut().push(path);
        let here = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");

        for path in [here, r"\\server\share\a.pdf", "/no/such/file"] {
            let closed = service
                .answer(path, || Ok(false), |_| true, deliver)
                .unwrap_err();
            assert_eq!(
                (closed.code.as_str(), closed.message.as_str()),
                ("locked", "accept the terms first")
            );
            let unread = service
                .answer(path, || Err("unreadable".into()), |_| true, deliver)
                .unwrap_err();
            assert_eq!(unread.code, "internal");
        }
        let refused = service
            .answer(here, || Ok(true), |_| false, deliver)
            .unwrap_err();
        assert_eq!(refused.code, "unsupported");
        assert!(delivered.borrow().is_empty());

        let accepted = service.answer(here, || Ok(true), |_| true, deliver);
        assert_eq!(accepted.ok(), Some(json!({ "accepted": true })));
        assert_eq!(*delivered.borrow(), [PathBuf::from(here)]);
    }

    #[test]
    fn a_path_on_this_computer_is_accepted() {
        for raw in [r"C:\a.pdf", "C:/a.pdf", r"\\?\C:\a.pdf", "/a.pdf", "a.pdf"] {
            assert!(!is_network_or_device(raw), "{raw}");
        }
        let file = std::env::temp_dir().join(format!("rk-file-open-{}.pdf", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let wording = Wording::default();
        let opened = existing_file(file.to_str(), &wording)
            .map(|path| checked_open_path(&path, |_| true, &wording).is_ok());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(opened, Ok(true));
    }
}
