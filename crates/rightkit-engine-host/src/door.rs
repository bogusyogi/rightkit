//! The checks in front of a resident engine's requests, in their order. The allowlist
//! ([`access::may_call`]) answers by the declared name where nothing can be verified; the owner
//! checks here never do.

use std::borrow::Cow;

use rightkit_daemon::contract::{scrub_field, CallerGates};
use rightkit_daemon::{CallContext, ServiceError};
use serde_json::Value;

use crate::access::{self, Apps, Methods};

/// The label of a caller that fails verification.
pub const UNVERIFIED: &str = "unverified";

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
    /// The method that opens the caller's event stream.
    pub stream_method: &'static str,
    /// `(method, param)`: a param only the owner's two windows may set.
    pub owner_params: &'static [(&'static str, &'static str)],
    pub words: DoorWords,
}

/// The request method that stops the engine.
const SHUTDOWN: &str = "shutdown";

/// What one request needs from the engine. [`Door::serve`] runs the steps in their order.
pub trait Request {
    /// Stops the engine and answers.
    fn shutdown(&self) -> Value;
    /// Taken after `shutdown` is ruled out and held until the answer: the engine's measurements.
    fn hold(&self) -> impl Sized;
    /// Whether the engine serves yet, or still.
    fn serving(&self) -> Result<(), ServiceError>;
    /// The answer of [`Door::stream_method`].
    fn stream(&self) -> Result<Value, ServiceError>;
    /// Refuses a method that needs chat while chat is starting.
    fn chat_gate(&self) -> Result<(), ServiceError>;
    /// The answer of a `device.*` method; `None` while no device link runs. `params` as for
    /// [`Request::dispatch`].
    fn device(&self, params: &Value) -> Option<Result<Value, ServiceError>>;
    /// Every other method, with the verified label of the caller of a remote-owner method.
    /// `params` are the ones to act on: what [`Door::owner_params`] reserves is already removed
    /// for any other caller.
    fn dispatch(
        &self,
        params: &Value,
        remote_owner: Option<&'static str>,
    ) -> Result<Value, ServiceError>;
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

    /// Answers one request. `shutdown` is answered before any check. The event stream is opened
    /// after [`Door::admit`] and before the chat start gate. A `device.*` method is answered, or
    /// refused for want of a device link, without [`Door::verify_program`], which every other
    /// method passes before it is dispatched.
    ///
    /// # Errors
    ///
    /// The refusal of the first check that fails, or the answering step's own.
    pub fn serve(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        request: &impl Request,
    ) -> Result<Value, ServiceError> {
        if method == SHUTDOWN {
            return Ok(request.shutdown());
        }
        let _held = request.hold();
        let remote_owner = self.admit(cx, method, || request.serving())?;
        if method == self.stream_method {
            return request.stream();
        }
        request.chat_gate()?;
        let sent = self.without_owner_params(cx, method, params);
        if self.device_methods.contains(&method) {
            return request.device(&sent).unwrap_or_else(|| {
                let refusal = crate::gate::no_device_link();
                Err(ServiceError::new(refusal.code, refusal.message))
            });
        }
        self.verify_program(cx, method)?;
        request.dispatch(&sent, remote_owner)
    }

