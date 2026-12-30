//! The out-of-process COM server: what runs when the OS activates the plugin's class (the manifest starts the
//! executable with `-PluginActivated`).
//!
//! Lifetime: the process starts on activation, registers its class factory, serves until no object and no server lock
//! has existed for [`ServerOptions::idle_exit`], revokes the factory and exits. Multi-threaded apartment, so a
//! `CancelOperation` is delivered on another thread while `MakeCredential` waits for Windows Hello.
//!
//! NOT done here, deliberately flagged: `CoInitializeSecurity` with a restrictive access DACL. Without it COM applies
//! the process defaults. The real protection against a rogue local caller is the OS request signature, which only the
//! OS can produce; a tighter DACL is defence in depth to evaluate once the identity of the OS-side caller token is
//! known from a device.

use std::sync::Arc;
use std::time::Duration;

use windows::core::GUID;
use windows::Win32::System::Com::{
    CoInitializeEx, CoRegisterClassObject, CoRevokeClassObject, CoUninitialize, IClassFactory,
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, REGCLS_MULTIPLEUSE,
};

use super::bcrypt::verify_digest;
use super::com::{Factory, Shared};
use super::ffi::api;
use super::hello::OsVerification;
use crate::plugin::ceremony::{Deps, Registry};
use crate::plugin::engine::{Engine, Methods};
use crate::plugin::host::{Activity, CachedKeyVerifier, VerifiedPrompter};
use crate::plugin::response::ResponseFraming;

use super::register::sync_passkeys;

/// The app's choices for its plugin server. The OS signature check and the user verification are not among them.
#[derive(Debug, Clone, Copy)]
pub struct ServerOptions {
    /// The plugin's COM class id, the one in the MSIX manifest and in the registration.
    pub clsid: u128,
    /// How long the server waits with nothing to do before it exits.
    pub idle_exit: Duration,
    /// The signing service's method names.
    pub methods: Methods,
    pub framing: ResponseFraming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServeError {
    ComInit,
    Register,
}

/// Runs the server to its idle exit.
pub fn serve(options: &ServerOptions, engine: Box<dyn Engine>) -> Result<(), ServeError> {
    // SAFETY: first COM call of this thread; balanced by CoUninitialize below on the success path.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|_| ServeError::ComInit)?;
    let result = serve_initialised(options, engine);
    // SAFETY: matches the successful CoInitializeEx above.
    unsafe { CoUninitialize() };
    result
}

fn serve_initialised(options: &ServerOptions, engine: Box<dyn Engine>) -> Result<(), ServeError> {
    let class = GUID::from_u128(options.clsid);
    let verifier = CachedKeyVerifier::new(
        move || api().operation_signing_key(&class).ok(),
        verify_digest,
    );
    let shared = Arc::new(Shared {
        deps: Deps {
            engine,
            methods: options.methods,
            framing: options.framing,
            verifier: Box::new(verifier),
            prompter: Box::new(VerifiedPrompter(OsVerification { clsid: class })),
        },
        registry: Arc::new(Registry::default()),
        activity: Activity::new(),
    });
    let factory: IClassFactory = Factory::new(Arc::clone(&shared)).into();
    // SAFETY: `class` and `factory` are valid for the call; the cookie is revoked below.
    let cookie =
        unsafe { CoRegisterClassObject(&class, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE) }
            .map_err(|_| ServeError::Register)?;

    // Windows' own passkey list is refreshed when the server starts and again before it leaves, which covers what was
    // created while it ran. Best effort: a locked vault or an engine that cannot list everything changes nothing.
    let sync = || {
        let _count = sync_passkeys(options.clsid, shared.deps.engine.as_ref());
    };
    sync();
    shared.activity.wait_until_idle(options.idle_exit);
    sync();

    // SAFETY: the cookie CoRegisterClassObject returned, revoked once.
    let _revoked = unsafe { CoRevokeClassObject(cookie) };
    Ok(())
}
