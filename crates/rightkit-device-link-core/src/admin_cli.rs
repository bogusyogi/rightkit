//! The approval-key and elevated-service commands of a command line. The host names its files and
//! service and words what is shown and refused.

use std::io::IsTerminal;
#[cfg(unix)]
use std::path::PathBuf;

use rightkit_app_cli::args::{self, BadOption};
use rightkit_app_cli::engine::Failure;
use rightkit_owner_approvals::admin_sig::fingerprint;
use serde_json::{Value, json};

#[cfg(windows)]
use crate::admin_keys::KeyEdit;
use crate::admin_keys::{self, BadOffer, OfferedKey};
#[cfg(windows)]
use crate::admin_win::{InstallFailure, KeyEditFailure, WindowsService};

/// The command-line program shipped with the running app, or `None` when it is not there:
/// `Helpers\<name>.exe` beside the program on Windows, else `<name>` four folders up, which is
/// `Contents/Helpers` for a helper app inside it.
pub fn bundled_cli(name: &str) -> std::io::Result<Option<std::path::PathBuf>> {
    let exe = std::env::current_exe()?;
    #[cfg(windows)]
    let path = exe
        .parent()
        .map(|dir| dir.join("Helpers").join(format!("{name}.exe")));
    #[cfg(not(windows))]
    let path = exe.ancestors().nth(4).map(|dir| dir.join(name));
    Ok(path.filter(|path| path.is_file()))
}

/// What taking a device's admin right away does first: unless `allow`, its approval key is revoked
/// through the bundled command line (`admin revoke --prompt --device`), so a failed revoke leaves
/// the right in place. `missing` is the error when the command line is not there.
pub fn revoke_before_admin_change(
    allow: bool,
    device_id: &str,
    cli: &str,
    missing: &str,
) -> Result<(), String> {
    if allow {
        return Ok(());
    }
    let helper = bundled_cli(cli)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| missing.to_string())?;
    let mut command = rightkit_child_process::command_std(helper);
    command.args(["admin", "revoke", "--prompt", "--device", device_id]);
    rightkit_child_process::run_or_stderr(&mut command).map(|_| ())
}

/// A change of a device's admin right, in order: `revoke(allow, device_id)` runs first
/// ([`revoke_before_admin_change`] on a blocking thread, with the host's words) and `send` carries
/// the `device.phone.access.set` parameters only when it succeeded.
///
/// # Errors
///
/// `revoke`'s, with nothing sent, else `send`'s.
pub async fn change_admin_right<T, Revoked, Sent>(
    device_id: String,
    allow: bool,
    revoke: impl FnOnce(bool, String) -> Revoked,
    send: impl FnOnce(Value) -> Sent,
) -> Result<T, String>
where
    Revoked: std::future::Future<Output = Result<(), String>>,
    Sent: std::future::Future<Output = Result<T, String>>,
{
    revoke(allow, device_id.clone()).await?;
    send(json!({ "deviceId": device_id, "admin": allow })).await
}

/// The parameters that file one command to run as root, after the owner approves it.
pub fn run_params(
    on: &str,
    argv: &[String],
    reason: &str,
    agent: &str,
    cwd: Option<&str>,
) -> Value {
    let mut params = json!({
        "op": "submit",
        "on": on,
        "argv": argv,
        "reason": reason,
        "agent": agent,
    });
    if let Some(cwd) = cwd {
        params["cwd"] = json!(cwd);
    }
    params
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyVerb {
    Keys,
    Enrol,
    Revoke,
}

impl KeyVerb {
    pub fn parse(word: &str) -> Option<KeyVerb> {
        match word {
            "keys" => Some(Self::Keys),
            "enrol" => Some(Self::Enrol),
            "revoke" => Some(Self::Revoke),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Keys => "keys",
            Self::Enrol => "enrol",
            Self::Revoke => "revoke",
        }
    }
}

/// What the host's key commands work with.
pub struct KeyHost<'a> {
    /// One call to the admin method.
    pub call: &'a dyn Fn(Value) -> Result<Value, Failure>,
    /// The root-owned key file.
    #[cfg(unix)]
    pub key_file: &'a str,
    /// The host's private state folder.
    #[cfg(unix)]
    pub state: fn() -> Option<PathBuf>,
    /// The revoke dialog's question. It must hold no `"` or `\`.
    #[cfg(unix)]
    pub prompt_text: &'a str,
    /// Said when another change is running.
    #[cfg(unix)]
    pub busy: &'a str,
    #[cfg(windows)]
    pub service: &'static WindowsService,
}

