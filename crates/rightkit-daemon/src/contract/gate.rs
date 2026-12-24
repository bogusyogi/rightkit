//! Who may call a resident host: its own signed, installed programs, by the executable on the
//! other end of the connection rather than by the name it declares. The labels, paths, signers
//! and wording are the application's.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Value};

use super::handler::CallContext;
use super::method::{MethodPolicy, MethodTable};
use crate::resident_events::{label, ResidentLog};
use crate::{HostIdentityReason, PeerPolicy, ServiceError, SigningIdentity};

/// The engine is not where an installation puts it.
pub const NOT_INSTALLED: &str = "engine_not_installed";
/// This platform has no program signatures.
pub const NO_SIGNATURES: &str = "platform";

/// The programs installed with a host and who signs them.
pub struct InstalledPeers {
    pub mac_team: &'static str,
    pub windows_publisher: &'static str,
    /// The folder the host's own executable must be in.
    pub helpers_dir: &'static str,
    /// On macOS, the name the folder above the helpers must have.
    pub mac_root_dir: &'static str,
    /// Label and expected path of each program, from the helpers folder and the one above it.
    /// Asked on macOS and Windows only.
    pub candidates: fn(helpers: &Path, root: &Path) -> Vec<(&'static str, PathBuf)>,
    /// The refusal reason for a program that is not one of them.
    pub foreign_reason: &'static str,
}

impl InstalledPeers {
    fn executables(&self) -> Result<Vec<(&'static str, PathBuf)>, &'static str> {
        let engine = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .map_err(|_| "engine_path")?;
        let helpers = engine.parent().ok_or("layout")?;
        if helpers.file_name().and_then(|n| n.to_str()) != Some(self.helpers_dir) {
            return Err(NOT_INSTALLED);
        }
        let root = helpers.parent().ok_or("layout")?;
        if cfg!(target_os = "macos")
            && root.file_name().and_then(|n| n.to_str()) != Some(self.mac_root_dir)
        {
            return Err("layout");
        }
        if !cfg!(any(target_os = "macos", windows)) {
            return Err(NO_SIGNATURES);
        }
        let found: Vec<(&'static str, PathBuf)> = (self.candidates)(helpers, root)
            .into_iter()
            .filter_map(|(label, p)| std::fs::canonicalize(p).ok().map(|p| (label, p)))
            .collect();
        if found.is_empty() {
            Err("layout")
        } else {
            Ok(found)
        }
    }

    /// The label of the installed, signed program on the other end of `cx`.
    ///
    /// # Errors
    ///
    /// A short reason code.
    pub fn verify(&self, cx: &CallContext) -> Result<&'static str, &'static str> {
        let allowed = self.executables()?;
        let policy = allowed.iter().fold(
            PeerPolicy::signed_by(SigningIdentity::MacTeamId(self.mac_team.to_string()))
                .or_signed_by(SigningIdentity::WindowsCommonName(
                    self.windows_publisher.to_string(),
                )),
            |policy, (_, path)| policy.only_executable(path.clone()),
        );
        let host = cx
            .verify_peer_signed(&policy)
            .map_err(|error| match error.reason {
                HostIdentityReason::ExecutableMismatch => self.foreign_reason,
                HostIdentityReason::PidUnavailable | HostIdentityReason::NoExpectation => "no_pid",
                HostIdentityReason::Unreadable(_) => "unreadable_process",
                HostIdentityReason::HostChanged(_) => "process_changed",
                HostIdentityReason::Refused(_) => "signature_refused",
                _ => "unverified",
            })?;
        let exe = std::fs::canonicalize(&host.executable).map_err(|_| self.foreign_reason)?;
        let (label, _) = allowed
            .iter()
            .find(|(_, path)| *path == exe)
            .ok_or(self.foreign_reason)?;
        Ok(*label)
    }
}

/// The gates in front of a resident host's methods, with each connection's verified label cached.
pub struct CallerGates {
    pub installed: InstalledPeers,
    /// The labels the person at the computer drives.
    pub owner_apps: &'static [&'static str],
    /// False where the build has no way to check the owner: the owner gate then refuses all.
    pub owner_check: bool,
    /// Follows the method name when the owner gate refuses.
    pub owner_needs: &'static str,
    pub log: &'static dyn ResidentLog,
    peers: Mutex<HashMap<u64, &'static str>>,
}

impl CallerGates {
    pub fn new(
        installed: InstalledPeers,
        owner_apps: &'static [&'static str],
        owner_check: bool,
        owner_needs: &'static str,
        log: &'static dyn ResidentLog,
    ) -> Self {
        Self {
            installed,
            owner_apps,
            owner_check,
            owner_needs,
            log,
            peers: Mutex::default(),
        }
    }

    /// Forget a closed connection's verdict.
    pub fn forget(&self, conn: u64) {
        self.peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&conn);
    }