    /// The verified label of the caller, for a method that must know who asks.
    ///
    /// # Errors
    ///
    /// `request_not_allowed`, naming why the caller failed verification.
    pub fn identified<'a>(&self, cx: &'a CallContext) -> Result<&'a str, ServiceError> {
        self.gates
            .caller(cx)
            .map_err(|reason| ServiceError::new("request_not_allowed", reason))
    }

    /// `params` without what [`Door::owner_params`] reserves for the owner's windows, unless the
    /// caller is one of them.
    pub fn without_owner_params<'p>(
        &self,
        cx: &CallContext,
        method: &str,
        params: &'p Value,
    ) -> Cow<'p, Value> {
        let mut sent = Cow::Borrowed(params);
        for (reserved, field) in self.owner_params {
            if *reserved != method {
                continue;
            }
            let scrubbed = match scrub_field(&sent, field, || self.gates.is_owner(cx)) {
                Cow::Owned(scrubbed) => Some(scrubbed),
                Cow::Borrowed(_) => None,
            };
            if let Some(scrubbed) = scrubbed {
                sent = Cow::Owned(scrubbed);
            }
        }
        sent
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
            self.only_window(method, self.gates.owner_gate(cx, method)?)?;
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

    /// Refuses a verified owner program, labelled `owner`, that is not the settings window.
    fn only_window(&self, method: &str, owner: &str) -> Result<(), ServiceError> {
        if owner == self.apps.window {
            Ok(())
        } else {
            Err(access::owner_ui_required(method, self.words.window_needs))
        }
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
    use crate::access::Family;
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
            inbox: Some(Family {
                methods: &["inbox.list", "inbox.answer"],
                owner_only: |method| method == "inbox.answer",
            }),
            assist: Some(Family {
                methods: &["assist.status", "assist.replay"],
                owner_only: |method| method == "assist.replay",
            }),
            agent_resume: "agent.resume",
            tasks: &[],
            window_tasks: &[],
            window_ask: &["ask.post"],
            remote_owner: &["remote.decide"],
            device_owner_ui: Some(|method| method == "device.unpair"),
        }
    }

    fn door() -> Door {
        door_in("Helpers")
    }

    fn door_in(helpers_dir: &'static str) -> Door {
        static LOG: Quiet = Quiet;
        Door {
            gates: CallerGates::new(
                InstalledPeers {
                    mac_team: "TEAM",
                    windows_publisher: "Publisher",
                    helpers_dir,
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
            device_methods: &["device.unpair", "device.list"],
            stream_method: "events.subscribe",
            owner_params: &[("uninstall", "elevate")],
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

    fn starting() -> Result<(), ServiceError> {
        Err(ServiceError::new("starting", "not yet"))
    }

    fn unreached() -> Result<(), ServiceError> {
        panic!("asked whether the engine serves before refusing the caller")
    }

    /// No signed program runs in a test, so the label `owner_gate` returns for a verified one is
    /// given here.
    #[test]
    fn a_verified_owner_in_another_window_is_refused_a_window_method() {
        let door = door();
        assert!(door.only_window("ask.post", "window").is_ok());
        let refused = door.only_window("ask.post", "shell").unwrap_err();
        assert_eq!(refused.code, "owner_ui_required");
        assert!(refused.message.contains("needs the window"));
    }

    #[test]
    fn an_owner_method_of_a_family_needs_a_verified_owner() {
        let (door, window) = (door(), declared("window"));
        for method in ["inbox.answer", "assist.replay"] {
            assert!(door.admit(&window, method, || Ok(())).is_ok());
            let refused = door.verify_program(&window, method).unwrap_err();
            assert_eq!(refused.code, "owner_ui_required", "{method}");
        }
        for method in ["inbox.list", "assist.status"] {
            assert!(door.verify_program(&declared("cli"), method).is_ok());
        }
    }

    #[test]
    fn the_waiting_admin_requests_need_a_verified_owner() {
        let (door, shell) = (door(), declared("shell"));
        assert!(door.admit(&shell, "admin.pending", || Ok(())).is_ok());
        let refused = door.verify_program(&shell, "admin.pending").unwrap_err();
        assert_eq!(refused.code, "owner_ui_required");
    }

    #[test]
    fn device_and_remote_owner_methods_refuse_before_the_engine_is_asked() {
        let (door, window) = (door(), declared("window"));
        for method in ["device.unpair", "remote.decide"] {
            let refused = door.admit(&window, method, unreached).unwrap_err();
            assert_eq!(refused.code, "owner_ui_required", "{method}");
        }
        assert_eq!(door.admit(&window, "device.list", || Ok(())).unwrap(), None);
    }

    #[test]
    fn the_allowlist_refuses_first_and_serving_comes_before_the_program_check() {
        let (door, window, cli) = (door(), declared("window"), declared("cli"));
        let refused = door.admit(&cli, "ask.post", unreached).unwrap_err();
        assert_eq!(refused.code, "request_not_allowed");
        let refused = door.admit(&window, "ask.post", starting).unwrap_err();
        assert_eq!(refused.code, "starting");
        let secret = |cx: &CallContext, method, serving: fn() -> Result<(), ServiceError>| {
            door.admit_secret(cx, method, b"frame", serving)
                .unwrap_err()
                .code
        };
        assert_eq!(secret(&window, "other", unreached), "bad_request");
        assert_eq!(
            secret(&cli, "identity.provide", unreached),
            "request_not_allowed"
        );
        assert_eq!(secret(&window, "identity.provide", starting), "starting");
        assert_eq!(
            secret(&window, "identity.provide", || Ok(())),
            "owner_ui_required"
        );
    }

    /// Records the steps run, refusing at the chat gate when `chat_starting`.
    #[derive(Default)]
    struct Recorded {
        steps: std::cell::RefCell<Vec<&'static str>>,
        chat_starting: bool,
        device_link: bool,
        dispatched: std::cell::RefCell<Option<Value>>,
    }

    impl Recorded {
        fn step(&self, step: &'static str) -> Result<Value, ServiceError> {
            self.steps.borrow_mut().push(step);
            Ok(Value::Null)
        }
    }

    impl Request for Recorded {
        fn shutdown(&self) -> Value {
            self.steps.borrow_mut().push("shutdown");
            Value::Null
        }
        fn hold(&self) -> impl Sized {
            self.steps.borrow_mut().push("hold");
        }
        fn serving(&self) -> Result<(), ServiceError> {
            self.steps.borrow_mut().push("serving");
            Ok(())
        }
        fn stream(&self) -> Result<Value, ServiceError> {
            self.step("stream")
        }
        fn chat_gate(&self) -> Result<(), ServiceError> {
            self.steps.borrow_mut().push("chat");
            if self.chat_starting {
                return Err(ServiceError::new("starting", "not yet"));
            }
            Ok(())
        }
        fn device(&self, _: &Value) -> Option<Result<Value, ServiceError>> {
            self.device_link.then(|| self.step("device"))
        }
        fn dispatch(&self, params: &Value, _: Option<&'static str>) -> Result<Value, ServiceError> {
            *self.dispatched.borrow_mut() = Some(params.clone());
            self.step("dispatch")
        }
    }

    #[test]
    fn a_request_runs_its_steps_in_order() {
        let (door, window) = (door(), declared("window"));
        let run = |method: &str, request: Recorded| {
            let code = door
                .serve(&window, method, &Value::Null, &request)
                .err()
                .map(|refused| refused.code.to_string());
            (request.steps.into_inner(), code)
        };
        let starting = || Recorded {
            chat_starting: true,
            ..Recorded::default()
        };
        assert_eq!(run("shutdown", starting()), (vec!["shutdown"], None));
        assert_eq!(
            run("events.subscribe", starting()),
            (vec!["hold", "serving", "stream"], None)
        );
        assert_eq!(
            run("inbox.list", starting()),
            (
                vec!["hold", "serving", "chat"],
                Some("starting".to_string())
            )
        );
        assert_eq!(
            run("inbox.list", Recorded::default()),
            (vec!["hold", "serving", "chat", "dispatch"], None)
        );
        assert_eq!(
            run("inbox.answer", Recorded::default()),
            (
                vec!["hold", "serving", "chat"],
                Some("owner_ui_required".to_string())
            )
        );
        assert_eq!(
            run("device.list", Recorded::default()),
            (
                vec!["hold", "serving", "chat"],
                Some("device_link_unavailable".to_string())
            )
        );
        let linked = Recorded {
            device_link: true,
            ..Recorded::default()
        };
        assert_eq!(
            run("device.list", linked),
            (vec!["hold", "serving", "chat", "device"], None)
        );
    }

    #[test]
    fn only_a_verified_owner_keeps_a_reserved_param() {
        let (door, window) = (door(), declared("window"));
        let params = serde_json::json!({ "elevate": true, "app": "x" });
        assert_eq!(
            *door.without_owner_params(&window, "uninstall", &params),
            serde_json::json!({ "app": "x" })
        );
        assert_eq!(
            *door.without_owner_params(&window, "other", &params),
            params
        );
    }

    #[test]
    fn serve_dispatches_without_a_reserved_param_an_unverified_caller_sent() {
        let (door, window) = (door(), declared("window"));
        let request = Recorded::default();
        let params = serde_json::json!({ "elevate": true, "app": "x" });
        door.serve(&window, "uninstall", &params, &request).unwrap();
        assert_eq!(
            request.dispatched.into_inner(),
            Some(serde_json::json!({ "app": "x" }))
        );
    }

    #[test]
    fn a_caller_is_identified_by_its_declared_name_where_nothing_can_be_verified() {
        assert_eq!(door().identified(&declared("cli")).unwrap(), "cli");
    }

    /// A door whose helpers folder is the one the test program runs from, whatever Cargo's build
    /// layout calls it: the engine counts as installed, so the caller is checked and fails.
    #[cfg(any(windows, target_os = "macos"))]
    fn door_where_installed() -> Door {
        let program = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .unwrap();
        let folder = program.parent().and_then(|p| p.file_name()).unwrap();
        door_in(folder.to_str().unwrap().to_owned().leak())
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_caller_that_fails_verification_is_refused_where_it_must_be_identified() {
        let refused = door_where_installed()
            .identified(&declared("window"))
            .unwrap_err();
        assert_eq!(refused.code, "request_not_allowed");
    }

    #[test]
    fn the_label_is_the_declared_one_where_nothing_can_be_verified() {
        assert_eq!(door().caller_label(&declared("cli")), "cli");
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_caller_that_fails_verification_is_labelled_unverified() {
        assert_eq!(
            door_where_installed().caller_label(&declared("window")),
            UNVERIFIED
        );
    }
}