#[derive(Debug)]
pub enum KeyStop {
    Option(BadOption),
    /// The offers could not be read.
    Offers(Failure),
    NotATerminal,
    Offer(BadOffer),
    /// The typed fingerprint could not be read.
    Unread(String),
    /// The typed fingerprint did not match.
    Mismatch,
    /// Nothing names what to revoke.
    NoTarget,
    NoStateFolder,
    /// The elevated service is not installed.
    NotInstalled,
    NoSuchKey(String),
    /// The service did not record the change.
    NotRecorded,
    /// Words from the key store, the service or the system.
    Said(String),
}

#[derive(Debug)]
pub enum KeyDone {
    Listed {
        /// `(key id, device, revoked)`.
        enrolled: Vec<(String, String, bool)>,
        /// The engine's offers, an array.
        offered: Value,
    },
    /// The targets were not enrolled, so nothing was written.
    NothingEnrolled { targets: Vec<String> },
    /// The service holds nothing to revoke.
    NothingToRevoke,
    Enrolled {
        key_id: String,
        targets: Vec<String>,
    },
    Revoked {
        key_id: String,
        targets: Vec<String>,
    },
}

impl KeyDone {
    /// What a machine reads; `None` where only words are printed.
    pub fn receipt(&self) -> Option<Value> {
        match self {
            Self::Listed { enrolled, offered } => Some(json!({
                "enrolled": enrolled.iter().map(|(k, d, r)| json!({"keyId": k, "fingerprint": fingerprint(k), "deviceId": d, "revoked": r})).collect::<Vec<_>>(),
                "offers": offered,
            })),
            Self::NothingEnrolled { targets } => Some(
                json!({ "ok": true, "action": "revoke", "targets": targets, "enrolled": false }),
            ),
            Self::NothingToRevoke => None,
            Self::Enrolled { key_id, targets } => {
                Some(json!({ "ok": true, "action": "enrol", "keyId": key_id, "targets": targets }))
            }
            Self::Revoked { key_id, targets } => {
                Some(json!({ "ok": true, "action": "revoke", "keyId": key_id, "targets": targets }))
            }
        }
    }
}

fn enrolled(_host: &KeyHost<'_>) -> Result<Vec<(String, String, bool)>, KeyStop> {
    #[cfg(unix)]
    let keys = rightkit_owner_approvals::admin_sig::enrolled_keys()
        .map_err(|e| KeyStop::Said(e.message))?
        .into_iter()
        .map(|k| (k.key_id, k.device_id, k.revoked))
        .collect();
    #[cfg(windows)]
    let keys = _host
        .service
        .enrolled_keys()
        .map_err(|e| KeyStop::Said(e.message))?;
    Ok(keys)
}

