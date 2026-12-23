//! The trust boundary of the UI service: who may talk to the core. An impostor host never gets
//! the secret, and a process that only claims the shell's label reaches no engine method.

use rightkit_daemon::private::PrivateSecret;
use rightkit_daemon::{
    Client, ClientConfig, ConnectError, HostExpectation, ServiceError, Suite, ERROR_UNAUTHENTICATED,
};
use serde_json::json;

use crate::core_ipc::client::{Endpoint, IpcTransport};
use crate::core_ipc::rig_tests::{expecting_this_binary, ipc, rig, rig_on, Core, Rig};
use crate::engine_api::EngineTransport;
use crate::host::host;
use crate::test_support::install_host;

fn connect_as(
    rig: &Rig,
    label: &'static str,
    secret: Option<PrivateSecret>,
) -> Result<Client, Box<ServiceError>> {
    let mut config = ClientConfig::new(host().services.ui_service, label).suite(rig.suite.clone());
    if let Some(secret) = secret {
        config = config.secret(secret);
    }
    Client::connect_expecting(&config, &expecting_this_binary())
        .map_err(|e: ConnectError| Box::new(e.into_service_error()))
}

#[test]
fn an_impostor_host_is_refused_before_the_secret_is_sent() {
    let core = Core::new(true, &[]);
    let r = rig(core.clone());
    // A path that is not the process listening on the pipe.
    let wrong = std::env::temp_dir().join("rkmail-impostor-does-not-exist.exe");
    let ep = Endpoint::new(
        r.suite.clone(),
        r.secret.clone(),
        HostExpectation::executable(wrong),
    );
    let err = ep.connect().err().expect("the impostor must be refused");
    assert_eq!(err.code, "host_identity", "{err:?}");
    assert!(!err.retryable);
    let err = IpcTransport::new(ep)
        .call("mail.unread_counts", json!({}))
        .unwrap_err()
        .into_message();
    assert!(err.contains("host_identity"), "{err}");
    assert!(core.calls().is_empty());
}

#[test]
fn the_core_checks_the_callers_executable_when_the_shell_named_it() {
    install_host();
    let secret = PrivateSecret::generate().unwrap();
    let suite = || Suite::per_run_temp("rkmail-ipc").expect("private suite");
    // The caller here is this test binary: named as the shell, it is served ...
    let served = Core::new(false, &[]);
    let ok = rig_on(
        suite(),
        secret.clone(),
        served,
        Some(expecting_this_binary()),
    );
    ipc(&ok)
        .call("ui.lock_generation", json!({}))
        .expect("the named shell is served");
    // ... and with another executable named, even the right secret is refused.
    let refused = Core::new(false, &[]);
    let other = std::env::temp_dir().join("rkmail-not-the-shell.exe");
    let bad = rig_on(
        suite(),
        secret,
        refused.clone(),
        Some(HostExpectation::executable(other)),
    );
    let err = ipc(&bad)
        .call("ui.lock_generation", json!({}))
        .unwrap_err()
        .into_message();
    assert!(err.contains("unauthenticated"), "{err}");
    assert!(refused.calls().is_empty());
}

#[test]
fn a_second_process_claiming_the_shell_label_reaches_nothing() {
    let core = Core::new(true, &[]);
    let r = rig(core.clone());
    // No connection without the session secret, so no method (`ui.set_lock`, `ui.subscribe`,
    // `ui.shutdown`) can be called: the refusal is the hello's, before any handler.
    for secret in [None, Some(PrivateSecret::generate().unwrap())] {
        let Err(err) = connect_as(&r, host().services.shell_label, secret) else {
            panic!("must be refused")
        };
        assert_eq!(err.code, ERROR_UNAUTHENTICATED, "{err:?}");
    }
    assert!(core.calls().is_empty(), "nothing reached the engine");
    assert!(!r.stop.token().is_stopped());
    // The real shell, holding the secret, still can.
    let status = ipc(&r)
        .call("ui.set_lock", json!({"state": "unlocked", "generation": 0}))
        .unwrap();
    assert_eq!(status["state"], "unlocked");
}

#[test]
fn another_app_label_is_not_allowed_even_with_the_secret() {
    let core = Core::new(true, &[]);
    let r = rig(core.clone());
    // The agent channel's label must not reach the shell service at all.
    let outcome =
        connect_as(&r, host().services.agent_caller, Some(r.secret.clone())).and_then(|c| {
            c.call("ui.set_lock", json!({"state": "unlocked", "generation": 0}))
                .map_err(Box::new)
        });
    assert!(outcome.is_err(), "{outcome:?}");
    assert!(core.calls().is_empty());
}

#[test]
fn a_method_outside_the_table_never_reaches_the_engine() {
    let core = Core::new(false, &[]);
    let r = rig(core.clone());
    assert!(ipc(&r).call("mail.nope", json!({})).is_err());
    assert!(core.calls().is_empty());
}
