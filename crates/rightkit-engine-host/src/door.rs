//! The checks in front of a resident engine's requests, in their order. The allowlist
//! ([`access::may_call`]) answers by the declared name where nothing can be verified; the owner
//! checks here never do.

use rightkit_daemon::contract::CallerGates;
use rightkit_daemon::{CallContext, ServiceError};

use crate::access::{self, Apps, Methods};

const UNVERIFIED: &str = "unverified";

/// The host's sentences, each put after the method name, and its refusal reason.
#[derive(Clone, Copy)]
pub struct DoorWords {
    /// When only the settings window may call.
    pub window_needs: &'static str,
    /// When only the owner's two windows may call.
    pub owner_needs: &'static str,
    /// The reason recorded for another program asking to hand over the identity.
    pub other_program_reason: &'static str,
}

pub struct Door {
    pub gates: CallerGates,
    pub apps: Apps,
    /// The labels the engine gives its callers.
    pub labels: &'static [&'static str],
    /// The host's method names by class.
    pub methods: fn() -> Methods<'static>,
    /// The `device.*` methods the engine serves.
    pub device_methods: &'static [&'static str],
    pub words: DoorWords,
}

impl Door {
    /// The label of the caller, or `unverified` where it fails verification.
    pub fn caller_label<'a>(&self, cx: &'a CallContext) -> &'a str {
        self.gates.caller(cx).unwrap_or(UNVERIFIED)
    }

    fn caller_gate(&self, cx: &CallContext, method: &str) -> Result<(), ServiceError> {
        let methods = (self.methods)();
        self.gates
            .caller_gate(cx, method, self.labels, |app, method| {
                access::may_call(&self.apps, &methods, app, method)
            })
    }

    /// The first checks of a request: the allowlist, the owner checks of device and remote-owner
    /// methods, then `serving` (whether the engine serves yet, or still). Returns the verified
    /// label of the caller of a remote-owner method.
    ///
    /// # Errors
    ///
    /// The refusal of the first check that fails.
    pub fn admit(
        &self,
        cx: &CallContext,
        method: &str,
        serving: impl FnOnce() -> Result<(), ServiceError>,
    ) -> Result<Option<&'static str>, ServiceError> {
        self.caller_gate(cx, method)?;
        let methods = (self.methods)();
        let device_needs_owner = methods
            .device_owner_ui
            .is_some_and(|needs| self.device_methods.contains(&method) && needs(method));
        if device_needs_owner {
            self.gates.owner_gate(cx, method)?;
        }
        let remote_owner = if methods.remote_owner.contains(&method) {
            Some(self.gates.owner_gate(cx, method)?)
        } else {
            None
        };
        serving()?;
        Ok(remote_owner)
    }

    /// The later checks that need a verified program: a question from a page of the settings
    /// window, the waiting admin requests, and the owner-only methods of the inbox and assistant
    /// families.
    ///
    /// # Errors
    ///
    /// `owner_ui_required`.
    pub fn verify_program(&self, cx: &CallContext, method: &str) -> Result<(), ServiceError> {
        let methods = (self.methods)();
        if methods.window_ask.contains(&method) {
            if self.gates.owner_gate(cx, method)? != self.apps.window {
                return Err(access::owner_ui_required(method, self.words.window_needs));
            }
        } else if method == methods.admin_pending {
            self.gates.owner_gate(cx, method)?;
        } else {
            let owner_only = [methods.inbox, methods.assist]
                .into_iter()
                .flatten()
                .any(|family| family.methods.contains(&method) && (family.owner_only)(method));
            if owner_only && !self.gates.is_owner(cx) {
                return Err(access::owner_ui_required(method, self.words.owner_needs));
            }
        }
        Ok(())
    }

    /// The checks of the one method that takes secret bytes, the identity handed over by the
    /// installed settings window. Returns the bytes as text.
    ///
    /// # Errors
    ///
    /// `bad_request` for another method or bytes that are not text, or the refusal of the first
    /// check that fails.
    pub fn admit_secret<'s>(
        &self,
        cx: &CallContext,
        method: &str,
        secret: &'s [u8],
        serving: impl FnOnce() -> Result<(), ServiceError>,
    ) -> Result<&'s str, ServiceError> {
        if method != (self.methods)().identity_provide {
            return Err(ServiceError::new(
                "bad_request",
                format!("{method} takes no secret bytes"),
            ));
        }
        self.caller_gate(cx, method)?;
        serving()?;
        self.gates.program_gate(
            cx,
            method,
            &[self.apps.window],
            self.apps.window,
            self.words.other_program_reason,
            self.words.window_needs,
        )?;
        std::str::from_utf8(secret)
            .map_err(|_| ServiceError::new("bad_request", format!("{method} needs a frame")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_daemon::contract::{new_context, Caller, InstalledPeers};
    use rightkit_daemon::resident_events::ResidentLog;
    use std::sync::Arc;

    struct Quiet;

    impl ResidentLog for Quiet {
        fn info(&self, _: &str, _: serde_json::Value) {}
        fn warn(&self, _: &str, _: serde_json::Value) {}
        fn error(&self, _: &str, _: serde_json::Value) {}
        fn security(&self, _: &str, _: serde_json::Value) {}
    }

    fn methods() -> Methods<'static> {
        Methods {
            memory_service: &[],
            profile_owner: &[],
            sync_owner: &[],
            admin_run: "admin.run",
            admin_pending: "admin.pending",
            owner_run: "owner.run",
            identity_provide: "identity.provide",
            shell_submit: "shell.submit",
            shell_commands: &[],
            inbox: None,
            assist: None,
            agent_resume: "agent.resume",
            tasks: &[],
            window_tasks: &[],
            window_ask: &["ask.post"],
            remote_owner: &["remote.decide"],
            device_owner_ui: None,
        }
    }

    fn door() -> Door {
        static LOG: Quiet = Quiet;
        Door {
            gates: CallerGates::new(
                InstalledPeers {
                    mac_team: "TEAM",
                    windows_publisher: "Publisher",
                    helpers_dir: "Helpers",
                    mac_root_dir: "Contents",
                    candidates: |_, _| Vec::new(),
                    foreign_reason: "foreign",
                },
                &["shell", "window"],
                true,
                "needs the owner",
                &LOG,
            ),
            apps: Apps {
                shell: "shell",
                window: "window",
                cli: "cli",
                gateway: "gateway",
            },
            labels: &["shell", "window", "cli", "gateway"],
            methods,
            device_methods: &[],
            words: DoorWords {
                window_needs: "needs the window",
                owner_needs: "needs the owner",
                other_program_reason: "other_program",
            },
        }
    }

    /// A caller that only declares itself `app`: nothing about it can be verified here.
    fn declared(app: &str) -> CallContext {
        new_context(
            1,
            Caller::local_app(app, Default::default()),
            Arc::default(),
            Arc::default(),
        )
    }

    #[test]
    fn a_declared_name_passes_the_allowlist_but_not_the_owner_checks() {
        let (door, cx) = (door(), declared("window"));
        assert!(door.admit(&cx, "ask.post", || Ok(())).is_ok());
        assert!(door.verify_program(&cx, "ask.post").is_err());
        assert!(door.admit(&cx, "remote.decide", || Ok(())).is_err());
        assert!(door
            .admit_secret(&cx, "identity.provide", b"frame", || Ok(()))
            .is_err());
        assert!(door
            .admit_secret(&cx, "other", b"frame", || Ok(()))
            .is_err());
        assert!(door.admit(&declared("cli"), "ask.post", || Ok(())).is_err());
    }
}
