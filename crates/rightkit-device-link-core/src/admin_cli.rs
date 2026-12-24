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

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceVerb {
    Status,
    Install,
    Uninstall,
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