/// Lists, enrols or revokes phone approval keys. Enrol and revoke need a terminal (revoke with
/// `--prompt` excepted); `show` presents an offered key before its fingerprint is read back.
pub fn key_command(
    host: &KeyHost<'_>,
    verb: KeyVerb,
    rest: &[String],
    show: impl FnOnce(&OfferedKey, String),
) -> Result<KeyDone, KeyStop> {
    let names = ["--device", "--key"];
    let ([device, key], prompt) = if verb == KeyVerb::Revoke {
        args::named_options(rest, names, ["--prompt"]).map(|(values, [prompt])| (values, prompt))
    } else {
        args::named_values(rest, names).map(|values| (values, false))
    }
    .map_err(KeyStop::Option)?;
    let offers = (host.call)(json!({ "op": "offers" }));
    if verb == KeyVerb::Keys {
        let enrolled = enrolled(host)?;
        let offered = offers
            .as_ref()
            .ok()
            .and_then(|o| o.get("offers").cloned())
            .unwrap_or(json!([]));
        return Ok(KeyDone::Listed { enrolled, offered });
    }
    if !prompt && (!std::io::stdin().is_terminal() || !std::io::stdout().is_terminal()) {
        return Err(KeyStop::NotATerminal);
    }

    let mut computer = String::new();
    let mut offered = None;
    let mut targets: Vec<String> = Vec::new();
    if verb == KeyVerb::Enrol {
        let offers = offers.map_err(KeyStop::Offers)?;
        computer = offers
            .get("computerId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let offer = admin_keys::pick_offer(&offers, device.as_deref()).map_err(KeyStop::Offer)?;
        show(&offer, fingerprint(&offer.key_id));
        let mut typed = String::new();
        std::io::stdin()
            .read_line(&mut typed)
            .map_err(|e| KeyStop::Unread(e.to_string()))?;
        if !admin_keys::fingerprint_confirmed(&typed, &offer.key_id) {
            return Err(KeyStop::Mismatch);
        }
        offered = Some(offer);
    } else {
        if let Some(k) = key.or(device) {
            targets.push(admin_keys::typed_target(&k));
        } else if let Ok(o) = &offers {
            targets = admin_keys::revoked_devices(o);
        }
        if targets.is_empty() {
            return Err(KeyStop::NoTarget);
        }
    }
    let key_id = offered
        .as_ref()
        .map(|o| o.key_id.clone())
        .unwrap_or_default();

    #[cfg(unix)]
    {
        use rightkit_owner_approvals::key_file_write::{self, Enrol, KeyChange, Written};

        let state = (host.state)().ok_or(KeyStop::NoStateFolder)?;
        let written = key_file_write::apply(KeyChange {
            key_file: host.key_file,
            state: &state,
            enrol: offered.as_ref().map(|offer| Enrol {
                computer_id: &computer,
                device_id: &offer.device_id,
                public_key: &offer.public_hex,
                key_id: &offer.key_id,
            }),
            targets: &targets,
            prompt,
            prompt_text: host.prompt_text,
            busy: host.busy,
        })
        .map_err(KeyStop::Said)?;
        if written == Written::NothingEnrolled {
            return Ok(KeyDone::NothingEnrolled { targets });
        }
    }
    #[cfg(windows)]
    {
        if !host.service.service_image().is_file() {
            return Err(KeyStop::NotInstalled);
        }
        if offered.is_none() {
            let known = enrolled(host)?;
            targets = admin_keys::revocable(&known, &targets, prompt)
                .map_err(|missing| KeyStop::NoSuchKey(missing.to_string()))?;
            if targets.is_empty() {
                return Ok(KeyDone::NothingToRevoke);
            }
        }
        let edit = match &offered {
            Some(key) => KeyEdit::Enrol {
                computer_id: &computer,
                key,
            },
            None => KeyEdit::Revoke(&targets),
        };
        host.service
            .apply_key_edit(&edit)
            .map_err(|failure| match failure {
                KeyEditFailure::Elevation(e) => KeyStop::Said(e.message),
                KeyEditFailure::NotRecorded => KeyStop::NotRecorded,
            })?;
    }
    Ok(if verb == KeyVerb::Enrol {
        KeyDone::Enrolled { key_id, targets }
    } else {
        KeyDone::Revoked { key_id, targets }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceVerb {
    Status,
    Install,
    Uninstall,
}

impl ServiceVerb {
    pub fn parse(word: &str) -> Option<ServiceVerb> {
        match word {
            "status" => Some(Self::Status),
            "install-service" => Some(Self::Install),
            "uninstall-service" => Some(Self::Uninstall),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Install => "install-service",
            Self::Uninstall => "uninstall-service",
        }
    }
}

/// What `admin run` asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRequest {
    pub on: String,
    pub reason: String,
    pub cwd: Option<String>,
    pub from: Option<String>,
    pub argv: Vec<String>,
}

/// What an `admin` command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdminCommand {
    Help,
    Service(ServiceVerb),
    /// A key command and the words after it.
    Key(KeyVerb, Vec<String>),
    Run(RunRequest),
}

/// Why an `admin` command line was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadAdmin {
    Unknown(String),
    /// Nothing after `--`.
    NoCommand,
    UnknownOption(String),
    NoValue(String),
    /// `run` without `--on` or `--reason`.
    Incomplete,
}

/// Reads the words after `admin`; everything after `--` is the command to run, as typed.
pub fn route(arguments: &[String]) -> Result<AdminCommand, BadAdmin> {
    let (before, tail) = args::split_literal(arguments);
    if before.is_empty()
        || before
            .iter()
            .any(|a| matches!(a.as_str(), "help" | "--help" | "-h"))
    {
        return Ok(AdminCommand::Help);
    }
    if let Some(verb) = ServiceVerb::parse(&before[0]) {
        return Ok(AdminCommand::Service(verb));
    }
    if let Some(verb) = KeyVerb::parse(&before[0]) {
        return Ok(AdminCommand::Key(verb, before[1..].to_vec()));
    }
    if before[0] != "run" {
        return Err(BadAdmin::Unknown(before[0].clone()));
    }
    let argv: Vec<String> = tail.map(<[String]>::to_vec).unwrap_or_default();
    if argv.is_empty() {
        return Err(BadAdmin::NoCommand);
    }
    let [on, reason, cwd, from] =
        args::named_values(&before[1..], ["--on", "--reason", "--cwd", "--from"]).map_err(
            |bad| match bad {
                BadOption::Unknown(other) => BadAdmin::UnknownOption(other),
                BadOption::NoValue(flag) => BadAdmin::NoValue(flag),
            },
        )?;
    let (Some(on), Some(reason)) = (on, reason) else {
        return Err(BadAdmin::Incomplete);
    };
    Ok(AdminCommand::Run(RunRequest {
        on,
        reason,
        cwd,
        from,
        argv,
    }))
}

/// The nonce of a run that started this program as its `sudo -A` password helper: the program was
/// given no argument and `variable` is set. The nonce is taken out of the environment; the second
/// value says why it could not be.
#[cfg(unix)]
pub fn take_askpass_nonce(
    arguments: &[String],
    variable: &str,
) -> Option<(String, Option<String>)> {
    if !arguments.is_empty() {
        return None;
    }
    let nonce = rightkit_env::var_result(variable).ok()?;
    let kept = rightkit_sys::host::remove_var(variable)
        .err()
        .map(|why| format!("{why:?}"));
    Some((nonce, kept))
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Running,
    /// Installed, not answering.
    Silent,
    Missing,
}

#[cfg(windows)]
#[derive(Debug)]
pub struct ServiceReport {
    pub installed: bool,
    pub running: bool,
    pub detail: String,
    /// An uninstall found no service.
    pub nothing_to_remove: bool,
    /// The command's exit is 1: `status` of a service that is not running.
    pub failed: bool,
}

#[cfg(windows)]
impl ServiceReport {
    pub fn state(&self) -> ServiceState {
        if self.running {
            ServiceState::Running
        } else if self.installed {
            ServiceState::Silent
        } else {
            ServiceState::Missing
        }
    }

    /// What a machine reads, with `detail` as the words shown.
    pub fn receipt(&self, detail: &str) -> Value {
        json!({ "installed": self.installed, "running": self.running, "detail": detail })
    }
}

#[cfg(windows)]
#[derive(Debug)]
pub enum ServiceStop {
    /// The service program is not beside the running program.
    NoSource,
    /// Words from the elevation.
    Elevation(String),
    /// The service did not start in time.
    NotStarted,
    /// The service was not removed in time.
    NotRemoved,
    /// The asking account is unknown.
    NoOwner,
}

/// Status, install and uninstall of the elevated service.
#[cfg(windows)]
pub fn service_command(
    service: &'static WindowsService,
    verb: ServiceVerb,
) -> Result<ServiceReport, ServiceStop> {
    let report = |(installed, running, detail): (bool, bool, String)| ServiceReport {
        installed,
        running,
        detail,
        nothing_to_remove: false,
        failed: false,
    };
    let now = report(service.status());
    if verb == ServiceVerb::Status {
        return Ok(ServiceReport {
            failed: !now.running,
            detail: if now.running {
                String::new()
            } else {
                now.detail.clone()
            },
            ..now
        });
    }
    let unfinished = |failure: InstallFailure, unsettled: ServiceStop| match failure {
        InstallFailure::NoSource => ServiceStop::NoSource,
        InstallFailure::Elevation(e) => ServiceStop::Elevation(e.message),
        InstallFailure::NotSettled => unsettled,
    };
    if verb == ServiceVerb::Install {
        let owner = rightkit_daemon::current_user_sid().map_err(|_| ServiceStop::NoOwner)?;
        service
            .install(&owner)
            .map_err(|failure| unfinished(failure, ServiceStop::NotStarted))?;
    } else {
        if !now.installed {
            return Ok(ServiceReport {
                installed: false,
                running: false,
                detail: String::new(),
                nothing_to_remove: true,
                failed: false,
            });
        }
        service
            .uninstall()
            .map_err(|failure| unfinished(failure, ServiceStop::NotRemoved))?;
    }
    Ok(report(service.status()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::future::{Future, ready};
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    fn done<F: Future>(future: F) -> F::Output {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("the steps of this test never wait"),
        }
    }

    fn change(revoked: Result<(), String>) -> (Vec<String>, Result<Value, String>) {
        let steps = RefCell::new(Vec::new());
        let sent = done(change_admin_right(
            "d1".to_string(),
            false,
            |allow, id| {
                steps.borrow_mut().push(format!("revoke {allow} {id}"));
                ready(revoked)
            },
            |params| {
                steps.borrow_mut().push("send".to_string());
                ready(Ok(params))
            },
        ));
        (steps.into_inner(), sent)
    }

    #[test]
    fn the_approval_key_is_revoked_before_the_right_changes() {
        assert_eq!(
            change(Ok(())),
            (
                vec!["revoke false d1".to_string(), "send".to_string()],
                Ok(json!({ "deviceId": "d1", "admin": false }))
            )
        );
    }

    #[test]
    fn a_failed_revoke_sends_nothing() {
        assert_eq!(
            change(Err("still works".to_string())),
            (
                vec!["revoke false d1".to_string()],
                Err("still works".to_string())
            )
        );
    }
}