    fn peer(&self, cx: &CallContext) -> Result<&'static str, &'static str> {
        let known = self
            .peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cx.conn_id())
            .copied();
        if let Some(known) = known {
            return Ok(known);
        }
        let verified = self.installed.verify(cx)?;
        self.peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cx.conn_id(), verified);
        Ok(verified)
    }

    fn owner_peer(&self, cx: &CallContext) -> Result<&'static str, &'static str> {
        self.peer(cx).and_then(|known| {
            self.owner_apps
                .contains(&known)
                .then_some(known)
                .ok_or("not_owner_executable")
        })
    }

    /// The caller's label: the verified one, or the declared one where nothing can be verified
    /// (an engine that is not installed, a platform without signatures).
    ///
    /// # Errors
    ///
    /// A short reason code.
    pub fn caller<'a>(&self, cx: &'a CallContext) -> Result<&'a str, &'static str> {
        match self.peer(cx) {
            Err(NOT_INSTALLED | NO_SIGNATURES) => Ok(cx.app()),
            verdict => verdict,
        }
    }

    fn denied(&self, cx: &CallContext, method: &str, reason: &str) {
        self.log.warn(
            "resident.client.denied",
            json!({
                "conn": cx.conn_id(),
                "app": label(cx.app()),
                "method": label(method),
                "reason": reason,
            }),
        );
    }

    /// The per-method gate. A method every label in `apps` may call is not checked.
    ///
    /// # Errors
    ///
    /// `request_not_allowed`.
    pub fn caller_gate(
        &self,
        cx: &CallContext,
        method: &str,
        apps: &[&str],
        may_call: impl Fn(&str, &str) -> bool,
    ) -> Result<(), ServiceError> {
        if apps.iter().all(|app| may_call(app, method)) {
            return Ok(());
        }
        let reason = match self.caller(cx) {
            Ok(caller) if may_call(caller, method) => return Ok(()),
            Ok(_) => "not_allowed_executable",
            Err(reason) => reason,
        };
        self.denied(cx, method, reason);
        Err(ServiceError::new(
            "request_not_allowed",
            format!("{method} is not open to this program"),
        ))
    }

    /// Whether the verified caller is one the owner drives. No refusal is logged.
    pub fn is_owner(&self, cx: &CallContext) -> bool {
        self.owner_check && self.owner_apps.contains(&cx.app()) && self.owner_peer(cx).is_ok()
    }

    /// Refuses all but the owner's verified programs; never trusts a declared name.
    ///
    /// # Errors
    ///
    /// `owner_ui_required`.
    pub fn owner_gate(&self, cx: &CallContext, method: &str) -> Result<&'static str, ServiceError> {
        let verdict = if self.owner_check {
            self.owner_peer(cx)
        } else {
            Err("no_peer_check")
        };
        verdict.map_err(|reason| {
            self.denied(cx, method, reason);
            ServiceError::new(
                "owner_ui_required",
                format!("{method} {}", self.owner_needs),
            )
        })
    }

    /// Only the one installed program `required`, declared as one of `apps`.
    ///
    /// # Errors
    ///
    /// `owner_ui_required` with `needs` after the method name.
    pub fn program_gate(
        &self,
        cx: &CallContext,
        method: &str,
        apps: &[&str],
        required: &str,
        other_reason: &str,
        needs: &str,
    ) -> Result<(), ServiceError> {
        let denied = |reason: &str| {
            self.denied(cx, method, reason);
            ServiceError::new("owner_ui_required", format!("{method} {needs}"))
        };
        if !apps.contains(&cx.app()) {
            return Err(denied("label"));
        }
        match self.owner_peer(cx) {
            Ok(known) if known == required => Ok(()),
            Ok(_) => Err(denied(other_reason)),
            Err(reason) => Err(denied(reason)),
        }
    }
}

/// The allowlist of `methods`: each opens to the labels in `apps` that `may_call` it.
pub fn gated_method_table(
    apps: &[&str],
    methods: impl IntoIterator<Item = String>,
    may_call: impl Fn(&str, &str) -> bool,
) -> MethodTable {
    let mut table = MethodTable::new();
    for method in methods {
        let apps: Vec<&str> = apps
            .iter()
            .copied()
            .filter(|app| may_call(app, &method))
            .collect();
        table = table.method(method, MethodPolicy::local(apps));
    }
    table
}

/// `params` with `callerPid` replaced by the pid the transport saw, or removed when it saw none.
pub fn stamp_caller_pid(params: &Value, pid: Option<u32>) -> Value {
    let mut stamped = params.clone();
    if let Some(object) = stamped.as_object_mut() {
        object.remove("callerPid");
        if let Some(pid) = pid {
            object.insert("callerPid".into(), json!(pid));
        }
    }
    stamped
}

/// `params` without `field` when it is there and `allowed` says no.
pub fn scrub_field<'a>(
    params: &'a Value,
    field: &str,
    allowed: impl FnOnce() -> bool,
) -> Cow<'a, Value> {
    if params.get(field).is_none() || allowed() {
        return Cow::Borrowed(params);
    }
    let mut copy = params.clone();
    if let Some(object) = copy.as_object_mut() {
        object.remove(field);
    }
    Cow::Owned(copy)
}
